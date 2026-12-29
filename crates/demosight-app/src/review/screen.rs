//! The review screens of a match: where everything goes, and what surrounds the picture.

use super::data::{ReviewMatch, ReviewRound, RoundClock, TEAM_SIZE, ThrowKind, key_label};
use super::figure::Figure;
use super::map::throw_color;
use super::names::map_label;
use super::paint::{Backdrop, Canvas, Choice, Icon, arc, baseline_width, on_baseline, put, radius};
use super::places::Places;
use super::radar::floor_name;
use super::state::{ReplayView, Tab, View};
use super::theme::{self, Line, text, white};
use super::utility::result_words;
use crate::app::DemoSightApp;
use demosight_domain::Team;
use demosight_render3d::CameraMode;
use eframe::egui;
use egui::{Align2, Color32, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2, vec2};

const MARGIN: f32 = 16.0;
const TOP_BAR: f32 = 68.0;
/// Between the free area, the right column and the dock.
const GAP: f32 = 16.0;
const ABOVE_DOCK: f32 = 14.0;
/// Below this width names and numbers are set a little smaller.
const NARROW: f32 = 1500.0;
/// How long a kill stays in the feed, and how many of them.
const FEED_SECONDS: f64 = 5.0;
const FEED_ROWS: usize = 5;

/// Where the panels are, and what they leave free.
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub window: Rect,
    /// The part of the window no panel covers.
    pub area: Rect,
    /// The column on the right.
    pub side: Rect,
    pub dock: Rect,
    pub narrow: bool,
}

impl Layout {
    pub fn new(window: Rect, dock_height: f32) -> Self {
        let panel = (window.width() * 0.212).clamp(296.0, 392.0).round();
        let dock = Rect::from_min_max(
            pos2(
                window.left() + MARGIN,
                window.bottom() - MARGIN - dock_height,
            ),
            window.max - Vec2::splat(MARGIN),
        );
        let top = window.top() + TOP_BAR;
        let bottom = dock.top() - ABOVE_DOCK;
        let side = Rect::from_min_max(
            pos2(dock.right() - panel, top + 4.0),
            pos2(dock.right(), bottom),
        );
        Self {
            window,
            area: Rect::from_min_max(pos2(dock.left(), top), pos2(side.left() - GAP, bottom)),
            side,
            dock,
            narrow: window.width() < NARROW,
        }
    }

    /// The same window without its panels.
    pub fn bare(window: Rect) -> Self {
        Self {
            area: window,
            ..Self::new(window, 0.0)
        }
    }
}

/// What every part of the screen draws from in one frame.
pub struct Frame<'a> {
    pub game: &'a ReviewMatch,
    pub round: &'a ReviewRound,
    /// Place of `round` in the match.
    pub index: usize,
    pub tick: f64,
    /// Everyone who plays in this round, in key order.
    pub figures: &'a [Figure],
    pub selected: usize,
    pub layout: Layout,
    pub places: Option<&'a Places>,
}

impl Frame<'_> {
    pub fn name(&self, player: usize) -> &str {
        self.game
            .players
            .get(player)
            .map_or("", |p| p.name.as_str())
    }

    pub fn color(&self, player: usize) -> Color32 {
        theme::side_color(self.side(player))
    }

    pub fn side(&self, player: usize) -> Team {
        self.round.side_of(self.game, player)
    }

    /// The part of the map a player was in.
    pub fn place(&self, player: usize, tick: i32) -> Option<&'static str> {
        self.places?.of(&self.game.players[player].id, tick)
    }

    /// Where a throw came from and went to, and what it did.
    pub fn throw_words(&self, index: usize) -> String {
        let way = self.places.and_then(|places| places.throw_words(index));
        let result = result_words(self.game, &self.game.throws[index]);
        way.into_iter()
            .chain([result])
            .collect::<Vec<_>>()
            .join("，")
    }

    pub fn figure(&self, player: usize) -> Option<&Figure> {
        self.figures.iter().find(|figure| figure.player == player)
    }

    /// The number key of a player in this round, as it is printed on the keyboard.
    pub fn key(&self, player: usize) -> String {
        self.round
            .key_of(player)
            .map(|key| key_label(key).to_string())
            .unwrap_or_default()
    }

    pub fn now(&self) -> i32 {
        self.tick as i32
    }

    pub fn clock(&self, tick: i32) -> RoundClock {
        self.round.clock(tick, self.game.tick_rate)
    }

    fn alive(&self, team: usize) -> usize {
        self.figures
            .iter()
            .filter(|figure| figure.alive && self.game.players[figure.player].team == team)
            .count()
    }
}

/// What the window is showing.
enum Page {
    Library,
    Loading,
    Match,
}

/// About the room of the buttons that end a replay, go to the next one or save it.
const REPLAY_BUTTONS: f32 = 310.0;

impl DemoSightApp {
    /// Draw the whole window.
    pub fn draw_review(&mut self, ui: &mut egui::Ui) {
        self.fit_scale(ui.ctx());
        self.recolor_radar(ui.ctx());
        let window = ui.max_rect();
        let mut canvas = Canvas {
            ui,
            backdrop: Backdrop {
                image: None,
                window,
            },
        };
        let c = &mut canvas;
        c.painter().rect_filled(window, 0.0, theme::BACKGROUND);
        match self.page() {
            Page::Library if self.review.history.open => self.draw_history(c),
            Page::Library => self.draw_library(c),
            Page::Loading => self.draw_loading(c),
            Page::Match => self.draw_match(c),
        }
        self.draw_overlays(c);
    }

    /// A match is on screen, not the list of matches.
    pub fn on_match_page(&self) -> bool {
        matches!(self.page(), Page::Match)
    }

    fn page(&self) -> Page {
        if self.loading_demo || (self.demo.is_some() && self.building_review()) {
            Page::Loading
        } else if self.review.library || self.review.game.is_none() {
            Page::Library
        } else {
            Page::Match
        }
    }

    /// Large windows get a larger interface instead of a lot of empty space.
    fn fit_scale(&mut self, ctx: &egui::Context) {
        let window = ctx.content_rect().size() * ctx.zoom_factor();
        let scale = theme::scale_for(window);
        if (scale - ctx.zoom_factor()).abs() > 0.004 {
            ctx.set_zoom_factor(scale);
        }
    }

    fn dock_height(&self) -> f32 {
        match self.review.tab {
            Tab::Watch => 171.0,
            Tab::Utility => 117.0,
            Tab::Summary => 55.0,
        }
    }

    fn draw_match(&mut self, c: &mut Canvas<'_>) {
        let Some(game) = self.game() else {
            return;
        };
        let Some((index, round)) = self.round_on_screen(&game) else {
            return;
        };
        let figures = self.figures(&game, round);
        let places = self.review.places.clone();
        let window = c.backdrop.window;
        let layout = if self.review.panels {
            Layout::new(window, self.dock_height())
        } else {
            Layout::bare(window)
        };
        let f = Frame {
            game: &game,
            round,
            index,
            tick: self.clock.fractional_tick(),
            figures: &figures,
            selected: self.review.selected,
            layout,
            places: places.as_deref(),
        };
        self.draw_stage(c, &f);
        if !self.review.panels {
            self.draw_status_stack(c, &f);
            self.draw_show_button(c, window);
            return;
        }
        self.draw_header(c, &f);
        match self.review.tab {
            Tab::Watch => {
                self.draw_view_choices(c, &f);
                self.draw_feed(c, &f);
                self.draw_status_stack(c, &f);
                self.draw_names(c, &f);
                self.draw_replay_button(c, &f);
                self.draw_watch_side(c, &f);
            }
            Tab::Utility => {
                self.draw_throw_choices(c, &f);
                self.draw_utility_side(c, &f);
            }
            Tab::Summary => {
                self.draw_summary(c, &f);
                self.draw_summary_side(c, &f);
            }
        }
        self.draw_dock(c, &f);
    }

    fn draw_show_button(&mut self, c: &mut Canvas<'_>, window: Rect) {
        let label = Line::new("显示界面", text(13.0, theme::TEXT)).galley(c.painter());
        let width = label.size().x + 14.0 + 10.0 + 20.0 + 8.0;
        let rect = Rect::from_min_max(
            window.max - vec2(20.0 + width, 56.0),
            window.max - Vec2::splat(20.0),
        );
        c.glass(rect, 18.0);
        let response = c.press("show panels", rect, 18.0, Color32::TRANSPARENT, "显示界面");
        let at = pos2(rect.left() + 14.0, rect.center().y - label.size().y / 2.0);
        c.painter().galley(at, label, theme::TEXT);
        c.key("H", pos2(rect.right() - 8.0, rect.center().y));
        if response.clicked() {
            self.review.panels = true;
        }
    }

    // ---- the bar at the top ----

    fn draw_header(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let window = f.layout.window;
        let middle = window.top() + TOP_BAR / 2.0;
        let mut x = window.left() + MARGIN;
        if c.icon_button(Icon::Back, pos2(x + 17.0, middle), 34.0, "返回对局列表")
            .clicked()
        {
            self.clock.pause();
            self.keep_cover();
            self.open_library();
        }
        x += 40.0;
        let map = self
            .demo
            .as_ref()
            .map(|demo| map_label(&demo.map_name))
            .unwrap_or_default();
        let at = pos2(x, middle);
        let line = Line::new(&map, text(15.0, theme::TEXT).medium());
        x = put(c.painter(), at, Align2::LEFT_CENTER, line).right() + 24.0;
        for (tab, label) in [
            (Tab::Watch, "观看"),
            (Tab::Utility, "道具"),
            (Tab::Summary, "总结"),
        ] {
            let on = self.review.tab == tab;
            let (color, weight) = if on {
                (theme::TEXT, 500.0)
            } else {
                (theme::second(), 400.0)
            };
            let galley = Line::new(label, text(14.0, color).weight(weight)).galley(c.painter());
            let rect =
                Rect::from_min_size(pos2(x, middle - 20.0), vec2(galley.size().x + 24.0, 40.0));
            let response = c.touch((label, "tab"), rect, label);
            let tint = if response.hovered() {
                theme::TEXT
            } else {
                color
            };
            let at = rect.center() - galley.size() / 2.0;
            c.painter()
                .galley_with_override_text_color(at, galley, tint);
            if on {
                let line = Rect::from_min_max(
                    pos2(rect.left() + 12.0, rect.bottom() - 6.5),
                    pos2(rect.right() - 12.0, rect.bottom() - 5.0),
                );
                c.painter().rect_filled(line, radius(1.0), theme::TEXT);
            }
            if response.clicked() && !on {
                self.open_tab(tab);
            }
            x = rect.right() + 6.0;
        }
        if self.review.tab != Tab::Summary {
            self.draw_scoreboard(c, f);
        }
        let mut right = window.right() - MARGIN - 17.0;
        if c.icon_button(Icon::Sliders, pos2(right, middle), 34.0, "设置")
            .clicked()
        {
            self.review.settings = Some(self.review.settings.unwrap_or_default());
        }
        right -= 36.0;
        if c.icon_button(Icon::Keyboard, pos2(right, middle), 34.0, "按键")
            .clicked()
        {
            self.review.help = true;
        }
        right -= 36.0;
        let at = pos2(right, middle);
        if c.icon_button(Icon::Save, at, 34.0, "导出视频").clicked() {
            self.start_choosing_clip();
        }
        if let Some(done) = self.review.export.done() {
            let line = arc(at, 17.0, -0.25, done.clamp(0.02, 1.0) - 0.25);
            c.painter().line(line, Stroke::new(1.5, theme::TEXT));
            let rest = Stroke::new(1.5, white(0.14));
            c.painter().circle_stroke(at, 17.0, rest);
        }
        right -= 36.0;
        if c.icon_button(Icon::Frame, pos2(right, middle), 34.0, "只看画面（H）")
            .clicked()
        {
            self.review.panels = false;
        }
        right -= 36.0;
        let (icon, tip) = if self.fullscreen {
            (Icon::ExitFullscreen, "退出全屏（F11）")
        } else {
            (Icon::Fullscreen, "全屏（F11）")
        };
        if c.icon_button(icon, pos2(right, middle), 34.0, tip)
            .clicked()
        {
            self.toggle_fullscreen();
        }
    }

    /// Score, players left and the clock, above the middle of the free area.
    fn draw_scoreboard(&self, c: &Canvas<'_>, f: &Frame<'_>) {
        let painter = c.painter();
        let window = f.layout.window;
        let middle = window.top() + TOP_BAR / 2.0;
        let x = f.layout.area.center().x.max(window.left() + 500.0);
        let score = match f.index.checked_sub(1) {
            Some(last) => f.game.rounds[last].score,
            None => [0, 0],
        };
        let clock = f.clock(f.now());
        let color = if clock.bomb {
            theme::RED_TEXT
        } else {
            theme::TEXT
        };
        let time = Line::new(&clock.text, text(26.0, color).light().tracking(-0.03));
        put(painter, pos2(x, middle + 8.0), Align2::CENTER_BOTTOM, time);
        let round = format!("第 {} 回合", f.round.number);
        put(
            painter,
            pos2(x, middle + 7.0),
            Align2::CENTER_TOP,
            Line::new(&round, text(12.0, theme::second())),
        );
        const TO_SCORE: f32 = 58.0;
        const TO_TEAM: f32 = TO_SCORE + 52.0;
        for (team, way, anchor) in [
            (0, -1.0, Align2::RIGHT_CENTER),
            (1, 1.0, Align2::LEFT_CENTER),
        ] {
            let number = text(26.0, theme::TEXT).figures().tracking(-0.03);
            let at = pos2(x + way * TO_SCORE, middle);
            put(
                painter,
                at,
                anchor,
                Line::new(&score[team].to_string(), number),
            );
            let edge = x + way * TO_TEAM;
            let name = Line::new(&f.game.team_names[team], text(12.5, theme::second()));
            put(painter, pos2(edge, middle - 7.0), anchor, name);
            let alive = f.alive(team);
            let color = theme::side_color(f.round.sides[team]);
            for place in 0..f.round.team_sizes()[team].max(TEAM_SIZE) {
                // Both rows start next to the score.
                let near = edge + way * place as f32 * 14.0;
                let dash = Rect::from_two_pos(
                    pos2(near, middle + 7.0),
                    pos2(near + way * 11.0, middle + 9.5),
                );
                let ground = if place < alive { color } else { white(0.2) };
                painter.rect_filled(dash, radius(1.0), ground);
            }
        }
    }

    // ---- over the picture ----

    fn draw_view_choices(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let mut at = f.layout.area.min + vec2(0.0, 4.0);
        if let Some(replay) = &self.review.replay {
            let views = [
                (ReplayView::Both, "两人并排".to_string()),
                (
                    ReplayView::Killer,
                    format!("只看 {}", f.name(replay.killer)),
                ),
                (
                    ReplayView::Victim,
                    format!("只看 {}", f.name(replay.victim)),
                ),
            ];
            let items = views
                .iter()
                .map(|(view, label)| Choice::new(label, self.review.replay_view == *view))
                .collect::<Vec<_>>();
            if let (Some(pressed), _) = c.choices("replay view", at, &items) {
                self.review.replay_view = views[pressed].0;
                self.five_view_snapshots_tick = f64::NAN;
            }
            return;
        }
        let cameras = [
            (CameraMode::FirstPerson, "第一人称"),
            (CameraMode::Follow, "跟随"),
            (CameraMode::Free, "自由"),
        ];
        let items = cameras.map(|(mode, label)| Choice::new(label, self.camera_mode == mode));
        let (pressed, width) = c.choices("camera", at, &items);
        if let Some(pressed) = pressed {
            self.set_camera_mode(cameras[pressed].0);
            if cameras[pressed].0 == CameraMode::Free {
                self.show_view(View::One);
            }
        }
        at.x += width + 8.0;
        let views = [
            (View::One, "单画面"),
            (View::Map, "大地图"),
            (View::Five, "五画面"),
        ];
        let items = views.map(|(view, label)| Choice::new(label, self.review.view == view));
        let (pressed, width) = c.choices("view", at, &items);
        if let Some(pressed) = pressed {
            self.show_view(views[pressed].0);
        }
        at.x += width + 8.0;
        let xray = Choice::new("透视", self.render_settings.xray_enabled);
        let (pressed, width) = c.choices("xray", at, &[xray]);
        if pressed.is_some() {
            self.render_settings.xray_enabled = !self.render_settings.xray_enabled;
            self.invalidate_scene_cache();
            self.save_render_preferences();
        }
        at.x += width + 8.0;
        let pov_keys = Choice::new("按键", self.show_input_panel);
        let (pressed, width) = c.choices("pov_keys", at, &[pov_keys]);
        if pressed.is_some() {
            self.show_input_panel = !self.show_input_panel;
        }
        at.x += width + 8.0;
        if self.review.view == View::Map {
            self.draw_floor_choices(c, f, at);
        }
        at.x += 6.0;
        if self.camera_mode == CameraMode::Free && self.review.view != View::Map {
            let words = "拖动转向，滚轮移动";
            let width = width_of(c, words, text(13.0, theme::TEXT)) + 24.0;
            c.glass(
                Rect::from_min_size(at - vec2(6.0, 0.0), vec2(width, 34.0)),
                11.0,
            );
            hint(c, pos2(at.x + 6.0, at.y + 17.0), words);
        }
    }

    /// Which floor the map shows, where rooms lie above each other. Returns the room it takes.
    fn draw_floor_choices(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>, at: Pos2) -> f32 {
        let count = self.radar_floors().len();
        if count < 2 {
            return 0.0;
        }
        let shown = self.floor_shown(f);
        let items: Vec<Choice> = (0..count)
            .map(|floor| Choice::new(floor_name(floor, count), floor == shown))
            .collect();
        let (pressed, width) = c.choices("floor", at, &items);
        if pressed.is_some() {
            self.review.floor = pressed;
        }
        width + 8.0
    }

    fn draw_throw_choices(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let mut at = f.layout.area.min + vec2(0.0, 4.0);
        let kinds = ThrowKind::SHOWN;
        let items: Vec<Choice> = kinds
            .iter()
            .zip(self.review.kinds)
            .map(|(kind, on)| Choice::new(kind.short(), on).dot(throw_color(*kind)))
            .collect();
        let (pressed, width) = c.choices("kinds", at, &items);
        if let Some(pressed) = pressed {
            self.review.kinds[pressed] = !self.review.kinds[pressed];
            self.review.throw = None;
        }
        at.x += width + 8.0;
        let here = self.review.throws_of_round;
        let items = [
            Choice::new(format!("第 {} 回合", f.round.number), here),
            Choice::new("整场", !here),
        ];
        let (pressed, width) = c.choices("throws when", at, &items);
        if let Some(pressed) = pressed {
            self.review.throws_of_round = pressed == 0;
            self.review.throw = None;
        }
        at.x += width + 8.0;
        let everyone = self.review.throws_of_all;
        let items = [
            Choice::new("全部选手", everyone),
            Choice::new(format!("只看 {}", f.name(f.selected)), !everyone),
        ];
        let (pressed, width) = c.choices("throws of", at, &items);
        if let Some(pressed) = pressed {
            self.review.throws_of_all = pressed == 0;
            self.review.throw = None;
        }
        at.x += width + 8.0;
        at.x += self.draw_floor_choices(c, f, at) + 6.0;
        if at.x + 150.0 < f.layout.area.right() {
            hint(c, pos2(at.x, at.y + 17.0), "点地图上的落点看结果");
        }
    }

    /// Unified top-center status stack (defuse progress -> first-person flash countdown)
    /// so spectator indicators never overlap each other or the crosshair.
    fn draw_status_stack(&self, c: &Canvas<'_>, f: &Frame<'_>) {
        let mut top_y = f.layout.area.top() + 8.0;
        let center_x = f.layout.area.center().x;

        // 1. Active C4 defusal progress bar (5s with kit / 10s without kit + green/red verdict).
        if let Some(defuse) = self.active_defuse_state(f.game, f.round, f.figures, f.tick) {
            let width = 324.0;
            let height = 50.0;
            let rect =
                Rect::from_min_size(pos2(center_x - width / 2.0, top_y), vec2(width, height));
            c.glass(rect, 12.0);
            let painter = c.painter();
            let accent = if defuse.can_finish {
                Color32::from_rgb(76, 214, 152)
            } else {
                Color32::from_rgb(240, 88, 82)
            };
            let kit = if defuse.has_kit {
                "钳子 5s"
            } else {
                "无钳 10s"
            };
            let name = f.name(defuse.player);
            let left_words = format!("拆包中 · {name}（{kit}）");
            let right_words = format!(
                "剩 {:.1}s · {}",
                defuse.remaining_seconds,
                if defuse.can_finish {
                    "来得及"
                } else {
                    "时间不够"
                }
            );
            put(
                painter,
                pos2(rect.left() + 14.0, rect.top() + 17.0),
                Align2::LEFT_CENTER,
                Line::new(&left_words, text(12.5, theme::TEXT).medium()).within(width - 135.0),
            );
            put(
                painter,
                pos2(rect.right() - 14.0, rect.top() + 17.0),
                Align2::RIGHT_CENTER,
                Line::new(&right_words, text(12.5, accent).medium()),
            );
            let track = Rect::from_min_max(
                pos2(rect.left() + 14.0, rect.bottom() - 15.0),
                pos2(rect.right() - 14.0, rect.bottom() - 9.0),
            );
            painter.rect_filled(track, radius(3.0), white(0.14));
            let fill = Rect::from_min_size(
                track.min,
                vec2((track.width() * defuse.progress).max(2.0), track.height()),
            );
            painter.rect_filled(fill, radius(3.0), accent);
            top_y = rect.bottom() + 6.0;
        }

        // 2. First-person flashbang remaining duration pill.
        if self.camera_mode == CameraMode::FirstPerson
            && f.figure(f.selected).is_some_and(|fig| fig.alive)
            && let Some(blind) = f.game.blind_state_at(f.selected, f.tick)
            && blind.remaining > 0.05
        {
            let width = 236.0;
            let height = 38.0;
            let rect =
                Rect::from_min_size(pos2(center_x - width / 2.0, top_y), vec2(width, height));
            c.glass(rect, 11.0);
            let painter = c.painter();
            let pct = self.hud_settings.flash_opacity_pct;
            let label = format!(
                "被闪 · 剩 {:.1}s / {:.1}s（{}%）",
                blind.remaining, blind.total, pct
            );
            put(
                painter,
                pos2(rect.center().x, rect.top() + 13.5),
                Align2::CENTER_CENTER,
                Line::new(&label, text(12.0, theme::TEXT).medium()),
            );
            let track = Rect::from_min_max(
                pos2(rect.left() + 14.0, rect.bottom() - 11.0),
                pos2(rect.right() - 14.0, rect.bottom() - 6.0),
            );
            painter.rect_filled(track, radius(2.5), white(0.14));
            let part = if blind.total > 0.0 {
                (blind.remaining / blind.total).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let fill = Rect::from_min_size(
                track.min,
                vec2((track.width() * part).max(2.0), track.height()),
            );
            painter.rect_filled(fill, radius(2.5), Color32::from_rgb(245, 244, 238));
        }
    }

    /// The kills of the last few seconds.
    fn draw_feed(&self, c: &Canvas<'_>, f: &Frame<'_>) {
        if !self.hud_settings.kill_feed_enabled {
            return;
        }
        let painter = c.painter();
        let since = f.tick - FEED_SECONDS * f64::from(f.game.tick_rate);
        let recent: Vec<_> = f
            .round
            .kills
            .iter()
            .filter(|kill| f64::from(kill.tick) <= f.tick && f64::from(kill.tick) > since)
            .collect();
        let mut top = f.layout.area.top() + 4.0;
        for kill in recent.iter().skip(recent.len().saturating_sub(FEED_ROWS)) {
            let name = |player: usize| text(13.0, f.color(player)).medium();
            let weapon = if kill.headshot {
                format!("{} 爆头", kill.weapon)
            } else {
                kill.weapon.clone()
            };
            let killer = kill.attacker.map_or("", |player| f.name(player));
            let line = Line::new(killer, name(kill.attacker.unwrap_or(kill.victim)))
                .gap(if killer.is_empty() { 0.0 } else { 9.0 })
                .then(&weapon, text(13.0, theme::second()))
                .gap(9.0)
                .then(f.name(kill.victim), name(kill.victim));
            let galley = line.galley(painter);
            let right = f.layout.area.right();
            let rect = Rect::from_min_max(
                pos2(right - galley.size().x - 24.0, top),
                pos2(right, top + 28.0),
            );
            let own = kill.attacker == Some(f.selected) || kill.victim == f.selected;
            let ring = if own {
                white(0.42)
            } else {
                Color32::TRANSPARENT
            };
            painter.rect(
                rect,
                radius(9.0),
                Color32::from_rgba_unmultiplied(13, 13, 15, 168),
                Stroke::new(1.0, ring),
                StrokeKind::Inside,
            );
            let at = pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
            painter.galley(at, galley, theme::TEXT);
            top = rect.bottom() + 5.0;
        }
    }

    /// Who the picture belongs to, and how they are doing.
    fn draw_names(&self, c: &Canvas<'_>, f: &Frame<'_>) {
        let area = f.layout.area;
        if self.review.view == View::Map && self.review.replay.is_none() {
            return;
        }
        let Some(replay) = &self.review.replay else {
            if self.camera_mode == CameraMode::Free {
                return;
            }
            let figure = f.figure(f.selected);
            let state = match figure {
                Some(figure) if figure.scoped => Some("开镜"),
                Some(figure) if figure.alive => None,
                _ => Some("阵亡"),
            };
            let place = f.place(f.selected, f.now());
            let remark = place
                .into_iter()
                .chain(state)
                .collect::<Vec<_>>()
                .join("，");
            self.draw_name(
                c,
                f,
                area.left_bottom() + vec2(4.0, -2.0),
                f.selected,
                &remark,
            );
            return;
        };
        if self.review.replay_view != ReplayView::Both {
            let watched = self.review.watched();
            let remark = if watched == replay.killer {
                "击杀"
            } else {
                "阵亡"
            };
            self.draw_name(c, f, area.left_bottom() + vec2(4.0, -2.0), watched, remark);
            return;
        }
        let mut left = area.left_bottom() + vec2(4.0, -2.0);
        let start = area.center().x + 24.0;
        // In a small window the names lie above the buttons in the corner.
        let name = width_of(c, f.name(replay.killer), text(24.0, theme::TEXT)) + 64.0;
        if start + name > area.right() - REPLAY_BUTTONS {
            left.y -= 44.0;
        }
        let right = pos2(start, left.y);
        for (at, player, remark) in [
            (left, replay.victim, "阵亡"),
            (right, replay.killer, "击杀"),
        ] {
            let bottom = at - vec2(0.0, 5.0);
            name_line(c, f, bottom, player, remark, 24.0);
        }
    }

    fn draw_name(&self, c: &Canvas<'_>, f: &Frame<'_>, at: Pos2, player: usize, remark: &str) {
        let figure = f
            .figure(player)
            .filter(|figure| figure.alive && self.hud_settings.bottom_enabled);
        let Some(figure) = figure else {
            name_line(c, f, at - vec2(0.0, 6.0), player, remark, 32.0);
            return;
        };
        name_line(c, f, at - vec2(0.0, 45.0), player, remark, 32.0);
        let painter = c.painter();
        let number = |color| text(26.0, color).light().tracking(-0.03);
        let unit = text(12.5, theme::second());
        let armour = if figure.has_helmet {
            "甲和头盔"
        } else {
            "甲"
        };
        let clip = figure.clip.map(|clip| clip.to_string()).unwrap_or_default();
        let before_weapon = if clip.is_empty() { 22.0 } else { 8.0 };
        let base = at - vec2(0.0, 6.0);
        let mut x = on_baseline(
            painter,
            base,
            &[
                (
                    0.0,
                    &figure.health.to_string(),
                    number(theme::health_color(figure.health)),
                ),
                (6.0, "血", unit),
                (22.0, &figure.armor.to_string(), number(theme::TEXT)),
                (6.0, armour, unit),
                (22.0, &clip, number(theme::TEXT)),
                (before_weapon, &figure.weapon, text(14.0, theme::TEXT)),
            ],
        );
        x += 22.0;
        let carried = figure.grenades.iter().map(|(kind, count)| {
            let words = if *count > 1 {
                format!("{} ×{count}", kind.short())
            } else {
                kind.short().to_string()
            };
            (throw_color(*kind), words)
        });
        let bomb = figure.has_bomb.then(|| (theme::RED, "C4".to_string()));
        for (color, words) in carried.chain(bomb) {
            painter.circle_filled(base + vec2(x - base.x + 3.5, -4.5), 3.5, color);
            let label = [(0.0, words.as_str(), text(13.0, theme::second()))];
            x = on_baseline(painter, pos2(x + 13.0, base.y), &label) + 12.0;
        }
    }

    /// Start a replay of the selected player's death, or move between their deaths.
    fn draw_replay_button(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let corner = f.layout.area.max;
        if let Some(replay) = &self.review.replay {
            let deaths = f.game.deaths_of(replay.victim);
            let place = deaths.iter().position(|at| *at == replay.at).unwrap_or(0);
            let count = format!("第 {} / {} 次", place + 1, deaths.len());
            let leave = Rect::from_min_max(corner - vec2(96.0, 38.0), corner);
            if c.main_button(leave, "退出回放").clicked() {
                self.leave_replay();
            }
            let galley = Line::new(&count, text(13.0, theme::second())).galley(c.painter());
            let width = galley.size().x + 8.0 + 64.0 + 6.0;
            let group = Rect::from_min_size(
                pos2(leave.left() - 8.0 - width, leave.top()),
                vec2(width, 38.0),
            );
            c.glass(group, 19.0);
            let middle = group.center().y;
            let at = pos2(group.center().x, middle) - galley.size() / 2.0;
            c.painter().galley(at, galley, theme::TEXT);
            let back = pos2(group.left() + 19.0, middle);
            if c.icon_button(Icon::Back, back, 32.0, "上一次阵亡")
                .clicked()
            {
                self.step_replay(false);
            }
            let on = pos2(group.right() - 19.0, middle);
            if c.icon_button(Icon::Forward, on, 32.0, "下一次阵亡")
                .clicked()
            {
                self.step_replay(true);
            }
            let save = pos2(group.left() - 8.0 - 19.0, middle);
            c.glass(Rect::from_center_size(save, Vec2::splat(38.0)), 19.0);
            if c.icon_button(Icon::Save, save, 32.0, "把这次阵亡导出成视频")
                .clicked()
            {
                self.start_choosing_clip();
            }
            return;
        }
        let Some(death) = self.death_on_screen(f.game) else {
            return;
        };
        let label = format!("回放 {} 的阵亡", f.name(f.selected));
        let galley = Line::new(&label, text(13.5, theme::TEXT)).galley(c.painter());
        let width = 14.0 + 16.0 + 10.0 + galley.size().x + 10.0 + 20.0 + 9.0;
        let rect = Rect::from_min_max(corner - vec2(width, 38.0), corner);
        c.glass(rect, 19.0);
        let response = c.press("replay", rect, 19.0, Color32::TRANSPARENT, &label);
        let middle = rect.center().y;
        Icon::Replay.paint(
            c.painter(),
            pos2(rect.left() + 22.0, middle),
            16.0,
            theme::RED_TEXT,
        );
        let at = pos2(rect.left() + 40.0, middle - galley.size().y / 2.0);
        c.painter().galley(at, galley, theme::TEXT);
        c.key("R", pos2(rect.right() - 9.0, middle));
        if response.clicked() {
            self.start_replay(death);
        }
    }
}

/// Key, name and a remark on one baseline.
fn name_line(c: &Canvas<'_>, f: &Frame<'_>, at: Pos2, player: usize, remark: &str, size: f32) {
    on_baseline(
        c.painter(),
        at,
        &[
            (0.0, &f.key(player), text(15.0, f.color(player)).medium()),
            (
                12.0,
                f.name(player),
                text(size, theme::TEXT).medium().tracking(-0.025),
            ),
            (12.0, remark, text(14.0, theme::second())),
        ],
    );
}

/// A few quiet words over the picture.
pub fn hint(c: &Canvas<'_>, left: Pos2, words: &str) {
    let line = Line::new(words, text(13.0, theme::second()));
    put(c.painter(), left, Align2::LEFT_CENTER, line);
}

/// Width of a line that [`on_baseline`] would draw, for placing something after it.
pub fn width_of(c: &Canvas<'_>, words: &str, kind: theme::Type) -> f32 {
    baseline_width(c.painter(), &[(0.0, words, kind)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panels_leave_most_of_the_window_free() {
        for size in [[1200.0, 700.0], [1600.0, 900.0], [1969.0, 1107.0]] {
            let window = Rect::from_min_size(Pos2::ZERO, size.into());
            let layout = Layout::new(window, 171.0);
            assert!(window.contains_rect(layout.dock));
            assert!(window.contains_rect(layout.side));
            assert!(!layout.area.intersects(layout.side));
            assert!(!layout.area.intersects(layout.dock));
            assert!(layout.area.width() > window.width() * 0.6, "{size:?}");
        }
    }

    #[test]
    fn without_panels_the_picture_has_the_whole_window() {
        let window = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 900.0));
        assert_eq!(Layout::bare(window).area, window);
    }
}
