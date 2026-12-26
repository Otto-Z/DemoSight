//! The page with the numbers of one player over several matches.

use super::history::{Choice, List, Report, Row, basis, number, place_words};
use super::library::age_words;
use super::names::map_label;
use super::paint::{self, Canvas, Icon, put, radius};
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use demosight_history::Side;
use demosight_history::stats::{Thrown, Verdict};
use eframe::egui;
use egui::{Align2, Color32, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};
use std::sync::Arc;
use std::time::Duration;

const MARGIN: Vec2 = Vec2::new(64.0, 44.0);
const PLAYERS: f32 = 176.0;
const PLAYER_ROW: f32 = 34.0;
const SCROLL_BAR: f32 = 14.0;
const ROW: f32 = 56.0;
/// Most maps one can choose between next to each other.
const MAPS: usize = 4;
/// Most matches a line shows.
const POINTS: usize = 30;
const LIMITS: &str =
    "demo 里没有比赛日期，先后按文件时间排。烟和火只数丢了多少、伤了多少，封住了谁看不出来。";

impl DemoSightApp {
    pub fn leave_history(&mut self) {
        self.review.history.open = false;
    }

    pub fn draw_history(&mut self, c: &mut Canvas<'_>) {
        let report = self.history_report();
        let page = c.backdrop.window.shrink2(MARGIN);
        let map = report.as_ref().and_then(|report| {
            let chosen = report.choice.map.as_ref();
            chosen.or(report.maps.first().map(|(map, _)| map)).cloned()
        });
        self.draw_cover(c, map.as_deref(), &[(0.0, 0.72), (0.3, 0.84), (1.0, 0.95)]);
        self.draw_history_top(c, page);
        let limits = Line::new(LIMITS, text(13.0, theme::third())).within(page.width());
        put(c.painter(), page.left_bottom(), Align2::LEFT_CENTER, limits);
        let body = Rect::from_min_max(
            pos2(page.left(), page.top() + 72.0),
            pos2(page.right(), page.bottom() - 30.0),
        );
        match report {
            Some(report) => self.draw_report(c, body, &report),
            None => self.draw_empty_history(c, body),
        }
    }

    /// The way back, and the demos that are still to be read.
    fn draw_history_top(&mut self, c: &mut Canvas<'_>, page: Rect) {
        let middle = page.top() + 20.0;
        let back = pos2(page.left() + 8.0, middle);
        if c.icon_button(Icon::Back, back, 34.0, "返回对局列表")
            .clicked()
        {
            self.leave_history();
        }
        let title = Line::new("跨场统计", text(15.0, theme::TEXT).medium());
        let at = pos2(page.left() + 34.0, middle);
        put(c.painter(), at, Align2::LEFT_CENTER, title);

        let button = Rect::from_min_size(pos2(page.right() - 144.0, page.top()), vec2(144.0, 40.0));
        let beside = pos2(button.left() - 16.0, middle);
        let say = |c: &Canvas<'_>, words: &str| {
            let line = Line::new(words, text(13.5, theme::second()));
            put(c.painter(), beside, Align2::RIGHT_CENTER, line);
        };
        if let Some(progress) = self.review.history.progress() {
            if progress.stopping {
                say(c, "读完手上这一场就停");
            } else {
                say(
                    c,
                    &format!("正在读第 {} / {} 场", progress.done + 1, progress.total),
                );
                c.painter().rect_filled(button, radius(20.0), white(0.08));
                if c.quiet_button(button, "停下").clicked() {
                    self.review.history.stop_reading();
                }
            }
            c.ui.ctx().request_repaint_after(Duration::from_millis(200));
            return;
        }
        let unread = self.unread_demos();
        let passed = self.review.history.passed_over();
        if !unread.is_empty() {
            let label = format!("读入 {} 场对局", unread.len());
            if c.main_button(button, &label).clicked() {
                self.read_into_history(unread);
            }
        } else if let Some((path, why)) = passed.last() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let words = format!("{} 个 demo 没有算进来。{name}：{why}", passed.len());
            let line = Line::new(&words, text(13.5, theme::second()));
            let line = line.within(page.width() - 200.0);
            put(
                c.painter(),
                pos2(page.right(), middle),
                Align2::RIGHT_CENTER,
                line,
            );
        }
    }

    fn draw_empty_history(&self, c: &Canvas<'_>, body: Rect) {
        let reading = self.review.history.progress().is_some();
        let (title, about) = match &self.review.history.problem {
            Some(problem) => ("打不开以前的记录", problem.as_str()),
            None if reading => ("正在读第一场", "读完一场就会先显示一场。"),
            None => (
                "还没有读过对局",
                "点右上角把对局读进来，每场只读一次。\
                 之后可以看任何一名选手的首杀、常死位置和道具，以及它们一场一场是怎么变的。",
            ),
        };
        let size = (c.backdrop.window.width() * 0.045).clamp(40.0, 68.0);
        let kind = text(size, theme::TEXT).light().tracking(-0.035);
        let at = pos2(body.left(), body.center().y - size * 0.6);
        put(c.painter(), at, Align2::LEFT_CENTER, Line::new(title, kind));
        let galley = Line::new(about, text(15.0, theme::second()))
            .wrapped(body.width().min(640.0), 24.0)
            .galley(c.painter());
        let at = pos2(body.left(), body.center().y + 8.0);
        c.painter().galley(at, galley, theme::TEXT);
    }

    fn draw_report(&mut self, c: &mut Canvas<'_>, body: Rect, report: &Arc<Report>) {
        let mut choice = report.choice.clone();
        let players = body.with_max_x(body.left() + PLAYERS);
        let player = draw_players(c, players, report);
        let rest = body.with_min_x(body.left() + PLAYERS + 44.0);
        draw_heading(c, rest, report);
        draw_filters(c, rest.min + vec2(0.0, 74.0), report, &mut choice);
        let columns = rest.with_min_y(rest.top() + 128.0);
        let gap = 48.0;
        let left = (columns.width() - gap) * 0.52;
        let numbers = columns.with_max_x(columns.left() + left);
        let places = columns.with_min_x(numbers.right() + gap);
        draw_numbers(c, numbers, report);
        self.draw_lists(c, places, report, &mut choice);
        if choice != report.choice {
            self.review.history.choose(choice);
        }
        if let Some(player) = player {
            self.review.history.choose_player(player);
        }
    }

    fn draw_lists(
        &mut self,
        c: &mut Canvas<'_>,
        rect: Rect,
        report: &Arc<Report>,
        choice: &mut Choice,
    ) {
        let list = list_under(rect);
        let with_map = report.choice.map.is_none() && report.maps.len() > 1;
        if let Some(place) = &report.choice.place {
            let middle = rect.top() + 12.0;
            let back = pos2(rect.left() + 8.0, middle);
            let left = c.icon_button(Icon::Back, back, 30.0, "返回").clicked();
            let count = report.chosen_deaths.len();
            let words = format!("{}，阵亡 {count} 次", place_words(place, with_map));
            let line = Line::new(&words, text(14.0, theme::TEXT).medium());
            let line = line.within(rect.width() - 34.0);
            let at = pos2(rect.left() + 32.0, middle);
            put(c.painter(), at, Align2::LEFT_CENTER, line);
            let mut chosen = None;
            c.scroll("deaths here", list, |c| {
                for (index, death) in report.chosen_deaths.iter().enumerate() {
                    if death_row(c, index, &death.title, &death.about) {
                        chosen = Some(death);
                    }
                }
            });
            if left {
                choice.place = None;
            }
            if let (Some(death), Some(player)) = (chosen, report.choice.player) {
                self.show_death_of(death, player);
            }
            return;
        }
        let shown = self.review.history.list;
        let mut x = rect.left();
        for (which, label) in [
            (List::Deaths, "常死位置"),
            (List::Openings, "首杀对决"),
            (List::Utility, "道具"),
        ] {
            let on = shown == which;
            let color = if on { theme::TEXT } else { theme::third() };
            let galley = Line::new(label, text(14.0, color).medium()).galley(c.painter());
            let width = galley.size().x;
            let tab = Rect::from_min_size(pos2(x, rect.top()), vec2(width, 26.0));
            if c.touch((label, "list"), tab.expand2(vec2(9.0, 4.0)), label)
                .clicked()
            {
                self.review.history.list = which;
            }
            let at = pos2(x, tab.center().y - galley.size().y / 2.0);
            c.painter().galley(at, galley, theme::TEXT);
            x += width + 22.0;
        }
        match shown {
            List::Deaths => c.scroll("death places", list, |c| {
                nothing(c, report.deaths.is_empty(), "没有被对手击杀过");
                let most = report.deaths.first().map_or(1, |place| place.deaths);
                for place in &report.deaths {
                    let about = format!(
                        "没人补枪 {}，首死 {}，平均开局后 {:.0} 秒",
                        place.untraded, place.opening, place.seconds
                    );
                    let words = place_words(&place.place, with_map);
                    let counts = [("阵亡", place.deaths), ("击杀", place.kills)];
                    let share = place.deaths as f32 / most as f32;
                    if place_row(c, &words, &about, &counts, Some(share)) {
                        choice.place = Some(place.place.clone());
                    }
                }
            }),
            List::Openings => c.scroll("opening places", list, |c| {
                let all = &report.openings;
                nothing(c, all.places.is_empty(), "没有参与过首杀对决");
                if !all.places.is_empty() {
                    let words = format!(
                        "赢下首杀 {} 次，其中 {} 次赢了这回合",
                        all.won, all.round_after_won
                    );
                    let about = format!(
                        "丢掉首杀 {} 次，其中 {} 次还是赢了这回合",
                        all.lost, all.round_after_lost
                    );
                    fact_row(c, &words, &[about]);
                }
                for place in &all.places {
                    let words = place_words(&place.place, with_map);
                    let counts = [("赢", place.won), ("输", place.lost)];
                    let about = format!("{} 次对决", place.won + place.lost);
                    place_row(c, &words, &about, &counts, None);
                }
            }),
            List::Utility => c.scroll("utility", list, |c| {
                draw_utility(c, report, with_map);
            }),
        }
    }
}

/// The list of players. Gives the one that was clicked.
fn draw_players(c: &mut Canvas<'_>, rect: Rect, report: &Report) -> Option<u64> {
    let heading = Line::new("选手", text(12.5, theme::third()));
    let at = rect.min + vec2(0.0, 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, heading);
    let list = Rect::from_min_max(
        rect.min + vec2(-10.0, 28.0),
        rect.max + vec2(SCROLL_BAR, 0.0),
    );
    let mut chosen = None;
    c.scroll("players", list, |c| {
        for player in &report.players {
            let on = report.choice.player == Some(player.steam_id);
            let row = next_row(c, PLAYER_ROW);
            if !c.ui.is_rect_visible(row) {
                continue;
            }
            let ground = if on {
                white(0.12)
            } else {
                Color32::TRANSPARENT
            };
            let name = ("player", player.steam_id);
            if c.press(name, row, 9.0, ground, &player.name).clicked() {
                chosen = Some(player.steam_id);
            }
            let middle = row.center().y;
            let count = Line::new(&player.matches.to_string(), text(12.5, theme::third()));
            let at = pos2(row.right() - 10.0, middle);
            let left = put(c.painter(), at, Align2::RIGHT_CENTER, count).left();
            let color = if on { theme::TEXT } else { theme::second() };
            let start = row.left() + 10.0;
            let line = Line::new(&player.name, text(13.5, color)).within(left - 10.0 - start);
            put(c.painter(), pos2(start, middle), Align2::LEFT_CENTER, line);
        }
    });
    chosen
}

fn draw_heading(c: &Canvas<'_>, rect: Rect, report: &Report) {
    let kind = text(40.0, theme::TEXT).light().tracking(-0.03);
    let line = Line::new(&report.name, kind).within(rect.width());
    let at = pos2(rect.left(), rect.top() + 18.0);
    put(c.painter(), at, Align2::LEFT_CENTER, line);
    let mut words = format!("{} 场，{} 回合", report.matches, report.rounds);
    if let Ok(last) = u64::try_from(report.last_played)
        && report.matches > 0
    {
        words = format!("{words}，最近一场 {}", age_words(Some(last)));
    }
    let line = Line::new(&words, text(13.5, theme::second()));
    let at = pos2(rect.left(), rect.top() + 54.0);
    put(c.painter(), at, Align2::LEFT_CENTER, line);
}

fn draw_filters(c: &mut Canvas<'_>, mut at: Pos2, report: &Report, choice: &mut Choice) {
    let maps: Vec<Option<&String>> = std::iter::once(None)
        .chain(report.maps.iter().take(MAPS).map(|(map, _)| Some(map)))
        .collect();
    let items: Vec<_> = maps
        .iter()
        .map(|map| {
            let label = map.map_or("全部地图".to_string(), |map| map_label(map));
            paint::Choice::new(label, report.choice.map.as_ref() == *map)
        })
        .collect();
    let (pressed, width) = c.choices("maps", at, &items);
    if let Some(pressed) = pressed {
        choice.map = maps[pressed].cloned();
        choice.place = None;
    }
    at.x += width + 8.0;
    let sides = [(None, "两边"), (Some(Side::T), "T"), (Some(Side::Ct), "CT")];
    let items = sides.map(|(side, label)| paint::Choice::new(label, report.choice.side == side));
    let (pressed, width) = c.choices("sides", at, &items);
    if let Some(pressed) = pressed {
        choice.side = sides[pressed].0;
        choice.place = None;
    }
    at.x += width + 8.0;
    let ranges = [
        (None, "全部"),
        (Some(20), "近 20 场"),
        (Some(10), "近 10 场"),
    ];
    let items = ranges.map(|(last, label)| paint::Choice::new(label, report.choice.last == last));
    if let (Some(pressed), _) = c.choices("range", at, &items) {
        choice.last = ranges[pressed].0;
        choice.place = None;
    }
}

fn draw_numbers(c: &mut Canvas<'_>, rect: Rect, report: &Report) {
    let words = if report.rows.iter().all(|row| row.change.is_none()) {
        "场次还少，只能看数字，看不出变化"
    } else {
        "拿最近 5 场和之前比，差得明显才会写出来"
    };
    let line = Line::new(words, text(12.5, theme::third())).within(rect.width());
    let at = pos2(rect.left(), rect.top() + 13.0);
    put(c.painter(), at, Align2::LEFT_CENTER, line);
    let list = list_under(rect);
    c.scroll("numbers", list, |c| {
        for row in &report.rows {
            number_row(c, row);
        }
    });
}

/// The next row of a list, which leaves room for the bar to scroll with.
fn next_row(c: &mut Canvas<'_>, height: f32) -> Rect {
    let row = c.row(height);
    row.with_max_x(row.right() - SCROLL_BAR)
}

/// Where such a list goes, so that its rows are as wide as `rect`.
fn list_under(rect: Rect) -> Rect {
    Rect::from_min_max(rect.min + vec2(0.0, 38.0), rect.max + vec2(SCROLL_BAR, 0.0))
}

fn rule(c: &Canvas<'_>, rect: Rect) {
    let line = Stroke::new(1.0, white(0.07));
    c.painter().hline(rect.x_range(), rect.top() + 0.5, line);
}

fn number_row(c: &mut Canvas<'_>, row: &Row) {
    let rect = next_row(c, ROW);
    rule(c, rect);
    let middle = rect.center().y;
    let chart = Rect::from_min_max(
        pos2(
            rect.right() - (rect.width() * 0.3).min(170.0),
            middle - 15.0,
        ),
        pos2(rect.right() - 5.0, middle + 15.0),
    );
    draw_trend(c, chart, row);
    let value = number(row.metric, row.total);
    let color = if value.is_some() {
        theme::TEXT
    } else {
        theme::third()
    };
    let kind = text(22.0, color).light().figures().tracking(-0.02);
    let line = Line::new(value.as_deref().unwrap_or("无"), kind);
    let at = pos2(chart.left() - 24.0, middle);
    let left = put(c.painter(), at, Align2::RIGHT_CENTER, line).left();
    let room = left - 14.0 - rect.left();
    let clear = row
        .change
        .filter(|change| change.verdict != Verdict::Unclear)
        .and_then(|change| {
            let from = number(row.metric, change.before)?;
            let to = number(row.metric, change.after)?;
            let verdict = match change.verdict {
                Verdict::Better => "变好了",
                Verdict::Worse => "变差了",
                _ => "和以前不同",
            };
            Some(format!("{verdict}，从 {from} 到 {to}"))
        });
    let (about, color) = match clear {
        Some(words) => (words, theme::ink(0.92)),
        None => (basis(row.metric, row.total), theme::third()),
    };
    let title = Line::new(row.metric.label(), text(14.0, theme::TEXT)).within(room);
    let at = pos2(rect.left(), middle - 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, title);
    let line = Line::new(&about, text(12.5, color)).within(room);
    let at = pos2(rect.left(), middle + 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, line);
}

/// One line from match to match. All it needs to say in words is under the pointer.
fn draw_trend(c: &mut Canvas<'_>, rect: Rect, row: &Row) {
    let shown = &row.points[row.points.len().saturating_sub(POINTS)..];
    let values: Vec<Option<f32>> = shown
        .iter()
        .map(|(_, ratio)| ratio.value().map(|value| value as f32))
        .collect();
    let most = values.iter().flatten().copied().fold(0.0, f32::max);
    if values.iter().all(Option::is_none) {
        return;
    }
    let step = rect.width() / (values.len().max(2) - 1) as f32;
    // The latest match is at the right end, also when it is the only one.
    let first = rect.right() - step * (values.len() - 1) as f32;
    let place = |index: usize, value: f32| {
        let height = if most > 0.0 { value / most } else { 0.0 };
        pos2(
            first + step * index as f32,
            rect.bottom() - rect.height() * height,
        )
    };
    let painter = c.painter();
    painter.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, white(0.1)));
    let line = Stroke::new(1.5, theme::ink(0.62));
    let mut run = Vec::new();
    for (index, value) in values.iter().enumerate() {
        match value {
            Some(value) => run.push(place(index, *value)),
            None => painter.extend([Shape::line(std::mem::take(&mut run), line)]),
        }
    }
    painter.extend([Shape::line(run, line)]);
    let known = |index: &usize| values[*index].is_some();
    let latest = (0..values.len()).rev().find(known);
    let label = row.metric.label();
    let response = c.ui.interact(
        rect.expand2(vec2(6.0, 10.0)),
        c.id(("trend", label)),
        egui::Sense::hover(),
    );
    let pointed = response.hover_pos().and_then(|pointer| {
        let index = ((pointer.x - first) / step).round().max(0.0) as usize;
        Some(index.min(values.len() - 1)).filter(known)
    });
    let Some((index, value)) = pointed
        .or(latest)
        .and_then(|index| Some((index, values[index]?)))
    else {
        return;
    };
    c.painter()
        .circle_filled(place(index, value), 4.0, theme::TEXT);
    let (game, ratio) = &shown[index];
    if let Some(value) = number(row.metric, *ratio) {
        let words = format!("{game}\n{label} {value}\n{}", basis(row.metric, *ratio));
        response.on_hover_text(words);
    }
}

fn nothing(c: &mut Canvas<'_>, empty: bool, words: &str) {
    if empty {
        let rect = next_row(c, ROW);
        rule(c, rect);
        let line = Line::new(words, text(13.5, theme::third()));
        put(c.painter(), rect.left_center(), Align2::LEFT_CENTER, line);
    }
}

/// A place with two counts. The ground behind it is as long as its share of the largest one.
/// Returns whether it was pressed.
fn place_row(
    c: &mut Canvas<'_>,
    title: &str,
    about: &str,
    counts: &[(&str, usize); 2],
    share: Option<f32>,
) -> bool {
    let rect = next_row(c, ROW);
    if !c.ui.is_rect_visible(rect) {
        return false;
    }
    rule(c, rect);
    let pressed = share.is_some_and(|share| {
        let ground = rect.expand2(vec2(10.0, 0.0));
        let response = c.press((title, "place"), ground, 10.0, Color32::TRANSPARENT, title);
        let bar = ground.shrink2(vec2(0.0, 5.0));
        let bar = bar.with_max_x(bar.left() + bar.width() * share);
        c.painter().rect_filled(bar, radius(8.0), white(0.065));
        response.clicked()
    });
    let middle = rect.center().y;
    let mut right = rect.right();
    for (label, count) in counts.iter().rev() {
        let at = pos2(right, middle);
        let value = Line::new(label, text(12.5, theme::third())).gap(6.0).then(
            &count.to_string(),
            text(20.0, theme::TEXT).light().figures(),
        );
        put(c.painter(), at, Align2::RIGHT_CENTER, value);
        right -= 72.0;
    }
    let room = right - rect.left();
    let title = Line::new(title, text(14.0, theme::TEXT)).within(room);
    let at = pos2(rect.left(), middle - 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, title);
    let about = Line::new(about, text(12.5, theme::third())).within(room);
    let at = pos2(rect.left(), middle + 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, about);
    pressed
}

/// Returns whether to replay this death.
fn death_row(c: &mut Canvas<'_>, index: usize, title: &str, about: &str) -> bool {
    let rect = next_row(c, ROW);
    if !c.ui.is_rect_visible(rect) {
        return false;
    }
    rule(c, rect);
    let ground = rect.expand2(vec2(10.0, 0.0));
    let response = c.press(("death", index), ground, 10.0, Color32::TRANSPARENT, title);
    let middle = rect.center().y;
    let icon = pos2(rect.right() - 10.0, middle);
    let color = theme::ink(0.58 + 0.42 * c.over(&response));
    Icon::Replay.paint(c.painter(), icon, 16.0, color);
    let room = rect.width() - 34.0;
    let title = Line::new(title, text(14.0, theme::TEXT)).within(room);
    let at = pos2(rect.left(), middle - 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, title);
    let about = Line::new(about, text(12.5, theme::third())).within(room);
    let at = pos2(rect.left(), middle + 10.0);
    put(c.painter(), at, Align2::LEFT_CENTER, about);
    response.clicked()
}

fn fact_row(c: &mut Canvas<'_>, title: &str, lines: &[String]) {
    const LINE: f32 = 20.0;
    let rect = next_row(c, 36.0 + LINE * lines.len() as f32);
    rule(c, rect);
    let mut at = rect.min + vec2(0.0, 18.0);
    let title = Line::new(title, text(14.0, theme::TEXT)).within(rect.width());
    put(c.painter(), at, Align2::LEFT_CENTER, title);
    for words in lines {
        at.y += LINE;
        let line = Line::new(words, text(12.5, theme::third())).within(rect.width());
        put(c.painter(), at, Align2::LEFT_CENTER, line);
    }
}

fn draw_utility(c: &mut Canvas<'_>, report: &Report, with_map: bool) {
    /// Places named for each kind.
    const PLACES: usize = 4;
    let all = &report.utility;
    let landed = |thrown: &Thrown| {
        let places: Vec<String> = thrown
            .places
            .iter()
            .take(PLACES)
            .map(|at| format!("{} {}", place_words(&at.place, with_map), at.thrown))
            .collect();
        (!places.is_empty()).then(|| format!("落点：{}", places.join("，")))
    };
    let mut kind = |name: &str, thrown: &Thrown, mut lines: Vec<String>| {
        if thrown.thrown == 0 {
            fact_row(c, &format!("{name}，没有丢过"), &[]);
            return;
        }
        lines.extend(landed(thrown));
        fact_row(c, &format!("{name}，丢了 {} 颗", thrown.thrown), &lines);
    };
    kind("烟雾弹", &all.smokes, Vec::new());
    let flash = &all.flashes;
    let lines = vec![
        format!(
            "{} 颗闪到对手，共 {} 人次、{:.0} 秒",
            flash.useful, flash.opponents, flash.amount
        ),
        format!(
            "{} 名对手还被闪着就阵亡了，闪到队友 {} 人次",
            flash.killed_blind, flash.teammates
        ),
    ];
    kind("闪光弹", flash, lines);
    for (name, thrown) in [("手雷", &all.grenades), ("燃烧弹", &all.fires)] {
        let words = format!("{} 颗伤到对手，共 {:.0} 伤害", thrown.useful, thrown.amount);
        kind(name, thrown, vec![words]);
    }
}
