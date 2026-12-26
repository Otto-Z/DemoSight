use crate::config::AnalysisConfig;
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{DemoEvent, PlayerId, RoundInfo, Tick};
use std::collections::HashMap;

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

pub fn is_gun(weapon: &str) -> bool {
    let w = weapon.to_ascii_lowercase();
    !(w.contains("knife")
        || w.contains("bayonet")
        || w.ends_with("c4")
        || w.contains("grenade")
        || w.contains("molotov")
        || w.contains("incendiary")
        || w.contains("flashbang")
        || w.contains("smoke")
        || w.contains("decoy"))
}

#[allow(clippy::too_many_arguments)]
pub fn compute_reaction_times(
    store: &TickStore,
    player_order: &[PlayerId],
    rounds: &[RoundInfo],
    shots: &[DemoEvent],
    visibility: &VisibilityTimeline,
    _config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Vec<ReactionTime> {
    let mut out = Vec::new();
    if visibility.tick_count == 0 || visibility.player_count == 0 {
        return out;
    }
    let mut shots_by_actor: HashMap<String, Vec<(usize, &DemoEvent)>> = HashMap::new();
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
        shots_by_actor
            .entry(actor.display_key())
            .or_default()
            .push((si, shot));
    }
    for list in shots_by_actor.values_mut() {
        list.sort_by_key(|(si, s)| (s.tick, *si));
    }
    let saw_gun = shots_by_actor.values().any(|v| !v.is_empty());
    for oi in 0..player_order.len() {
        let observer = &player_order[oi];
        let Some(oi_idx) = store.player_index(observer) else {
            continue;
        };
        let actor_shots = shots_by_actor
            .get(&observer.display_key())
            .cloned()
            .unwrap_or_default();
        for ti in 0..player_order.len() {
            if oi == ti {
                continue;
            }
            let Some(ti_idx) = store.player_index(&player_order[ti]) else {
                continue;
            };
            let mut episode_start: Option<usize> = None;
            let mut episode_end: Option<usize> = None;
            let flush = |start: usize, end: usize, out: &mut Vec<ReactionTime>| {
                let onset_tick = Tick(visibility.first_tick.get() + start as i32);
                if !actor_shots.is_empty() {
                    let end_tick = visibility.first_tick.get() + end as i32;
                    let found = actor_shots.iter().find(|(_, shot)| {
                        shot.tick.get() >= onset_tick.get() && shot.tick.get() <= end_tick
                    });
                    if let Some((si, shot)) = found {
                        let shot_index =
                            usize::try_from(shot.tick.get() - visibility.first_tick.get())
                                .unwrap_or(usize::MAX);
                        if shot_index < visibility.tick_count
                            && visibility.visible(shot_index, oi, ti)
                        {
                            let mut candidates = 0usize;
                            for tj in 0..player_order.len() {
                                if tj != oi && visibility.visible(start, oi, tj) {
                                    candidates += 1;
                                }
                            }
                            out.push(ReactionTime {
                                onset_tick,
                                shot_tick: shot.tick,
                                round: round_for(rounds, onset_tick),
                                observer: observer.clone(),
                                target: player_order[ti].clone(),
                                reaction_ms: (shot.tick.get() - onset_tick.get()) as f32 * 1000.0
                                    / store.tick_rate,
                                candidate_target_count: candidates.max(1),
                                ambiguous: candidates > 1,
                                weapon: shot.weapon.clone().unwrap_or_default(),
                                source_event_index: *si,
                                source: "visibility_onset+weapon_fire".into(),
                                quality: Quality::Derived,
                            });
                        }
                    }
                }
            };
            for tick_index in 0..visibility.tick_count {
                let row = visibility.first_tick.get() + tick_index as i32;
                let alive = store.players[oi_idx]
                    .alive
                    .get(tick_index)
                    .copied()
                    .unwrap_or(false)
                    && store.players[ti_idx]
                        .alive
                        .get(tick_index)
                        .copied()
                        .unwrap_or(false);
                let vis = alive && visibility.visible(tick_index, oi, ti);
                if vis {
                    if episode_start.is_none() {
                        episode_start = Some(tick_index);
                    }
                    episode_end = Some(tick_index);
                } else if let (Some(s), Some(e)) = (episode_start.take(), episode_end.take()) {
                    flush(s, e, &mut out);
                }
                let _ = row;
            }
            if let (Some(s), Some(e)) = (episode_start, episode_end) {
                flush(s, e, &mut out);
            }
        }
    }
    if !saw_gun && !shots.is_empty() {
        diagnostics.push(AnalysisDiagnostic::warning(
            "NO_GUN_SHOTS",
            None,
            "shots present but none were recognized as gun fire",
            "reaction",
        ));
    }
    out
}
