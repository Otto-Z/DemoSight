//! The right column while watching: the small map with what happened in the round and the
//! notes, or the four teammates.

use super::data::{Moment, ReviewMatch};
use super::dock::bomb_words;
use super::map::{self, Scene};
use super::paint::{Canvas, Icon, fade, put, radius, shade_foot};
use super::radar::{Level, MapView, floor_name};
use super::screen::Frame;
use super::stage::tiles;
use super::state::{Side, View};
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use crate::notes::Bookmark;
use demosight_platform::dialogs::FileKind;
use eframe::egui;
use egui::{Align2, Color32, CursorIcon, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

pub const ROUND: f32 = 16.0;
const TABS_HEIGHT: f32 = 48.0;
const TIME_COLUMN: f32 = 42.0;

/// One row of the list of moments.
struct Row {
    tick: i32,
    moment: Moment,
    line: Line,
    remark: String,
    replay: Option<usize>,
}

impl DemoSightApp {
    pub fn draw_watch_side(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        if self.review.view == View::Five && self.review.replay.is_none() {
            self.draw_tiles(c, f);
            return;
        }
        let side = f.layout.side;
        c.glass(side, ROUND);
        c.ui.interact(side, c.id("side"), Sense::click_and_drag());
        let mut top = side.top();
        // The large map does not need a small copy of itself.
        if self.review.view != View::Map || self.review.replay.is_some() {
            let height = (side.width() * 0.9).min(side.height() * 0.47).round();
            let place = Rect::from_min_size(side.min, vec2(side.width(), height));
            self.draw_small_map(c, f, place);
            top += height;
        }
        self.draw_side_tabs(c, f, top);
        let list = Rect::from_min_max(
            pos2(side.left() + 8.0, top + TABS_HEIGHT),
            side.max - vec2(8.0, 10.0),
        );
        match self.review.side {
            Side::Moments => self.draw_moments(c, f, list),
            Side::Notes => self.draw_notes(c, f, list),
        }
    }

    fn draw_small_map(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, place: Rect) {
        let id = c.id("small map");
        let response = c.ui.interact(place, id, Sense::click());
        let area = Rect::from_min_max(place.min + Vec2::splat(12.0), place.max - vec2(12.0, 4.0));
        let level = Level {
            floors: self.radar_floors(),
            shown: self.floor_shown(f),
        };
        let (Some(radar), Some(demo)) = (&self.review.radar, &self.demo) else {
            let words = if self.loading_map {
                "正在载入地图"
            } else {
                "没有这张地图的俯视图"
            };
            let line = Line::new(words, text(13.0, theme::third()));
            put(c.painter(), place.center(), Align2::CENTER_CENTER, line);
            return;
        };
        let view = MapView::new(radar.ground, area, 1.0, Vec2::ZERO);
        let painter = c.painter().with_clip_rect(place);
        radar.paint(&painter, &view, level.shown);
        let pair = self.review.replay.as_ref().and_then(|replay| {
            let kill = f.game.kill(replay.at)?;
            Some((replay.killer, replay.victim, kill.tick))
        });
        let scene = Scene {
            game: f.game,
            round: f.round,
            round_index: f.index,
            store: demo.doc.tick_store(),
            loose: &demo.doc.hud_store().loose,
            tick: f.tick,
            figures: f.figures,
            selected: self.review.watched(),
            pair,
            large: false,
            level,
        };
        map::paint_round(&painter, view, &scene);
        let (floor, floors) = (level.shown, level.floors.len());
        let under = response
            .hover_pos()
            .and_then(|pointer| map::player_near(&view, f.figures, pointer));
        if let Some(player) = under {
            c.ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if response.clicked() {
                self.choose_player(player);
            }
        }
        if floors > 1 {
            let corner = pos2(place.right() - 14.0, place.top() + 26.0);
            let picked = self.review.floor.is_some();
            let label = floor_name(floor, floors);
            if pill(c, corner, 60.0, label, picked).clicked() {
                self.review.floor = Some((floor + 1) % floors);
            }
        }
    }

    fn draw_side_tabs(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, top: f32) {
        let side = f.layout.side;
        let middle = top + 25.0;
        let mut x = side.left() + 16.0;
        let count = self.notes.bookmarks.len();
        let notes = if count > 0 {
            format!("笔记 {count}")
        } else {
            "笔记".to_string()
        };
        for (which, label) in [
            (Side::Moments, format!("第 {} 回合", f.round.number)),
            (Side::Notes, notes),
        ] {
            let kind = if self.review.side == which {
                text(13.5, theme::TEXT).medium()
            } else {
                text(13.5, theme::second())
            };
            let galley = Line::new(&label, kind).galley(c.painter());
            let rect = Rect::from_min_size(pos2(x, middle - 17.0), vec2(galley.size().x, 34.0));
            let name = ("side", which == Side::Moments);
            if c.touch(name, rect, &label).clicked() {
                self.review.side = which;
            }
            let at = pos2(x, middle - galley.size().y / 2.0);
            c.painter().galley(at, galley, theme::TEXT);
            x = rect.right() + 16.0;
        }
        let right = pos2(side.right() - 14.0, middle);
        match self.review.side {
            Side::Moments => {
                let label = format!("只看 {}", f.name(f.selected));
                let on = self.review.mine;
                if pill(c, right, side.right() - 14.0 - x, &label, on).clicked() {
                    self.review.mine = !on;
                }
            }
            Side::Notes => {
                let mut right = right;
                let mut copy = false;
                if count > 0 {
                    let export = pill(c, right, 120.0, "导出给队友", false);
                    right.x = export.rect.left() - 6.0;
                    if export.clicked() {
                        self.choose_export_file();
                    }
                    let clipboard = pill(c, right, 120.0, "复制全部笔记", false);
                    right.x = clipboard.rect.left() - 6.0;
                    copy = clipboard.clicked();
                }
                if pill(c, right, 60.0, "导入", false).clicked() {
                    self.pick_file("选择队友给你的笔记", FileKind::Notes);
                }
                if copy {
                    self.copy_all_notes();
                }
            }
        }
    }

    // ---- what happened in the round ----

    fn draw_moments(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, list: Rect) {
        let rows: Vec<Row> = f
            .round
            .moments()
            .into_iter()
            .filter(|(_, moment)| {
                !self.review.mine || f.game.involves(f.round, *moment, f.selected)
            })
            .map(|(tick, moment)| moment_row(f, tick, moment))
            .collect();
        if rows.is_empty() {
            let words = if self.review.mine {
                format!("{} 这回合没有参与击杀或下包。", f.name(f.selected))
            } else {
                "这回合没有击杀，也没有下包。".to_string()
            };
            remark(c, list, &words);
            return;
        }
        let replayed = self.review.replay.as_ref().map(|replay| replay.at.kill);
        let current = match replayed {
            Some(kill) => rows.iter().position(|row| row.moment == Moment::Kill(kill)),
            None => rows.iter().rposition(|row| row.tick <= f.now() + 1),
        };
        let playing = self.clock.playing();
        // The list follows the clock from moment to moment and can be scrolled in between. Before
        // the first moment of a round it is at its start.
        let in_view = current.unwrap_or(0);
        let seen = c.id("moment on screen");
        let now = (f.index, current);
        let before =
            c.ui.data_mut(|data| std::mem::replace(data.get_temp_mut_or(seen, now), now));
        let arrived = before != now;
        let mut chosen = None;
        c.scroll("moments", list, |c| {
            for (index, row) in rows.into_iter().enumerate() {
                let tall = !row.remark.is_empty();
                let rect = c.row(if tall { 54.0 } else { 35.0 });
                if arrived && index == in_view {
                    c.ui.scroll_to_rect(rect, Some(egui::Align::Center));
                }
                let ground = match row.moment {
                    Moment::Kill(kill) if replayed == Some(kill) => white(0.13),
                    _ if current == Some(index) => white(0.07),
                    _ => Color32::TRANSPARENT,
                };
                let to_come = row.tick > f.now() && playing;
                let present = if to_come { 0.62 } else { 1.0 };
                let clock = f.clock(row.tick);
                let response = c.press(("moment", index), rect, 10.0, ground, &clock.text);
                let over = response.contains_pointer();
                let first = rect.top() + if tall { 18.0 } else { 17.5 };
                let left = rect.left() + 8.0;
                let time = if clock.bomb {
                    fade(theme::RED_TEXT, 0.8)
                } else {
                    theme::third()
                };
                let mut painter = c.painter().clone();
                painter.multiply_opacity(present);
                put(
                    &painter,
                    pos2(left, first),
                    Align2::LEFT_CENTER,
                    Line::new(&clock.text, text(12.5, time)),
                );
                let text_left = left + TIME_COLUMN;
                let room = rect.right() - 38.0 - text_left;
                put(
                    &painter,
                    pos2(text_left, first),
                    Align2::LEFT_CENTER,
                    row.line.within(room),
                );
                if tall {
                    let line = Line::new(&row.remark, text(12.5, theme::third())).within(room);
                    let at = pos2(text_left, rect.top() + 37.0);
                    put(&painter, at, Align2::LEFT_CENTER, line);
                }
                if let Some(kill) = row.replay {
                    let at = pos2(rect.right() - 19.0, rect.center().y);
                    let place = Rect::from_center_size(at, Vec2::splat(30.0));
                    let button =
                        c.press(("replay", kill), place, 9.0, Color32::TRANSPARENT, "回放");
                    let strength = if over || button.hovered() { 0.74 } else { 0.37 };
                    Icon::Replay.paint(c.painter(), at, 15.0, theme::ink(strength));
                    if button.on_hover_text("从双方视角回放这次阵亡").clicked() {
                        chosen = Some((row.tick, row.moment, true));
                    }
                }
                if response.clicked() {
                    chosen = Some((row.tick, row.moment, false));
                }
            }
        });
        match chosen {
            Some((_, Moment::Kill(kill), true)) => self.start_replay(super::data::KillRef {
                round: f.index,
                kill,
            }),
            Some((tick, moment, _)) => self.go_to_moment(f.index, tick, moment),
            None => {}
        }
    }

    // ---- notes ----

    fn draw_notes(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, list: Rect) {
        let notes: Vec<Bookmark> = self
            .notes
            .bookmarks_sorted_by_tick()
            .into_iter()
            .cloned()
            .collect();
        if notes.is_empty() {
            let words = "还没有笔记。看到想记的地方，按 M 写一句话，它会标在时间轴上。";
            remark(c, list, words);
            return;
        }
        let mut open = None;
        let mut remove = None;
        c.scroll("notes", list, |c| {
            for note in &notes {
                let width = c.ui.available_width();
                let words = Line::new(&note.text, text(14.0, theme::TEXT))
                    .wrapped(width - 50.0, 20.0)
                    .galley(c.painter());
                let rect = c.row(words.size().y + 39.0);
                let name = ("note", &note.id);
                let response = c.press(name, rect, 10.0, Color32::TRANSPARENT, &note.text);
                let at = rect.min + vec2(8.0, 9.0);
                let below = at + vec2(0.0, words.size().y + 3.0);
                c.painter().galley(at, words, theme::TEXT);
                let line = Line::new(&note_place(f.game, note), text(12.5, theme::NOTE))
                    .within(rect.width() - 50.0);
                put(c.painter(), below, Align2::LEFT_TOP, line);
                let cross = pos2(rect.right() - 19.0, rect.top() + 20.0);
                let place = Rect::from_center_size(cross, Vec2::splat(30.0));
                let name = ("remove", &note.id);
                let button = c.press(name, place, 9.0, Color32::TRANSPARENT, "删除这条笔记");
                let over = response.contains_pointer() || button.hovered();
                let strength = if over { 0.74 } else { 0.37 };
                Icon::Cross.paint(c.painter(), cross, 15.0, theme::ink(strength));
                if button.on_hover_text("删除").clicked() {
                    remove = Some(note.id.clone());
                } else if response.clicked() {
                    open = Some(note.clone());
                }
            }
        });
        if let Some(id) = remove {
            self.delete_bookmark(&id);
        } else if let Some(note) = open {
            self.leave_replay();
            if let Some(player) = note_player(f.game, &note) {
                self.choose_player(player);
            }
            self.clock.pause();
            self.review_seek(note.tick);
        }
    }

    // ---- teammates ----

    /// Names on the pictures of the four teammates.
    fn draw_tiles(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let mut chosen = None;
        for (index, place) in tiles(f.layout.side).into_iter().enumerate() {
            let player = self.five_view.plan.slots[index + 1]
                .player
                .as_ref()
                .and_then(|id| f.game.player_of(id));
            let Some(player) = player else {
                continue;
            };
            let name = f.name(player);
            let response = c.touch(("tile", index), place, name);
            let over = c.over(&response);
            let lower = Rect::from_min_max(
                pos2(place.left(), place.top() + place.height() * 0.55),
                place.max,
            );
            shade_foot(c.painter(), lower, 14.0, 0.66);
            c.painter().rect_stroke(
                place,
                radius(14.0),
                Stroke::new(1.0, white(0.14 + 0.28 * over)),
                StrokeKind::Inside,
            );
            let state = match f.figure(player) {
                Some(figure) if figure.alive => format!("{} 血", figure.health),
                _ => "阵亡".to_string(),
            };
            let line = Line::new(&f.key(player), text(13.5, f.color(player)).medium())
                .gap(8.0)
                .then(name, text(13.5, theme::TEXT).medium())
                .gap(8.0)
                .then(&state, text(13.5, theme::second()))
                .within(place.width() - 26.0);
            let at = place.left_bottom() + vec2(13.0, -10.0);
            put(c.painter(), at, Align2::LEFT_BOTTOM, line);
            if response.clicked() {
                chosen = Some(player);
            }
        }
        if let Some(player) = chosen {
            self.choose_player(player);
        }
    }
}

/// A small round button at the right end of a row.
pub fn pill(
    c: &mut Canvas<'_>,
    right: egui::Pos2,
    room: f32,
    label: &str,
    on: bool,
) -> egui::Response {
    let (color, ground) = if on {
        (theme::ON_WHITE, theme::TEXT)
    } else {
        (theme::second(), white(0.08))
    };
    let galley = Line::new(label, text(12.5, color))
        .within((room - 20.0).clamp(20.0, 120.0))
        .galley(c.painter());
    let rect = Rect::from_min_max(
        pos2(right.x - galley.size().x - 20.0, right.y - 13.0),
        pos2(right.x, right.y + 13.0),
    );
    let response = c.press((label, "pill"), rect, 13.0, ground, label);
    let at = rect.center() - galley.size() / 2.0;
    c.painter().galley(at, galley, theme::TEXT);
    response
}

/// A few words where a list would be.
pub fn remark(c: &Canvas<'_>, list: Rect, words: &str) {
    let galley = Line::new(words, text(13.5, theme::second()))
        .wrapped(list.width() - 16.0, 22.0)
        .galley(c.painter());
    c.painter()
        .galley(list.min + vec2(8.0, 6.0), galley, theme::TEXT);
}

fn moment_row(f: &Frame<'_>, tick: i32, moment: Moment) -> Row {
    let name = |player: usize| text(13.5, f.color(player)).medium();
    let middle = text(13.0, theme::second());
    let row = |line: Line, remark: String, replay: Option<usize>| Row {
        tick,
        moment,
        line,
        remark,
        replay,
    };
    match moment {
        Moment::Kill(index) => {
            let kill = &f.round.kills[index];
            let line = match kill.attacker {
                Some(killer) => Line::new(f.name(killer), name(killer))
                    .gap(7.0)
                    .then(&kill.weapon, middle),
                None => Line::new(&kill.weapon, text(13.5, theme::second()).medium()),
            };
            let line = line.gap(7.0).then(f.name(kill.victim), name(kill.victim));
            let replay = (kill.by_opponent && kill.attacker.is_some()).then_some(index);
            let place = f.place(kill.victim, kill.tick);
            let remark = place.iter().chain(&kill.tags).copied().collect::<Vec<_>>();
            row(line, remark.join("，"), replay)
        }
        Moment::Bomb(index) => {
            let bomb = &f.round.bombs[index];
            let what = match (bomb.event, bomb.site) {
                (super::data::BombEvent::Planted, Some(site)) => format!("在 {site} 点下包"),
                (event, _) => bomb_words(event).to_string(),
            };
            let line = match bomb.player {
                Some(player) => Line::new(f.name(player), name(player)),
                None => Line::new("C4", text(13.5, theme::RED_TEXT).medium()),
            };
            row(line.gap(7.0).then(&what, middle), String::new(), None)
        }
        Moment::Clutch(index) => {
            let clutch = &f.round.clutches[index];
            let what = format!("残局 1 打 {}", clutch.opponents);
            let line = Line::new(f.name(clutch.player), name(clutch.player))
                .gap(7.0)
                .then(&what, middle);
            let end = if clutch.won { "打赢" } else { "没打赢" };
            row(line, end.to_string(), None)
        }
    }
}

fn note_player(game: &ReviewMatch, note: &Bookmark) -> Option<usize> {
    let key = note.player.as_ref()?;
    game.players
        .iter()
        .position(|player| &player.id.display_key() == key)
}

/// When a note was made, who was being watched, and what it is about.
fn note_place(game: &ReviewMatch, note: &Bookmark) -> String {
    let round = game.rounds.get(game.round_at(note.tick));
    let when = round.map_or(String::new(), |round| {
        let stamp = round.clock(note.tick, game.tick_rate).text;
        format!("第 {} 回合 {stamp}", round.number)
    });
    let who = note_player(game, note).map(|player| game.players[player].name.clone());
    std::iter::once(when)
        .chain(who)
        .chain(note.tags.iter().filter(|tag| **tag != note.text).cloned())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
