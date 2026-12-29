//! What the screens say about each player at the tick on screen.

use super::data::{ReviewMatch, ReviewRound, ThrowKind};
use super::names::weapon_label;
use crate::app::DemoSightApp;
use demosight_domain::{Team, WeaponCategory, WorldPoint, classify_weapon};

#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    /// Index into `ReviewMatch::players`.
    pub player: usize,
    /// Place in the row of number keys.
    pub key: usize,
    pub side: Team,
    pub alive: bool,
    pub position: Option<WorldPoint>,
    pub yaw: f32,
    pub health: i32,
    pub armor: i32,
    pub has_helmet: bool,
    pub has_bomb: bool,
    pub has_defuser: bool,
    pub is_defusing: bool,
    pub scoped: bool,
    /// Horizontal speed (CS2 units/s) read from `TickStore::velocity_at`.
    pub speed_xy: f32,
    pub weapon: String,
    /// The weapon's raw entity name (`awp`, `aug`, `weapon_sg556`...), for deciding what
    /// sight it uses. `weapon` is only the label shown on screen.
    pub weapon_key: Option<String>,
    pub clip: Option<u16>,
    /// Grenades left, by kind.
    pub grenades: Vec<(ThrowKind, u8)>,
}

impl Figure {
    pub fn color(&self) -> eframe::egui::Color32 {
        super::theme::side_color(self.side)
    }
}

/// Order in which grenades are listed everywhere.
const GRENADES: [ThrowKind; 5] = [
    ThrowKind::Smoke,
    ThrowKind::Flash,
    ThrowKind::He,
    ThrowKind::Fire,
    ThrowKind::Decoy,
];

/// The demo counts grenades as: high explosive, flash, smoke, fire, decoy.
fn count_of(counts: &[u8; 5], kind: ThrowKind) -> u8 {
    counts[match kind {
        ThrowKind::He => 0,
        ThrowKind::Flash => 1,
        ThrowKind::Smoke => 2,
        ThrowKind::Fire => 3,
        ThrowKind::Decoy => 4,
    }]
}

fn kind_of(category: WeaponCategory) -> Option<ThrowKind> {
    Some(match category {
        WeaponCategory::GrenadeHe => ThrowKind::He,
        WeaponCategory::Flashbang => ThrowKind::Flash,
        WeaponCategory::Smoke => ThrowKind::Smoke,
        WeaponCategory::Molotov | WeaponCategory::Incendiary => ThrowKind::Fire,
        WeaponCategory::Decoy => ThrowKind::Decoy,
        _ => return None,
    })
}

fn is_gun(weapon: &str) -> bool {
    let category = classify_weapon(weapon);
    kind_of(category).is_none() && !matches!(category, WeaponCategory::Melee | WeaponCategory::C4)
}

impl DemoSightApp {
    /// Everyone who plays in `round`, in key order, as they are at the tick on screen.
    pub fn figures(&self, game: &ReviewMatch, round: &ReviewRound) -> Vec<Figure> {
        let keys = round.lineup.iter().enumerate();
        keys.filter_map(|(key, player)| Some((key, (*player)?)))
            .map(|(key, player)| self.figure(game, round, key, player))
            .collect()
    }

    fn figure(&self, game: &ReviewMatch, round: &ReviewRound, key: usize, player: usize) -> Figure {
        let id = &game.players[player].id;
        let mut figure = Figure {
            player,
            key,
            side: round.side_of(game, player),
            alive: false,
            position: None,
            yaw: 0.0,
            health: 0,
            armor: 0,
            has_helmet: false,
            has_bomb: false,
            has_defuser: false,
            is_defusing: false,
            scoped: false,
            speed_xy: 0.0,
            weapon: String::new(),
            weapon_key: None,
            clip: None,
            grenades: Vec::new(),
        };
        let Some(state) = self.current_players.iter().find(|state| &state.id == id) else {
            return figure;
        };
        figure.position = state.position;
        figure.yaw = state.view.yaw;
        if !state.alive {
            return figure;
        }
        figure.alive = true;
        figure.health = state.health;
        figure.armor = state.armor;
        figure.has_helmet = state.has_helmet;
        figure.has_bomb = state.has_bomb;
        figure.has_defuser = state.has_defuser;
        figure.is_defusing = state.is_defusing;
        figure.scoped = state.is_scoped;
        figure.weapon_key = state.active_weapon.clone();
        figure.weapon = state
            .active_weapon
            .as_deref()
            .map(|name| weapon_label(name).to_string())
            .unwrap_or_default();
        let Some(demo) = &self.demo else {
            return figure;
        };
        let tick = self.clock.exact_tick().get();
        if let Some(velocity) = demo.doc.tick_store().velocity_at(id, tick) {
            figure.speed_xy = velocity[0].hypot(velocity[1]);
        }
        let Some(hud) = demo.doc.hud_store().player_hud(id, tick) else {
            return figure;
        };
        // The demo has a magazine for everything, and an empty one for knives and grenades.
        let is_gun = state.active_weapon.as_deref().is_some_and(is_gun);
        figure.clip = hud.clip_ammo.filter(|_| is_gun);
        let mut counts = hud.grenade_counts;
        if counts.iter().all(|count| *count == 0) {
            // Some demos only list what is carried.
            let names = &demo.doc.tick_store().weapon_names;
            for name in hud
                .inventory
                .iter()
                .filter_map(|id| names.get(*id as usize))
            {
                if let Some(kind) = kind_of(classify_weapon(name)) {
                    let slot = GRENADES.iter().position(|own| *own == kind);
                    if let Some(slot) = slot {
                        counts[[2, 1, 0, 3, 4][slot]] += 1;
                    }
                }
            }
        }
        figure.grenades = GRENADES
            .into_iter()
            .map(|kind| (kind, count_of(&counts, kind)))
            .filter(|(_, count)| *count > 0)
            .collect();
        figure
    }
}

/// Active C4 defusal progress computed strictly from `TickStore::is_defusing` and round bomb events.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefuseState {
    pub player: usize,
    pub has_kit: bool,
    pub total_seconds: f32,
    pub elapsed_seconds: f32,
    pub remaining_seconds: f32,
    pub progress: f32,
    pub bomb_remaining: f32,
    pub can_finish: bool,
}

/// Determine active defusal progress using a continuous backward scan on `is_defusing_at`.
#[allow(clippy::too_many_arguments)]
pub fn compute_defuse_state(
    player: usize,
    has_kit: bool,
    plant_tick: i32,
    round_bomb_done: bool,
    fractional_tick: f64,
    tick_rate: f32,
    mut is_defusing_at: impl FnMut(i32) -> bool,
) -> Option<DefuseState> {
    if round_bomb_done {
        return None;
    }
    let current = fractional_tick.floor() as i32;
    if current < plant_tick || !is_defusing_at(current) {
        return None;
    }
    let rate = f64::from(if tick_rate.is_finite() && tick_rate > 0.0 {
        tick_rate
    } else {
        64.0
    });
    let max_lookback = (11.0 * rate).ceil() as i32;
    let floor_tick = plant_tick.max(current.saturating_sub(max_lookback));
    let mut start_tick = current;
    while start_tick > floor_tick && is_defusing_at(start_tick - 1) {
        start_tick -= 1;
    }
    let total_seconds = if has_kit { 5.0 } else { 10.0 };
    let elapsed_seconds = ((fractional_tick - f64::from(start_tick)) / rate).max(0.0) as f32;
    let remaining_seconds = (total_seconds - elapsed_seconds).max(0.0);
    let bomb_elapsed = ((fractional_tick - f64::from(plant_tick)) / rate).max(0.0) as f32;
    let bomb_remaining = (super::data::BOMB_SECONDS - bomb_elapsed).max(0.0);
    Some(DefuseState {
        player,
        has_kit,
        total_seconds,
        elapsed_seconds,
        remaining_seconds,
        progress: (elapsed_seconds / total_seconds).clamp(0.0, 1.0),
        bomb_remaining,
        can_finish: remaining_seconds <= bomb_remaining,
    })
}

impl DemoSightApp {
    /// Active defusal progress in the round on screen, if any living CT is currently defusing.
    pub fn active_defuse_state(
        &self,
        game: &ReviewMatch,
        round: &ReviewRound,
        figures: &[Figure],
        fractional_tick: f64,
    ) -> Option<DefuseState> {
        let now = fractional_tick.floor() as i32;
        let plant = round
            .bombs
            .iter()
            .find(|b| b.event == super::data::BombEvent::Planted && b.tick <= now)?;
        let done = round.bombs.iter().any(|b| {
            matches!(
                b.event,
                super::data::BombEvent::Defused | super::data::BombEvent::Exploded
            ) && b.tick <= now
        });
        let defuser = figures.iter().find(|f| f.alive && f.is_defusing)?;
        let demo = self.demo.as_ref()?;
        let store = demo.doc.tick_store();
        let id = &game.players[defuser.player].id;
        compute_defuse_state(
            defuser.player,
            defuser.has_defuser,
            plant.tick,
            done,
            fractional_tick,
            game.tick_rate,
            |tick| store.player_row(id, tick).is_some_and(|r| r.is_defusing),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defuse_state_handles_kit_no_kit_fake_and_deadline() {
        // With kit (5s): started at tick 1000, now 1128 (2s elapsed, 3s left).
        let state = compute_defuse_state(2, true, 640, false, 1128.0, 64.0, |t| t >= 1000).unwrap();
        assert_eq!(state.total_seconds, 5.0);
        assert!((state.elapsed_seconds - 2.0).abs() < 1e-4);
        assert!((state.remaining_seconds - 3.0).abs() < 1e-4);
        assert!((state.progress - 0.4).abs() < 1e-4);
        assert!(state.can_finish);

        // Fake defuse: released at 1050, restarted at 1100, now 1164 (1s elapsed of 10s without kit).
        let state = compute_defuse_state(3, false, 640, false, 1164.0, 64.0, |t| {
            (900..=1050).contains(&t) || t >= 1100
        })
        .unwrap();
        assert_eq!(state.total_seconds, 10.0);
        assert!((state.elapsed_seconds - 1.0).abs() < 1e-4);
        assert!((state.remaining_seconds - 9.0).abs() < 1e-4);

        // Too late: planted 35s ago (5s left on bomb), no kit (10s needed).
        let late = compute_defuse_state(3, false, 640, false, 640.0 + 35.0 * 64.0, 64.0, |t| {
            t >= 640 + 35 * 64
        })
        .unwrap();
        assert!(!late.can_finish);

        // Already defused/exploded -> None.
        assert!(compute_defuse_state(2, true, 640, true, 1128.0, 64.0, |_| true).is_none());
    }
}
