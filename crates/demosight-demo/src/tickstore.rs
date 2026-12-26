//! Dense per-tick, per-player column store.

use crate::fields::{RawPlayerTick, TickRateInfo, TickRateSource, flags};
use awpy::Parser as AwpyParser;
use demosight_domain::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

pub const TICKSTORE_MEMORY_BUDGET_BYTES: usize = 150_000_000;
pub const TRANSFER_DISTANCE_HAMMER_UNITS: f32 = 64.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VelocityStorage {
    Stored,
    DerivedFromPosition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickStore {
    pub first_tick: i32,
    pub last_tick: i32,
    pub tick_rate: f32,
    pub players: Vec<PlayerColumns>,
    pub player_info: Vec<PlayerInfo>,
    pub weapon_names: Vec<String>,
    pub velocity_storage: VelocityStorage,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerColumns {
    pub id: PlayerId,
    pub alive: Vec<bool>,
    pub pos: Vec<[f32; 3]>,
    pub vel: Vec<[f32; 3]>,
    pub eye: Vec<[f32; 2]>,
    pub eye_height: Vec<f32>,
    /// How far down, from 0 standing to 255. Empty where the demo does not tell.
    pub duck: Vec<u8>,
    pub punch: Vec<[f32; 2]>,
    pub buttons: Vec<u64>,
    pub flags: Vec<u16>,
    pub weapon: Vec<u16>,
    pub hp_armor: Vec<[u8; 2]>,
    pub money: Vec<u16>,
    pub equipment_value: Vec<u16>,
    pub flash: Vec<f32>,
    pub fov: Vec<u8>,
    pub team: Vec<u8>,
    pub pos_valid: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerTickState {
    pub id: PlayerId,
    pub tick: Tick,
    pub alive: bool,
    pub position: Option<WorldPoint>,
    pub velocity: [f32; 3],
    pub view: ViewAngles,
    pub eye_height: f32,
    pub punch: [f32; 2],
    pub buttons: u64,
    pub flags: u16,
    pub weapon_id: Option<u16>,
    pub health: i32,
    pub armor: i32,
    pub money: i32,
    pub equipment_value: i32,
    pub flash: f32,
    pub fov: u8,
    pub team: Team,
    pub is_crouched: bool,
    pub is_walking: bool,
    pub is_jumping: bool,
    pub is_scoped: bool,
    pub is_defusing: bool,
    pub has_bomb: bool,
    pub has_defuser: bool,
    pub has_helmet: bool,
}

impl PlayerTickState {
    pub fn to_player_snapshot(&self, name: String, weapon_names: &[String]) -> PlayerSnapshot {
        PlayerSnapshot {
            id: self.id.clone(),
            name,
            team: self.team,
            position: self.position,
            velocity: self.velocity,
            view: self.view,
            health: self.health,
            armor: self.armor,
            has_helmet: flags::has(self.flags, flags::HAS_HELMET),
            has_defuser: flags::has(self.flags, flags::HAS_DEFUSER),
            has_bomb: flags::has(self.flags, flags::HAS_BOMB),
            active_weapon: self
                .weapon_id
                .and_then(|id| weapon_names.get(id as usize))
                .cloned(),
            primary_weapon: None,
            secondary_weapon: None,
            money: self.money,
            equipment_value: self.equipment_value,
            is_crouched: self.is_crouched,
            is_walking: self.is_walking,
            is_jumping: self.is_jumping,
            is_scoped: self.is_scoped,
            is_defusing: self.is_defusing,
            is_blinded: self.flash > 0.0,
            inventory: Vec::new(),
            alive: self.alive,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildDiagnostics {
    pub missing_ticks: usize,
    pub duplicate_tick_rows: usize,
    pub out_of_range_rows: usize,
    pub derived_velocity: bool,
    pub memory_bytes: usize,
    pub build_wall_ms: u64,
    pub tick_rate_source: TickRateSource,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuiltTickStore {
    pub store: TickStore,
    pub diagnostics: BuildDiagnostics,
}

fn team_to_u8(team: Team) -> u8 {
    match team {
        Team::Terrorist => 1,
        Team::CounterTerrorist => 2,
        Team::Spectator => 3,
        Team::Unknown => 0,
    }
}

fn u8_to_team(value: u8) -> Team {
    match value {
        1 => Team::Terrorist,
        2 => Team::CounterTerrorist,
        3 => Team::Spectator,
        _ => Team::Unknown,
    }
}

/// Streaming column builder. Rows are applied as each demo tick is decoded;
/// no `Vec<RawPlayerTick>` is ever retained for a production build.
/// Streaming column builder. Rows are applied as each demo tick is decoded;
/// no `Vec<RawPlayerTick>` is ever retained for a production build.
pub struct TickStoreBuilder {
    first_tick: i32,
    last_tick: i32,
    initialized_range: bool,
    tick_rate: f32,
    columns: Vec<PlayerColumns>,
    player_index: HashMap<PlayerId, usize>,
    player_info: Vec<PlayerInfo>,
    weapon_names: Vec<String>,
    seen_tick: Vec<bool>,
    explicit_rows: Vec<Vec<bool>>,
    is_duck_known: bool,
    duplicate_tick_rows: usize,
    out_of_range_rows: usize,
}

impl TickStoreBuilder {
    /// Allocate a builder with a known inclusive tick range.
    pub fn new(first_tick: i32, last_tick: i32, tick_rate: f32) -> Self {
        let first = first_tick.min(last_tick);
        let last = first_tick.max(last_tick);
        let tick_count = usize::try_from(last - first + 1).unwrap_or(0);
        Self {
            first_tick: first,
            last_tick: last,
            initialized_range: true,
            tick_rate: normalize_tick_rate(tick_rate),
            columns: Vec::new(),
            player_index: HashMap::new(),
            player_info: Vec::new(),
            weapon_names: Vec::new(),
            seen_tick: vec![false; tick_count],
            explicit_rows: Vec::new(),
            is_duck_known: false,
            duplicate_tick_rows: 0,
            out_of_range_rows: 0,
        }
    }

    /// Create a streaming builder whose range expands as ticks are observed.
    pub fn streaming(tick_rate: f32) -> Self {
        Self {
            first_tick: 0,
            last_tick: 0,
            initialized_range: false,
            tick_rate: normalize_tick_rate(tick_rate),
            columns: Vec::new(),
            player_index: HashMap::new(),
            player_info: Vec::new(),
            weapon_names: Vec::new(),
            seen_tick: Vec::new(),
            explicit_rows: Vec::new(),
            is_duck_known: false,
            duplicate_tick_rows: 0,
            out_of_range_rows: 0,
        }
    }

    /// Record an emitted tick callback, including ticks with no player rows.
    pub fn observe_tick(&mut self, tick: i32) {
        if !self.initialized_range {
            self.first_tick = tick;
            self.last_tick = tick;
            self.initialized_range = true;
            self.reserve_ticks(1);
            return;
        }
        if tick < self.first_tick {
            let grow = usize::try_from(self.first_tick - tick).unwrap_or(0);
            self.first_tick = tick;
            let tick_count = self.seen_tick.len().saturating_add(grow);
            let old_seen = self.seen_tick.len();
            self.seen_tick.resize(tick_count, false);
            if old_seen > 0 {
                self.seen_tick.copy_within(0..old_seen, grow);
                self.seen_tick[..grow].fill(false);
            }
            for flags in &mut self.explicit_rows {
                let old_len = flags.len();
                flags.resize(tick_count, false);
                if old_len > 0 {
                    flags.copy_within(0..old_len, grow);
                    flags[..grow].fill(false);
                }
            }
            fn shift<T: Copy>(vec: &mut Vec<T>, grow: usize, fill: T) {
                let old_len = vec.len();
                if old_len > 0 {
                    vec.resize(old_len.saturating_add(grow), fill);
                    vec.copy_within(0..old_len, grow);
                    vec[..grow].fill(fill);
                }
            }
            for col in &mut self.columns {
                shift(&mut col.alive, grow, false);
                shift(&mut col.pos, grow, [0.0; 3]);
                shift(&mut col.vel, grow, [0.0; 3]);
                shift(&mut col.eye, grow, [0.0; 2]);
                shift(&mut col.eye_height, grow, 0.0);
                shift(&mut col.punch, grow, [0.0; 2]);
                shift(&mut col.buttons, grow, 0);
                shift(&mut col.flags, grow, 0);
                shift(&mut col.weapon, grow, u16::MAX);
                shift(&mut col.hp_armor, grow, [0, 0]);
                shift(&mut col.money, grow, 0);
                shift(&mut col.equipment_value, grow, 0);
                shift(&mut col.flash, grow, 0.0);
                shift(&mut col.fov, grow, 0);
                shift(&mut col.team, grow, 0);
                shift(&mut col.pos_valid, grow, false);
                shift(&mut col.duck, grow, 0);
            }
            self.last_tick = self.last_tick.max(tick);
            return;
        }
        self.last_tick = self.last_tick.max(tick);
        let needed = usize::try_from(self.last_tick - self.first_tick + 1).unwrap_or(0);
        self.reserve_ticks(needed);
    }

    fn reserve_ticks(&mut self, needed: usize) {
        if self.seen_tick.len() < needed {
            self.seen_tick.resize(needed, false);
            for flags in &mut self.explicit_rows {
                flags.resize(needed, false);
            }
        }
    }

    fn ensure_player(&mut self, id: &PlayerId) -> usize {
        if let Some(&index) = self.player_index.get(id) {
            return index;
        }
        let index = self.columns.len();
        let tick_count = self.seen_tick.len();
        self.columns.push(PlayerColumns {
            id: id.clone(),
            alive: Vec::with_capacity(tick_count),
            pos: Vec::with_capacity(tick_count),
            vel: Vec::with_capacity(tick_count),
            eye: Vec::with_capacity(tick_count),
            eye_height: Vec::with_capacity(tick_count),
            duck: Vec::with_capacity(tick_count),
            punch: Vec::with_capacity(tick_count),
            buttons: Vec::with_capacity(tick_count),
            flags: Vec::with_capacity(tick_count),
            weapon: Vec::with_capacity(tick_count),
            hp_armor: Vec::with_capacity(tick_count),
            money: Vec::with_capacity(tick_count),
            equipment_value: Vec::with_capacity(tick_count),
            flash: Vec::with_capacity(tick_count),
            fov: Vec::with_capacity(tick_count),
            team: Vec::with_capacity(tick_count),
            pos_valid: Vec::with_capacity(tick_count),
        });
        self.player_info.push(PlayerInfo {
            id: id.clone(),
            name: "未知玩家".to_string(),
            last_team: Team::Unknown,
            team_clan_name: None,
        });
        self.explicit_rows.push(vec![false; tick_count]);
        self.player_index.insert(id.clone(), index);
        index
    }

    fn extend_column_to(col: &mut PlayerColumns, len: usize) {
        if col.alive.len() >= len {
            return;
        }
        col.alive.resize(len, false);
        col.pos.resize(len, [0.0; 3]);
        col.vel.resize(len, [0.0; 3]);
        col.eye.resize(len, [0.0; 2]);
        col.eye_height.resize(len, 0.0);
        col.duck.resize(len, 0);
        col.punch.resize(len, [0.0; 2]);
        col.buttons.resize(len, 0);
        col.flags.resize(len, 0);
        col.weapon.resize(len, u16::MAX);
        col.hp_armor.resize(len, [0, 0]);
        col.money.resize(len, 0);
        col.equipment_value.resize(len, 0);
        col.flash.resize(len, 0.0);
        col.fov.resize(len, 0);
        col.team.resize(len, 0);
        col.pos_valid.resize(len, false);
    }

    /// Apply one observed player row. Rows are normally non-decreasing in tick;
    /// a second observation for the same `(player, tick)` overwrites the prior
    /// legal state and is counted for diagnostics.
    pub fn push(&mut self, row: &RawPlayerTick) {
        if !self.initialized_range {
            self.observe_tick(row.tick.get());
        }
        self.observe_tick(row.tick.get());
        let Some(offset) = row.tick.get().checked_sub(self.first_tick) else {
            self.out_of_range_rows += 1;
            return;
        };
        let Ok(index) = usize::try_from(offset) else {
            self.out_of_range_rows += 1;
            return;
        };
        if index >= self.seen_tick.len() {
            self.out_of_range_rows += 1;
            return;
        }
        let player_pos = self.ensure_player(&row.id);
        if self.explicit_rows[player_pos][index] {
            self.duplicate_tick_rows += 1;
        }
        self.explicit_rows[player_pos][index] = true;
        self.seen_tick[index] = true;
        Self::extend_column_to(&mut self.columns[player_pos], index + 1);
        let col = &mut self.columns[player_pos];
        col.alive[index] = row.alive;
        if let Some(pos) = row.position {
            col.pos[index] = [pos.x, pos.y, pos.z];
            col.pos_valid[index] = true;
        } else {
            col.pos[index] = [0.0; 3];
            col.pos_valid[index] = false;
        }
        col.vel[index] = row.velocity.unwrap_or([0.0; 3]);
        col.eye[index] = row.eye;
        col.eye_height[index] = row.eye_height.unwrap_or(0.0);
        if let Some(duck) = row.duck {
            col.duck[index] = (duck.clamp(0.0, 1.0) * 255.0).round() as u8;
            self.is_duck_known = true;
        }
        col.punch[index] = row.punch.unwrap_or([0.0; 2]);
        col.buttons[index] = row.buttons.unwrap_or(0);
        col.flags[index] = row.flags;
        col.weapon[index] = row.weapon_id.unwrap_or(u16::MAX);
        col.hp_armor[index] = [
            row.health.unwrap_or(0).clamp(0, 255) as u8,
            row.armor.unwrap_or(0).clamp(0, 255) as u8,
        ];
        col.money[index] = row.money.unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
        col.equipment_value[index] =
            row.equipment_value.unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
        col.flash[index] = row.flash_remaining.unwrap_or(0.0);
        col.fov[index] = row.fov.unwrap_or(0);
        col.team[index] = team_to_u8(row.team);
        if let Some(info) = self.player_info.get_mut(player_pos) {
            info.last_team = row.team;
        }
        if let Some(weapon_id) = row.weapon_id {
            let id = weapon_id as usize;
            if self.weapon_names.len() <= id {
                self.weapon_names.resize(id + 1, String::new());
            }
        }
    }

    /// Convenience constructor for unit tests and compatibility callers. The input
    /// iterator is consumed row by row into columns; it is never stored as a vector.
    pub fn from_rows(
        first_tick: i32,
        last_tick: i32,
        tick_rate: f32,
        rows: impl IntoIterator<Item = RawPlayerTick>,
    ) -> BuiltTickStore {
        let started = Instant::now();
        let mut builder = Self::new(first_tick, last_tick, tick_rate);
        builder.observe_tick(first_tick);
        builder.observe_tick(last_tick);
        for row in rows {
            builder.push(&row);
        }
        builder.finish(started)
    }

    fn fill_suffixes(&mut self) {
        let tick_count = self.seen_tick.len();
        for (player_pos, col) in self.columns.iter_mut().enumerate() {
            Self::extend_column_to(col, tick_count);
            let explicit = &self.explicit_rows[player_pos];
            let mut last_alive = false;
            let mut last_pos_valid = false;
            let mut last_pos = [0.0; 3];
            let mut last_vel = [0.0; 3];
            let mut last_eye = [0.0; 2];
            let mut last_eye_height = 0.0;
            let mut last_duck = 0;
            let mut last_punch = [0.0; 2];
            let mut last_buttons = 0u64;
            let mut last_flags = 0u16;
            let mut last_weapon = u16::MAX;
            let mut last_hp_armor = [0, 0];
            let mut last_money = 0;
            let mut last_equipment_value = 0;
            let mut last_flash = 0.0;
            let mut last_fov = 0;
            let mut last_team = 0;
            for index in 0..tick_count {
                if explicit[index] {
                    last_alive = col.alive[index];
                    last_pos_valid = col.pos_valid[index];
                    last_pos = col.pos[index];
                    last_vel = col.vel[index];
                    last_eye = col.eye[index];
                    last_eye_height = col.eye_height[index];
                    last_duck = col.duck[index];
                    last_punch = col.punch[index];
                    last_buttons = col.buttons[index];
                    last_flags = col.flags[index];
                    last_weapon = col.weapon[index];
                    last_hp_armor = col.hp_armor[index];
                    last_money = col.money[index];
                    last_equipment_value = col.equipment_value[index];
                    last_flash = col.flash[index];
                    last_fov = col.fov[index];
                    last_team = col.team[index];
                } else {
                    col.alive[index] = last_alive;
                    col.pos_valid[index] = last_pos_valid;
                    col.pos[index] = last_pos;
                    col.vel[index] = last_vel;
                    col.eye[index] = last_eye;
                    col.eye_height[index] = last_eye_height;
                    col.duck[index] = last_duck;
                    col.punch[index] = last_punch;
                    col.buttons[index] = last_buttons;
                    col.flags[index] = last_flags;
                    col.weapon[index] = last_weapon;
                    col.hp_armor[index] = last_hp_armor;
                    col.money[index] = last_money;
                    col.equipment_value[index] = last_equipment_value;
                    col.flash[index] = last_flash;
                    col.fov[index] = last_fov;
                    col.team[index] = last_team;
                }
            }
        }
    }

    pub fn finish(mut self, started: Instant) -> BuiltTickStore {
        self.fill_suffixes();
        if !self.is_duck_known {
            for column in &mut self.columns {
                column.duck = Vec::new();
            }
        }
        let tick_count = self.seen_tick.len();
        let missing_ticks = self.seen_tick.iter().filter(|seen| !**seen).count();
        if !self.initialized_range {
            self.first_tick = 0;
            self.last_tick = 0;
        }
        let mut store = TickStore {
            first_tick: self.first_tick,
            last_tick: self.last_tick,
            tick_rate: self.tick_rate,
            players: self.columns,
            player_info: self.player_info,
            weapon_names: self.weapon_names,
            velocity_storage: VelocityStorage::Stored,
        };
        let mut diagnostics = BuildDiagnostics {
            missing_ticks,
            duplicate_tick_rows: self.duplicate_tick_rows,
            out_of_range_rows: self.out_of_range_rows,
            derived_velocity: false,
            memory_bytes: 0,
            build_wall_ms: started.elapsed().as_millis() as u64,
            tick_rate_source: TickRateSource::Fallback64,
        };
        if store.memory_bytes() > TICKSTORE_MEMORY_BUDGET_BYTES {
            store.derive_velocity();
            diagnostics.derived_velocity = true;
        }
        diagnostics.memory_bytes = store.memory_bytes();
        let _ = tick_count;
        BuiltTickStore { store, diagnostics }
    }
}

fn normalize_tick_rate(tick_rate: f32) -> f32 {
    if tick_rate.is_finite() && tick_rate > 0.0 {
        tick_rate
    } else {
        64.0
    }
}

pub(crate) fn build_tick_store_and_hud_from_parser(
    parser: &AwpyParser,
    init: &awpy::Context,
    tick_rate_info: TickRateInfo,
) -> crate::Result<(BuiltTickStore, crate::hudstore::HudStore)> {
    let started = Instant::now();
    let keys = crate::fields::PawnKeys::resolve(init);
    let ctrl_keys = crate::fields::ControllerKeys::resolve(init);
    let filter = crate::fields::build_player_filter(init);
    let mut builder = TickStoreBuilder::streaming(tick_rate_info.tick_rate);
    let mut hud_builder = crate::hudstore::HudStoreBuilder::streaming();
    let mut fires = crate::fires::Tracker::new(init);
    let mut loose = crate::loose::Tracker::default();
    let mut clock_tracker = crate::fields::MatchClockTracker::default();
    let mut weapons = crate::fields::WeaponRegistry::default();
    parser
        .run_to_end_with_properties(Some(&filter), |ctx| {
            let tick = ctx.tick();
            builder.observe_tick(tick);
            hud_builder.observe_tick(tick);
            hud_builder.push_match_clock(tick, clock_tracker.read(ctx));
            crate::fields::read_player_rows(ctx, &keys, &ctrl_keys, &mut weapons, |row| {
                builder.push(row);
                hud_builder.push(row);
            });
            fires.read(ctx);
            loose.read(ctx);
            // Some players change hands all the time, but not faster than this.
            if tick % 8 == 0 {
                crate::fields::read_hands(ctx, &keys, &ctrl_keys, |player, hands| {
                    hud_builder.push_hands(player, tick, hands);
                });
            }
        })
        .map_err(|e| crate::DemoError::Parse(e.to_string()))?;
    let mut hud = hud_builder.finish();
    hud.fires = fires.finish(hud.last_tick);
    hud.loose = loose.finish();
    let mut built = builder.finish(started);
    built.store.weapon_names = weapons.names;
    built.diagnostics.tick_rate_source = tick_rate_info.source;
    Ok((built, hud))
}

pub fn build_tick_store(path: &Path) -> crate::Result<BuiltTickStore> {
    let parser = AwpyParser::from_file(path).map_err(|e| crate::DemoError::Parse(e.to_string()))?;
    parser
        .verify()
        .map_err(|e| crate::DemoError::Invalid(e.to_string()))?;
    let init = parser
        .parse_init()
        .map_err(|e| crate::DemoError::Parse(e.to_string()))?;
    let tick_rate_info = crate::fields::tick_rate_from_context(&init);
    build_tick_store_and_hud_from_parser(&parser, &init, tick_rate_info).map(|(store, _)| store)
}

/// Recoil moves the view by a few degrees. Demos recorded by servers fill the base-angle fields
/// with unrelated values near 88 or 265 instead, which would throw the view and every bullet
/// line off, so those count as no recoil.
fn recoil_or_none(punch: [f32; 2]) -> [f32; 2] {
    if punch.iter().all(|angle| angle.abs() <= 45.0) {
        punch
    } else {
        [0.0; 2]
    }
}

impl TickStore {
    pub fn tick_count(&self) -> usize {
        if self.last_tick < self.first_tick {
            0
        } else {
            usize::try_from(self.last_tick - self.first_tick + 1).unwrap_or(0)
        }
    }

    pub fn row_for_tick(&self, tick: i32) -> Option<usize> {
        if tick < self.first_tick || tick > self.last_tick {
            return None;
        }
        usize::try_from(tick - self.first_tick).ok()
    }

    pub fn player_index(&self, player: &PlayerId) -> Option<usize> {
        self.players.iter().position(|column| &column.id == player)
    }

    pub fn validate(&self) -> std::result::Result<(), String> {
        if !self.tick_rate.is_finite() || self.tick_rate <= 0.0 {
            return Err("tick_rate must be finite and positive".into());
        }
        let count = self.tick_count();
        for column in &self.players {
            let lengths = [
                ("alive", column.alive.len()),
                ("pos", column.pos.len()),
                ("eye", column.eye.len()),
                ("eye_height", column.eye_height.len()),
                ("punch", column.punch.len()),
                ("buttons", column.buttons.len()),
                ("flags", column.flags.len()),
                ("weapon", column.weapon.len()),
                ("hp_armor", column.hp_armor.len()),
                ("money", column.money.len()),
                ("equipment_value", column.equipment_value.len()),
                ("flash", column.flash.len()),
                ("fov", column.fov.len()),
                ("team", column.team.len()),
                ("pos_valid", column.pos_valid.len()),
            ];
            for (name, len) in lengths {
                if len != count {
                    return Err(format!(
                        "column {} for {} has {} rows, expected {}",
                        name,
                        column.id.display_key(),
                        len,
                        count
                    ));
                }
            }
            if !column.duck.is_empty() && column.duck.len() != count {
                return Err("duck column length mismatch".into());
            }
            if self.velocity_storage == VelocityStorage::Stored && column.vel.len() != count {
                return Err("stored velocity column length mismatch".into());
            }
            if self.velocity_storage == VelocityStorage::DerivedFromPosition
                && !column.vel.is_empty()
            {
                return Err("derived velocity column length mismatch".into());
            }
        }
        Ok(())
    }

    pub fn player_row(&self, player: &PlayerId, tick: i32) -> Option<PlayerTickState> {
        let index = self.player_index(player)?;
        self.row_by_index(index, tick)
    }

    fn row_by_index(&self, index: usize, tick: i32) -> Option<PlayerTickState> {
        let row = self.row_for_tick(tick)?;
        let col = self.players.get(index)?;
        let position = col.pos_valid[row]
            .then(|| WorldPoint::new(col.pos[row][0], col.pos[row][1], col.pos[row][2]));
        let flags_value = col.flags[row];
        let weapon_id = (col.weapon[row] != u16::MAX).then_some(col.weapon[row]);
        Some(PlayerTickState {
            id: PlayerId::canonical(col.id.steam_id, col.id.slot),
            tick: Tick(tick),
            alive: col.alive[row],
            position,
            velocity: self.velocity_at_by_index(index, tick).unwrap_or([0.0; 3]),
            view: ViewAngles::new(col.eye[row][0], col.eye[row][1]),
            eye_height: col.eye_height[row],
            punch: recoil_or_none(col.punch[row]),
            buttons: col.buttons[row],
            flags: flags_value,
            weapon_id,
            health: i32::from(col.hp_armor[row][0]),
            armor: i32::from(col.hp_armor[row][1]),
            money: i32::from(col.money[row]),
            equipment_value: i32::from(col.equipment_value[row]),
            flash: col.flash[row],
            fov: col.fov[row],
            team: u8_to_team(col.team[row]),
            is_crouched: flags::has(flags_value, flags::CROUCHED),
            is_walking: flags::has(flags_value, flags::WALKING),
            is_jumping: flags::has(flags_value, flags::AIRBORNE),
            is_scoped: flags::has(flags_value, flags::SCOPED),
            is_defusing: flags::has(flags_value, flags::DEFUSING),
            has_bomb: flags::has(flags_value, flags::HAS_BOMB),
            has_defuser: flags::has(flags_value, flags::HAS_DEFUSER),
            has_helmet: flags::has(flags_value, flags::HAS_HELMET),
        })
    }

    /// The last tick up to `tick` at which `player` was alive.
    pub fn last_living_tick(&self, player: &PlayerId, tick: i32) -> Option<i32> {
        let column = &self.players[self.player_index(player)?];
        let last = tick.min(self.first_tick + column.alive.len() as i32 - 1);
        let rows = column.alive.get(..=self.row_for_tick(last)?)?;
        let row = rows.iter().rposition(|alive| *alive)?;
        Some(self.first_tick + row as i32)
    }

    pub fn players_at_exact(&self, tick: i32) -> Vec<PlayerTickState> {
        (0..self.players.len())
            .filter_map(|index| self.row_by_index(index, tick))
            .collect()
    }

    pub fn players_at_fractional(&self, tick: f64) -> Vec<PlayerTickState> {
        if !tick.is_finite() {
            return Vec::new();
        }
        let floor = tick.floor() as i32;
        let frac = (tick - f64::from(floor)) as f32;
        let Some(lo_row) = self.row_for_tick(floor) else {
            return Vec::new();
        };
        let Some(hi_row) = self.row_for_tick(floor + 1) else {
            return self.players_at_exact(floor);
        };
        let mut out = Vec::with_capacity(self.players.len());
        for index in 0..self.players.len() {
            let col = &self.players[index];
            let Some(a) = self.row_by_index(index, floor) else {
                continue;
            };
            let Some(b) = self.row_by_index(index, floor + 1) else {
                out.push(a);
                continue;
            };
            if !a.alive || !b.alive || !col.pos_valid[lo_row] || !col.pos_valid[hi_row] {
                out.push(if frac < 0.5 { a } else { b });
                continue;
            }
            let pa = a.position.unwrap_or(WorldPoint::ZERO);
            let pb = b.position.unwrap_or(WorldPoint::ZERO);
            if pa.distance(pb) > TRANSFER_DISTANCE_HAMMER_UNITS {
                out.push(if frac < 0.5 { a } else { b });
                continue;
            }
            let view = a.view.lerp_degrees(b.view, frac.clamp(0.0, 1.0));
            let mut state = if frac < 0.5 { a } else { b };
            state.position = Some(pa.lerp(pb, frac.clamp(0.0, 1.0)));
            state.view = view;
            out.push(state);
        }
        out
    }

    pub fn velocity_at(&self, player: &PlayerId, tick: i32) -> Option<[f32; 3]> {
        let index = self.player_index(player)?;
        self.velocity_at_by_index(index, tick)
    }

    pub fn player_states_slice(&self, player: &PlayerId) -> Option<&PlayerColumns> {
        self.player_index(player)
            .and_then(|index| self.players.get(index))
    }

    fn velocity_at_by_index(&self, index: usize, tick: i32) -> Option<[f32; 3]> {
        let row = self.row_for_tick(tick)?;
        let col = self.players.get(index)?;
        if self.velocity_storage == VelocityStorage::Stored {
            return Some(col.vel[row]);
        }
        if !col.alive[row] || !col.pos_valid[row] {
            return Some([0.0; 3]);
        }
        let neighbor = if row + 1 < self.tick_count() {
            row + 1
        } else if row > 0 {
            row - 1
        } else {
            return Some([0.0; 3]);
        };
        if !col.alive[neighbor] || !col.pos_valid[neighbor] {
            return Some([0.0; 3]);
        }
        let p0 = col.pos[row];
        let p1 = col.pos[neighbor];
        let dist =
            WorldPoint::new(p0[0], p0[1], p0[2]).distance(WorldPoint::new(p1[0], p1[1], p1[2]));
        if dist > TRANSFER_DISTANCE_HAMMER_UNITS {
            return Some([0.0; 3]);
        }
        let dt = 1.0 / self.tick_rate.max(1.0);
        let sign = if neighbor > row { 1.0 } else { -1.0 };
        Some([
            (p1[0] - p0[0]) * sign / dt,
            (p1[1] - p0[1]) * sign / dt,
            (p1[2] - p0[2]) * sign / dt,
        ])
    }

    pub fn memory_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        bytes += self.weapon_names.iter().map(|s| s.len() + 1).sum::<usize>();
        bytes += self
            .player_info
            .iter()
            .map(|p| p.name.len() + p.team_clan_name.as_ref().map_or(0, String::len) + 64)
            .sum::<usize>();
        for col in &self.players {
            let mut c = 0usize;
            c += col.alive.len() * std::mem::size_of::<bool>();
            c += col.pos.len() * std::mem::size_of::<[f32; 3]>();
            c += col.vel.len() * std::mem::size_of::<[f32; 3]>();
            c += col.eye.len() * std::mem::size_of::<[f32; 2]>();
            c += col.eye_height.len() * std::mem::size_of::<f32>();
            c += col.duck.len() * std::mem::size_of::<u8>();
            c += col.punch.len() * std::mem::size_of::<[f32; 2]>();
            c += col.buttons.len() * std::mem::size_of::<u64>();
            c += col.flags.len() * std::mem::size_of::<u16>();
            c += col.weapon.len() * std::mem::size_of::<u16>();
            c += col.hp_armor.len() * std::mem::size_of::<[u8; 2]>();
            c += col.money.len() * std::mem::size_of::<u16>();
            c += col.equipment_value.len() * std::mem::size_of::<u16>();
            c += col.flash.len() * std::mem::size_of::<f32>();
            c += col.fov.len() * std::mem::size_of::<u8>();
            c += col.team.len() * std::mem::size_of::<u8>();
            c += col.pos_valid.len() * std::mem::size_of::<bool>();
            c += std::mem::size_of::<PlayerId>();
            bytes += c;
        }
        bytes
    }

    pub fn trim_to_budget(&mut self, limit: usize) -> bool {
        if self.memory_bytes() <= limit {
            return true;
        }
        if self.velocity_storage == VelocityStorage::Stored {
            self.derive_velocity();
        }
        self.memory_bytes() <= limit
    }

    pub fn derive_velocity(&mut self) {
        for col in &mut self.players {
            col.vel.clear();
            col.vel.shrink_to_fit();
        }
        self.velocity_storage = VelocityStorage::DerivedFromPosition;
    }

    pub fn health(&self, player: &PlayerId, tick: i32) -> Option<i32> {
        self.player_row(player, tick).map(|state| state.health)
    }

    pub fn snapshot_compatible(&self, snapshot: &TickSnapshot) -> bool {
        snapshot.players.iter().all(|player| {
            let Some(row) = self.player_row(&player.id, snapshot.tick.get()) else {
                return false;
            };
            row.position == player.position
                && row.view == player.view
                && row.health == player.health
        })
    }
}

#[cfg(test)]
mod recoil_tests {
    use super::recoil_or_none;

    #[test]
    fn punch_values_that_cannot_be_recoil_are_dropped() {
        assert_eq!(recoil_or_none([-3.5, 1.25]), [-3.5, 1.25]);
        for stored in [[88.396_49, 85.457_31], [0.5, 262.781_74], [f32::NAN, 0.0]] {
            assert_eq!(recoil_or_none(stored), [0.0; 2]);
        }
    }
}
