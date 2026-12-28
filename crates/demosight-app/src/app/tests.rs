use super::camera_sync;
use super::*;

#[cfg(test)]
mod a2_scene_tests {
    use super::*;
    use demosight_demo::tickstore::{PlayerColumns, TickStore, VelocityStorage};

    fn sample_store() -> TickStore {
        let id = PlayerId::canonical(Some(76561198000000001), Some(1));
        let base = PlayerColumns {
            id: id.clone(),
            alive: vec![true, true],
            pos: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            eye: vec![[0.0, 170.0], [0.0, -170.0]],
            hp_armor: vec![[100, 0], [100, 0]],
            team: vec![1, 1],
            pos_valid: vec![true, true],
            // column lengths must match tick_count for the test store
            vel: vec![[0.0; 3], [0.0; 3]],
            eye_height: vec![0.0, 0.0],
            duck: Vec::new(),
            punch: vec![[0.0; 2], [0.0; 2]],
            buttons: vec![0, 0],
            flags: vec![0, 0],
            weapon: vec![u16::MAX, u16::MAX],
            money: vec![0, 0],
            equipment_value: vec![0, 0],
            flash: vec![0.0, 0.0],
            fov: vec![0, 0],
        };
        TickStore {
            first_tick: 10,
            last_tick: 11,
            tick_rate: 64.0,
            players: vec![base],
            player_info: vec![PlayerInfo {
                id,
                name: "A".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            }],
            weapon_names: Vec::new(),
            velocity_storage: VelocityStorage::DerivedFromPosition,
        }
    }

    #[test]
    fn tickstore_fractional_projection_is_linear_and_shortest_arc() {
        let store = sample_store();
        let states = store.players_at_fractional(10.5);
        assert_eq!(states.len(), 1);
        let position = states[0].position.unwrap();
        assert!((position.x - 5.0).abs() < 1e-4);
        assert!((states[0].view.yaw.abs() - 180.0).abs() < 1e-3);
    }

    #[test]
    fn tickstore_fractional_projection_snaps_respawn_and_transfer() {
        let mut store = sample_store();
        store.players[0].alive = vec![false, true];
        let respawn = store.players_at_fractional(10.25);
        assert!(!respawn[0].alive);
        let late = store.players_at_fractional(10.75);
        assert!(late[0].alive);
        let mut transfer = sample_store();
        transfer.players[0].pos[1] = [100.0, 0.0, 0.0];
        let mid = transfer.players_at_fractional(10.25);
        assert!((mid[0].position.unwrap().x).abs() < 1e-4);
    }

    #[test]
    fn fractional_cache_key_changes_between_frames() {
        let mut store = sample_store();
        let a = store.players_at_fractional(10.1);
        store.players[0].pos[1] = [20.0, 0.0, 0.0];
        let b = store.players_at_fractional(10.1);
        assert_ne!(a[0].position.unwrap().x, b[0].position.unwrap().x);
    }
}

#[cfg(test)]
mod a2_action_tests {
    use super::*;
    use demosight_demo::tickstore::{PlayerColumns, TickStore, VelocityStorage};

    pub(super) fn one_player_store() -> TickStore {
        let id = PlayerId::canonical(Some(76561198000000002), Some(1));
        TickStore {
            first_tick: 0,
            last_tick: 1000,
            tick_rate: 64.0,
            players: vec![PlayerColumns {
                id: id.clone(),
                alive: vec![true; 1001],
                pos: vec![[0.0, 0.0, 0.0]; 1001],
                eye: vec![[0.0, 0.0]; 1001],
                hp_armor: vec![[100, 0]; 1001],
                team: vec![1; 1001],
                pos_valid: vec![true; 1001],
                vel: vec![[0.0; 3]; 1001],
                eye_height: vec![0.0; 1001],
                duck: Vec::new(),
                punch: vec![[0.0; 2]; 1001],
                buttons: vec![0; 1001],
                flags: vec![0; 1001],
                weapon: vec![u16::MAX; 1001],
                money: vec![0; 1001],
                equipment_value: vec![0; 1001],
                flash: vec![0.0; 1001],
                fov: vec![0; 1001],
            }],
            player_info: vec![PlayerInfo {
                id,
                name: "P".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            }],
            weapon_names: Vec::new(),
            velocity_storage: VelocityStorage::DerivedFromPosition,
        }
    }

    // The action method is exercised by lightweight state checks without constructing an
    // eframe window. Full UI keyboard dispatch is covered in shortcuts::tests.
    #[test]
    fn speed_ladder_and_round_helpers_are_side_effect_free() {
        let store = one_player_store();
        assert_eq!(store.players_at_exact(500).len(), 1);
        let mut clock = PlaybackClock::new(Tick(0), Tick(1000), 64.0);
        clock.seek(400.0);
        clock.step_speed(1);
        assert_eq!(clock.speed(), 2.0);
        clock.step_speed(-1);
        assert_eq!(clock.speed(), 1.0);
        clock.seek_relative_seconds(-5.0);
        assert!((clock.tick() - 80.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod camera_tests {
    use super::camera_sync::{aim_camera, camera_subject, last_seen};
    use super::*;
    use demosight_domain::{Tick, ViewAngles};

    fn state() -> PlayerTickState {
        PlayerTickState {
            id: PlayerId::new(Some(76561198000000001), Some(1)),
            tick: Tick(10),
            alive: true,
            position: Some(WorldPoint::new(10.0, 20.0, 30.0)),
            velocity: [0.0; 3],
            view: ViewAngles::new(-12.0, 34.0),
            eye_height: 63.5,
            punch: [1.5, -2.5],
            buttons: 0,
            flags: 0,
            weapon_id: None,
            health: 100,
            armor: 0,
            money: 0,
            equipment_value: 0,
            flash: 0.0,
            fov: 40,
            team: Team::CounterTerrorist,
            is_crouched: true,
            is_walking: false,
            is_jumping: true,
            is_scoped: true,
            is_defusing: false,
            has_bomb: false,
            has_defuser: false,
            has_helmet: false,
        }
    }

    #[test]
    fn first_person_input_comes_from_tick_store_state() {
        let input = first_person_input_from_state(&state(), true);
        assert_eq!(input.foot, WorldPoint::new(10.0, 20.0, 30.0));
        assert_eq!(input.view, ViewAngles::new(-12.0, 34.0));
        assert_eq!(input.eye_height, 63.5);
        assert!(input.is_crouched);
        assert!(state().is_jumping);
        assert!(input.is_scoped);
        assert_eq!(input.fov, 40);
        assert_eq!(input.punch, [1.5, -2.5]);
        assert!(input.apply_recoil);
        let off = first_person_input_from_state(&state(), false);
        assert!(!off.apply_recoil);
    }

    #[test]
    fn camera_aims_at_the_wanted_player_not_the_first_one() {
        let other = state();
        let mut wanted = state();
        wanted.id = PlayerId::new(Some(76561198000000002), Some(2));
        wanted.position = Some(WorldPoint::new(-900.0, 400.0, 8.0));
        let states = [other, wanted.clone()];
        let subject = camera_subject(Some(&wanted.id), &states);
        for mode in [CameraMode::FirstPerson, CameraMode::Follow] {
            let mut camera = Camera::default();
            camera.set_mode(mode);
            camera.transition = None;
            aim_camera(&mut camera, subject, false);
            assert_eq!((camera.target.x, camera.target.y), (-900.0, 400.0));
        }
        let mut free = Camera::default();
        free.set_mode(CameraMode::Free);
        let before = free.free.position;
        aim_camera(&mut free, subject, false);
        assert_eq!(free.free.position, before);
    }

    #[test]
    fn camera_falls_back_to_a_living_player() {
        let mut dead = state();
        dead.alive = false;
        let mut living = state();
        living.id = PlayerId::new(Some(76561198000000002), Some(2));
        let states = [dead.clone(), living.clone()];
        assert_eq!(camera_subject(None, &states).unwrap().id, living.id);
        assert_eq!(camera_subject(Some(&dead.id), &states).unwrap().id, dead.id);
        assert!(camera_subject(None, &[dead]).is_none());
    }

    #[test]
    fn the_last_view_of_a_dead_player_stays() {
        let mut store = super::a2_action_tests::one_player_store();
        let player = &mut store.players[0];
        player.eye[600] = [5.0, 80.0];
        player.alive[601..700].fill(false);
        player.eye[601..700].fill([-89.0, 10.0]);
        let id = player.id.clone();
        let seen = |tick| last_seen(&store, store.player_row(&id, tick).unwrap());
        assert_eq!((seen(650).tick, seen(650).view.yaw), (Tick(600), 80.0));
        assert_eq!(seen(700).tick, Tick(700));
        store.players[0].alive.fill(false);
        assert_eq!(store.last_living_tick(&id, 650), None);
        assert_eq!(store.last_living_tick(&id, 5000), None);
    }

    #[test]
    fn follow_angle_persists_during_playback() {
        let mut camera = Camera::default();
        camera.set_mode(CameraMode::Follow);
        camera.transition = None;
        camera.yaw_deg = 123.0;
        camera.pitch_deg = -27.0;
        camera.distance = 420.0;
        for i in 0..100 {
            let target = Some(WorldPoint::new(i as f32, i as f32 * 1.5, 12.0));
            DemoSightApp::sync_follow_camera_pose(&mut camera, target, 1.0 / 64.0);
            assert_eq!(camera.yaw_deg, 123.0);
            assert_eq!(camera.pitch_deg, -27.0);
            assert_eq!(camera.distance, 420.0);
        }
        camera.zoom(0.5);
        assert_eq!(camera.distance, 210.0);
        assert_eq!(camera.effective_distance, 560.0);
    }

    #[test]
    fn camera_mode_switch_starts_transition_once() {
        let mut camera = Camera::default();
        camera.set_mode(CameraMode::Follow);
        assert!(camera.transition.is_some());
        camera.update_transition(0.1);
        camera.update_transition(0.1);
        assert!(camera.transition.is_none());
        camera.set_mode(CameraMode::Follow);
        assert!(camera.transition.is_none());
    }
}

#[cfg(test)]
mod a5_model_animation_tests {

    #[test]
    fn ct_uses_ct_model_id_and_t_uses_t_model_id() {
        // Mirror the deterministic model-id rule used by update_scene_actors: team prefix
        // plus the selected team model set, so CT and T never share a skin cache slot.
        let ct = demosight_assets::model::select_model(
            demosight_assets::model::AgentTeam::CounterTerrorist,
            None,
            |p| demosight_assets::model::CT_TEAM_MODELS.contains(&p),
        );
        let t = demosight_assets::model::select_model(
            demosight_assets::model::AgentTeam::Terrorist,
            None,
            |p| demosight_assets::model::T_TEAM_MODELS.contains(&p),
        );
        let ct_path = ct.selected.expect("ct model").path;
        let t_path = t.selected.expect("t model").path;
        assert!(ct_path.contains("ctm_"));
        assert!(t_path.contains("tm_"));
        let ct_id = format!("ct:{ct_path}");
        let t_id = format!("t:{t_path}");
        assert_ne!(ct_id, t_id);
    }

    #[test]
    fn ct_and_t_selection_fallback_records_diagnostics() {
        let missing_ct = demosight_assets::model::select_model(
            demosight_assets::model::AgentTeam::CounterTerrorist,
            Some("characters/models/custom/broken.vmdl_c"),
            |p| demosight_assets::model::T_TEAM_MODELS.contains(&p),
        );
        assert!(missing_ct.used_fallback);
        assert_eq!(
            missing_ct.selected.unwrap().source,
            demosight_assets::model::ModelSource::OpposingTeamFallback
        );
        assert!(!missing_ct.diagnostics.is_empty());
    }
}

#[cfg(test)]
mod t3_model_upload_tests {
    use super::*;

    fn fake_weapon(session: u64, name: &str) -> PendingModelUpload {
        PendingModelUpload::Weapon {
            session_id: SessionId(session),
            model_id: format!("weapon:{name}"),
            prepared: Box::new(demosight_render3d::PreparedAgentModel::from_glb(&[], name)),
            held: Box::new(HeldWeapon {
                grip: demosight_assets::animation::Affine3::IDENTITY,
                skeleton: None,
                clips: demosight_assets::weapons::FirstPersonClips::default(),
            }),
        }
    }

    #[test]
    fn take_next_pending_upload_skips_stale_sessions_and_pops_one() {
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(fake_weapon(1, "stale_a"));
        queue.push_back(fake_weapon(2, "current_a"));
        queue.push_back(fake_weapon(2, "current_b"));

        let first = take_next_pending_upload(&mut queue, Some(SessionId(2)));
        assert!(matches!(
            first,
            Some(PendingModelUpload::Weapon { model_id, .. }) if model_id == "weapon:current_a"
        ));
        assert_eq!(queue.len(), 1);

        let second = take_next_pending_upload(&mut queue, Some(SessionId(2)));
        assert!(matches!(
            second,
            Some(PendingModelUpload::Weapon { model_id, .. }) if model_id == "weapon:current_b"
        ));
        assert!(queue.is_empty());
        assert!(take_next_pending_upload(&mut queue, Some(SessionId(2))).is_none());
    }
}

#[cfg(test)]
mod fullscreen_layout_tests {
    use super::*;
    use demosight_platform::window::{WindowLayouts, WindowPlacement, load_window_layouts_text};
    use std::time::Duration;

    #[test]
    fn a_player_in_a_test_never_saves_into_the_users_folder() {
        let mut app = DemoSightApp::new(&eframe::CreationContext::_new_kittest(
            egui::Context::default(),
        ));
        let tests =
            std::env::temp_dir().join(format!("demosight-app-tests-{}", std::process::id()));
        assert_eq!(demosight_platform::app_data_dir(), tests);
        app.set_hotkeys_enabled(false);
        assert!(tests.join("b1-settings.json").exists());
    }

    #[test]
    fn closing_the_window_keeps_what_the_open_settings_sheet_changed() {
        let mut app = DemoSightApp::new(&eframe::CreationContext::_new_kittest(
            egui::Context::default(),
        ));
        app.set_hotkeys_enabled(false);
        let _ = std::fs::remove_file(crate::audio_settings::audio_settings_path());
        app.review.settings = Some(Default::default());
        eframe::App::on_exit(&mut app);
        assert!(crate::audio_settings::audio_settings_path().exists());
        assert!(app.review.settings.is_none());
    }

    #[test]
    fn fullscreen_never_overwrites_saved_window_layout() {
        let dir = std::env::temp_dir().join(format!(
            "otto-t1-fullscreen-layout-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout_path = dir.join("window-layout.json");

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = DemoSightApp::new(&cc);
        app.set_hotkeys_enabled(false);
        app.window_controller = crate::window_controller::WindowController::new(
            WindowLayouts::default(),
            layout_path.clone(),
        );
        app.window_sync_done = true;

        let normal = WindowPlacement::new(100, 80, 1480, 900);
        let fullscreen_rect = WindowPlacement::new(0, 0, 2560, 1440);
        let t0 = Instant::now();

        app.sync_live_window_placement(Some(normal), false, t0);
        app.window_controller.flush(t0);
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        // Request entering fullscreen: transition frame still reports native_fullscreen = false.
        app.set_fullscreen(true);
        app.sync_live_window_placement(Some(fullscreen_rect), false, t0 + Duration::from_secs(1));
        app.window_controller.flush(t0 + Duration::from_secs(1));
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        // Active fullscreen frame.
        app.sync_live_window_placement(Some(fullscreen_rect), true, t0 + Duration::from_secs(2));
        app.window_controller.flush(t0 + Duration::from_secs(2));
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        // Request exiting fullscreen: transition frame still reports native_fullscreen = true.
        app.set_fullscreen(false);
        app.sync_live_window_placement(Some(fullscreen_rect), true, t0 + Duration::from_secs(3));
        app.window_controller.flush(t0 + Duration::from_secs(3));
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        let loaded =
            load_window_layouts_text(&std::fs::read_to_string(&layout_path).unwrap(), None);
        assert_eq!(loaded.layouts.normal, Some(normal));

        // After exit completes, ordinary geometry updates resume.
        let resized = WindowPlacement::new(120, 90, 1500, 920);
        app.sync_live_window_placement(Some(resized), false, t0 + Duration::from_secs(4));
        app.window_controller.flush(t0 + Duration::from_secs(4));
        assert_eq!(app.window_controller.layouts().normal, Some(resized));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
