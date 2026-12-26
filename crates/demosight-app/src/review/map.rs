//! The match seen from above: players, grenades, deaths and the bomb at one tick, or the
//! grenades of a whole match for the utility review.

use super::data::{BombEvent, ReviewMatch, ReviewRound, Throw, ThrowKind, key_label};
use super::figure::Figure;
use super::paint::{dashed, fade};
use super::radar::{Level, MapView};
use super::theme::{self, Line, text};
use demosight_demo::loose::Loose;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{Flame, WeaponCategory, WorldPoint, classify_weapon};
use eframe::egui;
use egui::{Align2, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::f32::consts::TAU;

/// Seconds a grenade's effect on players is shown after it went off.
const POP_SECONDS: f32 = 0.5;
/// Half of the angle a player's view opens on the map.
const CONE: f32 = 0.55;

pub fn throw_color(kind: ThrowKind) -> Color32 {
    match kind {
        ThrowKind::Smoke => Color32::from_rgb(198, 202, 207),
        ThrowKind::Flash => Color32::from_rgb(240, 222, 154),
        ThrowKind::He => Color32::from_rgb(163, 211, 154),
        ThrowKind::Fire => Color32::from_rgb(240, 136, 90),
        ThrowKind::Decoy => Color32::from_rgb(139, 139, 144),
    }
}

/// What the map shows, and how large.
pub struct Scene<'a> {
    pub game: &'a ReviewMatch,
    pub round: &'a ReviewRound,
    pub round_index: usize,
    pub store: &'a TickStore,
    /// The weapons that nobody carries.
    pub loose: &'a [Loose],
    pub tick: f64,
    pub figures: &'a [Figure],
    pub selected: usize,
    /// Two players joined by a line: the ones a replay is about.
    pub pair: Option<(usize, usize, i32)>,
    pub large: bool,
    pub level: Level<'a>,
}

struct Ink<'a> {
    painter: Painter,
    view: MapView,
    level: Level<'a>,
}

impl Ink<'_> {
    /// Ink for what is at `place`: faint on another floor than the one shown.
    fn for_place(&self, place: WorldPoint) -> Self {
        Self {
            painter: self.level.painter(&self.painter, place),
            view: self.view,
            level: self.level,
        }
    }

    /// A soft round cloud.
    fn cloud(&self, at: Pos2, reach: f32, color: Color32, strength: f32) {
        const SIDES: u32 = 40;
        let mut mesh = Mesh::default();
        mesh.colored_vertex(at, fade(color, strength));
        for (part, strength) in [(0.72, strength * 0.82), (1.0, 0.0)] {
            for side in 0..SIDES {
                let (sin, cos) = (side as f32 / SIDES as f32 * TAU).sin_cos();
                let edge = at + vec2(cos, sin) * reach * part;
                mesh.colored_vertex(edge, fade(color, strength));
            }
        }
        for side in 0..SIDES {
            let next = (side + 1) % SIDES;
            let (inner, outer) = (1 + side, 1 + SIDES + side);
            let (inner_next, outer_next) = (1 + next, 1 + SIDES + next);
            mesh.add_triangle(0, inner, inner_next);
            mesh.add_triangle(inner, outer, inner_next);
            mesh.add_triangle(outer, outer_next, inner_next);
        }
        self.painter.add(Shape::mesh(mesh));
    }

    /// One place that burns. Together they are as dense as one cloud.
    fn flame(&self, flame: &Flame, color: Color32, strength: f32) {
        let at = self.view.at(flame.position);
        self.cloud(at, self.view.length(FLAME_REACH), color, strength * 0.6);
    }

    fn pip(&self, at: Pos2, reach: f32, color: Color32) {
        let ground = fade(theme::BACKGROUND, 0.75 * f32::from(color.a()) / 255.0);
        self.painter.circle_filled(at, reach + 1.5, ground);
        self.painter.circle_filled(at, reach, color);
    }

    fn trail(&self, points: Vec<Pos2>, stroke: Stroke) {
        if points.len() > 1 {
            self.painter.add(Shape::line(points, stroke));
        }
    }

    fn label(&self, at: Pos2, words: &str) {
        let size = 12.0;
        let shadow = Line::new(words, text(size, fade(theme::BACKGROUND, 0.7)).medium())
            .galley(&self.painter);
        for (dx, dy) in [
            (-1.2, 0.0),
            (1.2, 0.0),
            (0.0, -1.2),
            (0.0, 1.2),
            (0.9, 0.9),
            (-0.9, 0.9),
            (0.9, -0.9),
            (-0.9, -0.9),
        ] {
            let min = Align2::CENTER_CENTER.anchor_size(at + vec2(dx, dy), shadow.size());
            self.painter.galley(min.min, shadow.clone(), theme::TEXT);
        }
        let galley = Line::new(words, text(size, theme::TEXT).medium()).galley(&self.painter);
        let min = Align2::CENTER_CENTER.anchor_size(at, galley.size());
        self.painter.galley(min.min, galley, theme::TEXT);
    }

    /// The way someone looks, fading with distance.
    fn cone(&self, at: Pos2, angle: f32, reach: f32, color: Color32, strength: f32) {
        const STEPS: u32 = 10;
        let mut mesh = Mesh::default();
        mesh.colored_vertex(at, fade(color, strength));
        for step in 0..=STEPS {
            let turn = angle - CONE + 2.0 * CONE * step as f32 / STEPS as f32;
            let (sin, cos) = turn.sin_cos();
            mesh.colored_vertex(at + vec2(cos, sin) * reach, Color32::TRANSPARENT);
        }
        for step in 0..STEPS {
            mesh.add_triangle(0, step + 1, step + 2);
        }
        self.painter.add(Shape::mesh(mesh));
    }

    fn player(&self, at: Pos2, key: usize, color: Color32, selected: bool, reach: f32) {
        let halo = if selected { 3.4 } else { 1.4 };
        self.painter
            .circle_filled(at, reach + halo, fade(theme::BACKGROUND, 0.55));
        if selected {
            self.painter
                .circle_stroke(at, reach + 2.4, Stroke::new(1.8, color));
        }
        let ground = if selected { Color32::WHITE } else { color };
        self.painter.circle_filled(at, reach, ground);
        let number = text(reach * 1.34, theme::ON_WHITE).weight(600.0);
        let galley = Line::new(&key_label(key).to_string(), number).galley(&self.painter);
        let rect = Align2::CENTER_CENTER.anchor_size(at, galley.size());
        self.painter.galley(rect.min, galley, theme::ON_WHITE);
    }
}

fn position_at(scene: &Scene, player: usize, tick: i32) -> Option<WorldPoint> {
    let id = &scene.game.players.get(player)?.id;
    scene.store.player_row(id, tick)?.position
}

/// Where a grenade in the air is.
fn flying_at(throw: &Throw, tick: f64) -> WorldPoint {
    let next = throw.path.partition_point(|(at, _)| f64::from(*at) <= tick);
    let Some((until, to)) = throw.path.get(next) else {
        return throw.at;
    };
    let Some((since, from)) = next.checked_sub(1).and_then(|last| throw.path.get(last)) else {
        return *to;
    };
    let part = ((tick - f64::from(*since)) / f64::from((until - since).max(1))) as f32;
    from.offset(
        (to.x - from.x) * part,
        (to.y - from.y) * part,
        (to.z - from.z) * part,
    )
}

/// Where the C4 lies while nobody carries it. The planted one is another thing.
fn dropped_bomb(loose: &[Loose], tick: f64) -> Option<WorldPoint> {
    let bombs = loose
        .iter()
        .filter(|item| classify_weapon(&item.weapon) == WeaponCategory::C4);
    let pose = bombs.filter_map(|item| item.pose_at(tick)).next()?;
    Some(pose.position)
}

pub fn paint_round(painter: &Painter, view: MapView, scene: &Scene) {
    let ink = Ink {
        painter: painter.clone(),
        view,
        level: scene.level,
    };
    let now = scene.tick;
    paint_grenades(&ink, scene);
    paint_deaths(&ink, scene);
    for bomb in &scene.round.bombs {
        let since = (now - f64::from(bomb.tick)) as f32 / scene.game.tick_rate;
        let Some(place) = bomb.position.filter(|_| bomb.event == BombEvent::Planted) else {
            continue;
        };
        if since < 0.0 {
            continue;
        }
        let over = scene
            .round
            .bombs
            .iter()
            .any(|other| other.event != BombEvent::Planted && f64::from(other.tick) <= now);
        let ticking = !over && now < f64::from(scene.round.end);
        let ink = ink.for_place(place);
        let at = ink.view.at(place);
        if ticking {
            let beat = since.fract();
            let reach = 5.0 + beat * if scene.large { 16.0 } else { 10.0 };
            let color = fade(theme::RED, 1.0 - beat);
            ink.painter
                .circle_stroke(at, reach, Stroke::new(1.5, color));
        }
        let color = if ticking {
            theme::RED
        } else {
            throw_color(ThrowKind::Decoy)
        };
        ink.pip(at, if scene.large { 5.0 } else { 3.6 }, color);
    }
    if let Some(place) = dropped_bomb(scene.loose, now) {
        let ink = ink.for_place(place);
        let at = ink.view.at(place);
        let reach = if scene.large { 4.2 } else { 3.2 };
        ink.pip(at, reach, theme::RED);
        ink.painter
            .circle_stroke(at, reach + 3.0, Stroke::new(1.2, fade(theme::RED, 0.7)));
        if scene.large {
            ink.label(at - vec2(0.0, 16.0), "C4");
        }
    }
    if let Some((a, b, until)) = scene.pair {
        let tick = (now as i32).min(until - 6);
        if let (Some(from), Some(to)) = (position_at(scene, a, tick), position_at(scene, b, tick)) {
            let stroke = Stroke::new(1.4, theme::ink(0.75));
            dashed(painter, ink.view.at(from), ink.view.at(to), stroke);
        }
    }
    paint_players(&ink, scene);
}

fn paint_grenades(ink: &Ink, scene: &Scene) {
    let now = scene.tick;
    let rate = f64::from(scene.game.tick_rate);
    let here = scene
        .game
        .throws
        .iter()
        .filter(|throw| throw.round == scene.round_index);
    for throw in here {
        let color = throw_color(throw.kind);
        let ink = ink.for_place(throw.at);
        let at = ink.view.at(throw.at);
        let (land, end) = (f64::from(throw.land), f64::from(throw.end));
        let since = ((now - land) / rate) as f32;
        let popped = (0.0..POP_SECONDS).contains(&since);
        let fading = 1.0 - since / POP_SECONDS;
        match throw.kind {
            ThrowKind::Smoke | ThrowKind::Fire if now >= land && now < end => {
                let left = ((end - now) / rate) as f32;
                let strength = (since * 2.0).min(left).clamp(0.0, 1.0);
                let (reach, dense) = match throw.kind {
                    ThrowKind::Smoke => (160.0, 0.74),
                    _ => (135.0, 0.62),
                };
                if throw.flames.is_empty() {
                    ink.cloud(at, ink.view.length(reach), color, dense * strength);
                }
                let burning = throw.flames.iter();
                let burning = burning.filter(|flame| flame.ticks.contains(&(now as i32)));
                for flame in burning {
                    ink.flame(flame, color, dense * strength);
                }
                // A ring that runs out with the smoke.
                if scene.large {
                    let ring = match throw.kind {
                        ThrowKind::Smoke => fade(theme::BACKGROUND, 0.7),
                        _ => Color32::from_rgba_unmultiplied(255, 240, 225, 217),
                    };
                    let part = ((end - now) / (end - land).max(1.0)) as f32;
                    let reach = ink.view.length(42.0).max(5.0);
                    let points = super::paint::arc(at, reach, -0.25, -0.25 + part);
                    ink.trail(points, Stroke::new(1.5, ring));
                }
            }
            ThrowKind::Flash if popped => {
                ink.cloud(at, ink.view.length(220.0), Color32::WHITE, 0.95 * fading);
            }
            ThrowKind::He if popped => {
                ink.cloud(at, ink.view.length(240.0), color, 0.9 * fading);
            }
            _ => {}
        }
        if now >= f64::from(throw.start) && now < land {
            let place = ink.view.at(flying_at(throw, now));
            let flown = throw.path.iter().take_while(|(t, _)| f64::from(*t) <= now);
            let points = flown.map(|(_, p)| ink.view.at(*p)).chain([place]).collect();
            ink.trail(points, Stroke::new(1.3, fade(color, 0.8)));
            ink.pip(place, if scene.large { 4.0 } else { 3.0 }, color);
        }
    }
}

fn paint_deaths(ink: &Ink, scene: &Scene) {
    let now = scene.tick;
    for kill in &scene.round.kills {
        if f64::from(kill.tick) > now {
            break;
        }
        let Some(place) = position_at(scene, kill.victim, kill.tick - 6) else {
            continue;
        };
        let ink = ink.for_place(place);
        let at = ink.view.at(place);
        let color = theme::side_color(scene.round.side_of(scene.game, kill.victim));
        let arm = if scene.large { 4.5 } else { 3.2 };
        let stroke = Stroke::new(1.6, fade(color, 0.7));
        for (dx, dy) in [(arm, arm), (arm, -arm)] {
            ink.painter
                .line_segment([at - vec2(dx, dy), at + vec2(dx, dy)], stroke);
        }
        let since = (now - f64::from(kill.tick)) as f32 / scene.game.tick_rate;
        let from = kill
            .attacker
            .filter(|_| since < 1.25)
            .and_then(|attacker| Some((attacker, position_at(scene, attacker, kill.tick - 2)?)));
        if let Some((attacker, from)) = from {
            let color = theme::side_color(scene.round.side_of(scene.game, attacker));
            let stroke = Stroke::new(1.5, fade(color, 1.0 - since / 1.25));
            ink.painter.line_segment([ink.view.at(from), at], stroke);
        }
    }
}

fn paint_players(ink: &Ink, scene: &Scene) {
    let reach = if scene.large { 10.0 } else { 7.5 };
    let mut alive: Vec<&Figure> = scene.figures.iter().filter(|f| f.alive).collect();
    // The selected player lies on top.
    alive.sort_by_key(|figure| figure.player == scene.selected);
    for figure in &alive {
        let Some(place) = figure.position else {
            continue;
        };
        let color = theme::side_color(figure.side);
        let ink = ink.for_place(place);
        let at = ink.view.at(place);
        let selected = figure.player == scene.selected;
        if selected || scene.large {
            paint_footsteps(&ink, scene, figure.player, color);
        }
        let (cone, light, strength) = if selected {
            (5.4, Color32::WHITE, 0.5)
        } else {
            (3.6, color, 0.42)
        };
        let angle = ink.view.angle(figure.yaw);
        ink.cone(at, angle, reach * cone, light, strength);
        ink.player(at, figure.key, color, selected, reach);
        if figure.has_bomb {
            let small = if scene.large { 3.4 } else { 2.8 };
            ink.pip(at + vec2(reach, reach * 0.8), small, theme::RED);
        }
    }
    paint_names(ink, scene, &alive);
}

/// Where someone came from in the last three seconds.
fn paint_footsteps(ink: &Ink, scene: &Scene, player: usize, color: Color32) {
    const STEPS: i32 = 12;
    let now = scene.tick as i32;
    let mut last: Option<Pos2> = None;
    for step in 0..=STEPS {
        let tick = (now - (STEPS - step) * 16).max(scene.round.start);
        let Some(place) = position_at(scene, player, tick) else {
            continue;
        };
        let at = ink.view.at(place);
        if let Some(from) = last {
            let strength = step as f32 / STEPS as f32 * 0.6;
            let stroke = Stroke::new(1.6, fade(color, strength));
            ink.painter.line_segment([from, at], stroke);
        }
        last = Some(at);
    }
}

/// Names, except where they would lie on each other.
fn paint_names(ink: &Ink, scene: &Scene, alive: &[&Figure]) {
    let (above, below) = if scene.large {
        (20.0, 21.0)
    } else {
        (17.0, 18.0)
    };
    let clip = ink.painter.clip_rect();
    let mut taken: Vec<Rect> = Vec::new();
    for figure in alive.iter().rev() {
        let selected = figure.player == scene.selected;
        let Some(place) = figure.position.filter(|_| selected || scene.large) else {
            continue;
        };
        let at = ink.view.at(place);
        let name = &scene.game.players[figure.player].name;
        let width = Line::new(name, text(12.0, theme::TEXT).medium())
            .galley(&ink.painter)
            .size()
            .x;
        let half = width / 2.0 + 3.0;
        let x = at.x.clamp(
            clip.left() + half,
            (clip.right() - half).max(clip.left() + half),
        );
        let spots = if at.y - above < clip.top() + 8.0 {
            vec![at.y + below]
        } else {
            vec![at.y - above, at.y + below]
        };
        for y in spots {
            let rect = Rect::from_center_size(pos2(x, y), vec2(half * 2.0, 15.0));
            let free = taken.iter().all(|other| !other.intersects(rect))
                && alive.iter().all(|other| {
                    other.player == figure.player
                        || other.position.is_none_or(|place| {
                            !rect.expand2(vec2(7.0, 7.0)).contains(ink.view.at(place))
                        })
                });
            if free || selected {
                ink.for_place(place).label(rect.center(), name);
                taken.push(rect);
                break;
            }
        }
    }
}

/// Grenades with their paths and results. `hot` is an index into the match's throws.
pub fn paint_throws(
    painter: &Painter,
    (view, level): (MapView, Level<'_>),
    game: &ReviewMatch,
    store: &TickStore,
    shown: &[usize],
    hot: Option<usize>,
) {
    let ink = Ink {
        painter: painter.clone(),
        view,
        level,
    };
    let many = shown.len() > 60;
    for &index in shown.iter().filter(|index| hot != Some(**index)) {
        paint_throw(&ink, game, &game.throws[index], many, hot.is_some());
    }
    if let Some(throw) = hot.and_then(|index| game.throws.get(index)) {
        paint_chosen_throw(&ink, game, store, throw);
    }
}

fn paint_throw(ink: &Ink, game: &ReviewMatch, throw: &Throw, many: bool, dim: bool) {
    let color = throw_color(throw.kind);
    let ink = ink.for_place(throw.at);
    let end = ink.view.at(throw.at);
    if let Some(reach) = spread(throw) {
        let strength = match (dim, many) {
            (true, _) => 0.03,
            (_, true) => 0.055,
            _ => 0.24,
        };
        ink.cloud(end, ink.view.length(reach), color, strength);
    }
    let strength = match (many, dim) {
        (true, true) => 0.04,
        (true, false) => 0.15,
        (false, true) => 0.12,
        (false, false) => 0.55,
    };
    let path = throw.path.iter().map(|(_, place)| ink.view.at(*place));
    ink.trail(path.collect(), Stroke::new(1.1, fade(color, strength)));
    let present = if dim { 0.25 } else { 1.0 };
    if let Some((_, from)) = throw.path.first() {
        let thrower = fade(thrower_color(game, throw), present);
        let reach = if many { 2.0 } else { 3.0 };
        ink.painter
            .circle_stroke(ink.view.at(*from), reach, Stroke::new(1.5, thrower));
    }
    ink.pip(end, if many { 2.6 } else { 4.2 }, fade(color, present));
}

fn paint_chosen_throw(ink: &Ink, game: &ReviewMatch, store: &TickStore, throw: &Throw) {
    let color = throw_color(throw.kind);
    let end = ink.view.at(throw.at);
    if let Some(reach) = spread(throw) {
        if throw.flames.is_empty() {
            ink.cloud(end, ink.view.length(reach), color, 0.55);
        }
        for flame in &throw.flames {
            ink.flame(flame, color, 0.55);
        }
    }
    let path = throw.path.iter().map(|(_, place)| ink.view.at(*place));
    ink.trail(path.collect(), Stroke::new(2.0, color));
    if let Some((_, from)) = throw.path.first() {
        let at = ink.view.at(*from);
        let stroke = Stroke::new(1.5, thrower_color(game, throw));
        ink.painter.circle_stroke(at, 4.5, stroke);
        if let Some(player) = throw.player {
            ink.label(at - vec2(0.0, 14.0), &game.players[player].name);
        }
    }
    ink.pip(end, 6.0, color);
    let round = &game.rounds[throw.round];
    for hit in &throw.hits {
        let player = &game.players[hit.player];
        let place = store
            .player_row(&player.id, throw.land)
            .and_then(|row| row.position);
        let Some(place) = place else {
            continue;
        };
        let at = ink.view.at(place);
        dashed(&ink.painter, end, at, Stroke::new(1.5, fade(color, 0.7)));
        let side = theme::side_color(round.side_of(game, hit.player));
        let key = round.key_of(hit.player).unwrap_or(0);
        ink.player(at, key, side, false, 8.0);
        let result = match throw.kind {
            ThrowKind::Flash => format!("{}  {:.1} 秒", player.name, hit.amount),
            _ => format!("{}  −{:.0}", player.name, hit.amount),
        };
        ink.label(at - vec2(0.0, 17.0), &result);
    }
}

fn thrower_color(game: &ReviewMatch, throw: &Throw) -> Color32 {
    throw.player.map_or(theme::second(), |player| {
        theme::side_color(game.rounds[throw.round].side_of(game, player))
    })
}

/// How far one flame reaches.
const FLAME_REACH: f32 = 52.0;

/// How far smoke and fire reach. Nothing does of those that never went off, as a fire in smoke.
fn spread(throw: &Throw) -> Option<f32> {
    match throw.kind {
        _ if throw.end <= throw.land => None,
        ThrowKind::Smoke => Some(160.0),
        ThrowKind::Fire => Some(135.0),
        _ => None,
    }
}

/// The player nearest to the pointer, if any is close.
pub fn player_near(view: &MapView, figures: &[Figure], pointer: Pos2) -> Option<usize> {
    figures
        .iter()
        .filter(|figure| figure.alive)
        .filter_map(|figure| Some((figure.player, view.at(figure.position?).distance(pointer))))
        .filter(|(_, distance)| *distance < 20.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(player, _)| player)
}

/// The grenade that landed or started nearest to the pointer.
pub fn throw_near(
    view: &MapView,
    game: &ReviewMatch,
    shown: &[usize],
    pointer: Pos2,
) -> Option<usize> {
    shown
        .iter()
        .map(|&index| {
            let throw = &game.throws[index];
            let first = throw.path.first().map_or(throw.at, |(_, place)| *place);
            let nearest = view
                .at(throw.at)
                .distance(pointer)
                .min(view.at(first).distance(pointer));
            (index, nearest)
        })
        .filter(|(_, distance)| *distance < 20.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_demo::loose::Pose;

    #[test]
    fn a_flying_grenade_is_between_its_last_two_points() {
        let throw = Throw {
            kind: ThrowKind::He,
            player: None,
            round: 0,
            start: 10,
            land: 30,
            end: 30,
            path: vec![
                (10, WorldPoint::ZERO),
                (20, WorldPoint::new(100.0, 0.0, 50.0)),
                (30, WorldPoint::new(100.0, 80.0, 0.0)),
            ],
            at: WorldPoint::new(100.0, 80.0, 0.0),
            flames: Vec::new(),
            hits: Vec::new(),
        };
        assert_eq!(flying_at(&throw, 15.0), WorldPoint::new(50.0, 0.0, 25.0));
        assert_eq!(flying_at(&throw, 5.0), WorldPoint::ZERO, "not thrown yet");
        assert_eq!(flying_at(&throw, 99.0), throw.at, "landed");
    }

    #[test]
    fn the_bomb_is_marked_only_while_it_lies_on_the_ground() {
        let lies = |weapon: &str, from: i32, x: f32| Loose {
            weapon: weapon.into(),
            ticks: from..from + 100,
            poses: vec![(
                from,
                Pose {
                    position: WorldPoint::new(x, 0.0, 0.0),
                    angles: [0.0; 3],
                },
            )],
        };
        let loose = [
            lies("ak47", 0, 1.0),
            lies("c4", 50, 2.0),
            lies("c4", 300, 3.0),
        ];
        let at = |tick| dropped_bomb(&loose, tick).map(|place| place.x);
        assert_eq!(at(20.0), None, "a rifle is no bomb");
        assert_eq!(at(60.5), Some(2.0));
        assert_eq!(at(200.0), None, "somebody has it");
        assert_eq!(at(320.0), Some(3.0));
    }
}
