use crate::app::DemoSightApp;
use crate::review::state::ReviewKey;
use demosight_playback::{FramePolicy, ShortcutAction, elapsed_seconds};
use eframe::egui;
use std::path::PathBuf;

impl DemoSightApp {
    pub fn draw_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll_background();
        self.take_picked_file();
        // Global hotkeys work even when CS2 owns the foreground. Poll before local dispatch.
        self.poll_global_hotkeys();
        if self.b1_hotkey_capture.is_some()
            && let Some(captured) = crate::practice_ui::capture_global_hotkey_event(&ctx)
        {
            let action = self.b1_hotkey_capture.take();
            match (action, captured) {
                (Some(action), Some(binding)) => self.rebind_global_hotkey(action, binding),
                _ => self.b1_hotkey_diag = None,
            }
        }
        self.take_keys(&ctx);

        let dt = elapsed_seconds(&mut self.last_frame);
        // A capture run must measure the foreground path even if another window is on top.
        let focused = self.capture.is_some() || ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.live_monitor_refresh_rate = ctx.input(|i| i.viewport().monitor_refresh_rate);
        let policy = FramePolicy {
            minimized,
            focused,
            paused_when_minimized: self.settings.paused_when_minimized,
            unfocused_fps: self.settings.unfocused_fps,
        };
        let performance = self.update_foreground_policy(focused, minimized);
        let mut ab_manual_pause = false;
        if !performance.pause_work && policy.should_advance_clock() {
            if self.ab_loop.state().waiting_until.is_some() {
                // During the optional pre-loop one-second stop the clock must stay paused;
                // `update_ab_loop` will resume it once the deadline passes.
                ab_manual_pause = true;
            } else {
                self.clock.advance_realtime();
            }
            self.update_ab_loop(ab_manual_pause);
        }
        self.record_frame_performance(policy, dt);
        self.upload_map_to_gpu();
        self.update_review();
        if self.review.view == crate::review::state::View::Five {
            self.update_five_view();
        }
        self.assign_replay_views();
        self.sync_camera(dt as f32);
        self.update_scene_actors();
        self.place_viewmodels();
        self.update_audio();
        self.open_dropped_file(&ctx);

        self.draw_review(ui);

        if self.show_perf_panel {
            self.draw_performance_panel(&ctx);
        }
        if self.show_input_panel && self.on_match_page() {
            self.draw_input_panel(&ctx);
        }
        if self.b1_settings.global_hotkeys_enabled {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
        if !performance.pause_work {
            if let Some(interval) = performance.repaint_interval {
                ctx.request_repaint_after(interval);
            } else if self.demo.is_some() {
                let monitor_rate = self.live_monitor_refresh_rate;
                let frame_limit = self.frame_limit.effective_limit();
                if let Some(interval) = policy.min_frame_interval_for(monitor_rate, frame_limit) {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(interval));
                }
            }
        }
    }

    /// Input is dispatched before clock and scene work. Text edits and key choosing own the
    /// keyboard exclusively; replay shortcuts are never registered globally.
    fn take_keys(&mut self, ctx: &egui::Context) {
        let keyboard_owned = ctx.text_edit_focused()
            || self.shortcut_capture.is_some()
            || self.b1_hotkey_capture.is_some();
        if keyboard_owned {
            return;
        }
        let (own, actions) = ctx.input_mut(|input| {
            let own = ReviewKey::take(&mut input.events);
            let actions = crate::shortcuts::dispatch_shortcuts_in_events(
                &mut input.events,
                &self.shortcut_map,
            );
            (own, actions)
        });
        for key in own {
            self.press_review_key(key);
        }
        // While the list of matches or a modal sheet is open, do not dispatch replay shortcuts.
        let review = &self.review;
        let covered = review.help
            || review.settings.is_some()
            || review.export.open
            || review.draft.is_some();
        let watching = self.on_match_page() && !covered;
        for action in actions {
            if watching || (!covered && action == ShortcutAction::OpenFile) {
                self.handle_shortcut_action(action);
            }
        }
    }

    fn open_dropped_file(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(path) = dropped
            .into_iter()
            .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem")))
        {
            self.open_match(path);
        }
    }

    fn draw_input_panel(&mut self, ctx: &egui::Context) {
        self.ensure_weapon_speed_table();
        let model = self.current_input_panel_model();
        let requested_tick = crate::input_panel::draw_input_panel(
            ctx,
            model,
            &mut self.show_input_panel,
            &mut self.input_panel_opacity,
            &mut self.input_panel_scale,
            &self.weapon_speed_table,
            self.weapon_speed_loaded,
            self.weapon_speed_diag.as_deref(),
        );
        if let Some(tick) = requested_tick {
            self.clock.pause();
            self.review_seek(tick);
        }
    }
}
