//! Camera modes, follow/first-person synchronization, five-view switching, and playback seeking.

use super::*;

/// The state a camera watches: the wanted player, or the first living one when there is no
/// wanted player at this tick.
pub(super) fn camera_subject<'a>(
    wanted: Option<&PlayerId>,
    states: &'a [PlayerTickState],
) -> Option<&'a PlayerTickState> {
    wanted
        .and_then(|id| states.iter().find(|state| &state.id == id))
        .or_else(|| states.iter().find(|state| state.alive))
}

/// The eyes of a dead player drop to the floor and turn to the sky. In the first person their
/// last view stays instead: `state` as it was at the last tick before their death.
pub(super) fn last_seen(
    store: &demosight_demo::tickstore::TickStore,
    state: PlayerTickState,
) -> PlayerTickState {
    if state.alive {
        return state;
    }
    store
        .last_living_tick(&state.id, state.tick.get())
        .and_then(|tick| store.player_row(&state.id, tick))
        .unwrap_or(state)
}

/// Distance and downward angle at which a player and what they face are both easy to see.
const FOLLOW_START_DISTANCE: f32 = 240.0;
const FOLLOW_START_PITCH_DEG: f32 = 18.0;

/// Start following `subject`, which `camera` is already aimed at, from behind. The user can
/// orbit and zoom from there; playback does not turn the camera.
fn place_follow_camera_behind(camera: &mut Camera, subject: Option<&PlayerTickState>) {
    if let Some(state) = subject {
        camera.place_behind(
            state.view.yaw,
            FOLLOW_START_PITCH_DEG,
            FOLLOW_START_DISTANCE,
        );
    }
}

/// Point `camera` at `subject` according to its current mode. A free camera is left alone.
pub(super) fn aim_camera(
    camera: &mut Camera,
    subject: Option<&PlayerTickState>,
    apply_recoil: bool,
) {
    camera.apply_recoil = apply_recoil;
    let Some((state, position)) = subject.and_then(|state| Some((state, state.position?))) else {
        return;
    };
    if camera.mode != CameraMode::FirstPerson {
        // Do not keep the zoom of a scoped weapon after leaving the first-person view.
        camera.vertical_fov_rad = demosight_render3d::default_vertical_fov_rad();
    }
    match camera.mode {
        CameraMode::FirstPerson => {
            camera.apply_first_person(first_person_input_from_state(state, apply_recoil));
        }
        CameraMode::Follow => camera.follow_target(position, 72.0),
        CameraMode::Free => {}
    }
}

pub fn first_person_input_from_state(
    state: &PlayerTickState,
    apply_recoil: bool,
) -> FirstPersonCameraInput {
    FirstPersonCameraInput {
        foot: state.position.unwrap_or(WorldPoint::ZERO),
        view: state.view,
        eye_height: state.eye_height,
        is_crouched: state.is_crouched,
        punch: state.punch,
        fov: state.fov,
        is_scoped: state.is_scoped,
        apply_recoil,
    }
}

impl DemoSightApp {
    /// Execute one keyboard shortcut action against playback/application state.
    pub fn handle_shortcut_action(&mut self, action: ShortcutAction) {
        if self.review_shortcut(action) {
            return;
        }
        match action {
            ShortcutAction::PlayPause => {
                self.clock.toggle();
            }
            ShortcutAction::SeekBack5s => self.seek_relative_seconds(-5.0),
            ShortcutAction::SeekForward5s => self.seek_relative_seconds(5.0),
            ShortcutAction::SeekBack1s => self.seek_relative_seconds(-1.0),
            ShortcutAction::SeekForward1s => self.seek_relative_seconds(1.0),
            ShortcutAction::StepBackward => {
                self.clock.step_ticks(-1);
                self.invalidate_scene_cache();
            }
            ShortcutAction::StepForward => {
                self.clock.step_ticks(1);
                self.invalidate_scene_cache();
            }
            ShortcutAction::SpeedUp => self.clock.step_speed(1),
            ShortcutAction::SpeedDown => self.clock.step_speed(-1),
            ShortcutAction::RoundStart => self.seek_round_boundary(false),
            ShortcutAction::RoundEnd => self.seek_round_boundary(true),
            ShortcutAction::PrevRound => self.jump_round(-1),
            ShortcutAction::NextRound => self.jump_round(1),
            ShortcutAction::FollowPlayer => self.toggle_follow_selected(),
            ShortcutAction::CycleCamera => self.cycle_camera_mode(),
            ShortcutAction::NextKill => self.jump_next_kill(),
            ShortcutAction::OpenFile => {
                self.pick_file("打开 demo", demosight_platform::dialogs::FileKind::Demo)
            }
            other => {
                if let Some(rank) = other.player_rank() {
                    self.select_player_rank(rank);
                }
            }
        }
    }

    pub fn seek_relative_seconds(&mut self, seconds: f64) {
        self.clock.seek_relative_seconds(seconds);
        self.audio_cursor.reset();
        self.invalidate_scene_cache();
    }

    pub fn seek_round_boundary(&mut self, end: bool) {
        let Some(demo) = &self.demo else {
            return;
        };
        let tick = demo.doc.round_at(self.clock.exact_tick()).map(|round| {
            if end {
                round.official_end_tick.unwrap_or(round.end_tick)
            } else {
                round.first_tick()
            }
        });
        if let Some(tick) = tick {
            self.clock.seek(tick.get() as f64);
            self.clock.pause();
            self.audio_cursor.reset();
            self.invalidate_scene_cache();
        }
    }

    pub fn jump_round(&mut self, delta: isize) {
        let Some(demo) = &self.demo else {
            return;
        };
        let rounds = demo.doc.rounds();
        if rounds.is_empty() {
            return;
        }
        let current = self.clock.exact_tick();
        let index = rounds
            .iter()
            .position(|round| round.contains(current))
            .unwrap_or(0) as isize;
        let next = (index + delta).clamp(0, rounds.len() as isize - 1) as usize;
        self.select_round(rounds[next].number);
        self.invalidate_scene_cache();
    }

    pub fn select_player_rank(&mut self, rank: usize) {
        let Some(demo) = &self.demo else {
            return;
        };
        if let Some(player) = demo.doc.players().get(rank.saturating_sub(1)) {
            let player = player.id.clone();
            self.select_player(player);
        }
    }

    /// Watch `player`: the main 3D camera, the HUD and the 2D highlight all follow this choice.
    /// Picking someone while the camera flies freely starts following them, because otherwise
    /// the 3D view would not react to the choice at all.
    pub fn select_player(&mut self, player: PlayerId) {
        self.selected_player = Some(player);
        self.follow_from_behind = true;
        if self.camera_mode == CameraMode::Free {
            self.set_camera_mode(CameraMode::Follow);
        }
        self.five_view_snapshots_tick = f64::NAN;
        self.last_scene_tick = f64::NAN;
        self.hud_model_cache = None;
    }

    pub fn toggle_follow_selected(&mut self) {
        if self.selected_player.is_none()
            && let Some(demo) = &self.demo
            && let Some(player) = demo.doc.players().first()
        {
            self.selected_player = Some(player.id.clone());
        }
        if self.selected_player.is_some() {
            self.follow_selected = !self.follow_selected;
        }
        self.invalidate_scene_cache();
    }

    pub fn cycle_camera_mode(&mut self) {
        let next = match self.camera_mode {
            CameraMode::Free => CameraMode::Follow,
            CameraMode::Follow => CameraMode::FirstPerson,
            CameraMode::FirstPerson => CameraMode::Free,
        };
        self.follow_selected = matches!(next, CameraMode::Follow | CameraMode::FirstPerson);
        self.set_camera_mode(next);
    }

    pub fn jump_next_kill(&mut self) {
        let Some(demo) = &self.demo else {
            return;
        };
        let current = self.clock.exact_tick();
        if let Some(event) = demo
            .doc
            .events()
            .iter()
            .find(|event| event.kind == EventKind::Kill && event.tick > current)
        {
            let tick = event.tick.get() as f64;
            self.clock.seek(tick);
            self.clock.pause();
            self.invalidate_scene_cache();
        }
    }

    pub fn set_camera_mode(&mut self, mode: CameraMode) {
        if self.camera_mode == mode {
            return;
        }
        self.camera_mode = mode;
        self.follow_from_behind = true;
        if let Some(renderer) = self.render3d.as_mut() {
            renderer.camera.set_mode(mode);
        }
        self.invalidate_scene_cache();
    }

    pub fn sync_follow_camera_pose(camera: &mut Camera, target: Option<WorldPoint>, dt: f32) {
        if camera.mode == CameraMode::Follow
            && let Some(pos) = target
        {
            camera.follow_target(pos, 72.0);
        }
        camera.update_transition(dt);
    }

    pub fn sync_camera(&mut self, dt: f32) {
        self.camera_last_dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let dt = self.camera_last_dt;
        let mode = self.camera_mode;
        let apply_recoil = self.camera_settings.apply_recoil;
        if self.render3d.is_none() {
            return;
        }
        let states = self
            .demo
            .as_ref()
            .map(|demo| {
                let store = demo.doc.tick_store();
                let states = store.players_at_fractional(self.clock.tick());
                if mode == CameraMode::FirstPerson {
                    let seen = states.into_iter().map(|state| last_seen(store, state));
                    seen.collect()
                } else {
                    states
                }
            })
            .unwrap_or_default();
        // The main camera always belongs to the selected player, in every view.
        let wanted = std::iter::once(self.selected_player.clone())
            .chain(
                self.five_view
                    .plan
                    .slots
                    .iter()
                    .skip(1)
                    .map(|slot| slot.player.clone()),
            )
            .collect::<Vec<_>>();
        let fallen: Vec<_> = wanted
            .iter()
            .map(|player| self.fallen(player.as_ref()?))
            .collect();
        let placing = !states.is_empty() && std::mem::take(&mut self.follow_from_behind);
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        renderer.stretch_4_3 = self.camera_settings.stretch_4_3;
        for (index, (wanted, fallen)) in wanted.iter().zip(&fallen).enumerate() {
            let subject = fallen
                .as_ref()
                .or_else(|| camera_subject(wanted.as_ref(), &states));
            // The dead have no view of their own any more: show the place from behind them.
            let mode = match mode {
                CameraMode::FirstPerson if fallen.is_some() => CameraMode::Follow,
                mode => mode,
            };
            let just_fell = fallen.is_some() && !self.watching_fallen[index];
            self.watching_fallen[index] = fallen.is_some();
            // Each first-person camera sits inside the head of the player it belongs to.
            let hidden = subject
                .filter(|_| mode == CameraMode::FirstPerson)
                .map(|state| state.id.display_key());
            renderer.set_hidden_actor(index, hidden);
            let camera = if index == 0 {
                Some(&mut renderer.camera)
            } else {
                renderer.viewport_camera_mut(index)
            };
            let Some(camera) = camera else {
                continue;
            };
            camera.apply_recoil = apply_recoil;
            camera.set_mode(mode);
            aim_camera(camera, subject, apply_recoil);
            if (placing || just_fell) && mode == CameraMode::Follow {
                place_follow_camera_behind(camera, subject);
            }
            if let Some(state) = subject {
                camera.turn_away_from_walls(state.view.yaw, dt);
            }
            camera.update_transition(dt);
        }
    }

    pub fn save_camera_preferences(&self) {
        let _ = save_camera_settings(&self.camera_settings);
    }

    /// Refresh the pure five-view plan from the already-projected same-tick snapshots.
    /// Never advances or reads the clock; caller passes the shared fractional tick.
    pub fn rebuild_five_view_plan(&mut self) {
        let Some(demo) = &self.demo else {
            return;
        };
        let tick = self.clock.fractional_tick();
        let snapshots = if (self.five_view_snapshots_tick - tick).abs() <= f64::EPSILON
            && !self.current_players.is_empty()
        {
            self.current_players.clone()
        } else {
            project_players_fractional(&demo.doc, tick)
        };
        self.five_view.refresh(&snapshots, demo.doc.kills(), tick);
        self.five_view_snapshots_tick = tick;
        self.selected_player = self.five_view.selected_player();
        self.camera_mode = CameraMode::FirstPerson;
        self.follow_selected = true;
        self.invalidate_scene_cache();
    }

    /// Pure state swap for slot 0 <-> slot index; used by the UI click path and AC3 probe.
    pub fn swap_five_view_slot(&mut self, slot_index: usize) -> bool {
        let changed = self.five_view.swap_main_with_slot(slot_index);
        if changed {
            self.selected_player = self.five_view.selected_player();
            self.camera_mode = CameraMode::FirstPerson;
            self.follow_selected = true;
            if let Some(renderer) = self.render3d.as_mut() {
                renderer.camera.set_mode(CameraMode::FirstPerson);
            }
            self.invalidate_scene_cache();
        }
        changed
    }

    /// Shared T/CT switch path for both the toolbar button and the shortcut.
    pub fn switch_five_view_team(&mut self, team: FiveViewTeam) {
        self.five_view.switch_team(team);
        if let Some(demo) = &self.demo {
            let tick = self.clock.fractional_tick();
            let snapshots = project_players_fractional(&demo.doc, tick);
            self.five_view.refresh(&snapshots, demo.doc.kills(), tick);
            self.five_view_snapshots_tick = tick;
        }
        self.selected_player = self.five_view.selected_player();
        self.invalidate_scene_cache();
    }

    pub fn toggle_five_view_team(&mut self) {
        self.switch_five_view_team(self.five_view.selected_team.toggled());
    }

    pub fn toggle_five_view_layout(&mut self) {
        self.five_view.toggle_layout();
        self.render_settings.five_view_layout = self.five_view.layout;
        self.save_render_preferences();
    }

    /// Who is in which of the five views at this tick.
    pub fn update_five_view(&mut self) {
        let fractional_tick = self.clock.fractional_tick();
        if !fractional_tick.is_finite() {
            return;
        }
        if (self.five_view_snapshots_tick.to_bits() != fractional_tick.to_bits()
            || self.current_players.is_empty())
            && let Some(demo) = &self.demo
        {
            let snapshots = project_players_fractional(&demo.doc, fractional_tick);
            if let Some(player) = self.selected_player.as_ref() {
                self.five_view.focus_player(&snapshots, player);
            }
            self.five_view
                .refresh(&snapshots, demo.doc.kills(), fractional_tick);
            self.five_view_snapshots_tick = fractional_tick;
        }
    }

    pub fn select_round(&mut self, number: i32) {
        if let Some(demo) = &self.demo
            && let Some(r) = demo.doc.rounds().iter().find(|r| r.number == number)
        {
            self.clock.seek(r.first_tick().get() as f64);
            self.clock.pause();
            self.audio_cursor.reset();
            self.invalidate_scene_cache();
        }
    }
    pub fn seek_event(&mut self, idx: usize) {
        if let Some(demo) = &self.demo
            && let Some(e) = demo.doc.events().get(idx)
        {
            self.clock.seek(e.tick.get() as f64);
            self.clock.pause();
            self.audio_cursor.reset();
            self.selected_event = Some(idx);
            self.invalidate_scene_cache();
        }
    }
    pub fn jump_event(&mut self, delta: isize) {
        let Some(demo) = &self.demo else {
            return;
        };
        let events = demo.doc.events();
        if events.is_empty() {
            return;
        }
        let current_tick = self.clock.exact_tick();
        let idx = ((events.partition_point(|e| e.tick < current_tick) as isize) + delta)
            .clamp(0, events.len() as isize - 1);
        self.seek_event(idx as usize);
    }
}
