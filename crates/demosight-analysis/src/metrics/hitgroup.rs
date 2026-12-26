use crate::model::*;
use demosight_domain::{DemoEvent, RoundInfo, Tick};

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn int_field(extra: &serde_json::Value, key: &str) -> Option<i64> {
    let v = extra.get(key)?;
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|x| i64::try_from(x).ok()))
}

pub fn compute_hit_groups(
    rounds: &[RoundInfo],
    damages: &[DemoEvent],
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> HitGroupAnalysis {
    let mut out = HitGroupAnalysis {
        total_events: 0,
        total_dmg_health: 0,
        total_dmg_armor: 0,
        head: HitGroupBucket::default(),
        chest: HitGroupBucket::default(),
        stomach: HitGroupBucket::default(),
        arm: HitGroupBucket::default(),
        leg: HitGroupBucket::default(),
        neck: HitGroupBucket::default(),
        other: HitGroupBucket::default(),
        unknown: HitGroupBucket::default(),
        events: Vec::with_capacity(damages.len()),
    };
    for (i, damage) in damages.iter().enumerate() {
        let raw_hitgroup = int_field(&damage.extra, "hitgroup");
        let dmg_health = int_field(&damage.extra, "dmg_health");
        let dmg_armor = int_field(&damage.extra, "dmg_armor");
        let health_pre = int_field(&damage.extra, "health_pre");
        let health_post = int_field(&damage.extra, "health_post");
        let buffer_index = i;
        let event = HitGroupEvent {
            tick: damage.tick,
            round: round_for(rounds, damage.tick),
            actor: damage.actor.clone(),
            target: damage.target.clone(),
            weapon: damage.weapon.clone(),
            raw_hitgroup,
            dmg_health,
            dmg_armor,
            health_pre,
            health_post,
            source_event_index: buffer_index,
            quality: Quality::ExactRaw,
        };
        let bucket = match raw_hitgroup {
            Some(1) => &mut out.head,
            Some(2) => &mut out.chest,
            Some(3) => &mut out.stomach,
            Some(4 | 5) => &mut out.arm,
            Some(6 | 7) => &mut out.leg,
            Some(8) => &mut out.neck,
            Some(9..=11) | Some(0) | Some(_) => {
                if raw_hitgroup.is_some_and(|h| !(0..=11).contains(&h)) {
                    diagnostics.push(AnalysisDiagnostic::warning(
                        "UNKNOWN_HITGROUP",
                        Some(damage.tick),
                        format!("unrecognized hitgroup {raw_hitgroup:?} at damage #{i}"),
                        "hitgroup",
                    ));
                }
                &mut out.other
            }
            None => {
                diagnostics.push(AnalysisDiagnostic::warning(
                    "MISSING_HITGROUP",
                    Some(damage.tick),
                    format!("damage #{i} has no hitgroup; kept in unknown bucket"),
                    "hitgroup",
                ));
                &mut out.unknown
            }
        };
        bucket.event_count += 1;
        bucket.sum_dmg_health += dmg_health.unwrap_or(0);
        bucket.sum_dmg_armor += dmg_armor.unwrap_or(0);
        out.total_events += 1;
        out.total_dmg_health += dmg_health.unwrap_or(0);
        out.total_dmg_armor += dmg_armor.unwrap_or(0);
        out.events.push(event);
    }
    let total = out.total_events.max(1) as f32;
    for bucket in [
        &mut out.head,
        &mut out.chest,
        &mut out.stomach,
        &mut out.arm,
        &mut out.leg,
        &mut out.neck,
        &mut out.other,
        &mut out.unknown,
    ] {
        bucket.proportion = bucket.event_count as f32 / total;
    }
    out
}
