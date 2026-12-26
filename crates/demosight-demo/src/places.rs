//! The names the game itself gives to the parts of a map, such as `BombsiteA`.
//!
//! The demo says which named part each player is in, or was in last. This is read in a pass of its
//! own, apart from `TickStore` and the cache, so only what needs the names pays for them.
//! The names are raw: what is shown on screen comes from the screen's own table.

use crate::fields::{PLAYER_CONTROLLER_CLASS, PLAYER_PAWN_CLASS};
use crate::{DemoError, Result};
use demosight_domain::{PlayerId, WorldPoint};
use pbdems2::entity::{Entity, FieldValue};
use std::collections::{BTreeMap, HashMap};

const PLACE_PATH: &str = "m_szLastPlaceName";
const ORIGIN: &str = "CBodyComponent.m_skeletonInstance.m_vecOrigin";
/// How often positions are kept for `near`. Four times a second is every few steps of a run.
const SAMPLE_EVERY_TICKS: i32 = 16;
/// Samples this close together, in Hammer units, count as one spot.
const SPOT_SIZE: f32 = 32.0;
/// How many spots vote on the name of a point.
const VOTES: usize = 9;
/// Nobody was ever near a point further away than this, so it has no name.
const NEAR_LIMIT: f32 = 600.0;

/// Where every player was, by the game's own names for places.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlaceMap {
    names: Vec<String>,
    /// By player: the tick a player's place changed, and what it became.
    changes: HashMap<PlayerId, Vec<(i32, u16)>>,
    spots: Vec<(WorldPoint, u16)>,
}

impl PlaceMap {
    pub fn read(parser: &awpy::Parser) -> Result<Self> {
        let failed = |error: awpy::Error| DemoError::Parse(error.to_string());
        let init = parser.parse_init().map_err(failed)?;
        let serializers = init.serializers();
        let pawn_key = |path: &str| serializers.get(PLAYER_PAWN_CLASS)?.resolve_field_key(path);
        let Some(place) = pawn_key(PLACE_PATH) else {
            return Ok(Self::default());
        };
        let axis = |part: &str| pawn_key(&format!("{ORIGIN}.{part}"));
        let cells = ["m_cellX", "m_cellY", "m_cellZ"].map(axis);
        let offsets = ["m_vecX", "m_vecY", "m_vecZ"].map(axis);
        let health = pawn_key("m_iHealth");
        let controller = pawn_key("m_hController");
        let original_controller = pawn_key("m_hOriginalController");
        let steam_id = serializers
            .get(PLAYER_CONTROLLER_CLASS)
            .and_then(|serializer| serializer.resolve_field_key("m_steamID"));

        let mut wanted: Vec<String> = [
            PLACE_PATH,
            "m_iHealth",
            "m_hController",
            "m_hOriginalController",
        ]
        .map(String::from)
        .to_vec();
        for part in [
            "m_cellX", "m_cellY", "m_cellZ", "m_vecX", "m_vecY", "m_vecZ",
        ] {
            wanted.push(format!("{ORIGIN}.{part}"));
        }
        let filter = parser
            .tick_property_filter(vec![
                (PLAYER_PAWN_CLASS, wanted),
                (PLAYER_CONTROLLER_CLASS, vec!["m_steamID".to_string()]),
            ])
            .map_err(failed)?;

        let mut builder = PlaceMapBuilder::default();
        parser
            .run_to_end_with_properties(filter.as_ref(), |ctx| {
                let tick = ctx.tick();
                let entities = ctx.entities();
                for (_, pawn) in entities.iter() {
                    if !pawn.active || pawn.class_name.as_ref() != PLAYER_PAWN_CLASS {
                        continue;
                    }
                    let Some(name) = text(pawn, place).filter(|name| !name.is_empty()) else {
                        continue;
                    };
                    let owner = [controller, original_controller]
                        .into_iter()
                        .filter_map(|key| entities.get_by_handle(pawn.get_handle(key)?))
                        .find(|entity| entity.class_name.as_ref() == PLAYER_CONTROLLER_CLASS);
                    let id = PlayerId::new(
                        owner.and_then(|owner| whole(owner, steam_id)),
                        owner.map(|owner| owner.index).or(Some(pawn.index)),
                    );
                    let name = builder.name(name);
                    builder.at(id, tick, name);
                    if tick % SAMPLE_EVERY_TICKS != 0 || whole(pawn, health).unwrap_or(0) == 0 {
                        continue;
                    }
                    let point = [0, 1, 2].map(|axis| {
                        let cell = whole(pawn, cells[axis])?;
                        Some(awpy::cell_to_world(
                            i32::try_from(cell).ok()?,
                            decimal(pawn, offsets[axis])?,
                        ))
                    });
                    if let [Some(x), Some(y), Some(z)] = point {
                        builder.seen(WorldPoint::new(x, y, z), name);
                    }
                }
            })
            .map_err(failed)?;
        Ok(builder.finish())
    }

    /// The place `player` is in at `tick`, or was in last.
    pub fn of_player(&self, player: &PlayerId, tick: i32) -> Option<&str> {
        let changes = self.changes.get(player)?;
        let after = changes.partition_point(|(since, _)| *since <= tick);
        self.name(changes.get(after.checked_sub(1)?)?.1)
    }

    /// The place `point` is in, going by where players were when they were close to it.
    pub fn near(&self, point: WorldPoint) -> Option<&str> {
        let mut closest: Vec<(f32, u16)> = self
            .spots
            .iter()
            .map(|(spot, name)| (spot.distance(point), *name))
            .filter(|(distance, _)| *distance <= NEAR_LIMIT)
            .collect();
        closest.sort_by(|a, b| a.0.total_cmp(&b.0));
        closest.truncate(VOTES);
        let mut votes: BTreeMap<u16, usize> = BTreeMap::new();
        for (_, name) in &closest {
            *votes.entry(*name).or_default() += 1;
        }
        let most = votes.values().copied().max()?;
        // On a tie the closest spot decides.
        let (_, winner) = closest.iter().find(|(_, name)| votes[name] == most)?;
        self.name(*winner)
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Every place somebody was in, as the game writes it.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    fn name(&self, index: u16) -> Option<&str> {
        self.names.get(usize::from(index)).map(String::as_str)
    }
}

/// Collects what each tick says. Also how a `PlaceMap` is made without a demo.
#[derive(Debug, Default)]
pub struct PlaceMapBuilder {
    names: Vec<String>,
    changes: HashMap<PlayerId, Vec<(i32, u16)>>,
    /// How often each name was seen in each spot.
    spots: BTreeMap<[i32; 3], BTreeMap<u16, u32>>,
}

impl PlaceMapBuilder {
    pub fn name(&mut self, name: &str) -> u16 {
        let index = self
            .names
            .iter()
            .position(|known| known == name)
            .unwrap_or_else(|| {
                self.names.push(name.to_string());
                self.names.len() - 1
            });
        u16::try_from(index).unwrap_or(u16::MAX)
    }

    /// `player` is in the place `name` at `tick`. Ticks come in order.
    pub fn at(&mut self, player: PlayerId, tick: i32, name: u16) {
        let changes = self.changes.entry(player).or_default();
        if changes.last().is_none_or(|(_, last)| *last != name) {
            changes.push((tick, name));
        }
    }

    /// Somebody stood at `point` while in the place `name`.
    pub fn seen(&mut self, point: WorldPoint, name: u16) {
        let spot = [point.x, point.y, point.z].map(|value| (value / SPOT_SIZE).floor() as i32);
        *self.spots.entry(spot).or_default().entry(name).or_default() += 1;
    }

    pub fn finish(self) -> PlaceMap {
        let spots = self
            .spots
            .into_iter()
            .filter_map(|(spot, names)| {
                let (name, _) = names.into_iter().max_by_key(|(_, seen)| *seen)?;
                let [x, y, z] = spot.map(|value| (value as f32 + 0.5) * SPOT_SIZE);
                Some((WorldPoint::new(x, y, z), name))
            })
            .collect();
        PlaceMap {
            names: self.names,
            changes: self.changes,
            spots,
        }
    }
}

fn text(entity: &Entity, key: u64) -> Option<&str> {
    match entity.fields.get(&key)? {
        FieldValue::String(bytes) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

fn whole(entity: &Entity, key: Option<u64>) -> Option<u64> {
    match entity.fields.get(&key?)? {
        FieldValue::U64(value) => Some(*value),
        FieldValue::U32(value) => Some(u64::from(*value)),
        FieldValue::I64(value) => u64::try_from(*value).ok(),
        FieldValue::I32(value) => u64::try_from(*value).ok(),
        _ => None,
    }
}

fn decimal(entity: &Entity, key: Option<u64>) -> Option<f32> {
    match entity.fields.get(&key?)? {
        FieldValue::F32(value) => Some(*value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(steam: u64) -> PlayerId {
        PlayerId::new(Some(steam), None)
    }

    #[test]
    fn a_player_stays_in_a_place_until_the_next_one() {
        let mut builder = PlaceMapBuilder::default();
        let (mid, site) = (builder.name("Middle"), builder.name("BombsiteA"));
        for (tick, name) in [(10, mid), (11, mid), (50, site), (90, mid)] {
            builder.at(player(7), tick, name);
        }
        let places = builder.finish();
        assert_eq!(places.of_player(&player(7), 9), None);
        assert_eq!(places.of_player(&player(7), 10), Some("Middle"));
        assert_eq!(places.of_player(&player(7), 49), Some("Middle"));
        assert_eq!(places.of_player(&player(7), 50), Some("BombsiteA"));
        assert_eq!(places.of_player(&player(7), 500), Some("Middle"));
        assert_eq!(places.of_player(&player(8), 50), None);
        assert_eq!(places.names(), ["Middle", "BombsiteA"]);
    }

    #[test]
    fn a_point_gets_the_name_most_players_close_to_it_had() {
        let mut builder = PlaceMapBuilder::default();
        let (mid, site) = (builder.name("Middle"), builder.name("BombsiteA"));
        for step in 0..6 {
            builder.seen(WorldPoint::new(step as f32 * 40.0, 0.0, 0.0), mid);
        }
        // One player whose place had not been updated yet.
        builder.seen(WorldPoint::new(0.0, 40.0, 0.0), site);
        for step in 0..12 {
            builder.seen(WorldPoint::new(2000.0 + step as f32 * 40.0, 0.0, 0.0), site);
        }
        let places = builder.finish();
        assert_eq!(
            places.near(WorldPoint::new(0.0, 45.0, 10.0)),
            Some("Middle")
        );
        assert_eq!(
            places.near(WorldPoint::new(2100.0, 0.0, 0.0)),
            Some("BombsiteA")
        );
        assert_eq!(places.near(WorldPoint::new(9000.0, 0.0, 0.0)), None);
        assert_eq!(PlaceMap::default().near(WorldPoint::ZERO), None);
    }
}
