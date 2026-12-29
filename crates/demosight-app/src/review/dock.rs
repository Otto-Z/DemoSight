//! The panel along the bottom: the ten players, the round as a line, and the controls.

use super::data::{BombEvent, Moment, ReviewMatch, ReviewRound, TEAM_SIZE};
use super::map::throw_color;
use super::paint::{Canvas, Icon, fade, put, radius};
use super::places::spaced;
use super::screen::Frame;
use super::state::{Replay, Tab};
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use eframe::egui;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Vec2, pos2, vec2,
};

const PADDING: Vec2 = Vec2::new(10.0, 8.0);
const GAP: f32 = 8.0;
const CELL_HEIGHT: f32 = 54.0;
const CELL_GAP: f32 = 2.0;
/// Between the two teams.
const TEAM_GAP: f32 = 18.0;
const LINE_HEIGHT: f32 = 46.0;
const CONTROL_HEIGHT: f32 = 38.0;
const SPEEDS: [(f32, &str); 4] = [(0.25, ".25×"), (0.5, ".5×"), (1.0, "1×"), (2.0, "2×")];
/// Kill dots that fit under a round number.
const MOST_DOTS: usize = 5;
/// The colour of the dock behind marks, so that they stand out from the lines they lie on.
const UNDER_MARK: Color32 = Color32::from_rgba_premultiplied(15, 15, 17, 230);

impl DemoSightApp {
    pub fn draw_dock(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let dock = f.layout.dock;
        c.glass(dock, 18.0);
        // Clicks between the controls must not reach the picture behind them.
        c.ui.interact(dock, c.id("dock"), Sense::click_and_drag());
        let inner = dock.shrink2(PADDING);
        let mut top = inner.top();
        if self.review.tab != Tab::Summary {
            let row = Rect::from_x_y_ranges(inner.x_range(), top..=top + CELL_HEIGHT);
            self.draw_players(c, f, row);
            top = row.bottom() + GAP;
        }
        if self.review.tab == Tab::Watch {
            let row = Rect::from_x_y_ranges(inner.x_range(), top..=top + LINE_HEIGHT);
            if let Some(replay) = self.review.replay.clone() {
                self.draw_duel(c, f, &replay, row);
            } else {
                self.draw_timeline(c, f, row.shrink2(vec2(2.0, 0.0)));
            }
            top = row.bottom() + GAP;
        }
        let row = Rect::from_x_y_ranges(inner.x_range(), top..=top + CONTROL_HEIGHT);
        self.draw_controls(c, f, row);
    }

    // ---- players ----

    fn draw_players(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, row: Rect) {
        let width = (row.width() - TEAM_GAP - 10.0 * CELL_GAP) / 10.0;
        for figure in f.figures {
            let key = figure.key as f32;
            let second = if figure.key >= TEAM_SIZE {
                TEAM_GAP + CELL_GAP
            } else {
                0.0
            };
            let left = row.left() + key * (width + CELL_GAP) + second;
            let cell = Rect::from_min_size(pos2(left, row.top()), vec2(width, CELL_HEIGHT));
            if self.draw_player(c, f, figure, cell) {
                self.choose_player(figure.player);
            }
        }
    }

    fn draw_player(
        &self,
        c: &mut Canvas<'_>,
        f: &Frame<'_>,
        figure: &super::figure::Figure,
        cell: Rect,
    ) -> bool {
        let selected = figure.player == f.selected;
        let present = if figure.alive || selected { 1.0 } else { 0.5 };
        let ground = if selected {
            white(0.13)
        } else {
            Color32::TRANSPARENT
        };
        let name = f.name(figure.player);
        let response = c.press(("player", figure.key), cell, 11.0, ground, name);
        if selected {
            let ring = Stroke::new(1.0, white(0.13));
            c.painter()
                .rect_stroke(cell, radius(11.0), ring, StrokeKind::Inside);
        }
        let painter = c.painter();
        let (padding, gap, size) = if f.layout.narrow {
            (8.0, 5.0, 12.5)
        } else {
            (10.0, 7.0, 13.5)
        };
        let color = fade(figure.color(), present);
        let (left, right) = (cell.left() + padding, cell.right() - padding);
        let first = cell.top() + 16.0;
        let health = if figure.alive {
            let color = theme::health_color(figure.health);
            let at = pos2(right, first);
            let line = Line::new(&figure.health.to_string(), text(size, color));
            put(painter, at, Align2::RIGHT_CENTER, line).width() + gap
        } else {
            0.0
        };
        let room = right - left - health;
        let name_in = |size: f32| {
            Line::new(&f.key(figure.player), text(12.0, color).medium())
                .gap(gap)
                .then(name, text(size, theme::ink(present)).medium())
        };
        // A long name is set smaller before it is cut off.
        let mut chosen = None;
        for candidate in [size, size - 1.0, size - 2.0] {
            let galley = name_in(candidate).galley(painter);
            if galley.size().x <= room {
                chosen = Some(galley);
                break;
            }
        }
        if let Some(galley) = chosen {
            let min = Align2::LEFT_CENTER.anchor_size(pos2(left, first), galley.size());
            painter.galley(min.min, galley, theme::TEXT);
        } else {
            let line = name_in(size - 2.0).within(room);
            put(painter, pos2(left, first), Align2::LEFT_CENTER, line);
        }

        let kills = f
            .round
            .kills
            .iter()
            .filter(|kill| {
                kill.by_opponent && kill.attacker == Some(figure.player) && kill.tick <= f.now()
            })
            .count();
        let mut words = Vec::new();
        if figure.alive {
            if figure.is_defusing {
                words.push("拆包中".to_string());
            }
            if let Some(blind) = f.game.blind_state_at(figure.player, f.tick)
                && blind.remaining > 0.1
            {
                words.push(format!("白 {:.1}s", blind.remaining));
            }
            if figure.has_bomb && figure.weapon != "C4" {
                words.push("C4".to_string());
            }
            if !figure.weapon.is_empty() {
                words.push(figure.weapon.clone());
            }
        } else {
            words.push("阵亡".to_string());
        }
        if kills > 0 {
            words.push(format!("{kills} 杀"));
        }
        let second = cell.top() + 34.0;
        let mut dots = right;
        for (kind, count) in figure.grenades.iter().rev() {
            for _ in 0..*count {
                painter.circle_filled(pos2(dots - 2.5, second), 2.5, throw_color(*kind));
                dots -= 9.0;
            }
        }
        let line = Line::new(
            &words.join(" · "),
            text(12.0, fade(theme::second(), present)),
        )
        .within(dots - left - 2.0);
        put(painter, pos2(left, second), Align2::LEFT_CENTER, line);

        let track = Rect::from_min_max(
            pos2(cell.left() + 10.0, cell.bottom() - 6.0),
            pos2(cell.right() - 10.0, cell.bottom() - 4.0),
        );
        painter.rect_filled(track, radius(1.0), white(0.09));
        let part = figure.health.clamp(0, 100) as f32 / 100.0;
        if figure.alive {
            let left = Rect::from_min_size(track.min, vec2(track.width() * part, 2.0));
            painter.rect_filled(left, radius(1.0), color);
        }
        response.clicked()
    }

    // ---- the round as a line ----

    /// How many of each team are alive, with everything that happened on it.
    fn draw_timeline(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, bar: Rect) {
        let round = f.round;
        let span = Span::new(bar, round.start, round.off);
        self.drag_clock(c, &span);
        let painter = c.painter();
        let paint = Lanes {
            painter,
            span: &span,
        };
        for team in 0..2 {
            let color = theme::side_color(round.sides[team]);
            paint.alive(&steps(f.game, round, team), team, color);
        }
        let middle = bar.top() + 23.0;
        painter.hline(bar.x_range(), middle, Stroke::new(1.0, white(0.12)));
        // What is still to come lies in the shade; so does what does not count.
        let now = span.x(f.tick);
        let shade = Color32::from_rgba_unmultiplied(20, 20, 22, 128);
        for (from, to) in [
            (now, bar.right()),
            (bar.left(), span.x(f64::from(round.live))),
            (span.x(f64::from(round.end)), bar.right()),
        ] {
            painter.rect_filled(
                Rect::from_x_y_ranges(from..=to.max(from), bar.y_range()),
                0.0,
                shade,
            );
        }
        for clutch in &round.clutches {
            let y = if f.game.players[clutch.player].team == 0 {
                bar.top() + 0.75
            } else {
                bar.bottom() - 0.75
            };
            let range = span.x(f64::from(clutch.tick))..=span.x(f64::from(round.end));
            painter.hline(range, y, Stroke::new(1.5, theme::TEXT));
        }
        for bomb in &round.bombs {
            let x = span.x(f64::from(bomb.tick));
            let line = Stroke::new(1.0, fade(theme::RED, 0.6));
            painter.vline(x, bar.top() + 4.0..=bar.bottom() - 4.0, line);
        }
        let notes = self.notes_of_round(round);
        for (tick, _) in &notes {
            let line = Stroke::new(1.0, fade(theme::NOTE, 0.6));
            painter.vline(span.x(f64::from(*tick)), bar.y_range(), line);
        }

        let mut pressed = None;
        let mut left = round.team_sizes();
        for (moment_idx, (tick, moment)) in round.moments().into_iter().enumerate() {
            let x = span.x(f64::from(tick));
            let own = f.game.involves(round, moment, f.selected);
            let (at, words) = match moment {
                Moment::Kill(index) => {
                    let kill = &round.kills[index];
                    let team = f.game.players[kill.victim].team;
                    let before = left[team] as f32;
                    left[team] = left[team].saturating_sub(1);
                    let at = pos2(x, bar.top() + level(team, before - 0.5));
                    let victim = f.name(kill.victim);
                    let desc = match kill.attacker {
                        Some(player) => {
                            format!("{} 击杀 {victim}（{}）", f.name(player), kill.weapon)
                        }
                        None => format!("{victim} 阵亡（{}）", kill.weapon),
                    };
                    (at, desc)
                }
                Moment::Bomb(index) => {
                    let words = bomb_words(round.bombs[index].event);
                    (pos2(x, middle), words.to_string())
                }
                Moment::Clutch(_) => continue,
            };
            let place = Rect::from_center_size(at, vec2(18.0, 20.0));
            let label = format!("{} {words}", f.clock(tick).text);
            let response = c.touch(("mark", tick, moment_idx), place, &label);
            let painter = c.painter();
            if let Moment::Kill(index) = moment {
                let color = f.color(round.kills[index].victim);
                if own {
                    painter.circle_filled(at, 8.0, color);
                    painter.circle_filled(at, 6.5, UNDER_MARK);
                    painter.circle_filled(at, 4.5, Color32::WHITE);
                } else {
                    painter.circle_filled(at, 5.5, UNDER_MARK);
                    painter.circle_filled(at, 3.5, color);
                }
            } else {
                diamond(painter, at, 8.0, UNDER_MARK);
                diamond(painter, at, 6.0, theme::RED);
            }
            if response.on_hover_text(label).clicked() {
                pressed = Some((tick, moment));
            }
        }
        let mut note = None;
        for (note_idx, (tick, words)) in notes.iter().enumerate() {
            let at = pos2(span.x(f64::from(*tick)), bar.top() + 3.0);
            let place = Rect::from_center_size(at, vec2(18.0, 20.0));
            let response = c.touch(("note", tick, note_idx), place, words);
            let corners = CornerRadius {
                nw: 5,
                ne: 5,
                se: 5,
                sw: 1,
            };
            let mark = Rect::from_center_size(at, Vec2::splat(9.0));
            c.painter()
                .rect_filled(mark.expand(2.0), radius(6.0), UNDER_MARK);
            c.painter().rect_filled(mark, corners, theme::NOTE);
            if response.on_hover_text(words).clicked() {
                note = Some(*tick);
            }
        }
        playhead(c.painter(), &span, f.tick);
        if let Some((tick, moment)) = pressed {
            self.go_to_moment(f.index, tick, moment);
        } else if let Some(tick) = note {
            self.clock.pause();
            self.review_seek(tick);
        }
    }

    /// Press or drag on a line to go to that tick.
    fn drag_clock(&mut self, c: &mut Canvas<'_>, span: &Span) {
        let id = c.id("line");
        let response =
            c.ui.interact(span.bar, id, Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
        let held = response.is_pointer_button_down_on() || response.dragged();
        let Some(pointer) = response.interact_pointer_pos().filter(|_| held) else {
            return;
        };
        let tick = span.tick(pointer.x);
        if tick != self.clock.exact_tick().get() {
            self.move_clock(tick);
        }
    }

    // ---- a death ----

    /// What happened in the last seconds before a death, and who could see whom.
    fn draw_duel(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, replay: &Replay, row: Rect) {
        let row = row.shrink2(vec2(10.0, 0.0));
        let Some(kill) = f.game.kill(replay.at) else {
            return;
        };
        let words = row.width() * 0.36;
        let painter = c.painter();
        let headline = text(19.0, theme::TEXT).tracking(-0.01);
        put(
            painter,
            pos2(row.left(), row.top() + 13.0),
            Align2::LEFT_CENTER,
            Line::new(&replay.sight.headline, headline).within(words),
        );
        let mut facts = Vec::new();
        let place = |player| f.place(player, kill.tick);
        if let Some(own) = place(replay.victim) {
            facts.push(own.to_string());
        }
        if let Some(theirs) = place(replay.killer) {
            facts.push(format!("对手在{}", spaced(theirs)));
        }
        if let Some(metres) = kill.metres {
            facts.push(format!("{metres:.0} 米"));
        }
        facts.push(kill.weapon.clone());
        facts.extend(kill.tags.iter().map(|tag| tag.to_string()));
        facts.push(match kill.damage_back {
            0 => "没打中对手".to_string(),
            damage => format!("还手打了 {damage}"),
        });
        if kill.victim_blind {
            facts.push("阵亡时被闪着".to_string());
        }
        put(
            painter,
            pos2(row.left(), row.top() + 36.0),
            Align2::LEFT_CENTER,
            Line::new(&facts.join("，"), text(12.5, theme::second())).within(words),
        );

        let lanes = [
            (replay.killer, &replay.sight.killer, 11.5),
            (replay.victim, &replay.sight.victim, 34.5),
        ];
        let from = row.left() + words + 32.0;
        let max_label = (row.width() * 0.24).max(80.0);
        let mut edge = from;
        for (player, _, y) in &lanes {
            let line = Line::new(f.name(*player), text(12.5, f.color(*player)).medium())
                .then(" 看得到对方", text(12.5, theme::second()))
                .within(max_label);
            let at = pos2(from, row.top() + y);
            edge = edge.max(put(painter, at, Align2::LEFT_CENTER, line).right());
        }
        let bar_left = (edge + 14.0).min((row.right() - 40.0).max(row.left()));
        let bar = Rect::from_min_max(pos2(bar_left, row.top()), row.max);
        let span = Span::new(bar, replay.from, replay.to);
        self.drag_clock(c, &span);
        let painter = c.painter();
        for (player, looks, y) in lanes {
            let lane = |from: f32, to: f32| {
                let top = bar.top() + y - 2.5;
                Rect::from_min_max(pos2(from, top), pos2(to, top + 5.0))
            };
            painter.rect_filled(lane(bar.left(), bar.right()), radius(3.0), white(0.1));
            for (since, until) in looks {
                let from = span.x(f64::from(*since));
                let to = span.x(f64::from(*until)).max(from + 3.0);
                painter.rect_filled(lane(from, to), radius(3.0), f.color(player));
            }
        }
        let died = span.x(f64::from(kill.tick));
        painter.vline(died, bar.y_range(), Stroke::new(1.5, theme::RED));
        playhead(painter, &span, f.tick);
    }

    // ---- controls ----

    fn draw_controls(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, row: Rect) {
        let middle = row.center().y;
        let mut x = row.left();
        if c.icon_button(
            Icon::Previous,
            pos2(x + 17.0, middle),
            34.0,
            "上一个时刻（Z）",
        )
        .clicked()
        {
            self.step_moment(false);
        }
        x += 38.0;
        let playing = self.clock.playing();
        let (icon, label) = if playing {
            (Icon::Pause, "暂停（空格）")
        } else {
            (Icon::Play, "播放（空格）")
        };
        let button = Rect::from_min_size(pos2(x, middle - 19.0), Vec2::splat(38.0));
        let response = c.touch("play", button, label);
        let bright = 1.0 - 0.12 * c.over(&response);
        c.painter()
            .circle_filled(button.center(), 19.0, fade(theme::TEXT, bright));
        icon.paint(c.painter(), button.center(), 18.0, theme::ON_WHITE);
        if response.on_hover_text(label).clicked() {
            if self.review.tab != Tab::Watch {
                self.open_tab(Tab::Watch);
            }
            self.clock.toggle();
        }
        x += 42.0;
        if c.icon_button(Icon::Next, pos2(x + 17.0, middle), 34.0, "下一个时刻（X）")
            .clicked()
        {
            self.step_moment(true);
        }
        x += 34.0;

        let right = self.draw_speeds(c, row);
        let gap = if f.layout.narrow { 10.0 } else { 24.0 };
        let rounds = Rect::from_min_max(pos2(x + gap, row.top()), pos2(right - gap, row.bottom()));
        self.draw_rounds(c, f, rounds);
    }

    /// Speeds and the button for notes, from the right. Returns their left end.
    fn draw_speeds(&mut self, c: &mut Canvas<'_>, row: Rect) -> f32 {
        let middle = row.center().y;
        let label = Line::new("笔记", text(13.0, theme::NOTE)).galley(c.painter());
        let width = 10.0 + 16.0 + 7.0 + label.size().x + 10.0;
        let button = Rect::from_min_max(
            pos2(row.right() - width, middle - 17.0),
            pos2(row.right(), middle + 17.0),
        );
        let response = c.press("add note", button, 10.0, Color32::TRANSPARENT, "写笔记");
        let pen = pos2(button.left() + 18.0, middle);
        Icon::Pen.paint(c.painter(), pen, 16.0, theme::NOTE);
        let at = pos2(button.left() + 33.0, middle - label.size().y / 2.0);
        c.painter().galley(at, label, theme::NOTE);
        if response.on_hover_text("写笔记（M）").clicked() {
            self.start_note();
        }
        let mut right = button.left() - 8.0;
        for (speed, label) in SPEEDS.iter().rev() {
            let on = (self.clock.speed() - speed).abs() < 0.001;
            let (color, ground) = if on {
                (theme::TEXT, white(0.12))
            } else {
                (theme::second(), Color32::TRANSPARENT)
            };
            let galley = Line::new(label, text(12.5, color)).galley(c.painter());
            let width = (galley.size().x + 12.0).max(34.0);
            let cell = Rect::from_min_max(
                pos2(right - width, middle - 15.0),
                pos2(right, middle + 15.0),
            );
            if c.press((label, "speed"), cell, 9.0, ground, label)
                .clicked()
            {
                self.clock.set_speed(*speed);
            }
            let at = cell.center() - galley.size() / 2.0;
            c.painter().galley(at, galley, theme::TEXT);
            right = cell.left() - 2.0;
        }
        right
    }

    /// Every round, with what the selected player did in it.
    fn draw_rounds(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, row: Rect) {
        const SIDE_CHANGE: f32 = 12.0;
        let rounds = &f.game.rounds;
        let changes = (1..rounds.len())
            .filter(|index| rounds[*index].sides != rounds[index - 1].sides)
            .count() as f32;
        let count = rounds.len().max(1) as f32;
        let width = (row.width() - changes * SIDE_CHANGE - (count - 1.0)) / count;
        let mut x = row.left();
        let mut chosen = None;
        for (index, round) in rounds.iter().enumerate() {
            if index > 0 && round.sides != rounds[index - 1].sides {
                x += SIDE_CHANGE;
            }
            let cell = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
            x += width + 1.0;
            let current = index == f.index;
            let kills = round
                .kills
                .iter()
                .filter(|kill| kill.by_opponent && kill.attacker == Some(f.selected))
                .count();
            let died = round.kills.iter().any(|kill| kill.victim == f.selected);
            let label = round_words(f, index, kills, died);
            let ground = if current {
                white(0.15)
            } else {
                Color32::TRANSPARENT
            };
            let response = c.press(("round", index), cell, 9.0, ground, &label);
            let painter = c.painter();
            let kind = if current {
                text(13.0, theme::TEXT).medium()
            } else {
                text(13.0, theme::second())
            };
            let at = pos2(cell.center().x, cell.top() + 12.5);
            let number = Line::new(&round.number.to_string(), kind);
            put(painter, at, Align2::CENTER_CENTER, number);

            let shown = kills.min(MOST_DOTS);
            let death = if died { 7.0 } else { 0.0 };
            let pieces = shown + usize::from(died);
            let total = shown as f32 * 3.5 + death + pieces.saturating_sub(1) as f32 * 2.0;
            let mut left = cell.center().x - total / 2.0;
            let y = cell.top() + 26.5;
            for _ in 0..shown {
                painter.circle_filled(pos2(left + 1.75, y), 1.75, theme::TEXT);
                left += 5.5;
            }
            if died {
                let dash = Rect::from_min_size(pos2(left, y - 0.75), vec2(7.0, 1.5));
                painter.rect_filled(dash, radius(1.0), theme::RED);
            }
            if let Some(winner) = round.winner {
                let color = theme::side_color(round.sides[winner]);
                let line = Rect::from_min_max(
                    pos2(cell.left() + 5.0, cell.bottom() - 4.5),
                    pos2(cell.right() - 5.0, cell.bottom() - 3.0),
                );
                painter.rect_filled(line, radius(1.0), color);
            }
            if response.on_hover_text(label).clicked() {
                chosen = Some(index);
            }
        }
        if let Some(index) = chosen {
            self.go_to_round(index);
        }
    }

    /// Tick and words of the notes in a round.
    pub fn notes_of_round(&self, round: &ReviewRound) -> Vec<(i32, String)> {
        self.notes
            .bookmarks_sorted_by_tick()
            .into_iter()
            .filter(|note| (round.start..=round.off).contains(&note.tick))
            .map(|note| (note.tick, note.text.clone()))
            .collect()
    }
}

pub fn bomb_words(event: BombEvent) -> &'static str {
    match event {
        BombEvent::Planted => "下包",
        BombEvent::Defused => "拆包",
        BombEvent::Exploded => "爆炸",
    }
}

fn round_words(f: &Frame<'_>, index: usize, kills: usize, died: bool) -> String {
    let round = &f.game.rounds[index];
    let result = match round.winner {
        Some(winner) => format!("{}赢", f.game.team_names[winner]),
        None => "没有结果".to_string(),
    };
    let [ours, theirs] = round.score;
    let end = if died { "阵亡" } else { "存活" };
    format!(
        "第 {} 回合，{result}，{ours}:{theirs}；{} {kills} 杀，{end}",
        round.number,
        f.name(f.selected)
    )
}

/// Ticks laid out along a line.
struct Span {
    bar: Rect,
    from: i32,
    to: i32,
}

impl Span {
    fn new(bar: Rect, from: i32, to: i32) -> Self {
        Self {
            bar,
            from,
            to: to.max(from + 1),
        }
    }

    fn x(&self, tick: f64) -> f32 {
        let part = (tick - f64::from(self.from)) / f64::from(self.to - self.from);
        self.bar.left() + self.bar.width() * part.clamp(0.0, 1.0) as f32
    }

    fn tick(&self, x: f32) -> i32 {
        let part = ((x - self.bar.left()) / self.bar.width().max(1.0)).clamp(0.0, 1.0);
        self.from + (part * (self.to - self.from) as f32).round() as i32
    }
}

/// Height of the line that says `count` players of a team are alive.
fn level(team: usize, count: f32) -> f32 {
    if team == 0 {
        22.0 - 4.0 * count
    } else {
        24.0 + 4.0 * count
    }
}

/// How many players of a team are left, from each tick at which that changed.
fn steps(game: &ReviewMatch, round: &ReviewRound, team: usize) -> Vec<(i32, usize)> {
    let mut left = round.team_sizes()[team];
    let mut steps = vec![(round.start, left)];
    for kill in &round.kills {
        if game.players[kill.victim].team == team {
            left = left.saturating_sub(1);
            steps.push((kill.tick, left));
        }
    }
    steps
}

struct Lanes<'a> {
    painter: &'a Painter,
    span: &'a Span,
}

impl Lanes<'_> {
    fn alive(&self, steps: &[(i32, usize)], team: usize, color: Color32) {
        let bar = self.span.bar;
        let base = bar.top() + 23.0;
        let mut edge: Vec<Pos2> = Vec::with_capacity(steps.len() * 2);
        let mut area = Mesh::default();
        for (index, (tick, left)) in steps.iter().enumerate() {
            let from = self.span.x(f64::from(*tick));
            let to = steps
                .get(index + 1)
                .map_or(bar.right(), |(next, _)| self.span.x(f64::from(*next)));
            let y = bar.top() + level(team, *left as f32);
            edge.extend([pos2(from, y), pos2(to, y)]);
            let block = Rect::from_two_pos(pos2(from, y), pos2(to, base));
            area.add_colored_rect(block, fade(color, 0.13));
        }
        self.painter.add(Shape::mesh(area));
        self.painter.add(Shape::line(edge, Stroke::new(1.5, color)));
    }
}

fn diamond(painter: &Painter, at: Pos2, reach: f32, color: Color32) {
    let points = vec![
        at - vec2(0.0, reach),
        at + vec2(reach, 0.0),
        at + vec2(0.0, reach),
        at - vec2(reach, 0.0),
    ];
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

fn playhead(painter: &Painter, span: &Span, tick: f64) {
    let x = span.x(tick);
    let bar = span.bar;
    painter.vline(
        x,
        bar.top() - 2.0..=bar.bottom() + 2.0,
        Stroke::new(1.5, Color32::WHITE),
    );
    painter.circle_filled(pos2(x, bar.top() - 1.0), 4.0, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_on_the_line_and_its_tick_agree() {
        let bar = Rect::from_min_size(pos2(100.0, 0.0), vec2(1000.0, 46.0));
        let span = Span::new(bar, 6400, 12800);
        for tick in [6400, 7000, 12800] {
            assert_eq!(span.tick(span.x(f64::from(tick))), tick);
        }
        assert_eq!(span.tick(0.0), 6400, "left of the line");
        assert_eq!(span.tick(9999.0), 12800, "right of the line");
    }

    #[test]
    fn the_two_teams_grow_away_from_the_middle() {
        assert!(level(0, 5.0) < level(0, 1.0));
        assert!(level(1, 5.0) > level(1, 1.0));
        assert!(level(0, 0.0) < level(1, 0.0));
    }
}
