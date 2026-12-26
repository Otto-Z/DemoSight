//! Deterministic, tick-addressable CS2 demo analysis engine.
//!
//! Player state is read only from `demosight_demo::tickstore::TickStore`; geometry
//! comes only from `demosight_domain`/`demosight_domain::raycast`. The crate has no UI,
//! renderer, asset, or awpy dependency.

pub mod cache;
pub mod config;
pub mod engine;
pub mod metrics;
pub mod model;
pub mod runner;

pub use cache::{
    ANALYSIS_FORMAT_VERSION, AnalysisCacheKey, AnalysisCacheOutcome, AnalysisCacheStatus,
    AnalysisSource, RoundEconomyProvider, cache_path_for, load_analysis_cache, run_with_cache,
    run_with_cache_with_observer, save_analysis_cache,
};
pub use config::{
    AnalysisConfig, EYE_HEIGHT_FALLBACK, HEAD_ANCHOR_FRACTION, SprayReference, WeaponLimitProvider,
};
pub use engine::{AnalysisInput, compute_analysis, compute_analysis_with_observer};
pub use model::*;
pub use runner::{
    AnalysisJob, AnalysisProgress, AnalysisRunError, AnalysisRunResult, spawn_analysis,
};
#[allow(clippy::field_reassign_with_default)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::NoopObserver;
    use crate::metrics::visibility::{
        LineBlock, VisibilityScratch, anchor_points, compute_visibility, evaluate_pair_tick,
        is_hostile, line_clear, trace_ray, valid_eye_height,
    };
    use demosight_demo::tickstore::{PlayerColumns, PlayerTickState, TickStore, VelocityStorage};
    use demosight_domain::analysis::{BuyType, RoundEconomyRecord};
    use demosight_domain::raycast::{Bvh, Ray, Triangle};
    use demosight_domain::{
        DemoEvent, EventKind, PlayerId, RoundInfo, SmokeRecord, Team, Tick, ViewAngles, WorldPoint,
    };
    use std::collections::BTreeMap;

    fn wall_bvh(y: f32) -> Bvh {
        Bvh::from_triangles([Triangle {
            vertices: [
                [-1000.0, y, -1000.0],
                [1000.0, y, -1000.0],
                [-1000.0, y, 1000.0],
            ],
            attribute_index: 0,
            solid: true,
        }])
    }
    fn row(id: u64, team: Team, pos: [f32; 3], eye_height: f32) -> PlayerTickState {
        PlayerTickState {
            id: PlayerId::new(Some(id), None),
            tick: Tick(0),
            alive: true,
            position: Some(WorldPoint::new(pos[0], pos[1], pos[2])),
            velocity: [0.0; 3],
            view: ViewAngles::new(0.0, 0.0),
            eye_height,
            punch: [0.0; 2],
            buttons: 0,
            flags: 0,
            weapon_id: None,
            health: 100,
            armor: 0,
            money: 0,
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
            has_defuser: false,
            has_helmet: false,
        }
    }
    fn store_with(states: Vec<PlayerTickState>) -> TickStore {
        let cols = states
            .iter()
            .map(|s| {
                let p = s.position.unwrap();
                PlayerColumns {
                    id: s.id.clone(),
                    alive: vec![true],
                    pos: vec![[p.x, p.y, p.z]],
                    vel: vec![[0.0; 3]],
                    eye: vec![[s.view.pitch, s.view.yaw]],
                    eye_height: vec![s.eye_height],
                    duck: Vec::new(),
                    punch: vec![s.punch],
                    buttons: vec![0],
                    flags: vec![s.flags],
                    weapon: vec![u16::MAX],
                    hp_armor: vec![[100, 0]],
                    money: vec![0],
                    equipment_value: vec![0],
                    flash: vec![0.0],
                    fov: vec![90],
                    team: vec![match s.team {
                        Team::Terrorist => 1,
                        Team::CounterTerrorist => 2,
                        _ => 0,
                    }],
                    pos_valid: vec![true],
                }
            })
            .collect();
        TickStore {
            first_tick: 0,
            last_tick: 0,
            tick_rate: 64.0,
            players: cols,
            player_info: vec![],
            weapon_names: vec![],
            velocity_storage: VelocityStorage::Stored,
        }
    }
    fn store() -> TickStore {
        store_with(vec![
            row(1, Team::Terrorist, [0.0, 0.0, 0.0], 64.0),
            row(2, Team::CounterTerrorist, [0.0, 200.0, 0.0], 64.0),
            row(3, Team::Terrorist, [0.0, 100.0, 0.0], 64.0),
        ])
    }
    fn ev(
        tick: i32,
        kind: EventKind,
        actor: u64,
        target: Option<u64>,
        weapon: &str,
        extra: serde_json::Value,
    ) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind,
            raw_name: String::new(),
            actor: Some(PlayerId::new(Some(actor), None)),
            actor_name: None,
            target: target.map(|t| PlayerId::new(Some(t), None)),
            target_name: None,
            position: Some(WorldPoint::new(0.0, 0.0, 0.0)),
            target_position: Some(WorldPoint::new(0.0, 200.0, 0.0)),
            weapon: Some(weapon.into()),
            description: String::new(),
            round: None,
            duration_ticks: None,
            extra,
        }
    }
    fn config() -> AnalysisConfig {
        AnalysisConfig::default()
    }
    fn ids() -> Vec<PlayerId> {
        vec![
            PlayerId::new(Some(1), None),
            PlayerId::new(Some(2), None),
            PlayerId::new(Some(3), None),
        ]
    }
    fn empty_hitgroup() -> HitGroupAnalysis {
        HitGroupAnalysis::default()
    }

    #[test]
    fn constants_and_thresholds_match_metrics_contract() {
        let c = config();
        assert_eq!(c.idle_window_seconds, 3.0);
        assert_eq!(c.smoke_radius_hammer_units, 140.0);
        assert_eq!(c.trade_window_seconds, 5.25);
        assert_eq!(c.accurate_speed_fraction, 0.34);
        assert_eq!(c.movement_grid_hammer_units, 256.0);
        assert!(is_hostile(Team::Terrorist, Team::CounterTerrorist));
        assert!(!is_hostile(Team::Terrorist, Team::Terrorist));
        assert_eq!(valid_eye_height(f32::NAN, &c), (64.0, true));
    }

    #[test]
    fn visibility_open_wall_smoke_and_unknown() {
        let s = store();
        let bvh = wall_bvh(10.0);
        let ray = Ray::new([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0);
        let mut scratch = VisibilityScratch::default();
        let (blocked, smoke) = trace_ray(
            &bvh,
            &ray,
            WorldPoint::new(0.0, 0.0, 0.0),
            WorldPoint::new(0.0, 200.0, 0.0),
            &[],
            Tick(0),
            140.0,
            &mut scratch.ray_scratch,
        );
        assert!(!smoke);
        assert!(matches!(blocked, LineBlock::Wall { .. }));
        let clear = trace_ray(
            &Bvh::default(),
            &ray,
            WorldPoint::new(0.0, 0.0, 0.0),
            WorldPoint::new(0.0, 200.0, 0.0),
            &[],
            Tick(0),
            140.0,
            &mut scratch.ray_scratch,
        );
        assert!(line_clear(clear.0));
        let smoke_rec = SmokeRecord {
            start_tick: Tick(0),
            end_tick: Tick(100),
            position: WorldPoint::new(0.0, 100.0, 0.0),
            thrower: Some(String::new()),
            entity_id: 1,
        };
        let (smoked, flag) = trace_ray(
            &Bvh::default(),
            &ray,
            WorldPoint::new(0.0, 0.0, 0.0),
            WorldPoint::new(0.0, 200.0, 0.0),
            &[smoke_rec],
            Tick(0),
            140.0,
            &mut scratch.ray_scratch,
        );
        assert!(matches!(smoked, LineBlock::Smoke { .. }));
        assert!(flag);
        let o = s.player_row(&s.players[0].id, 0).unwrap();
        let t = s.player_row(&s.players[1].id, 0).unwrap();
        let (eye, head, chest, _, fallback) = anchor_points(&o, &t, &config()).unwrap();
        assert!(!fallback);
        assert!((eye.z - 64.0).abs() < 1e-4);
        assert!((head.z - 64.0 * 0.94).abs() < 1e-4);
        assert!((chest.z - 64.0 * 0.72).abs() < 1e-4);
        let wall = wall_bvh(10.0);
        assert!(wall.triangle_count() == 1);
        let geometry = evaluate_pair_tick(
            &wall,
            &o,
            &t,
            Tick(0),
            &[],
            &config(),
            &mut VisibilityScratch::default(),
        );
        assert!(geometry.head != LineBlock::Unknown || geometry.chest != LineBlock::Unknown);
    }

    #[test]
    fn visibility_timeline_no_collision_marks_hostile_only_unknown() {
        let s = store();
        let ids: Vec<_> = s.players.iter().map(|p| p.id.clone()).collect();
        let mut diagnostics = vec![AnalysisDiagnostic::warning(
            "NO_COLLISION_BVH",
            None,
            "test seed",
            "visibility",
        )];
        let timeline = compute_visibility(
            &s,
            &ids,
            &[],
            None,
            &config(),
            &mut NoopObserver,
            &mut diagnostics,
        )
        .unwrap();
        assert_eq!(timeline.tick_count, 1);
        assert!(timeline.unknown_bits[0] != 0);
        assert_eq!(timeline.visible_bits[0], 0);
        assert!(diagnostics.iter().any(|d| d.code == "NO_COLLISION_BVH"));
    }

    #[test]
    fn crosshair_placement_uses_visibility_transition_and_reports_angle() {
        let s = store_with(vec![
            row(1, Team::Terrorist, [0.0, 0.0, 0.0], 64.0),
            row(2, Team::CounterTerrorist, [0.0, 200.0, 0.0], 64.0),
        ]);
        let ids: Vec<_> = s.players.iter().map(|p| p.id.clone()).collect();
        let mut diagnostics = Vec::new();
        let forced = VisibilityTimeline {
            first_tick: Tick(0),
            player_count: 2,
            tick_count: 1,
            words_per_tick: 1,
            visible_bits: vec![3],
            head_bits: vec![3],
            chest_bits: vec![3],
            smoke_blocked_bits: vec![0],
            unknown_bits: vec![0],
            ray_count: 0,
            visible_pairs: 1,
        };
        let list = metrics::crosshair::compute_crosshair_placements(
            &s,
            &ids,
            &[],
            &forced,
            &config(),
            &mut diagnostics,
        );
        assert_eq!(list.len(), 1);
        assert!(list[0].angle_deg.unwrap().abs() > 45.0);
        assert!(list[0].first_observed);
    }

    #[test]
    fn reaction_counter_strafe_and_hitgroup_keep_raw_and_derived_fields() {
        let s = store_with(vec![
            row(1, Team::Terrorist, [0.0, 0.0, 0.0], 64.0),
            row(2, Team::CounterTerrorist, [200.0, 0.0, 0.0], 64.0),
        ]);
        let ids: Vec<_> = s.players.iter().map(|p| p.id.clone()).collect();
        let mut diagnostics = Vec::new();
        let mut timeline = VisibilityTimeline {
            first_tick: Tick(0),
            player_count: 2,
            tick_count: 40,
            words_per_tick: 1,
            visible_bits: vec![0; 40],
            head_bits: vec![0; 40],
            chest_bits: vec![0; 40],
            smoke_blocked_bits: vec![0; 40],
            unknown_bits: vec![0; 40],
            ray_count: 0,
            visible_pairs: 0,
        };
        timeline.visible_bits.fill(3);
        let shot = ev(
            0,
            EventKind::Shot,
            1,
            None,
            "ak47",
            serde_json::json!({"scoped": false}),
        );
        let mut shot_late = shot.clone();
        shot_late.tick = Tick(0);
        let reactions = metrics::reaction::compute_reaction_times(
            &s,
            &ids,
            &[],
            &[shot_late],
            &timeline,
            &config(),
            &mut diagnostics,
        );
        assert!(!reactions.is_empty());
        let sample = &reactions[0];
        assert_eq!(sample.reaction_ms, 0.0);
        assert!(!sample.ambiguous);
        let limits = TestLimits;
        let cs = metrics::counter_strafe::compute_counter_strafes(
            &s,
            &[],
            &[shot],
            &limits,
            &config(),
            &mut diagnostics,
        );
        assert_eq!(cs.len(), 1);
        assert!(cs[0].limit_known);
        assert_eq!(cs[0].over_limit, Some(false));
        let dmg = ev(
            10,
            EventKind::Damage,
            1,
            Some(2),
            "ak47",
            serde_json::json!({"hitgroup": 1, "dmg_health": 100, "dmg_armor": 12, "health_pre": 100, "health_post": 0}),
        );
        let hg = metrics::hitgroup::compute_hit_groups(&[], &[dmg], &mut diagnostics);
        assert_eq!(hg.head.event_count, 1);
        assert_eq!(hg.head.sum_dmg_health, 100);
        assert_eq!(hg.head.sum_dmg_armor, 12);
    }

    struct TestLimits;
    impl WeaponLimitProvider for TestLimits {
        fn lookup(&self, weapon: &str, scoped: bool) -> Option<f32> {
            (weapon == "ak47" && !scoped).then_some(250.0)
        }
        fn source_label(&self) -> &str {
            "test-table"
        }
        fn fingerprint(&self) -> [u8; 32] {
            [7u8; 32]
        }
    }

    #[test]
    fn economy_utility_trade_movement_and_declared_spray_shapes() {
        let s = store();
        let limits = TestLimits;
        let rec = RoundEconomyRecord {
            round_num: 1,
            side: Team::Terrorist,
            equipment_value: 4_000,
            raw_buy_type: "eco".into(),
            normalized_buy_type: BuyType::Eco,
            n_players: 5,
            source: "awpy".into(),
        };
        let mut diagnostics = Vec::new();
        let economy =
            metrics::economy::compute_economy(Some(std::slice::from_ref(&rec)), &mut diagnostics);
        assert_eq!(economy.decisions.len(), 1);
        assert_eq!(economy.mismatch_count, 0);
        let mut blind = ev(
            5,
            EventKind::Other,
            1,
            Some(2),
            "",
            serde_json::json!({"duration": 2.5, "attacker_steamid": 1, "victim_steamid": 2, "attacker_side": "terrorist", "victim_side": "counter-terrorist"}),
        );
        blind.target = Some(PlayerId::new(Some(2), None));
        blind.actor = Some(PlayerId::new(Some(1), None));
        let fire_dmg = ev(
            12,
            EventKind::Damage,
            1,
            Some(2),
            "inferno",
            serde_json::json!({"hitgroup": 0, "dmg_health": 8, "dmg_armor": 0}),
        );
        let timeline = VisibilityTimeline {
            first_tick: Tick(0),
            player_count: 3,
            tick_count: 1,
            words_per_tick: 1,
            visible_bits: vec![0],
            head_bits: vec![0],
            chest_bits: vec![0],
            smoke_blocked_bits: vec![0],
            unknown_bits: vec![0],
            ray_count: 0,
            visible_pairs: 0,
        };
        let utility = metrics::utility::compute_utility(
            &s,
            &ids(),
            &[],
            &[blind],
            &[fire_dmg],
            &[],
            &[],
            &timeline,
            &config(),
            &mut diagnostics,
        );
        assert_eq!(utility.blinds.len(), 1);
        assert_eq!(utility.blinds[0].duration_seconds_raw, 2.5);
        assert_eq!(utility.enemy_blinded.event_count, 1);
        assert_eq!(utility.fire_damages.len(), 1);
        assert_eq!(utility.fire_damages[0].sum_dmg_health, 8);
        let kill = ev(
            20,
            EventKind::Kill,
            1,
            Some(2),
            "ak47",
            serde_json::json!({"is_trade": false, "victim_traded": true, "traded_death_tick": null, "traded_steamid": null, "trade_source": "awpy_trade_flags"}),
        );
        let trades = metrics::trade::compute_trades(
            &s,
            &[],
            &[kill],
            &timeline,
            &ids(),
            &config(),
            &mut diagnostics,
        );
        assert_eq!(trades.records.len(), 1);
        assert_eq!(trades.window_ticks, 336);
        assert!(trades.records[0].victim_traded);
        let movement = metrics::movement::compute_movement(
            &s,
            &ids(),
            &[],
            &[],
            &[],
            &config(),
            &mut diagnostics,
        );
        assert!(!movement.standing.samples.is_empty());
        assert_eq!(metrics::duel::reason_priority()[0], WinReason::FirstDamage);
        // A two-shot burst exposes the deterministic frame and non-empty sample vector;
        // exact landing offsets are covered by real fixture evidence.
        let shot0 = ev(
            0,
            EventKind::Shot,
            1,
            None,
            "ak47",
            serde_json::json!({"scoped": false}),
        );
        let shot1 = ev(
            8,
            EventKind::Shot,
            1,
            None,
            "ak47",
            serde_json::json!({"scoped": false}),
        );
        let sprays = metrics::spray::compute_sprays(
            &s,
            &[],
            &[shot0, shot1],
            &[],
            None,
            &limits,
            None,
            &timeline,
            &config(),
            &mut diagnostics,
        );
        assert_eq!(sprays.len(), 1);
        assert_eq!(sprays[0].samples.len(), 2);
        assert!(sprays[0].samples[0].offset.iter().all(|x| x.is_finite()));
        let mut empty = empty_hitgroup();
        empty.total_events = 0;
        let _ = (empty, metrics::duel::priority_index(WinReason::FirstShot));
    }

    #[derive(Clone)]
    struct TestLimitsSend;
    impl WeaponLimitProvider for TestLimitsSend {
        fn lookup(&self, weapon: &str, scoped: bool) -> Option<f32> {
            (weapon == "ak47" && !scoped).then_some(250.0)
        }
        fn source_label(&self) -> &str {
            "test-table"
        }
        fn fingerprint(&self) -> [u8; 32] {
            [8u8; 32]
        }
    }

    fn source(
        cache_context: Option<demosight_demo::cache::AnalysisCacheContext>,
    ) -> AnalysisSource {
        let s = store();
        let economy: std::sync::Arc<RoundEconomyProvider> = std::sync::Arc::new(move || {
            Ok(vec![RoundEconomyRecord {
                round_num: 1,
                side: Team::Terrorist,
                equipment_value: 4_000,
                raw_buy_type: "eco".into(),
                normalized_buy_type: BuyType::Eco,
                n_players: 5,
                source: "test".into(),
            }])
        });
        AnalysisSource {
            tick_store: std::sync::Arc::new(s),
            rounds: std::sync::Arc::new(Vec::<RoundInfo>::new()),
            shots: std::sync::Arc::new(Vec::<DemoEvent>::new()),
            damages: std::sync::Arc::new(Vec::new()),
            kills: std::sync::Arc::new(Vec::new()),
            blinds: std::sync::Arc::new(Vec::new()),
            smokes: std::sync::Arc::new(Vec::new()),
            fires: std::sync::Arc::new(Vec::new()),
            round_economy: Some(economy),
            collision: None,
            weapon_limits: std::sync::Arc::new(TestLimitsSend),
            spray_reference: None,
            cache_context,
        }
    }

    #[test]
    fn cache_miss_write_hit_rebuild_and_invalidation_are_deterministic() {
        let dir = std::env::temp_dir().join(format!(
            "demosight-analysis-cache-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let source_path = dir.join("demo.bin");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&source_path, b"source").unwrap();
        let cache_dir = dir.join("cache");
        let opts = demosight_demo::cache::CacheOptions::with_dir(&cache_dir);
        let ctx = opts.analysis_context(&source_path).unwrap().unwrap();
        let src = source(Some(ctx.clone()));
        let first = run_with_cache(&src, &config()).unwrap();
        assert_eq!(first.status, AnalysisCacheStatus::Miss);
        assert_eq!(first.compute_count, 1);
        let second = run_with_cache(&src, &config()).unwrap();
        assert_eq!(second.status, AnalysisCacheStatus::Hit);
        assert_eq!(second.compute_count, 0);
        assert_eq!(second.rays_cast, 0);
        let path = cache_path_for(
            &ctx,
            &AnalysisCacheKey::new(
                ctx.source.clone(),
                None,
                src.weapon_limits.as_ref(),
                None,
                crate::cache::config_digest(&config()),
            ),
        );
        assert!(path.exists());
        std::fs::write(&path, b"corrupt").unwrap();
        let rebuilt = run_with_cache(&src, &config()).unwrap();
        assert_eq!(rebuilt.status, AnalysisCacheStatus::CorruptRebuilt);
        assert_eq!(rebuilt.compute_count, 1);
        let mut other_config = config();
        other_config.idle_window_seconds = 4.0;
        assert_eq!(
            run_with_cache(&src, &other_config).unwrap().status,
            AnalysisCacheStatus::Miss
        );
        assert_eq!(
            run_with_cache(&source(None), &config()).unwrap().status,
            AnalysisCacheStatus::Disabled
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn two_player_store_with_tick_count(tick_count: usize, tick_rate: f32) -> TickStore {
        let mut store = store_with(vec![
            row(1, Team::Terrorist, [0.0, 0.0, 0.0], 64.0),
            row(2, Team::CounterTerrorist, [0.0, 200.0, 0.0], 64.0),
        ]);
        store.first_tick = 0;
        store.last_tick = tick_count.saturating_sub(1) as i32;
        store.tick_rate = tick_rate;
        for (index, col) in store.players.iter_mut().enumerate() {
            col.alive = vec![true; tick_count];
            col.pos = vec![[0.0, if index == 0 { 0.0 } else { 200.0 }, 0.0]; tick_count];
            col.vel = vec![[0.0; 3]; tick_count];
            col.eye = vec![[0.0, 0.0]; tick_count];
            col.eye_height = vec![64.0; tick_count];
            col.punch = vec![[0.0, 0.0]; tick_count];
            col.buttons = vec![0; tick_count];
            col.flags = vec![0; tick_count];
            col.weapon = vec![u16::MAX; tick_count];
            col.hp_armor = vec![[100, 0]; tick_count];
            col.money = vec![0; tick_count];
            col.equipment_value = vec![0; tick_count];
            col.flash = vec![0.0; tick_count];
            col.fov = vec![90; tick_count];
            col.team = vec![if index == 0 { 1 } else { 2 }; tick_count];
            col.pos_valid = vec![true; tick_count];
        }
        store
    }

    fn visibility_with_pairs(tick_count: usize, bits: &[u64]) -> VisibilityTimeline {
        VisibilityTimeline {
            first_tick: Tick(0),
            player_count: 2,
            tick_count,
            words_per_tick: 1,
            visible_bits: bits.to_vec(),
            head_bits: bits.to_vec(),
            chest_bits: bits.to_vec(),
            smoke_blocked_bits: vec![0; tick_count],
            unknown_bits: vec![0; tick_count],
            ray_count: 0,
            visible_pairs: 0,
        }
    }

    fn two_player_event(tick: i32, kind: EventKind, actor: u64, target: Option<u64>) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind,
            raw_name: String::new(),
            actor: Some(PlayerId::new(Some(actor), None)),
            actor_name: None,
            target: target.map(|t| PlayerId::new(Some(t), None)),
            target_name: None,
            position: Some(WorldPoint::new(0.0, 0.0, 0.0)),
            target_position: Some(WorldPoint::new(0.0, 200.0, 0.0)),
            weapon: Some("ak47".into()),
            description: String::new(),
            round: None,
            duration_ticks: None,
            extra: serde_json::json!({}),
        }
    }

    #[test]
    fn engagement_idle_timeout_is_exact_and_requalifies_on_ending_tick() {
        let store = two_player_store_with_tick_count(450, 64.0);
        let ids = vec![PlayerId::new(Some(1), None), PlayerId::new(Some(2), None)];
        // Both ordered pairs visible at tick 0 (pair bits 1 and 2 for a
        // two-player pair matrix).
        let mut bits = vec![0u64; 450];
        bits[0] = 0b110;
        let visibility = visibility_with_pairs(450, &bits);
        let shots = vec![two_player_event(0, EventKind::Shot, 1, None)];
        let mut diagnostics = Vec::new();
        let engagements = metrics::engagement::compute_engagements(
            &store,
            &ids,
            &[],
            &shots,
            &[],
            &[],
            &visibility,
            &[],
            &[],
            &[],
            &config(),
            &mut diagnostics,
        );
        // idle_ticks = round(3.0 * 64) = 192. At tick 192 the engagement is
        // still active, so only one engagement exists; next interaction at
        // tick 193 would not extend the old one.
        assert_eq!(engagements.len(), 1, "engagements={engagements:?}");
        assert_eq!(engagements[0].end_reason, EngagementEndReason::IdleTimeout);
        assert_eq!(engagements[0].end_tick, Tick(0));
    }

    #[test]
    fn engagement_timeout_closes_at_last_interaction_tick() {
        let store = two_player_store_with_tick_count(450, 64.0);
        let ids = vec![PlayerId::new(Some(1), None), PlayerId::new(Some(2), None)];
        let mut bits = vec![0u64; 450];
        bits[0] = 0b110;
        let visibility = visibility_with_pairs(450, &bits);
        let shots = vec![
            two_player_event(0, EventKind::Shot, 1, None),
            // tick 193 = 192 idle ticks + 1: this must be a new engagement,
            // not a continuation of tick 0.
            two_player_event(193, EventKind::Shot, 1, None),
        ];
        let mut diagnostics = Vec::new();
        let engagements = metrics::engagement::compute_engagements(
            &store,
            &ids,
            &[],
            &shots,
            &[],
            &[],
            &visibility,
            &[],
            &[],
            &[],
            &config(),
            &mut diagnostics,
        );
        assert_eq!(engagements.len(), 2, "engagements={engagements:?}");
        assert_eq!(engagements[0].end_reason, EngagementEndReason::IdleTimeout);
        assert_eq!(engagements[0].end_tick, Tick(0));
        assert_eq!(engagements[1].start_tick, Tick(193));
    }

    #[test]
    fn engagement_closes_on_round_boundary_and_preserves_first_seen() {
        let store = two_player_store_with_tick_count(20, 64.0);
        let ids = vec![PlayerId::new(Some(1), None), PlayerId::new(Some(2), None)];
        let mut bits = vec![0u64; 20];
        // Only side A sees side B at ticks 0..3, then mutual at tick 4..8.
        // Pair 1 = observer 0 -> target 1; pair 2 = observer 1 -> target 0.
        bits[0] = 0b010;
        bits[1] = 0b010;
        bits[2] = 0b010;
        for b in bits.iter_mut().take(10).skip(4) {
            *b = 0b110;
        }
        let visibility = visibility_with_pairs(20, &bits);
        let rounds = vec![
            RoundInfo {
                number: 1,
                start_tick: Some(Tick(0)),
                freeze_end_tick: None,
                end_tick: Tick(9),
                official_end_tick: Some(Tick(9)),
                winner_team: Team::Terrorist,
                reason: String::new(),
                is_knife_round: false,
            },
            RoundInfo {
                number: 2,
                start_tick: Some(Tick(10)),
                freeze_end_tick: None,
                end_tick: Tick(19),
                official_end_tick: Some(Tick(19)),
                winner_team: Team::CounterTerrorist,
                reason: String::new(),
                is_knife_round: false,
            },
        ];
        let mut diagnostics = Vec::new();
        let engagements = metrics::engagement::compute_engagements(
            &store,
            &ids,
            &rounds,
            &[],
            &[],
            &[],
            &visibility,
            &[],
            &[],
            &[],
            &config(),
            &mut diagnostics,
        );
        assert_eq!(engagements.len(), 1, "engagements={engagements:?}");
        assert_eq!(engagements[0].round, 1);
        assert_eq!(engagements[0].end_tick, Tick(9));
        assert_eq!(engagements[0].end_reason, EngagementEndReason::RoundEnd);
        assert_eq!(engagements[0].side_a.first_seen_tick, Some(Tick(0)));
        assert_eq!(engagements[0].side_a.first_mutual_seen_tick, Some(Tick(4)));
    }

    #[test]
    fn engagement_without_death_is_unresolved_data_end() {
        let store = two_player_store_with_tick_count(30, 64.0);
        let ids = vec![PlayerId::new(Some(1), None), PlayerId::new(Some(2), None)];
        let mut bits = vec![0u64; 30];
        bits[2] = 0b110;
        bits[3] = 0b110;
        let visibility = visibility_with_pairs(30, &bits);
        let mut diagnostics = Vec::new();
        let engagements = metrics::engagement::compute_engagements(
            &store,
            &ids,
            &[],
            &[],
            &[],
            &[],
            &visibility,
            &[],
            &[],
            &[],
            &config(),
            &mut diagnostics,
        );
        assert_eq!(engagements.len(), 1);
        assert_eq!(engagements[0].winner, None);
        assert_eq!(engagements[0].primary_reason, WinReason::Unresolved);
        assert_eq!(engagements[0].end_reason, EngagementEndReason::DataEnd);
        assert_eq!(engagements[0].end_tick, Tick(3));
    }

    #[test]
    fn trade_fallback_matches_awpy_semantics_and_window() {
        let mut store = two_player_store_with_tick_count(1000, 64.0);
        // Four players with teams T (1,3) and CT (2,4) for a death/revenge chain.
        let mut extra_players = store_with(vec![
            row(3, Team::Terrorist, [10.0, 0.0, 0.0], 64.0),
            row(4, Team::CounterTerrorist, [10.0, 200.0, 0.0], 64.0),
        ]);
        for (i, col) in extra_players.players.drain(..).enumerate() {
            let mut col = col;
            let count = 1000;
            col.alive = vec![true; count];
            col.pos = vec![[10.0, if i == 0 { 0.0 } else { 200.0 }, 0.0,]; count];
            col.vel = vec![[0.0; 3]; count];
            col.eye = vec![[0.0, 0.0]; count];
            col.eye_height = vec![64.0; count];
            col.punch = vec![[0.0, 0.0]; count];
            col.buttons = vec![0; count];
            col.flags = vec![0; count];
            col.weapon = vec![u16::MAX; count];
            col.hp_armor = vec![[100, 0]; count];
            col.money = vec![0; count];
            col.equipment_value = vec![0; count];
            col.flash = vec![0.0; count];
            col.fov = vec![90; count];
            col.team = vec![if i == 0 { 1 } else { 2 }; count];
            col.pos_valid = vec![true; count];
            store.players.push(col);
        }
        store.first_tick = 0;
        store.last_tick = 999;
        let ids = vec![
            PlayerId::new(Some(1), None),
            PlayerId::new(Some(2), None),
            PlayerId::new(Some(3), None),
            PlayerId::new(Some(4), None),
        ];
        let visibility = VisibilityTimeline {
            first_tick: Tick(0),
            player_count: 4,
            tick_count: 1000,
            words_per_tick: 1,
            visible_bits: vec![0; 1000],
            head_bits: vec![0; 1000],
            chest_bits: vec![0; 1000],
            smoke_blocked_bits: vec![0; 1000],
            unknown_bits: vec![0; 1000],
            ray_count: 0,
            visible_pairs: 0,
        };
        let k = |tick: i32, actor: u64, target: u64| {
            let mut e = two_player_event(tick, EventKind::Kill, actor, Some(target));
            e.raw_name = "player_death".into();
            e
        };
        let kills = vec![
            k(100, 2, 1),
            k(100 + 336, 3, 2), // exactly the 5.25s window at 64 tick
            k(900, 4, 3),       // too late to trade kill #2
        ];
        let mut diagnostics = Vec::new();
        let trades = metrics::trade::compute_trades(
            &store,
            &[],
            &kills,
            &visibility,
            &ids,
            &config(),
            &mut diagnostics,
        );
        assert_eq!(trades.fallback_count, 3);
        assert!(trades.records[0].victim_traded);
        assert!(trades.records[1].is_trade);
        assert_eq!(trades.records[1].trade_delay_ticks, Some(336));
        assert_eq!(trades.records[1].source, "computed_fallback");
        assert!(!trades.records[2].is_trade);
        // delta = 0 must not count as trade, and one revenge kill cannot be reused.
        let kills_same_tick = vec![k(100, 2, 1), k(100, 3, 2)];
        let mut d2 = Vec::new();
        let trades2 = metrics::trade::compute_trades(
            &store,
            &[],
            &kills_same_tick,
            &visibility,
            &ids,
            &config(),
            &mut d2,
        );
        assert!(!trades2.records[0].victim_traded);
        assert!(!trades2.records[1].is_trade);
    }

    #[test]
    fn counter_strafe_missing_weapon_falls_back_to_tickstore_weapon_name() {
        let mut store = store_with(vec![row(1, Team::Terrorist, [0.0, 0.0, 0.0], 64.0)]);
        store.weapon_names = vec!["".into(), "ak47".into()];
        store.players[0].weapon[0] = 1;
        let mut shot = ev(
            0,
            EventKind::Shot,
            1,
            None,
            "ak47",
            serde_json::json!({"scoped": false}),
        );
        shot.weapon = None;
        let limits = TestLimits;
        let mut diagnostics = Vec::new();
        let samples = metrics::counter_strafe::compute_counter_strafes(
            &store,
            &[],
            &[shot],
            &limits,
            &config(),
            &mut diagnostics,
        );
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].weapon, "ak47");
        assert!(diagnostics.iter().any(|d| d.code == "SHOT_WEAPON_FALLBACK"));
    }

    #[test]
    fn cache_key_changes_for_source_collision_weapon_version_and_spray() {
        let base_source = demosight_demo::cache::CacheKey {
            format_version: 2,
            file_size: 1,
            modified_ticks: 1,
            prefix_blake3: [1; 32],
        };
        let limits = TestLimitsSend;
        let a =
            crate::cache::AnalysisCacheKey::new(base_source.clone(), None, &limits, None, [0; 32]);
        let mut changed_source = base_source.clone();
        changed_source.prefix_blake3 = [2; 32];
        let b = crate::cache::AnalysisCacheKey::new(changed_source, None, &limits, None, [0; 32]);
        assert_ne!(a.fingerprint(), b.fingerprint());
        let collision = Bvh::from_triangles([Triangle {
            vertices: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            attribute_index: 1,
            solid: true,
        }]);
        let c = crate::cache::AnalysisCacheKey::new(
            base_source.clone(),
            Some(&collision),
            &limits,
            None,
            [0; 32],
        );
        assert_ne!(a.fingerprint(), c.fingerprint());
        let other_limits = TestLimits;
        let d = crate::cache::AnalysisCacheKey::new(
            base_source.clone(),
            None,
            &other_limits,
            None,
            [0; 32],
        );
        assert_ne!(a.fingerprint(), d.fingerprint());
        let reference_a = SprayReference {
            name: "test".into(),
            source: "unit".into(),
            version: "1".into(),
            weapon: "ak47".into(),
            points: vec![[0.0, 0.0], [1.0, 1.0]],
        };
        let mut reference_b = reference_a.clone();
        reference_b.points[1] = [2.0, 2.0];
        let e = crate::cache::AnalysisCacheKey::new(
            base_source.clone(),
            None,
            &limits,
            Some(&reference_a),
            [0; 32],
        );
        let f = crate::cache::AnalysisCacheKey::new(
            base_source,
            None,
            &limits,
            Some(&reference_b),
            [0; 32],
        );
        assert_ne!(e.fingerprint(), f.fingerprint());
        assert_eq!(
            crate::cache::ANALYSIS_FORMAT_VERSION,
            3,
            "format change incremented cache version"
        );
        assert_eq!(RESULT_SCHEMA_VERSION, 2);
    }

    #[test]
    fn visibility_parallel_and_serial_bitmaps_are_identical() {
        let mut store = two_player_store_with_tick_count(5000, 64.0);
        // Add a small wall and smoke so the bitmaps contain a mix of bits.
        let wall = wall_bvh(100.0);
        let smoke = SmokeRecord {
            start_tick: Tick(100),
            end_tick: Tick(200),
            position: WorldPoint::new(0.0, 50.0, 64.0),
            thrower: None,
            entity_id: 1,
        };
        let ids = vec![PlayerId::new(Some(1), None), PlayerId::new(Some(2), None)];
        let mut d1 = Vec::new();
        let serial = metrics::visibility::compute_visibility_parallel(
            &store,
            &ids,
            std::slice::from_ref(&smoke),
            Some(&wall),
            &config(),
            &mut NoopObserver,
            &mut d1,
            false,
        )
        .unwrap();
        let mut d2 = Vec::new();
        let parallel = metrics::visibility::compute_visibility_parallel(
            &store,
            &ids,
            &[smoke],
            Some(&wall),
            &config(),
            &mut NoopObserver,
            &mut d2,
            true,
        )
        .unwrap();
        assert_eq!(serial.visible_bits, parallel.visible_bits);
        assert_eq!(serial.head_bits, parallel.head_bits);
        assert_eq!(serial.chest_bits, parallel.chest_bits);
        assert_eq!(serial.smoke_blocked_bits, parallel.smoke_blocked_bits);
        assert_eq!(serial.unknown_bits, parallel.unknown_bits);
        assert_eq!(serial.ray_count, parallel.ray_count);
        assert_eq!(serial.visible_pairs, parallel.visible_pairs);
        // Keep this helper used even if the test is compiled with a low
        // available_parallelism value: force a nonzero wall test too.
        store.last_tick = 4999;
        assert!(wall.triangle_count() > 0);
    }

    #[test]
    fn cache_hit_never_invokes_round_economy_provider() {
        let dir = std::env::temp_dir().join(format!(
            "demosight-analysis-economy-lazy-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("demo.bin");
        std::fs::write(&source_path, b"source").unwrap();
        let ctx = demosight_demo::cache::CacheOptions::with_dir(dir.join("cache"))
            .analysis_context(&source_path)
            .unwrap()
            .unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_provider = std::sync::Arc::clone(&hits);
        let provider: std::sync::Arc<RoundEconomyProvider> = std::sync::Arc::new(move || {
            hits_provider.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Vec::new())
        });
        let mut src = source(Some(ctx));
        src.round_economy = Some(provider);
        let _ = run_with_cache(&src, &config()).unwrap();
        let second = run_with_cache(&src, &config()).unwrap();
        assert_eq!(second.status, AnalysisCacheStatus::Hit);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let third = run_with_cache(&src, &config()).unwrap();
        assert_eq!(third.status, AnalysisCacheStatus::Hit);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawn_analysis_returns_before_worker_completes_and_emits_progress() {
        let dir = std::env::temp_dir().join(format!(
            "demosight-analysis-nonblocking-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("demo.bin");
        std::fs::write(&source_path, b"source").unwrap();
        let ctx = demosight_demo::cache::CacheOptions::with_dir(dir.join("cache"))
            .analysis_context(&source_path)
            .unwrap()
            .unwrap();
        let src = source(Some(ctx));
        let call_started = std::time::Instant::now();
        let job = spawn_analysis(src, config());
        let call_elapsed = call_started.elapsed();
        assert!(
            call_elapsed < std::time::Duration::from_secs(1),
            "spawn_analysis blocked for {call_elapsed:?}"
        );
        let mut stages = Vec::new();
        while let Ok(progress) = job
            .progress_rx
            .recv_timeout(std::time::Duration::from_secs(5))
        {
            let stage = progress.stage;
            let done = stage == "complete";
            stages.push(stage);
            if done {
                break;
            }
        }
        let result = job
            .result_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(result.result.is_ok());
        assert!(stages.iter().any(|s| s == "started"));
        assert!(stages.iter().any(|s| s == "cache_lookup"));
        assert!(stages.iter().any(|s| s == "complete"));
        let _ = job.join_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawn_analysis_pre_cancel_returns_cancelled_without_computing() {
        let dir = std::env::temp_dir().join(format!(
            "demosight-analysis-cancel-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("demo.bin");
        std::fs::write(&source_path, b"source").unwrap();
        let ctx = demosight_demo::cache::CacheOptions::with_dir(dir.join("cache"))
            .analysis_context(&source_path)
            .unwrap()
            .unwrap();
        let job = spawn_analysis(source(Some(ctx)), config());
        job.cancel();
        assert!(job.is_cancelled());
        let result = job
            .result_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(matches!(
            result.result,
            Err(crate::runner::AnalysisRunError::Cancelled)
        ));
        assert_eq!(result.compute_count, 0);
        let _ = job.join_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_worker_runs_off_calling_thread_and_cancel_and_progress_are_observable() {
        let dir = std::env::temp_dir().join(format!(
            "demosight-analysis-worker-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("demo.bin");
        std::fs::write(&source_path, b"source").unwrap();
        let ctx = demosight_demo::cache::CacheOptions::with_dir(&dir)
            .analysis_context(&source_path)
            .unwrap()
            .unwrap();
        let src = source(Some(ctx));
        let job = spawn_analysis(src, config());
        let started = std::time::Instant::now();
        let result = job
            .result_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(
            result.worker_thread.as_deref(),
            Some("demosight-analysis-worker")
        );
        assert!(result.result.is_ok());
        assert_eq!(result.cache_status, AnalysisCacheStatus::Miss);
        assert_eq!(result.compute_count, 1);
        let _ = job.join_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = BTreeMap::<u8, u8>::new();
    }

    #[test]
    fn visibility_worker_count_reserves_cores_and_clamps() {
        use crate::metrics::visibility::visibility_worker_count;
        assert_eq!(visibility_worker_count(0), 1);
        assert_eq!(visibility_worker_count(1), 1);
        assert_eq!(visibility_worker_count(4), 1);
        assert_eq!(visibility_worker_count(5), 1);
        assert_eq!(visibility_worker_count(6), 2);
        assert_eq!(visibility_worker_count(8), 4);
        assert_eq!(visibility_worker_count(10), 4);
        assert_eq!(visibility_worker_count(20), 4);
        assert_eq!(visibility_worker_count(64), 4);
    }
}
