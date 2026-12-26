use super::*;
use demosight_demo::tickstore::{PlayerColumns, TickStore, VelocityStorage};
use demosight_domain::Flame;
use serde_json::json;

fn player() -> PlayerId {
    PlayerId::new(Some(7), Some(1))
}
fn event(tick: i32, actor: Option<PlayerId>, target: Option<PlayerId>, weapon: &str) -> DemoEvent {
    DemoEvent {
        tick: Tick(tick),
        kind: demosight_domain::EventKind::Damage,
        raw_name: "player_hurt".into(),
        actor,
        target,
        weapon: Some(weapon.into()),
        extra: json!({"hitgroup": 2}),
        ..Default::default()
    }
}
fn store(players: Vec<PlayerColumns>) -> TickStore {
    TickStore {
        first_tick: 0,
        last_tick: 200,
        tick_rate: 64.0,
        players,
        player_info: Vec::new(),
        weapon_names: Vec::new(),
        velocity_storage: VelocityStorage::DerivedFromPosition,
    }
}
fn columns(id: PlayerId, pos: [f32; 3]) -> PlayerColumns {
    PlayerColumns {
        id,
        alive: vec![true; 201],
        pos: vec![pos; 201],
        vel: vec![[0.0; 3]; 201],
        eye: vec![[0.0, 0.0]; 201],
        eye_height: vec![64.0; 201],
        duck: Vec::new(),
        punch: vec![[0.0, 0.0]; 201],
        buttons: vec![0; 201],
        flags: vec![0; 201],
        weapon: vec![u16::MAX; 201],
        hp_armor: vec![[100, 0]; 201],
        money: vec![0; 201],
        equipment_value: vec![0; 201],
        flash: vec![0.0; 201],
        fov: vec![90; 201],
        team: vec![2; 201],
        pos_valid: vec![true; 201],
    }
}
fn build<'a>(
    shots: &'a [DemoEvent],
    damages: &'a [DemoEvent],
    store: &'a TickStore,
    bvh: Option<&'a Bvh>,
) -> FireEffectsModel {
    build_fire_effects_model(&ModelInputs {
        shots,
        damages,
        blinds: &[],
        smokes: &[],
        fires: &[],
        grenades: &[],
        rounds: &[],
        tick_rate: 64.0,
        tick_store: store,
        collision: bvh,
    })
}

#[test]
fn every_damage_event_has_exactly_one_marker_same_tick_and_round() {
    let actor = player();
    let victim = PlayerId::new(Some(8), Some(2));
    let mut damages = vec![
        event(50, Some(actor.clone()), Some(victim.clone()), "ak47"),
        event(50, Some(actor.clone()), Some(victim.clone()), "ak47"),
        event(80, Some(actor.clone()), Some(victim.clone()), "ak47"),
    ];
    damages[0].round = Some(1);
    damages[1].round = Some(1);
    damages[2].round = Some(2);
    let mut shots = vec![DemoEvent {
        round: Some(1),
        kind: demosight_domain::EventKind::Shot,
        raw_name: "weapon_fire".into(),
        actor: Some(actor),
        weapon: Some("ak47".into()),
        ..Default::default()
    }];
    let s = store(vec![
        columns(player(), [0.0; 3]),
        columns(victim, [100.0, 0.0, 0.0]),
    ]);
    shots[0].tick = Tick(45);
    let model = build(&shots, &damages, &s, None);
    assert_eq!(model.hit_markers.len(), damages.len());
    assert_eq!(
        model
            .hit_markers
            .iter()
            .filter(|m| m.round == Some(1))
            .count(),
        2
    );
    assert_eq!(
        model
            .hit_markers
            .iter()
            .filter(|m| m.round == Some(2))
            .count(),
        1
    );
}

#[test]
fn damage_without_shot_still_makes_marker_and_no_duplicate_match() {
    let actor = player();
    let victim = PlayerId::new(Some(8), Some(2));
    let dmg = event(50, Some(actor), Some(victim.clone()), "ak47");
    let s = store(vec![
        columns(player(), [0.0; 3]),
        columns(victim.clone(), [100.0, 0.0, 0.0]),
    ]);
    let model = build(&[], &[dmg], &s, None);
    assert_eq!(model.hit_markers.len(), 1);
    assert!(model.hit_markers[0].matched_shot.is_none());
    assert!((model.hit_markers[0].position.z - 46.08).abs() < 0.01);
}

#[test]
fn flash_end_tick_matches_duration_and_same_tick_takes_max() {
    let victim = player();
    let mut a = event(100, None, Some(victim.clone()), "flashbang");
    a.kind = demosight_domain::EventKind::Blind;
    a.extra = json!({"duration": 1.0});
    let mut b = a.clone();
    b.extra = json!({"duration": 2.0});
    let model = FlashModel::from_blinds(&[a, b], 64.0);
    assert_eq!(model.events.len(), 2);
    assert!((model.events[0].end_tick() - 164.0).abs() < 1e-4);
    assert!((model.events[1].end_tick() - 228.0).abs() < 1e-4);
    assert!((model.alpha_at(&victim, 100.0) - 1.0).abs() < 1e-4);
    assert!((model.alpha_at(&victim, 164.0) - 0.5).abs() < 1e-4);
    assert_eq!(model.alpha_at(&PlayerId::new(Some(99), None), 100.0), 0.0);
}

#[test]
fn invalid_flash_durations_are_rejected() {
    let victim = player();
    let mut bad_nan = event(1, None, Some(victim.clone()), "flashbang");
    bad_nan.kind = demosight_domain::EventKind::Blind;
    bad_nan.extra = json!({"duration": "NotANumber"});
    let mut bad_neg = bad_nan.clone();
    bad_neg.extra = json!({"duration": -1.0});
    let model = FlashModel::from_blinds(&[bad_nan, bad_neg], 64.0);
    assert!(model.events.is_empty());
    assert_eq!(model.rejected, 2);
    assert_eq!(model.alpha_at(&victim, 10.0), 0.0);
}

#[test]
fn smoke_time_and_position_are_exact_and_fire_has_point_hook() {
    let smoke = SmokeRecord {
        start_tick: Tick(10),
        end_tick: Tick(100),
        position: WorldPoint::new(1.0, 2.0, 3.0),
        thrower: None,
        entity_id: 42,
    };
    let v = SmokeVolume::from_record(&smoke, Tick(10)).unwrap();
    assert_eq!(v.position, smoke.position);
    assert_eq!(v.start_tick, smoke.start_tick);
    assert_eq!(v.end_tick, smoke.end_tick);
    assert!(SmokeVolume::from_record(&smoke, Tick(9)).is_none());
    assert!(SmokeVolume::from_record(&smoke, Tick(101)).is_none());
    let fire = FireRecord {
        start_tick: Tick(5),
        end_tick: Tick(50),
        position: WorldPoint::new(10.0, 20.0, 0.0),
        thrower: None,
        entity_id: 3,
    };
    let mut zone = FireZone::from_record(&fire);
    assert_eq!(zone.approximation, FireApproximation::Circle);
    assert!(!zone.sample_positions().is_empty());
    zone.points = Some(vec![WorldPoint::new(1.0, 2.0, 0.0)]);
    assert_eq!(
        zone.sample_positions(),
        vec![WorldPoint::new(1.0, 2.0, 0.0)]
    );
}

#[test]
fn grenade_paths_do_not_cross_reused_lifecycles() {
    let mk = |tick, pos, serial, start, end| GrenadeSample {
        tick: Tick(tick),
        position: pos,
        grenade_type: "he".into(),
        entity_id: 1,
        entity_serial: serial,
        thrower: None,
        thrower_steam_id: None,
        thrower_side: None,
        start_tick: Tick(start),
        end_tick: Tick(end),
    };
    let samples = vec![
        mk(10, WorldPoint::new(0.0, 0.0, 0.0), 1, 10, 20),
        mk(20, WorldPoint::new(100.0, 0.0, 0.0), 1, 10, 20),
        mk(100, WorldPoint::new(500.0, 0.0, 0.0), 2, 100, 110),
        mk(110, WorldPoint::new(600.0, 0.0, 0.0), 2, 100, 110),
    ];
    let s = store(vec![]);
    let model = build_fire_effects_model(&ModelInputs {
        shots: &[],
        damages: &[],
        blinds: &[],
        smokes: &[],
        fires: &[],
        grenades: &samples,
        rounds: &[],
        tick_rate: 64.0,
        tick_store: &s,
        collision: None,
    });
    assert_eq!(model.grenade_paths.len(), 2);
    assert_eq!(
        model.grenade_paths[0].landing,
        Some(WorldPoint::new(100.0, 0.0, 0.0))
    );
    assert_eq!(
        model.grenade_paths[1].landing,
        Some(WorldPoint::new(600.0, 0.0, 0.0))
    );
}

#[test]
fn spray_bursts_split_on_gap_and_include_standard_pattern_only_known_weapons() {
    let actor = player();
    let shots = [10, 20, 45]
        .into_iter()
        .map(|t| DemoEvent {
            tick: Tick(t),
            kind: demosight_domain::EventKind::Shot,
            raw_name: "weapon_fire".into(),
            actor: Some(actor.clone()),
            weapon: Some("ak47".into()),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let s = store(vec![columns(actor, [0.0; 3])]);
    let model = build(&shots, &[], &s, None);
    assert_eq!(model.spray_bursts.len(), 2);
    assert_eq!(model.spray_bursts[0].shots.len(), 2);
    assert_eq!(model.spray_bursts[1].shots.len(), 1);
    assert!(model.spray_bursts[0].standard_pattern_name.is_some());
}

#[test]
fn raycast_unmatched_shot_is_marked_estimated_wall_hit() {
    let actor = player();
    let shot = DemoEvent {
        tick: Tick(10),
        kind: demosight_domain::EventKind::Shot,
        raw_name: "weapon_fire".into(),
        actor: Some(actor.clone()),
        weapon: Some("ak47".into()),
        extra: json!({"pitch": 0.0, "yaw": 0.0}),
        ..Default::default()
    };
    let mut scene = demosight_assets::collision::CollisionScene::default();
    scene
        .attributes
        .push(demosight_assets::collision::CollisionAttribute {
            group: "default".into(),
            interacts_as: vec![],
            solid: true,
        });
    scene.vertices = vec![[100.0, -10.0, 0.0], [100.0, 10.0, 0.0], [100.0, 0.0, 200.0]];
    scene.triangles = vec![[0, 1, 2]];
    scene.triangle_attributes = vec![0];
    let bvh = Bvh::from_scene(&scene);
    let s = store(vec![columns(actor, [0.0; 3])]);
    let model = build(&[shot], &[], &s, Some(&bvh));
    assert_eq!(model.shots.len(), 1);

    assert!(model.shots[0].wall_hit);
    assert!(model.shots[0].estimated);
    assert!(!model.shots[0].no_collision);
    assert!((model.shots[0].end.x - 100.0).abs() < 1e-3);
    assert_eq!(model.impact_marks.len(), 1);
    assert!(model.impact_marks[0].estimated);
}

#[test]
fn a_mark_lies_on_the_side_of_the_wall_that_was_hit() {
    let actor = player();
    let shot = DemoEvent {
        tick: Tick(10),
        kind: demosight_domain::EventKind::Shot,
        raw_name: "weapon_fire".into(),
        actor: Some(actor.clone()),
        weapon: Some("ak47".into()),
        extra: json!({"pitch": 0.0, "yaw": 0.0}),
        ..Default::default()
    };
    let s = store(vec![columns(actor, [0.0; 3])]);
    for triangle in [[0, 1, 2], [0, 2, 1]] {
        let mut scene = demosight_assets::collision::CollisionScene::default();
        scene
            .attributes
            .push(demosight_assets::collision::CollisionAttribute {
                group: "default".into(),
                interacts_as: vec![],
                solid: true,
            });
        scene.vertices = vec![[100.0, -10.0, 0.0], [100.0, 10.0, 0.0], [100.0, 0.0, 200.0]];
        scene.triangles = vec![triangle];
        scene.triangle_attributes = vec![0];
        let bvh = Bvh::from_scene(&scene);
        let model = build(std::slice::from_ref(&shot), &[], &s, Some(&bvh));
        assert!(model.impact_marks[0].normal[0] < -0.9);
    }
}

#[test]
fn outlines_exclude_local_dead_and_optional_allies() {
    let mut local = columns(PlayerId::new(Some(1), None), [0.0; 3]);
    local.team = vec![1; 201];
    let mut ally = columns(PlayerId::new(Some(2), None), [10.0; 3]);
    ally.team = vec![1; 201];
    let mut enemy = columns(PlayerId::new(Some(3), None), [20.0; 3]);
    enemy.team = vec![2; 201];
    let mut dead = columns(PlayerId::new(Some(4), None), [30.0; 3]);
    dead.alive = vec![false; 201];
    let s = store(vec![local, ally, enemy, dead]);
    let states = s.players_at_exact(5);
    let local_id = PlayerId::new(Some(1), None);
    assert_eq!(builds_outline_actors(&states, &local_id, false).len(), 2);
    let enemies = builds_outline_actors(&states, &local_id, true);
    assert_eq!(enemies.len(), 1);
    assert!(enemies[0].is_enemy);
}

#[test]
fn sprays_and_grenade_paths_show_only_around_their_own_time() {
    let shots: Vec<DemoEvent> = [100, 110, 120]
        .map(|tick| DemoEvent {
            tick: Tick(tick),
            ..DemoEvent::default()
        })
        .to_vec();
    let burst = SprayBurst {
        round: None,
        shooter: PlayerId::new(Some(1), None),
        weapon: "ak47".into(),
        shots: vec![0, 1, 2],
        points: vec![WorldPoint::ZERO; 3],
        standard_pattern_name: None,
    };
    let count = |tick| burst.points_at(&shots, Tick(tick), 64).len();
    assert_eq!(count(99), 0);
    assert_eq!(count(110), 2);
    assert_eq!(count(184), 3);
    assert_eq!(count(185), 0);

    let path = GrenadePath {
        entity_id: 1,
        entity_serial: 1,
        kind: "smoke".into(),
        start_tick: Tick(100),
        end_tick: Tick(200),
        samples: Vec::new(),
        landing: None,
    };
    let visible = [99, 100, 264, 265].map(|tick| path.visible_at(Tick(tick), 64));
    assert_eq!(visible, [false, true, true, false]);
}

#[test]
fn flames_flare_up_and_die_down_where_the_demo_has_them() {
    let zone = FireZone::from_record(&FireRecord {
        start_tick: Tick(100),
        end_tick: Tick(548),
        position: WorldPoint::ZERO,
        thrower: None,
        entity_id: 3,
    });
    let flame = |x, ticks| Flame {
        position: WorldPoint::new(x, 0.0, 0.0),
        ticks,
    };
    let spread = FireSpread {
        entity_id: 3,
        flames: vec![flame(0.0, 100..548), flame(50.0, 200..548)],
    };
    let spreads = [spread];
    let burning = |tick| zone.flames_at(&spreads, tick, 64.0);
    assert!(burning(99.0).is_empty());
    assert!(burning(549.0).is_empty());
    let early = burning(110.0);
    assert_eq!(early.len(), 1);
    assert!(early[0].strength > 0.0 && early[0].strength < 1.0);
    let whole: Vec<_> = burning(300.0).iter().map(|f| f.strength).collect();
    assert_eq!(whole, [1.0, 1.0]);
    assert!(burning(540.0)[0].strength < 0.3);
    // A demo that does not tell still shows where it burns.
    assert!(zone.flames_at(&[], 300.0, 64.0).len() > 10);
}
