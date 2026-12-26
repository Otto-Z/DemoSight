use crate::config::AnalysisConfig;
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{DemoEvent, PlayerId, RoundInfo, Tick};

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn opt_u64(v: Option<&serde_json::Value>) -> Option<u64> {
    v.and_then(|x| x.as_u64())
}
fn opt_i32(v: Option<&serde_json::Value>) -> Option<i32> {
    v.and_then(|x| x.as_i64())
        .and_then(|x| i32::try_from(x).ok())
}
fn flag(v: Option<&serde_json::Value>) -> Option<bool> {
    v.and_then(|x| x.as_bool())
}

fn side_label(team: demosight_domain::Team) -> Option<&'static str> {
    match team {
        demosight_domain::Team::Terrorist => Some("terrorist"),
        demosight_domain::Team::CounterTerrorist => Some("counter-terrorist"),
        _ => None,
    }
}

fn team_of_kill(
    store: &TickStore,
    kill: &DemoEvent,
    actor: bool,
) -> Option<demosight_domain::Team> {
    let player = if actor {
        kill.actor.as_ref()?
    } else {
        kill.target.as_ref()?
    };
    store
        .player_row(player, kill.tick.get())
        .map(|row| row.team)
        .filter(|team| side_label(*team).is_some())
}

/// AWPY 3.7.0 `trade_pairs` semantics:
/// - death is visited in ascending tick order (input order breaks ties);
/// - the revenge kill must have a strictly later tick and be within
///   `window_ticks` inclusive (`delta <= window`);
/// - the revenge victim must be the killer of the death;
/// - the revenge attacker side must equal the death victim's side;
/// - each death and each revenge kill can be used at most once;
/// - a kill can itself be a traded death and a revenge kill at the same time.
///
/// Returns `(death_index, revenge_index)` in original input indices.
fn fallback_trade_pairs(
    store: &TickStore,
    rounds: &[RoundInfo],
    kills: &[DemoEvent],
    window_ticks: i32,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let mut used_revenge = vec![false; kills.len()];
    let mut order: Vec<usize> = (0..kills.len()).collect();
    order.sort_by_key(|&i| (kills[i].tick, i));
    for (pos, &death_idx) in order.iter().enumerate() {
        let death = &kills[death_idx];
        let Some(killer) = death.actor.as_ref() else {
            continue;
        };
        let Some(victim_side) = team_of_kill(store, death, false) else {
            continue;
        };
        let Some(victim_side_label) = side_label(victim_side) else {
            continue;
        };
        for &revenge_idx in &order[pos + 1..] {
            let revenge = &kills[revenge_idx];
            let delta = revenge.tick.get() - death.tick.get();
            if delta > window_ticks {
                break;
            }
            if used_revenge[revenge_idx] || revenge.tick <= death.tick {
                continue;
            }
            if round_for(rounds, death.tick) != round_for(rounds, revenge.tick) {
                continue;
            }
            let victim_matches = revenge
                .target
                .as_ref()
                .is_some_and(|victim| victim == killer);
            let attacker_matches = team_of_kill(store, revenge, true)
                .and_then(side_label)
                .is_some_and(|side| side == victim_side_label);
            if victim_matches && attacker_matches {
                used_revenge[revenge_idx] = true;
                pairs.push((death_idx, revenge_idx));
                break;
            }
        }
    }
    if pairs.is_empty() && kills.len() >= 2 {
        diagnostics.push(AnalysisDiagnostic::info(
            "TRADE_FALLBACK_NO_MATCH",
            None,
            format!(
                "computed fallback examined {} kills in {} tick window and found no qualifying trade",
                kills.len(),
                window_ticks
            ),
            "trade",
        ));
    }
    pairs
}

pub fn compute_trades(
    store: &TickStore,
    rounds: &[RoundInfo],
    kills: &[DemoEvent],
    _visibility: &VisibilityTimeline,
    _player_order: &[PlayerId],
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> TradeAnalysis {
    let window_ticks = (config.trade_window_seconds * store.tick_rate).round() as i32;
    let mut out = TradeAnalysis {
        records: Vec::with_capacity(kills.len()),
        traded_deaths: 0,
        revenge_kills: 0,
        fallback_count: 0,
        window_ticks,
    };

    // A kill is AWPY-tagged when either flag field is present. Missing flags
    // are reconstructed with the same published awpy 3.7.0 semantics and
    // explicitly marked `computed_fallback`.
    let mut missing_flags = Vec::new();
    for (i, kill) in kills.iter().enumerate() {
        let has_flags =
            kill.extra.get("is_trade").is_some() || kill.extra.get("victim_traded").is_some();
        if !has_flags {
            missing_flags.push(i);
        }
    }
    let fallback_pairs = if missing_flags.is_empty() {
        Vec::new()
    } else {
        fallback_trade_pairs(store, rounds, kills, window_ticks, diagnostics)
    };
    let mut fallback_is_trade = vec![false; kills.len()];
    let mut fallback_victim_traded = vec![false; kills.len()];
    let mut fallback_death_tick: Vec<Option<Tick>> = vec![None; kills.len()];
    let mut fallback_traded_steamid: Vec<Option<u64>> = vec![None; kills.len()];
    for (death_idx, revenge_idx) in &fallback_pairs {
        if missing_flags.contains(death_idx) {
            fallback_victim_traded[*death_idx] = true;
        }
        if missing_flags.contains(revenge_idx) {
            fallback_is_trade[*revenge_idx] = true;
            fallback_death_tick[*revenge_idx] = Some(kills[*death_idx].tick);
            fallback_traded_steamid[*revenge_idx] =
                kills[*death_idx].target.as_ref().and_then(|p| p.steam_id);
        }
    }

    for (i, kill) in kills.iter().enumerate() {
        let has_flags =
            kill.extra.get("is_trade").is_some() || kill.extra.get("victim_traded").is_some();
        let rawi_is_trade = flag(kill.extra.get("is_trade"));
        let raw_victim_traded = flag(kill.extra.get("victim_traded"));
        let raw_traded_death_tick = opt_i32(kill.extra.get("traded_death_tick"));
        let raw_traded_steamid = opt_u64(kill.extra.get("traded_steamid"));
        let source = if has_flags {
            kill.extra
                .get("trade_source")
                .and_then(|v| v.as_str())
                .unwrap_or("awpy_trade_flags")
                .to_string()
        } else {
            out.fallback_count += 1;
            diagnostics.push(AnalysisDiagnostic::warning(
                "TRADE_FLAGS_MISSING",
                Some(kill.tick),
                format!(
                    "kill #{i} has no awpy trade flags; using computed_fallback with awpy-compatible window/team semantics"
                ),
                "trade",
            ));
            "computed_fallback".to_string()
        };
        let is_trade = rawi_is_trade.unwrap_or(fallback_is_trade[i]);
        let victim_traded = raw_victim_traded.unwrap_or(fallback_victim_traded[i]);
        let traded_death_tick = raw_traded_death_tick.map(Tick).or(fallback_death_tick[i]);
        let traded_steamid = raw_traded_steamid.or(fallback_traded_steamid[i]);
        if is_trade {
            out.revenge_kills += 1;
        }
        if victim_traded {
            out.traded_deaths += 1;
        }
        let round = round_for(rounds, kill.tick);
        let delay_ticks = traded_death_tick.map(|dt| kill.tick.get() - dt.get());
        let delay_ms = delay_ticks.map(|d| d as f32 * 1000.0 / store.tick_rate);
        out.records.push(TradeRecord {
            tick: kill.tick,
            round,
            victim: kill.target.clone(),
            killer: kill.actor.clone(),
            revenger: if is_trade { kill.actor.clone() } else { None },
            traded_victim: traded_steamid.map(|s| PlayerId::new(Some(s), None)),
            victim_traded,
            is_trade,
            traded_death_tick,
            trade_delay_ticks: delay_ticks,
            trade_delay_ms: delay_ms,
            source_event_index: i,
            source: source.clone(),
            quality: match source.as_str() {
                "awpy_trade_flags" => Quality::ExactRaw,
                "computed_fallback" => Quality::Derived,
                _ => Quality::Unknown,
            },
        });
    }
    out
}
