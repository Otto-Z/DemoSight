//! The table of the match. Every number opens the moments behind it.

use super::data::{BuyKind, Metric, PlayerStats, ReviewMatch, StatMoment};
use super::names::map_label;
use super::paint::{Canvas, Choice, on_baseline, put, radius};
use super::panel::{ROUND, remark};
use super::places::spaced;
use super::screen::Frame;
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use eframe::egui;
use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, pos2, vec2};

const EXPLANATION: &str = "点任何一个数字，右边会列出对应的时刻，再点就跳过去看。参与率是有击杀、助攻、存活或被补枪的回合占比。补枪是队友阵亡后 5 秒内击杀对手。残局是只剩一个人时，赢的次数和总次数。闪到对手和闪到队友都只算闪住 1 秒以上的，后面是总秒数；闪到队友不算自己。";

/// What a cell of the table says: the number, and something smaller after it.
fn cell_words(stats: &PlayerStats, metric: Metric) -> (String, String) {
    let value = stats.value(metric);
    let after = match metric {
        Metric::TakingPart => "%".to_string(),
        Metric::Clutches => format!(" / {}", stats.clutches),
        Metric::Flashed if value > 0 => format!(" {:.0}秒", stats.flash_seconds),
        Metric::FlashedTeammates if value > 0 => {
            format!(" {:.0}秒", stats.flash_teammate_seconds)
        }
        _ => String::new(),
    };
    (value.to_string(), after)
}

/// Whether a cell says that nothing of its kind happened.
fn is_empty(stats: &PlayerStats, metric: Metric) -> bool {
    match metric {
        Metric::Clutches => stats.clutches == 0,
        _ => stats.value(metric) == 0,
    }
}

/// What the list beside the table says it is about: the column's own count, and for flashes
/// how many throws it took to get there.
fn side_words(metric: Metric, stats: &PlayerStats, throws: usize) -> String {
    match metric {
        Metric::Flashed | Metric::FlashedTeammates => {
            let (hits, seconds) = if metric == Metric::Flashed {
                (stats.flashed, stats.flash_seconds)
            } else {
                (stats.flashed_teammates, stats.flash_teammate_seconds)
            };
            if hits == 0 {
                format!("{} 0 人次", metric.label())
            } else {
                format!(
                    "{} {hits} 人次 · {:.0} 秒，{throws} 颗闪光弹",
                    metric.label(),
                    seconds
                )
            }
        }
        Metric::UtilityDamage => format!("{} {throws} 颗道具", metric.label()),
        _ => format!("{} {throws} 次", metric.label()),
    }
}

/// Format the match or single-round summary table as neat, shareable plain text.
pub fn summary_text(game: &ReviewMatch, map: &str, only: Option<usize>) -> String {
    let shown = match only {
        Some(index) => game.rounds.get(index),
        None => game.rounds.last(),
    };
    let [ours, theirs] = shown.map_or([0, 0], |round| round.score);
    let scope = match only {
        Some(index) => {
            let number = game
                .rounds
                .get(index)
                .map_or(index as i32 + 1, |round| round.number);
            format!("第 {number} 回合")
        }
        None => "整场".to_string(),
    };
    let mut lines = vec![format!("{} {ours}:{theirs}（{scope}）", map_label(map))];
    let stats = game.stats(only);
    let score = [ours, theirs];
    for team in 0..2 {
        lines.push(String::new());
        lines.push(format!("{}（{}）", game.team_names[team], score[team]));
        for (player, st) in stats.iter().enumerate() {
            if game.players[player].team != team {
                continue;
            }
            lines.push(format!(
                "{}  {}/{}/{}  ADR {}  KAST {}%  首杀/首死 {}/{}  补枪/被补 {}/{}  残局 {}/{}  闪敌 {}({:.0}秒)  闪友 {}({:.0}秒)",
                game.players[player].name,
                st.kills,
                st.deaths,
                st.assists,
                st.damage_per_round,
                st.taking_part_percent,
                st.opening_kills,
                st.opening_deaths,
                st.trades,
                st.traded,
                st.clutches_won,
                st.clutches,
                st.flashed,
                st.flash_seconds,
                st.flashed_teammates,
                st.flash_teammate_seconds,
            ));
        }
    }
    lines.join("\n")
}

impl DemoSightApp {
    fn summary_round(&self, f: &Frame<'_>) -> Option<usize> {
        self.review.summary_of_round.then_some(f.index)
    }

    fn copy_summary(&mut self, game: &ReviewMatch, only: Option<usize>) {
        let map = self
            .demo
            .as_ref()
            .map(|demo| demo.map_name.as_str())
            .unwrap_or(self.notes.map_name.as_str());
        let text = summary_text(game, map, only);
        match demosight_platform::copy_text(&text) {
            Ok(()) => self.review.say("战绩已复制"),
            Err(error) => self.review.say(format!("战绩没有复制：{error}")),
        }
    }

    pub fn draw_summary(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let area = f.layout.area;
        let place = Rect::from_min_max(area.min + vec2(16.0, 6.0), area.max - vec2(12.0, 0.0));
        let stats = f.game.stats(self.summary_round(f));
        // Everything but the ten rows is about this high, plus the line of both teams' buys.
        const REST: f32 = 322.0;
        let row_height = ((place.height() - REST) / 10.0).clamp(29.0, 50.0).floor();
        c.scroll("summary", place, |c| {
            self.draw_result(c, f);
            self.draw_equipment(c, f);
            self.draw_table(c, f, &stats, row_height);
            let width = c.ui.available_width();
            let words = Line::new(EXPLANATION, text(12.5, theme::third()))
                .wrapped((width - 20.0).min(860.0), 19.0)
                .galley(c.painter());
            let rect = c.row(words.size().y + 32.0);
            let at = rect.min + vec2(10.0, 20.0);
            c.painter().galley(at, words, theme::TEXT);
        });
    }

    /// The score, large, and whether the table is about the match or one round.
    fn draw_result(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let of_round = self.review.summary_of_round;
        let last = f.game.rounds.last().unwrap_or(f.round);
        let shown = if of_round { f.round } else { last };
        let [ours, theirs] = shown.score;
        let names = &f.game.team_names;
        let (title, below) = if of_round {
            let result = match shown.winner {
                Some(winner) => format!("{}赢下这回合", names[winner]),
                None => "没有结果".to_string(),
            };
            (format!("第 {} 回合", shown.number), result)
        } else {
            let first = f.game.rounds.first().unwrap_or(f.round);
            let seconds = ((last.off - first.live) as f32 / f.game.tick_rate) as i32;
            let length = format!(
                "{} 回合，{}:{:02}",
                f.game.rounds.len(),
                seconds / 60,
                seconds % 60
            );
            match ours.cmp(&theirs) {
                std::cmp::Ordering::Equal => ("平局".to_string(), length),
                order => {
                    let winner = usize::from(order.is_lt());
                    let other = &names[1 - winner];
                    (
                        format!("{}赢", names[winner]),
                        format!("对 {other}，{length}"),
                    )
                }
            }
        };
        let size = if f.layout.narrow { 64.0 } else { 84.0 };
        let rect = c.row(size + 32.0);
        let number = |color| text(size, color).light().figures().tracking(-0.05);
        let base = pos2(rect.left(), rect.top() + 6.0 + size * 0.86);
        let end = on_baseline(
            c.painter(),
            base,
            &[
                (0.0, &ours.to_string(), number(theme::TEXT)),
                (size * 0.14, ":", number(theme::third())),
                (size * 0.14, &theirs.to_string(), number(theme::second())),
            ],
        );
        let middle = base.y - size * 0.36;
        let left = end + 24.0;
        let line = Line::new(&title, text(16.0, theme::TEXT).medium());
        put(
            c.painter(),
            pos2(left, middle - 12.0),
            Align2::LEFT_CENTER,
            line,
        );
        let line = Line::new(&below, text(13.0, theme::second()));
        put(
            c.painter(),
            pos2(left, middle + 12.0),
            Align2::LEFT_CENTER,
            line,
        );

        let items = [
            Choice::new("整场", !of_round),
            Choice::new(format!("第 {} 回合", f.round.number), of_round),
        ];
        let width: f32 = 6.0
            + items
                .iter()
                .map(|item| super::screen::width_of(c, &item.label, text(13.0, theme::TEXT)) + 22.0)
                .sum::<f32>();
        let at = pos2(rect.right() - width - 4.0, middle - 17.0);
        let copy_label = "复制战绩";
        let copy_width = super::screen::width_of(c, copy_label, text(13.5, theme::second())) + 28.0;
        let copy_rect = Rect::from_min_size(
            pos2(at.x - 12.0 - copy_width, middle - 17.0),
            vec2(copy_width, 34.0),
        );
        if c.quiet_button(copy_rect, copy_label).clicked() {
            let only = self.summary_round(f);
            self.copy_summary(f.game, only);
        }
        if let (Some(pressed), _) = c.choices("scope", at, &items) {
            self.review.summary_of_round = pressed == 1;
            self.review.cell = None;
        }
    }

    /// Both teams' equipment at the end of the buy time of the round shown, in small type.
    /// The colour of each name is the side colour the page already uses.
    fn draw_equipment(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let round = &f.game.rounds[f.index.min(f.game.rounds.len().saturating_sub(1))];
        let row = c.row(26.0);
        let middle = row.center().y - 1.0;
        let mut x = row.left() + 10.0;
        for team in 0..2 {
            let color = theme::side_color(round.sides[team]);
            let dash = Rect::from_min_size(pos2(x, middle - 1.0), vec2(14.0, 2.0));
            c.painter().rect_filled(dash, radius(1.0), color);
            let words = format!(
                "{} {} {}",
                f.game.team_names[team],
                BuyKind::of(round.equipment[team], round.pistol).label(),
                thousands(round.equipment[team])
            );
            let galley = Line::new(&words, text(12.5, theme::second())).galley(c.painter());
            let width = galley.size().x;
            c.painter().galley(
                pos2(dash.right() + 8.0, middle - galley.size().y / 2.0),
                galley,
                theme::second(),
            );
            x = dash.right() + 8.0 + width + 28.0;
        }
    }

    fn draw_table(
        &mut self,
        c: &mut Canvas<'_>,
        f: &Frame<'_>,
        stats: &[PlayerStats],
        row_height: f32,
    ) {
        let width = c.ui.available_width() - 6.0;
        let columns = Metric::ALL.len() as f32;
        let cell = (width / (columns + 1.5)).max(48.0);
        let name_width = (width - columns * cell).max(136.0);
        let cell = (width - name_width) / columns;
        let heads = c.row(26.0);
        let head_size = if f.layout.narrow { 11.5 } else { 12.0 };
        for (index, metric) in Metric::ALL.iter().enumerate() {
            let right = heads.left() + name_width + (index + 1) as f32 * cell - 10.0;
            let line = Line::new(metric.label(), text(head_size, theme::third()));
            put(
                c.painter(),
                pos2(right, heads.center().y - 2.0),
                Align2::RIGHT_CENTER,
                line,
            );
        }
        let best = Metric::ALL.map(|metric| {
            let highest = stats.iter().map(|stats| stats.value(metric)).max();
            highest.filter(|value| metric.more_is_better() && *value > 0)
        });
        for team in 0..2 {
            let head = c.row(42.0);
            let middle = head.bottom() - 17.0;
            let color = theme::side_color(f.round.sides[team]);
            let dash = Rect::from_min_size(pos2(head.left() + 10.0, middle - 1.0), vec2(14.0, 2.0));
            c.painter().rect_filled(dash, radius(1.0), color);
            let line = Line::new(&f.game.team_names[team], text(13.0, theme::second()));
            put(
                c.painter(),
                pos2(dash.right() + 10.0, middle),
                Align2::LEFT_CENTER,
                line,
            );
            for (player, stats) in stats.iter().enumerate() {
                if f.game.players[player].team != team {
                    continue;
                }
                let row = c.row(row_height);
                let row = Rect::from_min_size(row.min, vec2(width, row_height));
                let own = player == f.selected;
                if own {
                    c.painter().rect_filled(row, radius(10.0), white(0.08));
                } else {
                    let line = Stroke::new(1.0, white(0.065));
                    c.painter().hline(row.x_range(), row.top() + 0.5, line);
                }
                let place = Rect::from_min_size(row.min, vec2(name_width, row_height));
                let name = f.name(player);
                let first = CornerRadius {
                    nw: 10,
                    sw: 10,
                    ne: 0,
                    se: 0,
                };
                let response = c.touch(("name", player), place, name);
                let over = white(0.075 * c.over(&response));
                c.painter().rect_filled(place, first, over);
                let line =
                    Line::new(name, text(14.0, theme::TEXT).medium()).within(name_width - 20.0);
                let at = pos2(place.left() + 10.0, place.center().y);
                put(c.painter(), at, Align2::LEFT_CENTER, line);
                if response.clicked() {
                    self.choose_player(player);
                }
                for (index, metric) in Metric::ALL.into_iter().enumerate() {
                    let left = row.left() + name_width + index as f32 * cell;
                    let place = Rect::from_min_size(pos2(left, row.top()), vec2(cell, row_height));
                    let chosen = self.review.cell == Some((player, metric));
                    let top = best[index] == Some(stats.value(metric));
                    if number_cell(c, place, (player, index), stats, metric, chosen, top) {
                        self.review.cell = Some((player, metric));
                        self.review.selected = player;
                    }
                }
            }
        }
    }

    /// The moments behind the chosen number.
    pub fn draw_summary_side(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let side = f.layout.side;
        c.glass(side, ROUND);
        c.ui.interact(side, c.id("side"), Sense::click_and_drag());
        let (player, metric) = self
            .review
            .cell
            .unwrap_or((f.selected, Metric::OpeningKills));
        let listed = metric.listed();
        let moments = f.game.moments_of(player, metric, self.summary_round(f));
        let stats = f
            .game
            .stats(self.summary_round(f))
            .get(player)
            .cloned()
            .unwrap_or_default();
        let words = side_words(listed, &stats, moments.len());
        let left = side.left() + 16.0;
        let name =
            Line::new(f.name(player), text(17.0, theme::TEXT).medium()).within(side.width() - 32.0);
        put(
            c.painter(),
            pos2(left, side.top() + 31.0),
            Align2::LEFT_CENTER,
            name,
        );
        let line = Line::new(&words, text(13.0, theme::second()));
        put(
            c.painter(),
            pos2(left, side.top() + 54.0),
            Align2::LEFT_CENTER,
            line,
        );
        let list = Rect::from_min_max(
            pos2(side.left() + 8.0, side.top() + 74.0),
            side.max - vec2(8.0, 10.0),
        );
        if moments.is_empty() {
            remark(c, list, "没有这样的时刻。");
            return;
        }
        let mut chosen = None;
        c.scroll("stat moments", list, |c| {
            for (index, moment) in moments.iter().enumerate() {
                let Some((round, tick, words)) = moment_words(f, player, metric, *moment) else {
                    continue;
                };
                let width = c.ui.available_width();
                let words = Line::new(&words, text(13.5, theme::TEXT))
                    .wrapped(width - 112.0, 19.0)
                    .galley(c.painter());
                let rect = c.row(words.size().y + 18.0);
                let name = ("stat", index);
                let response = c.press(name, rect, 10.0, Color32::TRANSPARENT, words.text());
                let round = &f.game.rounds[round];
                let when = format!(
                    "回合 {} {}",
                    round.number,
                    round.clock(tick, f.game.tick_rate).text
                );
                let line = Line::new(&when, text(12.5, theme::third()));
                let first = rect.top() + 18.5;
                put(
                    c.painter(),
                    pos2(rect.left() + 8.0, first),
                    Align2::LEFT_CENTER,
                    line,
                );
                let at = pos2(rect.left() + 104.0, rect.top() + 9.0);
                c.painter().galley(at, words, theme::TEXT);
                if response.clicked() {
                    chosen = Some(*moment);
                }
            }
        });
        if let Some(moment) = chosen {
            self.go_to_stat(player, moment);
        }
    }
}

/// One number of the table. Returns whether it was pressed.
fn number_cell(
    c: &mut Canvas<'_>,
    place: Rect,
    (player, index): (usize, usize),
    stats: &PlayerStats,
    metric: Metric,
    chosen: bool,
    top: bool,
) -> bool {
    let (words, after) = cell_words(stats, metric);
    let label = format!("{} {words}{after}", metric.label());
    let response = c.touch(("cell", player, index), place, &label);
    let over = c.over(&response);
    let ground = if chosen {
        theme::TEXT
    } else {
        white(0.075 * over)
    };
    c.painter().rect_filled(place, radius(10.0), ground);
    let (color, small) = if chosen {
        (theme::ON_WHITE, Color32::from_rgb(58, 58, 62))
    } else if top {
        (Color32::WHITE, theme::third())
    } else if is_empty(stats, metric) {
        (theme::third(), theme::third())
    } else {
        (theme::ink(0.74 + 0.26 * over), theme::third())
    };
    let weight = if top { 600.0 } else { 400.0 };
    let line = Line::new(&words, text(15.0, color).weight(weight)).then(&after, text(12.0, small));
    let at = pos2(place.right() - 10.0, place.center().y);
    put(c.painter(), at, Align2::RIGHT_CENTER, line);
    response.clicked()
}

/// Round, tick and description of a moment behind a number.
fn moment_words(
    f: &Frame<'_>,
    player: usize,
    metric: Metric,
    moment: StatMoment,
) -> Option<(usize, i32, String)> {
    match moment {
        StatMoment::Kill(at) => {
            let kill = f.game.kill(at)?;
            let weapon = &kill.weapon;
            let place = f.place(kill.victim, kill.tick).map(spaced);
            let words = if kill.victim == player {
                let place = place.map(|place| format!("在{place}")).unwrap_or_default();
                match kill.attacker.filter(|killer| *killer != player) {
                    Some(killer) => format!("{place}被 {} 击杀（{weapon}）", f.name(killer)),
                    None => format!("{place}阵亡（{weapon}）"),
                }
            } else {
                let how = if metric == Metric::Assists {
                    "助攻击杀"
                } else {
                    "击杀"
                };
                let place = place
                    .map(|place| format!("，对手在{place}"))
                    .unwrap_or_default();
                format!("{how} {}（{weapon}）{place}", f.name(kill.victim))
            };
            Some((at.round, kill.tick, words))
        }
        StatMoment::Clutch(round) => {
            let clutch = f.game.rounds.get(round)?.clutch_of(player)?;
            let end = if clutch.won { "打赢" } else { "没打赢" };
            let words = format!("1 打 {}，{end}", clutch.opponents);
            Some((round, clutch.tick, words))
        }
        StatMoment::Throw(index) => {
            let throw = f.game.throws.get(index)?;
            let words = format!("{} · {}", throw.kind.label(), f.throw_words(index));
            Some((throw.round, throw.start, words))
        }
    }
}
/// An equipment value with thousands separated by commas, as the task shows it: 24,300.
fn thousands(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equipment_values_are_written_with_commas_every_three_digits() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(24300), "24,300");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn teammate_flashes_show_their_count_and_seconds_only_when_present() {
        let mut stats = PlayerStats::default();
        assert_eq!(
            cell_words(&stats, Metric::FlashedTeammates),
            ("0".into(), String::new())
        );
        stats.flashed_teammates = 3;
        stats.flash_teammate_seconds = 6.4;
        assert_eq!(
            cell_words(&stats, Metric::FlashedTeammates),
            ("3".into(), " 6秒".into())
        );
        stats.flashed = 2;
        stats.flash_seconds = 4.2;
        assert_eq!(
            cell_words(&stats, Metric::Flashed),
            ("2".into(), " 4秒".into())
        );
    }

    #[test]
    fn the_side_header_counts_the_same_flashes_as_the_cell() {
        let mut stats = PlayerStats::default();
        assert_eq!(
            side_words(Metric::FlashedTeammates, &stats, 0),
            "闪到队友 0 人次"
        );
        // One flash can blind two teammates, so the header counts hits, not rows.
        stats.flashed_teammates = 2;
        stats.flash_teammate_seconds = 7.6;
        assert_eq!(
            side_words(Metric::FlashedTeammates, &stats, 1),
            "闪到队友 2 人次 · 8 秒，1 颗闪光弹"
        );
        stats.flashed = 3;
        stats.flash_seconds = 5.4;
        assert_eq!(
            side_words(Metric::Flashed, &stats, 2),
            "闪到对手 3 人次 · 5 秒，2 颗闪光弹"
        );
        // Other columns keep their old wording.
        assert_eq!(side_words(Metric::Kills, &stats, 3), "击杀 3 次");
        assert_eq!(
            side_words(Metric::UtilityDamage, &stats, 2),
            "道具伤害 2 颗道具"
        );
    }

    fn sample_game() -> ReviewMatch {
        use super::super::data::{
            Blinded, Clutch, Kill, LINEUP, ReviewPlayer, ReviewRound, TEAM_SIZE, Throw, ThrowHit,
            ThrowKind,
        };
        use demosight_domain::{PlayerId, Team, WorldPoint};

        let players: Vec<ReviewPlayer> = (0..LINEUP)
            .map(|i| ReviewPlayer {
                id: PlayerId::canonical(Some(1000 + i as u64), None),
                name: format!("选手{}", i + 1),
                team: i / TEAM_SIZE,
            })
            .collect();
        let mut r1_damage = vec![0; LINEUP];
        r1_damage[0] = 120;
        r1_damage[5] = 80;
        let r1 = ReviewRound {
            number: 1,
            opened: 1000,
            start: 1640,
            live: 2000,
            end: 6000,
            seconds: 115.0,
            off: 6400,
            sides: [Team::Terrorist, Team::CounterTerrorist],
            winner: Some(0),
            score: [1, 0],
            lineup: std::array::from_fn(Some),
            kills: vec![Kill {
                tick: 2500,
                attacker: Some(0),
                victim: 5,
                assister: Some(1),
                weapon: "AK-47".into(),
                headshot: true,
                tags: Vec::new(),
                opening: true,
                trade: false,
                traded: false,
                metres: Some(12.0),
                damage_back: 0,
                victim_blind: false,
                by_opponent: true,
            }],
            bombs: Vec::new(),
            clutches: vec![Clutch {
                tick: 2600,
                player: 0,
                opponents: 1,
                won: true,
            }],
            damage: r1_damage,
            utility_damage: vec![0; LINEUP],
            equipment: [4000, 4000],
            pistol: true,
        };
        let mut r2_damage = vec![0; LINEUP];
        r2_damage[0] = 60;
        r2_damage[5] = 100;
        let r2 = ReviewRound {
            number: 2,
            opened: 7000,
            start: 7640,
            live: 8000,
            end: 12000,
            seconds: 115.0,
            off: 12400,
            sides: [Team::Terrorist, Team::CounterTerrorist],
            winner: Some(1),
            score: [1, 1],
            lineup: std::array::from_fn(Some),
            kills: vec![
                Kill {
                    tick: 8500,
                    attacker: Some(5),
                    victim: 0,
                    assister: None,
                    weapon: "USP-S".into(),
                    headshot: true,
                    tags: Vec::new(),
                    opening: true,
                    trade: false,
                    traded: true,
                    metres: Some(10.0),
                    damage_back: 0,
                    victim_blind: false,
                    by_opponent: true,
                },
                Kill {
                    tick: 8600,
                    attacker: Some(1),
                    victim: 5,
                    assister: None,
                    weapon: "Glock-18".into(),
                    headshot: false,
                    tags: Vec::new(),
                    opening: false,
                    trade: true,
                    traded: false,
                    metres: Some(5.0),
                    damage_back: 0,
                    victim_blind: false,
                    by_opponent: true,
                },
            ],
            bombs: Vec::new(),
            clutches: Vec::new(),
            damage: r2_damage,
            utility_damage: vec![0; LINEUP],
            equipment: [10000, 8000],
            pistol: false,
        };
        ReviewMatch {
            tick_rate: 64.0,
            team_names: ["甲队".into(), "乙队".into()],
            players,
            rounds: vec![r1, r2],
            throws: vec![Throw {
                kind: ThrowKind::Flash,
                player: Some(0),
                round: 0,
                start: 2100,
                land: 2300,
                end: 2300,
                path: Vec::new(),
                at: WorldPoint::new(100.0, 100.0, 0.0),
                flames: Vec::new(),
                hits: vec![
                    ThrowHit {
                        player: 5,
                        amount: 2.4,
                    },
                    ThrowHit {
                        player: 1,
                        amount: 1.8,
                    },
                ],
            }],
            blinds: vec![
                Blinded {
                    tick: 2300,
                    player: 5,
                    by: Some(0),
                    seconds: 2.4,
                },
                Blinded {
                    tick: 2300,
                    player: 1,
                    by: Some(0),
                    seconds: 1.8,
                },
            ],
        }
    }

    #[test]
    fn summary_text_formats_full_match() {
        let game = sample_game();
        let out = summary_text(&game, "de_mirage", None);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "Mirage 1:1（整场）");
        assert!(lines.contains(&"甲队（1）"));
        assert!(lines.contains(&"乙队（1）"));
        assert!(
            out.contains(
                "选手1  1/1/0  ADR 90  KAST 100%  首杀/首死 1/1  补枪/被补 0/1  残局 1/1  闪敌 1(2秒)  闪友 1(2秒)"
            ),
            "unexpected full match summary:\n{out}"
        );
        assert!(
            out.contains(
                "选手2  1/0/1  ADR 0  KAST 100%  首杀/首死 0/0  补枪/被补 1/0  残局 0/0  闪敌 0(0秒)  闪友 0(0秒)"
            ),
            "unexpected teammate line:\n{out}"
        );
    }

    #[test]
    fn summary_text_formats_single_round() {
        let game = sample_game();
        let out = summary_text(&game, "de_mirage", Some(0));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "Mirage 1:0（第 1 回合）");
        assert!(
            out.contains(
                "选手1  1/0/0  ADR 120  KAST 100%  首杀/首死 1/0  补枪/被补 0/0  残局 1/1  闪敌 1(2秒)  闪友 1(2秒)"
            ),
            "unexpected round 1 summary:\n{out}"
        );
        assert!(
            out.contains(
                "选手6  0/1/0  ADR 80  KAST 0%  首杀/首死 0/1  补枪/被补 0/0  残局 0/0  闪敌 0(0秒)  闪友 0(0秒)"
            ),
            "unexpected opponent line:\n{out}"
        );
    }
}
