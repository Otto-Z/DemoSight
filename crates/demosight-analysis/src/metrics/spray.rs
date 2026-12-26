use crate::config::{AnalysisConfig, SprayReference, WeaponLimitProvider};
use crate::metrics::reaction::is_gun;
use crate::model::*;
use demosight_demo::tickstore::{PlayerTickState, TickStore};
use demosight_domain::raycast::{Bvh, Ray, RaycastScratch, normalize};
use demosight_domain::{DemoEvent, RoundInfo, Tick, ViewAngles};
use std::collections::BTreeMap;

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

/// Which way a shot went: the demo's own bullet direction, or else where the shooter looked.
fn shot_direction(shot: &DemoEvent, state: &PlayerTickState) -> Option<[f32; 3]> {
    let angle = |key: &str| shot.extra.get(key)?.as_f64().map(|value| value as f32);
    let view = match (angle("bullet_pitch"), angle("bullet_yaw")) {
        (Some(pitch), Some(yaw)) => ViewAngles::new(pitch, yaw),
        _ => state.view.with_punch(state.punch),
    };
    normalize(view.forward())
}

/// Where a shot landed: on the wall it reached, or at the victim's distance when it hit someone.
fn landing_point(
    shot: &DemoEvent,
    state: &PlayerTickState,
    hit: Option<&DemoEvent>,
    collision: Option<&Bvh>,
    config: &AnalysisConfig,
    scratch: &mut RaycastScratch,
) -> (Option<[f32; 3]>, Quality) {
    let (eye_height, _) = crate::metrics::visibility::valid_eye_height(state.eye_height, config);
    let eye = state.position.map(|p| p.offset(0.0, 0.0, eye_height));
    let (Some(eye), Some(direction)) = (eye, shot_direction(shot, state)) else {
        return (None, Quality::Unknown);
    };
    let ray = Ray::new([eye.x, eye.y, eye.z], direction, config.max_ray_distance);
    let victim = hit
        .and_then(|damage| damage.target_position)
        .filter(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
    if let Some(victim) = victim {
        let distance = victim.offset(0.0, 0.0, eye_height).distance(eye);
        return (Some(ray.point_at(distance)), Quality::AnchorApprox);
    }
    match collision {
        Some(bvh) => (
            bvh.raycast_with_scratch(&ray, scratch).map(|hit| hit.point),
            Quality::Derived,
        ),
        None => (
            Some(ray.point_at(ray.max_distance.min(8_192.0))),
            Quality::Estimated,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_sprays(
    store: &TickStore,
    rounds: &[RoundInfo],
    shots: &[DemoEvent],
    damages: &[DemoEvent],
    collision: Option<&Bvh>,
    _weapon_limits: &dyn WeaponLimitProvider,
    reference: Option<&SprayReference>,
    _visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Vec<SprayAnalysis> {
    let mut by_actor: BTreeMap<String, Vec<(usize, &DemoEvent)>> = BTreeMap::new();
    for (si, shot) in shots.iter().enumerate() {
        let Some(actor) = shot.actor.as_ref() else {
            continue;
        };
        let Some(weapon) = shot.weapon.as_deref() else {
            continue;
        };
        if !is_gun(weapon) {
            continue;
        }
        by_actor
            .entry(format!("{}|{}", actor.display_key(), weapon))
            .or_default()
            .push((si, shot));
    }
    // Pre-index damage events by (tick, shooter) once instead of scanning all damages per shot.
    let mut damages_by_tick_actor: BTreeMap<(i32, String), Vec<usize>> = BTreeMap::new();
    for (di, damage) in damages.iter().enumerate() {
        if let Some(actor) = damage.actor.as_ref() {
            damages_by_tick_actor
                .entry((damage.tick.get(), actor.display_key()))
                .or_default()
                .push(di);
        }
    }
    let mut out = Vec::new();
    let mut scratch = RaycastScratch::new();
    let mut missing_landing = 0usize;
    for (_, mut shot_list) in by_actor {
        shot_list.sort_by_key(|(si, s)| (s.tick, *si));
        let mut bursts: Vec<Vec<(usize, &DemoEvent)>> = Vec::new();
        let mut current: Vec<(usize, &DemoEvent)> = Vec::new();
        let mut last_round: Option<i32> = None;
        let mut last_weapon: Option<String> = None;
        for (si, shot) in shot_list {
            let weapon = shot.weapon.clone().unwrap_or_default();
            let round = round_for(rounds, shot.tick);
            let same = last_round == Some(round) && last_weapon.as_deref() == Some(weapon.as_str());
            let gap_ok = current.last().is_some_and(|(_, prev)| {
                shot.tick.get() - prev.tick.get() <= config.spray_burst_gap_ticks
            });
            if same && gap_ok {
                current.push((si, shot));
            } else {
                if !current.is_empty() {
                    bursts.push(std::mem::take(&mut current));
                }
                current.push((si, shot));
            }
            last_round = Some(round);
            last_weapon = Some(weapon);
        }
        if !current.is_empty() {
            bursts.push(current);
        }
        for burst in bursts {
            let Some((_, first_shot)) = burst.first().copied() else {
                continue;
            };
            let Some(shooter) = first_shot.actor.as_ref() else {
                continue;
            };
            let weapon = first_shot.weapon.clone().unwrap_or_default();
            let Some(first_state) = store.player_row(shooter, first_shot.tick.get()) else {
                continue;
            };
            let basis = first_state.view.basis();
            let mut first_point: Option<[f32; 3]> = None;
            let mut samples = Vec::with_capacity(burst.len());
            let refs: Vec<[f32; 2]> = reference
                .filter(|r| r.weapon.eq_ignore_ascii_case(&weapon))
                .map(|r| r.points.clone())
                .unwrap_or_default();
            for (index_in_burst, (si, shot)) in burst.iter().enumerate() {
                let damage_indices = damages_by_tick_actor
                    .get(&(shot.tick.get(), shooter.display_key()))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let state = store.player_row(shooter, shot.tick.get());
                let hit = damage_indices.first().map(|di| &damages[*di]);
                let landing_tick = hit.map(|damage| damage.tick);
                let (landing, quality) = match state.as_ref() {
                    Some(state) => landing_point(shot, state, hit, collision, config, &mut scratch),
                    None => (None, Quality::Unknown),
                };
                if landing.is_none() {
                    missing_landing += 1;
                }
                if index_in_burst == 0 {
                    first_point = landing;
                }
                let offset = match (first_point, landing) {
                    (Some(p0), Some(pi)) => {
                        let d = [pi[0] - p0[0], pi[1] - p0[1], pi[2] - p0[2]];
                        [
                            demosight_domain::raycast::dot(d, basis.right),
                            demosight_domain::raycast::dot(d, basis.up),
                        ]
                    }
                    _ => [f32::NAN, f32::NAN],
                };
                let reference_delta = refs
                    .get(index_in_burst)
                    .map(|r| [offset[0] - r[0], offset[1] - r[1]])
                    .filter(|d| d.iter().all(|x| x.is_finite()));
                samples.push(SpraySample {
                    shot_index_in_burst: index_in_burst,
                    tick: shot.tick,
                    offset,
                    reference_delta,
                    landing_tick,
                    source_event_index: *si,
                    quality: if index_in_burst == 0 {
                        Quality::Derived
                    } else {
                        quality
                    },
                });
            }
            let deltas: Vec<f32> = samples
                .iter()
                .filter_map(|s| s.reference_delta)
                .map(|d| d[0].abs().max(d[1].abs()))
                .filter(|v| v.is_finite())
                .collect();
            let max_abs_delta = deltas.iter().copied().reduce(f32::max);
            let mean_abs_delta = if deltas.is_empty() {
                None
            } else {
                Some(deltas.iter().sum::<f32>() / deltas.len() as f32)
            };
            let first = burst
                .first()
                .map(|(_, s)| s.tick)
                .unwrap_or(first_shot.tick);
            let last = burst.last().map(|(_, s)| s.tick).unwrap_or(first_shot.tick);
            out.push(SprayAnalysis {
                round: round_for(rounds, first),
                shooter: shooter.clone(),
                weapon,
                start_tick: first,
                end_tick: last,
                samples,
                max_abs_delta,
                mean_abs_delta,
                reference_source: reference.map(|r| format!("{}:{}", r.name, r.version)),
                source: "weapon_fire+damage/TickStore/raycast+optional_reference".into(),
            });
        }
    }
    if missing_landing > 0 {
        diagnostics.push(AnalysisDiagnostic::warning(
            "SPRAY_LANDING_MISSING",
            None,
            format!("{missing_landing} spray samples have no finite landing point"),
            "spray",
        ));
    }
    out
}
