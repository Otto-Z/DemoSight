//! Headless HUD model builder. All player data comes from DemoDocument/TickStore.

use crate::hud_settings::HudSettings;
use demosight_demo::DemoDocument;
use demosight_demo::hudstore::{MatchClockSample, PlayerHudState};
use demosight_demo::tickstore::PlayerTickState;
use demosight_domain::{
    CrosshairSpec, DemoEvent, EventKind, PlayerId, PlayerInfo, RoundInfo, Team, Tick,
    WeaponCategory, WorldPoint, decode_crosshair_share_code,
};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct HudModel {
    pub bottom: Option<HudBottomModel>,
    pub top: Option<HudTopModel>,
    pub kill_feed: Vec<KillFeedEntry>,
    pub scoreboard: Option<ScoreboardModel>,
    pub minimap: Option<MinimapModel>,
    pub crosshair: Option<CrosshairModel>,
    /// Explicit diagnostic when a selected player has no decodable crosshair.
    pub crosshair_diagnostic: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HudBottomModel {
    pub player: PlayerId,
    pub name: String,
    pub health: i32,
    pub armor: i32,
    pub has_helmet: bool,
    pub has_defuser: bool,
    pub weapon: Option<String>,
    pub clip_ammo: Option<u16>,
    pub reserve_ammo: Option<u16>,
    pub money: i32,
    pub utility: Vec<UtilityModel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UtilityModel {
    pub name: String,
    pub count: u8,
    pub category: WeaponCategory,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HudTopModel {
    pub score_t: u16,
    pub score_ct: u16,
    pub round_number: Option<i32>,
    pub round_time_remaining: Option<f32>,
    pub bomb: Option<BombModel>,
    pub alive_t: u8,
    pub alive_ct: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BombModel {
    pub planted: bool,
    pub site: Option<String>,
    pub countdown: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KillFeedEntry {
    pub tick: Tick,
    pub attacker_name: Option<String>,
    pub victim_name: Option<String>,
    pub weapon: Option<String>,
    pub headshot: bool,
    pub penetrated: bool,
    pub through_smoke: Option<bool>,
    pub blinded: Option<bool>,
    pub noscope: Option<bool>,
    pub age_seconds: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScoreboardModel {
    pub rows: Vec<ScoreboardRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScoreboardRow {
    pub player: PlayerId,
    pub name: String,
    pub team: Team,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub damage: u32,
    pub money: i32,
    pub mvps: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MinimapModel {
    pub markers: Vec<MinimapMarker>,
    pub bomb: Option<BombModel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MinimapMarker {
    pub player: PlayerId,
    pub position: WorldPoint,
    pub team: Team,
    pub alive: bool,
    pub yaw_deg: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrosshairModel {
    pub player: PlayerId,
    pub spec: CrosshairSpec,
}

/// Build the complete HUD model at an exact tick. The settings gates remove
/// whole components; individual bottom/top sub-switches are consumed by the
/// painter so the model remains useful for tests and diagnostics.
pub fn build_hud_model(
    doc: &DemoDocument,
    selected_player: Option<&PlayerId>,
    tick: i32,
    settings: &HudSettings,
) -> HudModel {
    let store = doc.tick_store();
    let states = store.players_at_exact(tick);
    let selected = selected_player
        .and_then(|id| states.iter().find(|state| &state.id == id))
        .or_else(|| states.iter().find(|state| state.alive));
    let bottom = if settings.bottom_enabled {
        selected.and_then(|state| build_bottom(doc, state))
    } else {
        None
    };
    let (crosshair, crosshair_diagnostic) = if settings.crosshair_enabled {
        match selected {
            Some(state) => crosshair_for_code(&state.id, doc.crosshair_at(&state.id, tick)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let top_full = build_top(doc, &states, tick);
    let top = settings.top_enabled.then_some(top_full.clone());
    let kill_feed = if settings.kill_feed_enabled {
        build_kill_feed(doc, tick)
    } else {
        Vec::new()
    };
    let scoreboard = settings
        .scoreboard_enabled
        .then(|| build_scoreboard(doc, tick));
    let minimap = settings.minimap_enabled.then(|| {
        build_minimap_from_states(&states, selected.map(|s| &s.id), top_full.bomb.clone())
    });
    HudModel {
        bottom,
        top,
        kill_feed,
        scoreboard,
        minimap,
        crosshair,
        crosshair_diagnostic,
    }
}

fn normalize_rate(tick_rate: f32) -> f64 {
    if tick_rate.is_finite() && tick_rate > 0.0 {
        f64::from(tick_rate)
    } else {
        64.0
    }
}

fn build_bottom(doc: &DemoDocument, state: &PlayerTickState) -> Option<HudBottomModel> {
    let name = doc
        .players()
        .iter()
        .find(|p| p.id == state.id)
        .map(|p| p.name.clone())
        .unwrap_or_default();
    let hud = doc.hud_store().player_hud(&state.id, state.tick.get())?;
    Some(build_bottom_model(
        state,
        &hud,
        name,
        &doc.tick_store().weapon_names,
    ))
}

fn build_bottom_model(
    state: &PlayerTickState,
    hud: &PlayerHudState,
    name: String,
    weapon_names: &[String],
) -> HudBottomModel {
    let weapon = state
        .weapon_id
        .and_then(|id| weapon_names.get(id as usize))
        .filter(|name| !name.is_empty())
        .cloned();
    let utility = utility_models(hud, weapon_names);
    HudBottomModel {
        player: state.id.clone(),
        name,
        health: state.health,
        armor: state.armor,
        has_helmet: state.has_helmet,
        has_defuser: state.has_defuser,
        weapon,
        clip_ammo: hud.clip_ammo,
        reserve_ammo: hud.reserve_ammo,
        money: state.money,
        utility,
    }
}

fn utility_models(hud: &PlayerHudState, weapon_names: &[String]) -> Vec<UtilityModel> {
    let mut utility = Vec::new();
    for (index, count) in hud.grenade_counts.iter().copied().enumerate() {
        if count > 0 {
            let category = match index {
                0 => WeaponCategory::GrenadeHe,
                1 => WeaponCategory::Flashbang,
                2 => WeaponCategory::Smoke,
                3 => WeaponCategory::Molotov,
                _ => WeaponCategory::Decoy,
            };
            utility.push(UtilityModel {
                name: category.label().to_string(),
                count,
                category,
            });
        }
    }
    if utility.is_empty() {
        // Fallback when the ammo array is unavailable: count distinct grenade
        // entities from the inventory slots populated by the field probe.
        let mut counts = HashMap::new();
        for id in &hud.inventory {
            if let Some(name) = weapon_names.get(*id as usize)
                && !name.is_empty()
            {
                let category = demosight_domain::classify_weapon(name);
                if category.is_grenade() {
                    *counts.entry(category as u8).or_insert(0u8) += 1;
                }
            }
        }
        // Preserve the deterministic category order for the fallback too.
        for category in [
            WeaponCategory::GrenadeHe,
            WeaponCategory::Flashbang,
            WeaponCategory::Smoke,
            WeaponCategory::Molotov,
            WeaponCategory::Incendiary,
            WeaponCategory::Decoy,
        ] {
            let count = counts.get(&(category as u8)).copied().unwrap_or(0);
            if count > 0 {
                utility.push(UtilityModel {
                    name: category.label().to_string(),
                    count,
                    category,
                });
            }
        }
    }
    utility
}

fn build_top(doc: &DemoDocument, states: &[PlayerTickState], tick: i32) -> HudTopModel {
    let (score_t, score_ct, round_number) = score_from_rounds(doc.rounds(), tick);
    let (alive_t, alive_ct) = alive_counts(states);
    let clock = doc.match_clock_at(tick);
    let rate = normalize_rate(doc.tick_store().tick_rate);
    let round_time_remaining = clock
        .and_then(|c| c.round_time_remaining_ticks)
        .map(|v| f32::from(v) / rate as f32);
    let bomb = bomb_from_events(doc.bombs(), tick, clock, rate);
    HudTopModel {
        score_t,
        score_ct,
        round_number,
        round_time_remaining,
        bomb,
        alive_t,
        alive_ct,
    }
}

fn score_from_rounds(rounds: &[RoundInfo], tick: i32) -> (u16, u16, Option<i32>) {
    let mut score_t = 0u16;
    let mut score_ct = 0u16;
    let mut round_number = None;
    for round in rounds {
        if round.end_tick.get() <= tick {
            match round.winner_team {
                Team::Terrorist => score_t = score_t.saturating_add(1),
                Team::CounterTerrorist => score_ct = score_ct.saturating_add(1),
                _ => {}
            }
        }
        if round.contains(Tick(tick)) {
            round_number = Some(round.number);
        }
    }
    (score_t, score_ct, round_number)
}

fn alive_counts(states: &[PlayerTickState]) -> (u8, u8) {
    let alive_t = states
        .iter()
        .filter(|s| s.alive && s.team == Team::Terrorist)
        .count()
        .min(usize::from(u8::MAX)) as u8;
    let alive_ct = states
        .iter()
        .filter(|s| s.alive && s.team == Team::CounterTerrorist)
        .count()
        .min(usize::from(u8::MAX)) as u8;
    (alive_t, alive_ct)
}

fn bomb_from_events(
    events: &[DemoEvent],
    tick: i32,
    clock: Option<MatchClockSample>,
    rate: f64,
) -> Option<BombModel> {
    let mut active_event = None;
    for event in events.iter().filter(|event| event.tick.get() <= tick) {
        match event.kind {
            EventKind::BombPlanted => active_event = Some(event),
            EventKind::BombDefuse | EventKind::BombExplode => active_event = None,
            _ => {}
        }
    }
    // The TickStore clock is authoritative when present: an event may be
    // delayed or omitted, so never keep a stale planted icon after the clock
    // says the bomb is gone. Without a clock, retain the event-only fallback.
    let planted = match clock {
        Some(sample) => sample.bomb_planted,
        None => active_event.is_some(),
    };
    if !planted {
        return None;
    }
    let site = active_event
        .and_then(|event| event.extra.get("bombsite"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            events
                .iter()
                .rev()
                .filter(|event| event.tick.get() <= tick && event.kind == EventKind::BombPlanted)
                .find_map(|event| {
                    event
                        .extra
                        .get("bombsite")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
        });
    let countdown = clock
        .filter(|sample| sample.bomb_planted)
        .and_then(|sample| sample.bomb_countdown_ticks)
        .map(|v| f32::from(v) / rate as f32);
    Some(BombModel {
        planted: true,
        site,
        countdown,
    })
}

fn build_kill_feed(doc: &DemoDocument, tick: i32) -> Vec<KillFeedEntry> {
    build_kill_feed_from_events(doc.kills(), tick, doc.tick_store().tick_rate)
}

fn build_kill_feed_from_events(
    kills: &[DemoEvent],
    tick: i32,
    tick_rate: f32,
) -> Vec<KillFeedEntry> {
    let rate = normalize_rate(tick_rate);
    let mut rows: Vec<KillFeedEntry> = kills
        .iter()
        .filter_map(|event| {
            if event.kind != EventKind::Kill {
                return None;
            }
            let delta = tick.checked_sub(event.tick.get())?;
            if delta < 0 {
                return None;
            }
            let age_seconds = delta as f64 / rate;
            if age_seconds > 5.0 {
                return None;
            }
            Some(KillFeedEntry {
                tick: event.tick,
                attacker_name: event.actor_name.clone(),
                victim_name: event.target_name.clone(),
                weapon: event.weapon.clone(),
                headshot: bool_value(event.extra.get("headshot")).unwrap_or(false),
                penetrated: bool_value(event.extra.get("penetrated")).unwrap_or(false),
                through_smoke: bool_value(event.extra.get("thrusmoke")),
                blinded: bool_value(event.extra.get("attacker_blind")),
                noscope: bool_value(event.extra.get("noscope")),
                age_seconds: age_seconds as f32,
            })
        })
        .collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.tick.get()));
    rows.truncate(5);
    rows
}

fn bool_value(value: Option<&Value>) -> Option<bool> {
    value.and_then(|value| {
        if let Some(flag) = value.as_bool() {
            Some(flag)
        } else {
            value.as_i64().map(|number| number != 0)
        }
    })
}

fn build_scoreboard(doc: &DemoDocument, tick: i32) -> ScoreboardModel {
    let store = doc.tick_store();
    build_scoreboard_rows(doc.hud_scoreboard(), doc.players(), |player| {
        store
            .player_row(player, tick)
            .map(|state| state.money)
            .unwrap_or(0)
    })
}

fn build_scoreboard_rows(
    stats: &[demosight_demo::hudstore::HudPlayerMatchStats],
    players: &[PlayerInfo],
    money_for: impl Fn(&PlayerId) -> i32,
) -> ScoreboardModel {
    let mut rows: Vec<ScoreboardRow> = stats
        .iter()
        .map(|stats| {
            let info = players.iter().find(|p| p.id == stats.player);
            ScoreboardRow {
                player: stats.player.clone(),
                name: info.map(|p| p.name.clone()).unwrap_or_default(),
                team: info.map(|p| p.last_team).unwrap_or(Team::Unknown),
                kills: stats.kills,
                deaths: stats.deaths,
                assists: stats.assists,
                damage: stats.damage,
                money: money_for(&stats.player),
                mvps: stats.mvps,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        (a.team as u8)
            .cmp(&(b.team as u8))
            .then(b.kills.cmp(&a.kills))
            .then(b.deaths.cmp(&a.deaths))
            .then(b.assists.cmp(&a.assists))
            .then(a.name.cmp(&b.name))
    });
    ScoreboardModel { rows }
}

fn build_minimap_from_states(
    states: &[PlayerTickState],
    selected: Option<&PlayerId>,
    bomb: Option<BombModel>,
) -> MinimapModel {
    let markers = states
        .iter()
        .filter_map(|state| {
            state.position.map(|position| MinimapMarker {
                player: state.id.clone(),
                position,
                team: state.team,
                alive: state.alive,
                yaw_deg: state.view.yaw,
                selected: selected == Some(&state.id),
            })
        })
        .collect();
    MinimapModel { markers, bomb }
}

fn crosshair_for_code(
    player: &PlayerId,
    code: Option<&str>,
) -> (Option<CrosshairModel>, Option<String>) {
    let Some(code) = code.map(str::trim).filter(|code| !code.is_empty()) else {
        return (None, Some("当前玩家没有可用准星分享码".to_string()));
    };
    match decode_crosshair_share_code(code) {
        Ok(spec) => (
            Some(CrosshairModel {
                player: player.clone(),
                spec,
            }),
            None,
        ),
        Err(error) => (None, Some(format!("准星分享码不可用：{error}"))),
    }
}

/// The crosshair `player` has set at `tick`, when the demo holds a valid one.
pub fn crosshair_of(doc: &DemoDocument, player: &PlayerId, tick: i32) -> Option<CrosshairModel> {
    crosshair_for_code(player, doc.crosshair_at(player, tick)).0
}

pub fn utility_label(category: WeaponCategory) -> &'static str {
    category.label()
}

/// Test-only helper used by the headless model unit tests.
#[allow(clippy::too_many_arguments)]
pub fn build_hud_model_from_parts_for_test(
    states: &[PlayerTickState],
    hud_states: &[PlayerHudState],
    rounds: &[RoundInfo],
    kills: &[DemoEvent],
    bombs: &[DemoEvent],
    stats: &[demosight_demo::hudstore::HudPlayerMatchStats],
    players: &[PlayerInfo],
    selected: Option<&PlayerId>,
    tick: i32,
    tick_rate: f32,
    clock: Option<MatchClockSample>,
    weapon_names: &[String],
    money_for: impl Fn(&PlayerId) -> i32,
) -> HudModel {
    let selected_state = selected
        .and_then(|id| states.iter().find(|state| &state.id == id))
        .or_else(|| states.iter().find(|state| state.alive));
    let (score_t, score_ct, round_number) = score_from_rounds(rounds, tick);
    let (alive_t, alive_ct) = alive_counts(states);
    let rate = normalize_rate(tick_rate);
    let top = HudTopModel {
        score_t,
        score_ct,
        round_number,
        round_time_remaining: clock
            .and_then(|c| c.round_time_remaining_ticks)
            .map(|v| f32::from(v) / rate as f32),
        bomb: bomb_from_events(bombs, tick, clock, rate),
        alive_t,
        alive_ct,
    };
    let selected_hud =
        selected_state.and_then(|state| hud_states.iter().find(|hud| hud.id == state.id));
    let bottom = selected_state.zip(selected_hud).map(|(state, hud)| {
        let name = players
            .iter()
            .find(|player| player.id == state.id)
            .map(|player| player.name.clone())
            .unwrap_or_default();
        build_bottom_model(state, hud, name, weapon_names)
    });
    let (crosshair, crosshair_diagnostic) = match selected_state.zip(selected_hud) {
        Some((state, hud)) => crosshair_for_code(&state.id, hud.crosshair_code.as_deref()),
        None => (None, None),
    };
    HudModel {
        bottom,
        top: Some(top),
        kill_feed: build_kill_feed_from_events(kills, tick, tick_rate),
        scoreboard: Some(build_scoreboard_rows(stats, players, money_for)),
        minimap: Some(build_minimap_from_states(
            states,
            selected_state.map(|state| &state.id),
            bomb_from_events(bombs, tick, clock, rate),
        )),
        crosshair,
        crosshair_diagnostic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{PlayerId, ViewAngles};

    fn hud_state(id: u64) -> PlayerHudState {
        PlayerHudState {
            id: PlayerId::canonical(Some(id), Some(1)),
            clip_ammo: Some(12),
            reserve_ammo: Some(48),
            inventory: vec![0, 1],
            grenade_counts: [1, 2, 0, 1, 0],
            crosshair_code: None,
            mvp_count: None,
        }
    }

    fn state(id: u64, team: Team, alive: bool) -> PlayerTickState {
        PlayerTickState {
            id: PlayerId::canonical(Some(id), Some(1)),
            tick: Tick(100),
            alive,
            position: Some(WorldPoint::new(10.0, 20.0, 30.0)),
            velocity: [0.0; 3],
            view: ViewAngles::new(0.0, 45.0),
            eye_height: 64.0,
            punch: [0.0; 2],
            buttons: 0,
            flags: 0,
            weapon_id: Some(1),
            health: 87,
            armor: 63,
            money: 1350,
            equipment_value: 0,
            flash: 0.0,
            fov: 90,
            team,
            is_crouched: false,
            is_walking: false,
            is_jumping: false,
            is_scoped: false,
            is_defusing: false,
            has_bomb: false,
            has_defuser: true,
            has_helmet: true,
        }
    }

    fn round(number: i32, start: i32, end: i32, winner: Team) -> RoundInfo {
        RoundInfo {
            number,
            start_tick: Some(Tick(start)),
            freeze_end_tick: None,
            end_tick: Tick(end),
            official_end_tick: None,
            winner_team: winner,
            reason: "test".into(),
            is_knife_round: false,
        }
    }

    fn kill(tick: i32, extra: Value) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind: EventKind::Kill,
            raw_name: "player_death".into(),
            actor_name: Some("A".into()),
            target_name: Some("B".into()),
            weapon: Some("ak47".into()),
            extra,
            ..Default::default()
        }
    }

    #[test]
    fn bottom_model_uses_tickstore_fields_and_utility_counts() {
        let mut s = state(1, Team::Terrorist, true);
        s.weapon_id = Some(1);
        let names = vec!["ak47".to_string(), "m4a1_silencer".to_string()];
        let bottom = build_bottom_model(&s, &hud_state(1), "Alice".into(), &names);
        assert_eq!(bottom.name, "Alice");
        assert_eq!(bottom.health, 87);
        assert_eq!(bottom.armor, 63);
        assert!(bottom.has_helmet && bottom.has_defuser);
        assert_eq!(bottom.weapon.as_deref(), Some("m4a1_silencer"));
        assert_eq!(bottom.clip_ammo, Some(12));
        assert_eq!(bottom.reserve_ammo, Some(48));
        assert_eq!(bottom.money, 1350);
        assert_eq!(bottom.utility.len(), 3);
        assert_eq!(bottom.utility[0].category, WeaponCategory::GrenadeHe);
        assert_eq!(bottom.utility[0].count, 1);
        assert_eq!(bottom.utility[1].count, 2);
        assert_eq!(bottom.utility[2].category, WeaponCategory::Molotov);
    }

    #[test]
    fn top_score_round_number_and_alive_counts_use_round_boundaries() {
        let rounds = vec![
            round(1, 0, 100, Team::Terrorist),
            round(2, 101, 200, Team::CounterTerrorist),
            round(3, 201, 300, Team::Terrorist),
        ];
        assert_eq!(score_from_rounds(&rounds, 99), (0, 0, Some(1)));
        assert_eq!(score_from_rounds(&rounds, 100), (1, 0, Some(1)));
        assert_eq!(score_from_rounds(&rounds, 200), (1, 1, Some(2)));
        let states = vec![
            state(1, Team::Terrorist, true),
            state(2, Team::Terrorist, true),
            state(3, Team::Terrorist, false),
            state(4, Team::CounterTerrorist, true),
            state(5, Team::CounterTerrorist, false),
            state(6, Team::Spectator, true),
        ];
        assert_eq!(alive_counts(&states), (2, 1));
    }

    #[test]
    fn kill_feed_retains_exactly_five_seconds_and_newest_first() {
        let kills = vec![
            kill(
                0,
                serde_json::json!({"headshot": true, "thrusmoke": false, "attacker_blind": null}),
            ),
            kill(
                1,
                serde_json::json!({"noscope": true, "attacker_blind": true}),
            ),
            kill(321, serde_json::json!({})),
        ];
        let at_five = build_kill_feed_from_events(&kills, 320, 64.0);
        assert_eq!(at_five.len(), 2);
        assert_eq!(at_five[0].tick, Tick(1));
        assert_eq!(at_five[1].tick, Tick(0));
        assert!((at_five[1].age_seconds - 5.0).abs() < 1e-6);
        assert_eq!(at_five[1].blinded, None);
        assert_eq!(at_five[0].blinded, Some(true));
        assert!(at_five[0].noscope == Some(true));
        let after = build_kill_feed_from_events(&kills, 321, 64.0);
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].tick, Tick(321));
        assert_eq!(after[1].tick, Tick(1));
        assert!(after.iter().all(|entry| entry.tick != Tick(0)));
        let later = build_kill_feed_from_events(&kills, 642, 64.0);
        assert!(later.is_empty());
    }

    #[test]
    fn minimap_keeps_alive_dead_selected_yaw_and_bomb() {
        let mut a = state(1, Team::Terrorist, true);
        let mut b = state(2, Team::CounterTerrorist, false);
        a.position = Some(WorldPoint::new(1.0, 2.0, 3.0));
        b.position = Some(WorldPoint::new(4.0, 5.0, 6.0));
        b.view = ViewAngles::new(0.0, -90.0);
        let bomb = Some(BombModel {
            planted: true,
            site: Some("A".into()),
            countdown: Some(40.0),
        });
        let model = build_minimap_from_states(&[a, b.clone()], Some(&b.id), bomb.clone());
        assert_eq!(model.markers.len(), 2);
        assert!(model.markers[0].alive);
        assert!(!model.markers[1].alive);
        assert!(model.markers[1].selected);
        assert_eq!(model.markers[1].yaw_deg, -90.0);
        assert_eq!(model.bomb, bomb);
    }

    #[test]
    fn scoreboard_rows_sort_by_team_then_kills_and_keep_stats() {
        let p1 = PlayerId::canonical(Some(1), None);
        let p2 = PlayerId::canonical(Some(2), None);
        let p3 = PlayerId::canonical(Some(3), None);
        let stats = vec![
            demosight_demo::hudstore::HudPlayerMatchStats {
                player: p1.clone(),
                kills: 2,
                deaths: 1,
                assists: 0,
                damage: 100,
                mvps: None,
            },
            demosight_demo::hudstore::HudPlayerMatchStats {
                player: p2.clone(),
                kills: 5,
                deaths: 2,
                assists: 3,
                damage: 400,
                mvps: None,
            },
            demosight_demo::hudstore::HudPlayerMatchStats {
                player: p3.clone(),
                kills: 1,
                deaths: 0,
                assists: 1,
                damage: 50,
                mvps: Some(1),
            },
        ];
        let players = vec![
            PlayerInfo {
                id: p1.clone(),
                name: "T-one".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            },
            PlayerInfo {
                id: p2.clone(),
                name: "CT-two".into(),
                last_team: Team::CounterTerrorist,
                team_clan_name: None,
            },
            PlayerInfo {
                id: p3.clone(),
                name: "CT-three".into(),
                last_team: Team::CounterTerrorist,
                team_clan_name: None,
            },
        ];
        let rows = build_scoreboard_rows(&stats, &players, |id| match id.steam_id {
            Some(1) => 10,
            Some(2) => 20,
            _ => 30,
        });
        assert_eq!(rows.rows.len(), 3);
        assert_eq!(rows.rows[0].player, p1);
        assert_eq!(rows.rows[1].player, p2);
        assert_eq!(rows.rows[2].player, p3);
        assert_eq!(rows.rows[1].damage, 400);
        assert_eq!(rows.rows[1].money, 20);
        assert_eq!(rows.rows[2].mvps, Some(1));
    }

    #[test]
    fn crosshair_selection_decodes_valid_code_and_rejects_invalid() {
        let player = PlayerId::canonical(Some(42), None);
        let (model, diagnostic) = crosshair_for_code(
            &player,
            Some("CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi"),
        );
        assert!(diagnostic.is_none());
        let model = model.unwrap();
        assert_eq!(model.player, player);
        assert_eq!(model.spec.style as u8, 4);
        assert_eq!(model.spec.color, [0, 255, 0, 255]);
        let (missing, diagnostic) = crosshair_for_code(&player, None);
        assert!(missing.is_none());
        assert!(diagnostic.is_some());
        let (bad, diagnostic) = crosshair_for_code(&player, Some("CS-invalid"));
        assert!(bad.is_none());
        assert!(diagnostic.is_some());
    }

    #[test]
    fn bomb_event_without_clock_still_shows_planted_icon() {
        let planted = DemoEvent {
            tick: Tick(10),
            kind: EventKind::BombPlanted,
            extra: serde_json::json!({"bombsite": "B"}),
            ..Default::default()
        };
        let model = bomb_from_events(std::slice::from_ref(&planted), 20, None, 64.0).unwrap();
        assert!(model.planted);
        assert_eq!(model.site.as_deref(), Some("B"));
        assert_eq!(model.countdown, None);
        let unplanted_clock = MatchClockSample {
            round_time_remaining_ticks: Some(64),
            bomb_planted: false,
            bomb_countdown_ticks: Some(320),
        };
        assert!(
            bomb_from_events(
                std::slice::from_ref(&planted),
                20,
                Some(unplanted_clock),
                64.0
            )
            .is_none()
        );
        let clock = MatchClockSample {
            round_time_remaining_ticks: Some(64),
            bomb_planted: true,
            bomb_countdown_ticks: Some(320),
        };
        let model = bomb_from_events(&[], 20, Some(clock), 64.0).unwrap();
        assert!(model.planted);
        assert!((model.countdown.unwrap() - 5.0).abs() < 1e-6);
    }

    #[test]
    fn build_hud_model_from_parts_is_consistent_for_a_snapshot() {
        let a = state(1, Team::Terrorist, true);
        let b = state(2, Team::CounterTerrorist, true);
        let players = vec![
            PlayerInfo {
                id: a.id.clone(),
                name: "A".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            },
            PlayerInfo {
                id: b.id.clone(),
                name: "B".into(),
                last_team: Team::CounterTerrorist,
                team_clan_name: None,
            },
        ];
        let mut b_hud = hud_state(2);
        b_hud.crosshair_code = Some("CS9tUjYa6c597kaLJP9GDCFAhOeeujDBVJvuB2JHs4E2yD".into());
        let a_hud = hud_state(1);
        let model = build_hud_model_from_parts_for_test(
            &[a.clone(), b.clone()],
            &[a_hud, b_hud],
            &[round(1, 0, 100, Team::Terrorist)],
            &[kill(90, serde_json::json!({"headshot": true}))],
            &[],
            &[demosight_demo::hudstore::HudPlayerMatchStats {
                player: a.id.clone(),
                kills: 1,
                deaths: 0,
                assists: 0,
                damage: 100,
                mvps: None,
            }],
            &players,
            Some(&b.id),
            100,
            64.0,
            None,
            &["ak47".into(), "m4a1_silencer".into()],
            |_| 500,
        );
        assert_eq!(model.bottom.unwrap().player, b.id);
        assert_eq!(model.top.unwrap().score_t, 1);
        assert_eq!(model.kill_feed.len(), 1);
        assert!(model.crosshair.is_some());
        assert_eq!(model.scoreboard.unwrap().rows[0].kills, 1);
    }
}
