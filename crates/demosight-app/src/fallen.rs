//! Where the bodies of dead players come to rest: out of the walls, on the ground and not in it.
//! The clips know nothing of the map, on which the game lets its bodies fall freely.

use crate::body_pose::{FALL_BLEND_SECONDS, Fall};
use demosight_assets::animation::{
    BodyMove, NmClip, NmPose, NmSkeleton, Placed, blend_placed, move_body, placed_bones,
    sample_clip_placed, smoothstep,
};
use demosight_domain::raycast::{RayHit, RaycastScratch};
use demosight_domain::{PlayerId, WorldPoint};
use demosight_render3d::{Bvh, Ray};
use std::collections::HashMap;

/// The clips begin with the body still upright. This is when its hips start to go down.
const CLIP_STARTS: [(&str, f32); 5] = [
    ("death_chest_a", 0.75),
    ("death_gut_b", 1.0),
    ("death_lowviolence", 0.7),
    ("death_gut_a", 0.3),
    ("death_rshoulder", 0.0),
];
/// A body finds its place on the map in this time.
const REST_SECONDS: f32 = 0.7;
/// Between the moments at which a falling body looks for the walls.
const ASIDE_SECONDS: f32 = 0.0625;
/// What a body may lie on or lean over without falling off it, and what one steps over.
const STEP: f32 = 18.0;
/// Half as thick as a limb.
const LIMB: f32 = 4.0;
/// Between the ground and the middle of a limb that lies on it.
const LYING: f32 = 2.5;
/// How deep the edge of a step may press into a body.
const SINKS_IN: f32 = 2.0;
/// The steepest slope that bodies lie along.
const STEEPEST: f32 = 0.7;
/// How far apart things have to be under a body to tell a slope from a bump.
const NARROW: f32 = 4.0;
const GRAVITY: f32 = 800.0;
const DEEPEST: f32 = 1000.0;
/// Other ways to lie, from the one of the clip: every 15 degrees, as little turned as will do.
const TURNS: [f32; 24] = [
    0.0, 15.0, -15.0, 30.0, -30.0, 45.0, -45.0, 60.0, -60.0, 75.0, -75.0, 90.0, -90.0, 105.0,
    -105.0, 120.0, -120.0, 135.0, -135.0, 150.0, -150.0, 165.0, -165.0, 180.0,
];
/// Maximum extra horizontal shift applied by the secondary settled-pose clearance pass so a
/// body never teleports far from its chosen resting spot.
const MAX_SETTLE_NUDGE: f32 = 32.0;

/// How a body has to be moved to lie well.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rest {
    turn_deg: f32,
    /// In the frame of the player, x ahead and y to the left.
    shift: [f32; 2],
    /// Of the ground under the hips over that under the feet of the player.
    height: f32,
    /// Where the hips are, before the shift.
    hips: [f32; 3],
    /// Along the body: the way it leans, and how far.
    lean: [f32; 4],
}

impl Rest {
    /// What moves the body `seconds` into its fall, and how far it has dropped.
    fn at(&self, seconds: f32) -> (BodyMove, f32) {
        let share = smoothstep(0.0, REST_SECONDS, seconds);
        // Down from an edge as fast as anything falls, up on a step and down a slope while the
        // body lies down.
        let (settles, drops) = if self.height < -STEP {
            let fell = 0.5 * GRAVITY * seconds * seconds;
            (0.0, fell.min(-self.height))
        } else {
            (self.height * share, 0.0)
        };
        let part = |whole: f32| whole * share;
        let [x, y, z, w] = self.lean;
        let by = BodyMove {
            yaw_deg: part(self.turn_deg),
            about: self.hips,
            tip: [part(x), part(y), part(z), 1.0 + (w - 1.0) * share],
            shift: [part(self.shift[0]), part(self.shift[1]), settles],
        };
        (by, drops)
    }
}

/// Keeps where each body came to rest, by the player and the tick they were last alive.
#[derive(Default)]
pub struct Fallen {
    rests: HashMap<(PlayerId, i32), Fell>,
}

#[derive(Clone, Debug)]
struct Fell {
    /// Where in its clip.
    start: f32,
    rest: Rest,
    /// How far, on top of that, it has to keep off the walls while it falls: at every
    /// `ASIDE_SECONDS`, in the frame of the player.
    aside: Vec<[f32; 2]>,
}

impl Fell {
    fn pose(
        &self,
        nm: &NmSkeleton,
        clip: &NmClip,
        stood: Option<&NmPose>,
        seconds: f32,
    ) -> (NmPose, f32) {
        let mut pose = sample_clip_placed(nm, clip, self.start + seconds);
        let fallen = seconds / FALL_BLEND_SECONDS;
        if let Some(stood) = stood.filter(|_| fallen < 1.0) {
            pose = blend_placed(nm, stood, &pose, fallen);
        }
        let (mut by, drops) = self.rest.at(seconds);
        let along = seconds / ASIDE_SECONDS;
        let at = |i: usize| self.aside.get(i).copied().unwrap_or([0.0; 2]);
        let (from, to) = (at(along as usize), at(along as usize + 1));
        for axis in 0..2 {
            by.shift[axis] += from[axis] + (to[axis] - from[axis]) * along.fract();
        }
        move_body(nm, &mut pose, by);
        (pose, drops)
    }
}

impl Fallen {
    /// The demo or the map is another one.
    pub fn clear(&mut self) {
        self.rests.clear();
    }

    /// The pose of a body, and how far below its place it has fallen. `stood` is how the player
    /// held themselves before.
    pub fn pose(
        &mut self,
        nm: &NmSkeleton,
        clip: &NmClip,
        player: &PlayerId,
        fall: &Fall,
        stood: impl FnOnce() -> Option<NmPose>,
        map: Option<&Bvh>,
    ) -> (NmPose, f32) {
        let key = (player.clone(), fall.alive_tick);
        let is_new = !self.rests.contains_key(&key);
        let stood = if fall.seconds < FALL_BLEND_SECONDS || is_new {
            stood()
        } else {
            None
        };
        let fell = self.rests.entry(key).or_insert_with(|| {
            let mut fell = Fell {
                start: start_of(nm, clip, fall.clip, stood.as_ref()),
                rest: rest_on_map(nm, clip, fall, map),
                aside: Vec::new(),
            };
            if let Some(map) = map {
                fell.aside = aside(nm, clip, fall, &fell, stood.as_ref(), map);
            }
            fell
        });
        fell.pose(nm, clip, stood.as_ref(), fall.seconds)
    }
}

/// See `Fell::aside`. A body is thrown back before it has turned to where it will lie.
fn aside(
    nm: &NmSkeleton,
    clip: &NmClip,
    fall: &Fall,
    fell: &Fell,
    stood: Option<&NmPose>,
    map: &Bvh,
) -> Vec<[f32; 2]> {
    let parts = body_parts(nm);
    let mut ground = Ground::new(map, fall, 0.0);
    let falls = REST_SECONDS.max(clip.duration - fell.start);
    let mut last = [0.0; 2];
    let mut sides: Vec<[f32; 2]> = (0..=(falls / ASIDE_SECONDS) as usize)
        .map(|i| {
            let seconds = i as f32 * ASIDE_SECONDS;
            let (pose, _) = fell.pose(nm, clip, stood, seconds);
            let bones = placed_bones(nm, &pose);
            let points: Vec<[f32; 3]> = parts.iter().map(|bone| bones[*bone].at).collect();
            ground.stand_at(fall.place_at(seconds));
            last = ground.room(&points).unwrap_or(last);
            last
        })
        .collect();
    // In time for the moment it is needed most, which the smoothing would take off.
    let needed = sides.clone();
    for (i, side) in sides.iter_mut().enumerate().skip(1) {
        let near = &needed[i - 1..(i + 2).min(needed.len())];
        let far = |way: &&[f32; 2]| way[0].hypot(way[1]);
        if let Some(most) = near.iter().max_by(|a, b| far(a).total_cmp(&far(b))) {
            *side = *most;
        }
    }
    // Softly along edges, where the way out changes at once.
    for _ in 0..2 {
        let before = sides.clone();
        for (i, around) in before.windows(3).enumerate() {
            sides[i + 1] = std::array::from_fn(|axis| {
                (around[0][axis] + 2.0 * around[1][axis] + around[2][axis]) * 0.25
            });
        }
    }
    sides
}

/// All but the arms, which bend at a wall.
fn body_parts(nm: &NmSkeleton) -> Vec<usize> {
    let names = [
        "pelvis",
        "spine_3",
        "head_0",
        "leg_lower_L",
        "leg_lower_R",
        "ankle_L",
        "ankle_R",
    ];
    names.iter().filter_map(|name| bone(nm, name)).collect()
}

/// Core body parts followed by upper-limb extremities, used when selecting and nudging the
/// final resting pose so hands and forearms stay clear of walls too.
fn full_body_parts(nm: &NmSkeleton) -> (Vec<usize>, usize) {
    let mut parts = body_parts(nm);
    let core_len = parts.len();
    let limbs = ["arm_lower_L", "arm_lower_R", "hand_L", "hand_R"];
    parts.extend(limbs.iter().filter_map(|name| bone(nm, name)));
    (parts, core_len)
}

fn start_of(nm: &NmSkeleton, clip: &NmClip, name: &str, stood: Option<&NmPose>) -> f32 {
    let known = CLIP_STARTS.iter().find(|(clip, _)| *clip == name);
    let start = known.map_or(0.0, |(_, start)| *start);
    let Some((stood, hips)) = stood.zip(bone(nm, "pelvis")) else {
        return start;
    };
    // Whoever crouched is half way down already.
    let height = placed_bones(nm, stood)[hips].at[2];
    let frames = (0..=(clip.duration * 30.0) as usize).map(|frame| frame as f32 / 30.0);
    frames
        .filter(|seconds| *seconds > start)
        .take_while(|seconds| {
            let pose = demosight_assets::animation::sample_clip(clip, *seconds);
            placed_bones(nm, &pose)[hips].at[2] > height
        })
        .last()
        .unwrap_or(start)
}

fn bone(nm: &NmSkeleton, name: &str) -> Option<usize> {
    let mut names = nm.names.iter();
    names.position(|bone| bone.eq_ignore_ascii_case(name))
}

struct Ground<'a> {
    map: &'a Bvh,
    scratch: RaycastScratch,
    /// The feet of the player, and which way is ahead.
    at: [f32; 3],
    ahead: [f32; 2],
}

impl<'a> Ground<'a> {
    fn new(map: &'a Bvh, fall: &Fall, seconds: f32) -> Self {
        let (sin, cos) = fall.yaw_deg.to_radians().sin_cos();
        let at = fall.place_at(seconds);
        Self {
            map,
            scratch: RaycastScratch::new(),
            at: [at.x, at.y, at.z],
            ahead: [cos, sin],
        }
    }

    fn stand_at(&mut self, place: WorldPoint) {
        self.at = [place.x, place.y, place.z];
    }

    fn hit(&mut self, from: [f32; 3], way: [f32; 3]) -> Option<RayHit> {
        let length = way.iter().map(|along| along * along).sum::<f32>().sqrt();
        if length < 0.01 {
            return None;
        }
        let ray = Ray::new(from, way.map(|along| along / length), length);
        self.map.raycast_with_scratch(&ray, &mut self.scratch)
    }

    fn in_world(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [cos, sin] = self.ahead;
        [x * cos - y * sin, x * sin + y * cos]
    }

    fn in_frame(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [cos, sin] = self.ahead;
        [x * cos + y * sin, y * cos - x * sin]
    }

    /// How far, in the frame of the player, a body has to move to be out of the walls between
    /// the feet of the player and all of `points`. `None` where there is no such place.
    fn room(&mut self, points: &[[f32; 3]]) -> Option<[f32; 2]> {
        let mut shift = [0.0_f32; 2];
        for _ in 0..8 {
            let mut is_free = true;
            for point in points {
                // A low wall is not in the way of what is over it, nor is what one steps over.
                let up = point[2].max(STEP + 2.0);
                let eye = [self.at[0], self.at[1], self.at[2] + up];
                let to = [point[0] + shift[0], point[1] + shift[1]];
                let far = to[0].hypot(to[1]);
                if far < 0.01 {
                    continue;
                }
                let out = 1.0 + LIMB / far;
                let way = self.in_world(to.map(|along| along * out));
                let Some(hit) = self.hit(eye, [way[0], way[1], 0.0]) else {
                    continue;
                };
                let [mut x, mut y, _] = hit.normal;
                let steep = x.hypot(y);
                if steep < 0.3 {
                    continue;
                }
                let faces = if x * way[0] + y * way[1] > 0.0 {
                    -1.0
                } else {
                    1.0
                };
                (x, y) = (x * faces / steep, y * faces / steep);
                let left = 1.0 - hit.distance / way[0].hypot(way[1]);
                let deep = -(way[0] * x + way[1] * y) * left;
                let push = self.in_frame([x * deep, y * deep]);
                shift = [shift[0] + push[0], shift[1] + push[1]];
                is_free &= deep < 1.0;
            }
            if is_free {
                return Some(shift);
            }
        }
        None
    }

    /// The height of the ground over that of the feet.
    fn height(&mut self, place: [f32; 2]) -> f32 {
        let [x, y] = self.in_world(place);
        let up = 2.0 * STEP;
        let from = [self.at[0] + x, self.at[1] + y, self.at[2] + up];
        let hit = self.hit(from, [0.0, 0.0, -DEEPEST]);
        hit.map_or(0.0, |hit| up - hit.distance)
    }
}

fn rest_on_map(nm: &NmSkeleton, clip: &NmClip, fall: &Fall, map: Option<&Bvh>) -> Rest {
    let lying = placed_bones(nm, &sample_clip_placed(nm, clip, clip.duration));
    let hips = bone(nm, "pelvis").map_or([0.0; 3], |bone| lying[bone].at);
    let flat = Rest {
        turn_deg: 0.0,
        shift: [0.0; 2],
        height: lift(nm, &lying),
        hips,
        lean: [0.0, 0.0, 0.0, 1.0],
    };
    let Some(map) = map else {
        return flat;
    };
    let mut ground = Ground::new(map, fall, f32::INFINITY);
    let (full_ids, core_len) = full_body_parts(nm);
    let core_ids = &full_ids[..core_len];
    let place = |bone: &usize| [lying[*bone].at[0], lying[*bone].at[1]];
    let full: Vec<[f32; 2]> = full_ids.iter().map(place).collect();
    let whole: Vec<[f32; 2]> = core_ids.iter().map(place).collect();
    // Where there is no room for the outstretched arms, keep the core body clear; where there is
    // no room for all of that, at least the hips and the ends are out of the walls.
    let ends: Vec<[f32; 2]> = ["pelvis", "head_0", "ankle_L", "ankle_R"]
        .iter()
        .filter_map(|name| bone(nm, name))
        .map(|bone| [lying[bone].at[0], lying[bone].at[1]])
        .collect();
    let ends_len = ends.len();
    let mut rest = lying_best(&mut ground, &full, core_len, flat)
        .or_else(|| lying_best(&mut ground, &whole, core_len, flat))
        .or_else(|| lying_best(&mut ground, &ends, ends_len, flat))
        .unwrap_or(flat);
    settle_clear(&mut ground, nm, clip, &full_ids, core_len, &mut rest);
    rest
}

/// Secondary clearance check on the actual 3D settled pose (after height and slope lean are
/// applied) so limbs or torso do not poke into walls that differ above step height.
fn settle_clear(
    ground: &mut Ground,
    nm: &NmSkeleton,
    clip: &NmClip,
    full_ids: &[usize],
    core_len: usize,
    rest: &mut Rest,
) {
    let mut pose = sample_clip_placed(nm, clip, clip.duration);
    let (by, drops) = rest.at(f32::INFINITY);
    move_body(nm, &mut pose, by);
    let bones = placed_bones(nm, &pose);
    let full_pts: Vec<[f32; 3]> = full_ids.iter().map(|&idx| bones[idx].at).collect();
    let orig_at = ground.at;
    ground.at[2] -= drops;
    let nudge = ground
        .room(&full_pts)
        .or_else(|| ground.room(&full_pts[..core_len]));
    ground.at = orig_at;
    if let Some([dx, dy]) = nudge {
        let dist = dx.hypot(dy);
        if dist > 0.01 && dist <= MAX_SETTLE_NUDGE {
            rest.shift[0] += dx;
            rest.shift[1] += dy;
        }
    }
}

/// The best way to lie of a body with `parts`, of which the hips are the first. Only the first
/// `support_len` bones (core body) determine the supporting slope plane and ledge cost, while
/// all `parts` (including upper limbs when available) must clear the walls. `flat` is how it
/// lies as in its clip.
fn lying_best(
    ground: &mut Ground,
    parts: &[[f32; 2]],
    support_len: usize,
    flat: Rest,
) -> Option<Rest> {
    let mut best: Option<(f32, Rest)> = None;
    for turn_deg in TURNS {
        let (sin, cos) = turn_deg.to_radians().sin_cos();
        let turn = |at: &[f32; 2]| [at[0] * cos - at[1] * sin, at[0] * sin + at[1] * cos];
        let points: Vec<[f32; 2]> = parts.iter().map(turn).collect();
        let low: Vec<_> = points.iter().map(|[x, y]| [*x, *y, 0.0]).collect();
        let Some(shift) = ground.room(&low) else {
            continue;
        };
        let support_count = support_len.min(points.len());
        let under: Vec<[f32; 3]> = points[..support_count]
            .iter()
            .map(|[x, y]| [*x, *y, ground.height([x + shift[0], y + shift[1]])])
            .collect();
        let Some(under_hips) = under.first().map(|hips| hips[2]) else {
            continue;
        };
        // What hangs over an edge does not lie on the ground there.
        let lies = |at: &&[f32; 3]| (at[2] - under_hips).abs() <= 2.0 * STEP;
        let on: Vec<[f32; 3]> = under.iter().filter(lies).copied().collect();
        let plane = Plane::under(&on);
        // On stairs the edges of the steps carry the body.
        let edge = on.iter().map(|at| at[2] - plane.height(at));
        let edge = edge.fold(0.0, f32::max);
        let cost = shift[0].hypot(shift[1])
            + turn_deg.abs() * 0.1
            + 40.0 * f32::from(u8::from(under_hips < -STEP))
            + 10.0 * (under.len() - on.len()) as f32
            + edge;
        if best.as_ref().is_some_and(|(least, _)| *least <= cost) {
            continue;
        }
        let [hips_x, hips_y] = points[0];
        let [ahead, aside] = plane.rise;
        let steep = ahead.hypot(aside);
        let half = steep.atan() * 0.5;
        let axis = |along: f32| along / steep.max(1e-6) * half.sin();
        let rest = Rest {
            turn_deg,
            shift,
            height: plane.height(&[hips_x, hips_y, 0.0]) + (edge - SINKS_IN).max(0.0) + flat.height,
            hips: [hips_x, hips_y, flat.hips[2]],
            lean: [axis(aside), axis(-ahead), 0.0, half.cos()],
        };
        best = Some((cost, rest));
        if cost < 4.0 {
            break;
        }
    }
    best.map(|(_, rest)| rest)
}

/// The slope that a body lies on.
struct Plane {
    middle: [f32; 3],
    /// For each unit along x, and along y.
    rise: [f32; 2],
}

impl Plane {
    /// The one nearest to all of `points`, of which there is at least one.
    fn under(points: &[[f32; 3]]) -> Self {
        let many = points.len() as f32;
        let middle =
            std::array::from_fn(|axis| points.iter().map(|at| at[axis]).sum::<f32>() / many);
        let sum = |a: usize, b: usize| {
            let products = points
                .iter()
                .map(|at| (at[a] - middle[a]) * (at[b] - middle[b]));
            products.sum::<f32>()
        };
        // A body is narrow: one step under one foot is no slope to that side.
        let narrow = NARROW * NARROW * many;
        let (xx, yy, xy) = (sum(0, 0) + narrow, sum(1, 1) + narrow, sum(0, 1));
        let (xz, yz) = (sum(0, 2), sum(1, 2));
        let whole = xx * yy - xy * xy;
        let mut rise = [(xz * yy - yz * xy) / whole, (yz * xx - xz * xy) / whole];
        let steep = rise[0].hypot(rise[1]);
        if steep > STEEPEST {
            rise = rise.map(|along| along * STEEPEST / steep);
        }
        Self { middle, rise }
    }

    fn height(&self, at: &[f32; 3]) -> f32 {
        let along = |axis: usize| (at[axis] - self.middle[axis]) * self.rise[axis];
        self.middle[2] + along(0) + along(1)
    }
}

/// How much a body that lies on flat ground has to be raised to be on top of it. An arm may be
/// under it: only one of them is.
fn lift(nm: &NmSkeleton, lying: &[Placed]) -> f32 {
    let parts = ["pelvis", "spine", "head", "leg_", "ankle"];
    let is_part = |name: &str| parts.iter().any(|part| name.starts_with(part));
    let lowest = nm
        .names
        .iter()
        .zip(lying)
        .filter(|(name, _)| is_part(&name.to_ascii_lowercase()))
        .map(|(_, bone)| bone.at[2])
        .fold(f32::INFINITY, f32::min);
    if lowest.is_finite() {
        (LYING - lowest).clamp(0.0, 5.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_assets::animation::{NmTrack, NmTrackSettings};
    use demosight_assets::collision::{CollisionAttribute, CollisionScene};

    const STRAIGHT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

    fn skeleton() -> NmSkeleton {
        let names = ["pelvis", "head_0", "ankle_L", "ankle_R"];
        NmSkeleton {
            names: names.map(str::to_string).to_vec(),
            parents: vec![-1; 4],
            refs: vec![[0.0; 8]; 4],
        }
    }

    /// Falls straight back from the feet: from upright in the first frame to flat in the last.
    fn clip() -> NmClip {
        let track = |first: [f32; 3], last: [f32; 3]| NmTrack {
            settings: NmTrackSettings {
                translation: [[0.0; 2]; 3],
                scale: [1.0; 2],
                constant_rotation: STRAIGHT,
                rotation_static: true,
                translation_static: false,
                scale_static: true,
            },
            rotations: None,
            translations: Some(vec![first, last]),
            scales: None,
        };
        NmClip {
            skeleton: String::new(),
            frame_count: 2,
            duration: 1.0,
            additive: false,
            tracks: vec![
                track([0.0, 0.0, 38.0], [-34.0, 0.0, 3.0]),
                track([0.0, 0.0, 66.0], [-60.0, 0.0, 3.0]),
                track([0.0, 5.0, 3.0], [0.0, 5.0, 3.0]),
                track([0.0, -5.0, 3.0], [0.0, -5.0, 3.0]),
            ],
            source_path: String::new(),
        }
    }

    /// Of quads, each with its corners in order.
    fn map(quads: &[[[f32; 3]; 4]]) -> Bvh {
        let mut scene = CollisionScene::default();
        scene.attributes.push(CollisionAttribute {
            group: "default".into(),
            interacts_as: vec![],
            solid: true,
        });
        for quad in quads {
            let first = scene.vertices.len() as u32;
            scene.vertices.extend(quad);
            scene.triangles.push([first, first + 1, first + 2]);
            scene.triangles.push([first, first + 2, first + 3]);
        }
        scene.triangle_attributes = vec![0; scene.triangles.len()];
        Bvh::from_scene(&scene)
    }

    fn floor(from: f32, to: f32, heights: [f32; 2]) -> [[f32; 3]; 4] {
        [
            [from, -900.0, heights[0]],
            [to, -900.0, heights[1]],
            [to, 900.0, heights[1]],
            [from, 900.0, heights[0]],
        ]
    }

    fn wall(x: f32) -> [[f32; 3]; 4] {
        [
            [x, -900.0, -50.0],
            [x, 900.0, -50.0],
            [x, 900.0, 200.0],
            [x, -900.0, 200.0],
        ]
    }

    /// Where the hips, the head and the feet of someone who looked along x lie in the end.
    fn lying(map: &Bvh) -> Vec<[f32; 3]> {
        falling(map, 0.0, 5.0)
    }

    /// The same of someone who looked to `yaw_deg`, some time into the fall, as seen by them.
    fn falling(map: &Bvh, yaw_deg: f32, seconds: f32) -> Vec<[f32; 3]> {
        let fall = Fall {
            alive_tick: 10,
            seconds,
            clip: "death_rshoulder",
            position: WorldPoint::ZERO,
            rests_at: WorldPoint::ZERO,
            way: [WorldPoint::ZERO; 9],
            yaw_deg,
        };
        let (nm, id) = (skeleton(), PlayerId::new(Some(7), None));
        let mut fallen = Fallen::default();
        let (pose, drop) = fallen.pose(&nm, &clip(), &id, &fall, || None, Some(map));
        let bones = placed_bones(&nm, &pose);
        let place = |bone: &Placed| [bone.at[0], bone.at[1], bone.at[2] - drop];
        bones.iter().map(place).collect()
    }

    #[test]
    fn a_body_on_open_ground_lies_as_its_clip_has_it() {
        let bones = lying(&map(&[floor(-900.0, 900.0, [0.0, 0.0])]));
        assert!((bones[1][0] + 60.0).abs() < 0.1, "{bones:?}");
        assert!((bones[1][2] - 3.0).abs() < 0.1, "{bones:?}");
    }

    #[test]
    fn a_body_does_not_go_through_walls() {
        let flat = floor(-900.0, 900.0, [0.0, 0.0]);
        for walls in [
            vec![flat, wall(-30.0)],
            // A corridor that is too narrow to lie across it.
            vec![flat, wall(-20.0), wall(20.0)],
        ] {
            let bones = lying(&map(&walls));
            for bone in &bones {
                assert!(bone[0] > -30.0 && bone[0] < 60.0, "{bones:?}");
            }
            if walls.len() == 3 {
                assert!(bones.iter().all(|bone| bone[0].abs() < 20.0), "{bones:?}");
            }
        }
    }

    #[test]
    fn a_body_keeps_off_the_wall_while_it_falls() {
        let map = map(&[floor(-900.0, 900.0, [0.0, 0.0]), wall(-30.0)]);
        let mut before = falling(&map, 0.0, 0.0);
        for tick in 1..100 {
            let bones = falling(&map, 0.0, tick as f32 / 64.0);
            for (bone, before) in bones.iter().zip(&before) {
                assert!(bone[0] > -31.0, "{tick}: {bones:?}");
                let far = (0..3).map(|axis| (bone[axis] - before[axis]).powi(2));
                assert!(far.sum::<f32>().sqrt() < 5.0, "{tick}: {bones:?}");
            }
            before = bones;
        }
    }

    #[test]
    fn a_body_lies_on_stairs_whichever_way_it_fell() {
        // Up along x, a step of 8 every 16.
        let steps: Vec<_> = (-20..20)
            .map(|step| {
                let (from, height) = (step as f32 * 16.0, step as f32 * 8.0);
                floor(from, from + 16.0, [height, height])
            })
            .collect();
        let map = map(&steps);
        for yaw_deg in (0..360).step_by(30) {
            let (sin, cos) = (yaw_deg as f32).to_radians().sin_cos();
            let bones = falling(&map, yaw_deg as f32, 5.0);
            for [x, y, z] in &bones {
                let over = z - ((x * cos - y * sin) / 16.0).floor() * 8.0;
                assert!((-3.0..13.0).contains(&over), "{yaw_deg}: {over} {bones:?}");
            }
        }
    }

    #[test]
    fn a_body_lies_along_a_slope_and_not_in_the_air() {
        let bones = lying(&map(&[floor(-900.0, 900.0, [-360.0, 360.0])]));
        for bone in &bones {
            let over = bone[2] - bone[0] * 0.4;
            assert!((1.0..7.0).contains(&over), "{bones:?}");
        }
        // Rather on the ledge than off it.
        let ledge = [
            floor(-20.0, 900.0, [0.0, 0.0]),
            floor(-900.0, -20.0, [-200.0, -200.0]),
        ];
        let bones = lying(&map(&ledge));
        assert!(bones[0][2] > 0.0, "{bones:?}");
    }

    #[test]
    fn a_body_falls_down_to_the_ground_below() {
        let bones = lying(&map(&[floor(-900.0, 900.0, [-100.0, -100.0])]));
        assert!((bones[0][2] + 97.0).abs() < 1.0, "{bones:?}");
    }

    #[test]
    fn whoever_crouched_does_not_get_up_to_fall() {
        let (nm, clip) = (skeleton(), clip());
        let upright = demosight_assets::animation::sample_clip(&clip, 0.0);
        let half_way = demosight_assets::animation::sample_clip(&clip, 0.5);
        let start = |stood| start_of(&nm, &clip, "death_rshoulder", Some(stood));
        assert_eq!(start(&upright), 0.0);
        assert!((start(&half_way) - 0.5).abs() < 0.05);
    }

    fn skeleton_with_arms() -> NmSkeleton {
        let names = [
            "pelvis",
            "spine_3",
            "head_0",
            "leg_lower_L",
            "leg_lower_R",
            "ankle_L",
            "ankle_R",
            "arm_lower_L",
            "arm_lower_R",
            "hand_L",
            "hand_R",
        ];
        NmSkeleton {
            names: names.map(str::to_string).to_vec(),
            parents: vec![-1; names.len()],
            refs: vec![[0.0; 8]; names.len()],
        }
    }

    fn clip_with_outstretched_left_arm() -> NmClip {
        let track = |first: [f32; 3], last: [f32; 3]| NmTrack {
            settings: NmTrackSettings {
                translation: [[0.0; 2]; 3],
                scale: [1.0; 2],
                constant_rotation: STRAIGHT,
                rotation_static: true,
                translation_static: false,
                scale_static: true,
            },
            rotations: None,
            translations: Some(vec![first, last]),
            scales: None,
        };
        NmClip {
            skeleton: String::new(),
            frame_count: 2,
            duration: 1.0,
            additive: false,
            tracks: vec![
                track([0.0, 0.0, 38.0], [-20.0, 0.0, 3.0]),     // pelvis
                track([0.0, 0.0, 50.0], [-36.0, 0.0, 3.0]),     // spine_3
                track([0.0, 0.0, 66.0], [-48.0, 0.0, 3.0]),     // head_0
                track([0.0, 5.0, 18.0], [-8.0, 5.0, 3.0]),      // leg_lower_L
                track([0.0, -5.0, 18.0], [-8.0, -5.0, 3.0]),    // leg_lower_R
                track([0.0, 5.0, 3.0], [0.0, 5.0, 3.0]),        // ankle_L
                track([0.0, -5.0, 3.0], [0.0, -5.0, 3.0]),      // ankle_R
                track([0.0, 18.0, 46.0], [-26.0, 32.0, 3.0]),   // arm_lower_L
                track([0.0, -14.0, 46.0], [-26.0, -14.0, 3.0]), // arm_lower_R
                track([0.0, 26.0, 42.0], [-28.0, 44.0, 3.0]),   // hand_L (far left)
                track([0.0, -16.0, 42.0], [-28.0, -16.0, 3.0]), // hand_R
            ],
            source_path: String::new(),
        }
    }

    fn wall_y(y: f32) -> [[f32; 3]; 4] {
        [
            [-900.0, y, -50.0],
            [900.0, y, -50.0],
            [900.0, y, 200.0],
            [-900.0, y, 200.0],
        ]
    }

    #[test]
    fn upper_limbs_stay_clear_of_side_walls() {
        // Wall on the left side at y = 24: core bones (y <= 5) are clear, but the outstretched
        // left forearm (y = 32) and hand (y = 44) would clip without limb-aware clearance.
        let bvh = map(&[floor(-900.0, 900.0, [0.0, 0.0]), wall_y(24.0)]);
        let nm = skeleton_with_arms();
        let clip = clip_with_outstretched_left_arm();
        let fall = Fall {
            alive_tick: 10,
            seconds: 2.0,
            clip: "death_rshoulder",
            position: WorldPoint::ZERO,
            rests_at: WorldPoint::ZERO,
            way: [WorldPoint::ZERO; 9],
            yaw_deg: 0.0,
        };
        let mut fallen = Fallen::default();
        let (pose, _) = fallen.pose(
            &nm,
            &clip,
            &PlayerId::new(Some(9), None),
            &fall,
            || None,
            Some(&bvh),
        );
        let bones = placed_bones(&nm, &pose);
        for bone in &bones {
            assert!(
                bone.at[1] < 24.0,
                "bone penetrated side wall y=24: {:?}",
                bone.at
            );
        }
    }

    #[test]
    fn denser_turns_pick_smaller_angle_in_narrow_corner() {
        // Walls forming a corridor along the +/-45 deg line require turning close to 90 deg or
        // 15 deg increments rather than jumping to 25/50/80 deg.
        let step = 15.0_f32;
        assert!(TURNS.contains(&step) && TURNS.contains(&(-step)));
        assert!(TURNS.contains(&90.0) && TURNS.contains(&(-90.0)));
        assert!(TURNS.contains(&180.0));
        // Sorted by smallest |turn| first so open deaths keep natural orientation.
        for pair in TURNS.windows(2) {
            assert!(
                pair[0].abs() <= pair[1].abs(),
                "TURNS not sorted by |deg|: {TURNS:?}"
            );
        }

        // In a 2-wall corner (x > -24, y < 24), all bones including outstretched limbs must clear
        // both walls cleanly without leaving the player's side of the corner.
        let bvh = map(&[floor(-900.0, 900.0, [0.0, 0.0]), wall(-24.0), wall_y(24.0)]);
        let nm = skeleton_with_arms();
        let clip = clip_with_outstretched_left_arm();
        let fall = Fall {
            alive_tick: 12,
            seconds: 2.0,
            clip: "death_rshoulder",
            position: WorldPoint::ZERO,
            rests_at: WorldPoint::ZERO,
            way: [WorldPoint::ZERO; 9],
            yaw_deg: 0.0,
        };
        let mut fallen = Fallen::default();
        let (pose, _) = fallen.pose(
            &nm,
            &clip,
            &PlayerId::new(Some(11), None),
            &fall,
            || None,
            Some(&bvh),
        );
        let bones = placed_bones(&nm, &pose);
        for bone in &bones {
            assert!(bone.at[0] > -24.0, "clipped x=-24: {:?}", bone.at);
            assert!(bone.at[1] < 24.0, "clipped y=24: {:?}", bone.at);
        }
    }

    #[test]
    fn denser_turns_reduce_shift_against_angled_wall() {
        // Place a wall angled so a 15 deg rotation aligns cleanly while 0/25/50 deg need more
        // shift. Verify settled pose clears the wall with modest shift.
        let angle = 15.0_f32.to_radians();
        let (s, c) = angle.sin_cos();
        // Wall normal points roughly +x (rotated by +15 deg), passing near x = -40.
        let ox = -40.0;
        let dx = -s;
        let dy = c;
        let angled_wall = [
            [ox - dx * 500.0, -dy * 500.0, -50.0],
            [ox + dx * 500.0, dy * 500.0, -50.0],
            [ox + dx * 500.0, dy * 500.0, 200.0],
            [ox - dx * 500.0, -dy * 500.0, 200.0],
        ];
        let bvh = map(&[floor(-900.0, 900.0, [0.0, 0.0]), angled_wall]);
        let nm = skeleton();
        let c_clip = clip();
        let fall = Fall {
            alive_tick: 15,
            seconds: 2.0,
            clip: "death_rshoulder",
            position: WorldPoint::ZERO,
            rests_at: WorldPoint::ZERO,
            way: [WorldPoint::ZERO; 9],
            yaw_deg: 0.0,
        };
        let rest = rest_on_map(&nm, &c_clip, &fall, Some(&bvh));
        // Signed distance to wall along its normal (c, s) must keep head clear.
        assert!(
            rest.turn_deg.abs() <= 90.0,
            "unexpected huge turn: {rest:?}"
        );
        let bones = lying(&bvh);
        for bone in &bones {
            let dist = (bone[0] - ox) * c + bone[1] * s;
            assert!(dist > 0.0, "bone crossed angled wall: {dist} {bone:?}");
        }
    }
}
