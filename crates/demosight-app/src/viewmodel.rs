//! First-person viewmodel state (D2): pure data derived from the local player's TickStore
//! projection and the shared animation event timeline. No UI/GPU logic lives here.

use demosight_assets::animation::{BodyAction, NmClip};
use demosight_assets::model::WeaponKind;
use demosight_assets::weapons::{FirstPersonClip, FirstPersonClips};
use demosight_demo::fields::flags;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{DemoEvent, PlayerId, WorldPoint};
use demosight_render3d::camera::ViewmodelAnchors as Anchors;

#[derive(Clone, Debug, PartialEq)]
pub struct ViewModelState {
    pub weapon_kind: WeaponKind,
    pub arms_model_id: String,
    pub weapon_model_id: String,
    pub anchors: Anchors,
    pub fire_phase: f32,
    pub reload_phase: f32,
    pub switch_phase: f32,
    pub throw_phase: f32,
    pub crouch_offset: f32,
    pub approximate: bool,
}

impl Default for ViewModelState {
    fn default() -> Self {
        Self {
            weapon_kind: WeaponKind::Other,
            arms_model_id: "procedural:arms".to_string(),
            weapon_model_id: "procedural:weapon".to_string(),
            anchors: viewmodel_anchors_at(WorldPoint::ZERO, 0.0),
            fire_phase: 0.0,
            reload_phase: 0.0,
            switch_phase: 0.0,
            throw_phase: 0.0,
            crouch_offset: 0.0,
            approximate: true,
        }
    }
}

impl ViewModelState {
    /// Combined visual offsets for the renderer: fire recoil kicks the weapon back/up,
    /// reload dips it downward, switch slides it in, throw swings it across, crouch lowers it.
    pub fn offsets(&self) -> ViewModelOffsets {
        let fire = (self.fire_phase * std::f32::consts::PI).sin();
        let reload = (self.reload_phase * std::f32::consts::PI).sin();
        let switch = (self.switch_phase * std::f32::consts::PI).sin();
        let throw = (self.throw_phase * std::f32::consts::PI).sin();
        ViewModelOffsets {
            kick_back: fire * 1.2,
            kick_up: fire * 0.6,
            reload_down: reload * 4.5,
            reload_roll_deg: reload * 28.0,
            switch_in: switch * 4.0,
            throw_swing: throw * 3.0,
            crouch_down: self.crouch_offset * 0.25,
        }
    }

    /// Stable phase cursor for a one-shot style state: phase advances over `duration_ticks`
    /// from `start_tick` and clamps to 0 after completion.
    pub fn phase_at(start_tick: f32, tick: f32, duration_ticks: f32) -> f32 {
        if !start_tick.is_finite() || !tick.is_finite() || !duration_ticks.is_finite() {
            return 0.0;
        }
        if duration_ticks <= 0.0 || tick < start_tick {
            return 0.0;
        }
        ((tick - start_tick) / duration_ticks).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewModelOffsets {
    pub kick_back: f32,
    pub kick_up: f32,
    pub reload_down: f32,
    pub reload_roll_deg: f32,
    pub switch_in: f32,
    pub throw_swing: f32,
    pub crouch_down: f32,
}

/// When a player last did what their arms show, in ticks. It is read from the demo at
/// any tick, so it is the same whether that tick was played up to or jumped to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeaponActions {
    /// The weapon was taken into the hands.
    pub draw: Option<f32>,
    pub reload: Option<f32>,
    pub shot: Option<f32>,
}

impl WeaponActions {
    /// `shots` are in the order of their ticks.
    pub fn at(store: &TickStore, shots: &[DemoEvent], player: &PlayerId, tick: f64) -> Self {
        /// Every clip is shorter.
        const LONGEST_SECONDS: f32 = 10.0;
        // The held weapon also is the one of the nearest tick.
        let now = tick.round() as i32;
        let (Some(column), Some(row)) =
            (store.player_states_slice(player), store.row_for_tick(now))
        else {
            return Self::default();
        };
        let oldest = row.saturating_sub((LONGEST_SECONDS * store.tick_rate) as usize);
        let tick_of = |row: usize| store.first_tick + row as i32;
        // The tick since when `holds` is true, unless that is too long ago to matter.
        let since = |holds: &dyn Fn(usize) -> bool| {
            let rows = (oldest..=row).rev().take_while(|row| holds(*row)).count();
            (rows > 0 && rows <= row - oldest).then(|| tick_of(row + 1 - rows))
        };
        let weapon = column.weapon.get(row);
        let draw = since(&|row| {
            column.weapon.get(row) == weapon && column.alive.get(row).copied().unwrap_or(false)
        });
        let reload = since(&|row| {
            column
                .flags
                .get(row)
                .is_some_and(|value| flags::has(*value, flags::RELOADING))
        });
        let first = draw.unwrap_or(tick_of(oldest));
        let shot = shots[..shots.partition_point(|shot| shot.tick.get() <= now)]
            .iter()
            .rev()
            .take_while(|shot| shot.tick.get() >= first)
            .find(|shot| shot.actor.as_ref() == Some(player))
            .map(|shot| shot.tick.get());
        let ticks = |start: Option<i32>| start.map(|start| (start as f32).min(tick as f32));
        Self {
            draw: ticks(draw),
            reload: ticks(reload),
            shot: ticks(shot),
        }
    }
}

/// The first-person clip that plays at `tick`, and how many seconds into it. The latest action
/// shows until its clip ends; after that the weapon is held still.
pub fn first_person_clip<'a>(
    clips: &'a FirstPersonClips,
    actions: &WeaponActions,
    tick: f32,
    tick_rate: f32,
) -> Option<(&'a FirstPersonClip, f32)> {
    let seconds_since = |start: f32| (tick - start) / tick_rate.max(1.0);
    [
        (&clips.shoot, actions.shot),
        (&clips.reload, actions.reload),
        (&clips.draw, actions.draw),
    ]
    .into_iter()
    .filter_map(|(clip, start)| Some((clip.as_ref()?, seconds_since(start?))))
    .filter(|(_, seconds)| *seconds >= 0.0)
    .min_by(|(_, a), (_, b)| a.total_cmp(b))
    .filter(|(clip, seconds)| *seconds < clip.arms.duration)
    .or_else(|| clips.idle.as_ref().map(|clip| (clip, 0.0)))
}

/// What the upper body does at `tick`, seen from outside. `clip` finds the third-person clip of
/// an action, such as `shoot`, for the kind of weapon in the player's hands.
pub fn body_action<'a>(
    kind: WeaponKind,
    clip: impl Fn(&str) -> Option<&'a NmClip>,
    actions: &WeaponActions,
    tick: f32,
    tick_rate: f32,
) -> Option<BodyAction<'a>> {
    let seconds_since = |start: f32| (tick - start) / tick_rate.max(1.0);
    let shot = actions.shot.map(seconds_since);
    let reload = actions.reload.map(seconds_since);
    // Whatever began last.
    let is_shot = match (shot, reload) {
        (Some(shot), Some(reload)) => shot <= reload,
        (shot, _) => shot.is_some(),
    };
    let (clip, seconds) = if is_shot {
        (clip("shoot")?, shot?)
    } else {
        (clip("reload")?, reload?)
    };
    if !(0.0..clip.duration).contains(&seconds) {
        return None;
    }
    let is_gun = !matches!(
        kind,
        WeaponKind::Knife | WeaponKind::Grenade | WeaponKind::C4
    );
    match (is_gun, is_shot) {
        (true, true) => Some(BodyAction::Shake(clip, seconds)),
        (false, false) => None,
        _ => Some(BodyAction::Perform(clip, seconds)),
    }
}

pub fn arms_model_id_for(kind: WeaponKind) -> String {
    match kind {
        WeaponKind::C4 => "procedural:arms:c4".to_string(),
        WeaponKind::Grenade => "procedural:arms:grenade".to_string(),
        WeaponKind::Knife => "procedural:arms:knife".to_string(),
        _ => "procedural:arms:rifle".to_string(),
    }
}

pub fn weapon_model_id_for(kind: WeaponKind) -> String {
    format!("procedural:viewmodel:{}", kind.label())
}

/// Build approximate default first-person anchors from a world-space eye/forward basis.
/// Uses only `WorldPoint` arithmetic plus `ViewAngles::forward/right_xy` from demosight-domain.
/// The values are intentionally approximate and marked by `ViewModelState::approximate`.
pub fn viewmodel_anchors_at(eye: WorldPoint, _pitch_yaw_unused: f32) -> Anchors {
    let right = WorldPoint::new(1.0, 0.0, 0.0);
    let forward = WorldPoint::new(0.0, 1.0, 0.0);
    let at = |fwd: f32, r: f32, down: f32| {
        WorldPoint::new(
            eye.x + forward.x * fwd + right.x * r,
            eye.y + forward.y * fwd + right.y * r,
            eye.z - down,
        )
    };
    Anchors {
        right_hand: at(8.0, 6.0, -10.0),
        left_hand: at(8.0, -6.0, -10.0),
        weapon: at(12.0, 0.0, -10.0),
        muzzle: at(18.0, 0.0, -12.0),
    }
}

/// Episodes driving the four first-person phases: each is (start_tick, duration_ticks).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewModelPhases {
    pub fire: Option<(f32, f32)>,
    pub reload: Option<(f32, f32)>,
    pub switch: Option<(f32, f32)>,
    pub throw: Option<(f32, f32)>,
}

/// Complete viewmodel input snapshot used by `update_viewmodel`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewModelInput {
    pub weapon_kind: WeaponKind,
    pub anchors: Anchors,
    pub crouched: bool,
    pub tick: f32,
    pub phases: ViewModelPhases,
}

/// Advance first-person phases from the local player's animation one-shot + stance.
/// `fire`, `reload`, `switch`, `throw` are `(start_tick, duration_ticks)` episodes; active
/// episodes produce a 0..1 phase, completed or absent ones return 0 (smoothly retracted).
pub fn update_viewmodel(state: &mut ViewModelState, input: &ViewModelInput) {
    let weapon_kind = input.weapon_kind;
    state.weapon_kind = weapon_kind;
    state.arms_model_id = arms_model_id_for(weapon_kind);
    state.weapon_model_id = weapon_model_id_for(weapon_kind);
    state.anchors = input.anchors;
    state.fire_phase = episode_phase(input.phases.fire, input.tick);
    state.reload_phase = episode_phase(input.phases.reload, input.tick);
    state.switch_phase = episode_phase(input.phases.switch, input.tick);
    state.throw_phase = episode_phase(input.phases.throw, input.tick);
    state.crouch_offset = if input.crouched { 12.0 } else { 0.0 };
    state.approximate = true;
}

fn episode_phase(episode: Option<(f32, f32)>, tick: f32) -> f32 {
    match episode {
        Some((start, duration)) => ViewModelState::phase_at(start, tick, duration),
        None => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_clip(name: &str, duration: f32) -> NmClip {
        NmClip {
            skeleton: String::new(),
            frame_count: 2,
            duration,
            additive: false,
            tracks: Vec::new(),
            source_path: name.into(),
        }
    }

    #[test]
    fn the_body_shoots_and_reloads_with_the_gun_and_only_swings_the_knife() {
        let shoot = test_clip("shoot", 0.4);
        let reload = test_clip("reload", 2.0);
        let actions = WeaponActions {
            draw: Some(0.0),
            reload: Some(640.0),
            shot: Some(630.0),
        };
        let at = |kind, tick| {
            let find = |name: &str| match name {
                "shoot" => Some(&shoot),
                _ => Some(&reload),
            };
            match body_action(kind, find, &actions, tick, 64.0)? {
                BodyAction::Shake(clip, _) => Some(("shake", clip.source_path.as_str())),
                BodyAction::Perform(clip, _) => Some(("perform", clip.source_path.as_str())),
            }
        };
        let rifle = WeaponKind::Rifle;
        assert_eq!(at(rifle, 700.0), Some(("perform", "reload")));
        assert_eq!(at(rifle, 800.0), None);
        assert_eq!(at(WeaponKind::Knife, 700.0), None);
        let actions = WeaponActions {
            shot: Some(650.0),
            ..actions
        };
        let at = |kind, tick| {
            let find = |name: &str| (name == "shoot").then_some(&shoot);
            body_action(kind, find, &actions, tick, 64.0)
        };
        assert!(matches!(at(rifle, 655.0), Some(BodyAction::Shake(..))));
        assert!(matches!(
            at(WeaponKind::Knife, 655.0),
            Some(BodyAction::Perform(..))
        ));
        assert!(at(rifle, 690.0).is_none());
    }

    #[test]
    fn an_action_plays_until_its_clip_ends() {
        let clip = |name: &str, duration| {
            Some(FirstPersonClip {
                arms: test_clip(name, duration),
                weapon: None,
            })
        };
        let clips = FirstPersonClips {
            idle: clip("idle", 0.0),
            draw: None,
            reload: clip("reload", 2.0),
            shoot: clip("shoot", 0.5),
        };
        let actions = WeaponActions {
            shot: Some(640.0),
            draw: Some(640.0),
            reload: Some(700.0),
        };
        let at = |tick| {
            let (clip, seconds) = first_person_clip(&clips, &actions, tick, 64.0).unwrap();
            (clip.arms.source_path.clone(), seconds)
        };
        assert_eq!(at(656.0), ("shoot".into(), 0.25));
        assert_eq!(at(672.0), ("idle".into(), 0.0));
        assert_eq!(at(639.0), ("idle".into(), 0.0));
        assert_eq!(at(732.0), ("reload".into(), 0.5));
        // A shot fired after the reload began is what is seen, and the reload does not resume.
        let actions = WeaponActions {
            shot: Some(720.0),
            ..actions
        };
        let at = |tick| {
            let (clip, _) = first_person_clip(&clips, &actions, tick, 64.0).unwrap();
            clip.arms.source_path.clone()
        };
        assert_eq!(at(732.0), "shoot");
        assert_eq!(at(760.0), "idle");
    }

    #[test]
    fn actions_are_read_from_the_demo_at_any_tick() {
        let id = PlayerId::canonical(Some(76561198000000001), Some(1));
        let ticks = 1000;
        let mut column = demosight_demo::tickstore::PlayerColumns {
            id: id.clone(),
            alive: vec![true; ticks],
            weapon: vec![0; ticks],
            flags: vec![0; ticks],
            ..Default::default()
        };
        column.weapon[800..].fill(1);
        column.flags[850..900].fill(flags::RELOADING);
        let store = TickStore {
            first_tick: 100,
            last_tick: 1099,
            tick_rate: 64.0,
            players: vec![column],
            player_info: Vec::new(),
            weapon_names: Vec::new(),
            velocity_storage: demosight_demo::tickstore::VelocityStorage::DerivedFromPosition,
        };
        let shot = |tick, player: &PlayerId| DemoEvent {
            tick: demosight_domain::Tick(tick),
            actor: Some(player.clone()),
            ..Default::default()
        };
        let other = PlayerId::canonical(Some(76561198000000002), Some(2));
        let shots = [shot(890, &id), shot(920, &id), shot(930, &other)];
        let at = |tick| {
            let found = WeaponActions::at(&store, &shots, &id, tick);
            (found.draw, found.reload, found.shot)
        };
        assert_eq!(at(895.0), (None, None, Some(890.0)));
        // The shot was fired with the weapon that has been put away since.
        assert_eq!(at(910.0), (Some(900.0), None, None));
        assert_eq!(at(940.5), (Some(900.0), None, Some(920.0)));
        assert_eq!(at(960.0), (Some(900.0), Some(950.0), Some(920.0)));
        assert_eq!(at(899.75).0, Some(899.75));
        assert_eq!(at(1000.0).1, None);
        assert_eq!(at(5000.0), (None, None, None));
    }

    #[test]
    fn default_viewmodel_anchors_are_ordered_and_finite() {
        let anchors = viewmodel_anchors_at(WorldPoint::new(10.0, 20.0, 80.0), 0.0);
        assert!(anchors.muzzle.y > anchors.weapon.y);
        assert_eq!(anchors.right_hand.y, anchors.left_hand.y);
        assert!(anchors.right_hand.x > anchors.left_hand.x);
        for p in [
            anchors.right_hand,
            anchors.left_hand,
            anchors.weapon,
            anchors.muzzle,
        ] {
            assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
        }
    }

    #[test]
    fn phases_clamp_and_fire_recoil_is_a_short_pulse() {
        let anchors = viewmodel_anchors_at(WorldPoint::ZERO, 0.0);
        let mut state = ViewModelState::default();
        update_viewmodel(
            &mut state,
            &ViewModelInput {
                weapon_kind: WeaponKind::Rifle,
                anchors,
                crouched: false,
                tick: 10.5,
                phases: ViewModelPhases {
                    fire: Some((10.0, 1.0)),
                    ..ViewModelPhases::default()
                },
            },
        );
        assert!((state.fire_phase - 0.5).abs() < 1e-6);
        let mid = state.offsets();
        assert!(mid.kick_back > 0.0 && mid.kick_up > 0.0);
        update_viewmodel(
            &mut state,
            &ViewModelInput {
                weapon_kind: WeaponKind::Rifle,
                anchors,
                crouched: false,
                tick: 12.0,
                phases: ViewModelPhases {
                    fire: Some((10.0, 1.0)),
                    ..ViewModelPhases::default()
                },
            },
        );
        assert_eq!(state.fire_phase, 1.0);
        assert!(state.offsets().kick_back.abs() < 1e-5);
    }

    #[test]
    fn reload_switch_throw_and_crouch_offsets_are_independent() {
        let anchors = viewmodel_anchors_at(WorldPoint::ZERO, 0.0);
        let mut state = ViewModelState::default();
        update_viewmodel(
            &mut state,
            &ViewModelInput {
                weapon_kind: WeaponKind::Pistol,
                anchors,
                crouched: true,
                tick: 20.5,
                phases: ViewModelPhases {
                    reload: Some((20.0, 1.0)),
                    switch: Some((20.0, 2.0)),
                    throw: Some((20.0, 4.0)),
                    fire: None,
                },
            },
        );
        assert!((state.reload_phase - 0.5).abs() < 1e-6);
        assert!((state.switch_phase - 0.25).abs() < 1e-6);
        assert!((state.throw_phase - 0.125).abs() < 1e-6);
        assert_eq!(state.crouch_offset, 12.0);
        let offsets = state.offsets();
        assert!(offsets.reload_down > 0.0);
        assert!(offsets.reload_roll_deg > 0.0);
        assert!(offsets.switch_in > 0.0);
        assert!(offsets.throw_swing > 0.0);
        assert!(offsets.crouch_down > 0.0);
        assert_eq!(state.weapon_kind, WeaponKind::Pistol);
        assert!(state.weapon_model_id.contains("pistol"));
    }

    #[test]
    fn invalid_phases_are_rejected_without_nan() {
        let mut state = ViewModelState::default();
        update_viewmodel(
            &mut state,
            &ViewModelInput {
                weapon_kind: WeaponKind::Knife,
                anchors: viewmodel_anchors_at(WorldPoint::ZERO, 0.0),
                crouched: false,
                tick: f32::NAN,
                phases: ViewModelPhases {
                    fire: Some((f32::NAN, 1.0)),
                    reload: Some((0.0, f32::INFINITY)),
                    switch: Some((5.0, 1.0)),
                    throw: None,
                },
            },
        );
        assert_eq!(state.fire_phase, 0.0);
        assert_eq!(state.reload_phase, 0.0);
        assert_eq!(state.switch_phase, 0.0);
        assert!(state.offsets().kick_back.is_finite());
        assert_eq!(ViewModelState::phase_at(0.0, -2.0, 1.0), 0.0);
    }
}
