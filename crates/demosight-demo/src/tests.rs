use crate::*;
use std::path::PathBuf;

#[test]
fn round_mapping_preserves_ticks_and_winner() {
    let r = awpy::Round {
        round_num: 3,
        start_tick: Some(100),
        freeze_end_tick: Some(200),
        end_tick: 500,
        official_end_tick: Some(600),
        winner: 3,
        winner_side: "counter-terrorist".into(),
        reason: 7,
        reason_name: "bomb_defused".into(),
        is_knife_round: false,
    };
    let mapped = index::map_round(&r);
    assert_eq!(mapped.number, 3);
    assert_eq!(mapped.first_tick(), Tick(100));
    assert_eq!(mapped.winner_team, Team::CounterTerrorist);
    assert!(mapped.contains(Tick(550)));
    assert!(!mapped.contains(Tick(601)));
}

#[test]
fn round_without_start_uses_freeze_end_or_end() {
    let r = awpy::Round {
        round_num: 1,
        start_tick: None,
        freeze_end_tick: None,
        end_tick: 42,
        official_end_tick: None,
        winner: 2,
        winner_side: "terrorist".into(),
        reason: 1,
        reason_name: "target_bombed".into(),
        is_knife_round: false,
    };
    let mapped = index::map_round(&r);
    assert_eq!(mapped.first_tick(), Tick(42));
    assert!(mapped.contains(Tick(42)));
    assert!(!mapped.contains(Tick(41)));
}

#[test]
fn grenade_and_smoke_records_map_coordinates() {
    let g = awpy::Grenade {
        tick: 10,
        thrower_name: Some("A".into()),
        thrower_steamid: Some(1),
        thrower_side: Some("terrorist".into()),
        grenade_type: "smoke".into(),
        entity_id: 5,
        entity_serial: 7,
        x: 1.0,
        y: 2.0,
        z: 3.0,
        start_tick: 10,
        end_tick: 80,
    };
    let e = index::map_grenade(&g);
    assert_eq!(e.kind, EventKind::GrenadeThrow);
    assert_eq!(e.tick, Tick(10));
    assert_eq!(e.position, Some(WorldPoint::new(1.0, 2.0, 3.0)));
    let s = awpy::Smoke {
        start_tick: 20,
        end_tick: 200,
        thrower_name: Some("B".into()),
        thrower_steamid: Some(2),
        thrower_side: Some("counter-terrorist".into()),
        entity_id: 9,
        entity_serial: 1,
        x: -4.0,
        y: 5.0,
        z: 6.0,
    };
    let rec = index::map_smoke_record(&s);
    assert_eq!(rec.start_tick, Tick(20));
    assert_eq!(rec.end_tick, Tick(200));
    assert_eq!(rec.position, WorldPoint::new(-4.0, 5.0, 6.0));
    assert_eq!(index::map_smoke(&s, true).kind, EventKind::SmokeStart);
    assert_eq!(index::map_smoke(&s, false).kind, EventKind::SmokeEnd);
}

#[test]
fn missing_file_returns_io_error() {
    let err = match DemoDocument::open("Z:/definitely-not-a-real-demo-file.dem") {
        Ok(_) => panic!("expected error"),
        Err(e) => e,
    };
    assert!(matches!(err, DemoError::Io { .. }));
}

fn local_demo() -> Option<PathBuf> {
    if let Ok(p) =
        std::env::var("DEMOSIGHT_LOCAL_DEMO").or_else(|_| std::env::var("OTTO_LOCAL_DEMO"))
    {
        let p = PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    let samples =
        std::env::var_os("DEMOSIGHT_SAMPLES").or_else(|| std::env::var_os("OTTO_SAMPLES"))?;
    let dir = PathBuf::from(samples);
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dem")))
}

#[test]
#[ignore = "requires a local CS2 demo"]
fn local_demo_smoke() {
    let Some(path) = local_demo() else {
        eprintln!("no local demo, skipping");
        return;
    };
    let t = std::time::Instant::now();
    let options = OpenOptions::with_cache(cache::CacheOptions::disabled());
    let doc = DemoDocument::open_with_options(&path, options).expect("open local demo");
    println!("loaded {} in {:?}", path.display(), t.elapsed());
    let s = doc.summary();
    println!(
        "map={} ticks={}..{} events={} rounds={} players={} tracks={} load_ms={}",
        s.map_name,
        s.first_tick,
        s.last_tick,
        s.event_count,
        s.round_count,
        s.player_count,
        doc.tick_store().players.len(),
        doc.load_time_ms()
    );
    assert!(!s.map_name.is_empty());
    assert!(s.last_tick > s.first_tick);
    assert!(!doc.events().is_empty());
    assert!(!doc.rounds().is_empty());
    assert!(!doc.tick_store().players.is_empty());
    let tick = doc.rounds()[0]
        .freeze_end_tick
        .unwrap_or(doc.rounds()[0].end_tick);
    let state = doc.interpolated_tracks_at(tick);
    println!(
        "interpolated players at {tick}: {} first={:?}",
        state.len(),
        state.first()
    );
    assert!(!state.is_empty());
    let exact = doc.snapshot_at(tick.get());
    println!(
        "exact snapshot: {:?} first={:?}",
        exact.as_ref().map(|s| s.players.len()),
        exact.as_ref().ok().and_then(|s| s.players.first())
    );
    assert!(exact.is_ok());
    for d in doc.diagnostics() {
        println!(
            "diag: {:?} {} {} - {}",
            d.severity, d.code, d.title, d.detail
        );
    }
}

#[test]
fn tick_rate_reads_from_demo_header_and_fallback_is_explicit() {
    let info = fields::TickRateInfo {
        tick_rate: 64.0,
        source: fields::TickRateSource::DemoHeader,
    };
    assert_eq!(info.source, fields::TickRateSource::DemoHeader);
    let fallback = fields::TickRateSource::Fallback64;
    assert_ne!(fallback, info.source);
    let rate = tickstore::TickStoreBuilder::from_rows(0, 1, 64.0, synthetic_rows(1, 1))
        .store
        .tick_rate;
    assert!((rate - 64.0).abs() < 0.001);
}

#[test]
fn canonical_player_identity_prefers_steam_and_merges_slots() {
    let a = PlayerId::canonical(Some(42), Some(1));
    let b = PlayerId::canonical(Some(42), Some(7));
    assert_eq!(a, b);
    assert!(a.is_steam_identity());
    assert_eq!(a.display_key(), "steam:42");
    let bot = PlayerId::canonical(Some(0), Some(9));
    assert_eq!(bot, PlayerId::new(None, Some(9)));
    assert!(!bot.is_steam_identity());
    assert_eq!(bot.display_key(), "slot:9");
}

#[test]
fn round_at_tick_uses_boundaries_and_binary_search() {
    let rounds = vec![
        RoundInfo {
            number: 1,
            start_tick: Some(Tick(10)),
            freeze_end_tick: Some(Tick(20)),
            end_tick: Tick(100),
            official_end_tick: Some(Tick(120)),
            winner_team: Team::Terrorist,
            reason: "x".into(),
            is_knife_round: false,
        },
        RoundInfo {
            number: 2,
            start_tick: Some(Tick(130)),
            freeze_end_tick: Some(Tick(140)),
            end_tick: Tick(200),
            official_end_tick: None,
            winner_team: Team::CounterTerrorist,
            reason: "y".into(),
            is_knife_round: false,
        },
    ];
    assert_eq!(events::round_at_tick(&rounds, Tick(9)), None);
    assert_eq!(events::round_at_tick(&rounds, Tick(10)).unwrap().number, 1);
    assert_eq!(events::round_at_tick(&rounds, Tick(20)).unwrap().number, 1);
    assert_eq!(events::round_at_tick(&rounds, Tick(100)).unwrap().number, 1);
    assert_eq!(events::round_at_tick(&rounds, Tick(120)).unwrap().number, 1);
    assert_eq!(events::round_at_tick(&rounds, Tick(121)), None);
    assert_eq!(events::round_at_tick(&rounds, Tick(130)).unwrap().number, 2);
    assert_eq!(events::round_at_tick(&rounds, Tick(200)).unwrap().number, 2);
    assert_eq!(events::round_at_tick(&rounds, Tick(201)), None);
}

#[test]
fn event_ownership_and_semantic_dedup_keep_one_kill() {
    let rounds = vec![RoundInfo {
        number: 1,
        start_tick: Some(Tick(1)),
        freeze_end_tick: Some(Tick(2)),
        end_tick: Tick(1000),
        official_end_tick: None,
        winner_team: Team::Terrorist,
        reason: "x".into(),
        is_knife_round: false,
    }];
    let raw = |name: &str, tick: i32| awpy::GameEvent {
        tick,
        name: name.into(),
        msg_type: 0,
        keys: vec![],
        payload: vec![],
    };
    let kill = awpy::Kill {
        tick: 10,
        attacker_steamid: Some(1),
        attacker_entity_id: Some(1),
        attacker_name: Some("A".into()),
        victim_steamid: Some(2),
        victim_entity_id: Some(2),
        victim_name: Some("B".into()),
        weapon: "ak47".into(),
        ..Default::default()
    };
    let sources = events::EventSources {
        raw_events: vec![
            raw("player_death", 10),
            raw("weapon_fire", 10),
            raw("round_end", 10),
            raw("custom_note", 10),
        ],
        kills: vec![kill.clone(), kill],
        damages: vec![],
        shots: vec![],
        bombs: vec![],
        blinds: vec![],
        grenades: vec![],
        smokes: vec![],
        fires: vec![],
    };
    let built = events::build_events(sources, &rounds, 64.0);
    assert_eq!(built.kills.len(), 1);
    assert_eq!(
        built
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Kill)
            .count(),
        1
    );
    assert_eq!(built.duplicate_counts[&events::EventOwner::Kills], 1);
    assert_eq!(built.duplicate_counts[&events::EventOwner::Generic], 2);
    assert!(
        built
            .events
            .iter()
            .any(|e| e.kind == EventKind::Other && e.raw_name == "custom_note")
    );
    assert_eq!(built.kills[0].round, Some(1));
}

#[test]
fn scoreboard_counts_kills_deaths_assists_and_skips_freeze_artifacts() {
    let rounds = vec![RoundInfo {
        number: 1,
        start_tick: Some(Tick(0)),
        freeze_end_tick: Some(Tick(100)),
        end_tick: Tick(1000),
        official_end_tick: None,
        winner_team: Team::Terrorist,
        reason: "x".into(),
        is_knife_round: false,
    }];
    let make = |tick: i32, actor: u64, target: u64, assister: Option<u64>| DemoEvent {
        tick: Tick(tick),
        kind: EventKind::Kill,
        raw_name: "player_death".into(),
        actor: Some(PlayerId::canonical(Some(actor), Some(1))),
        target: Some(PlayerId::canonical(Some(target), Some(2))),
        extra: serde_json::json!({"assister": assister}),
        ..DemoEvent::default()
    };
    let stats = events::compute_scoreboard(
        &[
            make(50, 1, 2, None),
            make(300, 1, 2, Some(3)),
            make(400, 2, 1, None),
        ],
        &rounds,
        &[],
        64.0,
    );
    let one = stats.iter().find(|s| s.player.steam_id == Some(1)).unwrap();
    let two = stats.iter().find(|s| s.player.steam_id == Some(2)).unwrap();
    let three = stats.iter().find(|s| s.player.steam_id == Some(3)).unwrap();
    assert_eq!((one.kills, one.deaths, one.assists), (1, 1, 0));
    assert_eq!((two.kills, two.deaths, two.assists), (1, 1, 0));
    assert_eq!((three.kills, three.deaths, three.assists), (0, 0, 1));
}

fn synthetic_rows(count: i32, players: i32) -> Vec<fields::RawPlayerTick> {
    let mut rows = Vec::new();
    for tick in 0..count {
        for p in 0..players {
            rows.push(fields::RawPlayerTick {
                tick: Tick(tick),
                id: PlayerId::canonical(Some(100 + p as u64), Some(p)),
                team: if p % 2 == 0 {
                    Team::Terrorist
                } else {
                    Team::CounterTerrorist
                },
                alive: true,
                position: Some(WorldPoint::new(tick as f32, p as f32, 1.0)),
                velocity: Some([64.0, 0.0, 0.0]),
                eye: [tick as f32 * 0.1, p as f32],
                eye_height: Some(64.0),
                duck: None,
                punch: Some([0.0, 0.0]),
                buttons: Some(tick as u64),
                flags: 0,
                weapon_id: Some(0),
                health: Some(100),
                armor: Some(100),
                money: Some(800),
                equipment_value: Some(0),
                flash_remaining: Some(0.0),
                fov: Some(90),
                reloading: false,
                crosshair_code: None,
                usercmd_mouse: None,
                clip_ammo: None,
                reserve_ammo: None,
                inventory: Vec::new(),
                grenade_counts: [0; 5],
                mvp_count: None,
            });
        }
    }
    rows
}

#[test]
fn tickstore_is_dense_interpolates_and_derives_velocity_on_budget() {
    let rows = synthetic_rows(10, 2);
    let built = tickstore::TickStoreBuilder::from_rows(0, 9, 64.0, rows);
    built.store.validate().unwrap();
    assert_eq!(built.store.players.len(), 2);
    assert_eq!(built.store.tick_count(), 10);
    assert_eq!(built.store.players_at_exact(5).len(), 2);
    let exact = built.store.players_at_exact(5);
    assert_eq!(exact[0].position.unwrap().x, 5.0);
    let fraction = built.store.players_at_fractional(5.5);
    assert_eq!(fraction[0].position.unwrap().x, 5.5);
    let id = PlayerId::canonical(Some(100), Some(0));
    assert_eq!(built.store.velocity_at(&id, 5), Some([64.0, 0.0, 0.0]));
    let mut store = built.store;
    assert!(!store.trim_to_budget(1));
    assert_eq!(
        store.velocity_storage,
        tickstore::VelocityStorage::DerivedFromPosition
    );
    let derived = store.velocity_at(&id, 5).unwrap();
    assert!((derived[0] - 64.0).abs() < 0.01);
}

#[test]
fn tickstore_dense_columns_derive_velocity_when_budget_is_tight() {
    let tick_count = 10_000usize;
    let col = tickstore::PlayerColumns {
        id: PlayerId::canonical(Some(100), Some(0)),
        alive: vec![true; tick_count],
        pos: vec![[0.0; 3]; tick_count],
        vel: vec![[64.0, 0.0, 0.0]; tick_count],
        eye: vec![[0.0; 2]; tick_count],
        eye_height: vec![64.0; tick_count],
        duck: Vec::new(),
        punch: vec![[0.0; 2]; tick_count],
        buttons: vec![0; tick_count],
        flags: vec![0; tick_count],
        weapon: vec![0; tick_count],
        hp_armor: vec![[100, 100]; tick_count],
        money: vec![800; tick_count],
        equipment_value: vec![0; tick_count],
        flash: vec![0.0; tick_count],
        fov: vec![90; tick_count],
        team: vec![1; tick_count],
        pos_valid: vec![true; tick_count],
    };
    let mut store = tickstore::TickStore {
        first_tick: 0,
        last_tick: tick_count as i32 - 1,
        tick_rate: 64.0,
        players: vec![col],
        player_info: Vec::new(),
        weapon_names: Vec::new(),
        velocity_storage: tickstore::VelocityStorage::Stored,
    };
    store.validate().unwrap();
    let projected = 115_200usize * (1 + 12 + 12 + 8 + 4 + 8 + 8 + 2 + 2 + 2 + 2 + 4 + 1 + 1 + 1);
    assert!(projected * 10 <= tickstore::TICKSTORE_MEMORY_BUDGET_BYTES);
    let id = store.players[0].id.clone();
    assert_eq!(store.velocity_at(&id, 50), Some([64.0, 0.0, 0.0]));
    store.trim_to_budget(1);
    assert_eq!(
        store.velocity_storage,
        tickstore::VelocityStorage::DerivedFromPosition
    );
    assert!(store.players.iter().all(|c| c.vel.is_empty()));
}

#[test]
fn cache_hit_miss_version_and_corruption_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.bin");
    std::fs::write(&source, b"source-prefix").unwrap();
    let options = cache::CacheOptions::with_dir(dir.path().join("cache"));
    let key = cache::CacheKey::from_source(&source, cache::CACHE_FORMAT_VERSION).unwrap();
    assert!(matches!(
        cache::load_cache(&options, &source, &key).0,
        cache::CacheLoad::Miss
    ));
    let rows = synthetic_rows(3, 1);
    let store = tickstore::TickStoreBuilder::from_rows(0, 2, 64.0, rows).store;
    let payload = cache::CachedDocument {
        summary: DemoSummary::default(),
        events: events::BuiltEvents::default(),
        rounds: vec![],
        players: vec![],
        smokes: vec![],
        fires: vec![],
        grenades: vec![],
        tick_store: store,
        hud_store: hudstore::HudStore::default(),
        hud_scoreboard: Vec::new(),
        diagnostics: vec![],
        build_diagnostics: tickstore::BuildDiagnostics {
            missing_ticks: 0,
            duplicate_tick_rows: 0,
            out_of_range_rows: 0,
            derived_velocity: false,
            memory_bytes: 0,
            build_wall_ms: 0,
            tick_rate_source: fields::TickRateSource::DemoHeader,
        },
        event_counts: std::collections::BTreeMap::new(),
    };
    cache::save_cache(&options, &source, &key, &payload).unwrap();
    assert!(matches!(
        cache::load_cache(&options, &source, &key).0,
        cache::CacheLoad::Hit(_)
    ));
    let path = cache::cache_path_for(&options, &key);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[12] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    assert!(matches!(
        cache::load_cache(&options, &source, &key).0,
        cache::CacheLoad::CorruptRebuilt
    ));
    assert!(!path.exists());
    let key2 = cache::CacheKey::from_source(&source, cache::CACHE_FORMAT_VERSION + 1).unwrap();
    assert!(!options.dir.clone().unwrap().join(key2.filename()).exists());
}

#[test]
fn scoreboard_records_assister_and_flash_assists_without_double_counting() {
    use serde_json::json;

    let rounds = vec![RoundInfo {
        number: 1,
        start_tick: Some(Tick(1)),
        freeze_end_tick: Some(Tick(10)),
        end_tick: Tick(500),
        official_end_tick: Some(Tick(600)),
        winner_team: Team::Terrorist,
        reason: "x".into(),
        is_knife_round: false,
    }];
    let kill = |tick: i32, extra: serde_json::Value| DemoEvent {
        tick: Tick(tick),
        kind: EventKind::Kill,
        raw_name: "player_death".into(),
        actor: Some(PlayerId::canonical(Some(100), None)),
        actor_name: None,
        target: Some(PlayerId::canonical(Some(200), None)),
        target_name: None,
        position: None,
        target_position: None,
        weapon: Some("ak47".into()),
        description: String::new(),
        round: Some(1),
        duration_ticks: None,
        extra,
    };
    let blind = |tick: i32, duration: f64, extra: serde_json::Value| DemoEvent {
        tick: Tick(tick),
        kind: EventKind::Blind,
        raw_name: "player_blind".into(),
        actor: Some(PlayerId::canonical(Some(300), None)),
        actor_name: None,
        target: Some(PlayerId::canonical(Some(200), None)),
        target_name: None,
        position: None,
        target_position: None,
        weapon: Some("flashbang".into()),
        description: String::new(),
        round: Some(1),
        duration_ticks: None,
        extra: {
            let mut value = extra;
            value["duration"] = json!(duration);
            value
        },
    };
    let kills = vec![
        kill(
            50,
            json!({
                "assister": 400,
                "assister_side": "terrorist",
                "attacker_steamid": 100,
                "victim_steamid": 200,
                "attacker_side": "terrorist",
                "victim_side": "counter-terrorist"
            }),
        ),
        kill(
            90,
            json!({
                "attacker_steamid": 100,
                "victim_steamid": 200,
                "attacker_side": "terrorist",
                "victim_side": "counter-terrorist"
            }),
        ),
    ];
    let blinds = vec![
        blind(
            40,
            1.0,
            json!({
                "attacker_steamid": 300,
                "victim_steamid": 200,
                "attacker_side": "terrorist",
                "victim_side": "counter-terrorist"
            }),
        ),
        // Same flash thrower is already the recorded assister on the first kill:
        // it must still count once, and the second kill separately.
        blind(
            70,
            1.0,
            json!({
                "attacker_steamid": 400,
                "victim_steamid": 200,
                "attacker_side": "terrorist",
                "victim_side": "counter-terrorist"
            }),
        ),
        // Expired before the kill: not an assist.
        blind(
            0,
            0.5,
            json!({
                "attacker_steamid": 500,
                "victim_steamid": 200,
                "attacker_side": "terrorist",
                "victim_side": "counter-terrorist"
            }),
        ),
    ];
    let stats = events::compute_scoreboard(&kills, &rounds, &blinds, 64.0);
    let assist = |id: u64| {
        stats
            .iter()
            .find(|row| row.player.steam_id == Some(id))
            .map(|row| row.assists)
            .unwrap_or(0)
    };
    assert_eq!(assist(100), 0);
    assert_eq!(assist(300), 2);
    assert_eq!(assist(400), 2);
    assert_eq!(assist(500), 0);
    let killer = stats
        .iter()
        .find(|row| row.player.steam_id == Some(100))
        .unwrap();
    assert_eq!((killer.kills, killer.deaths), (2, 0));
    let victim = stats
        .iter()
        .find(|row| row.player.steam_id == Some(200))
        .unwrap();
    assert_eq!(victim.deaths, 2);
}

#[test]
fn scoreboard_uses_demo_tick_rate_for_flash_window_and_excludes_knife_rounds() {
    use serde_json::json;

    let rounds = vec![
        RoundInfo {
            number: 1,
            start_tick: Some(Tick(1)),
            freeze_end_tick: Some(Tick(2)),
            end_tick: Tick(999),
            official_end_tick: None,
            winner_team: Team::Terrorist,
            reason: "x".into(),
            is_knife_round: true,
        },
        RoundInfo {
            number: 2,
            start_tick: Some(Tick(1000)),
            freeze_end_tick: Some(Tick(1001)),
            end_tick: Tick(1999),
            official_end_tick: None,
            winner_team: Team::Terrorist,
            reason: "y".into(),
            is_knife_round: false,
        },
    ];
    let kill = |tick: i32| DemoEvent {
        tick: Tick(tick),
        kind: EventKind::Kill,
        raw_name: "player_death".into(),
        actor: Some(PlayerId::canonical(Some(100), None)),
        actor_name: None,
        target: Some(PlayerId::canonical(Some(200), None)),
        target_name: None,
        position: None,
        target_position: None,
        weapon: Some("ak47".into()),
        description: String::new(),
        round: None,
        duration_ticks: None,
        extra: json!({
            "attacker_steamid": 100,
            "victim_steamid": 200,
            "attacker_side": "terrorist",
            "victim_side": "counter-terrorist"
        }),
    };
    let blind = |tick: i32, duration: f64| DemoEvent {
        tick: Tick(tick),
        kind: EventKind::Blind,
        raw_name: "player_blind".into(),
        actor: Some(PlayerId::canonical(Some(300), None)),
        actor_name: None,
        target: Some(PlayerId::canonical(Some(200), None)),
        target_name: None,
        position: None,
        target_position: None,
        weapon: Some("flashbang".into()),
        description: String::new(),
        round: None,
        duration_ticks: None,
        extra: json!({
            "duration": duration,
            "attacker_steamid": 300,
            "victim_steamid": 200,
            "attacker_side": "terrorist",
            "victim_side": "counter-terrorist"
        }),
    };
    // At 64 tick/s, 32 ticks is 0.5s, so a 1.0s blind is active.
    let stats_64 = events::compute_scoreboard(&[kill(1034)], &rounds, &[blind(1002, 1.0)], 64.0);
    assert_eq!(
        stats_64
            .iter()
            .find(|row| row.player.steam_id == Some(300))
            .unwrap()
            .assists,
        1
    );
    // At 32 tick/s, 32 ticks is 1.0s, so a 1.0s blind has expired.
    let stats_32 = events::compute_scoreboard(&[kill(1034)], &rounds, &[blind(1002, 1.0)], 32.0);
    assert!(
        stats_32
            .iter()
            .all(|row| row.player.steam_id != Some(300) || row.assists == 0)
    );
    let knife_stats = events::compute_scoreboard(&[kill(50)], &rounds, &[], 64.0);
    assert!(knife_stats.is_empty());
}

#[test]
#[ignore = "requires DEMOSIGHT_SAMPLES (or OTTO_SAMPLES) real demo"]
fn load_progress_is_monotonic_for_uncached_and_cache_hit() {
    let Some(source) = local_demo() else {
        eprintln!("no local demo, skipping progress integration");
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let options = crate::OpenOptions::with_cache(cache::CacheOptions::with_dir(temp.path()));
    let mut seen = Vec::new();
    let first =
        DemoDocument::open_with_progress(&source, options.clone(), |p| seen.push(p)).unwrap();
    assert!(seen.windows(2).all(|w| w[1].percent >= w[0].percent));
    assert!(seen.iter().any(|p| p.stage == crate::LoadStage::Events));
    assert!(seen.iter().any(|p| p.stage == crate::LoadStage::Rounds));
    assert!(seen.iter().any(|p| p.stage == crate::LoadStage::TickStore));
    assert!(seen.iter().any(|p| p.stage == crate::LoadStage::WriteCache));
    let stage_order = |p: &crate::LoadProgress| match p.stage {
        crate::LoadStage::CacheLookup => 0,
        crate::LoadStage::Events => 1,
        crate::LoadStage::Rounds => 2,
        crate::LoadStage::TickStore => 3,
        crate::LoadStage::WriteCache => 4,
        crate::LoadStage::LoadCache => 5,
        crate::LoadStage::Complete => 6,
    };
    assert!(
        seen.windows(2)
            .all(|w| stage_order(&w[0]) <= stage_order(&w[1]))
    );
    assert_eq!(first.cache_status(), cache::CacheStatus::Miss);
    let mut hit_steps = Vec::new();
    let second = DemoDocument::open_with_progress(&source, options, |p| hit_steps.push(p)).unwrap();
    assert_eq!(second.cache_status(), cache::CacheStatus::Hit);
    assert!(hit_steps.windows(2).all(|w| w[1].percent >= w[0].percent));
    assert!(
        hit_steps
            .windows(2)
            .all(|w| stage_order(&w[0]) <= stage_order(&w[1]))
    );
    assert!(
        hit_steps
            .iter()
            .any(|p| p.stage == crate::LoadStage::LoadCache)
    );
    assert!(
        !hit_steps
            .iter()
            .any(|p| p.stage == crate::LoadStage::Events)
    );
    assert!(
        !hit_steps
            .iter()
            .any(|p| p.stage == crate::LoadStage::TickStore)
    );
    assert!(
        !hit_steps
            .iter()
            .any(|p| p.stage == crate::LoadStage::WriteCache)
    );
}

#[test]
fn tickstore_streaming_forward_fills_gaps_counts_duplicates_and_merges_reconnects() {
    let make = |tick: i32, pid: PlayerId, pos: Option<f32>, hp: i32| fields::RawPlayerTick {
        tick: Tick(tick),
        id: pid.clone(),
        team: Team::Terrorist,
        alive: hp > 0,
        position: pos.map(|x| WorldPoint::new(x, 0.0, 1.0)),
        velocity: Some([10.0, 0.0, 0.0]),
        eye: [1.0, 2.0],
        eye_height: Some(64.0),
        duck: None,
        punch: Some([0.0, 0.0]),
        buttons: Some(1),
        flags: 0,
        weapon_id: Some(0),
        health: Some(hp),
        armor: Some(100),
        money: Some(800),
        equipment_value: Some(0),
        flash_remaining: Some(0.0),
        fov: Some(90),
        reloading: false,
        crosshair_code: None,
        usercmd_mouse: None,
        clip_ammo: None,
        reserve_ammo: None,
        inventory: Vec::new(),
        grenade_counts: [0; 5],
        mvp_count: None,
    };
    let reconnect_a = PlayerId::canonical(Some(42), Some(1));
    let reconnect_b = PlayerId::canonical(Some(42), Some(7));
    let bot = PlayerId::canonical(Some(0), Some(9));
    let rows = vec![
        make(10, reconnect_a.clone(), Some(1.0), 100),
        make(10, reconnect_a.clone(), Some(2.0), 90), // same (player,tick): last legal state wins
        make(12, reconnect_b, Some(5.0), 80),         // reconnect slot merges into Steam identity
        make(13, bot.clone(), None, 0),
    ];
    let mut builder = tickstore::TickStoreBuilder::streaming(64.0);
    builder.observe_tick(10);
    for row in rows {
        builder.push(&row);
    }
    builder.observe_tick(13);
    let built = builder.finish(std::time::Instant::now());
    built.store.validate().unwrap();
    assert_eq!(built.store.first_tick, 10);
    assert_eq!(built.store.last_tick, 13);
    assert_eq!(built.store.tick_count(), 4);
    assert_eq!(built.store.players.len(), 2);
    assert_eq!(built.diagnostics.duplicate_tick_rows, 1);
    assert!(built.diagnostics.missing_ticks >= 1);
    let player = built.store.player_row(&reconnect_a, 10).unwrap();
    assert_eq!(player.position.unwrap().x, 2.0);
    assert_eq!(player.health, 90);
    let gap = built.store.player_row(&reconnect_a, 11).unwrap();
    assert_eq!(gap.position.unwrap().x, 2.0); // forward-fill, not interpolation
    let merged = built.store.player_row(&reconnect_a, 12).unwrap();
    assert_eq!(merged.position.unwrap().x, 5.0);
    let end = built.store.player_row(&reconnect_a, 13).unwrap();
    assert_eq!(end.health, 80);
    let bot_col = built.store.player_row(&bot, 13).unwrap();
    assert!(!bot_col.alive);
    assert!(bot_col.position.is_none());
}

#[test]
fn tickstore_115200_ticks_ten_players_within_budget_and_derived_when_over_limit() {
    let tick_count = 115_200usize;
    let column = |id: PlayerId| tickstore::PlayerColumns {
        id,
        alive: vec![true; tick_count],
        pos: vec![[0.0; 3]; tick_count],
        vel: vec![[1.0, 0.0, 0.0]; tick_count],
        eye: vec![[0.0; 2]; tick_count],
        eye_height: vec![64.0; tick_count],
        duck: Vec::new(),
        punch: vec![[0.0; 2]; tick_count],
        buttons: vec![0; tick_count],
        flags: vec![0; tick_count],
        weapon: vec![0; tick_count],
        hp_armor: vec![[100, 100]; tick_count],
        money: vec![800; tick_count],
        equipment_value: vec![0; tick_count],
        flash: vec![0.0; tick_count],
        fov: vec![90; tick_count],
        team: vec![1; tick_count],
        pos_valid: vec![true; tick_count],
    };
    let players: Vec<_> = (0..10)
        .map(|i| column(PlayerId::canonical(Some(1000 + i), None)))
        .collect();
    let mut store = tickstore::TickStore {
        first_tick: 0,
        last_tick: tick_count as i32 - 1,
        tick_rate: 64.0,
        players,
        player_info: Vec::new(),
        weapon_names: Vec::new(),
        velocity_storage: tickstore::VelocityStorage::Stored,
    };
    store.validate().unwrap();
    assert!(store.memory_bytes() <= tickstore::TICKSTORE_MEMORY_BUDGET_BYTES);
    assert!(!store.trim_to_budget(1));
    assert_eq!(
        store.velocity_storage,
        tickstore::VelocityStorage::DerivedFromPosition
    );
    assert!(store.players.iter().all(|column| column.vel.is_empty()));
    assert!(store.memory_bytes() <= tickstore::TICKSTORE_MEMORY_BUDGET_BYTES);
}

#[test]
fn cache_decode_reports_large_real_shape_payload() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.bin");
    std::fs::write(&source, b"source").unwrap();
    let key = cache::CacheKey::from_source(&source, cache::CACHE_FORMAT_VERSION).unwrap();
    let store = tickstore::TickStoreBuilder::from_rows(0, 2, 64.0, synthetic_rows(3, 1)).store;
    let payload = cache::CachedDocument {
        summary: DemoSummary::default(),
        events: events::BuiltEvents::default(),
        rounds: vec![],
        players: vec![],
        smokes: vec![],
        fires: vec![],
        grenades: vec![],
        tick_store: store,
        hud_store: hudstore::HudStore::default(),
        hud_scoreboard: Vec::new(),
        diagnostics: vec![],
        build_diagnostics: tickstore::BuildDiagnostics {
            missing_ticks: 0,
            duplicate_tick_rows: 0,
            out_of_range_rows: 0,
            derived_velocity: false,
            memory_bytes: 0,
            build_wall_ms: 0,
            tick_rate_source: fields::TickRateSource::DemoHeader,
        },
        event_counts: std::collections::BTreeMap::new(),
    };
    let bytes = cache::encode_cache(&key, &payload).unwrap();
    let decoded = cache::decode_cache(&key, &bytes);
    assert!(decoded.is_ok(), "decode should work: {decoded:?}");
}

#[test]
fn b3_tickstore_columns_crosshair_history_and_clock() {
    let id = PlayerId::canonical(Some(777), Some(1));
    let mk = |tick: i32, code: &str| fields::RawPlayerTick {
        tick: Tick(tick),
        id: id.clone(),
        team: Team::Terrorist,
        alive: true,
        position: Some(WorldPoint::new(tick as f32, 0.0, 0.0)),
        velocity: Some([0.0; 3]),
        eye: [0.0, 0.0],
        eye_height: Some(64.0),
        duck: None,
        punch: Some([0.0; 2]),
        buttons: Some(0),
        flags: 0,
        weapon_id: Some(0),
        health: Some(100),
        armor: Some(100),
        money: Some(800),
        equipment_value: Some(0),
        flash_remaining: Some(0.0),
        fov: Some(90),
        reloading: false,
        crosshair_code: Some(code.to_string()),
        usercmd_mouse: None,
        clip_ammo: Some(30),
        reserve_ammo: Some(90),
        inventory: vec![0, 1],
        grenade_counts: [1, 2, 0, 0, 0],
        mvp_count: Some(3),
    };
    let mut builder = hudstore::HudStoreBuilder::streaming();
    builder.observe_tick(1);
    builder.push(&mk(1, "CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi"));
    builder.push(&mk(2, "CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi"));
    builder.push(&mk(3, "CS9tUjYa6c597kaLJP9GDCFAhOeeujDBVJvuB2JHs4E2yD"));
    builder.push_match_clock(
        1,
        fields::RawMatchClock {
            round_time_remaining_ticks: Some(115),
            bomb_planted: false,
            bomb_countdown_ticks: None,
        },
    );
    builder.push_match_clock(
        2,
        fields::RawMatchClock {
            round_time_remaining_ticks: Some(114),
            bomb_planted: true,
            bomb_countdown_ticks: Some(240),
        },
    );
    let built = builder.finish();
    built.validate().unwrap();
    let row = built.player_hud(&id, 2).unwrap();
    assert_eq!(row.clip_ammo, Some(30));
    assert_eq!(row.reserve_ammo, Some(90));
    assert_eq!(row.inventory, vec![0, 1]);
    assert_eq!(row.grenade_counts, [1, 2, 0, 0, 0]);
    assert_eq!(
        built.crosshair_at(&id, 2),
        Some("CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi")
    );
    assert_eq!(
        built.crosshair_at(&id, 3),
        Some("CS9tUjYa6c597kaLJP9GDCFAhOeeujDBVJvuB2JHs4E2yD")
    );
    assert_eq!(built.players[0].crosshair_history.len(), 2);
    let clock = built.match_clock_at(2).unwrap();
    assert_eq!(clock.round_time_remaining_ticks, Some(114));
    assert!(clock.bomb_planted);
    assert_eq!(clock.bomb_countdown_ticks, Some(240));
}

#[test]
fn b3_hud_scoreboard_enriches_damage_and_official_mvp_without_changing_base_stats() {
    use serde_json::json;

    let rounds = vec![RoundInfo {
        number: 1,
        start_tick: Some(Tick(0)),
        freeze_end_tick: None,
        end_tick: Tick(10000),
        official_end_tick: None,
        winner_team: Team::Terrorist,
        reason: "x".into(),
        is_knife_round: false,
    }];
    let id = PlayerId::canonical(Some(1), None);
    let victim = PlayerId::canonical(Some(2), None);
    let damage = DemoEvent {
        tick: Tick(10),
        kind: EventKind::Damage,
        raw_name: "player_hurt".into(),
        actor: Some(id.clone()),
        target: Some(victim),
        extra: json!({
            "dmg_health": 79,
            "health_pre": 100,
            "health_post": 21,
            "attacker_side": "terrorist",
            "victim_side": "counter-terrorist",
        }),
        ..Default::default()
    };
    let base = vec![PlayerMatchStats {
        player: id.clone(),
        kills: 1,
        deaths: 0,
        assists: 0,
    }];
    let mut mvps = std::collections::HashMap::new();
    mvps.insert(id.clone(), 2);
    let rows = hudstore::enrich_scoreboard(&base, &[damage], &rounds, &mvps);
    assert_eq!(rows[0].damage, 79);
    assert_eq!(rows[0].mvps, Some(2));
    assert_eq!(base[0].kills, 1);
}

#[test]
fn b3_hud_columns_remain_out_of_shared_tickstore_literals() {
    let id = PlayerId::canonical(Some(777), Some(1));
    let row = fields::RawPlayerTick {
        tick: Tick(1),
        id: id.clone(),
        team: Team::Terrorist,
        alive: true,
        position: None,
        velocity: None,
        eye: [0.0; 2],
        eye_height: None,
        duck: None,
        punch: None,
        buttons: None,
        flags: 0,
        weapon_id: None,
        health: Some(100),
        armor: Some(0),
        money: Some(800),
        equipment_value: Some(0),
        flash_remaining: None,
        fov: None,
        reloading: false,
        crosshair_code: None,
        usercmd_mouse: None,
        clip_ammo: Some(30),
        reserve_ammo: Some(90),
        inventory: vec![1],
        grenade_counts: [0, 1, 0, 0, 0],
        mvp_count: Some(3),
    };
    let mut builder = hudstore::HudStoreBuilder::new(1, 1);
    builder.push(&row);
    let store = builder.finish();
    store.validate().unwrap();
    let hud = store.player_hud(&id, 1).unwrap();
    assert_eq!(hud.clip_ammo, Some(30));
    assert_eq!(hud.reserve_ammo, Some(90));
    assert_eq!(hud.inventory, vec![1]);
    assert_eq!(hud.grenade_counts, [0, 1, 0, 0, 0]);
    assert_eq!(hud.mvp_count, Some(3));
}

#[test]
fn b3_attacker_blind_matches_tick_and_participant_handles() {
    use serde_json::json;

    let base_kill = |tick: i32| DemoEvent {
        tick: Tick(tick),
        kind: EventKind::Kill,
        raw_name: "player_death".into(),
        actor: Some(PlayerId::new(None, Some(10))),
        target: Some(PlayerId::new(None, Some(20))),
        extra: json!({"attacker_blind": null}),
        ..Default::default()
    };
    let raw = |tick: i32, attacker_pawn: i64, victim_pawn: i64, blind: Option<&str>| {
        let mut keys = vec![
            ("attacker".to_string(), "1".to_string()),
            ("attacker_pawn".to_string(), attacker_pawn.to_string()),
            ("userid".to_string(), "2".to_string()),
            ("userid_pawn".to_string(), victim_pawn.to_string()),
        ];
        if let Some(blind) = blind {
            keys.push(("attackerblind".to_string(), blind.to_string()));
        }
        awpy::GameEvent {
            tick,
            name: "player_death".into(),
            msg_type: 0,
            keys,
            payload: vec![],
        }
    };
    let a_handle = 10_i64 | (2_i64 << 15);
    let v_handle = 20_i64 | (3_i64 << 15);
    let mut events = vec![base_kill(10), base_kill(11), base_kill(12), base_kill(13)];
    let raw_events = vec![
        raw(10, a_handle, v_handle, Some("1")),
        raw(11, a_handle, v_handle, Some("0")),
        raw(12, a_handle, v_handle, None),
        raw(13, 11_i64 | (2_i64 << 15), v_handle, Some("1")),
    ];
    hudstore::attach_attacker_blind_flags(&mut events, &raw_events);
    let blind_for = |tick: i32| {
        events
            .iter()
            .find(|k| k.tick.get() == tick)
            .and_then(|k| k.extra.get("attacker_blind"))
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    assert_eq!(blind_for(10), json!(true));
    assert_eq!(blind_for(11), json!(false));
    assert_eq!(blind_for(12), serde_json::Value::Null);
    assert_eq!(blind_for(13), serde_json::Value::Null);
}

#[test]
fn damaged_files_are_errors_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let open = |bytes: &[u8]| {
        let path = dir.path().join("damaged.dem");
        std::fs::write(&path, bytes).unwrap();
        let options = crate::OpenOptions::with_cache(cache::CacheOptions::disabled());
        match DemoDocument::open_with_options(&path, options) {
            Ok(_) => panic!("opened a damaged file"),
            Err(error) => error.to_string(),
        }
    };
    let mut cut = b"PBDEMS2\0".to_vec();
    cut.extend_from_slice(&(300u32 * 1024 * 1024).to_le_bytes());
    cut.extend_from_slice(&[0; 2 * 1024 * 1024]);
    let error = open(&cut);
    assert!(error.contains("缺了 297 MB"), "{error}");
    for bytes in [&b""[..], b"PBDEMS2\0", b"not a demo at all", &[0xff; 4096]] {
        assert!(!open(bytes).is_empty());
    }
}

#[test]
fn equipment_value_flows_through_tickstore_and_snapshot() {
    let id = PlayerId::canonical(Some(900), Some(1));
    let make = |tick: i32, equip: Option<i32>| fields::RawPlayerTick {
        tick: Tick(tick),
        id: id.clone(),
        team: Team::CounterTerrorist,
        alive: true,
        position: Some(WorldPoint::new(0.0, 0.0, 0.0)),
        velocity: Some([0.0; 3]),
        eye: [0.0; 2],
        eye_height: Some(64.0),
        duck: None,
        punch: Some([0.0; 2]),
        buttons: Some(0),
        flags: 0,
        weapon_id: None,
        health: Some(100),
        armor: Some(100),
        money: Some(1200),
        equipment_value: equip,
        flash_remaining: Some(0.0),
        fov: Some(90),
        reloading: false,
        crosshair_code: None,
        usercmd_mouse: None,
        clip_ammo: None,
        reserve_ammo: None,
        inventory: Vec::new(),
        grenade_counts: [0; 5],
        mvp_count: None,
    };
    let mut builder = tickstore::TickStoreBuilder::streaming(64.0);
    builder.observe_tick(10);
    builder.push(&make(10, Some(4750)));
    builder.observe_tick(11);
    builder.observe_tick(12);
    builder.push(&make(12, Some(5200)));
    let built = builder.finish(std::time::Instant::now());
    built.store.validate().unwrap();

    let row10 = built.store.player_row(&id, 10).unwrap();
    assert_eq!(row10.equipment_value, 4750);
    assert_eq!(
        row10.to_player_snapshot("P".into(), &[]).equipment_value,
        4750
    );
    assert_eq!(
        built.store.player_row(&id, 11).unwrap().equipment_value,
        4750
    );
    assert_eq!(
        built.store.player_row(&id, 12).unwrap().equipment_value,
        5200
    );
}

#[test]
fn knife_item_definition_and_subclass_resolve_specific_names() {
    use fields::resolve_weapon_variant_name;
    assert_eq!(
        resolve_weapon_variant_name("CKnife", Some(42), None),
        Some("knife")
    );
    assert_eq!(
        resolve_weapon_variant_name("CKnife", Some(59), None),
        Some("knife_t")
    );
    assert_eq!(
        resolve_weapon_variant_name("CKnife", Some(500), None),
        Some("bayonet")
    );
    assert_eq!(
        resolve_weapon_variant_name("CKnife", Some(507), None),
        Some("knife_karambit")
    );
    assert_eq!(
        resolve_weapon_variant_name("CKnife", Some(515), None),
        Some("knife_butterfly")
    );
    assert_eq!(
        resolve_weapon_variant_name("CKnife", None, Some(1_353_709_123)),
        Some("knife_butterfly")
    );
}

#[test]
fn tick_store_validate_accepts_derived_velocity() {
    let id = PlayerId::canonical(Some(76561198000000001), None);
    let mut builder = tickstore::TickStoreBuilder::streaming(64.0);
    for tick in [1, 2, 3] {
        builder.observe_tick(tick);
        builder.push(&fields::RawPlayerTick {
            id: id.clone(),
            tick: Tick(tick),
            alive: true,
            position: Some(WorldPoint::new(tick as f32 * 10.0, 0.0, 0.0)),
            velocity: Some([640.0, 0.0, 0.0]),
            eye: [0.0, 0.0],
            eye_height: Some(64.0),
            duck: Some(0.0),
            punch: None,
            buttons: None,
            flags: 0,
            reloading: false,
            weapon_id: None,
            clip_ammo: None,
            reserve_ammo: None,
            inventory: Vec::new(),
            grenade_counts: [0; 5],
            crosshair_code: None,
            health: Some(100),
            armor: Some(100),
            money: Some(800),
            equipment_value: Some(0),
            flash_remaining: Some(0.0),
            fov: Some(90),
            team: Team::Terrorist,
            usercmd_mouse: None,
            mvp_count: None,
        });
    }
    let mut built = builder.finish(std::time::Instant::now());
    built.store.derive_velocity();
    assert_eq!(
        built.store.velocity_storage,
        tickstore::VelocityStorage::DerivedFromPosition
    );
    built.store.validate().unwrap();
}

#[test]
fn attach_attacker_blind_flags_matches_human_players_via_entity_id() {
    let attacker = PlayerId::canonical(Some(76561198000000011), None);
    let victim = PlayerId::canonical(Some(76561198000000022), None);
    assert_eq!(attacker.slot, None);
    let mut events = vec![DemoEvent {
        tick: Tick(120),
        kind: EventKind::Kill,
        raw_name: "player_death".into(),
        actor: Some(attacker),
        actor_name: Some("A".into()),
        target: Some(victim),
        target_name: Some("B".into()),
        position: None,
        target_position: None,
        weapon: Some("ak47".into()),
        description: String::new(),
        round: Some(1),
        duration_ticks: None,
        extra: serde_json::json!({
            "attacker_entity_id": 14,
            "victim_entity_id": 23,
        }),
    }];
    let raw = vec![awpy::GameEvent {
        name: "player_death".into(),
        tick: 120,
        keys: vec![
            ("attacker_pawn".into(), ((5 << 15) | 14).to_string()),
            ("userid_pawn".into(), ((9 << 15) | 23).to_string()),
            ("attackerblind".into(), "true".into()),
        ],
        msg_type: 0,
        payload: Vec::new(),
    }];
    hudstore::attach_attacker_blind_flags(&mut events, &raw);
    assert_eq!(
        events[0]
            .extra
            .get("attacker_blind")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
}

#[test]
fn real_demo_equipment_value_matches_round_economy_when_sample_present() {
    let dir = std::env::var_os("DEMOSIGHT_SAMPLES")
        .or_else(|| std::env::var_os("OTTO_SAMPLES"))
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|home| {
                let home = std::path::PathBuf::from(home);
                let preferred = home.join("DemoSightSamples");
                if preferred.is_dir() {
                    preferred
                } else {
                    home.join("OttoSamples")
                }
            })
        });
    let Some(path) = dir.map(|d| d.join("demo21.dem")).filter(|p| p.is_file()) else {
        return;
    };
    let doc = DemoDocument::open_with_options(
        &path,
        crate::OpenOptions::with_cache(cache::CacheOptions::disabled()),
    )
    .unwrap();
    let economy = doc.round_economy().unwrap();
    let store = doc.tick_store();
    let mut checked = 0usize;
    for round in doc.rounds() {
        if round.is_knife_round {
            continue;
        }
        let Some(tick) = round.freeze_end_tick else {
            continue;
        };
        let states = store.players_at_exact(tick.get());
        for side in [Team::Terrorist, Team::CounterTerrorist] {
            let Some(expected) = economy
                .iter()
                .find(|r| r.round_num == round.number && r.side == side)
            else {
                continue;
            };
            let actual: i32 = states
                .iter()
                .filter(|s| s.team == side)
                .map(|s| s.equipment_value)
                .sum();
            assert_eq!(
                actual,
                expected.equipment_value,
                "round {} {side:?} equipment value mismatch at tick {}",
                round.number,
                tick.get()
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "expected at least one round economy check");
}

#[test]
fn dscache_rejects_bad_magic_truncated_header_wrong_version_and_corrupt_payload() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sample.dem");
    std::fs::write(&source, b"fake-demo-bytes").unwrap();
    let options = cache::CacheOptions::with_dir(dir.path().join("cache"));
    let key = cache::CacheKey::from_source(&source, cache::CACHE_FORMAT_VERSION).unwrap();
    let rows = synthetic_rows(2, 1);
    let store = tickstore::TickStoreBuilder::from_rows(0, 1, 64.0, rows).store;
    let payload = cache::CachedDocument {
        summary: DemoSummary::default(),
        events: events::BuiltEvents::default(),
        rounds: vec![],
        players: vec![],
        smokes: vec![],
        fires: vec![],
        grenades: vec![],
        tick_store: store,
        hud_store: hudstore::HudStore::default(),
        hud_scoreboard: Vec::new(),
        diagnostics: vec![],
        build_diagnostics: tickstore::BuildDiagnostics {
            missing_ticks: 0,
            duplicate_tick_rows: 0,
            out_of_range_rows: 0,
            derived_velocity: false,
            memory_bytes: 0,
            build_wall_ms: 0,
            tick_rate_source: fields::TickRateSource::DemoHeader,
        },
        event_counts: std::collections::BTreeMap::new(),
    };
    let valid = cache::encode_cache(&key, &payload).unwrap();
    let header_len = 8 + 4 + 8 + 16 + 32 + 8 + 32;
    assert!(valid.len() > header_len);

    // 1. Truncated headers (empty, partial magic, 1 byte short, header with no payload).
    for cut in [0usize, 4, 8, header_len - 1, header_len] {
        let err = cache::decode_cache(&key, &valid[..cut]).unwrap_err();
        assert!(!err.is_empty(), "expected error for cut={cut}");
    }

    // 2. Bad magic.
    let mut bad_magic = valid.clone();
    bad_magic[0..8].copy_from_slice(b"BADMAGIC");
    assert!(cache::decode_cache(&key, &bad_magic).is_err());

    // 3. Wrong format version (0, -1, +1).
    for wrong in [
        0u32,
        cache::CACHE_FORMAT_VERSION - 1,
        cache::CACHE_FORMAT_VERSION + 1,
    ] {
        let mut wrong_ver = valid.clone();
        wrong_ver[8..12].copy_from_slice(&wrong.to_le_bytes());
        assert!(
            cache::decode_cache(&key, &wrong_ver).is_err(),
            "expected error for version {wrong}"
        );
    }

    // 4. Declared payload length exceeding MAX_PAYLOAD_BYTES.
    let len_offset = 8 + 4 + 8 + 16 + 32;
    let mut huge_len = valid.clone();
    huge_len[len_offset..len_offset + 8]
        .copy_from_slice(&(cache::MAX_PAYLOAD_BYTES + 1).to_le_bytes());
    assert!(cache::decode_cache(&key, &huge_len).is_err());

    // 5. Corrupt compressed payload bytes and checksum mismatch.
    let mut bad_zstd = valid.clone();
    bad_zstd[header_len] ^= 0xff;
    assert!(cache::decode_cache(&key, &bad_zstd).is_err());
    let mut bad_tail = valid.clone();
    let last = bad_tail.len() - 1;
    bad_tail[last] ^= 0x55;
    assert!(cache::decode_cache(&key, &bad_tail).is_err());

    // 6. On-disk load_cache treats each corrupt file as CorruptRebuilt and removes it.
    let cache_path = cache::cache_path_for(&options, &key);
    std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
    for (label, bytes) in [
        ("empty", &[][..]),
        ("bad_magic", &bad_magic[..]),
        ("truncated_header", &valid[..header_len - 1]),
        ("corrupt_payload", &bad_tail[..]),
    ] {
        std::fs::write(&cache_path, bytes).unwrap();
        let (status, diag) = cache::load_cache(&options, &source, &key);
        assert!(
            matches!(status, cache::CacheLoad::CorruptRebuilt),
            "{label}: unexpected {status:?}"
        );
        assert!(diag.is_some(), "{label}: expected diagnostic");
        assert!(!cache_path.exists(), "{label}: corrupt file not removed");
    }
}

#[test]
fn nonexistent_demo_path_with_cache_options_returns_io_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist.dem");
    let options = crate::OpenOptions::with_cache(cache::CacheOptions::with_dir(dir.path()));
    match DemoDocument::open_with_options(&missing, options) {
        Ok(_) => panic!("expected error for missing demo"),
        Err(err) => assert!(matches!(err, DemoError::Io { .. }), "got {err:?}"),
    }
}

#[test]
fn events_in_range_with_inverted_bounds_returns_empty() {
    let events = vec![DemoEvent {
        tick: Tick(150),
        kind: EventKind::Shot,
        raw_name: "weapon_fire".into(),
        ..Default::default()
    }];
    assert!(events_slice_in_range(&events, Tick(200), Tick(100)).is_empty());
    assert_eq!(
        events_slice_in_range(&events, Tick(100), Tick(200)).len(),
        1
    );
}
