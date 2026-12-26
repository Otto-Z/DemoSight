//! Diagnostic probe for B3 round and bomb clocks.
//!
//! This example is read-only: it opens local demo files through `awpy` and
//! prints the timing fields used by the HUD model. It never launches or
//! inspects the CS2 process and never writes to the demo directory.

use awpy::Parser as AwpyParser;
use pbdems2::PropertyFilter;
use pbdems2::entity::{Entity, EntityContainer, FieldValue};
use std::path::PathBuf;

fn find<'a>(entities: &'a EntityContainer, class: &str) -> Option<&'a Entity> {
    entities
        .iter()
        .map(|(_, entity)| entity)
        .find(|entity| entity.active && entity.class_name.as_ref() == class)
}

fn value<'a>(
    entity: &'a Entity,
    serializer: Option<&pbdems2::entity::Serializer>,
    path: &str,
) -> Option<&'a FieldValue> {
    let key = serializer?.resolve_field_key(path)?;
    entity.fields.get(&key)
}

fn as_f32(value: Option<&FieldValue>) -> Option<f32> {
    match value {
        Some(FieldValue::F32(value)) => Some(*value),
        Some(FieldValue::I32(value)) => Some(*value as f32),
        Some(FieldValue::I64(value)) => Some(*value as f32),
        Some(FieldValue::U32(value)) => Some(*value as f32),
        Some(FieldValue::U64(value)) => Some(*value as f32),
        _ => None,
    }
}

fn as_i64(value: Option<&FieldValue>) -> Option<i64> {
    match value {
        Some(FieldValue::I32(value)) => Some(i64::from(*value)),
        Some(FieldValue::I64(value)) => Some(*value),
        Some(FieldValue::U32(value)) => Some(i64::from(*value)),
        Some(FieldValue::U64(value)) => i64::try_from(*value).ok(),
        _ => None,
    }
}

fn as_bool(value: Option<&FieldValue>) -> Option<bool> {
    match value {
        Some(FieldValue::Bool(value)) => Some(*value),
        _ => None,
    }
}

fn main() {
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if paths.is_empty() {
        eprintln!("usage: clock_probe <demo.dem> [...]");
        std::process::exit(2);
    }
    for path in paths {
        probe(&path);
    }
}

fn probe(path: &std::path::Path) {
    let parser = AwpyParser::from_file(path).expect("open demo");
    let init = parser.parse_init().expect("parse init");
    let tick_rate = 1.0_f32 / init.tick_interval();
    let classes: Vec<(String, Vec<String>)> = vec![
        (
            "CCSGameRulesProxy".into(),
            vec![
                "m_pGameRules.m_iRoundTime",
                "m_pGameRules.m_fRoundStartTime",
                "m_pGameRules.m_flGameStartTime",
                "m_pGameRules.m_bFreezePeriod",
                "m_pGameRules.m_bBombPlanted",
                "m_pGameRules.m_nRoundStartCount",
                "m_pGameRules.m_nRoundEndCount",
                "m_pGameRules.m_iRoundStartRoundNumber",
                "m_pGameRules.m_totalRoundsPlayed",
                "m_pGameRules.m_bWarmupPeriod",
                "m_pGameRules.m_iFreezeTime",
                "m_pGameRules.m_flRestartRoundTime",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "CCSPlayerController".into(),
            vec!["m_iMVPs", "m_steamID"]
                .into_iter()
                .map(String::from)
                .collect(),
        ),
        (
            "CPlantedC4".into(),
            vec![
                "m_bBombTicking",
                "m_flC4Blow",
                "m_flTimerLength",
                "m_nBombSite",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
    ];
    let filter = PropertyFilter::new(init.serializers(), classes);
    let mut mvp_last: std::collections::BTreeMap<u64, i64> = std::collections::BTreeMap::new();
    let mut mvp_max: std::collections::BTreeMap<u64, i64> = std::collections::BTreeMap::new();
    let mut mvp_start: Option<std::collections::BTreeMap<u64, i64>> = None;
    let mut mvp_changes: Vec<(i32, std::collections::BTreeMap<u64, i64>)> = Vec::new();
    let mut mvp_last_seen: Option<std::collections::BTreeMap<u64, i64>> = None;
    let mut ticks = 0usize;
    let mut live_samples = 0usize;
    let mut round_min = f32::INFINITY;
    let mut round_max = f32::NEG_INFINITY;
    let mut c4_samples = 0usize;
    let mut c4_min = f32::INFINITY;
    let mut c4_max = f32::NEG_INFINITY;
    let mut c4_negative = 0usize;
    let mut c4_max_delta = 0.0_f32;
    let mut base_game_start: Option<f32> = None;
    let mut last_freeze: Option<bool> = None;
    let mut first_round_ticks: Vec<(i32, i32, i32, f32, f32)> = Vec::new();
    let mut last_rsc: Option<i64> = None;
    let mut last_c4_tick = false;
    let mut c4_start_tick: Option<i32> = None;
    let mut game_start_values: Vec<(i32, f32)> = Vec::new();
    let mut probe_ticks: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();
    let mut round_start_values: Vec<(i64, i32, f32, f32, Option<bool>)> = Vec::new();
    let mut first_live: Option<(i32, f32, f32, f32)> = None;
    let mut last_live: Option<(i32, f32, f32, f32)> = None;

    parser
        .run_to_end_with_properties(Some(&filter), |ctx| {
            let tick = ctx.tick();
            for wanted in [26430, 33295, 61417, 69734, 70159, 107562, 112308, 116429, 138912, 147701] {
                if tick == wanted { probe_ticks.insert(tick); }
            }
            ticks += 1;
            let entities = ctx.entities();
            for (_, controller) in entities.iter() {
                if controller.active && controller.class_name.as_ref() == "CCSPlayerController" {
                    let ser = ctx.serializers().get("CCSPlayerController");
                    let steam = as_i64(value(controller, ser, "m_steamID")).unwrap_or(0) as u64;
                    let mvps = as_i64(value(controller, ser, "m_iMVPs")).unwrap_or(0);
                    if steam != 0 { mvp_last.insert(steam, mvps); mvp_max.entry(steam).and_modify(|v| *v = (*v).max(mvps)).or_insert(mvps); }
                    if mvp_start.is_none() && !mvp_last.is_empty() { mvp_start = Some(mvp_last.clone()); }
                }
            }
            if mvp_last_seen.as_ref() != Some(&mvp_last) {
                if mvp_changes.len() < 40 { mvp_changes.push((tick, mvp_last.clone())); }
                mvp_last_seen = Some(mvp_last.clone());
            }
            let rules = find(entities, "CCSGameRulesProxy");
            let rules_ser = ctx.serializers().get("CCSGameRulesProxy");
            let read = |path: &str| value(rules?, rules_ser, path);
            let round_time = as_i64(read("m_pGameRules.m_iRoundTime"));
            let round_start = as_f32(read("m_pGameRules.m_fRoundStartTime"));
            let game_start = as_f32(read("m_pGameRules.m_flGameStartTime"));
            let freeze = as_bool(read("m_pGameRules.m_bFreezePeriod"));
            let warmup = as_bool(read("m_pGameRules.m_bWarmupPeriod"));
            let freeze_time = as_i64(read("m_pGameRules.m_iFreezeTime"));
            let restart = as_f32(read("m_pGameRules.m_flRestartRoundTime"));
            let planted = as_bool(read("m_pGameRules.m_bBombPlanted"));
            let rsc = as_i64(read("m_pGameRules.m_nRoundStartCount"));
            if let Some(game_start) = game_start
                && game_start_values.last().is_none_or(|(_, value)| (*value - game_start).abs() > 0.001)
            {
                game_start_values.push((tick, game_start));
            }
            if rsc != last_rsc && freeze == Some(true) {
                round_start_values.push((
                    rsc.unwrap_or_default(),
                    tick,
                    round_start.unwrap_or(f32::NAN),
                    game_start.unwrap_or(f32::NAN),
                    warmup,
                ));
            }
            last_rsc = rsc;

            let c4 = find(entities, "CPlantedC4");
            let c4_ser = ctx.serializers().get("CPlantedC4");
            let read_c4 = |path: &str| value(c4?, c4_ser, path);
            let c4_ticking = as_bool(read_c4("m_bBombTicking")).unwrap_or(false);
            let c4_blow = as_f32(read_c4("m_flC4Blow"));
            let c4_timer = as_f32(read_c4("m_flTimerLength"));
            if c4_ticking && !last_c4_tick {
                c4_start_tick = Some(tick);
            }
            if !c4_ticking {
                c4_start_tick = None;
            }
            last_c4_tick = c4_ticking;

            if let Some(value) = game_start { base_game_start.get_or_insert(value); }
            if let (Some(game_start), Some(round_start), Some(round_time), Some(freeze)) =
                (game_start, round_start, round_time, freeze)
            {
                let now = base_game_start.unwrap_or(game_start) + tick as f32 / tick_rate;
                let elapsed = now - round_start;
                let remaining = round_time as f32 - elapsed;
                let live = !freeze && warmup != Some(true);
                if live {
                    live_samples += 1;
                    round_min = round_min.min(remaining);
                    round_max = round_max.max(remaining);
                    let snapshot = (tick, round_time as f32, elapsed, remaining);
                    first_live.get_or_insert(snapshot);
                    last_live = Some(snapshot);
                }
                if (3180..=5020).contains(&tick) && tick % 64 == 0 {
                    println!(
                        "FREEZE_DEBUG {} tick={tick} rsc={rsc:?} freeze={freeze} warmup={warmup:?} rt={round_time} freeze_time={freeze_time:?} restart={restart:?} fr={round_start:.4} now={now:.4} elapsed={elapsed:.4} remaining={remaining:.4}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                }
                if freeze && last_freeze == Some(false) {
                    if first_round_ticks.len() < 6 { first_round_ticks.push((tick, rsc.unwrap_or_default() as i32, round_time as i32, round_start, remaining)); }
                    println!(
                        "ROUND_END {} tick={tick} rsc={rsc:?} rt={round_time} fr={round_start:.4} gs={game_start:.4} now={now:.4} elapsed={elapsed:.4} remaining={remaining:.4}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                }
                if (tick < 9000 && (tick % 100 == 0 || last_freeze != Some(freeze))) || (live && (tick % 10_000 == 0 || probe_ticks.contains(&tick))) {
                    println!(
                        "LIVE {} tick={tick} rsc={rsc:?} rt={round_time} fr={round_start:.4} now={now:.4} elapsed={elapsed:.4} remaining={remaining:.4} planted={planted:?}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                }
                last_freeze = Some(freeze);
            }

            if c4_ticking && let (Some(blow), Some(timer), Some(game_start)) = (c4_blow, c4_timer, game_start) {
                let now = base_game_start.unwrap_or(game_start) + tick as f32 / tick_rate;
                let derived_remaining = blow - now;
                let elapsed_from_start = c4_start_tick.map(|start| (tick - start) as f32 / tick_rate).unwrap_or(0.0);
                let expected = timer - elapsed_from_start;
                let delta = (derived_remaining - expected).abs();
                c4_samples += 1;
                c4_min = c4_min.min(derived_remaining);
                c4_max = c4_max.max(derived_remaining);
                if derived_remaining < 0.0 { c4_negative += 1; }
                c4_max_delta = c4_max_delta.max(delta);
                if c4_samples <= 3 || tick % 500 == 0 {
                    println!(
                        "C4 {} tick={tick} blow={blow:.4} now={now:.4} remaining={derived_remaining:.4} timer={timer:.4} elapsed_from_start={elapsed_from_start:.4} delta={delta:.4}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                }
            }
        })
        .expect("run demo");

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    println!(
        "SUMMARY sample={name} tick_rate={tick_rate:.3} ticks={ticks} live_samples={live_samples} round_min={round_min:.4} round_max={round_max:.4} first_live={first_live:?} last_live={last_live:?} first_round_ticks={first_round_ticks:?} c4_samples={c4_samples} c4_min={c4_min:.4} c4_max={c4_max:.4} c4_negative={c4_negative} c4_max_delta={c4_max_delta:.5} mvp_start={mvp_start:?} mvp_last={mvp_last:?} mvp_max={mvp_max:?} mvp_changes={mvp_changes:?}"
    );
}
