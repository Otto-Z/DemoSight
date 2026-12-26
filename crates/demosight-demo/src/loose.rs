//! Weapons that nobody carries: where a gun, a grenade or the C4 that someone dropped flies,
//! tumbles and lies, until somebody picks it up or the round is over.

use crate::fields::{read_f32, read_vec3, weapon_lookup_name};
use demosight_domain::WorldPoint;
use pbdems2::entity::Entity;
use serde::{Deserialize, Serialize};
use std::ops::Range;

const ORIGIN: &str = "CBodyComponent.m_skeletonInstance.m_vecOrigin";
const CELLS: [&str; 3] = ["m_cellX", "m_cellY", "m_cellZ"];
const OFFSETS: [&str; 3] = ["m_vecX", "m_vecY", "m_vecZ"];
const ANGLES: &str = "CBodyComponent.m_skeletonInstance.m_angRotation";
const OWNER: &str = "m_hOwnerEntity";
const EFFECTS: &str = "m_fEffects";
/// Of `m_fEffects`: the game does not draw it.
const HIDDEN: u64 = 32;
/// The handle of nothing.
const NOBODY: u32 = 0x00ff_ffff;
/// Less than this is the last trembling of something that lies still.
const STILL: f32 = 0.05;
/// Shorter than this, it only changed hands.
const SHORTEST_TICKS: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub position: WorldPoint,
    /// Pitch, yaw and roll in degrees, as the game has them.
    pub angles: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loose {
    /// As in `TickStore::weapon_names`.
    pub weapon: String,
    pub ticks: Range<i32>,
    /// From each tick at which it moved, in order.
    pub poses: Vec<(i32, Pose)>,
}

impl Loose {
    /// `None` before it was dropped and after it is gone.
    pub fn pose_at(&self, tick: f64) -> Option<Pose> {
        if tick < f64::from(self.ticks.start) || tick >= f64::from(self.ticks.end) {
            return None;
        }
        let next = self
            .poses
            .partition_point(|(since, _)| f64::from(*since) <= tick);
        let (_, from) = self.poses[next.checked_sub(1)?];
        let Some((until, to)) = self.poses.get(next) else {
            return Some(from);
        };
        // It has not moved before the tick that says so.
        let share = (tick - f64::from(until - 1)).max(0.0) as f32;
        let between = |a: f32, b: f32| a + (b - a) * share;
        let (a, b) = (from.position, to.position);
        Some(Pose {
            position: WorldPoint::new(between(a.x, b.x), between(a.y, b.y), between(a.z, b.z)),
            angles: std::array::from_fn(|axis| {
                let turned = (to.angles[axis] - from.angles[axis] + 180.0).rem_euclid(360.0);
                from.angles[axis] + (turned - 180.0) * share
            }),
        })
    }
}

/// The paths of what is read here that `class` has, for the filter of the parser.
pub(crate) fn paths(serializer: &pbdems2::entity::Serializer) -> Vec<String> {
    let axes = CELLS.into_iter().chain(OFFSETS);
    let mut paths: Vec<String> = axes.map(|axis| format!("{ORIGIN}.{axis}")).collect();
    paths.extend([ANGLES, OWNER, EFFECTS].map(str::to_string));
    paths.retain(|path| serializer.resolve_field_key(path).is_some());
    paths
}

#[derive(Clone, Copy)]
struct Keys {
    cells: [Option<u64>; 3],
    offsets: [Option<u64>; 3],
    angles: Option<u64>,
    owner: Option<u64>,
    effects: Option<u64>,
}

impl Keys {
    fn of(ctx: &awpy::Context, class: &str) -> Option<Self> {
        awpy::weapon_info(class)?;
        let fields = ctx.serializers().get(class)?;
        let key = |path: &str| fields.resolve_field_key(path);
        let axis = |part: &str| key(&format!("{ORIGIN}.{part}"));
        Some(Self {
            cells: CELLS.map(axis),
            offsets: OFFSETS.map(axis),
            angles: key(ANGLES),
            owner: key(OWNER),
            effects: key(EFFECTS),
        })
    }

    fn pose(&self, weapon: &Entity) -> Option<Pose> {
        if weapon.get_handle(self.owner)? != NOBODY {
            return None;
        }
        if weapon.get_u64(self.effects).unwrap_or(0) & HIDDEN != 0 {
            return None;
        }
        let axis = |axis: usize| {
            let cell = weapon.get_u64(self.cells[axis])?;
            let offset = read_f32(weapon, self.offsets[axis])?;
            Some(awpy::cell_to_world(i32::try_from(cell).ok()?, offset))
        };
        Some(Pose {
            position: WorldPoint::new(axis(0)?, axis(1)?, axis(2)?),
            angles: read_vec3(weapon, self.angles)?,
        })
    }
}

/// Follows the weapons of a demo from tick to tick.
#[derive(Default)]
pub(crate) struct Tracker {
    /// By the number of the class: `None` until one is seen, and then only for weapons.
    classes: Vec<Option<Option<Keys>>>,
    open: Vec<((i32, u32), Loose)>,
    done: Vec<Loose>,
}

impl Tracker {
    pub(crate) fn read(&mut self, ctx: &awpy::Context) {
        let tick = ctx.tick();
        for (_, weapon) in ctx.entities().iter() {
            let class = usize::try_from(weapon.class_id).unwrap_or(0);
            if class >= self.classes.len() {
                self.classes.resize(class + 1, None);
            }
            let keys = *self.classes[class]
                .get_or_insert_with(|| Keys::of(ctx, weapon.class_name.as_ref()));
            let Some(pose) = keys
                .filter(|_| weapon.active)
                .and_then(|keys| keys.pose(weapon))
            else {
                continue;
            };
            let name = || weapon_lookup_name(ctx, weapon).unwrap_or("");
            self.see(tick, (weapon.index, weapon.serial), pose, name);
        }
        self.end_all(|loose| loose.ticks.end <= tick);
    }

    fn see(
        &mut self,
        tick: i32,
        entity: (i32, u32),
        pose: Pose,
        name: impl FnOnce() -> &'static str,
    ) {
        let known = self.open.iter_mut().find(|(open, _)| *open == entity);
        let Some((_, loose)) = known else {
            let loose = Loose {
                weapon: name().to_string(),
                ticks: tick..tick + 1,
                poses: vec![(tick, pose)],
            };
            self.open.push((entity, loose));
            return;
        };
        loose.ticks.end = tick + 1;
        let moved = |(_, last): &(i32, Pose)| {
            let turned = (0..3).any(|axis| (last.angles[axis] - pose.angles[axis]).abs() > STILL);
            turned || last.position.distance(pose.position) > STILL
        };
        if loose.poses.last().is_none_or(moved) {
            loose.poses.push((tick, pose));
        }
    }

    fn end_all(&mut self, is_over: impl Fn(&Loose) -> bool) {
        let ended = self.open.extract_if(.., |(_, loose)| is_over(loose));
        let whole = ended.map(|(_, loose)| loose).filter(|loose| {
            !loose.weapon.is_empty() && loose.ticks.end - loose.ticks.start >= SHORTEST_TICKS
        });
        self.done.extend(whole);
    }

    pub(crate) fn finish(mut self) -> Vec<Loose> {
        self.end_all(|_| true);
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_gun_flies_lies_and_is_picked_up() {
        let pose = |x: f32, yaw: f32| Pose {
            position: WorldPoint::new(x, 0.0, 0.0),
            angles: [0.0, yaw, 90.0],
        };
        let mut tracker = Tracker::default();
        let ticks = [(100, 0.0, 170.0), (101, 10.0, -170.0), (102, 10.0, -170.0)];
        for (tick, x, yaw) in ticks
            .into_iter()
            .chain((103..120).map(|t| (t, 10.0, -170.0)))
        {
            tracker.see(tick, (7, 1), pose(x, yaw), || "ak47");
            tracker.end_all(|loose| loose.ticks.end <= tick);
        }
        // Later it is dropped again, and moves after it has lain for a while.
        for (tick, x) in [(200, 0.0), (201, 0.0), (202, 0.0), (203, 8.0)] {
            tracker.end_all(|loose| loose.ticks.end < tick);
            tracker.see(tick, (7, 1), pose(x, 0.0), || "ak47");
        }
        let loose = tracker.finish();
        assert_eq!(loose.len(), 2);
        assert_eq!(
            (loose[0].ticks.clone(), loose[0].poses.len()),
            (100..120, 2)
        );
        assert_eq!(loose[0].pose_at(99.5), None);
        assert_eq!(loose[0].pose_at(120.0), None);
        let half_way = loose[0].pose_at(100.5).unwrap();
        assert_eq!(half_way.position.x, 5.0);
        assert_eq!(half_way.angles[1], 180.0, "the short way around");
        assert_eq!(loose[1].pose_at(201.5).unwrap().position.x, 0.0);
        assert_eq!(loose[1].pose_at(202.5).unwrap().position.x, 4.0);
    }
}
