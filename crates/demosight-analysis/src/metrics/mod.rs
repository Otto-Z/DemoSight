pub mod counter_strafe;
pub mod crosshair;
pub mod duel;
pub mod economy;
pub mod engagement;
pub mod hitgroup;
pub mod movement;
pub mod reaction;
pub mod spray;
pub mod trade;
pub mod utility;
pub mod visibility;

use crate::config::{AnalysisConfig, SprayReference, WeaponLimitProvider};
use crate::engine::AnalysisObserver;
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::analysis::RoundEconomyRecord;
use demosight_domain::raycast::Bvh;
use demosight_domain::{DemoEvent, FireRecord, PlayerId, RoundInfo, SmokeRecord};

#[derive(Default)]
pub struct MetricOutputs {
    pub crosshair_placements: Vec<CrosshairPlacement>,
    pub reaction_times: Vec<ReactionTime>,
    pub counter_strafes: Vec<CounterStrafeSample>,
    pub sprays: Vec<SprayAnalysis>,
    pub hit_groups: HitGroupAnalysis,
    pub engagements: Vec<EngagementAnalysis>,
    pub utility: UtilityAnalysis,
    pub trades: TradeAnalysis,
    pub economy: EconomyAnalysis,
    pub movement: MovementAnalysis,
    pub rays_cast: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn compute_all_metrics(
    store: &TickStore,
    player_order: &[PlayerId],
    rounds: &[RoundInfo],
    shots: &[DemoEvent],
    damages: &[DemoEvent],
    kills: &[DemoEvent],
    blinds: &[DemoEvent],
    smokes: &[SmokeRecord],
    fires: &[FireRecord],
    round_economy: Option<&[RoundEconomyRecord]>,
    collision: Option<&Bvh>,
    weapon_limits: &dyn WeaponLimitProvider,
    spray_reference: Option<&SprayReference>,
    visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
    observer: &mut dyn AnalysisObserver,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Result<MetricOutputs, String> {
    if observer.cancelled() {
        return Err("CANCELLED".into());
    }
    // Placement, reaction and duels are about what a player saw, not only a clear line.
    let seen = visibility::seen_timeline(store, player_order, visibility, config);
    let crosshair_placements = crosshair::compute_crosshair_placements(
        store,
        player_order,
        rounds,
        &seen,
        config,
        diagnostics,
    );
    observer.on_stage("metric:crosshair", 1, 1);
    let reaction_times = reaction::compute_reaction_times(
        store,
        player_order,
        rounds,
        shots,
        &seen,
        config,
        diagnostics,
    );
    observer.on_stage("metric:reaction", 1, 1);
    let counter_strafes = counter_strafe::compute_counter_strafes(
        store,
        rounds,
        shots,
        weapon_limits,
        config,
        diagnostics,
    );
    observer.on_stage("metric:counter_strafe", 1, 1);
    let sprays = spray::compute_sprays(
        store,
        rounds,
        shots,
        damages,
        collision,
        weapon_limits,
        spray_reference,
        visibility,
        config,
        diagnostics,
    );
    observer.on_stage("metric:spray", 1, 1);
    let hit_groups = hitgroup::compute_hit_groups(rounds, damages, diagnostics);
    observer.on_stage("metric:hitgroup", 1, 1);
    let utility = utility::compute_utility(
        store,
        player_order,
        rounds,
        blinds,
        damages,
        smokes,
        fires,
        visibility,
        config,
        diagnostics,
    );
    observer.on_stage("metric:utility", 1, 1);
    let trades = trade::compute_trades(
        store,
        rounds,
        kills,
        visibility,
        player_order,
        config,
        diagnostics,
    );
    observer.on_stage("metric:trade", 1, 1);
    let economy = economy::compute_economy(round_economy, diagnostics);
    observer.on_stage("metric:economy", 1, 1);
    let movement = movement::compute_movement(
        store,
        player_order,
        rounds,
        kills,
        shots,
        config,
        diagnostics,
    );
    observer.on_stage("metric:movement", 1, 1);
    let engagements = engagement::compute_engagements(
        store,
        player_order,
        rounds,
        shots,
        damages,
        kills,
        &seen,
        &crosshair_placements,
        &reaction_times,
        &counter_strafes,
        config,
        diagnostics,
    );
    observer.on_stage("metric:engagement", 1, 1);
    let _ = duel::reason_priority();
    Ok(MetricOutputs {
        crosshair_placements,
        reaction_times,
        counter_strafes,
        sprays,
        hit_groups,
        engagements,
        utility,
        trades,
        economy,
        movement,
        rays_cast: visibility.ray_count,
    })
}
