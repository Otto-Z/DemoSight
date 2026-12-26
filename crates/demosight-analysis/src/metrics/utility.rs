use crate::config::AnalysisConfig;
use crate::metrics::visibility::{GEOMETRY_EPS, anchor_points, is_hostile};
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::raycast::{Ray, normalize, ray_sphere_entry};
use demosight_domain::{
    DemoEvent, FireRecord, PlayerId, RoundInfo, SmokeRecord, Team, Tick, WorldPoint,
};
use std::collections::{BTreeMap, BTreeSet};

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn is_fire_weapon(weapon: &str) -> bool {
    let w = weapon.to_ascii_lowercase();
    w.contains("inferno")
        || w.contains("molotov")
        || w.contains("incendiary")
        || w.contains("incgrenade")
}

/// How many hostile pairs, summed over ticks, each smoke stood between. Every smoke on a blocked
/// line counts for that line; smokes elsewhere on the map do not.
fn blocked_pairs_per_smoke(
    store: &TickStore,
    player_order: &[PlayerId],
    smokes: &[SmokeRecord],
    visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
) -> Vec<usize> {
    let mut counts = vec![0; smokes.len()];
    let words = visibility.words_per_tick.max(1);
    for (tick_index, row) in visibility.smoke_blocked_bits.chunks(words).enumerate() {
        if row.iter().all(|word| *word == 0) {
            continue;
        }
        let tick = Tick(visibility.first_tick.get() + tick_index as i32);
        let active: Vec<(usize, &SmokeRecord)> = smokes
            .iter()
            .enumerate()
            .filter(|(_, smoke)| tick >= smoke.start_tick && tick <= smoke.end_tick)
            .collect();
        let states: Vec<_> = player_order
            .iter()
            .map(|player| store.player_row(player, tick.get()))
            .collect();
        for (observer_index, observer) in states.iter().enumerate() {
            for (target_index, target) in states.iter().enumerate() {
                let pair = visibility.pair_index(observer_index, target_index);
                if !visibility.bit(&visibility.smoke_blocked_bits, tick_index, pair) {
                    continue;
                }
                let anchors = observer
                    .as_ref()
                    .zip(target.as_ref())
                    .and_then(|(observer, target)| anchor_points(observer, target, config));
                let Some((eye, head, chest, _, _)) = anchors else {
                    continue;
                };
                for (index, smoke) in &active {
                    let radius = config.smoke_radius_hammer_units;
                    if [head, chest]
                        .iter()
                        .any(|end| smoke_between(eye, *end, smoke.position, radius))
                    {
                        counts[*index] += 1;
                    }
                }
            }
        }
    }
    counts
}

fn smoke_between(from: WorldPoint, to: WorldPoint, center: WorldPoint, radius: f32) -> bool {
    let distance = from.distance(to);
    let Some(direction) = normalize([to.x - from.x, to.y - from.y, to.z - from.z]) else {
        return false;
    };
    let ray = Ray::new([from.x, from.y, from.z], direction, distance);
    ray_sphere_entry(&ray, [center.x, center.y, center.z], radius)
        .is_some_and(|entry| entry < distance - GEOMETRY_EPS)
}

/// The fire a burn came from: one burning at that tick, by the same thrower when names are known,
/// and the nearest of those.
fn burning_fire(fires: &[FireRecord], damage: &DemoEvent) -> Option<usize> {
    let thrown_by_attacker =
        |fire: &FireRecord| fire.thrower.is_some() && fire.thrower == damage.actor_name;
    let distance = |fire: &FireRecord| {
        damage
            .target_position
            .map_or(0.0, |victim| fire.position.distance(victim))
    };
    fires
        .iter()
        .enumerate()
        .filter(|(_, fire)| damage.tick >= fire.start_tick && damage.tick <= fire.end_tick)
        .min_by(|(_, a), (_, b)| {
            thrown_by_attacker(b)
                .cmp(&thrown_by_attacker(a))
                .then(distance(a).total_cmp(&distance(b)))
        })
        .map(|(index, _)| index)
}

#[allow(clippy::too_many_arguments)]
pub fn compute_utility(
    store: &TickStore,
    player_order: &[PlayerId],
    rounds: &[RoundInfo],
    blinds: &[DemoEvent],
    damages: &[DemoEvent],
    smokes: &[SmokeRecord],
    fires: &[FireRecord],
    visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> UtilityAnalysis {
    let mut utility = UtilityAnalysis {
        raw_smoke_records: smokes.to_vec(),
        raw_fire_records: fires.to_vec(),
        ..Default::default()
    };
    let mut relation_pairs: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    for (i, blind) in blinds.iter().enumerate() {
        let duration = blind
            .extra
            .get("duration")
            .and_then(|v| v.as_f64())
            .unwrap_or(f64::NAN) as f32;
        let attacker_team = blind
            .extra
            .get("attacker_side")
            .and_then(|v| v.as_str())
            .map(|s| Team::from_side(Some(s)))
            .unwrap_or_else(|| {
                blind
                    .actor
                    .as_ref()
                    .and_then(|p| store.player_row(p, blind.tick.get()).map(|s| s.team))
                    .unwrap_or(Team::Unknown)
            });
        let victim_team = blind
            .extra
            .get("victim_side")
            .and_then(|v| v.as_str())
            .map(|s| Team::from_side(Some(s)))
            .unwrap_or_else(|| {
                blind
                    .target
                    .as_ref()
                    .and_then(|p| store.player_row(p, blind.tick.get()).map(|s| s.team))
                    .unwrap_or(Team::Unknown)
            });
        let (relation, bucket) = if attacker_team == Team::Unknown || victim_team == Team::Unknown {
            ("unknown_team", &mut utility.unknown_team_blinded)
        } else if attacker_team == victim_team {
            ("teammate", &mut utility.teammate_blinded)
        } else if is_hostile(attacker_team, victim_team) {
            ("enemy", &mut utility.enemy_blinded)
        } else {
            ("unknown_team", &mut utility.unknown_team_blinded)
        };
        bucket.event_count += 1;
        if duration.is_finite() && duration > 0.0 {
            bucket.total_duration_seconds += f64::from(duration);
        }
        if let Some(victim) = &blind.target {
            let key = match relation {
                "enemy" => "enemy_blinded",
                "teammate" => "teammate_blinded",
                _ => "unknown_team_blinded",
            };
            relation_pairs
                .entry(format!("{key}:{}", victim.display_key()))
                .or_default()
                .insert(if duration.is_finite() {
                    duration.to_bits() as u64
                } else {
                    0
                });
        }
        if !duration.is_finite() || duration <= 0.0 {
            diagnostics.push(AnalysisDiagnostic::warning(
                "FLASH_DURATION_INVALID",
                Some(blind.tick),
                format!("blind event #{i} has duration {duration:?}; raw value kept"),
                "utility.blind",
            ));
        }
        utility.blinds.push(BlindEventRecord {
            tick: blind.tick,
            round: round_for(rounds, blind.tick),
            thrower: blind.actor.clone(),
            victim: blind.target.clone(),
            thrower_team: attacker_team,
            victim_team,
            relation: relation.into(),
            duration_seconds_raw: duration,
            duration_ticks_derived: duration * store.tick_rate,
            source_event_index: i,
            source: "blinds().extra.duration".into(),
            quality: Quality::ExactRaw,
        });
    }
    utility.enemy_blinded.unique_victims = relation_pairs
        .keys()
        .filter(|k| k.starts_with("enemy_blinded:"))
        .count();
    utility.teammate_blinded.unique_victims = relation_pairs
        .keys()
        .filter(|k| k.starts_with("teammate_blinded:"))
        .count();
    utility.unknown_team_blinded.unique_victims = relation_pairs
        .keys()
        .filter(|k| k.starts_with("unknown_team_blinded:"))
        .count();

    let blocked_counts = blocked_pairs_per_smoke(store, player_order, smokes, visibility, config);
    for (si, smoke) in smokes.iter().enumerate() {
        let active_ticks = (smoke.end_tick.get() - smoke.start_tick.get() + 1).max(0) as usize;
        utility.smoke_blocks.push(SmokeBlockRecord {
            smoke_index: si,
            start_tick: smoke.start_tick,
            end_tick: smoke.end_tick,
            position: smoke.position,
            blocked_pair_ticks: blocked_counts[si],
            exposed_seconds: active_ticks as f32 / store.tick_rate,
            quality: Quality::SphereApprox,
        });
    }
    // Fire damage: direct raw damage rows whose weapon matches a fire source.
    type FireAccum = (usize, i64, i64, Vec<usize>, Option<usize>);
    let mut fire_map: BTreeMap<(i32, String, String), FireAccum> = BTreeMap::new();
    for (di, damage) in damages.iter().enumerate() {
        let Some(weapon) = damage.weapon.as_deref() else {
            continue;
        };
        if !is_fire_weapon(weapon) {
            continue;
        }
        let health = damage
            .extra
            .get("dmg_health")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let armor = damage
            .extra
            .get("dmg_armor")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let round = round_for(rounds, damage.tick);
        let who = |player: &Option<PlayerId>| {
            player
                .as_ref()
                .map(PlayerId::display_key)
                .unwrap_or_default()
        };
        let key = (round, who(&damage.target), who(&damage.actor));
        let entry = fire_map.entry(key).or_insert((0, 0, 0, Vec::new(), None));
        entry.0 += 1;
        entry.1 += health;
        entry.2 += armor;
        entry.3.push(di);
        if entry.4.is_none() {
            entry.4 = burning_fire(fires, damage);
        }
    }
    for ((round, _, _), (count, health, armor, indices, fire_idx)) in fire_map {
        let victim = indices
            .first()
            .and_then(|i| damages.get(*i))
            .and_then(|d| d.target.clone());
        let attacker = indices
            .first()
            .and_then(|i| damages.get(*i))
            .and_then(|d| d.actor.clone());
        utility.fire_damages.push(FireDamageRecord {
            round,
            victim,
            attacker,
            fire_record_index: fire_idx,
            event_count: count,
            sum_dmg_health: health,
            sum_dmg_armor: armor,
            source_event_indices: indices,
            quality: if fire_idx.is_some() {
                Quality::Derived
            } else {
                Quality::ExactRaw
            },
        });
    }
    utility
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smoke_blocks_only_lines_through_it() {
        let eye = WorldPoint::new(0.0, 0.0, 64.0);
        let head = WorldPoint::new(1_000.0, 0.0, 60.0);
        let between = |x, y| smoke_between(eye, head, WorldPoint::new(x, y, 0.0), 140.0);
        assert!(between(500.0, 0.0));
        assert!(!between(500.0, 400.0));
        assert!(!between(1_400.0, 0.0));
    }

    #[test]
    fn a_burn_belongs_to_its_thrower_then_the_nearest_fire() {
        let fire = |thrower: &str, x, start, end| FireRecord {
            start_tick: Tick(start),
            end_tick: Tick(end),
            position: WorldPoint::new(x, 0.0, 0.0),
            thrower: Some(thrower.into()),
            entity_id: 1,
        };
        let fires = [
            fire("a", 0.0, 0, 100),
            fire("b", 900.0, 0, 100),
            fire("b", 300.0, 50, 100),
            fire("b", 1.0, 200, 300),
        ];
        let burn = |by: &str, tick| DemoEvent {
            tick: Tick(tick),
            actor_name: Some(by.into()),
            target_position: Some(WorldPoint::new(10.0, 0.0, 0.0)),
            ..Default::default()
        };
        assert_eq!(burning_fire(&fires, &burn("b", 60)), Some(2));
        assert_eq!(burning_fire(&fires, &burn("b", 20)), Some(1));
        assert_eq!(burning_fire(&fires, &burn("c", 60)), Some(0));
        assert_eq!(burning_fire(&fires, &burn("a", 150)), None);
    }
}
