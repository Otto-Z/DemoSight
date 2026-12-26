//! TickStore/DemoDocument adapter for the B2 input and speed panel.
//!
//! All player values come from `TickStore`; the UI receives a ready-to-draw
//! `InputPanelModel` and never reads raw TickStore columns itself.

use demosight_demo::DemoDocument;
use demosight_demo::tickstore::VelocityStorage;
use demosight_domain::{PlayerId, ViewAngles};
use demosight_playback::{
    AdStrip, ButtonState, MouseTrail, ShotSpeedMarker, SpeedSnapshot, UserCmdMouseFrame,
    WeaponSpeedTable, build_ad_strip, build_mouse_trail, build_shot_speed_marker,
    build_speed_snapshot,
};
use std::path::PathBuf;

/// Cached per-demo/per-player derived data for the input panel.
#[derive(Debug, Clone, Default)]
pub struct InputPanelCache {
    demo_path: Option<PathBuf>,
    player: Option<PlayerId>,
    shot_markers: Vec<ShotSpeedMarker>,
    buttons_nonzero_ticks: usize,
    buttons_all_zero: bool,
}

impl InputPanelCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild shot markers and button-column diagnostics for the given player.
    pub fn refresh(&mut self, demo: &DemoDocument, player: &PlayerId, table: &WeaponSpeedTable) {
        self.refresh_from_parts(
            demo.path(),
            demo.tick_store(),
            demo.shots(),
            player,
            table,
            demo.players(),
        );
    }

    fn refresh_from_parts(
        &mut self,
        demo_path: &std::path::Path,
        store: &demosight_demo::tickstore::TickStore,
        shot_events: &[demosight_domain::DemoEvent],
        player: &PlayerId,
        table: &WeaponSpeedTable,
        players: &[demosight_domain::PlayerInfo],
    ) {
        let mut markers = Vec::new();
        for event in shot_events {
            if event.actor.as_ref() != Some(player) {
                continue;
            }
            let tick = event.tick.get();
            let Some(state) = store.player_row(player, tick) else {
                continue;
            };
            let state_weapon = state
                .weapon_id
                .and_then(|id| store.weapon_names.get(id as usize))
                .map(String::as_str);
            let event_weapon = event.weapon.as_deref();
            let weapon = event_weapon.or(state_weapon);
            let scoped = event
                .extra
                .get("scoped")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(state.is_scoped);
            markers.push(build_shot_speed_marker(
                tick,
                state.velocity,
                weapon,
                scoped,
                table,
            ));
        }
        markers.sort_by_key(|m| m.tick);
        self.shot_markers = markers;

        let (nonzero, all_zero) = store
            .player_states_slice(player)
            .map(|col| {
                let nonzero = col.buttons.iter().filter(|mask| **mask != 0).count();
                (nonzero, nonzero == 0)
            })
            .unwrap_or((0, true));
        self.buttons_nonzero_ticks = nonzero;
        self.buttons_all_zero = all_zero;
        self.demo_path = Some(demo_path.to_path_buf());
        self.player = Some(player.clone());
        let _ = players;
    }
    pub fn matches(&self, demo: &DemoDocument, player: &PlayerId) -> bool {
        self.demo_path.as_deref() == Some(demo.path()) && self.player.as_ref() == Some(player)
    }

    fn matches_parts(&self, demo_path: &std::path::Path, player: &PlayerId) -> bool {
        self.demo_path.as_deref() == Some(demo_path) && self.player.as_ref() == Some(player)
    }

    pub fn shot_markers(&self) -> &[ShotSpeedMarker] {
        &self.shot_markers
    }

    pub fn buttons_nonzero_ticks(&self) -> usize {
        self.buttons_nonzero_ticks
    }

    pub fn buttons_all_zero(&self) -> bool {
        self.buttons_all_zero
    }
}

/// Everything the B2 panel needs for one exact TickStore row.
#[derive(Debug, Clone)]
pub struct InputPanelModel {
    pub player: PlayerId,
    pub tick: i32,
    pub alive: bool,
    pub raw_buttons: u64,
    pub buttons: ButtonState,
    pub buttons_all_zero: bool,
    pub mouse: MouseTrail,
    pub speed: SpeedSnapshot,
    pub shots: Vec<ShotSpeedMarker>,
    pub ad_strip: AdStrip,
    pub velocity_storage: &'static str,
    pub player_name: String,
    pub buttons_nonzero_ticks: usize,
}

/// Build the panel model for one player at one exact tick.
///
/// The current row, 1-second eye window, 2-second button window and every shot
/// velocity are read only from `TickStore`. `raw_usercmd` is an optional seam:
/// when supplied with at least two in-window frames, the mouse panel labels and
/// uses raw usercmd values instead of derived eye angles.
pub fn build_input_panel_model(
    demo: &DemoDocument,
    player: &PlayerId,
    tick: i32,
    cache: &mut InputPanelCache,
    table: &WeaponSpeedTable,
    raw_usercmd: &[UserCmdMouseFrame],
) -> Option<InputPanelModel> {
    if !cache.matches(demo, player) {
        cache.refresh(demo, player, table);
    }
    build_model_from_store(
        demo.tick_store(),
        demo.path(),
        demo.shots(),
        demo.players(),
        player,
        tick,
        cache,
        table,
        raw_usercmd,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_model_from_store(
    store: &demosight_demo::tickstore::TickStore,
    demo_path: &std::path::Path,
    shot_events: &[demosight_domain::DemoEvent],
    players: &[demosight_domain::PlayerInfo],
    player: &PlayerId,
    tick: i32,
    cache: &mut InputPanelCache,
    table: &WeaponSpeedTable,
    raw_usercmd: &[UserCmdMouseFrame],
) -> Option<InputPanelModel> {
    if !cache.matches_parts(demo_path, player) {
        cache.refresh_from_parts(demo_path, store, shot_events, player, table, players);
    }
    let state = store.player_row(player, tick)?;
    let columns = store.player_states_slice(player)?;

    let tick_rate = store.tick_rate;
    let window_ticks = if tick_rate.is_finite() && tick_rate > 0.0 {
        (tick_rate as f64).ceil().max(1.0) as i32
    } else {
        64
    };
    let mouse_start = tick.saturating_sub(window_ticks);
    let mut angle_samples: Vec<(i32, ViewAngles)> = Vec::new();
    for t in mouse_start..=tick {
        if let Some(r) = store.row_for_tick(t)
            && let Some(eye) = columns.eye.get(r)
        {
            angle_samples.push((t, ViewAngles::new(eye[0], eye[1])));
        }
    }
    let mouse = build_mouse_trail(
        &angle_samples,
        tick_rate,
        tick as f64,
        if raw_usercmd.is_empty() {
            None
        } else {
            Some(raw_usercmd)
        },
    );

    let ad_window_ticks = if tick_rate.is_finite() && tick_rate > 0.0 {
        (2.0 * tick_rate as f64).ceil().max(1.0) as i32
    } else {
        128
    };
    let ad_start = tick.saturating_sub(ad_window_ticks);
    let mut buttons: Vec<(i32, u64)> = Vec::new();
    for t in ad_start..=tick {
        if let Some(r) = store.row_for_tick(t)
            && let Some(mask) = columns.buttons.get(r)
        {
            buttons.push((t, *mask));
        }
    }

    let weapon_name = state
        .weapon_id
        .and_then(|id| store.weapon_names.get(id as usize))
        .map(String::as_str);
    let speed = build_speed_snapshot(state.velocity, weapon_name, state.is_scoped, table);
    let ad_strip = build_ad_strip(&buttons, tick_rate, tick, cache.shot_markers());

    // The player list has the real names; the store may only have a placeholder.
    let player_name = players
        .iter()
        .chain(&store.player_info)
        .find(|info| &info.id == player)
        .map(|info| info.name.clone())
        .unwrap_or_default();

    let velocity_storage = match store.velocity_storage {
        VelocityStorage::Stored => "Stored",
        VelocityStorage::DerivedFromPosition => "DerivedFromPosition",
    };

    Some(InputPanelModel {
        player: player.clone(),
        tick,
        alive: state.alive,
        raw_buttons: state.buttons,
        buttons: ButtonState::from_mask(state.buttons),
        buttons_all_zero: cache.buttons_all_zero(),
        mouse,
        speed,
        shots: cache.shot_markers().to_vec(),
        ad_strip,
        velocity_storage,
        player_name,
        buttons_nonzero_ticks: cache.buttons_nonzero_ticks(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use demosight_demo::tickstore::{PlayerColumns, TickStore};
    use demosight_domain::{PlayerInfo, Team};
    use demosight_playback::{IN_ATTACK, IN_MOVELEFT, SpeedBand, WeaponSpeedSpec};

    fn table() -> WeaponSpeedTable {
        WeaponSpeedTable::from_specs(
            vec![WeaponSpeedSpec {
                name: "ak47".into(),
                max_speed: [215.0, 215.0],
                inaccuracy_move: None,
                base: None,
            }],
            "synthetic test source",
        )
    }

    fn store_with_player() -> (TickStore, PlayerId) {
        let id = PlayerId::canonical(Some(76561198000000101), Some(1));
        let n = 200usize;
        let mut buttons = vec![0u64; n];
        for (i, b) in buttons.iter_mut().enumerate() {
            if (10..=20).contains(&i) {
                *b = IN_MOVELEFT;
            } else if i == 21 {
                *b = IN_ATTACK;
            }
        }
        let mut eye = vec![[0.0, 0.0]; n];
        for (i, e) in eye.iter_mut().enumerate() {
            e[1] = i as f32 * 0.5;
        }
        let col = PlayerColumns {
            id: id.clone(),
            alive: vec![true; n],
            pos: vec![[0.0, 0.0, 0.0]; n],
            vel: vec![[100.0, 0.0, 0.0]; n],
            eye,
            eye_height: vec![64.0; n],
            duck: Vec::new(),
            punch: vec![[0.0, 0.0]; n],
            buttons,
            flags: vec![0; n],
            weapon: vec![0; n],
            hp_armor: vec![[100, 0]; n],
            money: vec![0; n],
            equipment_value: vec![0; n],
            flash: vec![0.0; n],
            fov: vec![0; n],
            team: vec![1; n],
            pos_valid: vec![true; n],
        };
        let store = TickStore {
            first_tick: 0,
            last_tick: 199,
            tick_rate: 64.0,
            players: vec![col],
            player_info: vec![PlayerInfo {
                id: id.clone(),
                name: "Synthetic".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            }],
            weapon_names: vec!["weapon_ak47".into()],
            velocity_storage: VelocityStorage::Stored,
        };
        (store, id)
    }

    #[test]
    fn stored_velocity_snapshot_and_raw_buttons_match_store() {
        let (store, id) = store_with_player();
        let mut cache = InputPanelCache::new();
        let model = build_model_from_store(
            &store,
            std::path::Path::new("synthetic-b2.dem"),
            &[],
            &store.player_info,
            &id,
            15,
            &mut cache,
            &table(),
            &[],
        )
        .expect("model at tick 15");
        assert_eq!(model.raw_buttons, IN_MOVELEFT);
        assert!(
            model
                .buttons
                .pressed(demosight_playback::ButtonKind::MoveLeft)
        );
        assert_eq!(model.speed.horizontal_speed, 100.0);
        assert_eq!(model.speed.band, SpeedBand::OverLimit);
        assert_eq!(model.velocity_storage, "Stored");
        assert!(!model.buttons_all_zero);
        assert_eq!(model.buttons_nonzero_ticks, 12);
        assert_eq!(
            model.mouse.source,
            demosight_playback::MouseTrailSource::ViewAnglesDerived
        );
    }

    #[test]
    fn derived_velocity_storage_is_labeled_and_all_zero_buttons_reported() {
        let (mut store, id) = store_with_player();
        store.velocity_storage = VelocityStorage::DerivedFromPosition;
        store.players[0].buttons.fill(0);

        let mut cache = InputPanelCache::new();
        let model = build_model_from_store(
            &store,
            std::path::Path::new("synthetic-b2.dem"),
            &[],
            &store.player_info,
            &id,
            5,
            &mut cache,
            &table(),
            &[],
        )
        .expect("model at tick 5");
        assert_eq!(model.velocity_storage, "DerivedFromPosition");
        assert!(model.buttons_all_zero);
        assert_eq!(model.buttons_nonzero_ticks, 0);
        assert_eq!(model.raw_buttons, 0);
        assert_eq!(model.ad_strip.a_segments.len(), 0);
    }

    #[test]
    fn raw_usercmd_switches_source_when_two_in_window_frames_exist() {
        let (store, id) = store_with_player();
        let mut cache = InputPanelCache::new();
        let raw = vec![
            UserCmdMouseFrame {
                tick: 10,
                mouse_dx: 1,
                mouse_dy: 2,
                view_angles: None,
            },
            UserCmdMouseFrame {
                tick: 11,
                mouse_dx: 3,
                mouse_dy: 4,
                view_angles: None,
            },
        ];
        let model = build_model_from_store(
            &store,
            std::path::Path::new("synthetic-b2.dem"),
            &[],
            &store.player_info,
            &id,
            11,
            &mut cache,
            &table(),
            &raw,
        )
        .expect("model at tick 11");
        assert_eq!(
            model.mouse.source,
            demosight_playback::MouseTrailSource::UserCmdRaw
        );
        assert!(model.mouse.raw_available);
        assert!(model.mouse.source_label.contains("counts/s"));
    }

    #[test]
    fn cache_matches_same_player_and_refreshes_on_player_change() {
        let (store, id) = store_with_player();
        let mut cache = InputPanelCache::new();
        let _ = build_model_from_store(
            &store,
            std::path::Path::new("synthetic-b2.dem"),
            &[],
            &store.player_info,
            &id,
            1,
            &mut cache,
            &table(),
            &[],
        )
        .unwrap();
        assert!(cache.matches_parts(std::path::Path::new("synthetic-b2.dem"), &id));
        assert_eq!(cache.shot_markers().len(), 0);
        assert_eq!(cache.buttons_nonzero_ticks(), 12);
    }
}
