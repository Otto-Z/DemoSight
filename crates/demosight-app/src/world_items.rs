//! Pure-data ground item timeline for dropped weapons and C4 (D2).
//!
//! Positions come only from TickStore projections or DemoDocument's deduplicated event
//! data. Inferred positions are marked `estimated = true`; no approximation is presented
//! as an exact world entity.

use demosight_demo::DemoDocument;
use demosight_demo::loose::Loose;
use demosight_domain::{EventKind, PlayerId, WorldPoint};
use demosight_render3d::{WorldItemKind, WorldItemVisual};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct WorldItemEntry {
    pub kind: WorldItemKind,
    pub model_id: String,
    pub position: WorldPoint,
    pub yaw_deg: f32,
    pub start_tick: i32,
    pub end_tick: Option<i32>,
    pub estimated: bool,
    pub owner: Option<String>,
    pub reason: String,
    /// How it falls and lies, where the demo tells. `position` is then where it comes to rest.
    pub loose: Option<Loose>,
}

impl WorldItemEntry {
    pub fn active_at(&self, tick: i32) -> bool {
        tick >= self.start_tick && self.end_tick.is_none_or(|end| tick < end)
    }

    pub fn to_visual(&self) -> WorldItemVisual {
        WorldItemVisual {
            kind: self.kind,
            model_id: self.model_id.clone(),
            position: self.position,
            yaw_deg: self.yaw_deg,
            angles: None,
            estimated: self.estimated,
        }
    }

    /// `None` while it is not there.
    pub fn visual_at(&self, tick: f64) -> Option<WorldItemVisual> {
        if !self.active_at(tick.floor() as i32) {
            return None;
        }
        let mut visual = self.to_visual();
        if let Some(loose) = &self.loose {
            let pose = loose.pose_at(tick)?;
            visual.position = pose.position;
            visual.angles = Some(pose.angles);
        }
        Some(visual)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldItemTimeline {
    pub items: Vec<WorldItemEntry>,
    pub diagnostics: Vec<String>,
}

impl WorldItemTimeline {
    pub fn active_at(&self, tick: i32) -> Vec<&WorldItemEntry> {
        self.items
            .iter()
            .filter(|entry| entry.active_at(tick))
            .collect()
    }

    pub fn visuals_at(&self, tick: impl Into<f64>) -> Vec<WorldItemVisual> {
        let tick = tick.into();
        let items = self.items.iter();
        items.filter_map(|item| item.visual_at(tick)).collect()
    }

    pub fn estimated_count(&self) -> usize {
        self.items.iter().filter(|entry| entry.estimated).count()
    }

    pub fn exact_count(&self) -> usize {
        self.items.iter().filter(|entry| !entry.estimated).count()
    }
}

/// Build the ground item timeline from a DemoDocument. C4 locations use bomb events with
/// fallback to the actor's TickStore position at the event tick (estimated when fallback
/// is needed). Dropped weapons and the C4 on the ground are the entities of the demo. Where it has
/// none, guns are inferred from player deaths at the place where the body rests and marked
/// estimated.
pub fn build_world_item_timeline(
    doc: &DemoDocument,
    model_ids: &BTreeMap<String, String>,
) -> WorldItemTimeline {
    let store = doc.tick_store();
    let mut timeline = WorldItemTimeline::default();
    let loose = &doc.hud_store().loose;
    timeline.items = loose
        .iter()
        .filter_map(|loose| loose_item(loose, model_ids))
        .collect();
    let mut c4_active: Option<usize> = None;
    for event in doc.bombs() {
        let tick = event.tick.get();
        let actor_key = event.actor.as_ref().map(|a| a.display_key());
        let tick_pos = event.actor.as_ref().and_then(|actor| {
            store
                .player_row(actor, tick)
                .and_then(|state| state.position)
        });
        match event.kind {
            EventKind::BombPickup | EventKind::BombDefuse | EventKind::BombExplode => {
                if let Some(index) = c4_active.take() {
                    timeline.items[index].end_tick = Some(tick);
                }
            }
            EventKind::BombDrop | EventKind::BombPlanted | EventKind::BombPlantStart => {
                let (position, estimated) = if let Some(pos) = event.position {
                    (pos, event.kind == EventKind::BombPlantStart)
                } else if let Some(pos) = tick_pos {
                    (pos, true)
                } else {
                    timeline.diagnostics.push(format!(
                        "bomb event at tick {tick} has no position; skipped"
                    ));
                    continue;
                };
                let model_id = model_ids
                    .get("c4")
                    .cloned()
                    .unwrap_or_else(|| "weapon:weapon_c4".to_string());
                if let Some(index) = c4_active {
                    timeline.items[index].end_tick = Some(tick);
                }
                if event.kind == EventKind::BombDrop && !loose.is_empty() {
                    c4_active = None;
                    continue;
                }
                timeline.items.push(WorldItemEntry {
                    kind: WorldItemKind::C4,
                    model_id,
                    position,
                    yaw_deg: 0.0,
                    start_tick: tick,
                    end_tick: None,
                    estimated,
                    owner: actor_key,
                    reason: format!("{:?}", event.kind),
                    loose: None,
                });
                c4_active = Some(timeline.items.len() - 1);
            }
            _ => {}
        }
    }
    // Without the entities, dropped weapons are inferred from deaths; mark estimated and use
    // TickStore positions.
    let kills = doc.kills().iter().filter(|_| loose.is_empty());
    for kill in kills {
        let tick = kill.tick.get();
        let Some(victim) = kill.target.clone() else {
            continue;
        };
        let Some((position, yaw_deg)) = store
            .player_row(&victim, tick)
            .and_then(|state| Some((state.position?, state.view.yaw)))
        else {
            continue;
        };
        // Whoever is killed in the air falls down, and the gun with them.
        let position = crate::body_pose::rest_of(store, &victim, tick).unwrap_or(position);
        // The inventory is already empty at the tick of the death.
        let (primary, pistol) = carried_guns(doc, &victim, tick - 1);
        let Some(weapon_name) = primary.or(pistol) else {
            continue;
        };
        let model_id = model_ids
            .get(&normalize_weapon_key(&weapon_name))
            .cloned()
            .unwrap_or_else(|| "weapon:procedural:rifle".to_string());
        timeline.items.push(WorldItemEntry {
            kind: WorldItemKind::Weapon,
            model_id,
            position,
            yaw_deg,
            start_tick: tick,
            end_tick: None,
            estimated: true,
            owner: Some(victim.display_key()),
            reason: "inferred from kill/death position; no dropped-weapon entity in demo"
                .to_string(),
            loose: None,
        });
    }
    let _ = PlayerId::new(None, None);
    let round_starts: Vec<i32> = doc.rounds().iter().map(|r| r.first_tick().get()).collect();
    end_items_with_their_round(&mut timeline.items, &round_starts);
    timeline
}

fn loose_item(loose: &Loose, model_ids: &BTreeMap<String, String>) -> Option<WorldItemEntry> {
    let key = normalize_weapon_key(&loose.weapon);
    let (_, rests) = loose.poses.last()?;
    Some(WorldItemEntry {
        kind: if key == "c4" {
            WorldItemKind::C4
        } else {
            WorldItemKind::Weapon
        },
        model_id: model_ids.get(&key)?.clone(),
        position: rests.position,
        yaw_deg: rests.angles[1],
        start_tick: loose.ticks.start,
        end_tick: Some(loose.ticks.end),
        estimated: false,
        owner: None,
        reason: "dropped".to_string(),
        loose: Some(loose.clone()),
    })
}

/// What a player carries in the gun slots: the primary weapon, then the pistol.
pub fn carried_guns(
    doc: &DemoDocument,
    player: &PlayerId,
    tick: i32,
) -> (Option<String>, Option<String>) {
    let Some(hud) = doc.hud_store().player_hud(player, tick) else {
        return (None, None);
    };
    let names = &doc.tick_store().weapon_names;
    let carried: Vec<&String> = hud
        .inventory
        .iter()
        .filter_map(|id| names.get(usize::from(*id)))
        .collect();
    gun_slots(&carried)
}

fn gun_slots(carried: &[&String]) -> (Option<String>, Option<String>) {
    use demosight_domain::WeaponCategory as Category;
    let first = |wanted: fn(Category) -> bool| {
        carried
            .iter()
            .find(|name| wanted(demosight_domain::classify_weapon(name)))
            .map(|name| name.to_string())
    };
    (
        first(|category| {
            matches!(
                category,
                Category::Rifle | Category::Sniper | Category::Smg | Category::Shotgun
            )
        }),
        first(|category| category == Category::Pistol),
    )
}

/// The model of the weapon a player holds. Demos give both teams' knives the same name.
pub fn weapon_model_id(name: &str, team: demosight_domain::Team) -> String {
    match normalize_weapon_key(name).as_str() {
        "knife" if team == demosight_domain::Team::Terrorist => "weapon:knife_t".to_string(),
        key => format!("weapon:{key}"),
    }
}

/// A grenade in flight or on the ground. It tumbles as it goes, and lies still when it does.
pub fn grenade(sample: &crate::grenade_index::GrenadeSampleAtTick) -> Option<WorldItemVisual> {
    let name = match sample.grenade_type.as_str() {
        "smoke" => "smokegrenade",
        "he" => "hegrenade",
        name @ ("flashbang" | "molotov" | "incendiary" | "decoy") => name,
        _ => return None,
    };
    let at = sample.position;
    Some(WorldItemVisual {
        kind: WorldItemKind::Weapon,
        model_id: weapon_model_id(name, demosight_domain::Team::Unknown),
        position: at,
        yaw_deg: (at.x + at.y + at.z) * 1.5,
        angles: None,
        estimated: false,
    })
}

/// The game clears the ground when a round starts, so nothing outlives the round it fell in.
fn end_items_with_their_round(items: &mut [WorldItemEntry], round_starts: &[i32]) {
    for item in items {
        let next_round = round_starts
            .iter()
            .copied()
            .filter(|start| *start > item.start_tick)
            .min();
        item.end_tick = match (item.end_tick, next_round) {
            (Some(end), Some(next)) => Some(end.min(next)),
            (end, next) => end.or(next),
        };
    }
}

pub fn normalize_weapon_key(name: &str) -> String {
    demosight_assets::model::normalize_weapon_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{DemoEvent, Tick};

    fn sample_event(kind: EventKind, tick: i32) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind,
            ..DemoEvent::default()
        }
    }

    #[test]
    fn active_window_and_visual_mapping_work() {
        let entry = WorldItemEntry {
            kind: WorldItemKind::C4,
            model_id: "weapon:weapon_c4".into(),
            position: WorldPoint::new(10.0, 20.0, 0.0),
            yaw_deg: 30.0,
            start_tick: 100,
            end_tick: Some(200),
            estimated: false,
            owner: None,
            reason: "BombPlanted".into(),
            loose: None,
        };
        assert!(!entry.active_at(99));
        assert!(entry.active_at(100));
        assert!(entry.active_at(199));
        assert!(!entry.active_at(200));
        let visual = entry.to_visual();
        assert_eq!(visual.kind, WorldItemKind::C4);
        assert_eq!(visual.position, entry.position);
        assert!(!visual.estimated);
    }

    #[test]
    fn items_disappear_when_the_next_round_starts() {
        let item = |start_tick, end_tick| WorldItemEntry {
            kind: WorldItemKind::Weapon,
            model_id: "weapon:none".into(),
            position: WorldPoint::ZERO,
            yaw_deg: 0.0,
            start_tick,
            end_tick,
            estimated: true,
            owner: None,
            reason: String::new(),
            loose: None,
        };
        let mut items = [
            item(150, None),
            item(150, Some(180)),
            item(150, Some(900)),
            item(350, None),
        ];
        end_items_with_their_round(&mut items, &[300, 100, 200]);
        let ends: Vec<_> = items.iter().map(|i| i.end_tick).collect();
        assert_eq!(ends, [Some(200), Some(180), Some(200), None]);
    }

    #[test]
    fn a_pistol_is_never_the_primary_weapon() {
        let names = ["knife", "usp_silencer", "awp"].map(String::from);
        let slots = gun_slots(&[&names[0], &names[1]]);
        assert_eq!(slots, (None, Some("usp_silencer".into())));
        let slots = gun_slots(&[&names[1], &names[2]]);
        assert_eq!(slots, (Some("awp".into()), Some("usp_silencer".into())));
    }

    #[test]
    fn empty_timeline_returns_no_items() {
        let timeline = WorldItemTimeline::default();
        assert!(timeline.active_at(0).is_empty());
        assert!(timeline.visuals_at(0).is_empty());
        assert_eq!(timeline.estimated_count(), 0);
    }

    #[test]
    fn model_ids_are_looked_up_by_normalized_key() {
        let map = BTreeMap::from([
            ("c4".to_string(), "weapon:weapon_c4".to_string()),
            ("ak47".to_string(), "weapon:weapon_rif_ak47".to_string()),
        ]);
        assert_eq!(map.get("c4").unwrap(), "weapon:weapon_c4");
        assert_eq!(normalize_weapon_key("weapon_ak47"), "ak47");
    }

    #[test]
    fn sample_events_are_constructible_and_ticks_compare() {
        let event = sample_event(EventKind::BombPlanted, 42);
        assert_eq!(event.tick.get(), 42);
        assert_eq!(event.kind, EventKind::BombPlanted);
    }
}
