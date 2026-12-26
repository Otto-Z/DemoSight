//! Mapping from awpy datasets to stable demosight-domain types.

use demosight_domain::*;

fn pos(x: Option<f32>, y: Option<f32>, z: Option<f32>) -> Option<WorldPoint> {
    match (x, y, z) {
        (Some(x), Some(y), Some(z)) => Some(WorldPoint::new(x, y, z)),
        _ => None,
    }
}

pub fn map_player(p: &awpy::Player) -> PlayerInfo {
    PlayerInfo {
        id: PlayerId::new(p.steamid, None),
        name: p.name.clone().unwrap_or_else(|| "未知玩家".to_string()),
        last_team: Team::from_side(p.side.as_deref()),
        team_clan_name: p.team_clan_name.clone(),
    }
}

pub fn map_round(r: &awpy::Round) -> RoundInfo {
    RoundInfo {
        number: r.round_num,
        start_tick: r.start_tick.map(Tick),
        freeze_end_tick: r.freeze_end_tick.map(Tick),
        end_tick: Tick(r.end_tick),
        official_end_tick: r.official_end_tick.map(Tick),
        winner_team: Team::from_side(Some(r.winner_side.as_str())),
        reason: r.reason_name.clone(),
        is_knife_round: r.is_knife_round,
    }
}

pub fn map_player_state(r: &awpy::PlayerState) -> PlayerSnapshot {
    let inventory: Vec<String> = if r.inventory.is_empty() {
        Vec::new()
    } else {
        r.inventory
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    };
    PlayerSnapshot {
        id: PlayerId::new(r.steamid, None),
        name: r.name.clone().unwrap_or_else(|| "未知玩家".to_string()),
        team: Team::from_side(r.side),
        position: pos(r.x, r.y, r.z),
        velocity: [
            r.velocity_x.unwrap_or(0.0),
            r.velocity_y.unwrap_or(0.0),
            r.velocity_z.unwrap_or(0.0),
        ],
        view: ViewAngles::new(r.pitch, r.yaw),
        health: r.health,
        armor: r.armor,
        has_helmet: r.has_helmet,
        has_defuser: r.has_defuser,
        has_bomb: r.has_bomb,
        active_weapon: r.active_weapon.map(|s| s.to_string()),
        primary_weapon: r.primary_weapon.map(|s| s.to_string()),
        secondary_weapon: r.secondary_weapon.map(|s| s.to_string()),
        money: r.money,
        equipment_value: r.equipment_value,
        is_crouched: r.is_crouched,
        is_walking: r.is_walking,
        is_jumping: r.is_jumping,
        is_scoped: r.is_scoped,
        is_defusing: r.is_defusing,
        is_blinded: r.is_blinded,
        inventory,
        alive: r.health > 0,
    }
}

pub fn map_awpy_event(e: &awpy::GameEvent) -> Option<DemoEvent> {
    let kind = match e.name.as_str() {
        "round_start" => EventKind::RoundStart,
        "round_end" => EventKind::RoundEnd,
        "player_death" => EventKind::Kill,
        "player_hurt" => EventKind::Damage,
        "weapon_fire" => EventKind::Shot,
        "bomb_exploded" => EventKind::BombExplode,
        _ => EventKind::Other,
    };
    if kind == EventKind::Other {
        return None;
    }
    let key = |name: &str| {
        e.keys
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let actor_name = key("user_name")
        .or_else(|| key("attacker_name"))
        .or_else(|| key("player_name"));
    let target_name = key("victim_name").or_else(|| key("target_name"));
    let actor = actor_name.as_ref().map(|_| {
        PlayerId::new(
            None,
            key("userid")
                .and_then(|v| v.parse::<i32>().ok())
                .or_else(|| key("attacker").and_then(|v| v.parse::<i32>().ok())),
        )
    });
    let target = target_name
        .as_ref()
        .map(|_| PlayerId::new(None, key("victim").and_then(|v| v.parse::<i32>().ok())));
    let weapon = key("weapon").or_else(|| key("weapon_name"));
    let description = match kind {
        EventKind::RoundStart => {
            format!("第 {} 回合开始", key("round").unwrap_or_else(|| "?".into()))
        }
        EventKind::RoundEnd => format!(
            "第 {} 回合结束，胜方：{}",
            key("round").unwrap_or_else(|| "?".into()),
            key("winner").unwrap_or_else(|| "?".into())
        ),
        EventKind::Kill => format!(
            "{} 使用 {} 击杀 {}",
            actor_name.clone().unwrap_or_else(|| "?".into()),
            weapon.clone().unwrap_or_else(|| "?".into()),
            target_name.clone().unwrap_or_else(|| "?".into())
        ),
        EventKind::Damage => format!(
            "{} 对 {} 造成伤害",
            actor_name.clone().unwrap_or_else(|| "?".into()),
            target_name.clone().unwrap_or_else(|| "?".into())
        ),
        EventKind::Shot => format!(
            "{} 开火（{}）",
            actor_name.clone().unwrap_or_else(|| "?".into()),
            weapon.clone().unwrap_or_else(|| "?".into())
        ),
        EventKind::BombExplode => "炸弹爆炸".to_string(),
        _ => e.name.clone(),
    };
    Some(DemoEvent {
        tick: Tick(e.tick),
        kind,
        raw_name: e.name.clone(),
        actor,
        actor_name,
        target,
        target_name,
        position: None,
        target_position: None,
        weapon,
        description,
        round: None,
        duration_ticks: None,
        extra: serde_json::Value::Null,
    })
}

pub fn map_bomb_event(b: &awpy::BombEvent) -> DemoEvent {
    let kind = match b.event.as_str() {
        "pickup" => EventKind::BombPickup,
        "drop" => EventKind::BombDrop,
        "start_plant" => EventKind::BombPlantStart,
        "finish_plant" => EventKind::BombPlanted,
        "defuse" => EventKind::BombDefuse,
        _ => EventKind::Other,
    };
    let description = match kind {
        EventKind::BombPickup => {
            format!("{} 拾取炸弹", b.name.clone().unwrap_or_else(|| "?".into()))
        }
        EventKind::BombDrop => format!("{} 掉落炸弹", b.name.clone().unwrap_or_else(|| "?".into())),
        EventKind::BombPlantStart => format!(
            "{} 开始安放炸弹",
            b.name.clone().unwrap_or_else(|| "?".into())
        ),
        EventKind::BombPlanted => format!(
            "炸弹已安放于 {}",
            b.bombsite.clone().unwrap_or_else(|| "?".into())
        ),
        EventKind::BombDefuse => {
            format!("{} 拆除炸弹", b.name.clone().unwrap_or_else(|| "?".into()))
        }
        _ => format!("炸弹事件 {}", b.event),
    };
    DemoEvent {
        tick: Tick(b.tick),
        kind,
        raw_name: format!("bomb_{}", b.event),
        actor: Some(PlayerId::new(b.steamid, b.entity_id)),
        actor_name: b.name.clone(),
        target: None,
        target_name: None,
        position: pos(b.x, b.y, b.z),
        target_position: None,
        weapon: None,
        description,
        round: None,
        duration_ticks: None,
        extra: serde_json::json!({"bombsite": b.bombsite}),
    }
}

pub fn map_kill(k: &awpy::Kill) -> DemoEvent {
    let actor_side = k.attacker_side.clone();
    let victim_side = k.victim_side.clone();
    let assister_side = k.assister_side.clone();
    let same_team = match (&actor_side, &victim_side) {
        (Some(a), Some(v)) => !a.is_empty() && !v.is_empty() && a == v,
        _ => false,
    };
    let description = format!(
        "{} 击杀 {}",
        k.attacker_name.clone().unwrap_or_else(|| "?".into()),
        k.victim_name.clone().unwrap_or_else(|| "?".into())
    );
    DemoEvent {
        tick: Tick(k.tick),
        kind: EventKind::Kill,
        raw_name: "player_death".into(),
        actor: Some(PlayerId::new(k.attacker_steamid, k.attacker_entity_id)),
        actor_name: k.attacker_name.clone(),
        target: Some(PlayerId::new(k.victim_steamid, k.victim_entity_id)),
        target_name: k.victim_name.clone(),
        position: pos(k.attacker_x, k.attacker_y, k.attacker_z),
        target_position: pos(k.victim_x, k.victim_y, k.victim_z),
        weapon: Some(k.weapon.clone()),
        description,
        round: None,
        duration_ticks: None,
        extra: serde_json::json!({
            "headshot": k.headshot,
            "penetrated": k.penetrated,
            "assister": k.assister_steamid,
            "assister_entity_id": k.assister_entity_id,
            "assister_name": k.assister_name,
            "assist_flash": k.assist_flash,
            "thrusmoke": k.thrusmoke,
            "noscope": k.noscope,
            "dominated": k.dominated,
            "revenge": k.revenge,
            "hitgroup": k.hitgroup,
            "hitgroup_name": k.hitgroup_name,
            "attacker_blind": null,
            "attacker_steamid": k.attacker_steamid,
            "attacker_entity_id": k.attacker_entity_id,
            "victim_steamid": k.victim_steamid,
            "victim_entity_id": k.victim_entity_id,
            "assister_side": assister_side,
            "attacker_side": actor_side,
            "victim_side": victim_side,
            "same_team": same_team,
            "is_trade": k.is_trade,
            "victim_traded": k.victim_traded,
            "traded_death_tick": k.traded_death_tick,
            "traded_steamid": k.traded_steamid,
            "trade_source": "awpy_trade_flags"
        }),
    }
}

pub fn map_shot(s: &awpy::Shot) -> DemoEvent {
    DemoEvent {
        tick: Tick(s.tick),
        kind: EventKind::Shot,
        raw_name: "weapon_fire".into(),
        actor: Some(PlayerId::new(s.steamid, s.entity_id)),
        actor_name: s.name.clone(),
        target: None,
        target_name: None,
        position: pos(s.x, s.y, s.z),
        target_position: None,
        weapon: Some(s.weapon.clone()),
        description: format!(
            "{} 开火（{}）",
            s.name.clone().unwrap_or_else(|| "?".into()),
            s.weapon
        ),
        round: None,
        duration_ticks: None,
        extra: serde_json::json!({"pitch": s.pitch, "yaw": s.yaw, "scoped": s.scoped}),
    }
}

pub fn map_awpy_event_from_damage(d: &awpy::Damage) -> DemoEvent {
    let actor_side = d.attacker_side.clone();
    let victim_side = d.victim_side.clone();
    DemoEvent {
        tick: Tick(d.tick),
        kind: EventKind::Damage,
        raw_name: "player_hurt".into(),
        actor: Some(PlayerId::new(d.attacker_steamid, d.attacker_entity_id)),
        actor_name: d.attacker_name.clone(),
        target: Some(PlayerId::new(d.victim_steamid, d.victim_entity_id)),
        target_name: d.victim_name.clone(),
        position: pos(d.attacker_x, d.attacker_y, d.attacker_z),
        target_position: pos(d.victim_x, d.victim_y, d.victim_z),
        weapon: Some(d.weapon.clone()),
        description: format!(
            "{} 对 {} 造成 {} 伤害",
            d.attacker_name.clone().unwrap_or_else(|| "?".into()),
            d.victim_name.clone().unwrap_or_else(|| "?".into()),
            d.dmg_health
        ),
        round: None,
        duration_ticks: None,
        extra: serde_json::json!({
            "dmg_health": d.dmg_health,
            "dmg_armor": d.dmg_armor,
            "hitgroup": d.hitgroup,
            "health_pre": d.health_pre,
            "health_post": d.health_post,
            "attacker_steamid": d.attacker_steamid,
            "victim_steamid": d.victim_steamid,
            "attacker_entity_id": d.attacker_entity_id,
            "attacker_side": actor_side,
            "victim_side": victim_side
        }),
    }
}

pub fn map_grenade(g: &awpy::Grenade) -> DemoEvent {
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

pub fn map_smoke(s: &awpy::Smoke, start: bool) -> DemoEvent {
    let kind = if start {
        EventKind::SmokeStart
    } else {
        EventKind::SmokeEnd
    };
    DemoEvent {
        tick: Tick(if start { s.start_tick } else { s.end_tick }),
        kind,
        raw_name: if start {
            "smoke_start".into()
        } else {
            "smoke_end".into()
        },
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

pub fn map_fire(f: &awpy::Fire, start: bool) -> DemoEvent {
    let kind = if start {
        EventKind::FireStart
    } else {
        EventKind::FireEnd
    };
    DemoEvent {
        tick: Tick(if start { f.start_tick } else { f.end_tick }),
        kind,
        raw_name: if start {
            "fire_start".into()
        } else {
            "fire_end".into()
        },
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

pub fn map_smoke_record(s: &awpy::Smoke) -> SmokeRecord {
    SmokeRecord {
        start_tick: Tick(s.start_tick),
        end_tick: Tick(s.end_tick),
        position: WorldPoint::new(s.x, s.y, s.z),
        thrower: s.thrower_name.clone(),
        entity_id: s.entity_id,
    }
}

pub fn map_fire_record(f: &awpy::Fire) -> FireRecord {
    FireRecord {
        start_tick: Tick(f.start_tick),
        end_tick: Tick(f.end_tick),
        position: WorldPoint::new(f.x, f.y, f.z),
        thrower: f.thrower_name.clone(),
        entity_id: f.entity_id,
    }
}

pub fn map_grenade_sample(g: &awpy::Grenade) -> GrenadeSample {
    GrenadeSample {
        tick: Tick(g.tick),
        position: WorldPoint::new(g.x, g.y, g.z),
        grenade_type: g.grenade_type.clone(),
        entity_id: g.entity_id,
        entity_serial: g.entity_serial,
        thrower: g.thrower_name.clone(),
        thrower_steam_id: g.thrower_steamid,
        thrower_side: g.thrower_side.clone(),
        start_tick: Tick(g.start_tick),
        end_tick: Tick(g.end_tick),
    }
}

pub fn track_to_snapshot(
    track: &PlayerTrack,
    s: &TrackSample,
    pos: Option<WorldPoint>,
    view: ViewAngles,
) -> PlayerSnapshot {
    PlayerSnapshot {
        id: track.id.clone(),
        name: track.name.clone(),
        team: s.team,
        position: pos,
        view,
        health: s.health,
        alive: s.alive,
        velocity: s.velocity,
        is_crouched: s.is_crouched,
        is_walking: s.is_walking,
        is_jumping: s.is_jumping,
        is_scoped: s.is_scoped,
        is_defusing: s.is_defusing,
        active_weapon: s.active_weapon.clone(),
        ..PlayerSnapshot::default()
    }
}
