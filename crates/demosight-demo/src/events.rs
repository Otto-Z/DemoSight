//! Event source ownership, deduplication, round attribution, and K/D/A statistics.

use demosight_domain::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EventOwner {
    Generic,
    Kills,
    Damages,
    Shots,
    Bomb,
    Blinds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltEvents {
    pub events: Vec<DemoEvent>,
    pub kills: Vec<DemoEvent>,
    pub damages: Vec<DemoEvent>,
    pub shots: Vec<DemoEvent>,
    pub bombs: Vec<DemoEvent>,
    pub blinds: Vec<DemoEvent>,
    pub scoreboard: Vec<PlayerMatchStats>,
    pub duplicate_counts: BTreeMap<EventOwner, usize>,
}

impl Default for BuiltEvents {
    fn default() -> Self {
        let mut duplicate_counts = BTreeMap::new();
        for owner in [
            EventOwner::Generic,
            EventOwner::Kills,
            EventOwner::Damages,
            EventOwner::Shots,
            EventOwner::Bomb,
            EventOwner::Blinds,
        ] {
            duplicate_counts.insert(owner, 0);
        }
        Self {
            events: Vec::new(),
            kills: Vec::new(),
            damages: Vec::new(),
            shots: Vec::new(),
            bombs: Vec::new(),
            blinds: Vec::new(),
            scoreboard: Vec::new(),
            duplicate_counts,
        }
    }
}

pub struct EventSources {
    pub raw_events: Vec<awpy::GameEvent>,
    pub kills: Vec<awpy::Kill>,
    pub damages: Vec<awpy::Damage>,
    pub shots: Vec<awpy::Shot>,
    pub bombs: Vec<awpy::BombEvent>,
    pub blinds: Vec<awpy::Blind>,
    pub grenades: Vec<awpy::Grenade>,
    pub smokes: Vec<awpy::Smoke>,
    pub fires: Vec<awpy::Fire>,
}

/// Single source of truth for event ownership. Owned game-event names are
/// reserved for their dedicated dataset and are not accepted from raw events.
pub fn owner_for_raw_name(name: &str) -> EventOwner {
    match name {
        "player_death" => EventOwner::Kills,
        "player_hurt" => EventOwner::Damages,
        "weapon_fire" => EventOwner::Shots,
        "bomb_pickup" | "bomb_dropped" | "bomb_beginplant" | "bomb_abortplant" | "bomb_planted"
        | "bomb_defused" | "bomb_exploded" => EventOwner::Bomb,
        "player_blind" | "flashbang_detonate" => EventOwner::Blinds,
        _ => EventOwner::Generic,
    }
}

fn key_value(event: &awpy::GameEvent, key: &str) -> Option<String> {
    event
        .keys
        .iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, value)| value.clone())
}

fn raw_event_to_domain(event: &awpy::GameEvent) -> DemoEvent {
    let actor_name = key_value(event, "user_name")
        .or_else(|| key_value(event, "attacker_name"))
        .or_else(|| key_value(event, "player_name"));
    let target_name = key_value(event, "victim_name").or_else(|| key_value(event, "target_name"));
    let actor = actor_name.as_ref().map(|_| {
        PlayerId::new(
            None,
            key_value(event, "userid")
                .or_else(|| key_value(event, "attacker"))
                .and_then(|v| v.parse::<i32>().ok()),
        )
    });
    let target = target_name.as_ref().map(|_| {
        PlayerId::new(
            None,
            key_value(event, "victim")
                .or_else(|| key_value(event, "target"))
                .and_then(|v| v.parse::<i32>().ok()),
        )
    });
    let weapon = key_value(event, "weapon").or_else(|| key_value(event, "weapon_name"));
    let kind = match event.name.as_str() {
        "round_start" => EventKind::RoundStart,
        "round_end" => EventKind::RoundEnd,
        "bomb_exploded" => EventKind::BombExplode,
        _ => EventKind::Other,
    };
    let description = match kind {
        EventKind::RoundStart => format!(
            "第 {} 回合开始",
            key_value(event, "round").unwrap_or_else(|| "?".into())
        ),
        EventKind::RoundEnd => format!(
            "第 {} 回合结束，胜方：{}",
            key_value(event, "round").unwrap_or_else(|| "?".into()),
            key_value(event, "winner").unwrap_or_else(|| "?".into())
        ),
        EventKind::BombExplode => "炸弹爆炸".to_string(),
        _ => event.name.clone(),
    };
    DemoEvent {
        tick: Tick(event.tick),
        kind,
        raw_name: event.name.clone(),
        actor,
        actor_name,
        target,
        target_name,
        position: detonation_position(event),
        target_position: None,
        weapon,
        description,
        round: None,
        duration_ticks: None,
        extra: serde_json::json!({"generic": true}),
    }
}

/// `hegrenade_detonate` and its siblings state where they went off.
fn detonation_position(event: &awpy::GameEvent) -> Option<WorldPoint> {
    if !event.name.ends_with("_detonate") {
        return None;
    }
    let axis = |key| key_value(event, key)?.parse::<f32>().ok();
    points(axis("x"), axis("y"), axis("z"))
}

fn points(x: Option<f32>, y: Option<f32>, z: Option<f32>) -> Option<WorldPoint> {
    match (x, y, z) {
        (Some(x), Some(y), Some(z)) => Some(WorldPoint::new(x, y, z)),
        _ => None,
    }
}

/// Add the flashes that awpy's blind rows leave out.
///
/// awpy reads blinds from rises of the victim's flash duration, so a player who is flashed again
/// while still blind, for no longer than the first time, gets no row. Demos that carry
/// `player_blind` name every flash.
pub(crate) fn add_missed_blinds(blinds: &mut Vec<awpy::Blind>, events: &[awpy::PlayerEvent]) {
    let mut known: BTreeMap<(i32, u64), usize> = BTreeMap::new();
    for blind in blinds.iter() {
        if let Some(victim) = blind.victim_steamid {
            *known.entry((blind.tick, victim)).or_default() += 1;
        }
    }
    for event in events.iter().filter(|event| event.name == "player_blind") {
        let role = |role| event.players.iter().find(|player| player.role == role);
        let Some((victim, steamid)) = role("userid").and_then(|p| Some((p, p.steamid?))) else {
            continue;
        };
        if let Some(count) = known.get_mut(&(event.tick, steamid))
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        let duration = event
            .keys
            .iter()
            .find(|(key, _)| key == "blind_duration")
            .and_then(|(_, value)| value.parse::<f32>().ok())
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0);
        let Some(duration) = duration else {
            continue;
        };
        let attacker = role("attacker").cloned().unwrap_or_default();
        blinds.push(awpy::Blind {
            tick: event.tick,
            attacker_steamid: attacker.steamid,
            attacker_name: attacker.name,
            attacker_side: attacker.side,
            attacker_x: attacker.x,
            attacker_y: attacker.y,
            attacker_z: attacker.z,
            victim_steamid: Some(steamid),
            victim_name: victim.name.clone(),
            victim_side: victim.side.clone(),
            victim_x: victim.x,
            victim_y: victim.y,
            victim_z: victim.z,
            duration,
            ..Default::default()
        });
    }
    blinds.sort_by_key(|blind| blind.tick);
}

fn map_blind(b: &awpy::Blind) -> DemoEvent {
    let actor = PlayerId::new(b.attacker_steamid, b.attacker_entity_id);
    let target = PlayerId::new(b.victim_steamid, b.victim_entity_id);
    DemoEvent {
        tick: Tick(b.tick),
        kind: EventKind::Blind,
        raw_name: "player_blind".into(),
        actor: Some(actor),
        actor_name: b.attacker_name.clone(),
        target: Some(target),
        target_name: b.victim_name.clone(),
        position: points(b.attacker_x, b.attacker_y, b.attacker_z),
        target_position: points(b.victim_x, b.victim_y, b.victim_z),
        weapon: Some("flashbang".into()),
        description: format!(
            "{} 闪到 {} ({:.2}s)",
            b.attacker_name.clone().unwrap_or_else(|| "?".into()),
            b.victim_name.clone().unwrap_or_else(|| "?".into()),
            b.duration
        ),
        round: None,
        duration_ticks: None,
        extra: serde_json::json!({
            "duration": b.duration,
            "attacker_entity_id": b.attacker_entity_id,
            "victim_entity_id": b.victim_entity_id,
            "attacker_steamid": b.attacker_steamid,
            "victim_steamid": b.victim_steamid,
            "attacker_side": b.attacker_side,
            "victim_side": b.victim_side,
            "attacker_serial": b.attacker_entity_serial,
            "victim_serial": b.victim_entity_serial,
            "victim_x": b.victim_x,
            "victim_y": b.victim_y,
            "victim_z": b.victim_z,
        }),
    }
}

fn map_grenade_throw(g: &awpy::Grenade) -> DemoEvent {
    DemoEvent {
        tick: Tick(g.start_tick),
        kind: EventKind::GrenadeThrow,
        raw_name: "grenade_throw".into(),
        actor: Some(PlayerId::new(g.thrower_steamid, None)),
        actor_name: g.thrower_name.clone(),
        target: None,
        target_name: None,
        position: Some(WorldPoint::new(g.x, g.y, g.z)),
        target_position: None,
        weapon: Some(g.grenade_type.clone()),
        description: format!(
            "{} 投出 {}",
            g.thrower_name.clone().unwrap_or_else(|| "?".into()),
            g.grenade_type
        ),
        round: None,
        duration_ticks: Some(g.end_tick - g.start_tick),
        extra: serde_json::json!({"entity_id": g.entity_id, "end_tick": g.end_tick}),
    }
}

fn map_smoke_event(s: &awpy::Smoke, start: bool) -> DemoEvent {
    DemoEvent {
        tick: Tick(if start { s.start_tick } else { s.end_tick }),
        kind: if start {
            EventKind::SmokeStart
        } else {
            EventKind::SmokeEnd
        },
        raw_name: if start { "smoke_start" } else { "smoke_end" }.into(),
        actor: Some(PlayerId::new(s.thrower_steamid, None)),
        actor_name: s.thrower_name.clone(),
        target: None,
        target_name: None,
        position: Some(WorldPoint::new(s.x, s.y, s.z)),
        target_position: None,
        weapon: None,
        description: format!(
            "{} {}",
            if start {
                "烟雾形成"
            } else {
                "烟雾消散"
            },
            s.thrower_name.clone().unwrap_or_default()
        ),
        round: None,
        duration_ticks: Some(s.end_tick - s.start_tick),
        extra: serde_json::json!({"entity_id": s.entity_id}),
    }
}

fn map_fire_event(f: &awpy::Fire, start: bool) -> DemoEvent {
    DemoEvent {
        tick: Tick(if start { f.start_tick } else { f.end_tick }),
        kind: if start {
            EventKind::FireStart
        } else {
            EventKind::FireEnd
        },
        raw_name: if start { "fire_start" } else { "fire_end" }.into(),
        actor: Some(PlayerId::new(f.thrower_steamid, None)),
        actor_name: f.thrower_name.clone(),
        target: None,
        target_name: None,
        position: Some(WorldPoint::new(f.x, f.y, f.z)),
        target_position: None,
        weapon: None,
        description: format!(
            "{} {}",
            if start {
                "燃烧开始"
            } else {
                "燃烧结束"
            },
            f.thrower_name.clone().unwrap_or_default()
        ),
        round: None,
        duration_ticks: Some(f.end_tick - f.start_tick),
        extra: serde_json::json!({"entity_id": f.entity_id}),
    }
}

pub fn event_kind_order(kind: EventKind) -> &'static str {
    match kind {
        EventKind::RoundStart => "00_round_start",
        EventKind::RoundEnd => "01_round_end",
        EventKind::Kill => "02_kill",
        EventKind::Damage => "03_damage",
        EventKind::Shot => "04_shot",
        EventKind::BombPickup => "05_bomb_pickup",
        EventKind::BombDrop => "06_bomb_drop",
        EventKind::BombPlantStart => "07_bomb_plant_start",
        EventKind::BombPlanted => "08_bomb_planted",
        EventKind::BombDefuse => "09_bomb_defuse",
        EventKind::BombExplode => "10_bomb_explode",
        EventKind::GrenadeThrow => "11_grenade_throw",
        EventKind::GrenadeDetonate => "12_grenade_detonate",
        EventKind::SmokeStart => "13_smoke_start",
        EventKind::SmokeEnd => "14_smoke_end",
        EventKind::FireStart => "15_fire_start",
        EventKind::FireEnd => "16_fire_end",
        EventKind::Blind => "17_blind",
        EventKind::Other => "18_other",
    }
}

pub fn stable_sort(events: &mut [DemoEvent]) {
    events.sort_by(|a, b| {
        let key_id = |p: Option<&PlayerId>| p.map(|id| (id.steam_id, id.slot));
        let damage_health_post = |e: &DemoEvent| -> Option<std::cmp::Reverse<u32>> {
            if e.kind != EventKind::Damage {
                return None;
            }
            let val = e.extra.get("health_post")?;
            let hp = val
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .or_else(|| val.as_str().and_then(|s| s.parse::<u32>().ok()))?;
            Some(std::cmp::Reverse(hp))
        };
        let ka = (
            a.tick.get(),
            event_kind_order(a.kind),
            damage_health_post(a),
            key_id(a.actor.as_ref()),
            key_id(a.target.as_ref()),
            a.raw_name.as_str(),
            a.description.as_str(),
        );
        let kb = (
            b.tick.get(),
            event_kind_order(b.kind),
            damage_health_post(b),
            key_id(b.actor.as_ref()),
            key_id(b.target.as_ref()),
            b.raw_name.as_str(),
            b.description.as_str(),
        );
        ka.cmp(&kb)
    });
}

/// Stable semantic deduplication key for one kill row.
pub fn kill_semantic_key(event: &DemoEvent) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        event.tick.get(),
        event
            .actor
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        event
            .target
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        event.weapon.clone().unwrap_or_default(),
        event
            .extra
            .get("headshot")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        event
            .extra
            .get("assister")
            .and_then(|v| v.as_u64())
            .map(|v| v.to_string())
            .or_else(|| {
                event
                    .extra
                    .get("assister_entity_id")
                    .and_then(|v| v.as_i64())
                    .map(|v| format!("slot:{v}"))
            })
            .unwrap_or_default(),
    )
}

fn damage_key(e: &DemoEvent) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        e.tick.get(),
        e.actor
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        e.target
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        e.weapon.clone().unwrap_or_default(),
        e.extra
            .get("dmg_health")
            .and_then(|v| v.as_i64())
            .unwrap_or_default(),
        e.extra
            .get("dmg_armor")
            .and_then(|v| v.as_i64())
            .unwrap_or_default(),
    )
}

fn shot_key(e: &DemoEvent) -> String {
    format!(
        "{}|{}|{}|{}",
        e.tick.get(),
        e.actor
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        e.weapon.clone().unwrap_or_default(),
        e.description
    )
}

fn bomb_key(e: &DemoEvent) -> String {
    format!(
        "{}|{}|{}|{}",
        e.tick.get(),
        event_kind_order(e.kind),
        e.actor
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        e.raw_name
    )
}

fn blind_key(e: &DemoEvent) -> String {
    format!(
        "{}|{}|{}|{}",
        e.tick.get(),
        e.actor
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        e.target
            .as_ref()
            .map(PlayerId::display_key)
            .unwrap_or_default(),
        e.extra
            .get("duration")
            .and_then(|v| v.as_f64())
            .unwrap_or_default()
    )
}

fn dedup_owned(
    rows: Vec<DemoEvent>,
    mut key_fn: impl FnMut(&DemoEvent) -> String,
) -> (Vec<DemoEvent>, usize) {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(rows.len());
    let mut duplicates = 0usize;
    for row in rows {
        if seen.insert(key_fn(&row)) {
            out.push(row);
        } else {
            duplicates += 1;
        }
    }
    (out, duplicates)
}

/// Assign a round to a tick using binary search after validating sorted round starts.
pub fn round_at_tick(rounds: &[RoundInfo], tick: Tick) -> Option<&RoundInfo> {
    if rounds.is_empty() {
        return None;
    }
    let valid_sorted = rounds
        .windows(2)
        .all(|pair| pair[0].first_tick() <= pair[1].first_tick());
    if !valid_sorted {
        return rounds.iter().rev().find(|round| round.contains(tick));
    }
    let idx = rounds.partition_point(|round| round.first_tick() <= tick);
    if idx == 0 {
        None
    } else {
        rounds[..idx]
            .iter()
            .rev()
            .find(|round| round.contains(tick))
    }
}

fn assign_rounds(events: &mut [DemoEvent], rounds: &[RoundInfo]) {
    for event in events {
        event.round = round_at_tick(rounds, event.tick).map(|round| round.number);
    }
}

fn normalize_players(events: &mut [DemoEvent]) {
    for event in events {
        event.actor = event
            .actor
            .take()
            .map(|id| PlayerId::canonical(id.steam_id, id.slot));
        event.target = event
            .target
            .take()
            .map(|id| PlayerId::canonical(id.steam_id, id.slot));
    }
}

/// Build the final, single-owner event timeline and scoreboard.
pub fn build_events(sources: EventSources, rounds: &[RoundInfo], tick_rate: f32) -> BuiltEvents {
    let mut duplicate_counts = BTreeMap::new();
    for owner in [
        EventOwner::Generic,
        EventOwner::Kills,
        EventOwner::Damages,
        EventOwner::Shots,
        EventOwner::Bomb,
        EventOwner::Blinds,
    ] {
        duplicate_counts.insert(owner, 0);
    }

    let mut generic = Vec::new();
    let mut shadowed = 0usize;
    for raw in &sources.raw_events {
        let owner = owner_for_raw_name(&raw.name);
        if owner != EventOwner::Generic {
            shadowed += 1;
            continue;
        }
        generic.push(raw_event_to_domain(raw));
    }
    duplicate_counts.insert(EventOwner::Generic, shadowed);

    let mut kills: Vec<DemoEvent> = sources.kills.iter().map(crate::index::map_kill).collect();
    for (event, row) in kills.iter_mut().zip(sources.kills.iter()) {
        if let Some(value) = event.extra.as_object_mut() {
            value.insert("tick".into(), serde_json::json!(row.tick));
            value.insert(
                "attacker_serial".into(),
                serde_json::json!(row.attacker_entity_serial),
            );
            value.insert(
                "victim_serial".into(),
                serde_json::json!(row.victim_entity_serial),
            );
            value.insert(
                "assister_serial".into(),
                serde_json::json!(row.assister_entity_serial),
            );
        }
    }
    let (mut kills, kills_dupes) = dedup_owned(kills, kill_semantic_key);
    let (mut damages, damage_dupes) = dedup_owned(
        sources
            .damages
            .iter()
            .map(crate::index::map_awpy_event_from_damage)
            .collect(),
        damage_key,
    );
    let (mut shots, shot_dupes) = dedup_owned(
        sources.shots.iter().map(crate::index::map_shot).collect(),
        shot_key,
    );
    let (mut bombs, bomb_dupes) = dedup_owned(
        sources
            .bombs
            .iter()
            .map(crate::index::map_bomb_event)
            .collect(),
        bomb_key,
    );
    bombs.extend(
        sources
            .raw_events
            .iter()
            .filter(|event| event.name == "bomb_exploded")
            .map(raw_event_to_domain),
    );
    let mut blinds: Vec<DemoEvent> = sources.blinds.iter().map(map_blind).collect();
    for (event, row) in blinds.iter_mut().zip(sources.blinds.iter()) {
        if let Some(value) = event.extra.as_object_mut() {
            value.insert("tick".into(), serde_json::json!(row.tick));
            value.insert(
                "round".into(),
                serde_json::json!(round_at_tick(rounds, Tick(row.tick)).map(|r| r.number)),
            );
        }
    }
    let (mut blinds, blind_dupes) = dedup_owned(blinds, blind_key);
    duplicate_counts.insert(EventOwner::Kills, kills_dupes);
    duplicate_counts.insert(EventOwner::Damages, damage_dupes);
    duplicate_counts.insert(EventOwner::Shots, shot_dupes);
    duplicate_counts.insert(EventOwner::Bomb, bomb_dupes);
    duplicate_counts.insert(EventOwner::Blinds, blind_dupes);

    let mut extras = Vec::new();
    for g in &sources.grenades {
        if g.tick == g.start_tick {
            extras.push(map_grenade_throw(g));
        }
    }
    for s in &sources.smokes {
        extras.push(map_smoke_event(s, true));
        extras.push(map_smoke_event(s, false));
    }
    for f in &sources.fires {
        extras.push(map_fire_event(f, true));
        extras.push(map_fire_event(f, false));
    }

    let mut all = Vec::new();
    all.extend(generic);
    all.extend(extras);
    all.extend(kills.iter().cloned());
    all.extend(damages.iter().cloned());
    all.extend(shots.iter().cloned());
    all.extend(bombs.iter().cloned());
    all.extend(blinds.iter().cloned());
    assign_rounds(&mut all, rounds);
    for group in [
        &mut kills,
        &mut damages,
        &mut shots,
        &mut bombs,
        &mut blinds,
    ] {
        assign_rounds(group, rounds);
    }
    normalize_players(&mut all);
    stable_sort(&mut all);
    stable_sort(&mut kills);
    stable_sort(&mut damages);
    stable_sort(&mut shots);
    stable_sort(&mut bombs);
    stable_sort(&mut blinds);

    let scoreboard = compute_scoreboard(&kills, rounds, &blinds, tick_rate);
    BuiltEvents {
        events: all,
        kills,
        damages,
        shots,
        bombs,
        blinds,
        scoreboard,
        duplicate_counts,
    }
}

/// Compute K/D/A from the final deduplicated kills using the same live-round,
/// knife-round, recorded-assister, and active-flash-assist rules as awpy.
///
/// `tick_rate` is the demo's measured playback tick rate and is used only for
/// converting a recorded blind duration in seconds to ticks. The final events
/// remain the single source of truth: no second parser or raw-event path is read.
pub fn compute_scoreboard(
    kills: &[DemoEvent],
    rounds: &[RoundInfo],
    blinds: &[DemoEvent],
    tick_rate: f32,
) -> Vec<PlayerMatchStats> {
    let mut normalized = kills.to_vec();
    normalize_players(&mut normalized);
    let mut ordered = normalized;
    ordered.sort_by_key(|event| event.tick.get());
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
        let idx = freeze.partition_point(|(start, _)| *start <= tick);
        idx > 0 && tick < freeze[idx - 1].1
    };
    // Matches awpy: a tick belongs to the last round whose live start is <= tick;
    // ticks before the first round and ticks in any freeze window are warmup/artifacts.
    let counted_round = |tick: i32| -> Option<usize> {
        if starts.first().is_none_or(|s| tick < *s) || in_freeze(tick) {
            return None;
        }
        let idx = starts.partition_point(|s| *s <= tick);
        (idx > 0).then_some(idx - 1)
    };
    let knife_rounds: BTreeSet<usize> = rounds
        .iter()
        .enumerate()
        .filter(|(_, round)| round.is_knife_round)
        .map(|(index, _)| index)
        .collect();
    let counted = |tick: i32| counted_round(tick).filter(|idx| !knife_rounds.contains(idx));
    let tick_rate = if tick_rate.is_finite() && tick_rate > 0.0 {
        tick_rate
    } else {
        64.0
    };

    let mut blinds_by_victim: HashMap<u64, Vec<(usize, &DemoEvent)>> = HashMap::new();
    for blind in blinds {
        let victim = blind
            .extra
            .get("victim_steamid")
            .and_then(serde_json::Value::as_u64);
        let duration = blind
            .extra
            .get("duration")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        if let Some(victim) = victim
            && let Some(round_idx) = counted(blind.tick.get())
            && duration.is_finite()
            && duration > 0.0
        {
            blinds_by_victim
                .entry(victim)
                .or_default()
                .push((round_idx, blind));
        }
    }

    let mut totals: HashMap<PlayerId, (u32, u32, u32)> = HashMap::new();
    for event in &ordered {
        let Some(round_idx) = counted(event.tick.get()) else {
            continue;
        };
        if event.kind != EventKind::Kill {
            continue;
        }
        let actor = event.actor.as_ref();
        let target = event.target.as_ref();
        let a_side = event
            .extra
            .get("attacker_side")
            .and_then(serde_json::Value::as_str);
        let v_side = event
            .extra
            .get("victim_side")
            .and_then(serde_json::Value::as_str);

        // awpy's `is_enemy` treats unknown sides as enemies for K/D counting.
        let enemy = match (a_side, v_side) {
            (Some(a), Some(v)) => a != v,
            _ => true,
        };
        if let Some(actor) = actor
            && actor.is_steam_identity()
            && Some(actor) != target
            && enemy
        {
            totals.entry(actor.clone()).or_default().0 += 1;
        }
        if let Some(target) = target
            && target.is_steam_identity()
        {
            totals.entry(target.clone()).or_default().1 += 1;
        }

        let mut assisters: BTreeMap<String, PlayerId> = BTreeMap::new();
        // 1) The game-recorded assister on the kill event.
        if let Some(assister) = assister_from_event(event)
            && assister.is_steam_identity()
            && Some(&assister) != actor
            && Some(&assister) != target
        {
            let same_victim_team = match (
                event
                    .extra
                    .get("assister_side")
                    .and_then(serde_json::Value::as_str),
                v_side,
            ) {
                (Some(s), Some(v)) if !s.is_empty() && !v.is_empty() => s == v,
                _ => false,
            };
            if !same_victim_team {
                assisters.insert(assister.display_key(), assister);
            }
        }

        // 2) Same-team flash throwers whose recorded blind is still active when
        // the victim dies. This mirrors awpy::stats::kill_assists.
        let attacker_steam = event
            .extra
            .get("attacker_steamid")
            .and_then(serde_json::Value::as_u64);
        let victim_steam = event
            .extra
            .get("victim_steamid")
            .and_then(serde_json::Value::as_u64);
        let confirmed_enemy = matches!((a_side, v_side), (Some(a), Some(v)) if a != v);
        if let Some(victim) = victim_steam
            && attacker_steam.is_some_and(|attacker| attacker != victim)
            && confirmed_enemy
        {
            let kill_victim_pawn = event
                .extra
                .get("victim_entity_id")
                .and_then(serde_json::Value::as_i64)
                .zip(
                    event
                        .extra
                        .get("victim_serial")
                        .and_then(serde_json::Value::as_u64),
                );
            for &(blind_round, blind) in blinds_by_victim.get(&victim).into_iter().flatten() {
                let Some(thrower) = blind
                    .extra
                    .get("attacker_steamid")
                    .and_then(serde_json::Value::as_u64)
                else {
                    continue;
                };
                let duration = blind
                    .extra
                    .get("duration")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let elapsed = (f64::from(event.tick.get()) - f64::from(blind.tick.get()))
                    / f64::from(tick_rate);
                let kill_victim_pawn = kill_victim_pawn
                    .and_then(|(id, serial)| u32::try_from(serial).ok().map(|serial| (id, serial)));
                let blind_victim_pawn = blind
                    .extra
                    .get("victim_entity_id")
                    .and_then(serde_json::Value::as_i64)
                    .zip(
                        blind
                            .extra
                            .get("victim_serial")
                            .and_then(serde_json::Value::as_u64),
                    )
                    .and_then(|(id, serial)| u32::try_from(serial).ok().map(|serial| (id, serial)));
                let different_pawn = kill_victim_pawn
                    .zip(blind_victim_pawn)
                    .is_some_and(|(kill_pawn, blind_pawn)| kill_pawn != blind_pawn);
                let same_side = blind
                    .extra
                    .get("attacker_side")
                    .and_then(serde_json::Value::as_str)
                    == a_side;
                if blind_round != round_idx
                    || elapsed < 0.0
                    || elapsed >= duration
                    || different_pawn
                    || Some(thrower) == attacker_steam
                    || thrower == victim
                    || !same_side
                {
                    continue;
                }
                let thrower = PlayerId::canonical(Some(thrower), None);
                assisters.entry(thrower.display_key()).or_insert(thrower);
            }
        }
        for assister in assisters.values() {
            totals.entry(assister.clone()).or_default().2 += 1;
        }
    }
    let mut out: Vec<PlayerMatchStats> = totals
        .into_iter()
        .map(|(player, (kills, deaths, assists))| PlayerMatchStats {
            player,
            kills,
            deaths,
            assists,
        })
        .collect();
    out.sort_by(|a, b| {
        b.kills
            .cmp(&a.kills)
            .then(a.player.display_key().cmp(&b.player.display_key()))
    });
    out
}

pub fn assister_from_event(event: &DemoEvent) -> Option<PlayerId> {
    let steam_id = event.extra.get("assister").and_then(|v| v.as_u64());
    let slot = event
        .extra
        .get("assister_entity_id")
        .and_then(|v| v.as_i64())
        .and_then(|v| i32::try_from(v).ok());
    if steam_id.is_none() && slot.is_none() {
        return None;
    }
    Some(PlayerId::canonical(steam_id, slot))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_flash_while_blind_is_added_once() {
        let row = |tick, victim| awpy::Blind {
            tick,
            victim_steamid: Some(victim),
            duration: 4.0,
            ..Default::default()
        };
        let player = |role, steamid| awpy::EventPlayer {
            role,
            steamid,
            ..Default::default()
        };
        let event = |tick, victim, seconds: &str| awpy::PlayerEvent {
            tick,
            name: "player_blind".into(),
            keys: vec![("blind_duration".into(), seconds.into())],
            players: vec![player("userid", victim), player("attacker", Some(9))],
        };
        let mut blinds = vec![row(100, 1), row(200, 2)];
        let events = [
            event(100, Some(1), "4.0"),
            event(150, Some(1), "1.5"),
            event(200, Some(2), "4.0"),
            event(210, None, "2.0"),
            event(220, Some(2), "0"),
        ];
        add_missed_blinds(&mut blinds, &events);
        let got: Vec<_> = blinds
            .iter()
            .map(|b| (b.tick, b.victim_steamid, b.attacker_steamid, b.duration))
            .collect();
        assert_eq!(
            got,
            [
                (100, Some(1), None, 4.0),
                (150, Some(1), Some(9), 1.5),
                (200, Some(2), None, 4.0),
            ]
        );
    }

    #[test]
    fn detonations_keep_their_place() {
        let keys = [("x", "1.5"), ("y", "-2"), ("z", "64.25")];
        let mut event = awpy::GameEvent {
            tick: 7,
            name: "hegrenade_detonate".into(),
            msg_type: 0,
            payload: Default::default(),
            keys: keys.map(|(k, v)| (k.to_string(), v.to_string())).to_vec(),
        };
        let at = raw_event_to_domain(&event).position.unwrap();
        assert_eq!((at.x, at.y, at.z), (1.5, -2.0, 64.25));
        event.name = "door_moving".into();
        assert!(raw_event_to_domain(&event).position.is_none());
    }

    #[test]
    fn stable_sort_orders_same_tick_damage_by_health_post_descending() {
        let make_dmg = |steam_id: u64, dmg: u32, health_post: u32| DemoEvent {
            tick: Tick(500),
            kind: EventKind::Damage,
            raw_name: "player_hurt".into(),
            actor: Some(PlayerId::canonical(Some(steam_id), None)),
            target: Some(PlayerId::canonical(Some(999), None)),
            weapon: Some("ak47".into()),
            description: format!("造成 {dmg} 伤害"),
            extra: serde_json::json!({ "health_post": health_post }),
            ..Default::default()
        };
        let mut events = vec![make_dmg(100, 30, 0), make_dmg(200, 80, 20)];
        stable_sort(&mut events);
        assert_eq!(events[0].actor.as_ref().unwrap().steam_id, Some(200));
        assert_eq!(events[1].actor.as_ref().unwrap().steam_id, Some(100));
    }
}
