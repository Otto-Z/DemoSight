//! HUD-only sidecar columns layered over `TickStore`.
//!
//! The core `TickStore`, `PlayerColumns`, and `PlayerTickState` types keep their
//! original public field sets so literal constructors remain source compatible.
//! Ammo, inventory, crosshair history, MVP counts and match-clock samples live
//! here and are attached to `DemoDocument`.

use demosight_domain::{DemoEvent, EventKind, PlayerId, PlayerMatchStats, RoundInfo};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Dense match-clock and bomb state aligned with tick rows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MatchClockColumns {
    pub round_time_remaining_ticks: Vec<u16>,
    pub bomb_planted: Vec<bool>,
    pub bomb_countdown_ticks: Vec<u16>,
}

/// Resolved match-clock sample for one tick.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MatchClockSample {
    pub round_time_remaining_ticks: Option<u16>,
    pub bomb_planted: bool,
    pub bomb_countdown_ticks: Option<u16>,
}

/// HUD columns for one player, aligned with the owning `HudStore` tick rows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerHudColumns {
    pub id: PlayerId,
    pub clip_ammo: Vec<u16>,
    pub reserve_ammo: Vec<u16>,
    pub inventory: Vec<[u16; 8]>,
    pub grenade_counts: Vec<[u8; 5]>,
    pub crosshair_history: Vec<(i32, String)>,
    /// Per-tick controller `m_iMVPs`; `u32::MAX` means the field was absent.
    pub mvps: Vec<u32>,
}

/// How a player set up the hands they see in the first person.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hands {
    pub is_left: bool,
    /// To the right, ahead and up, in inches.
    pub offset: [f32; 3],
    pub fov: f32,
}

impl Default for Hands {
    /// The game's own.
    fn default() -> Self {
        Self {
            is_left: false,
            offset: [1.0, 1.0, -1.0],
            fov: 60.0,
        }
    }
}

/// Every change a player made to their hands, by tick.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerHands {
    pub id: PlayerId,
    pub changes: Vec<(i32, Hands)>,
}

/// Point-in-time HUD sidecar state for one player.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerHudState {
    pub id: PlayerId,
    pub clip_ammo: Option<u16>,
    pub reserve_ammo: Option<u16>,
    pub inventory: Vec<u16>,
    pub grenade_counts: [u8; 5],
    pub crosshair_code: Option<String>,
    pub mvp_count: Option<u32>,
}

/// HUD-only sidecar store. Tick alignment mirrors `TickStore`; the sidecar is
/// owned by `DemoDocument` and cached alongside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudStore {
    pub first_tick: i32,
    pub last_tick: i32,
    pub players: Vec<PlayerHudColumns>,
    pub match_clock: MatchClockColumns,
    pub hands: Vec<PlayerHands>,
    pub fires: Vec<demosight_domain::FireSpread>,
    /// The weapons that nobody carries.
    pub loose: Vec<crate::loose::Loose>,
}

impl Default for HudStore {
    fn default() -> Self {
        Self {
            first_tick: 0,
            last_tick: -1,
            players: Vec::new(),
            match_clock: MatchClockColumns::default(),
            hands: Vec::new(),
            fires: Vec::new(),
            loose: Vec::new(),
        }
    }
}

impl HudStore {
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
        let count = self.tick_count();
        if count == 0 {
            if self.players.iter().all(|column| {
                column.clip_ammo.is_empty()
                    && column.reserve_ammo.is_empty()
                    && column.inventory.is_empty()
                    && column.grenade_counts.is_empty()
                    && column.mvps.is_empty()
                    && column.crosshair_history.is_empty()
            }) && self.match_clock.round_time_remaining_ticks.is_empty()
                && self.match_clock.bomb_planted.is_empty()
                && self.match_clock.bomb_countdown_ticks.is_empty()
            {
                return Ok(());
            }
            return Err("empty HUD store has non-empty columns".into());
        }
        for column in &self.players {
            let lengths = [
                ("clip_ammo", column.clip_ammo.len()),
                ("reserve_ammo", column.reserve_ammo.len()),
                ("inventory", column.inventory.len()),
                ("grenade_counts", column.grenade_counts.len()),
                ("mvps", column.mvps.len()),
            ];
            for (name, len) in lengths {
                if len != count {
                    return Err(format!(
                        "HUD column {} for {} has {} rows, expected {}",
                        name,
                        column.id.display_key(),
                        len,
                        count
                    ));
                }
            }
            for pair in column.crosshair_history.windows(2) {
                if pair[0].0 >= pair[1].0 {
                    return Err("HUD crosshair_history ticks must be strictly increasing".into());
                }
            }
            for (history_tick, _) in &column.crosshair_history {
                if *history_tick < self.first_tick || *history_tick > self.last_tick {
                    return Err("HUD crosshair_history tick out of range".into());
                }
            }
        }
        if self.match_clock.round_time_remaining_ticks.len() != count
            || self.match_clock.bomb_planted.len() != count
            || self.match_clock.bomb_countdown_ticks.len() != count
        {
            return Err("HUD match_clock column length mismatch".into());
        }
        Ok(())
    }

    pub fn player_hud(&self, player: &PlayerId, tick: i32) -> Option<PlayerHudState> {
        let row = self.row_for_tick(tick)?;
        let index = self.player_index(player)?;
        let column = self.players.get(index)?;
        Some(PlayerHudState {
            id: column.id.clone(),
            clip_ammo: (column.clip_ammo[row] != u16::MAX).then_some(column.clip_ammo[row]),
            reserve_ammo: (column.reserve_ammo[row] != u16::MAX)
                .then_some(column.reserve_ammo[row]),
            inventory: column.inventory[row]
                .iter()
                .copied()
                .filter(|value| *value != u16::MAX)
                .collect(),
            grenade_counts: column.grenade_counts[row],
            crosshair_code: column
                .crosshair_history
                .iter()
                .rev()
                .find(|(history_tick, _)| *history_tick <= tick)
                .or_else(|| column.crosshair_history.first())
                .map(|(_, code)| code.clone()),
            mvp_count: (column.mvps[row] != u32::MAX).then_some(column.mvps[row]),
        })
    }

    pub fn crosshair_at(&self, player: &PlayerId, tick: i32) -> Option<&str> {
        let index = self.player_index(player)?;
        let column = self.players.get(index)?;
        column
            .crosshair_history
            .iter()
            .rev()
            .find(|(history_tick, _)| *history_tick <= tick)
            .or_else(|| column.crosshair_history.first())
            .map(|(_, code)| code.as_str())
    }

    /// Before the first change that is known, the player had it already.
    pub fn hands_at(&self, player: &PlayerId, tick: i32) -> Hands {
        let changes = self.hands.iter().find(|hands| &hands.id == player);
        let changes = changes.map_or(&[][..], |hands| &hands.changes);
        let known = changes.partition_point(|(since, _)| *since <= tick);
        let shown = changes.get(known.saturating_sub(1));
        shown.map_or_else(Hands::default, |(_, hands)| *hands)
    }

    pub fn match_clock_at(&self, tick: i32) -> Option<MatchClockSample> {
        let row = self.row_for_tick(tick)?;
        let round = self.match_clock.round_time_remaining_ticks.get(row)?;
        let planted = *self.match_clock.bomb_planted.get(row)?;
        let countdown = *self.match_clock.bomb_countdown_ticks.get(row)?;
        Some(MatchClockSample {
            round_time_remaining_ticks: (*round != u16::MAX).then_some(*round),
            bomb_planted: planted,
            bomb_countdown_ticks: (countdown != u16::MAX).then_some(countdown),
        })
    }

    pub fn memory_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        bytes +=
            self.match_clock.round_time_remaining_ticks.capacity() * std::mem::size_of::<u16>();
        bytes += self.match_clock.bomb_planted.capacity() * std::mem::size_of::<bool>();
        bytes += self.match_clock.bomb_countdown_ticks.capacity() * std::mem::size_of::<u16>();
        for column in &self.players {
            bytes += column.clip_ammo.capacity() * std::mem::size_of::<u16>();
            bytes += column.reserve_ammo.capacity() * std::mem::size_of::<u16>();
            bytes += column.inventory.capacity() * std::mem::size_of::<[u16; 8]>();
            bytes += column.grenade_counts.capacity() * std::mem::size_of::<[u8; 5]>();
            bytes += column.mvps.capacity() * std::mem::size_of::<u32>();
            bytes += column
                .crosshair_history
                .iter()
                .map(|(_, code)| std::mem::size_of::<(i32, String)>() + code.len())
                .sum::<usize>();
            bytes += std::mem::size_of::<PlayerId>();
        }
        bytes
    }
}

/// Rebuild a `HudStore` from raw rows, mirroring the tick-store builder's
/// forward-fill and reconnect semantics. Production parsing feeds the same
/// decoded rows to both builders in one parser pass.
#[derive(Debug)]
pub struct HudStoreBuilder {
    first_tick: i32,
    last_tick: i32,
    initialized_range: bool,
    players: Vec<PlayerHudColumns>,
    player_index: HashMap<PlayerId, usize>,
    seen_tick: Vec<bool>,
    explicit_rows: Vec<Vec<bool>>,
    match_clock: MatchClockColumns,
    hands: Vec<PlayerHands>,
}

impl HudStoreBuilder {
    pub fn new(first_tick: i32, last_tick: i32) -> Self {
        let first = first_tick.min(last_tick);
        let last = first_tick.max(last_tick);
        let tick_count = usize::try_from(last - first + 1).unwrap_or(0);
        Self {
            first_tick: first,
            last_tick: last,
            initialized_range: true,
            players: Vec::new(),
            player_index: HashMap::new(),
            seen_tick: vec![false; tick_count],
            explicit_rows: Vec::new(),
            match_clock: MatchClockColumns {
                round_time_remaining_ticks: vec![u16::MAX; tick_count],
                bomb_planted: vec![false; tick_count],
                bomb_countdown_ticks: vec![u16::MAX; tick_count],
            },
            hands: Vec::new(),
        }
    }

    pub fn streaming() -> Self {
        Self {
            first_tick: 0,
            last_tick: 0,
            initialized_range: false,
            players: Vec::new(),
            player_index: HashMap::new(),
            seen_tick: Vec::new(),
            explicit_rows: Vec::new(),
            match_clock: MatchClockColumns::default(),
            hands: Vec::new(),
        }
    }

    pub fn observe_tick(&mut self, tick: i32) {
        if !self.initialized_range {
            self.first_tick = tick;
            self.last_tick = tick;
            self.initialized_range = true;
            self.seen_tick.resize(1, false);
            return;
        }
        if tick < self.first_tick {
            let grow = usize::try_from(self.first_tick - tick).unwrap_or(0);
            self.first_tick = tick;
            let tick_count = self.seen_tick.len().saturating_add(grow);
            self.seen_tick.resize(tick_count, false);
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
            let old_seen = self.seen_tick.len().saturating_sub(grow);
            if old_seen > 0 {
                self.seen_tick.copy_within(0..old_seen, grow);
                self.seen_tick[..grow].fill(false);
            }
            for col in &mut self.players {
                shift(&mut col.clip_ammo, grow, u16::MAX);
                shift(&mut col.reserve_ammo, grow, u16::MAX);
                shift(&mut col.inventory, grow, [u16::MAX; 8]);
                shift(&mut col.grenade_counts, grow, [0; 5]);
                shift(&mut col.mvps, grow, u32::MAX);
            }
            shift(
                &mut self.match_clock.round_time_remaining_ticks,
                grow,
                u16::MAX,
            );
            shift(&mut self.match_clock.bomb_planted, grow, false);
            shift(&mut self.match_clock.bomb_countdown_ticks, grow, u16::MAX);
            self.last_tick = self.last_tick.max(tick);
            return;
        }
        self.last_tick = self.last_tick.max(tick);
        let needed = usize::try_from(self.last_tick - self.first_tick + 1).unwrap_or(0);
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
        let index = self.players.len();
        self.players.push(PlayerHudColumns {
            id: id.clone(),
            clip_ammo: Vec::new(),
            reserve_ammo: Vec::new(),
            inventory: Vec::new(),
            grenade_counts: Vec::new(),
            crosshair_history: Vec::new(),
            mvps: Vec::new(),
        });
        self.explicit_rows.push(vec![false; self.seen_tick.len()]);
        self.player_index.insert(id.clone(), index);
        index
    }

    fn extend_column_to(column: &mut PlayerHudColumns, len: usize) {
        if column.clip_ammo.len() >= len {
            return;
        }
        column.clip_ammo.resize(len, u16::MAX);
        column.reserve_ammo.resize(len, u16::MAX);
        column.inventory.resize(len, [u16::MAX; 8]);
        column.grenade_counts.resize(len, [0; 5]);
        column.mvps.resize(len, u32::MAX);
    }

    pub fn push(&mut self, row: &crate::fields::RawPlayerTick) {
        if !self.initialized_range {
            self.observe_tick(row.tick.get());
        }
        self.observe_tick(row.tick.get());
        let Some(offset) = row.tick.get().checked_sub(self.first_tick) else {
            return;
        };
        let Ok(index) = usize::try_from(offset) else {
            return;
        };
        if index >= self.seen_tick.len() {
            return;
        }
        let player_pos = self.ensure_player(&row.id);
        self.explicit_rows[player_pos][index] = true;
        self.seen_tick[index] = true;
        Self::extend_column_to(&mut self.players[player_pos], index + 1);
        let column = &mut self.players[player_pos];
        column.clip_ammo[index] = row.clip_ammo.unwrap_or(u16::MAX);
        column.reserve_ammo[index] = row.reserve_ammo.unwrap_or(u16::MAX);
        let mut inventory = [u16::MAX; 8];
        for (slot, value) in row.inventory.iter().take(8).enumerate() {
            inventory[slot] = *value;
        }
        column.inventory[index] = inventory;
        column.grenade_counts[index] = row.grenade_counts;
        column.mvps[index] = row.mvp_count.unwrap_or(u32::MAX);
        if let Some(code) = row.crosshair_code.as_ref().filter(|code| !code.is_empty()) {
            match column.crosshair_history.last_mut() {
                Some((last_tick, last_code)) if *last_tick == row.tick.get() => {
                    *last_code = code.clone();
                }
                Some((last_tick, last_code)) if *last_tick < row.tick.get() => {
                    if *last_code != *code {
                        column
                            .crosshair_history
                            .push((row.tick.get(), code.clone()));
                    }
                }
                Some(_) => {
                    if let Some(existing) = column
                        .crosshair_history
                        .iter_mut()
                        .find(|(tick, _)| *tick == row.tick.get())
                    {
                        existing.1 = code.clone();
                    } else {
                        column
                            .crosshair_history
                            .push((row.tick.get(), code.clone()));
                        column.crosshair_history.sort_by_key(|(tick, _)| *tick);
                    }
                }
                None => column
                    .crosshair_history
                    .push((row.tick.get(), code.clone())),
            }
        }
    }

    /// `tick` is not before that of an earlier call.
    pub fn push_hands(&mut self, id: PlayerId, tick: i32, hands: Hands) {
        let known = self.hands.iter().position(|player| player.id == id);
        let index = known.unwrap_or_else(|| {
            self.hands.push(PlayerHands {
                id,
                changes: Vec::new(),
            });
            self.hands.len() - 1
        });
        let changes = &mut self.hands[index].changes;
        if changes.last().is_none_or(|(_, last)| *last != hands) {
            changes.push((tick, hands));
        }
    }

    pub fn push_match_clock(&mut self, tick: i32, clock: crate::fields::RawMatchClock) {
        if !self.initialized_range {
            self.observe_tick(tick);
        }
        self.observe_tick(tick);
        let Some(offset) = tick.checked_sub(self.first_tick) else {
            return;
        };
        let Ok(index) = usize::try_from(offset) else {
            return;
        };
        if index >= self.seen_tick.len() {
            return;
        }
        let len = index + 1;
        if self.match_clock.round_time_remaining_ticks.len() < len {
            self.match_clock
                .round_time_remaining_ticks
                .resize(len, u16::MAX);
        }
        if self.match_clock.bomb_planted.len() < len {
            self.match_clock.bomb_planted.resize(len, false);
        }
        if self.match_clock.bomb_countdown_ticks.len() < len {
            self.match_clock.bomb_countdown_ticks.resize(len, u16::MAX);
        }
        self.match_clock.round_time_remaining_ticks[index] =
            clock.round_time_remaining_ticks.unwrap_or(u16::MAX);
        self.match_clock.bomb_planted[index] = clock.bomb_planted;
        self.match_clock.bomb_countdown_ticks[index] =
            clock.bomb_countdown_ticks.unwrap_or(u16::MAX);
    }

    fn fill_suffixes(&mut self) {
        let tick_count = self.seen_tick.len();
        for (player_pos, column) in self.players.iter_mut().enumerate() {
            Self::extend_column_to(column, tick_count);
            let explicit = &self.explicit_rows[player_pos];
            let mut last_clip = u16::MAX;
            let mut last_reserve = u16::MAX;
            let mut last_inventory = [u16::MAX; 8];
            let mut last_grenades = [0u8; 5];
            let mut last_mvps = u32::MAX;
            for index in 0..tick_count {
                if explicit[index] {
                    last_clip = column.clip_ammo[index];
                    last_reserve = column.reserve_ammo[index];
                    last_inventory = column.inventory[index];
                    last_grenades = column.grenade_counts[index];
                    last_mvps = column.mvps[index];
                } else {
                    column.clip_ammo[index] = last_clip;
                    column.reserve_ammo[index] = last_reserve;
                    column.inventory[index] = last_inventory;
                    column.grenade_counts[index] = last_grenades;
                    column.mvps[index] = last_mvps;
                }
            }
        }
        self.match_clock
            .round_time_remaining_ticks
            .resize(tick_count, u16::MAX);
        self.match_clock.bomb_planted.resize(tick_count, false);
        self.match_clock
            .bomb_countdown_ticks
            .resize(tick_count, u16::MAX);
    }

    pub fn finish(mut self) -> HudStore {
        self.fill_suffixes();
        if !self.initialized_range {
            self.first_tick = 0;
            self.last_tick = -1;
        }
        HudStore {
            first_tick: self.first_tick,
            last_tick: self.last_tick,
            players: self.players,
            match_clock: self.match_clock,
            hands: self.hands,
            fires: Vec::new(),
            loose: Vec::new(),
        }
    }
}

/// HUD-side scoreboard row. The shared `PlayerMatchStats` type remains
/// field-compatible with C1; damage and MVP availability live in this sidecar.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HudPlayerMatchStats {
    pub player: PlayerId,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub damage: u32,
    pub mvps: Option<u32>,
}

impl HudPlayerMatchStats {
    pub fn from_base(row: &PlayerMatchStats, damage: u32, mvps: Option<u32>) -> Self {
        Self {
            player: row.player.clone(),
            kills: row.kills,
            deaths: row.deaths,
            assists: row.assists,
            damage,
            mvps,
        }
    }
}

/// Correlate raw `player_death` records with typed kill extras so the HUD can
/// expose the optional attacker-blind flag without changing the baseline event
/// schema. A missing key stays `None` (`null` in JSON).
pub fn attach_attacker_blind_flags(events: &mut [DemoEvent], raw_events: &[awpy::GameEvent]) {
    fn handles_match(raw: &awpy::GameEvent, kill: &DemoEvent) -> bool {
        let read_i64 = |name: &str| {
            raw.keys
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .and_then(|(_, value)| value.parse::<i64>().ok())
        };
        let extra_entity_id = |key: &str| {
            kill.extra
                .get(key)
                .and_then(serde_json::Value::as_i64)
                .map(|id| id as i32)
        };
        let pawn_matches = |key: &str, extra_key: &str, canonical: Option<&PlayerId>| {
            let Some(raw_value) = read_i64(key) else {
                return false;
            };
            let target_slot = extra_entity_id(extra_key).or_else(|| canonical.and_then(|p| p.slot));
            let Some(slot) = target_slot else {
                return false;
            };
            (raw_value as i32) & 0x7FFF == slot
        };
        pawn_matches("attacker_pawn", "attacker_entity_id", kill.actor.as_ref())
            && pawn_matches("userid_pawn", "victim_entity_id", kill.target.as_ref())
    }
    for event in events
        .iter_mut()
        .filter(|event| event.kind == EventKind::Kill)
    {
        let Some(raw) = raw_events.iter().find(|raw| {
            raw.tick == event.tick.get() && raw.name == "player_death" && handles_match(raw, event)
        }) else {
            continue;
        };
        let blind = raw
            .keys
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("attackerblind"))
            .map(|(_, value)| match value.trim() {
                "1" | "true" | "True" => Some(true),
                "0" | "false" | "False" => Some(false),
                _ => None,
            });
        if let Some(blind) = blind
            && let Some(object) = event.extra.as_object_mut()
        {
            object.insert(
                "attacker_blind".to_string(),
                blind.map_or(serde_json::Value::Null, serde_json::Value::Bool),
            );
        }
    }
}

/// Attach per-player integer damage and official MVP counts to the baseline
/// scoreboard returned by `events::compute_scoreboard`.
pub fn enrich_scoreboard(
    scoreboard: &[PlayerMatchStats],
    damages: &[DemoEvent],
    rounds: &[RoundInfo],
    mvp_by_player: &std::collections::HashMap<PlayerId, u32>,
) -> Vec<HudPlayerMatchStats> {
    // Reuse the same round attribution rules as events::compute_scoreboard.
    let starts: Vec<i32> = rounds.iter().map(|r| r.first_tick().get()).collect();
    let mut freeze: Vec<(i32, i32)> = rounds
        .iter()
        .filter_map(|r| match (r.start_tick, r.freeze_end_tick) {
            (Some(s), Some(e)) if s.get() < e.get() => Some((s.get(), e.get())),
            _ => None,
        })
        .collect();
    freeze.sort_unstable();
    let in_freeze = |tick: i32| -> bool {
        let index = freeze.partition_point(|(start, _)| *start <= tick);
        index > 0 && tick < freeze[index - 1].1
    };
    let counted = |tick: i32| -> Option<usize> {
        if in_freeze(tick) {
            return None;
        }
        let idx = starts.partition_point(|start| *start <= tick);
        if idx == 0 {
            return None;
        }
        let round = &rounds[idx - 1];
        let knife = round.is_knife_round;
        (!knife).then_some(idx - 1)
    };
    let mut victim_health: std::collections::HashMap<(usize, PlayerId), i32> =
        std::collections::HashMap::new();
    let mut damage_totals: std::collections::HashMap<PlayerId, u32> =
        std::collections::HashMap::new();
    for event in damages {
        let Some(round_idx) = counted(event.tick.get()) else {
            continue;
        };
        let dmg = event
            .extra
            .get("dmg_health")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        let victim = event
            .target
            .clone()
            .map(|id| PlayerId::canonical(id.steam_id, id.slot));
        let health_post = event
            .extra
            .get("health_post")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0) as i32;
        let health_pre = event
            .extra
            .get("health_pre")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(100) as i32;
        let before = match &victim {
            Some(victim) => victim_health
                .insert((round_idx, victim.clone()), health_post)
                .unwrap_or(100),
            None => health_pre,
        };
        let removed = dmg.max(0).min(i64::from(before.max(0))) as u32;
        let attacker = event
            .actor
            .clone()
            .map(|id| PlayerId::canonical(id.steam_id, id.slot));
        let Some(attacker) = attacker else {
            continue;
        };
        let attacker_side = event
            .extra
            .get("attacker_side")
            .and_then(serde_json::Value::as_str);
        let victim_side = event
            .extra
            .get("victim_side")
            .and_then(serde_json::Value::as_str);
        let confirmed_enemy = matches!((attacker_side, victim_side), (Some(a), Some(v)) if a != v);
        if victim.as_ref() == Some(&attacker) || !confirmed_enemy {
            continue;
        }
        *damage_totals.entry(attacker).or_default() += removed;
    }
    scoreboard
        .iter()
        .map(|row| {
            let damage = damage_totals
                .get(&PlayerId::canonical(row.player.steam_id, row.player.slot))
                .copied()
                .unwrap_or(0);
            let mvps = mvp_by_player
                .get(&PlayerId::canonical(row.player.steam_id, row.player.slot))
                .copied();
            HudPlayerMatchStats::from_base(row, damage, mvps)
        })
        .collect()
}

#[cfg(test)]
mod hands_tests {
    use super::*;

    #[test]
    fn hands_are_those_of_the_last_change() {
        let id = PlayerId::new(Some(7), None);
        let wide = Hands {
            fov: 68.0,
            ..Hands::default()
        };
        let left = Hands {
            is_left: true,
            ..wide
        };
        let mut builder = HudStoreBuilder::streaming();
        for (tick, hands) in [(64, wide), (128, wide), (192, left)] {
            builder.push_hands(id.clone(), tick, hands);
        }
        assert_eq!(builder.hands[0].changes.len(), 2);
        let store = builder.finish();
        assert_eq!(store.hands_at(&id, 0), wide);
        assert_eq!(store.hands_at(&id, 191), wide);
        assert_eq!(store.hands_at(&id, 5000), left);
        let other = PlayerId::new(Some(8), None);
        assert_eq!(store.hands_at(&other, 191), Hands::default());
    }
}
