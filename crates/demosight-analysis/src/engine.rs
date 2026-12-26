use crate::config::{AnalysisConfig, SprayReference, WeaponLimitProvider, collision_digest};
use crate::metrics::{compute_all_metrics, visibility};
use crate::model::*;
use demosight_demo::cache::CacheOptions;
use demosight_demo::tickstore::TickStore;
use demosight_domain::analysis::RoundEconomyRecord;
use demosight_domain::raycast::Bvh;
use demosight_domain::{DemoEvent, FireRecord, RoundInfo, SmokeRecord, Tick};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Borrowed inputs passed by the caller. Player state is never supplied outside
/// `tick_store`; events must be the deduplicated owners from `DemoDocument`.
pub struct AnalysisInput<'a> {
    pub tick_store: &'a TickStore,
    pub rounds: &'a [RoundInfo],
    pub shots: &'a [DemoEvent],
    pub damages: &'a [DemoEvent],
    pub kills: &'a [DemoEvent],
    pub blinds: &'a [DemoEvent],
    pub smokes: &'a [SmokeRecord],
    pub fires: &'a [FireRecord],
    pub round_economy: Option<&'a [RoundEconomyRecord]>,
    pub collision: Option<&'a Bvh>,
    pub weapon_limits: &'a dyn WeaponLimitProvider,
    pub spray_reference: Option<&'a SprayReference>,
    pub config: AnalysisConfig,
}

/// Observer hook used by the background runner for progress and cancellation.
pub trait AnalysisObserver {
    fn on_stage(&mut self, _stage: &str, _done: usize, _total: usize) {}
    /// Return true to stop as soon as possible.
    fn cancelled(&self) -> bool {
        false
    }
    /// Optional shared flag for long-running worker phases (for example parallel visibility).
    fn cancellation_flag(&self) -> Option<Arc<AtomicBool>> {
        None
    }
}

pub struct NoopObserver;
impl AnalysisObserver for NoopObserver {}

pub struct AnalysisTimings {
    pub prepare_ms: u128,
    pub visibility_ms: u128,
    pub metrics_ms: u128,
    pub rays_cast: u64,
}

pub fn compute_analysis(input: &AnalysisInput<'_>) -> std::result::Result<AnalysisResult, String> {
    let mut observer = NoopObserver;
    compute_analysis_with_observer(input, &mut observer).map(|(r, _)| r)
}

pub fn compute_analysis_with_observer(
    input: &AnalysisInput<'_>,
    observer: &mut dyn AnalysisObserver,
) -> std::result::Result<(AnalysisResult, AnalysisTimings), String> {
    let started = std::time::Instant::now();
    let store = input.tick_store;
    let parallel_threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    let use_parallel = parallel_threads >= 4 && input.collision.is_some();
    if !store.tick_rate.is_finite() || store.tick_rate <= 0.0 {
        return Err(format!("INVALID_TICK_RATE {}", store.tick_rate));
    }
    let first_tick = Tick(store.first_tick);
    let last_tick = Tick(store.last_tick);
    let player_order: Vec<_> = store.players.iter().map(|p| p.id.clone()).collect();
    let mut diagnostics = Vec::new();
    if input.collision.is_none() {
        diagnostics.push(AnalysisDiagnostic::warning(
            "NO_COLLISION_BVH",
            None,
            "no collision mesh supplied; visibility is Unknown for hostile live pairs",
            "visibility",
        ));
    }
    if input.collision.is_some_and(Bvh::is_empty) {
        diagnostics.push(AnalysisDiagnostic::warning(
            "EMPTY_COLLISION_BVH",
            None,
            "empty collision BVH supplied; visibility is Unknown for hostile live pairs",
            "visibility",
        ));
    }
    if matches!(
        store.velocity_storage,
        demosight_demo::tickstore::VelocityStorage::DerivedFromPosition
    ) {
        diagnostics.push(AnalysisDiagnostic::warning(
            "DERIVED_VELOCITY",
            None,
            "TickStore velocity is derived from positions, not raw network velocity",
            "counter_strafe",
        ));
    }
    let prepare_ms = started.elapsed().as_millis();
    let visibility_started = std::time::Instant::now();
    let visibility = visibility::compute_visibility_parallel(
        store,
        &player_order,
        input.smokes,
        input.collision,
        &input.config,
        observer,
        &mut diagnostics,
        use_parallel,
    )?;
    let visibility_ms = visibility_started.elapsed().as_millis();
    observer.on_stage("visibility", visibility.tick_count, visibility.tick_count);
    let metrics_started = std::time::Instant::now();
    let metrics = compute_all_metrics(
        store,
        &player_order,
        input.rounds,
        input.shots,
        input.damages,
        input.kills,
        input.blinds,
        input.smokes,
        input.fires,
        input.round_economy,
        input.collision,
        input.weapon_limits,
        input.spray_reference,
        &visibility,
        &input.config,
        observer,
        &mut diagnostics,
    )?;
    let metrics_ms = metrics_started.elapsed().as_millis();
    observer.on_stage("metrics", 1, 1);
    let result = AnalysisResult {
        schema_version: RESULT_SCHEMA_VERSION,
        analysis_format_version: crate::cache::ANALYSIS_FORMAT_VERSION,
        tick_rate: store.tick_rate,
        first_tick,
        last_tick,
        player_order,
        visibility,
        crosshair_placements: metrics.crosshair_placements,
        reaction_times: metrics.reaction_times,
        counter_strafes: metrics.counter_strafes,
        sprays: metrics.sprays,
        hit_groups: metrics.hit_groups,
        engagements: metrics.engagements,
        utility: metrics.utility,
        trades: metrics.trades,
        economy: metrics.economy,
        movement: metrics.movement,
        diagnostics,
        compute_count: 1,
        rays_cast: metrics.rays_cast,
    };
    Ok((
        result,
        AnalysisTimings {
            prepare_ms,
            visibility_ms,
            metrics_ms,
            rays_cast: metrics.rays_cast,
        },
    ))
}

/// Stable collision digest exported for cache callers.
pub fn input_collision_digest(input: &AnalysisInput<'_>) -> [u8; 32] {
    collision_digest(input.collision)
}

/// Optional helper to construct disabled-cache open options consistently.
pub fn disabled_cache_options() -> CacheOptions {
    CacheOptions::disabled()
}
