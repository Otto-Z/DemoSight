//! Global hotkeys, A-B loop, notes/bookmarks, window modes, and foreground policy.

use super::*;

impl DemoSightApp {
    pub fn poll_global_hotkeys(&mut self) {
        let actions = self.global_hotkeys.poll();
        for action in actions {
            self.handle_global_hotkey_action(action);
        }
    }

    pub fn handle_global_hotkey_action(
        &mut self,
        action: demosight_platform::hotkeys::GlobalHotkeyAction,
    ) {
        use demosight_platform::hotkeys::GlobalHotkeyAction as A;
        match action {
            A::PlayPause => self.clock.toggle(),
            A::SeekBack5s => self.seek_relative_seconds(-5.0),
            A::SeekForward5s => self.seek_relative_seconds(5.0),
            A::SpeedUp => self.clock.step_speed(1),
            A::SpeedDown => self.clock.step_speed(-1),
            A::CopyPosition => {
                let _ = self.copy_position_command();
            }
            A::ToggleAbLoop => {
                self.toggle_ab_loop();
            }
        }
    }

    /// Select the exact TickStore state at the current fractional clock tick and format it.
    pub fn current_position_command(
        &self,
    ) -> Result<String, crate::position_command::PositionCommandError> {
        let demo = self
            .demo
            .as_ref()
            .ok_or(crate::position_command::PositionCommandError::PositionUnavailable)?;
        let player = self
            .selected_player
            .as_ref()
            .ok_or(crate::position_command::PositionCommandError::PositionUnavailable)?;
        let players = demo
            .doc
            .tick_store()
            .players_at_fractional(self.clock.fractional_tick());
        let state = players
            .iter()
            .find(|state| &state.id == player)
            .ok_or(crate::position_command::PositionCommandError::PositionUnavailable)?;
        crate::position_command::format_position_command(
            state,
            crate::position_command::PositionCommandOptions {
                z_basis: self.b1_settings.position_z_basis,
                apply_recoil: self.camera_settings.apply_recoil,
            },
        )
    }

    pub fn copy_position_command(&mut self) -> Result<(), String> {
        match self.current_position_command() {
            Ok(command) => {
                demosight_platform::copy_text(&command).inspect_err(|error| {
                    self.b1_hotkey_diag = Some(error.clone());
                })?;
                self.status = format!("已复制站位命令：{command}");
                Ok(())
            }
            Err(error) => {
                self.status = format!("无法复制站位命令：{error}");
                Err(error.to_string())
            }
        }
    }

    pub fn copy_practice_config(&mut self) {
        let text = crate::practice_config::practice_server_config();
        match demosight_platform::copy_text(&text) {
            Ok(()) => self.status = "已复制练习服务器配置文本（未写 CS2 目录）".into(),
            Err(error) => {
                self.status = format!("复制练习配置失败：{error}");
                self.b1_hotkey_diag = Some(error);
            }
        }
    }

    pub fn save_b1_settings(&mut self) {
        self.b1_settings.global_hotkeys = self.global_hotkeys.map().clone();
        if let Err(error) = crate::practice_settings::save_b1_settings(&self.b1_settings) {
            self.b1_settings_diag = Some(format!("保存 B1 设置失败：{error}"));
        }
    }

    pub fn set_hotkeys_enabled(&mut self, enabled: bool) {
        self.b1_settings.global_hotkeys_enabled = enabled;
        self.global_hotkeys.set_enabled(enabled);
        self.b1_hotkey_diag = self
            .global_hotkeys
            .errors()
            .first()
            .map(ToString::to_string);
        self.save_b1_settings();
    }

    pub fn reset_global_hotkeys(&mut self) {
        let default_map = demosight_platform::hotkeys::GlobalHotkeyMap::default();
        self.b1_settings.global_hotkeys = default_map.clone();
        let enabled = self.b1_settings.global_hotkeys_enabled;
        // Unregister existing bindings before creating the replacement service so identical
        // default hotkeys do not collide with the old HWND during RHS evaluation.
        self.global_hotkeys.set_enabled(false);
        self.global_hotkeys =
            demosight_platform::hotkeys::GlobalHotkeyService::new(default_map, enabled);
        self.b1_hotkey_diag = self
            .global_hotkeys
            .errors()
            .first()
            .map(ToString::to_string);
        self.save_b1_settings();
    }

    pub fn rebind_global_hotkey(
        &mut self,
        action: demosight_platform::hotkeys::GlobalHotkeyAction,
        binding: demosight_platform::hotkeys::HotkeyBinding,
    ) {
        match self.global_hotkeys.rebind_action(action, binding.clone()) {
            Ok(()) => {
                self.b1_hotkey_diag = None;
                self.status = format!("已改键：{} → {}", action.label(), binding.display());
                self.save_b1_settings();
            }
            Err(error) => {
                self.b1_hotkey_diag = Some(error.to_string());
                self.status = format!("全局热键未更改：{error}");
            }
        }
    }

    pub fn set_ab_a(&mut self) {
        let tick = self.clock.exact_tick().get();
        self.ab_loop.set_a(tick);
        self.sync_ab_pause_setting();
        self.status = format!("A-B 循环：A 设为 tick {tick}");
    }

    pub fn set_ab_b(&mut self) {
        let tick = self.clock.exact_tick().get();
        self.ab_loop.set_b(tick);
        self.sync_ab_pause_setting();
        self.status = format!("A-B 循环：B 设为 tick {tick}");
    }

    pub fn sync_ab_pause_setting(&mut self) {
        self.b1_settings.ab_loop_pause_one_second = self.ab_loop.state().pause_before_loop;
        self.save_b1_settings();
    }

    pub fn set_ab_pause(&mut self, pause: bool) {
        self.ab_loop.set_pause_one_second(pause);
        self.sync_ab_pause_setting();
    }

    pub fn toggle_ab_loop(&mut self) {
        let enabled = self.ab_loop.toggle_enabled();
        if enabled {
            self.status = "A-B 循环已开启".into();
        } else if self.ab_loop.can_enable() {
            self.status = "A-B 循环已关闭".into();
        } else {
            self.status = "A-B 循环未启用：需要先设置 A 和 B（且 A < B）".into();
        }
    }

    pub fn disable_ab_loop(&mut self) {
        self.ab_loop.disable();
        self.status = "A-B 循环已关闭".into();
    }

    /// Called once per UI frame after advancing the clock. Returns true if the clock was
    /// seeked/paused/resumed by the A-B controller.
    pub fn update_ab_loop(&mut self, manual_pause: bool) -> bool {
        let playing = self.clock.playing();
        let action = self.ab_loop.tick(
            self.clock.fractional_tick(),
            playing,
            manual_pause,
            Instant::now(),
        );
        match action {
            crate::ab_loop::AbLoopAction::None => {
                if self.ab_loop.state().waiting_until.is_some()
                    && !self.clock.playing()
                    && let Some(a) = self.ab_loop.state().a_tick
                {
                    self.clock.seek(a as f64);
                    self.invalidate_scene_cache();
                }
                false
            }
            crate::ab_loop::AbLoopAction::SeekTo(tick) => {
                self.clock.seek(tick as f64);
                if self.ab_loop.state().enabled {
                    self.clock.play();
                }
                self.invalidate_scene_cache();
                self.status = format!("A-B 循环回到 A：tick {tick}");
                true
            }
            crate::ab_loop::AbLoopAction::PauseUntil(_) => {
                if let Some(a) = self.ab_loop.state().a_tick {
                    self.clock.seek(a as f64);
                }
                self.clock.pause();
                self.invalidate_scene_cache();
                self.status = "A-B 循环：回到 A 前停 1 秒".into();
                true
            }
            crate::ab_loop::AbLoopAction::Resume => {
                self.clock.play();
                self.status = "A-B 循环继续播放".into();
                true
            }
        }
    }

    pub fn add_bookmark(&mut self, text: String, tags: String) {
        let Some(hash) = self.notes_hash.clone() else {
            self.notes_diag = Some("demo 哈希尚未就绪，无法保存书签".into());
            return;
        };
        let tick = self.clock.exact_tick().get();
        let time_seconds = self.clock.time_seconds();
        let id = format!(
            "{}-{}",
            crate::notes::now_unix_ms(),
            self.notes.bookmarks.len() + 1
        );
        let tag_list = crate::notes::parse_tags_input(&tags);
        match self.notes.add_bookmark(
            id,
            tick,
            time_seconds,
            &text,
            &tag_list,
            crate::notes::now_unix_ms(),
        ) {
            Ok(_) => {
                self.notes.demo_hash = hash;
                if let Some(demo) = &self.demo {
                    self.notes.path_hint = demo.doc.path().to_string_lossy().to_string();
                    self.notes.map_name = demo.map_name.clone();
                }
                self.save_notes();
                self.bookmark_editor.new_text.clear();
                self.bookmark_editor.new_tags.clear();
            }
            Err(error) => self.notes_diag = Some(error.to_string()),
        }
    }

    pub fn edit_bookmark(&mut self, id: &str, text: String, tags: String) {
        let tag_list = crate::notes::parse_tags_input(&tags);
        match self
            .notes
            .update_bookmark(id, &text, &tag_list, crate::notes::now_unix_ms())
        {
            Ok(()) => {
                self.bookmark_editor.editing_id = None;
                self.save_notes();
            }
            Err(error) => self.notes_diag = Some(error.to_string()),
        }
    }

    pub fn delete_bookmark(&mut self, id: &str) {
        if self.notes.remove_bookmark(id) {
            self.save_notes();
        }
    }

    pub(crate) fn save_notes(&mut self) {
        match self.notes_store.save(&self.notes) {
            Ok(_) => self.notes_diag = None,
            Err(error) => self.notes_diag = Some(error.to_string()),
        }
    }

    pub fn jump_to_bookmark(&mut self, tick: i32) {
        self.clock.seek(tick as f64);
        self.clock.pause();
        self.ab_loop.clear_wait();
        self.invalidate_scene_cache();
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if self.fullscreen == fullscreen && self.fullscreen_pending.is_none() {
            return;
        }
        self.fullscreen = fullscreen;
        self.fullscreen_pending = Some(fullscreen);
        if let Some(ctx) = &self.egui_ctx {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
            ctx.request_repaint();
        }
    }

    pub fn toggle_fullscreen(&mut self) {
        self.set_fullscreen(!self.fullscreen);
    }

    pub fn toggle_side_screen_mode(&mut self) {
        if self.fullscreen {
            self.set_fullscreen(false);
        }
        self.apply_window_mode_request(crate::window_controller::WindowModeRequest::Toggle);
    }

    /// Apply a mode change on the UI thread. Native winit commands are sent via egui
    /// `ViewportCommand`; when no window is available (unit tests), the controller state still
    /// transitions and records what would be issued.
    pub fn apply_window_mode_request(
        &mut self,
        request: crate::window_controller::WindowModeRequest,
    ) {
        let live = self.current_window_placement();
        let monitors = self.current_monitor_infos();
        let preferred = self.b1_settings.side_screen_monitor.clone();
        let always_on_top = self.b1_settings.side_screen_always_on_top;
        let commands = self.window_controller.request_mode(
            request,
            live,
            &monitors,
            preferred.as_deref(),
            always_on_top,
        );
        self.window_sync_done = true;
        self.execute_window_commands(&commands);
    }

    pub fn current_window_placement(&self) -> Option<demosight_platform::window::WindowPlacement> {
        // Egui exposes the current viewport rect in points; the winit handle gives physical pixels.
        self.live_window_placement
    }

    pub fn current_monitor_infos(&self) -> Vec<demosight_platform::window::MonitorInfo> {
        self.live_monitors.clone()
    }

    pub fn execute_window_commands(
        &mut self,
        commands: &crate::window_controller::PendingWindowCommands,
    ) {
        let ctx = self.egui_ctx.clone();
        let Some(ctx) = ctx else { return };
        if let Some(placement) = commands.placement {
            let (pos, size) = physical_placement_to_points(placement, ctx.pixels_per_point());
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        if let Some(decorations) = commands.decorations {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(decorations));
        }
        if let Some(top) = commands.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
    }

    /// Sync fullscreen state and persist ordinary window geometry only while not fullscreen.
    pub fn sync_live_window_placement(
        &mut self,
        placement: Option<demosight_platform::window::WindowPlacement>,
        native_fullscreen: bool,
        now: Instant,
    ) {
        if self.fullscreen_pending == Some(native_fullscreen) {
            self.fullscreen_pending = None;
        } else if self.fullscreen_pending.is_none() {
            self.fullscreen = native_fullscreen;
        }
        if !native_fullscreen && !self.fullscreen {
            if let Some(placement) = placement.filter(|p| p.is_valid()) {
                self.live_window_placement = Some(placement);
            }
            if !self.window_sync_done {
                self.apply_window_mode_request(
                    crate::window_controller::WindowModeRequest::RestoreSaved,
                );
            }
            if let Some(placement) = self.live_window_placement {
                self.window_controller
                    .observe_live_placement(placement, now, false);
            }
        } else if !self.window_sync_done {
            self.apply_window_mode_request(
                crate::window_controller::WindowModeRequest::RestoreSaved,
            );
        }
    }

    /// Capture live monitor/physical placement once per frame from the native winit handle.
    pub fn sync_window_geometry(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let mut native_fullscreen = self.fullscreen;
        let mut placement = None;
        if let Some(window) = frame.winit_window() {
            native_fullscreen = window.fullscreen().is_some();
            let now = Instant::now();
            if self
                .last_monitors_poll
                .is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(1))
            {
                self.live_monitors = crate::window_controller::current_monitors(window);
                self.last_monitors_poll = Some(now);
            }
            if !native_fullscreen
                && !self.fullscreen
                && let Ok(position) = window.outer_position()
            {
                let size = window.inner_size();
                if size.width > 0 && size.height > 0 {
                    placement = Some(demosight_platform::window::WindowPlacement::new(
                        position.x,
                        position.y,
                        size.width,
                        size.height,
                    ));
                }
            }
        }
        self.sync_live_window_placement(placement, native_fullscreen, Instant::now());
        let _ = ctx;
    }

    /// Update the foreground decision and invalidate cached scene effects when the low-effects
    /// mode changes so returning to the app restores full effects immediately.
    pub fn update_foreground_policy(
        &mut self,
        app_focused: bool,
        minimized: bool,
    ) -> crate::foreground_policy::PracticePerformanceDecision {
        if app_focused {
            self.cs2_foreground = false;
        } else {
            let now = Instant::now();
            if self.last_fg_poll.is_none_or(|last| {
                now.duration_since(last) >= std::time::Duration::from_millis(250)
            }) {
                let title = demosight_platform::window::foreground_window_title();
                self.cs2_foreground = title
                    .as_deref()
                    .is_some_and(demosight_platform::window::is_cs2_window_title);
                self.last_fg_poll = Some(now);
            }
        }
        let base_policy = FramePolicy {
            minimized,
            focused: app_focused,
            paused_when_minimized: self.settings.paused_when_minimized,
            unfocused_fps: self.settings.unfocused_fps,
        };
        let decision = crate::foreground_policy::decide_with_settings(
            app_focused,
            self.cs2_foreground,
            &self.b1_settings,
            base_policy,
        );
        if decision.low_effects != self.low_effects_active {
            self.low_effects_active = decision.low_effects;
            self.invalidate_scene_cache();
        }
        self.foreground_decision = decision;
        decision
    }
}

pub(crate) fn physical_placement_to_points(
    placement: demosight_platform::window::WindowPlacement,
    pixels_per_point: f32,
) -> (egui::Pos2, egui::Vec2) {
    let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.01 {
        pixels_per_point
    } else {
        1.0
    };
    (
        egui::pos2(placement.x as f32 / ppp, placement.y as f32 / ppp),
        egui::vec2(placement.width as f32 / ppp, placement.height as f32 / ppp),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_placement_scales_by_dpi_and_guards_non_finite() {
        let placement = demosight_platform::window::WindowPlacement::new(100, 200, 1920, 1080);
        let (pos1, size1) = physical_placement_to_points(placement, 1.0);
        assert_eq!((pos1.x, pos1.y), (100.0, 200.0));
        assert_eq!((size1.x, size1.y), (1920.0, 1080.0));

        let (pos15, size15) = physical_placement_to_points(placement, 1.5);
        assert!((pos15.x - 100.0 / 1.5).abs() < 1e-4);
        assert!((pos15.y - 200.0 / 1.5).abs() < 1e-4);
        assert!((size15.x - 1280.0).abs() < 1e-4);
        assert!((size15.y - 720.0).abs() < 1e-4);

        let (pos2, size2) = physical_placement_to_points(placement, 2.0);
        assert_eq!((pos2.x, pos2.y), (50.0, 100.0));
        assert_eq!((size2.x, size2.y), (960.0, 540.0));

        let (pos_nan, size_nan) = physical_placement_to_points(placement, f32::NAN);
        assert_eq!((pos_nan.x, pos_nan.y), (100.0, 200.0));
        assert_eq!((size_nan.x, size_nan.y), (1920.0, 1080.0));

        let (pos_zero, size_zero) = physical_placement_to_points(placement, 0.0);
        assert_eq!((pos_zero.x, pos_zero.y), (100.0, 200.0));
        assert_eq!((size_zero.x, size_zero.y), (1920.0, 1080.0));
    }
}
