use crate::config::AnalysisConfig;
use crate::metrics::visibility::valid_eye_height;
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::raycast::{cross, dot, normalize};
use demosight_domain::{PlayerId, RoundInfo, Tick, WorldPoint};

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn angle_degrees(a: [f32; 3], b: [f32; 3]) -> Option<f32> {
    let a = normalize(a)?;
    let b = normalize(b)?;
    let c = cross(a, b);
    Some(
        dot(c, c)
            .sqrt()
            .atan2(dot(a, b).clamp(-1.0, 1.0))
            .to_degrees(),
    )
}

pub fn compute_crosshair_placements(
    store: &TickStore,
    player_order: &[PlayerId],
    rounds: &[RoundInfo],
    visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Vec<CrosshairPlacement> {
    let mut out = Vec::new();
    if visibility.tick_count == 0 || visibility.player_count == 0 {
        return out;
    }
    let mut prev_visible = vec![false; visibility.player_count * visibility.player_count];
    let mut reported = false;
    for tick_index in 0..visibility.tick_count {
        let tick = Tick(visibility.first_tick.get() + tick_index as i32);
        for oi in 0..visibility.player_count {
            for ti in 0..visibility.player_count {
                if oi == ti {
                    continue;
                }
                let pair = visibility.pair_index(oi, ti);
                let vis = visibility.bit(&visibility.visible_bits, tick_index, pair);
                let was = prev_visible[pair];
                prev_visible[pair] = vis;
                if !vis || was {
                    continue;
                }
                let observer = &player_order[oi];
                let target = &player_order[ti];
                let Some(obs) = store.player_row(observer, tick.get()) else {
                    continue;
                };
                let Some(tgt) = store.player_row(target, tick.get()) else {
                    continue;
                };
                let Some(obs_pos) = obs.position else {
                    continue;
                };
                let Some(tgt_pos) = tgt.position else {
                    continue;
                };
                let (obs_h, fallback_obs) = valid_eye_height(obs.eye_height, config);
                let (tgt_h, fallback_tgt) = valid_eye_height(tgt.eye_height, config);
                let eye = obs_pos.offset(0.0, 0.0, obs_h);
                let head = tgt_pos.offset(0.0, 0.0, tgt_h * config.head_anchor_fraction);
                let target_dir = normalize([head.x - eye.x, head.y - eye.y, head.z - eye.z]);
                let angle_deg = target_dir.and_then(|_| {
                    angle_degrees(
                        obs.view.with_punch(obs.punch).forward(),
                        [head.x - eye.x, head.y - eye.y, head.z - eye.z],
                    )
                });
                let angle_raw_deg = target_dir.and_then(|_| {
                    angle_degrees(
                        obs.view.forward(),
                        [head.x - eye.x, head.y - eye.y, head.z - eye.z],
                    )
                });
                if angle_deg.is_none() && !reported {
                    reported = true;
                    diagnostics.push(AnalysisDiagnostic::warning(
                        "CROSSHAIR_MISSING_ANCHOR",
                        Some(tick),
                        "visible pair lacks finite observer/target anchors",
                        "crosshair",
                    ));
                }
                let first_observed = tick_index == 0;
                let _ = fallback_obs || fallback_tgt;
                out.push(CrosshairPlacement {
                    tick,
                    round: round_for(rounds, tick),
                    observer: observer.clone(),
                    target: target.clone(),
                    observer_team: obs.team,
                    target_team: tgt.team,
                    angle_deg,
                    angle_raw_deg,
                    aim: Some(obs.view.with_punch(obs.punch).forward()),
                    target_dir,
                    observer_eye: Some(eye),
                    target_head_anchor: Some(head),
                    first_observed,
                    source: "visibility_transition+view.with_punch+head_anchor".into(),
                    quality: Quality::AnchorApprox,
                });
            }
        }
    }
    let _: Option<WorldPoint> = None;
    out
}
