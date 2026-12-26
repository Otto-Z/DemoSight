//! When two players could see each other before a kill.
//!
//! This is worked out from where they looked, the walls and the smokes. It says that the
//! opponent was in view, not that the player noticed them, and the texts say it that way.

use super::data::{Kill, ReviewMatch, Throw, ThrowKind};
use demosight_assets::collision::CollisionScene;
use demosight_demo::tickstore::{PlayerTickState, TickStore};
use demosight_domain::WorldPoint;
use demosight_domain::raycast::{Ray, RaycastScratch};
use demosight_render3d::Bvh;

const STEP_TICKS: i32 = 4;
/// Looking away for less than this is still the same look.
const GAP_TICKS: i32 = 16;
/// Being seen this long before the shot is what decided the duel.
const RECENT_TICKS: i32 = 32;
/// Half of the picture's width and height at a distance of 1, for a 4:3 picture.
const HALF_WIDTH: f32 = 1.33;
const HALF_HEIGHT: f32 = 0.75;
const SMOKE_RADIUS: f32 = 144.0;
const SMOKE_CENTRE_HEIGHT: f32 = 60.0;
/// A smoke needs this long to fill up.
const SMOKE_GROWS_TICKS: i32 = 32;
/// How many see-through surfaces one line of sight can cross.
const MAX_PANES: usize = 8;
const STANDING: Body = Body {
    eye: 64.0,
    height: 72.0,
};
const CROUCHED: Body = Body {
    eye: 46.0,
    height: 54.0,
};
/// Looks that start this close together count as simultaneous.
const SAME_MOMENT_SECONDS: f32 = 0.13;

struct Body {
    eye: f32,
    height: f32,
}

fn body(state: &PlayerTickState) -> Body {
    if state.is_crouched {
        CROUCHED
    } else {
        STANDING
    }
}

/// First and last tick of one look.
pub type Look = (i32, i32);

#[derive(Debug, Clone, PartialEq)]
pub struct Sight {
    pub killer: Vec<Look>,
    pub victim: Vec<Look>,
    pub headline: String,
}

/// The walls of a map, and which of their surfaces do not hide what is behind them.
#[derive(Clone, Copy)]
pub struct Walls<'a> {
    pub bvh: &'a Bvh,
    pub clear: &'a [u32],
}

/// Attributes of surfaces that stop players or grenades but can be seen through.
pub fn clear_attributes(collision: &CollisionScene) -> Vec<u32> {
    const CLEAR: [&str; 3] = ["window", "csgo_grenadeclip", "sky"];
    collision
        .attributes
        .iter()
        .enumerate()
        .filter(|(_, attribute)| {
            attribute
                .interacts_as
                .iter()
                .any(|layer| CLEAR.contains(&layer.as_str()))
        })
        .map(|(index, _)| index as u32)
        .collect()
}

/// Everything that can stand between two players.
struct Cover<'a> {
    walls: Option<Walls<'a>>,
    throws: &'a [Throw],
}

impl Cover<'_> {
    fn blocks(&self, from: WorldPoint, to: WorldPoint, tick: i32) -> bool {
        self.smoke_blocks(from, to, tick) || self.wall_blocks(from, to)
    }

    fn smoke_blocks(&self, from: WorldPoint, to: WorldPoint, tick: i32) -> bool {
        self.throws
            .iter()
            .filter(|throw| throw.kind == ThrowKind::Smoke)
            .filter(|smoke| (smoke.land + SMOKE_GROWS_TICKS..=smoke.end).contains(&tick))
            .any(|smoke| {
                let centre = smoke.at.offset(0.0, 0.0, SMOKE_CENTRE_HEIGHT);
                distance_to_segment(centre, from, to) < SMOKE_RADIUS
            })
    }

    fn wall_blocks(&self, from: WorldPoint, to: WorldPoint) -> bool {
        let Some(walls) = self.walls else {
            return false;
        };
        let way = between(from, to);
        let length = length(way);
        if length < 1.0 {
            return false;
        }
        let direction = way.map(|part| part / length);
        // Stop just short of the target, which can lean against a wall.
        let end = length - 4.0;
        let mut scratch = RaycastScratch::new();
        let mut start = 0.0;
        for _ in 0..MAX_PANES {
            let origin = from.offset(
                direction[0] * start,
                direction[1] * start,
                direction[2] * start,
            );
            let ray = Ray::new([origin.x, origin.y, origin.z], direction, end - start);
            match walls.bvh.raycast_with_scratch(&ray, &mut scratch) {
                Some(hit) if walls.clear.contains(&hit.attribute_index) => {
                    start += hit.distance + 0.5;
                    if start >= end {
                        return false;
                    }
                }
                hit => return hit.is_some(),
            }
        }
        false
    }
}

fn between(from: WorldPoint, to: WorldPoint) -> [f32; 3] {
    [to.x - from.x, to.y - from.y, to.z - from.z]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn distance_to_segment(point: WorldPoint, from: WorldPoint, to: WorldPoint) -> f32 {
    let way = between(from, to);
    let along = dot(between(from, point), way) / dot(way, way).max(1e-6);
    let along = along.clamp(0.0, 1.0);
    let nearest = from.offset(way[0] * along, way[1] * along, way[2] * along);
    nearest.distance(point)
}

/// Whether `target`'s head or chest is in `viewer`'s picture with nothing in between.
fn sees(viewer: &PlayerTickState, target: &PlayerTickState, tick: i32, cover: &Cover) -> bool {
    let (Some(from), Some(feet)) = (viewer.position, target.position) else {
        return false;
    };
    let eye = from.offset(0.0, 0.0, body(viewer).eye);
    let basis = viewer.view.basis();
    let height = body(target).height;
    [0.94, 0.72].into_iter().any(|part| {
        let point = feet.offset(0.0, 0.0, height * part);
        let way = between(eye, point);
        let depth = dot(way, basis.forward);
        depth > 1.0
            && (dot(way, basis.right) / depth).abs() < HALF_WIDTH
            && (dot(way, basis.up) / depth).abs() < HALF_HEIGHT
            && !cover.blocks(eye, point, tick)
    })
}

/// When `viewer` could see `target` from `from` to `to`.
fn looks(
    store: &TickStore,
    viewer: &demosight_domain::PlayerId,
    target: &demosight_domain::PlayerId,
    (from, to): (i32, i32),
    cover: &Cover,
) -> Vec<Look> {
    let mut out: Vec<Look> = Vec::new();
    let mut since: Option<i32> = None;
    let mut close = |since: i32, until: i32| match out.last_mut() {
        Some(last) if since - last.1 <= GAP_TICKS => last.1 = until,
        _ => out.push((since, until)),
    };
    for tick in (from..=to).step_by(STEP_TICKS as usize) {
        let states = store
            .player_row(viewer, tick)
            .zip(store.player_row(target, tick));
        let seen = states.is_some_and(|(a, b)| sees(&a, &b, tick, cover));
        match (seen, since) {
            (true, None) => since = Some(tick),
            (false, Some(start)) => {
                close(start, tick);
                since = None;
            }
            _ => {}
        }
    }
    if let Some(start) = since {
        close(start, to);
    }
    out
}

/// Work out who could see whom from `from` up to the kill. Without the walls of the map nobody
/// can say.
pub fn before_kill(
    review: &ReviewMatch,
    kill: &Kill,
    from: i32,
    store: &TickStore,
    walls: Option<Walls>,
) -> Sight {
    let walls_known = walls.is_some();
    let cover = Cover {
        walls,
        throws: &review.throws,
    };
    let span = (from, kill.tick);
    let (mut killer, mut victim) = (Vec::new(), Vec::new());
    if let Some(attacker) = kill.attacker.filter(|_| walls_known) {
        let (a, v) = (
            &review.players[attacker].id,
            &review.players[kill.victim].id,
        );
        killer = looks(store, a, v, span, &cover);
        victim = looks(store, v, a, span, &cover);
    }
    let headline = headline(review, kill, walls_known.then_some((&killer, &victim)));
    Sight {
        killer,
        victim,
        headline,
    }
}

/// `looks` are those of the killer and of the victim, where they could be worked out.
fn headline(review: &ReviewMatch, kill: &Kill, looks: Option<(&[Look], &[Look])>) -> String {
    let dead = &review.players[kill.victim].name;
    let Some(attacker) = kill.attacker.filter(|_| kill.by_opponent) else {
        return "不是被对手击杀".to_string();
    };
    let shooter = &review.players[attacker].name;
    match kill.weapon.as_str() {
        "手雷" => return format!("{dead} 死于手雷，不是对枪"),
        "火" => return format!("{dead} 死于燃烧弹，不是对枪"),
        _ => {}
    }
    let Some((killer, victim)) = looks else {
        return "有 3D 地图才能算出谁先看到谁".to_string();
    };
    let recent = |looks: &[Look]| {
        let look = looks
            .last()
            .filter(|look| look.1 >= kill.tick - RECENT_TICKS);
        look.map(|look| look.0)
    };
    let Some(by_killer) = recent(killer) else {
        return format!("{shooter} 开枪时没有直接看到 {dead}");
    };
    let Some(by_victim) = recent(victim) else {
        return format!("{dead} 到死都没看到 {shooter}");
    };
    let lead = (by_victim - by_killer) as f32 / review.tick_rate;
    if lead.abs() < SAME_MOMENT_SECONDS {
        "两人几乎同时看到对方".to_string()
    } else if lead > 0.0 {
        format!("{shooter} 早 {lead:.1} 秒看到 {dead}")
    } else {
        format!("{dead} 早 {:.1} 秒看到 {shooter}，但没打赢", -lead)
    }
}

#[cfg(test)]
mod tests {
    use super::super::data::ReviewPlayer;
    use super::*;
    use demosight_domain::PlayerId;

    #[test]
    fn a_smoke_hides_what_is_behind_it_only_while_it_stands() {
        let smoke = Throw {
            kind: ThrowKind::Smoke,
            player: None,
            round: 0,
            start: 0,
            land: 100,
            end: 1500,
            path: Vec::new(),
            at: WorldPoint::new(500.0, 0.0, 0.0),
            flames: Vec::new(),
            hits: Vec::new(),
        };
        let throws = [smoke];
        let cover = Cover {
            walls: None,
            throws: &throws,
        };
        let eye = WorldPoint::new(0.0, 0.0, 64.0);
        let behind = WorldPoint::new(1000.0, 0.0, 64.0);
        let beside = WorldPoint::new(1000.0, 700.0, 64.0);
        assert!(cover.blocks(eye, behind, 800));
        assert!(!cover.blocks(eye, beside, 800));
        assert!(!cover.blocks(eye, behind, 110), "still growing");
        assert!(!cover.blocks(eye, behind, 1600), "gone");
    }

    #[test]
    fn the_nearest_point_of_a_segment_is_never_past_its_ends() {
        let (a, b) = (WorldPoint::ZERO, WorldPoint::new(10.0, 0.0, 0.0));
        let past = WorldPoint::new(13.0, 4.0, 0.0);
        assert!((distance_to_segment(past, a, b) - 5.0).abs() < 1e-4);
    }
    #[test]
    fn the_headline_says_who_saw_whom_first_only_when_that_is_known() {
        let review = ReviewMatch {
            tick_rate: 64.0,
            team_names: Default::default(),
            players: ["甲", "乙"]
                .into_iter()
                .enumerate()
                .map(|(team, name)| ReviewPlayer {
                    id: PlayerId::canonical(None, Some(team as i32 + 1)),
                    name: name.to_string(),
                    team,
                })
                .collect(),
            rounds: Vec::new(),
            throws: Vec::new(),
            blinds: Vec::new(),
        };
        let mut kill = Kill {
            tick: 1000,
            attacker: Some(0),
            victim: 1,
            assister: None,
            weapon: "AK-47".to_string(),
            headshot: false,
            tags: Vec::new(),
            opening: false,
            trade: false,
            traded: false,
            metres: None,
            damage_back: 0,
            victim_blind: false,
            by_opponent: true,
        };
        let long: &[Look] = &[(872, 1000)];
        let short: &[Look] = &[(968, 1000)];
        let early: &[Look] = &[(500, 600)];
        let say = |kill: &Kill, looks| headline(&review, kill, looks);
        assert_eq!(say(&kill, Some((long, short))), "甲 早 1.5 秒看到 乙");
        assert_eq!(
            say(&kill, Some((short, long))),
            "乙 早 1.5 秒看到 甲，但没打赢"
        );
        assert_eq!(say(&kill, Some((short, short))), "两人几乎同时看到对方");
        assert_eq!(say(&kill, Some((short, early))), "乙 到死都没看到 甲");
        assert_eq!(say(&kill, Some((early, short))), "甲 开枪时没有直接看到 乙");
        assert_eq!(say(&kill, None), "有 3D 地图才能算出谁先看到谁");
        kill.weapon = "手雷".to_string();
        assert_eq!(say(&kill, None), "乙 死于手雷，不是对枪");
    }
}
