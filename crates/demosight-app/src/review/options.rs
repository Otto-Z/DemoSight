//! The settings sheet: what the program could already do, sorted by what one looks for.

use super::overlays::{open_sheet, sheet_title};
use super::paint::{Canvas, put, radius};
use super::state::SettingsPage;
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use crate::render_settings::PreviewTextureSize;
use demosight_assets::Cs2Install;
use demosight_playback::{RebindResult, ShortcutAction};
use eframe::egui;
use egui::{Align2, Color32, Rect, Sense, Stroke, pos2, vec2};
use std::path::Path;

const ROW: f32 = 58.0;
const WIDTH: f32 = 600.0;
const PAGES: f32 = 142.0;
/// Frame rates one can choose instead of following the display.
const FRAME_LIMITS: [u32; 6] = [60, 120, 144, 165, 240, 360];
const BACKGROUND_FPS: [u32; 4] = [5, 15, 30, 60];
const SMALL_VIEW_FPS: [u32; 3] = [30, 60, 0];
const MEMORY_MIB: [u64; 4] = [1024, 2048, 4096, 8192];

/// The next of a few values, starting over at the end.
fn next<T: Copy + PartialEq>(values: &[T], now: T) -> T {
    let at = values.iter().position(|value| *value == now);
    values[at.map_or(0, |at| (at + 1) % values.len())]
}

impl Canvas<'_> {
    /// Ground, title and explanation of one setting.
    fn setting(&mut self, title: &str, about: &str) -> Rect {
        let rect = self.row(ROW);
        let line = Stroke::new(1.0, white(0.07));
        self.painter().hline(rect.x_range(), rect.top() + 0.5, line);
        let middle = rect.center().y;
        let room = rect.width() - 90.0;
        let raised = if about.is_empty() { 0.0 } else { 10.0 };
        let name = Line::new(title, text(14.0, theme::TEXT)).within(room);
        let at = pos2(rect.left(), middle - raised);
        put(self.painter(), at, Align2::LEFT_CENTER, name);
        let words = Line::new(about, text(12.5, theme::third())).within(room);
        let at = pos2(rect.left(), middle + 10.0);
        put(self.painter(), at, Align2::LEFT_CENTER, words);
        rect
    }

    /// A setting that is on or off. Returns whether it was changed.
    fn switch(&mut self, value: &mut bool, title: &str, about: &str) -> bool {
        let rect = self.setting(title, about);
        let response = self.touch((title, "switch"), rect, title);
        if response.clicked() {
            *value = !*value;
        }
        let on = self
            .ui
            .ctx()
            .animate_bool_with_time(response.id.with("on"), *value, 0.16);
        let track = Rect::from_min_size(
            pos2(rect.right() - 38.0, rect.center().y - 11.0),
            vec2(38.0, 22.0),
        );
        let mix = |from: Color32, to: Color32| from.lerp_to_gamma(to, on);
        let ground = mix(white(0.16), theme::TEXT);
        self.painter().rect_filled(track, radius(11.0), ground);
        let knob = pos2(track.left() + 11.0 + 16.0 * on, track.center().y);
        let color = mix(theme::TEXT, theme::ON_WHITE);
        self.painter().circle_filled(knob, 9.0, color);
        response.clicked()
    }

    /// A setting whose value is written out. Returns whether it was pressed.
    fn value(&mut self, value: &str, title: &str, about: &str) -> bool {
        let rect = self.setting(title, about);
        let response = self.touch((title, "value"), rect, title);
        let color = theme::ink(0.74 + 0.26 * self.over(&response));
        let line = Line::new(value, text(13.5, color));
        let at = pos2(rect.right(), rect.center().y);
        put(self.painter(), at, Align2::RIGHT_CENTER, line);
        response.clicked()
    }

    /// A setting from nothing to everything. Returns whether it was changed.
    fn amount(&mut self, value: &mut f32, title: &str) -> bool {
        const LENGTH: f32 = 150.0;
        let rect = self.setting(title, "");
        let middle = rect.center().y;
        let track = Rect::from_min_size(
            pos2(rect.right() - 52.0 - LENGTH, middle - 1.5),
            vec2(LENGTH, 3.0),
        );
        let name = self.id((title, "amount"));
        let reach = track.expand2(vec2(9.0, 14.0));
        let response = self.ui.interact(reach, name, Sense::click_and_drag());
        let held = response.is_pointer_button_down_on() || response.dragged();
        let before = *value;
        if let Some(pointer) = response.interact_pointer_pos().filter(|_| held) {
            *value = ((pointer.x - track.left()) / LENGTH).clamp(0.0, 1.0);
        }
        let end = track.left() + LENGTH * value.clamp(0.0, 1.0);
        let painter = self.painter();
        painter.rect_filled(track, radius(1.5), white(0.16));
        let done = Rect::from_min_max(track.min, pos2(end, track.bottom()));
        painter.rect_filled(done, radius(1.5), theme::TEXT);
        painter.circle_filled(pos2(end, middle), 7.0, theme::TEXT);
        let percent = format!("{:.0}%", *value * 100.0);
        let line = Line::new(&percent, text(13.5, theme::second()));
        put(
            painter,
            pos2(rect.right(), middle),
            Align2::RIGHT_CENTER,
            line,
        );
        (*value - before).abs() > f32::EPSILON
    }

    fn remark(&mut self, words: &str, color: Color32) {
        let width = self.ui.available_width();
        let galley = Line::new(words, text(12.5, color))
            .wrapped(width, 19.0)
            .galley(self.painter());
        let rect = self.row(galley.size().y + 20.0);
        let at = rect.min + vec2(0.0, 12.0);
        self.painter().galley(at, galley, theme::TEXT);
    }
}

impl DemoSightApp {
    pub fn draw_options(&mut self, c: &mut Canvas<'_>) {
        let Some(page) = self.review.settings else {
            return;
        };
        let window = c.backdrop.window.shrink(16.0);
        let sheet = Rect::from_min_max(pos2(window.right() - WIDTH, window.top()), window.max);
        let mut close = open_sheet(c, sheet);
        let title = Rect::from_min_max(sheet.min + vec2(26.0, 20.0), sheet.max - vec2(20.0, 0.0));
        close |= sheet_title(c, title, "设置");
        let mut top = sheet.top() + 68.0;
        for (choice, label) in SettingsPage::ALL {
            let on = choice == page;
            let rect = Rect::from_min_size(pos2(sheet.left() + 14.0, top), vec2(114.0, 36.0));
            let ground = if on {
                white(0.12)
            } else {
                Color32::TRANSPARENT
            };
            if c.press((label, "page"), rect, 10.0, ground, label)
                .clicked()
            {
                self.review.settings = Some(choice);
                self.shortcut_capture = None;
            }
            let color = if on { theme::TEXT } else { theme::second() };
            let line = Line::new(label, text(13.5, color));
            let at = pos2(rect.left() + 12.0, rect.center().y);
            put(c.painter(), at, Align2::LEFT_CENTER, line);
            top += 38.0;
        }
        let list = Rect::from_min_max(
            pos2(sheet.left() + PAGES + 8.0, sheet.top() + 68.0),
            sheet.max - vec2(26.0, 20.0),
        );
        c.scroll(page_name(page), list, |c| match page {
            SettingsPage::Picture => self.picture_options(c),
            SettingsPage::Overlay => self.overlay_options(c),
            SettingsPage::Sound => self.sound_options(c),
            SettingsPage::Folders => self.folder_options(c),
            SettingsPage::Performance => self.performance_options(c),
            SettingsPage::Keys => self.key_options(c),
        });
        if close {
            self.close_options();
        }
    }

    /// Close the sheet and keep what was changed on it.
    pub fn close_options(&mut self) {
        self.review.settings = None;
        self.shortcut_capture = None;
        self.save_a2_settings();
        self.save_b1_settings();
        self.save_audio_settings();
        self.save_program_settings();
    }

    fn save_program_settings(&mut self) {
        if let Err(error) = demosight_platform::save_settings(&self.settings) {
            self.review.say(format!("设置没有存下来：{error}"));
        }
    }

    fn picture_options(&mut self, c: &mut Canvas<'_>) {
        let render = &mut self.render_settings;
        let mut effects = c.switch(&mut render.xray_enabled, "透视", "隔墙显示选手位置");
        if render.xray_enabled {
            effects |= c.switch(&mut render.xray_only_enemies, "透视只看对手", "");
        }
        let edges = c.switch(&mut render.msaa_4x, "抗锯齿", "让边缘更平滑");
        let lightmap = c.switch(
            &mut render.use_map_lightmap,
            "地图光照",
            "使用地图自带的光照贴图",
        );
        effects |= c.switch(&mut render.show_smoke_soft, "柔和的烟雾", "");
        effects |= c.switch(&mut render.show_fire, "火焰", "");
        effects |= c.switch(&mut render.show_tracers, "弹道", "");
        effects |= c.switch(&mut render.show_impacts, "弹孔", "");
        effects |= c.switch(&mut render.show_grenade_trails, "道具飞行路线", "");
        effects |= c.switch(&mut render.show_spray_paths, "压枪轨迹", "第一人称里不画");
        let detail = match render.preview_texture_size {
            PreviewTextureSize::P512 => "标准",
            PreviewTextureSize::P1024 => "高",
        };
        if c.value(detail, "贴图清晰度", "下次载入地图时生效") {
            let sizes = [PreviewTextureSize::P512, PreviewTextureSize::P1024];
            render.preview_texture_size = next(&sizes, render.preview_texture_size);
            effects = true;
        }
        if edges || lightmap {
            self.apply_render_settings_to_renderer();
        }
        if effects || edges || lightmap {
            self.invalidate_scene_cache();
            self.save_render_preferences();
        }
        let camera = &mut self.camera_settings;
        let mut moved = c.switch(&mut camera.apply_recoil, "开枪时镜头晃动", "");
        moved |= c.switch(
            &mut camera.stretch_4_3,
            "4:3 拉伸",
            "和用 4:3 打游戏时一样宽",
        );
        if moved {
            self.save_camera_preferences();
        }
    }

    fn overlay_options(&mut self, c: &mut Canvas<'_>) {
        let hud = &mut self.hud_settings;
        let mut changed = c.switch(&mut hud.crosshair_enabled, "准星", "显示选手自己设置的准星");
        changed |= c.switch(
            &mut hud.sniper_move_blur,
            "开镜移动模糊",
            "狙击镜随移动速度柔和虚化",
        );
        changed |= c.switch(
            &mut hud.kill_feed_enabled,
            "击杀信息",
            "显示最近 5 秒的击杀",
        );
        changed |= c.switch(&mut hud.bottom_enabled, "血量、护甲和武器", "");
        let mut flash_level = hud.flash_opacity();
        if c.amount(&mut flash_level, "闪光遮罩浓度") {
            hud.flash_opacity_pct = (flash_level.clamp(0.0, 1.0) * 100.0).round() as u8;
            changed = true;
        }
        if changed {
            self.save_hud_settings();
        }
        let about = "在画面上显示 WASD、跳、蹲和开火";
        c.switch(&mut self.show_input_panel, "选手按键", about);
    }

    fn sound_options(&mut self, c: &mut Canvas<'_>) {
        let status = self.audio.status();
        let about = if status.available {
            "枪声、脚步和道具，来自你电脑上的 CS2"
        } else {
            "没有找到可用的声音输出"
        };
        if c.switch(&mut self.settings.audio_enabled, "声音", about) {
            self.save_program_settings();
        }
        if c.amount(&mut self.settings.audio_volume, "总音量") {
            // Written to disk when the sheet closes; the sound follows at once.
            c.ui.ctx().request_repaint();
        }
        let volumes = &mut self.audio_settings.group_volumes;
        let mut changed = false;
        for (value, title) in [
            (&mut volumes.gunshots, "枪声"),
            (&mut volumes.footsteps, "脚步"),
            (&mut volumes.items, "道具"),
            (&mut volumes.voice, "队内语音"),
        ] {
            changed |= c.amount(value, title);
        }
        if changed {
            // Saved when the settings sheet closes; audio follows immediately.
            c.ui.ctx().request_repaint();
        }
        if !self.audio_runtime.voice_available {
            if self.demo.is_some() {
                c.remark("这场 demo 里没有语音。", theme::third());
            }
            return;
        }
        let Some(game) = self.game() else {
            return;
        };
        for player in &game.players {
            let key = player.id.display_key();
            let mut heard = !self.audio_settings.is_player_muted(&key);
            let label = format!("听 {} 说话", player.name);
            if c.switch(&mut heard, &label, "") {
                self.toggle_player_mute(&key, !heard);
            }
        }
    }

    fn folder_options(&mut self, c: &mut Canvas<'_>) {
        let about = "选里面任意一个 demo，就加入整个文件夹";
        if c.value("添加", "demo 文件夹", about) {
            self.pick_folder();
        }
        let mut dropped = None;
        for (index, folder) in self.b1_settings.custom_demo_folders.iter().enumerate() {
            if c.value("移除", folder, "") {
                dropped = Some(index);
            }
        }
        if let Some(index) = dropped {
            self.b1_settings.custom_demo_folders.remove(index);
            self.save_b1_settings();
            self.start_library_scan();
        }
        let about = "只存在你的电脑上，不改动 demo 文件";
        c.value("本机", "笔记", about);
        let found = match &self.install {
            Some(install) => install.root.display().to_string(),
            None => "没有找到。请在下面填 CS2 的文件夹，然后按回车".to_string(),
        };
        c.setting("CS2 的位置", &found);
        self.game_folder_field(c);
        let about = "地图和模型下次打开时会重新读取，需要多等一会";
        if c.value("清空", "已经整理好的地图和模型", about) {
            match self.cache.clear() {
                Ok(_) => self.review.say("已清空"),
                Err(error) => self.review.say(format!("没有清空：{error}")),
            }
        }
        let about = "只含版本、显卡、地图和画面设置，不含路径和个人信息";
        if c.value("复制", "反馈诊断信息", about) {
            let info = self
                .wgpu_state
                .as_ref()
                .map(|state| state.adapter.get_info());
            let map = self.demo.as_ref().map(|demo| demo.map_name.as_str());
            let text = diagnostic_summary(
                env!("CARGO_PKG_VERSION"),
                info.as_ref().map(|i| i.name.as_str()),
                info.as_ref().map(|i| format!("{:?}", i.backend)),
                info.as_ref().map(|i| i.driver.as_str()),
                map,
                &self.render_settings,
                self.camera_settings.stretch_4_3,
            );
            match demosight_platform::copy_text(&text) {
                Ok(()) => self.review.say("诊断信息已复制"),
                Err(error) => self.review.say(format!("没有复制：{error}")),
            }
        }
        let about = "反馈问题时可附上里面的日志";
        if c.value("打开", "日志文件夹", about) {
            let dir = demosight_logging::logs_dir();
            if let Err(error) = std::fs::create_dir_all(&dir)
                .and_then(|()| demosight_platform::dialogs::open_folder(&dir))
            {
                self.review.say(format!("文件夹没能打开：{error}"));
            }
        }
    }

    /// Where CS2 is, for computers where it was not found.
    fn game_folder_field(&mut self, c: &mut Canvas<'_>) {
        let rect = c.row(44.0);
        let field = Rect::from_min_size(rect.min, vec2(rect.width(), 34.0));
        c.painter().rect_filled(field, radius(9.0), white(0.07));
        let mut path = self.settings.cs2_install_path.clone().unwrap_or_default();
        let kind = text(13.0, theme::TEXT);
        let edit = egui::TextEdit::singleline(&mut path)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .font(kind.font())
            .hint_text(r"例如 D:\Steam\steamapps\common\Counter-Strike Global Offensive");
        let response = c.ui.put(field.shrink2(vec2(10.0, 0.0)), edit);
        if response.changed() {
            self.settings.cs2_install_path = (!path.is_empty()).then_some(path);
        }
        let entered = c.ui.input(|input| input.key_pressed(egui::Key::Enter));
        if !(response.lost_focus() && entered) {
            return;
        }
        let trimmed = self
            .settings
            .cs2_install_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.settings.cs2_install_path = trimmed;
        let Some(path) = &self.settings.cs2_install_path else {
            return;
        };
        match Cs2Install::validate(Path::new(path)) {
            Ok(install) => {
                self.install = Some(install);
                self.save_program_settings();
                self.review.say("找到了。重新打开 demo 就能看到地图");
            }
            Err(error) => self.review.say(format!("这里没有 CS2：{error}")),
        }
    }

    fn performance_options(&mut self, c: &mut Canvas<'_>) {
        c.switch(&mut self.show_perf_panel, "显示帧率和耗时", "");
        let limit = &mut self.frame_limit;
        let shown = match limit.foreground_fps_limit {
            Some(fps) if !limit.follow_display_refresh => format!("{fps} 帧"),
            _ => "跟随显示器".to_string(),
        };
        if c.value(&shown, "最高帧率", "") {
            let now = limit
                .foreground_fps_limit
                .filter(|_| !limit.follow_display_refresh);
            let choices: Vec<Option<u32>> = std::iter::once(None)
                .chain(FRAME_LIMITS.map(Some))
                .collect();
            let chosen = next(&choices, now);
            limit.follow_display_refresh = chosen.is_none();
            limit.foreground_fps_limit = chosen;
            self.save_a2_settings();
        }
        let render = &mut self.render_settings;
        let mut changed = false;
        let shown = match render.small_view_fps {
            0 => "不限".to_string(),
            fps => format!("{fps} 帧"),
        };
        if c.value(&shown, "五画面里的小画面", "帧率") {
            render.small_view_fps = next(&SMALL_VIEW_FPS, render.small_view_fps);
            changed = true;
        }
        changed |= c.switch(
            &mut render.small_view_half_resolution,
            "小画面用一半清晰度",
            "显卡吃力时打开",
        );
        changed |= c.switch(&mut render.small_view_effects_reduced, "小画面减少特效", "");
        if changed {
            self.apply_render_settings_to_renderer();
            self.save_render_preferences();
        }
        let mut program = false;
        let shown = format!("{} 帧", self.settings.unfocused_fps);
        if c.value(&shown, "窗口在后台时", "") {
            let fps = next(&BACKGROUND_FPS, self.settings.unfocused_fps);
            self.settings.unfocused_fps = fps;
            program = true;
        }
        let pause = &mut self.settings.paused_when_minimized;
        program |= c.switch(pause, "最小化时暂停", "");
        let shown = format!("{:.0} GB", self.settings.memory_budget_mib as f32 / 1024.0);
        if c.value(&shown, "内存上限", "") {
            let budget = next(&MEMORY_MIB, self.settings.memory_budget_mib);
            self.settings.memory_budget_mib = budget;
            program = true;
        }
        if program {
            self.save_program_settings();
        }
        if c.value("切换", "副屏模式", "练习时把播放器放在第二块屏幕") {
            self.toggle_side_screen_mode();
        }
        let mut global = self.b1_settings.global_hotkeys_enabled;
        let about = "打 CS2 时也能暂停和跳转回放";
        if c.switch(&mut global, "全局热键", about) {
            self.set_hotkeys_enabled(global);
        }
    }

    fn key_options(&mut self, c: &mut Canvas<'_>) {
        if let Some(action) = self.shortcut_capture
            && let Some(captured) = crate::shortcuts::capture_key_event(c.ui.ctx())
        {
            self.shortcut_capture = None;
            // Esc comes back as `None` and only stops waiting for a key; any other key is bound.
            if let Some(binding) = captured {
                self.rebind(action, binding);
            }
        }
        c.remark("点一行，再按新的键。按 Esc 不改。", theme::third());
        for action in ShortcutAction::ALL {
            let waiting = self.shortcut_capture == Some(action);
            let binding = self.shortcut_map.binding(action);
            let key = binding.map_or("未设置".to_string(), |binding| binding.display());
            // A fixed key is taken before the changeable map, so a changeable action bound to
            // the same key never runs. Say so instead of showing a key that does nothing.
            let shadowed = binding.and_then(crate::review::state::ReviewKey::fixed_key_for);
            let shown = if waiting {
                "请按键".to_string()
            } else if shadowed.is_some() {
                format!("{key}（固定键占用，不生效）")
            } else {
                key.clone()
            };
            if c.value(&shown, action.label(), "") {
                self.shortcut_capture = (!waiting).then_some(action);
            }
        }
        if c.value("恢复", "全部恢复默认", "") {
            self.shortcut_map.reset_to_defaults();
            self.a2_settings.shortcuts = self.shortcut_map.clone();
            self.save_a2_settings();
        }
    }

    fn rebind(&mut self, action: ShortcutAction, binding: demosight_playback::ShortcutBinding) {
        let key = binding.display();
        if let Some(fixed) = crate::review::state::ReviewKey::fixed_key_for(&binding) {
            self.review.say(format!(
                "{key} 是固定按键（{}），不能改给它",
                fixed.key_label()
            ));
            return;
        }
        match self.shortcut_map.rebind(action, binding) {
            RebindResult::Applied | RebindResult::Unchanged => {
                self.a2_settings.shortcuts = self.shortcut_map.clone();
                self.save_a2_settings();
            }
            RebindResult::Conflict(other) => {
                let owner = other.label();
                self.review.say(format!("{key} 已经用来“{owner}”，没有改"));
            }
            RebindResult::UnknownKey => self.review.say("这个键不能用"),
        }
    }
}

fn page_name(page: SettingsPage) -> &'static str {
    SettingsPage::ALL
        .into_iter()
        .find(|(which, _)| *which == page)
        .map_or("", |(_, label)| label)
}

/// Builds a sanitized plain-text summary suitable for bug reports. Never includes local file
/// paths, usernames, SteamIDs, player names, or demo file names.
pub fn diagnostic_summary(
    version: &str,
    gpu_name: Option<&str>,
    backend: Option<String>,
    driver: Option<&str>,
    map_name: Option<&str>,
    render: &crate::render_settings::RenderSettings,
    stretch_4_3: bool,
) -> String {
    let clean = |value: &str| {
        value
            .replace(['\\', '/', ':'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let on_off = |value: bool| if value { "开" } else { "关" };
    let texture = match render.preview_texture_size {
        PreviewTextureSize::P512 => "标准",
        PreviewTextureSize::P1024 => "高",
    };
    format!(
        "DemoSight v{version}\n系统：{}-{}\n显卡：{}\n图形后端：{}\n驱动：{}\n地图：{}\n画面设置：地图光照={} 抗锯齿={} 贴图={} 拉伸4比3={} 透视={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        gpu_name
            .map(clean)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "未知".to_string()),
        backend
            .as_deref()
            .map(clean)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "未知".to_string()),
        driver
            .map(clean)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "未知".to_string()),
        map_name
            .map(clean)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "无".to_string()),
        on_off(render.use_map_lightmap),
        on_off(render.msaa_4x),
        texture,
        on_off(stretch_4_3),
        on_off(render.xray_enabled),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_moves_on_and_starts_over() {
        assert_eq!(next(&BACKGROUND_FPS, 15), 30);
        assert_eq!(next(&BACKGROUND_FPS, 60), 5);
        assert_eq!(next(&BACKGROUND_FPS, 17), 5, "a value set elsewhere");
    }

    #[test]
    fn diagnostic_summary_contains_basics_and_strips_paths() {
        let render = crate::render_settings::RenderSettings::default();
        let text = diagnostic_summary(
            "0.1.0",
            Some("NVIDIA GeForce RTX 5060 Ti"),
            Some("Vulkan".to_string()),
            Some("572.00"),
            Some("de_mirage"),
            &render,
            false,
        );
        assert!(text.contains("DemoSight v0.1.0"));
        assert!(text.contains(std::env::consts::OS));
        assert!(text.contains("RTX 5060 Ti"));
        assert!(text.contains("Vulkan"));
        assert!(text.contains("de_mirage"));
        assert!(text.contains("地图光照="));
        assert!(text.contains("抗锯齿="));
        assert!(text.contains("贴图="));
        assert!(text.contains("拉伸4比3=关"));
        assert!(text.contains("透视="));
        assert!(!text.contains('\\'));
        assert!(!text.contains('/'));
        assert!(!text.contains(':'));
    }
}
