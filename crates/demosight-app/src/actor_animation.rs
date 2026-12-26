//! Pure-data per-player animation state and event timeline for D2.
//!
//! Everything here is derived from `TickStore` columns / projections and the already
//! deduplicated `DemoDocument` events; it never reads the CS2 process or parses demos.

use demosight_assets::animation::{ClipDemand, LocomotionWeights, locomotion_weights, smoothstep};
use demosight_assets::model::WeaponKind;
use demosight_demo::DemoDocument;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{EventKind, PlayerId, PlayerSnapshot};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A one-shot animation kind. Priority order: Death > Reload/Throw/Plant > Fire/Switch/Jump/Land.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OneShotKind {
    Fire,
    Reload,
    Switch,
    Throw,
    Plant,
    Jump,
    Land,
    Death,
}

impl OneShotKind {
    pub fn priority(self) -> u8 {
        match self {
            Self::Death => 100,
            Self::Reload | Self::Throw | Self::Plant => 60,
            Self::Fire | Self::Switch => 40,
            Self::Jump | Self::Land => 20,
        }
    }

    pub fn default_duration_ticks(self, tick_rate: f32) -> f32 {
        let rate = if tick_rate.is_finite() && tick_rate > 0.0 {
            tick_rate
        } else {
            64.0
        };
        let seconds = match self {
            Self::Fire => 0.18,
            Self::Reload => 2.4,
            Self::Switch => 0.55,
            Self::Throw => 0.65,
            Self::Plant => 3.2,
            Self::Jump => 0.30,
            Self::Land => 0.22,
            Self::Death => 4.0,
        };
        seconds * rate
    }

    pub fn clip_key(self, weapon: WeaponKind) -> String {
        let prefix = weapon.clip_prefix();
        match self {
            Self::Fire => format!("{prefix}_shoot"),
            Self::Reload => format!("{prefix}_reload"),
            Self::Switch => format!("{prefix}_draw"),
            Self::Throw => "grenade_throw".to_string(),
            Self::Plant => "c4_plant".to_string(),
            Self::Jump => format!("{prefix}_jump"),
            Self::Land => format!("{prefix}_idle"),
            Self::Death => format!("{prefix}_death"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OneShotState {
    pub kind: OneShotKind,
    pub clip_key: String,
    pub start_tick: f32,
    pub duration_ticks: f32,
    pub priority: u8,
    pub fired_this_episode: bool,
}

impl OneShotState {
    pub fn is_active(&self, tick: f32) -> bool {
        tick.is_finite() && tick >= self.start_tick && tick < self.start_tick + self.duration_ticks
    }

    pub fn phase(&self, tick: f32) -> f32 {
        if !tick.is_finite() || self.duration_ticks <= 0.0 {
            return 0.0;
        }
        ((tick - self.start_tick) / self.duration_ticks).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerAnimationState {
    pub player_id: String,
    pub locomotion: LocomotionWeights,
    pub aim_pitch_deg: f32,
    pub aim_weight: f32,
    pub one_shot: Option<OneShotState>,
    pub dead: bool,
    pub airborne: bool,
    pub was_airborne: bool,
    pub last_weapon_id: Option<u16>,
    pub last_weapon_kind: WeaponKind,
    pub reloading: bool,
    pub last_tick: f32,
    pub last_empty: bool,
}

impl PlayerAnimationState {
    pub fn new(player_id: impl Into<String>) -> Self {
        Self {
            player_id: player_id.into(),
            locomotion: LocomotionWeights::default(),
            aim_pitch_deg: 0.0,
            aim_weight: 0.0,
            one_shot: None,
            dead: false,
            airborne: false,
            was_airborne: false,
            last_weapon_id: None,
            last_weapon_kind: WeaponKind::Other,
            reloading: false,
            last_tick: f32::NAN,
            last_empty: true,
        }
    }

    pub fn clear_one_shot(&mut self) {
        self.one_shot = None;
    }

    pub fn active_one_shot(&self, tick: f32) -> Option<&OneShotState> {
        self.one_shot.as_ref().filter(|s| s.is_active(tick))
    }

    /// Current jump/land/death posture. Jump uses a short blend window; landing ramps
    /// down smoothly from 1 to 0; death tilts procedurally toward the ground (no ragdoll).
    pub fn jump_land_posture(&self, tick: f32, tick_rate: f32) -> JumpLandPosture {
        let rate = if tick_rate.is_finite() && tick_rate > 0.0 {
            tick_rate
        } else {
            64.0
        };
        let mut posture = JumpLandPosture {
            airborne: self.airborne && !self.dead,
            landing_blend: 0.0,
            death_fall: 0.0,
            fall_angle_deg: 0.0,
            approximate: false,
        };
        if self.dead {
            posture.approximate = true;
            if let Some(one) = self
                .one_shot
                .as_ref()
                .filter(|s| s.kind == OneShotKind::Death)
            {
                let phase = one.phase(tick).clamp(0.0, 1.0);
                posture.death_fall = smoothstep(0.0, 0.35, phase);
                posture.fall_angle_deg = posture.death_fall * 88.0;
                if one.is_active(tick) {
                    posture.landing_blend = (1.0 - phase).clamp(0.0, 1.0) * 0.5;
                }
            } else {
                posture.death_fall = 1.0;
                posture.fall_angle_deg = 88.0;
            }
            return posture;
        }
        if let Some(one) = self.one_shot.as_ref() {
            match one.kind {
                OneShotKind::Jump => {
                    posture.airborne = true;
                    posture.landing_blend = 0.0;
                    posture.approximate = false;
                }
                OneShotKind::Land => {
                    let phase = one.phase(tick).clamp(0.0, 1.0);
                    posture.landing_blend = ((1.0 - phase) * std::f32::consts::FRAC_PI_2).sin();
                }
                _ => {}
            }
        }
        let _ = rate;
        posture
    }
}

/// Per-player input projected from TickStore and the event set. Constructed by
/// `build_player_inputs` so the state machine is pure and directly unit-testable.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerAnimationInput {
    pub tick: f32,
    pub player_id: String,
    pub weapon_id: Option<u16>,
    pub weapon_name: Option<String>,
    pub speed_hu: f32,
    pub pitch_deg: f32,
    pub crouched: bool,
    pub airborne: bool,
    pub alive: bool,
    pub reloading: bool,
    /// True on a RELOADING false->true rising edge (explicit flag avoids re-triggering).
    pub reload_event: bool,
    pub flash_event: bool,
    pub switch_event: bool,
    pub throw_event: bool,
    pub plant_event: bool,
    pub jump_event: bool,
    pub land_event: bool,
    pub death_event: bool,
}

impl Default for PlayerAnimationInput {
    fn default() -> Self {
        Self {
            tick: 0.0,
            player_id: String::new(),
            weapon_id: None,
            weapon_name: None,
            speed_hu: 0.0,
            pitch_deg: 0.0,
            crouched: false,
            airborne: false,
            alive: true,
            reloading: false,
            reload_event: false,
            flash_event: false,
            switch_event: false,
            throw_event: false,
            plant_event: false,
            jump_event: false,
            land_event: false,
            death_event: false,
        }
    }
}

/// Pose posture requested by the state machine. `fall_angle_deg` is a procedural
/// approximation used only when no death/ragdoll clip is available; `approximate` is
/// always true for death because D2 explicitly does not implement a physical ragdoll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JumpLandPosture {
    pub airborne: bool,
    pub landing_blend: f32,
    pub death_fall: f32,
    pub fall_angle_deg: f32,
    pub approximate: bool,
}

/// Advance the state machine by one tick. Edges are computed from the previous state so
/// repeated frames never re-trigger the same one-shot; higher priority one-shots can
/// interrupt lower-priority ones. Returns `true` when a one-shot was newly triggered.
pub fn step_player_animation(
    state: &mut PlayerAnimationState,
    input: &PlayerAnimationInput,
    tick_rate: f32,
) -> bool {
    let tick = if input.tick.is_finite() {
        input.tick
    } else {
        state.last_tick.max(0.0)
    };
    let weapon_kind = input
        .weapon_name
        .as_deref()
        .map(WeaponKind::from_name)
        .filter(|kind| *kind != WeaponKind::Other)
        .unwrap_or(state.last_weapon_kind);
    state.last_weapon_kind = weapon_kind;
    state.aim_pitch_deg = if input.pitch_deg.is_finite() {
        input.pitch_deg.clamp(-89.0, 89.0)
    } else {
        0.0
    };
    state.aim_weight = smoothstep(
        0.0,
        1.0,
        (1.0 - state.locomotion.run * 0.25).clamp(0.0, 1.0),
    );

    if !input.alive {
        // Death is a terminal state until a respawn (alive -> true) resets it.
        if !state.dead || input.death_event && state.one_shot.is_none() {
            state.dead = true;
            state.locomotion = LocomotionWeights {
                crouch_idle: 1.0,
                ..LocomotionWeights::default()
            };
            let death = OneShotState {
                kind: OneShotKind::Death,
                clip_key: OneShotKind::Death.clip_key(weapon_kind),
                start_tick: tick,
                duration_ticks: OneShotKind::Death.default_duration_ticks(tick_rate),
                priority: OneShotKind::Death.priority(),
                fired_this_episode: true,
            };
            state.one_shot = Some(death);
            state.airborne = input.airborne;
            state.was_airborne = input.airborne;
            state.reloading = input.reloading;
            state.last_tick = tick;
            state.last_empty = false;
            return true;
        }
        state.locomotion = LocomotionWeights {
            crouch_idle: 1.0,
            ..LocomotionWeights::default()
        };
        state.last_tick = tick;
        state.last_empty = false;
        return false;
    }
    if state.dead {
        state.dead = false;
        state.one_shot = None;
    }

    state.locomotion = locomotion_weights(input.speed_hu, input.crouched);
    let was_airborne = state.airborne;
    state.was_airborne = was_airborne;
    state.airborne = input.airborne;

    // Collect newly triggered one-shot candidates in deterministic priority order.
    let mut candidates: Vec<OneShotKind> = Vec::new();
    if input.death_event {
        candidates.push(OneShotKind::Death);
    }
    if input.reload_event || (input.reloading && !state.reloading) {
        candidates.push(OneShotKind::Reload);
    }
    if input.throw_event {
        candidates.push(OneShotKind::Throw);
    }
    if input.plant_event {
        candidates.push(OneShotKind::Plant);
    }
    if input.flash_event {
        candidates.push(OneShotKind::Fire);
    }
    if input.switch_event
        || (input.weapon_id.is_some()
            && state.last_weapon_id.is_some()
            && input.weapon_id != state.last_weapon_id)
    {
        candidates.push(OneShotKind::Switch);
    }
    if input.jump_event || (input.airborne && !was_airborne && !state.last_empty) {
        candidates.push(OneShotKind::Jump);
    }
    if input.land_event || (!input.airborne && was_airborne) {
        candidates.push(OneShotKind::Land);
    }
    candidates.sort_by_key(|kind| std::cmp::Reverse(kind.priority()));

    // Expire finished one-shots before accepting a new candidate.
    if let Some(active) = &state.one_shot
        && !active.is_active(tick)
    {
        state.one_shot = None;
    }
    let current_priority = state.one_shot.as_ref().map(|s| s.priority);
    let mut triggered = false;
    for kind in candidates {
        let priority = kind.priority();
        if let Some(active) = &state.one_shot {
            // Same/higher priority: keep the active episode. Only strictly higher can interrupt.
            if priority <= active.priority {
                continue;
            }
        }
        let clip_key = kind.clip_key(weapon_kind);
        state.one_shot = Some(OneShotState {
            kind,
            clip_key,
            start_tick: tick,
            duration_ticks: kind.default_duration_ticks(tick_rate),
            priority,
            fired_this_episode: true,
        });
        triggered = true;
        break;
    }
    let _ = current_priority;
    state.reloading = input.reloading;
    state.last_weapon_id = input.weapon_id.or(state.last_weapon_id);
    state.last_tick = tick;
    state.last_empty = false;
    triggered
}

/// Derive the exact clip demand set from a demo's TickStore states and deduplicated event
/// lists. Not every known clip is requested: keys only appear when a player state/event
/// actually needs them. A base idle is always requested as a safe fallback.
pub fn clip_demand_for_document(doc: &DemoDocument) -> ClipDemand {
    let store = doc.tick_store();
    let mut demand = ClipDemand::from_keys(["rifle_idle"]);
    let mut weapon_kinds: BTreeSet<WeaponKind> = BTreeSet::new();
    let mut has_movement = [false; 4]; // walk, run, crouch, jump
    let mut has_reload = false;
    let mut has_death = false;
    for column in &store.players {
        for i in 0..column.weapon.len() {
            if column.weapon[i] != u16::MAX {
                let name = store
                    .weapon_names
                    .get(column.weapon[i] as usize)
                    .map(String::as_str)
                    .unwrap_or("");
                let kind = WeaponKind::from_name(name);
                if kind != WeaponKind::Other {
                    weapon_kinds.insert(kind);
                }
            }
            let w = if i < column.vel.len() {
                (column.vel[i][0] * column.vel[i][0] + column.vel[i][1] * column.vel[i][1]).sqrt()
            } else {
                0.0
            };
            if w > 20.0 {
                has_movement[0] = true;
            }
            if w > 160.0 {
                has_movement[1] = true;
            }
            if column.flags.get(i).copied().unwrap_or(0) & demosight_demo::fields::flags::CROUCHED
                != 0
            {
                has_movement[2] = true;
            }
            if column.flags.get(i).copied().unwrap_or(0) & demosight_demo::fields::flags::AIRBORNE
                != 0
            {
                has_movement[3] = true;
            }
            if column.flags.get(i).copied().unwrap_or(0) & demosight_demo::fields::flags::RELOADING
                != 0
            {
                has_reload = true;
            }
            if !column.alive.get(i).copied().unwrap_or(true) {
                has_death = true;
            }
        }
    }
    if weapon_kinds.is_empty() {
        weapon_kinds.insert(WeaponKind::Rifle);
    }
    for kind in &weapon_kinds {
        let prefix = kind.clip_prefix();
        if *kind != WeaponKind::C4 && *kind != WeaponKind::Grenade {
            demand.request_if(has_movement[0], format!("{prefix}_walk"));
            demand.request_if(has_movement[1], format!("{prefix}_run"));
            demand.request_if(has_movement[2], format!("{prefix}_crouch"));
            demand.request_if(has_movement[3], format!("{prefix}_jump"));
            demand.request_if(has_death, format!("{prefix}_death"));
        }
        if *kind == WeaponKind::Rifle || *kind == WeaponKind::Other {
            demand.request(format!("{prefix}_idle"));
            demand.request("rifle_crouch");
        }
        demand.request_if(
            has_reload && *kind != WeaponKind::C4,
            format!("{prefix}_reload"),
        );
    }
    for shot in doc.shots() {
        if shot.kind == EventKind::Shot || shot.kind == EventKind::Other {
            let kind = shot
                .weapon
                .as_deref()
                .map(WeaponKind::from_name)
                .filter(|k| *k != WeaponKind::Other)
                .unwrap_or(WeaponKind::Rifle);
            if kind == WeaponKind::C4 {
                demand.request("c4_plant");
            } else if kind == WeaponKind::Grenade {
                demand.request("grenade_throw");
            } else {
                demand.request(format!("{}_shoot", kind.clip_prefix()));
            }
        }
    }
    for bomb in doc.bombs() {
        demand.request("c4_plant");
        demand.request("c4_idle");
        let _ = bomb;
    }
    for grenade in doc.grenades() {
        let _ = grenade;
        demand.request("grenade_throw");
    }
    demand
}

/// Collect per-player one-shot event flags from the document's deduplicated event lists
/// at a given fractional tick (within `window_ticks` after the event). This is the only
/// function the app uses to map DemoDocument events into player animation inputs.
pub fn event_flags_at(
    doc: &DemoDocument,
    tick: f32,
    window_ticks: f32,
) -> HashMap<String, EventFlags> {
    let mut out: HashMap<String, EventFlags> = HashMap::new();
    let window = if window_ticks.is_finite() && window_ticks >= 0.0 {
        window_ticks
    } else {
        0.0
    };
    // An event starts its animation once, not again when that has ended.
    let window_of =
        |kind: OneShotKind| window.min(kind.default_duration_ticks(doc.tick_store().tick_rate));
    let (fire, throw) = (window_of(OneShotKind::Fire), window_of(OneShotKind::Throw));
    for event in doc.shots() {
        if let Some(actor) = &event.actor {
            let t = event.tick.get() as f32;
            if tick >= t && tick <= t + fire {
                out.entry(actor.display_key()).or_default().fire = true;
            }
        }
    }
    for event in doc.grenades() {
        let Some(actor) = event.thrower.as_deref() else {
            continue;
        };
        let t = event.start_tick.get() as f32;
        if tick >= t && tick <= t + throw {
            out.entry(actor.to_string()).or_default().throw = true;
        }
    }
    for event in doc.bombs() {
        match event.kind {
            EventKind::BombPlantStart => {
                if let Some(actor) = &event.actor {
                    let t = event.tick.get() as f32;
                    if tick >= t && tick <= t + window {
                        out.entry(actor.display_key()).or_default().plant = true;
                    }
                }
            }
            EventKind::GrenadeThrow => {
                if let Some(actor) = &event.actor {
                    let t = event.tick.get() as f32;
                    if tick >= t && tick <= t + throw {
                        out.entry(actor.display_key()).or_default().throw = true;
                    }
                }
            }
            _ => {}
        }
    }
    for event in doc.kills() {
        if let Some(target) = &event.target {
            let t = event.tick.get() as f32;
            if tick >= t && tick <= t + window {
                out.entry(target.display_key()).or_default().death = true;
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventFlags {
    pub fire: bool,
    pub reload: bool,
    pub switch: bool,
    pub throw: bool,
    pub plant: bool,
    pub jump: bool,
    pub land: bool,
    pub death: bool,
}

/// Advance all known players for one frame from `TickStore` projections. Only states for
/// players present in the projection are updated; no UI or GPU work happens here.
pub fn advance_all_players(
    states: &mut BTreeMap<String, PlayerAnimationState>,
    snapshots: &[PlayerSnapshot],
    event_flags: &HashMap<String, EventFlags>,
    tick: f64,
    tick_rate: f32,
) -> usize {
    let mut triggered = 0usize;
    for snapshot in snapshots {
        let key = snapshot.id.display_key();
        let flags = event_flags.get(&key).copied().unwrap_or_default();
        let speed = snapshot.velocity[0].hypot(snapshot.velocity[1]);
        let input = PlayerAnimationInput {
            tick: tick as f32,
            player_id: key.clone(),
            weapon_id: None,
            weapon_name: snapshot.active_weapon.clone(),
            speed_hu: speed,
            pitch_deg: snapshot.view.pitch,
            crouched: snapshot.is_crouched,
            airborne: snapshot.is_jumping,
            alive: snapshot.alive,
            reloading: false,
            reload_event: flags.reload,
            flash_event: flags.fire,
            switch_event: flags.switch,
            throw_event: flags.throw,
            plant_event: flags.plant,
            jump_event: flags.jump,
            land_event: flags.land,
            death_event: flags.death,
        };
        let state = states
            .entry(key)
            .or_insert_with(|| PlayerAnimationState::new(&input.player_id));
        if step_player_animation(state, &input, tick_rate) {
            triggered += 1;
        }
    }
    triggered
}

/// Convenience for tests and callers that only have a TickStore row.
pub fn input_from_store(
    store: &TickStore,
    player: &PlayerId,
    tick: i32,
) -> Option<PlayerAnimationInput> {
    let state = store.player_row(player, tick)?;
    let weapon_name = state
        .weapon_id
        .and_then(|id| store.weapon_names.get(id as usize))
        .cloned();
    Some(PlayerAnimationInput {
        tick: tick as f32,
        player_id: player.display_key(),
        weapon_id: state.weapon_id,
        weapon_name,
        speed_hu: state.velocity[0].hypot(state.velocity[1]),
        pitch_deg: state.view.pitch,
        crouched: state.is_crouched,
        airborne: state.is_jumping,
        alive: state.alive,
        reloading: state.is_crouched && false,
        ..PlayerAnimationInput::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_state() -> PlayerAnimationState {
        let mut state = PlayerAnimationState::new("p1");
        state.last_empty = false;
        state
    }

    #[test]
    fn fire_one_shot_triggers_once_and_expires() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 10.0,
            player_id: "p1".into(),
            weapon_name: Some("weapon_rif_ak47".into()),
            alive: true,
            flash_event: true,
            ..PlayerAnimationInput::default()
        };
        assert!(step_player_animation(&mut state, &input, 64.0));
        let first = state.one_shot.clone().unwrap();
        assert_eq!(first.kind, OneShotKind::Fire);
        assert_eq!(first.clip_key, "rifle_shoot");
        assert!(first.fired_this_episode);
        // Same frame / same event repeats while the episode is active must not retrigger.
        input.tick = 11.0;
        input.flash_event = false;
        assert!(!step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().start_tick, 10.0);
        // After duration, a new event can start a fresh episode.
        input.tick = 10.0 + first.duration_ticks + 1.0;
        assert!(!step_player_animation(&mut state, &input, 64.0));
        assert!(state.one_shot.is_none() || state.active_one_shot(input.tick).is_none());
        input.flash_event = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
    }

    #[test]
    fn reload_jump_land_and_death_edges_are_state_driven() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 1.0,
            player_id: "p1".into(),
            airborne: false,
            alive: true,
            ..PlayerAnimationInput::default()
        };
        assert!(!step_player_animation(&mut state, &input, 64.0));
        input.tick = 2.0;
        input.airborne = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Jump);
        input.tick = 2.0 + state.one_shot.as_ref().unwrap().duration_ticks + 0.1;
        input.airborne = false;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Land);
        input.tick += 100.0;
        input.reloading = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Reload);
        input.tick += 1000.0;
        input.alive = false;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Death);
        assert!(state.dead);
        input.tick += 1.0;
        assert!(!step_player_animation(&mut state, &input, 64.0));
    }

    #[test]
    fn higher_priority_interrupts_lower_priority() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 5.0,
            player_id: "p1".into(),
            alive: true,
            flash_event: true,
            ..PlayerAnimationInput::default()
        };
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Fire);
        input.tick = 6.0;
        input.flash_event = false;
        input.throw_event = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Throw);
        input.tick = 7.0;
        input.throw_event = false;
        input.plant_event = true;
        assert!(!step_player_animation(&mut state, &input, 64.0)); // equal priority: keep active
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Throw);
        input.tick = 8.0;
        input.plant_event = false;
        input.reloading = true;
        input.plant_event = false;
        // Reload (60) cannot interrupt Throw (60); Death can.
        input.death_event = true;
        input.alive = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Death);
    }

    #[test]
    fn weapon_switch_only_triggers_after_initial_weapon() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 1.0,
            player_id: "p1".into(),
            weapon_id: Some(1),
            weapon_name: Some("weapon_rif_ak47".into()),
            alive: true,
            ..PlayerAnimationInput::default()
        };
        assert!(!step_player_animation(&mut state, &input, 64.0));
        input.tick = 2.0;
        input.weapon_id = Some(2);
        input.weapon_name = Some("weapon_pist_deagle".into());
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Switch);
        assert_eq!(state.one_shot.as_ref().unwrap().clip_key, "pistol_draw");
    }

    #[test]
    fn dead_players_hold_death_and_never_locomote() {
        let mut state = base_state();
        let input = PlayerAnimationInput {
            tick: 9.0,
            player_id: "p1".into(),
            alive: false,
            speed_hu: 300.0,
            ..PlayerAnimationInput::default()
        };
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert!(state.dead);
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Death);
        assert!(state.locomotion.crouch_idle > 0.99);
        assert!(state.locomotion.run.abs() < 1e-6);
    }
    #[test]
    fn jump_land_posture_transitions_from_jump_to_land_and_decays() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 1.0,
            player_id: "p1".into(),
            alive: true,
            ..PlayerAnimationInput::default()
        };
        assert!(!step_player_animation(&mut state, &input, 64.0));
        input.tick = 2.0;
        input.airborne = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        let jump = state.jump_land_posture(2.0, 64.0);
        assert!(jump.airborne);
        assert_eq!(jump.landing_blend, 0.0);
        assert!(!jump.approximate);
        let land_start = 2.0 + state.one_shot.as_ref().unwrap().duration_ticks + 0.01;
        input.tick = land_start;
        input.airborne = false;
        assert!(step_player_animation(&mut state, &input, 64.0));
        let land_a = state.jump_land_posture(land_start, 64.0);
        let land_b = state.jump_land_posture(land_start + 4.0, 64.0);
        assert!(land_a.landing_blend > land_b.landing_blend);
        assert!(land_a.landing_blend > 0.9);
        assert!(!land_a.airborne);
    }

    #[test]
    fn death_posture_is_procedural_approximation_tilt_and_clears_on_respawn() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 50.0,
            player_id: "p1".into(),
            alive: false,
            death_event: true,
            ..PlayerAnimationInput::default()
        };
        assert!(step_player_animation(&mut state, &input, 64.0));
        let start = state.jump_land_posture(50.0, 64.0);
        let later = state.jump_land_posture(50.0 + 200.0, 64.0);
        assert!(start.approximate);
        assert!(later.death_fall >= start.death_fall);
        assert!((later.fall_angle_deg - 88.0).abs() < 0.01);
        assert!(later.approximate);
        input.tick = 60.0;
        input.alive = true;
        input.death_event = false;
        input.airborne = false;
        assert!(!step_player_animation(&mut state, &input, 64.0));
        let respawned = state.jump_land_posture(60.0, 64.0);
        assert!(!state.dead);
        assert_eq!(respawned.fall_angle_deg, 0.0);
        assert!(!respawned.approximate);
    }

    #[test]
    fn jump_then_land_one_shots_can_sequence_without_sticking() {
        let mut state = base_state();
        let mut input = PlayerAnimationInput {
            tick: 0.0,
            player_id: "p1".into(),
            alive: true,
            ..PlayerAnimationInput::default()
        };
        assert!(!step_player_animation(&mut state, &input, 64.0));
        input.tick = 1.0;
        input.jump_event = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Jump);
        input.tick += 1.0;
        input.jump_event = false;
        assert!(!step_player_animation(&mut state, &input, 64.0));
        input.tick = 100.0;
        input.land_event = true;
        assert!(step_player_animation(&mut state, &input, 64.0));
        assert_eq!(state.one_shot.as_ref().unwrap().kind, OneShotKind::Land);
        input.tick = 101.0;
        input.land_event = false;
        assert!(!step_player_animation(&mut state, &input, 64.0));
    }
}
