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
