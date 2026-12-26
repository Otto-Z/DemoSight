//! The list next to the map of thrown grenades.

use super::data::{ReviewMatch, Throw, ThrowKind};
use super::map::throw_color;
use super::paint::{Canvas, put, radius};
use super::panel::{ROUND, remark};
use super::screen::{Frame, width_of};
use super::state::ReviewUi;
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use eframe::egui;
use egui::{Align2, Color32, Rect, Sense, pos2, vec2};

impl ReviewUi {
    /// The throws that pass the filters, in the order they were thrown.
    pub fn throws_shown(&self, game: &ReviewMatch, round: usize) -> Vec<usize> {
        let wanted = |kind: ThrowKind| {
            ThrowKind::SHOWN
                .iter()
                .position(|shown| *shown == kind)
                .is_some_and(|index| self.kinds[index])
        };
        (0..game.throws.len())
            .filter(|&index| {
                let throw = &game.throws[index];
                wanted(throw.kind)
                    && (!self.throws_of_round || throw.round == round)
                    && (self.throws_of_all || throw.player == Some(self.selected))
            })
            .collect()
    }
}

impl DemoSightApp {
    pub fn draw_utility_side(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let side = f.layout.side;
        c.glass(side, ROUND);
        c.ui.interact(side, c.id("side"), Sense::click_and_drag());
        let shown = self.review.throws_shown(f.game, f.index);
        // A throw that the filters hide is not the one being looked at any more.
        self.review.throw = self.review.throw.filter(|throw| shown.contains(throw));
        let mut top = side.top();
        if let Some(index) = self.review.throw {
            top = self.draw_chosen_throw(c, f, index);
        }
        let room = side.width() - 32.0;
        let small = text(13.0, theme::second());
        let mut words = count_words(f.game, &shown, ThrowKind::label);
        if width_of(c, &words, small) > room {
            words = count_words(f.game, &shown, ThrowKind::short);
        }
        let line = Line::new(&words, small).within(room);
        let at = pos2(side.left() + 16.0, top + 26.0);
        put(c.painter(), at, Align2::LEFT_CENTER, line);
        let list = Rect::from_min_max(
            pos2(side.left() + 8.0, top + 46.0),
            side.max - vec2(8.0, 10.0),
        );
        if shown.is_empty() {
            remark(c, list, "换一个选手，或者看整场。");
            return;
        }
        let mut chosen = None;
        let whole_match = !self.review.throws_of_round;
        c.scroll("throws", list, |c| {
            for &index in &shown {
                let throw = &f.game.throws[index];
                let rect = c.row(52.0);
                if !c.ui.is_rect_visible(rect) {
                    continue;
                }
                let hot = self.review.throw == Some(index);
                let ground = if hot {
                    white(0.13)
                } else {
                    Color32::TRANSPARENT
                };
                let label = throw.kind.label();
                let response = c.press(("throw", index), rect, 10.0, ground, label);
                let painter = c.painter();
                let (first, second) = (rect.top() + 17.0, rect.top() + 36.0);
                let left = rect.left() + 8.0;
                let round = &f.game.rounds[throw.round];
                let stamp = round.clock(throw.start, f.game.tick_rate).text;
                let time = Line::new(&stamp, text(12.5, theme::third()));
                put(painter, pos2(left, first), Align2::LEFT_CENTER, time);
                let x = left + 42.0;
                painter.circle_filled(pos2(x + 3.5, first), 3.5, throw_color(throw.kind));
                let (name, color) = thrower(f.game, throw);
                let mut line = Line::new(label, text(13.5, theme::TEXT).medium())
                    .gap(7.0)
                    .then(name, text(13.5, color).medium());
                if whole_match {
                    let round = format!("第 {} 回合", round.number);
                    line = line.gap(7.0).then(&round, text(12.5, theme::third()));
                }
                let room = rect.right() - 8.0 - x;
                let line = line.within(room - 14.0);
                put(painter, pos2(x + 14.0, first), Align2::LEFT_CENTER, line);
                let result = f.throw_words(index);
                let line = Line::new(&result, text(12.5, theme::third())).within(room);
                put(painter, pos2(x, second), Align2::LEFT_CENTER, line);
                // The row holds one line of it.
                if response.on_hover_text(result).clicked() {
                    chosen = Some(index);
                }
            }
        });
        if let Some(index) = chosen {
            // Its own floor is the one to see.
            self.review.floor = None;
            let again = self.review.throw == Some(index);
            self.review.throw = (!again).then_some(index);
        }
    }

    /// The throw that was picked on the map or in the list. Returns where it ends.
    fn draw_chosen_throw(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, index: usize) -> f32 {
        let side = f.layout.side;
        let Some(throw) = f.game.throws.get(index) else {
            return side.top();
        };
        let width = side.width() - 16.0;
        let result = Line::new(&f.throw_words(index), text(14.0, theme::second()))
            .wrapped(width - 32.0, 20.0)
            .galley(c.painter());
        let height = 16.0 + 24.0 + 26.0 + result.size().y + 14.0 + 36.0 + 16.0;
        let card = Rect::from_min_size(side.min + vec2(8.0, 8.0), vec2(width, height));
        let painter = c.painter();
        painter.rect_filled(card, radius(11.0), white(0.07));
        let left = card.left() + 16.0;
        let first = card.top() + 28.0;
        painter.circle_filled(pos2(left + 4.0, first), 4.0, throw_color(throw.kind));
        let round = &f.game.rounds[throw.round];
        let stamp = round.clock(throw.start, f.game.tick_rate).text;
        let when = format!("第 {} 回合 {stamp}", round.number);
        let line = Line::new(throw.kind.label(), text(17.0, theme::TEXT).medium())
            .gap(9.0)
            .then(&when, text(12.5, theme::third()));
        put(painter, pos2(left + 17.0, first), Align2::LEFT_CENTER, line);
        let (name, color) = thrower(f.game, throw);
        let line = Line::new(name, text(14.0, color).medium());
        put(painter, pos2(left, first + 25.0), Align2::LEFT_CENTER, line);
        painter.galley(pos2(left, first + 38.0), result, theme::TEXT);
        let button = Rect::from_min_max(
            pos2(left, card.bottom() - 52.0),
            pos2(card.right() - 16.0, card.bottom() - 16.0),
        );
        if c.main_button(button, "看投掷过程").clicked() {
            self.watch_throw(index);
        }
        card.bottom()
    }
}

fn thrower<'a>(game: &'a ReviewMatch, throw: &Throw) -> (&'a str, Color32) {
    match throw.player {
        Some(player) => {
            let side = game.rounds[throw.round].side_of(game, player);
            (&game.players[player].name, theme::side_color(side))
        }
        None => ("不知道是谁", theme::second()),
    }
}

fn count_words(game: &ReviewMatch, shown: &[usize], name: fn(ThrowKind) -> &'static str) -> String {
    if shown.is_empty() {
        return "没有符合条件的道具。".to_string();
    }
    let kinds: Vec<String> = ThrowKind::SHOWN
        .iter()
        .map(|kind| {
            let count = shown
                .iter()
                .filter(|&&index| game.throws[index].kind == *kind)
                .count();
            (name(*kind), count)
        })
        .filter(|(_, count)| *count > 0)
        .map(|(label, count)| format!("{label} {count}"))
        .collect();
    format!("共 {} 颗：{}", shown.len(), kinds.join("，"))
}

/// What a throw did.
pub fn result_words(game: &ReviewMatch, throw: &Throw) -> String {
    match throw.kind {
        ThrowKind::Smoke if throw.end <= throw.land => return "没有散开".to_string(),
        ThrowKind::Fire if throw.end <= throw.land && throw.hits.is_empty() => {
            return "没有烧起来".to_string();
        }
        _ => {}
    }
    if throw.kind == ThrowKind::Smoke {
        let seconds = (throw.end - throw.land) as f32 / game.tick_rate;
        return format!("持续 {seconds:.0} 秒");
    }
    let flash = throw.kind == ThrowKind::Flash;
    let amount = |hit: &super::data::ThrowHit| {
        if flash {
            format!("{:.1} 秒", hit.amount)
        } else {
            format!("−{:.0}", hit.amount)
        }
    };
    let team = |player: usize| game.players[player].team;
    let (mut opponents, mut mates, mut own) = (Vec::new(), Vec::new(), None);
    for hit in &throw.hits {
        let words = format!("{} {}", game.players[hit.player].name, amount(hit));
        match throw.player {
            Some(thrower) if thrower == hit.player => own = Some(amount(hit)),
            Some(thrower) if team(thrower) == team(hit.player) => mates.push(words),
            _ => opponents.push(words),
        }
    }
    let (hit, by_mistake, self_hit) = if flash {
        ("闪到", "闪到队友", "自己被闪")
    } else {
        ("伤到", "误伤", "自己")
    };
    let mut parts = Vec::new();
    if !opponents.is_empty() {
        parts.push(format!("{hit} {}", opponents.join("、")));
    }
    if !mates.is_empty() {
        parts.push(format!("{by_mistake} {}", mates.join("、")));
    }
    if let Some(own) = own {
        parts.push(format!("{self_hit} {own}"));
    }
    match (parts.is_empty(), flash) {
        (true, true) => "没有闪到人".to_string(),
        (true, false) => "没有伤到人".to_string(),
        _ => parts.join("；"),
    }
}
