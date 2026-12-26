use crate::config::{AnalysisConfig, WeaponLimitProvider};
use crate::model::*;
use demosight_demo::tickstore::{TickStore, VelocityStorage};
use demosight_domain::{DemoEvent, RoundInfo, Tick, horizontal_speed};

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn is_gun(weapon: &str) -> bool {
    let w = weapon.to_ascii_lowercase();
    !(w.contains("knife")
        || w.contains("bayonet")
        || w == "c4"
        || w.contains("grenade")
        || w.contains("molotov")
        || w.contains("incendiary")
        || w.contains("flashbang")
        || w.contains("smoke")
        || w.contains("decoy"))
}

fn scoped_from(shot: &DemoEvent) -> Option<bool> {
    shot.extra.get("scoped").and_then(|v| v.as_bool())
}

pub fn compute_counter_strafes(
    store: &TickStore,
    rounds: &[RoundInfo],
    shots: &[DemoEvent],
    weapon_limits: &dyn WeaponLimitProvider,
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Vec<CounterStrafeSample> {
    let storage = match store.velocity_storage {
        VelocityStorage::Stored => "stored",
        VelocityStorage::DerivedFromPosition => "derived_from_position",
    }
    .to_string();
    let mut out = Vec::new();
    let mut reported_missing = false;
    for (si, shot) in shots.iter().enumerate() {
        let Some(actor) = shot.actor.as_ref() else {
            continue;
        };
        let Some(state) = store.player_row(actor, shot.tick.get()) else {
            diagnostics.push(AnalysisDiagnostic::warning(
                "SHOT_MISSING_PLAYER_ROW",
                Some(shot.tick),
                format!("no TickStore row for shooter at tick {}", shot.tick.get()),
                "counter_strafe",
            ));
            continue;
        };
        // weapon_fire is authoritative. When it lacks a weapon, fall back to
        // the TickStore current weapon at the same tick (explicitly diagnosed),
        // never silently treat the shot as safe.
        let (weapon, fallback_weapon) = match shot.weapon.as_deref() {
            Some(w) => (w, false),
            None => {
                let fallback = state
                    .weapon_id
                    .and_then(|id| store.weapon_names.get(usize::from(id)))
                    .map(String::as_str)
                    .filter(|w| !w.trim().is_empty());
                let Some(fallback) = fallback else {
                    diagnostics.push(AnalysisDiagnostic::warning(
                        "SHOT_MISSING_WEAPON",
                        Some(shot.tick),
                        "weapon_fire has no weapon field and TickStore has no weapon name; skipped counter-strafe sample",
                        "counter_strafe",
                    ));
                    continue;
                };
                diagnostics.push(AnalysisDiagnostic::warning(
                    "SHOT_WEAPON_FALLBACK",
                    Some(shot.tick),
                    format!("weapon_fire has no weapon field; using TickStore weapon {fallback:?}"),
                    "counter_strafe",
                ));
                (fallback, true)
            }
        };
        if !is_gun(weapon) {
            continue;
        }
        let speed = horizontal_speed(state.velocity);
        let speed = if speed.is_finite() { Some(speed) } else { None };
        let scoped = scoped_from(shot);
        let max_speed = scoped.and_then(|scoped| weapon_limits.lookup(weapon, scoped));
        let limit = max_speed
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v * config.accurate_speed_fraction);
        let (delta, over_limit, limit_known) = match (speed, limit) {
            (Some(s), Some(l)) => (Some(s - l), Some(s > l), true),
            _ => (None, None, false),
        };
        if !limit_known && !reported_missing {
            reported_missing = true;
            diagnostics.push(AnalysisDiagnostic::warning(
                "WEAPON_LIMIT_UNKNOWN",
                Some(shot.tick),
                format!("no accurate-speed limit for weapon {weapon:?} scoped={scoped:?}"),
                "counter_strafe",
            ));
        }
        let _ = actor;
        out.push(CounterStrafeSample {
            tick: shot.tick,
            round: round_for(rounds, shot.tick),
            player: actor.clone(),
            weapon: weapon.to_string(),
            scoped,
            speed_horizontal: speed,
            max_accurate_speed: max_speed,
            speed_limit: limit,
            delta,
            limit_known,
            over_limit,
            velocity_storage: storage.clone(),
            source_event_index: si,
            source: format!(
                "weapon_fire{} +TickStore.velocity+{}",
                if fallback_weapon {
                    "(TickStore weapon fallback)"
                } else {
                    ""
                },
                weapon_limits.source_label()
            ),
            quality: if store.velocity_storage == VelocityStorage::Stored {
                Quality::Derived
            } else {
                Quality::Estimated
            },
        });
    }
    out
}
