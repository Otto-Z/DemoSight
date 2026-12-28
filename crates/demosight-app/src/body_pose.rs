//! How the players of a demo stand, walk, and fall. Everything but the steps is read from the
//! demo at any tick, so it is the same whether that tick was played up to or jumped to.

use demosight_assets::animation::{NmClip, NmPose, STEP_DIRECTIONS, blend_nm_pose, sample_clip};
use demosight_assets::model::WeaponKind;
use demosight_demo::fields::flags;
use demosight_demo::tickstore::{PlayerColumns, TickStore};
use demosight_domain::{DemoEvent, PlayerId, WorldPoint};

/// Eyes above the feet, standing and crouched.
const STANDING: f32 = 64.0;
const CROUCHED: f32 = 46.0;
/// One way to hold the body goes over to the next in this time.
const CHANGE_SECONDS: f64 = 0.18;
/// Longer than any jump on a map.
const LONGEST_JUMP_SECONDS: f32 = 3.0;
/// The speeds the clips of steps are made for, as in the game's own tables.
const WALK_SPEED: f32 = 136.0;
const RUN_SPEED: f32 = 225.0;
const CROUCH_SPEED: f32 = 96.0;
/// Whoever is faster takes more steps. The feet slide least so, and it is how often steps are
/// heard at 200 and at 250 units a second.
const HURRY_SPEED: f32 = 208.0;

/// What a player does at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    /// The first part of the names of the clips, and how much of each is seen. They sum to 1.
    pub holds: Vec<(&'static str, f32)>,
    /// Over the ground, ahead and to the left of where the player looks, in units each second.
    pub velocity: [f32; 2],
    /// From 0, standing, to 1.
    pub crouched: f32,
    /// From 0, on the ground, to 1.
    pub airborne: f32,
    /// Since the feet left the ground.
    pub airborne_seconds: f32,
}

fn hold_at(store: &TickStore, column: &PlayerColumns, row: usize) -> &'static str {
    if flags::has(column.flags[row], flags::DEFUSING) {
        return WeaponKind::C4.clip_prefix();
    }
    let name = store.weapon_names.get(usize::from(column.weapon[row]));
    WeaponKind::from_name(name.map_or("", String::as_str)).clip_prefix()
}

impl Motion {
    /// `None` where the demo does not know the player.
    pub fn at(store: &TickStore, player: &PlayerId, tick: f64) -> Option<Self> {
        let column = store.player_states_slice(player)?;
        let now = store.row_for_tick(tick.floor() as i32)?;
        let part = tick - tick.floor();
        // A player who comes to life starts anew.
        let window = ((CHANGE_SECONDS * f64::from(store.tick_rate)) as usize).max(1);
        let alive = |row: &usize| column.alive[*row];
        let rows = (0..=now).rev().take_while(alive).take(window + 1);
        // The oldest tick leaves as the next one comes in, so that nothing jumps.
        let weights: Vec<(usize, f32)> = rows
            .enumerate()
            .map(|(age, row)| {
                let share = match age {
                    0 => part,
                    age if age == window => 1.0 - part,
                    _ => 1.0,
                };
                (row, share as f32)
            })
            .collect();
        let sum: f32 = weights.iter().map(|(_, weight)| weight).sum();
        let mut holds: Vec<(&'static str, f32)> = Vec::new();
        let mut airborne = 0.0;
        let mut crouched = 0.0;
        let mut velocity = [0.0; 2];
        if sum <= 0.0 {
            holds.push((hold_at(store, column, now), 1.0));
        }
        for (row, weight) in weights.iter().filter(|(_, weight)| *weight > 0.0) {
            let share = weight / sum;
            let hold = hold_at(store, column, *row);
            match holds.iter_mut().find(|(other, _)| *other == hold) {
                Some((_, total)) => *total += share,
                None => holds.push((hold, share)),
            }
            if flags::has(column.flags[*row], flags::AIRBORNE) {
                airborne += share;
            }
            crouched += share * crouch(column, *row);
            let over_ground = velocity_seen(store, player, column, *row);
            velocity[0] += share * over_ground[0];
            velocity[1] += share * over_ground[1];
        }
        let is_airborne = |row: &usize| flags::has(column.flags[*row], flags::AIRBORNE);
        // The last jump counts until the feet stand again.
        let landed = weights.iter().map(|(row, _)| *row).find(is_airborne);
        let airborne_seconds = landed.map_or(0.0, |last| {
            let longest = (LONGEST_JUMP_SECONDS * store.tick_rate) as usize;
            let rows = (0..=last).rev().take(longest);
            let ticks = rows.take_while(is_airborne).count() + now - last;
            (ticks as f32 + part as f32) / store.tick_rate
        });
        if column.duck.is_empty() {
            // The eyes take their time already.
            let after = store.row_for_tick(tick.floor() as i32 + 1).unwrap_or(now);
            let (from, to) = (crouch(column, now), crouch(column, after));
            crouched = from + (to - from) * part as f32;
        }
        Some(Self {
            holds,
            velocity,
            crouched,
            airborne,
            airborne_seconds,
        })
    }

    /// The hold that is seen most.
    pub fn main_hold(&self) -> &'static str {
        let most = self.holds.iter().max_by(|a, b| a.1.total_cmp(&b.1));
        most.map_or("rifle", |(hold, _)| hold)
    }

    pub fn speed(&self) -> f32 {
        let speed = self.velocity[0].hypot(self.velocity[1]);
        if speed.is_finite() { speed } else { 0.0 }
    }

    /// How much of the steps is running and not walking.
    fn runs(&self) -> f32 {
        ((self.speed() - WALK_SPEED) / (RUN_SPEED - WALK_SPEED)).clamp(0.0, 1.0)
    }

    /// Blended loop duration in seconds for the current stance and movement direction, matching
    /// the directional clip selection and weights used by `pose_of`.
    fn loop_seconds<'a>(&self, clips: &impl Fn(&str) -> Option<&'a NmClip>) -> f32 {
        let hold = self.main_hold();
        let (to, next, turned) = directions(self.velocity);
        let between = |a: f32, b: f32, share: f32| a + (b - a) * share;
        let clip_duration = |stance, direction| {
            step_clip(clips, hold, stance, direction)
                .map(|clip| clip.duration)
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(1.0)
        };
        let duration = |stance| {
            let first = clip_duration(stance, to);
            if turned <= 0.0 {
                first
            } else {
                let second = clip_duration(stance, next);
                between(first, second, turned)
            }
        };
        let upright = between(duration("_walk"), duration("_run"), self.runs());
        between(upright, duration("_crouch"), self.crouched)
    }

    /// Where in the loop of their steps, 0 to 1, a player is `seconds` after they were at
    /// `phase`. Slow players take shorter steps, not fewer: see `pose_of`.
    pub fn step_on<'a>(
        &self,
        clips: &impl Fn(&str) -> Option<&'a NmClip>,
        phase: f32,
        seconds: f32,
    ) -> f32 {
        let between = |a: f32, b: f32, share: f32| a + (b - a) * share;
        let loop_seconds = self.loop_seconds(clips);
        let fastest = between(HURRY_SPEED, CROUCH_SPEED, self.crouched);
        let hurry = (self.speed() / fastest).clamp(1.0, 2.0);
        let advanced = phase + seconds * hurry / loop_seconds.max(0.05);
        if advanced.is_finite() {
            advanced.rem_euclid(1.0)
        } else {
            phase
        }
    }
}

/// From 0, standing, to 1.
fn crouch(column: &PlayerColumns, row: usize) -> f32 {
    if let Some(duck) = column.duck.get(row) {
        return f32::from(*duck) / 255.0;
    }
    // On stairs the eyes go down as well.
    let eyes = column.eye_height[row];
    if eyes > 0.0 {
        ((STANDING - eyes) / (STANDING - CROUCHED)).clamp(0.0, 1.0)
    } else {
        f32::from(u8::from(flags::has(column.flags[row], flags::CROUCHED)))
    }
}

/// Ahead and to the left of where the player looks.
fn velocity_seen(
    store: &TickStore,
    player: &PlayerId,
    column: &PlayerColumns,
    row: usize,
) -> [f32; 2] {
    let tick = store.first_tick + row as i32;
    let [x, y, _] = store.velocity_at(player, tick).unwrap_or([0.0; 3]);
    let (sin, cos) = column.eye[row][1].to_radians().sin_cos();
    [x * cos + y * sin, y * cos - x * sin]
}

/// The two directions there are clips of on either side of the way someone moves, and how much
/// of the second one is seen. Each is the end of the key of a clip.
fn directions(velocity: [f32; 2]) -> (&'static str, &'static str, f32) {
    if !velocity[0].is_finite()
        || !velocity[1].is_finite()
        || (velocity[0] == 0.0 && velocity[1] == 0.0)
    {
        return ("", "", 0.0);
    }
    let turned = velocity[1]
        .atan2(velocity[0])
        .to_degrees()
        .rem_euclid(360.0)
        / 45.0;
    let name = |i: usize| match i % 8 {
        0 => "",
        i => STEP_DIRECTIONS[i - 1],
    };
    let first = turned.floor();
    (
        name(first as usize),
        name(first as usize + 1),
        turned - first,
    )
}

/// The clip of a hold. Who moves with a grenade does so as with a knife, and with the C4 as with
/// a pistol; the game has no others.
pub fn clip_of<'a>(
    clips: &impl Fn(&str) -> Option<&'a NmClip>,
    hold: &str,
    stance: &str,
) -> Option<&'a NmClip> {
    clips(&format!("{hold}{stance}"))
        .or_else(|| {
            let other = match hold {
                "grenade" => "knife",
                "c4" => "pistol",
                _ => return None,
            };
            clips(&format!("{other}{stance}"))
        })
        .or_else(|| clips(&format!("{hold}_idle")))
        .or_else(|| clips("rifle_idle"))
}

fn steps_of<'a>(
    clips: &impl Fn(&str) -> Option<&'a NmClip>,
    hold: &str,
    stance: &str,
    direction: &str,
) -> Option<&'a NmClip> {
    let hold = match hold {
        "grenade" => "knife",
        "c4" => "pistol",
        hold => hold,
    };
    clips(&format!("{hold}{stance}_{direction}"))
}

fn step_clip<'a>(
    clips: &impl Fn(&str) -> Option<&'a NmClip>,
    hold: &str,
    stance: &str,
    direction: &str,
) -> Option<&'a NmClip> {
    Some(direction)
        .filter(|direction| !direction.is_empty())
        .and_then(|direction| steps_of(clips, hold, stance, direction))
        .or_else(|| clip_of(clips, hold, stance))
}

/// Poses put together one after the other, each with its share.
#[derive(Default)]
struct Mix {
    pose: Option<NmPose>,
    sum: f32,
}

impl Mix {
    fn add(&mut self, share: f32, pose: impl FnOnce() -> Option<NmPose>) {
        if share <= 0.001 {
            return;
        }
        let Some(pose) = pose() else {
            return;
        };
        self.sum += share;
        self.pose = Some(match self.pose.take() {
            Some(before) => blend_nm_pose(&before, &pose, share / self.sum),
            None => pose,
        });
    }
}

/// The body of a player without what the hands do. `phase` is how far they are in the loop of
/// their steps, 0 to 1; `seconds` lets them breathe.
pub fn pose_of<'a>(
    clips: &impl Fn(&str) -> Option<&'a NmClip>,
    motion: &Motion,
    phase: f32,
    seconds: f32,
) -> Option<NmPose> {
    let mut all = Mix::default();
    for (hold, share) in &motion.holds {
        let still = |stance| {
            let clip = clip_of(clips, hold, stance)?;
            Some(sample_clip(
                clip,
                seconds.rem_euclid(clip.duration.max(0.05)),
            ))
        };
        let (to, next, turned) = directions(motion.velocity);
        let moving = |stance: &str| {
            let step = |direction: &str| {
                let clip = step_clip(clips, hold, stance, direction)?;
                Some(sample_clip(clip, phase * clip.duration))
            };
            let mut mix = Mix::default();
            mix.add(1.0 - turned, || step(to));
            mix.add(turned, || step(next));
            mix.pose
        };
        all.add(*share, || {
            // The slower, the shorter the steps: half of standing still and half of walking
            // go half as far.
            let moves = (motion.speed() / WALK_SPEED).min(1.0);
            let runs = motion.runs();
            let creeps = (motion.speed() / CROUCH_SPEED).min(1.0);
            let (up, down) = (1.0 - motion.crouched, motion.crouched);
            let mut ground = Mix::default();
            ground.add(up * (1.0 - moves), || still("_idle"));
            ground.add(up * moves * (1.0 - runs), || moving("_walk"));
            ground.add(up * moves * runs, || moving("_run"));
            ground.add(down * (1.0 - creeps), || still("_idle_crouch"));
            ground.add(down * creeps, || moving("_crouch"));
            // Who crouches in the air keeps the legs drawn in.
            let jumps = motion.airborne * up;
            let mut hold_pose = Mix::default();
            hold_pose.add(1.0 - jumps, || ground.pose);
            hold_pose.add(jumps, || {
                let clip = clip_of(clips, hold, "_jump")?;
                Some(sample_clip(clip, motion.airborne_seconds))
            });
            hold_pose.pose
        });
    }
    all.pose
}

/// A body that falls or lies on the ground.
#[derive(Clone, Debug, PartialEq)]
pub struct Fall {
    /// The last tick the player was alive.
    pub alive_tick: i32,
    pub seconds: f32,
    pub clip: &'static str,
    pub position: WorldPoint,
    /// Where it lies in the end.
    pub rests_at: WorldPoint,
    /// Where it is on the way there, at even times until `SETTLE_SECONDS`.
    pub way: [WorldPoint; 9],
    pub yaw_deg: f32,
}

impl Fall {
    pub fn place_at(&self, seconds: f32) -> WorldPoint {
        let last = self.way.len() - 1;
        let along = (seconds / SETTLE_SECONDS).clamp(0.0, 1.0) * last as f32;
        let from = (along as usize).min(last - 1);
        let (a, b, share) = (self.way[from], self.way[from + 1], along - from as f32);
        let between = |a: f32, b: f32| a + (b - a) * share;
        WorldPoint::new(between(a.x, b.x), between(a.y, b.y), between(a.z, b.z))
    }
}

/// Those that end flat on the ground: onto the back, and onto the face.
const BACKWARDS: [&str; 3] = ["death_chest_a", "death_gut_b", "death_rshoulder"];
const FORWARDS: [&str; 2] = ["death_gut_a", "death_lowviolence"];
/// Bodies in the air come down in this time, and then lie still. Later the demo may already
/// have put the player somewhere else.
const SETTLE_SECONDS: f32 = 1.0;
/// Whoever left the match does not lie there forever.
const LONGEST_SECONDS: f32 = 150.0;
/// The body gets from its last pose into the fall in this time.
pub const FALL_BLEND_SECONDS: f32 = 0.2;

/// The body of a dead player. `None` for the living.
pub fn fall_at(
    store: &TickStore,
    kills: &[DemoEvent],
    player: &PlayerId,
    tick: f64,
) -> Option<Fall> {
    // The players shown are those of the nearest tick.
    let now = (tick + 0.5).floor() as i32;
    let column = store.player_states_slice(player)?;
    let alive_tick = store.last_living_tick(player, now)?;
    let seconds = (tick - f64::from(alive_tick)) as f32 / store.tick_rate;
    if alive_tick == now || seconds > LONGEST_SECONDS {
        return None;
    }
    let alive_row = store.row_for_tick(alive_tick)?;
    let settle = (SETTLE_SECONDS * store.tick_rate) as i32;
    let row = store.row_for_tick(now.min(alive_tick + settle))?;
    let place = |row: usize| {
        let known = if column.pos_valid[row] {
            row
        } else {
            alive_row
        };
        let [x, y, z] = column.pos[known];
        WorldPoint::new(x, y, z)
    };
    // The last tick of those they were dead.
    let still = (alive_row + 1..).take(settle as usize);
    let rests = still
        .take_while(|row| column.alive.get(*row) == Some(&false))
        .last()
        .unwrap_or(row);
    let way = std::array::from_fn(|part| place(alive_row + (rests - alive_row) * part / 8));
    let yaw_deg = column.eye[alive_row][1];
    // The way the bullet went.
    let near = kills.partition_point(|kill| kill.tick.get() < alive_tick - 1);
    let push = kills[near..]
        .iter()
        .take_while(|kill| kill.tick.get() <= alive_tick + 2)
        .find(|kill| kill.target.as_ref() == Some(player))
        .and_then(|kill| Some((kill.position?, kill.target_position?)))
        .map_or([0.0; 2], |(from, to)| [to.x - from.x, to.y - from.y]);
    let (sin, cos) = yaw_deg.to_radians().sin_cos();
    let is_from_behind = push[0] * cos + push[1] * sin > 0.0;
    let clips: &[&'static str] = if is_from_behind {
        &FORWARDS
    } else {
        &BACKWARDS
    };
    Some(Fall {
        alive_tick,
        seconds,
        clip: clips[alive_tick as usize % clips.len()],
        position: place(row),
        rests_at: place(rests),
        way,
        yaw_deg,
    })
}

/// Where the body of a player killed at `tick` comes to rest. The first dead tick may be the one
/// after the kill.
pub fn rest_of(store: &TickStore, player: &PlayerId, tick: i32) -> Option<WorldPoint> {
    (tick..tick + 4)
        .find_map(|now| fall_at(store, &[], player, f64::from(now)))
        .map(|fall| fall.rests_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_demo::tickstore::VelocityStorage;
    use demosight_domain::Tick;

    const TICKS: usize = 1000;

    fn player() -> PlayerId {
        PlayerId::new(Some(76561198000000001), None)
    }

    fn store() -> TickStore {
        let column = PlayerColumns {
            id: player(),
            alive: vec![true; TICKS],
            pos: vec![[10.0, 20.0, 0.0]; TICKS],
            vel: Vec::new(),
            eye: vec![[0.0, 0.0]; TICKS],
            eye_height: vec![64.0; TICKS],
            duck: Vec::new(),
            punch: vec![[0.0; 2]; TICKS],
            buttons: vec![0; TICKS],
            flags: vec![0; TICKS],
            weapon: vec![0; TICKS],
            hp_armor: vec![[100, 0]; TICKS],
            money: vec![0; TICKS],
            equipment_value: vec![0; TICKS],
            flash: vec![0.0; TICKS],
            fov: vec![0; TICKS],
            team: vec![1; TICKS],
            pos_valid: vec![true; TICKS],
        };
        TickStore {
            first_tick: 0,
            last_tick: TICKS as i32 - 1,
            tick_rate: 64.0,
            players: vec![column],
            player_info: Vec::new(),
            weapon_names: vec!["ak47".into(), "glock".into()],
            velocity_storage: VelocityStorage::DerivedFromPosition,
        }
    }

    /// The largest step of `value` in 200 frames from `from` on.
    fn largest_step(from: f64, value: impl Fn(f64) -> f32) -> f32 {
        let ticks = (0..=200).map(|frame| from + f64::from(frame) * 0.25);
        let values: Vec<f32> = ticks.map(value).collect();
        let steps = values.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        steps.fold(0.0, f32::max)
    }

    #[test]
    fn weapons_jumps_and_crouching_change_bit_by_bit() {
        let mut store = store();
        let column = &mut store.players[0];
        column.weapon[500..].fill(1);
        column.flags[600..630].fill(flags::AIRBORNE);
        for (i, eyes) in column.eye_height[700..710].iter_mut().enumerate() {
            *eyes = 64.0 - 1.8 * i as f32;
        }
        column.eye_height[710..].fill(47.8);
        let motion = |tick| Motion::at(&store, &player(), tick).unwrap();
        let share = |tick, hold| {
            let holds = motion(tick).holds;
            let found = holds.iter().find(|(name, _)| *name == hold);
            found.map_or(0.0, |(_, share)| *share)
        };
        assert!((share(499.0, "rifle") - 1.0).abs() < 1e-4);
        assert!((share(520.0, "pistol") - 1.0).abs() < 1e-4);
        assert_eq!(motion(520.0).holds.len(), 1);
        assert!(largest_step(490.0, |tick| share(tick, "pistol")) < 0.05);
        assert!(largest_step(590.0, |tick| motion(tick).airborne) < 0.05);
        assert!(largest_step(690.0, |tick| motion(tick).crouched) < 0.06);
        assert!((motion(620.0).airborne - 1.0).abs() < 1e-4);
        assert!((motion(620.0).airborne_seconds - 21.0 / 64.0).abs() < 1e-3);
        assert_eq!(motion(660.0).airborne, 0.0);
        assert!(motion(709.0).crouched > 0.85);
        for tick in [0.0, 0.5, 505.25, 999.0] {
            let sum: f32 = motion(tick).holds.iter().map(|(_, share)| share).sum();
            assert!((sum - 1.0).abs() < 1e-4, "{tick}: {sum}");
        }
        assert!(Motion::at(&store, &player(), 1000.0).is_none());
    }

    #[test]
    fn stairs_are_not_crouching_and_steps_go_the_way_the_player_moves() {
        let mut store = store();
        let column = &mut store.players[0];
        // The eyes go down on a step; the demo knows that nobody crouches.
        column.eye_height[300..].fill(48.0);
        column.duck = vec![0; TICKS];
        column.duck[500..].fill(255);
        // Looks along y and goes along x: to the right, and stops within a tick.
        column.eye.fill([0.0, 90.0]);
        for (tick, pos) in column.pos.iter_mut().enumerate() {
            pos[0] = 3.0 * tick.min(700) as f32;
        }
        let motion = |tick| Motion::at(&store, &player(), tick).unwrap();
        assert_eq!(motion(400.0).crouched, 0.0);
        assert!((motion(600.0).crouched - 1.0).abs() < 1e-4);
        assert!(largest_step(490.0, |tick| motion(tick).crouched) < 0.05);
        let [ahead, left] = motion(400.0).velocity;
        assert!(
            ahead.abs() < 0.01 && (left + 192.0).abs() < 0.1,
            "{ahead} {left}"
        );
        assert!(largest_step(690.0, |tick| motion(tick).speed()) < 10.0);
        assert_eq!(motion(730.0).speed(), 0.0);

        assert_eq!(directions([100.0, 0.0]).0, "");
        assert_eq!(directions([0.0, 100.0]).0, "w");
        assert_eq!(directions([-100.0, 0.0]).0, "s");
        assert_eq!(directions([0.0, -100.0]).0, "e");
        let (first, second, share) = directions([100.0, -41.421_356]);
        assert_eq!((first, second), ("ne", ""));
        assert!((share - 0.5).abs() < 1e-3);
    }

    #[test]
    fn whoever_is_killed_in_a_jump_rests_on_the_ground() {
        let mut store = store();
        let column = &mut store.players[0];
        column.alive[301..800].fill(false);
        for (tick, pos) in column.pos.iter_mut().enumerate().skip(280) {
            pos[2] = (60.0 - 3.0 * tick.saturating_sub(300) as f32).max(0.0);
        }
        column.pos[700..].fill([999.0, 999.0, 0.0]);
        let rest = rest_of(&store, &player(), 300);
        assert_eq!(rest, Some(WorldPoint::new(10.0, 20.0, 0.0)));
        // Nobody died here.
        assert_eq!(rest_of(&store, &player(), 200), None);
    }

    #[test]
    fn a_body_falls_the_way_the_bullet_went_and_stays_there() {
        let mut store = store();
        let column = &mut store.players[0];
        column.alive[300..800].fill(false);
        // Down from the air, and later on to where the next round starts.
        column.pos[300..].fill([10.0, 20.0, -50.0]);
        column.pos[700..].fill([999.0, 999.0, 0.0]);
        // Dead players look around.
        column.eye[300..].fill([0.0, 180.0]);
        let kill = |from: f32| DemoEvent {
            tick: Tick(300),
            target: Some(player()),
            position: Some(WorldPoint::new(from, 20.0, 0.0)),
            target_position: Some(WorldPoint::new(10.0, 20.0, 0.0)),
            ..Default::default()
        };
        let at = |from: f32, tick| fall_at(&store, &[kill(from)], &player(), tick);
        assert_eq!(at(500.0, 299.25), None);
        assert!(at(500.0, 299.5).is_some());
        let start = at(500.0, 300.0).unwrap();
        assert!(start.seconds < 0.02 && start.yaw_deg == 0.0);
        let shot_from_the_front = at(500.0, 750.0).unwrap();
        assert_eq!(shot_from_the_front.position.z, -50.0);
        assert!(BACKWARDS.contains(&shot_from_the_front.clip));
        assert!(FORWARDS.contains(&at(-500.0, 750.0).unwrap().clip));
        // Nobody else is needed to die, and nobody lies there after the round.
        assert!(fall_at(&store, &[], &player(), 750.0).is_some());
        assert_eq!(at(500.0, 800.0), None);
    }

    #[test]
    fn a_pose_is_the_mix_of_the_clips_it_is_between() {
        use demosight_assets::animation::{NmTrack, NmTrackSettings};
        let still = [0.0, 0.0, 0.0, 1.0];
        let clip = |height: f32| NmClip {
            skeleton: String::new(),
            frame_count: 1,
            duration: 1.0,
            additive: false,
            tracks: vec![NmTrack {
                settings: NmTrackSettings {
                    translation: [[0.0; 2]; 3],
                    scale: [1.0; 2],
                    constant_rotation: still,
                    rotation_static: false,
                    translation_static: false,
                    scale_static: true,
                },
                rotations: Some(vec![still]),
                translations: Some(vec![[0.0, 0.0, height]]),
                scales: None,
            }],
            source_path: String::new(),
        };
        let clips = [
            ("rifle_idle", clip(40.0)),
            ("rifle_run", clip(30.0)),
            ("rifle_idle_crouch", clip(20.0)),
            ("rifle_jump", clip(60.0)),
        ];
        let find = |key: &str| {
            let found = clips.iter().find(|(name, _)| *name == key);
            found.map(|(_, clip)| clip)
        };
        let height = |speed, crouched, airborne| {
            let motion = Motion {
                holds: vec![("rifle", 1.0)],
                velocity: [speed, 0.0],
                crouched,
                airborne,
                airborne_seconds: 0.1,
            };
            let pose = pose_of(&find, &motion, 0.5, 3.0).unwrap();
            pose.translations[0][2]
        };
        assert_eq!(height(0.0, 0.0, 0.0), 40.0);
        assert_eq!(height(250.0, 0.0, 0.0), 30.0);
        assert_eq!(height(0.0, 1.0, 0.0), 20.0);
        assert!((height(0.0, 0.5, 0.0) - 30.0).abs() < 1e-3);
        assert_eq!(height(0.0, 0.0, 1.0), 60.0);
        assert!((height(0.0, 0.0, 0.5) - 50.0).abs() < 1e-3);
    }

    fn test_clip(duration: f32, height: f32) -> NmClip {
        use demosight_assets::animation::{NmTrack, NmTrackSettings};
        let still = [0.0, 0.0, 0.0, 1.0];
        NmClip {
            skeleton: String::new(),
            frame_count: 1,
            duration,
            additive: false,
            tracks: vec![NmTrack {
                settings: NmTrackSettings {
                    translation: [[0.0; 2]; 3],
                    scale: [1.0; 2],
                    constant_rotation: still,
                    rotation_static: false,
                    translation_static: false,
                    scale_static: true,
                },
                rotations: Some(vec![still]),
                translations: Some(vec![[0.0, 0.0, height]]),
                scales: None,
            }],
            source_path: String::new(),
        }
    }

    fn directional_clips() -> Vec<(&'static str, NmClip)> {
        vec![
            ("rifle_idle", test_clip(2.0, 40.0)),
            ("rifle_idle_crouch", test_clip(2.0, 20.0)),
            ("rifle_walk", test_clip(1.00, 35.0)),
            ("rifle_walk_nw", test_clip(0.88, 35.2)),
            ("rifle_walk_w", test_clip(0.75, 35.4)),
            ("rifle_walk_sw", test_clip(0.92, 35.6)),
            ("rifle_walk_s", test_clip(1.15, 35.8)),
            ("rifle_walk_se", test_clip(0.94, 36.0)),
            ("rifle_walk_e", test_clip(0.78, 36.2)),
            ("rifle_walk_ne", test_clip(0.86, 36.4)),
            ("rifle_run", test_clip(0.70, 30.0)),
            ("rifle_run_nw", test_clip(0.64, 30.2)),
            ("rifle_run_w", test_clip(0.55, 30.4)),
            ("rifle_run_sw", test_clip(0.68, 30.6)),
            ("rifle_run_s", test_clip(0.84, 30.8)),
            ("rifle_run_se", test_clip(0.66, 31.0)),
            ("rifle_run_e", test_clip(0.58, 31.2)),
            ("rifle_run_ne", test_clip(0.62, 31.4)),
            ("rifle_crouch", test_clip(1.20, 22.0)),
            ("rifle_crouch_w", test_clip(0.90, 22.4)),
            ("rifle_crouch_e", test_clip(0.96, 22.8)),
            ("rifle_crouch_s", test_clip(1.35, 23.0)),
            ("pistol_run", test_clip(0.68, 28.0)),
            ("pistol_run_w", test_clip(0.52, 28.4)),
        ]
    }

    fn legacy_step_on<'a>(
        motion: &Motion,
        clips: &impl Fn(&str) -> Option<&'a NmClip>,
        phase: f32,
        seconds: f32,
    ) -> f32 {
        let hold = motion.main_hold();
        let duration = |stance| clip_of(clips, hold, stance).map_or(1.0, |clip| clip.duration);
        let between = |a: f32, b: f32, share: f32| a + (b - a) * share;
        let upright = between(duration("_walk"), duration("_run"), motion.runs());
        let loop_seconds = between(upright, duration("_crouch"), motion.crouched);
        let fastest = between(HURRY_SPEED, CROUCH_SPEED, motion.crouched);
        let hurry = (motion.speed() / fastest).clamp(1.0, 2.0);
        let next = phase + seconds * hurry / loop_seconds.max(0.05);
        if next.is_finite() {
            next.rem_euclid(1.0)
        } else {
            phase
        }
    }

    #[test]
    fn forward_step_rate_matches_previous_behavior_exactly() {
        let clips = directional_clips();
        let find = |key: &str| {
            clips
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, clip)| clip)
        };
        for (speed, crouched) in [
            (80.0, 0.0),
            (136.0, 0.0),
            (180.0, 0.0),
            (208.0, 0.0),
            (225.0, 0.0),
            (250.0, 0.0),
            (96.0, 1.0),
            (140.0, 0.5),
        ] {
            let motion = Motion {
                holds: vec![("rifle", 1.0)],
                velocity: [speed, 0.0],
                crouched,
                airborne: 0.0,
                airborne_seconds: 0.0,
            };
            let before = legacy_step_on(&motion, &find, 0.25, 0.1);
            let after = motion.step_on(&find, 0.25, 0.1);
            assert_eq!(
                after.to_bits(),
                before.to_bits(),
                "speed={speed} crouched={crouched}: before={before} after={after}"
            );
        }
    }

    #[test]
    fn strafe_backward_and_crouch_strafe_use_directional_durations() {
        let clips = directional_clips();
        let find = |key: &str| {
            clips
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, clip)| clip)
        };
        let motion = |velocity, crouched| Motion {
            holds: vec![("rifle", 1.0)],
            velocity,
            crouched,
            airborne: 0.0,
            airborne_seconds: 0.0,
        };
        let dt = 0.05;
        // Pure left strafe walk (speed = 136 -> pure _walk_w = 0.75s)
        let left_walk = motion([0.0, 136.0], 0.0);
        assert!((left_walk.step_on(&find, 0.0, dt) - dt / 0.75).abs() < 1e-6);
        // Pure right strafe run (speed = 200 <= HURRY_SPEED -> runs = (200-136)/89)
        let right_mix = motion([0.0, -200.0], 0.0);
        let r = ((200.0 - WALK_SPEED) / (RUN_SPEED - WALK_SPEED)).clamp(0.0, 1.0);
        let expected_e = 0.78 + (0.58 - 0.78) * r;
        assert!((right_mix.step_on(&find, 0.0, dt) - dt / expected_e).abs() < 1e-6);
        // Pure backward walk (speed = 120 -> pure _walk_s = 1.15s)
        let back_walk = motion([-120.0, 0.0], 0.0);
        assert!((back_walk.step_on(&find, 0.0, dt) - dt / 1.15).abs() < 1e-6);
        // Pure backward run (speed = 225 -> pure _run_s = 0.84s, hurry = 225/208)
        let back_run = motion([-225.0, 0.0], 0.0);
        let expected_back_run = dt * (225.0 / HURRY_SPEED) / 0.84;
        assert!((back_run.step_on(&find, 0.0, dt) - expected_back_run).abs() < 1e-6);
        // Crouch-strafe left (uses rifle_crouch_w = 0.90s)
        let crouch_left = motion([0.0, 80.0], 1.0);
        assert!((crouch_left.step_on(&find, 0.0, dt) - dt / 0.90).abs() < 1e-6);
        // Crouch-strafe right (uses rifle_crouch_e = 0.96s)
        let crouch_right = motion([0.0, -80.0], 1.0);
        assert!((crouch_right.step_on(&find, 0.0, dt) - dt / 0.96).abs() < 1e-6);
        // Crouch-strafe with missing directional clip falls back to rifle_crouch = 1.20s
        let crouch_nw = motion([60.0, 60.0], 1.0);
        assert!((crouch_nw.step_on(&find, 0.0, dt) - dt / 1.20).abs() < 1e-6);
        // C4 maps to pistol directional clip (pistol_run_w = 0.52s)
        let c4_left = Motion {
            holds: vec![("c4", 1.0)],
            velocity: [0.0, 225.0],
            crouched: 0.0,
            airborne: 0.0,
            airborne_seconds: 0.0,
        };
        let expected_c4 = dt * (225.0 / HURRY_SPEED) / 0.52;
        assert!((c4_left.step_on(&find, 0.0, dt) - expected_c4).abs() < 1e-6);
    }

    #[test]
    fn diagonal_durations_and_poses_blend_smoothly_across_full_circle() {
        let clips = directional_clips();
        let find = |key: &str| {
            clips
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, clip)| clip)
        };
        let speed = 136.0;
        let sample_loop = |deg: f32| {
            let rad = deg.to_radians();
            let motion = Motion {
                holds: vec![("rifle", 1.0)],
                velocity: [speed * rad.cos(), speed * rad.sin()],
                crouched: 0.0,
                airborne: 0.0,
                airborne_seconds: 0.0,
            };
            motion.loop_seconds(&find)
        };
        // Exact midpoint between forward (1.00) and nw (0.88) at 22.5°
        assert!((sample_loop(22.5) - 0.94).abs() < 1e-5);
        // Exact midpoint between nw (0.88) and w (0.75) at 67.5°
        assert!((sample_loop(67.5) - 0.815).abs() < 1e-5);
        // Wraparound midpoint between ne (0.86) and forward (1.00) at 337.5°
        assert!((sample_loop(337.5) - 0.93).abs() < 1e-5);
        // Continuity around all 360° including 0°/360° and 45° boundaries (0.25° steps)
        let loops: Vec<f32> = (0..=1440).map(|i| sample_loop(i as f32 * 0.25)).collect();
        let max_loop_step = loops
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(
            max_loop_step < 0.002,
            "loop duration jumped by {max_loop_step}"
        );
        // Pose height continuity around all 360°
        let heights: Vec<f32> = (0..=1440)
            .map(|i| {
                let rad = (i as f32 * 0.25).to_radians();
                let motion = Motion {
                    holds: vec![("rifle", 1.0)],
                    velocity: [speed * rad.cos(), speed * rad.sin()],
                    crouched: 0.0,
                    airborne: 0.0,
                    airborne_seconds: 0.0,
                };
                pose_of(&find, &motion, 0.5, 0.0).unwrap().translations[0][2]
            })
            .collect();
        let max_pose_step = heights
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        // Steepest adjacent pair is rifle_walk_ne (36.4) -> rifle_walk (35.0): 1.4 / 180 ≈ 0.00778
        assert!(
            max_pose_step < 0.009,
            "pose height jumped by {max_pose_step}"
        );
        // Speed threshold continuity across WALK_SPEED (136) and RUN_SPEED (225)
        let speed_heights: Vec<f32> = (0..=300)
            .map(|s| {
                let motion = Motion {
                    holds: vec![("rifle", 1.0)],
                    velocity: [0.0, s as f32],
                    crouched: 0.0,
                    airborne: 0.0,
                    airborne_seconds: 0.0,
                };
                pose_of(&find, &motion, 0.5, 0.0).unwrap().translations[0][2]
            })
            .collect();
        let max_speed_step = speed_heights
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(
            max_speed_step < 0.1,
            "pose height jumped across speed threshold by {max_speed_step}"
        );
    }

    #[test]
    fn zero_slow_and_non_finite_velocities_and_durations_are_safe() {
        assert_eq!(directions([0.0, 0.0]), ("", "", 0.0));
        assert_eq!(directions([-0.0, -0.0]), ("", "", 0.0));
        assert_eq!(directions([f32::NAN, 100.0]), ("", "", 0.0));
        assert_eq!(directions([100.0, f32::NAN]), ("", "", 0.0));
        assert_eq!(directions([f32::INFINITY, 0.0]), ("", "", 0.0));
        assert_eq!(
            directions([f32::NEG_INFINITY, f32::INFINITY]),
            ("", "", 0.0)
        );
        // Near 360°/0° wraparound never panics or yields out-of-range weights
        for v in [[100.0, -1e-20], [100.0, -1e-4], [100.0, 1e-4]] {
            let (_, _, share) = directions(v);
            assert!(share.is_finite() && (0.0..1.0).contains(&share));
        }

        let mut clips = directional_clips();
        clips.push(("knife_walk_w", test_clip(0.0, 35.0)));
        clips.push(("knife_walk", test_clip(0.95, 35.0)));
        clips.push(("knife_run_w", test_clip(f32::NAN, 30.0)));
        let find = |key: &str| {
            clips
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, clip)| clip)
        };
        for velocity in [
            [0.0, 0.0],
            [0.01, -0.01],
            [f32::NAN, 0.0],
            [f32::INFINITY, 50.0],
        ] {
            let motion = Motion {
                holds: vec![("rifle", 1.0)],
                velocity,
                crouched: 0.0,
                airborne: 0.0,
                airborne_seconds: 0.0,
            };
            assert!(motion.speed().is_finite());
            let phase = motion.step_on(&find, 0.3, 0.05);
            assert!(phase.is_finite() && (0.0..=1.0).contains(&phase));
            let pose = pose_of(&find, &motion, phase, 0.2).unwrap();
            assert!(pose.translations[0][2].is_finite());
        }
        // Corrupt zero/NaN directional clips fall back to 1.0 instead of poisoning phase
        let corrupt = Motion {
            holds: vec![("knife", 1.0)],
            velocity: [0.0, 136.0],
            crouched: 0.0,
            airborne: 0.0,
            airborne_seconds: 0.0,
        };
        assert!((corrupt.step_on(&find, 0.0, 0.1) - 0.1).abs() < 1e-6);
    }
}
