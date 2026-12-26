use crate::config::AnalysisConfig;
use crate::metrics::duel::priority_index;
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{DemoEvent, PlayerId, RoundInfo, Team, Tick};

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn add_evidence(v: &mut Vec<usize>, i: usize) {
    if !v.contains(&i) {
        v.push(i);
    }
}

fn start_side() -> DuelSideSummary {
    DuelSideSummary {
        first_seen_tick: None,
        first_mutual_seen_tick: None,
        first_shot_tick: None,
        first_damage_tick: None,
        first_shot_under_limit: None,
        crosshair_angle_deg: None,
        reaction_ms: None,
        evidence_event_indices: Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_engagements(
    store: &TickStore,
    player_order: &[PlayerId],
    rounds: &[RoundInfo],
    shots: &[DemoEvent],
    damages: &[DemoEvent],
    kills: &[DemoEvent],
    visibility: &VisibilityTimeline,
    crosshair: &[CrosshairPlacement],
    reactions: &[ReactionTime],
    counter_strafes: &[CounterStrafeSample],
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Vec<EngagementAnalysis> {
    let idle_ticks = (config.idle_window_seconds * store.tick_rate)
        .round()
        .max(1.0) as i32;
    let mut out = Vec::new();
    if visibility.tick_count == 0 {
        return out;
    }
    let n = player_order.len();
    fn pair_event(event: &DemoEvent, a_key: &str, b_key: &str) -> bool {
        let a = event.actor.as_ref().map(PlayerId::display_key);
        let t = event.target.as_ref().map(PlayerId::display_key);
        (a.as_deref() == Some(a_key) && t.as_deref() == Some(b_key))
            || (a.as_deref() == Some(b_key) && t.as_deref() == Some(a_key))
    }
    fn shot_by_actor(shot: &DemoEvent, a_key: &str, b_key: &str) -> bool {
        shot.actor
            .as_ref()
            .is_some_and(|actor| actor.display_key() == a_key || actor.display_key() == b_key)
    }
    let mut shots_by_tick: std::collections::HashMap<i32, Vec<usize>> =
        std::collections::HashMap::new();
    for (i, s) in shots.iter().enumerate() {
        shots_by_tick.entry(s.tick.get()).or_default().push(i);
    }
    let mut damages_by_tick: std::collections::HashMap<i32, Vec<usize>> =
        std::collections::HashMap::new();
    for (i, d) in damages.iter().enumerate() {
        damages_by_tick.entry(d.tick.get()).or_default().push(i);
    }
    let mut kills_by_tick: std::collections::HashMap<i32, Vec<usize>> =
        std::collections::HashMap::new();
    for (i, k) in kills.iter().enumerate() {
        kills_by_tick.entry(k.tick.get()).or_default().push(i);
    }
    for ai in 0..n {
        for bi in (ai + 1)..n {
            let pa = &player_order[ai];
            let pb = &player_order[bi];
            let key_a = pa.display_key();
            let key_b = pb.display_key();
            let mut active: Option<(usize, usize, i32)> = None;
            let mut first_seen_before: [Option<usize>; 2] = [None, None];
            let mut tracked_round: Option<i32> = None;
            let mut tick_iter = 0usize;
            while tick_iter < visibility.tick_count {
                let tick_index = tick_iter;
                tick_iter += 1;
                let tick = Tick(visibility.first_tick.get() + tick_index as i32);
                let round = round_for(rounds, tick);
                let Some(sa) = store.player_row(pa, tick.get()) else {
                    if let Some((start_idx, last_idx, start_round)) = active.take() {
                        let reason = if round_for(
                            rounds,
                            Tick(visibility.first_tick.get() + start_idx as i32),
                        ) != round
                        {
                            EngagementEndReason::RoundEnd
                        } else {
                            EngagementEndReason::Death
                        };
                        out.push(build_engagement(
                            start_idx,
                            last_idx,
                            reason,
                            start_round,
                            ai,
                            bi,
                            first_seen_before,
                            player_order,
                            store,
                            shots,
                            damages,
                            kills,
                            crosshair,
                            reactions,
                            counter_strafes,
                            visibility,
                            config,
                            diagnostics,
                        ));
                    }
                    first_seen_before = [None, None];
                    continue;
                };
                let Some(sb) = store.player_row(pb, tick.get()) else {
                    if let Some((start_idx, last_idx, start_round)) = active.take() {
                        let reason = if round_for(
                            rounds,
                            Tick(visibility.first_tick.get() + start_idx as i32),
                        ) != round
                        {
                            EngagementEndReason::RoundEnd
                        } else {
                            EngagementEndReason::Death
                        };
                        out.push(build_engagement(
                            start_idx,
                            last_idx,
                            reason,
                            start_round,
                            ai,
                            bi,
                            first_seen_before,
                            player_order,
                            store,
                            shots,
                            damages,
                            kills,
                            crosshair,
                            reactions,
                            counter_strafes,
                            visibility,
                            config,
                            diagnostics,
                        ));
                    }
                    first_seen_before = [None, None];
                    continue;
                };
                let hostile = matches!(
                    (sa.team, sb.team),
                    (Team::Terrorist, Team::CounterTerrorist)
                        | (Team::CounterTerrorist, Team::Terrorist)
                );
                // Close at a round/half boundary before considering any event
                // in the new round. A missing round bucket (0) is not a round
                // change by itself. A missing player row before a round change
                // is handled by the `continue` above, so also compare start
                // round to the current round when data is missing.
                let round_changed = tracked_round.is_some_and(|prev| prev != round)
                    || active.is_some_and(|(start_idx, _, _)| {
                        round_for(rounds, Tick(visibility.first_tick.get() + start_idx as i32))
                            != round
                    });
                tracked_round = Some(round);
                if round_changed && let Some((start_idx, _last_idx, start_round)) = active.take() {
                    out.push(build_engagement(
                        start_idx,
                        tick_index.saturating_sub(1).max(start_idx),
                        EngagementEndReason::RoundEnd,
                        start_round,
                        ai,
                        bi,
                        first_seen_before,
                        player_order,
                        store,
                        shots,
                        damages,
                        kills,
                        crosshair,
                        reactions,
                        counter_strafes,
                        visibility,
                        config,
                        diagnostics,
                    ));
                    first_seen_before = [None, None];
                } else if round_changed {
                    first_seen_before = [None, None];
                }
                let alive = sa.alive && sb.alive && hostile;
                if !alive {
                    if let Some((start_idx, _, start_round)) = active.take() {
                        out.push(build_engagement(
                            start_idx,
                            tick_index,
                            EngagementEndReason::Death,
                            start_round,
                            ai,
                            bi,
                            first_seen_before,
                            player_order,
                            store,
                            shots,
                            damages,
                            kills,
                            crosshair,
                            reactions,
                            counter_strafes,
                            visibility,
                            config,
                            diagnostics,
                        ));
                    }
                    first_seen_before = [None, None];
                    continue;
                }
                if active.is_none() {
                    if visibility.visible(tick_index, ai, bi) && first_seen_before[0].is_none() {
                        first_seen_before[0] = Some(tick_index);
                    }
                    if visibility.visible(tick_index, bi, ai) && first_seen_before[1].is_none() {
                        first_seen_before[1] = Some(tick_index);
                    }
                }
                let mutual = visibility.visible(tick_index, ai, bi)
                    && visibility.visible(tick_index, bi, ai);
                let tick_shots = shots_by_tick
                    .get(&tick.get())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let tick_damages = damages_by_tick
                    .get(&tick.get())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let tick_kills = kills_by_tick
                    .get(&tick.get())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let shot_here = tick_shots
                    .iter()
                    .any(|i| shot_by_actor(&shots[*i], &key_a, &key_b));
                let damage_here = tick_damages
                    .iter()
                    .any(|i| pair_event(&damages[*i], &key_a, &key_b));
                let kill_here = tick_kills
                    .iter()
                    .any(|i| pair_event(&kills[*i], &key_a, &key_b));
                let visible_here = visibility.visible(tick_index, ai, bi)
                    || visibility.visible(tick_index, bi, ai);
                let interaction = visible_here || shot_here || damage_here || kill_here;

                if active.is_none() && (mutual || shot_here) {
                    active = Some((tick_index, tick_index, round));
                }
                if let Some((start_idx, last_interaction, start_round)) = active {
                    let idle_gap = tick_index.saturating_sub(last_interaction);
                    if idle_gap > idle_ticks as usize {
                        out.push(build_engagement(
                            start_idx,
                            last_interaction,
                            EngagementEndReason::IdleTimeout,
                            start_round,
                            ai,
                            bi,
                            first_seen_before,
                            player_order,
                            store,
                            shots,
                            damages,
                            kills,
                            crosshair,
                            reactions,
                            counter_strafes,
                            visibility,
                            config,
                            diagnostics,
                        ));
                        active = None;
                        first_seen_before = [None, None];
                        // The tick that ended the previous engagement can
                        // itself start a new one (shot/mutual sight).
                        if mutual || shot_here {
                            active = Some((tick_index, tick_index, round));
                        }
                    } else if interaction {
                        active = Some((start_idx, tick_index, start_round));
                    }
                }
                if let Some((start_idx, _, start_round)) = active
                    && kill_here
                {
                    out.push(build_engagement(
                        start_idx,
                        tick_index,
                        EngagementEndReason::Death,
                        start_round,
                        ai,
                        bi,
                        first_seen_before,
                        player_order,
                        store,
                        shots,
                        damages,
                        kills,
                        crosshair,
                        reactions,
                        counter_strafes,
                        visibility,
                        config,
                        diagnostics,
                    ));
                    active = None;
                    first_seen_before = [None, None];
                }
            }
            if let Some((start_idx, last_interaction, start_round)) = active {
                let end_reason = if last_interaction + 1 < visibility.tick_count {
                    let last_tick = Tick(visibility.first_tick.get() + last_interaction as i32);
                    let next_tick = Tick(last_tick.get() + 1);
                    let last_round = round_for(rounds, last_tick);
                    let next_round = round_for(rounds, next_tick);
                    if last_round != 0 && last_round != next_round {
                        EngagementEndReason::RoundEnd
                    } else {
                        EngagementEndReason::DataEnd
                    }
                } else {
                    EngagementEndReason::DataEnd
                };
                out.push(build_engagement(
                    start_idx,
                    last_interaction,
                    end_reason,
                    start_round,
                    ai,
                    bi,
                    first_seen_before,
                    player_order,
                    store,
                    shots,
                    damages,
                    kills,
                    crosshair,
                    reactions,
                    counter_strafes,
                    visibility,
                    config,
                    diagnostics,
                ));
            }
        }
    }
    out
}

/// What the winner had over the loser, strongest first, and whether an event the ranking depends
/// on happened to both in the same tick. Being first means earlier than the opponent, or that the
/// opponent never did it.
pub(crate) fn winner_advantages(
    winner: &DuelSideSummary,
    loser: &DuelSideSummary,
    crosshair_edge_degrees: f32,
) -> (Vec<WinReason>, bool) {
    let mut reasons = Vec::new();
    let mut ambiguous = false;
    for (reason, own, other) in [
        (
            WinReason::FirstDamage,
            winner.first_damage_tick,
            loser.first_damage_tick,
        ),
        (
            WinReason::FirstSeen,
            winner.first_seen_tick,
            loser.first_seen_tick,
        ),
        (
            WinReason::FirstShot,
            winner.first_shot_tick,
            loser.first_shot_tick,
        ),
    ] {
        match (own, other) {
            (Some(own), Some(other)) if own == other => ambiguous |= reasons.is_empty(),
            (Some(own), Some(other)) if own > other => {}
            (Some(_), _) => reasons.push(reason),
            (None, _) => {}
        }
    }
    if winner.first_shot_under_limit == Some(true) && loser.first_shot_under_limit != Some(true) {
        reasons.push(WinReason::FirstShotAccurate);
    }
    if let (Some(own), Some(other)) = (winner.crosshair_angle_deg, loser.crosshair_angle_deg)
        && other - own >= crosshair_edge_degrees
    {
        reasons.push(WinReason::CrosshairAdvantage);
    }
    reasons.sort_by_key(|reason| priority_index(*reason));
    (reasons, ambiguous)
}

#[allow(clippy::too_many_arguments)]
fn build_engagement(
    start_idx: usize,
    end_idx: usize,
    end_reason: EngagementEndReason,
    round: i32,
    ai: usize,
    bi: usize,
    seen_before: [Option<usize>; 2],
    player_order: &[PlayerId],
    store: &TickStore,
    shots: &[DemoEvent],
    damages: &[DemoEvent],
    kills: &[DemoEvent],
    crosshair: &[CrosshairPlacement],
    reactions: &[ReactionTime],
    counter_strafes: &[CounterStrafeSample],
    visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> EngagementAnalysis {
    let pa = &player_order[ai];
    let pb = &player_order[bi];
    let start_tick = Tick(visibility.first_tick.get() + start_idx as i32);
    let end_tick = Tick(visibility.first_tick.get() + end_idx as i32);
    let sa = store
        .player_row(pa, start_tick.get())
        .map(|s| s.team)
        .unwrap_or(Team::Unknown);
    let sb = store
        .player_row(pb, start_tick.get())
        .map(|s| s.team)
        .unwrap_or(Team::Unknown);
    let mut side_a = start_side();
    let mut side_b = start_side();
    let mut evidence = Vec::new();
    // A side's first sighting may predate the first mutual sighting that
    // started the engagement (documented in metrics.md).
    side_a.first_seen_tick =
        seen_before[0].map(|idx| Tick(visibility.first_tick.get() + idx as i32));
    side_b.first_seen_tick =
        seen_before[1].map(|idx| Tick(visibility.first_tick.get() + idx as i32));
    for tick_idx in start_idx..=end_idx {
        let tick = Tick(visibility.first_tick.get() + tick_idx as i32);
        if side_a.first_seen_tick.is_none() && visibility.visible(tick_idx, ai, bi) {
            side_a.first_seen_tick = Some(tick);
        }
        if side_b.first_seen_tick.is_none() && visibility.visible(tick_idx, bi, ai) {
            side_b.first_seen_tick = Some(tick);
        }
        if side_a.first_mutual_seen_tick.is_none()
            && visibility.visible(tick_idx, ai, bi)
            && visibility.visible(tick_idx, bi, ai)
        {
            side_a.first_mutual_seen_tick = Some(tick);
            side_b.first_mutual_seen_tick = Some(tick);
        }
    }
    for (si, shot) in shots.iter().enumerate() {
        if shot.tick < start_tick || shot.tick > end_tick {
            continue;
        }
        if shot.actor.as_ref() == Some(pa) && side_a.first_shot_tick.is_none() {
            side_a.first_shot_tick = Some(shot.tick);
            add_evidence(&mut side_a.evidence_event_indices, si);
            add_evidence(&mut evidence, si);
        } else if shot.actor.as_ref() == Some(pb) && side_b.first_shot_tick.is_none() {
            side_b.first_shot_tick = Some(shot.tick);
            add_evidence(&mut side_b.evidence_event_indices, si);
            add_evidence(&mut evidence, si);
        }
    }
    for (di, damage) in damages.iter().enumerate() {
        if damage.tick < start_tick || damage.tick > end_tick {
            continue;
        }
        let from_a = damage.actor.as_ref() == Some(pa) && damage.target.as_ref() == Some(pb);
        let from_b = damage.actor.as_ref() == Some(pb) && damage.target.as_ref() == Some(pa);
        if from_a && side_a.first_damage_tick.is_none() {
            side_a.first_damage_tick = Some(damage.tick);
            add_evidence(&mut side_a.evidence_event_indices, di);
        } else if from_b && side_b.first_damage_tick.is_none() {
            side_b.first_damage_tick = Some(damage.tick);
            add_evidence(&mut side_b.evidence_event_indices, di);
        }
    }
    let mut winner = None;
    let mut end = end_reason;
    for kill in kills {
        if kill.tick < start_tick || kill.tick > end_tick {
            continue;
        }
        let a_kills_b = kill.actor.as_ref() == Some(pa) && kill.target.as_ref() == Some(pb);
        let b_kills_a = kill.actor.as_ref() == Some(pb) && kill.target.as_ref() == Some(pa);
        if a_kills_b {
            winner = Some(pa.clone());
            end = EngagementEndReason::Death;
        } else if b_kills_a {
            winner = Some(pb.clone());
            end = EngagementEndReason::Death;
        }
    }
    for reaction in reactions {
        if reaction.observer == *pa
            && reaction.target == *pb
            && reaction.onset_tick >= start_tick
            && reaction.shot_tick <= end_tick
        {
            side_a.reaction_ms = Some(reaction.reaction_ms);
            add_evidence(
                &mut side_a.evidence_event_indices,
                reaction.source_event_index,
            );
        }
        if reaction.observer == *pb
            && reaction.target == *pa
            && reaction.onset_tick >= start_tick
            && reaction.shot_tick <= end_tick
        {
            side_b.reaction_ms = Some(reaction.reaction_ms);
            add_evidence(
                &mut side_b.evidence_event_indices,
                reaction.source_event_index,
            );
        }
    }
    for placement in crosshair {
        if placement.observer == *pa
            && placement.target == *pb
            && placement.tick >= start_tick
            && placement.tick <= end_tick
        {
            side_a.crosshair_angle_deg = placement.angle_deg;
        }
        if placement.observer == *pb
            && placement.target == *pa
            && placement.tick >= start_tick
            && placement.tick <= end_tick
        {
            side_b.crosshair_angle_deg = placement.angle_deg;
        }
    }
    for cs in counter_strafes {
        if cs.player == *pa && side_a.first_shot_tick == Some(cs.tick) {
            side_a.first_shot_under_limit = cs.over_limit.map(|v| !v);
        }
        if cs.player == *pb && side_b.first_shot_tick == Some(cs.tick) {
            side_b.first_shot_under_limit = cs.over_limit.map(|v| !v);
        }
    }
    let sides = if winner.as_ref() == Some(pa) {
        Some((&side_a, &side_b))
    } else if winner.as_ref() == Some(pb) {
        Some((&side_b, &side_a))
    } else {
        None
    };
    let (primary, alternatives, ambiguous) = match sides {
        Some((winner, loser)) => {
            let (mut reasons, ambiguous) =
                winner_advantages(winner, loser, config.crosshair_advantage_edge_degrees);
            if reasons.is_empty() {
                reasons.push(WinReason::Other);
            }
            let primary = reasons.remove(0);
            (primary, reasons, ambiguous)
        }
        None => (WinReason::Unresolved, Vec::new(), false),
    };
    let confidence = if winner.is_none() || ambiguous {
        0.5
    } else if primary == WinReason::Unresolved {
        0.4
    } else {
        0.85
    };
    if ambiguous {
        diagnostics.push(AnalysisDiagnostic::warning(
            "DUEL_ATTRIBUTION_AMBIGUOUS",
            Some(end_tick),
            format!(
                "pair {} vs {} has tied/ambiguous first events",
                pa.display_key(),
                pb.display_key()
            ),
            "engagement",
        ));
    }
    EngagementAnalysis {
        round,
        player_a: pa.clone(),
        player_b: pb.clone(),
        team_a: sa,
        team_b: sb,
        start_tick,
        end_tick,
        end_reason: end,
        winner,
        primary_reason: primary,
        side_a,
        side_b,
        evidence_event_indices: evidence,
        alternatives,
        confidence,
        ambiguous,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(seen: Option<i32>, shot: Option<i32>, damage: Option<i32>) -> DuelSideSummary {
        DuelSideSummary {
            first_seen_tick: seen.map(Tick),
            first_shot_tick: shot.map(Tick),
            first_damage_tick: damage.map(Tick),
            ..start_side()
        }
    }

    #[test]
    fn a_reason_needs_to_be_earlier_than_the_opponent() {
        // The loser saw, shot and hit first, and still lost.
        let winner = side(Some(10), Some(20), Some(30));
        let loser = side(Some(5), Some(12), Some(12));
        assert_eq!(winner_advantages(&winner, &loser, 5.0), (vec![], false));
        assert_eq!(
            winner_advantages(&loser, &winner, 5.0).0,
            [
                WinReason::FirstDamage,
                WinReason::FirstSeen,
                WinReason::FirstShot
            ]
        );
        let unaware = side(None, None, None);
        assert_eq!(
            winner_advantages(&winner, &unaware, 5.0).0[0],
            WinReason::FirstDamage
        );
    }

    #[test]
    fn a_tie_moves_on_to_the_next_reason_and_is_marked() {
        let mut winner = side(Some(5), Some(20), Some(30));
        let mut loser = side(Some(9), Some(20), Some(30));
        let (reasons, ambiguous) = winner_advantages(&winner, &loser, 5.0);
        assert_eq!((reasons, ambiguous), (vec![WinReason::FirstSeen], true));
        // A tie below the deciding reason does not matter.
        winner.first_damage_tick = Some(Tick(29));
        assert!(!winner_advantages(&winner, &loser, 5.0).1);
        winner = side(None, None, None);
        winner.first_shot_under_limit = Some(true);
        winner.crosshair_angle_deg = Some(1.0);
        loser = side(None, None, None);
        loser.crosshair_angle_deg = Some(6.0);
        assert_eq!(
            winner_advantages(&winner, &loser, 5.0).0,
            [WinReason::FirstShotAccurate, WinReason::CrosshairAdvantage]
        );
    }
}
