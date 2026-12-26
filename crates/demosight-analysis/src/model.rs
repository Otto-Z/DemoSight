use demosight_domain::{FireRecord, PlayerId, SmokeRecord, Team, Tick, WorldPoint};
use serde::{Deserialize, Serialize};

pub const RESULT_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    ExactRaw,
    Derived,
    AnchorApprox,
    SphereApprox,
    Estimated,
    ReferenceApprox,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisDiagnostic {
    pub code: String,
    pub severity: DiagnosticSeverity,
    pub tick: Option<Tick>,
    pub detail: String,
    pub source: String,
}

impl AnalysisDiagnostic {
    pub fn warning(
        code: &str,
        tick: Option<Tick>,
        detail: impl Into<String>,
        source: &str,
    ) -> Self {
        Self {
            code: code.into(),
            severity: DiagnosticSeverity::Warning,
            tick,
            detail: detail.into(),
            source: source.into(),
        }
    }
    pub fn info(code: &str, tick: Option<Tick>, detail: impl Into<String>, source: &str) -> Self {
        Self {
            code: code.into(),
            severity: DiagnosticSeverity::Info,
            tick,
            detail: detail.into(),
            source: source.into(),
        }
    }
    pub fn error(code: &str, tick: Option<Tick>, detail: impl Into<String>, source: &str) -> Self {
        Self {
            code: code.into(),
            severity: DiagnosticSeverity::Error,
            tick,
            detail: detail.into(),
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisibilityTimeline {
    pub first_tick: Tick,
    pub player_count: usize,
    pub tick_count: usize,
    pub words_per_tick: usize,
    pub visible_bits: Vec<u64>,
    pub head_bits: Vec<u64>,
    pub chest_bits: Vec<u64>,
    pub smoke_blocked_bits: Vec<u64>,
    pub unknown_bits: Vec<u64>,
    pub ray_count: u64,
    pub visible_pairs: u64,
}

impl VisibilityTimeline {
    pub fn pair_index(&self, observer_index: usize, target_index: usize) -> usize {
        observer_index * self.player_count + target_index
    }

    pub fn bit(&self, words: &[u64], tick_index: usize, pair: usize) -> bool {
        if self.words_per_tick == 0 {
            return false;
        }
        let idx = tick_index * self.words_per_tick + pair / 64;
        words
            .get(idx)
            .is_some_and(|word| word & (1u64 << (pair % 64)) != 0)
    }

    pub fn visible(&self, tick_index: usize, observer_index: usize, target_index: usize) -> bool {
        self.bit(
            &self.visible_bits,
            tick_index,
            self.pair_index(observer_index, target_index),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrosshairPlacement {
    pub tick: Tick,
    pub round: i32,
    pub observer: PlayerId,
    pub target: PlayerId,
    pub observer_team: Team,
    pub target_team: Team,
    pub angle_deg: Option<f32>,
    pub angle_raw_deg: Option<f32>,
    pub aim: Option<[f32; 3]>,
    pub target_dir: Option<[f32; 3]>,
    pub observer_eye: Option<WorldPoint>,
    pub target_head_anchor: Option<WorldPoint>,
    pub first_observed: bool,
    pub source: String,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReactionTime {
    pub onset_tick: Tick,
    pub shot_tick: Tick,
    pub round: i32,
    pub observer: PlayerId,
    pub target: PlayerId,
    pub reaction_ms: f32,
    pub candidate_target_count: usize,
    pub ambiguous: bool,
    pub weapon: String,
    pub source_event_index: usize,
    pub source: String,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CounterStrafeSample {
    pub tick: Tick,
    pub round: i32,
    pub player: PlayerId,
    pub weapon: String,
    pub scoped: Option<bool>,
    pub speed_horizontal: Option<f32>,
    pub max_accurate_speed: Option<f32>,
    pub speed_limit: Option<f32>,
    pub delta: Option<f32>,
    pub limit_known: bool,
    pub over_limit: Option<bool>,
    pub velocity_storage: String,
    pub source_event_index: usize,
    pub source: String,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpraySample {
    pub shot_index_in_burst: usize,
    pub tick: Tick,
    pub offset: [f32; 2],
    pub reference_delta: Option<[f32; 2]>,
    pub landing_tick: Option<Tick>,
    pub source_event_index: usize,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SprayAnalysis {
    pub round: i32,
    pub shooter: PlayerId,
    pub weapon: String,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub samples: Vec<SpraySample>,
    pub max_abs_delta: Option<f32>,
    pub mean_abs_delta: Option<f32>,
    pub reference_source: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HitGroupEvent {
    pub tick: Tick,
    pub round: i32,
    pub actor: Option<PlayerId>,
    pub target: Option<PlayerId>,
    pub weapon: Option<String>,
    pub raw_hitgroup: Option<i64>,
    pub dmg_health: Option<i64>,
    pub dmg_armor: Option<i64>,
    pub health_pre: Option<i64>,
    pub health_post: Option<i64>,
    pub source_event_index: usize,
    pub quality: Quality,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HitGroupBucket {
    pub event_count: usize,
    pub sum_dmg_health: i64,
    pub sum_dmg_armor: i64,
    pub proportion: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HitGroupAnalysis {
    pub total_events: usize,
    pub total_dmg_health: i64,
    pub total_dmg_armor: i64,
    pub head: HitGroupBucket,
    pub chest: HitGroupBucket,
    pub stomach: HitGroupBucket,
    pub arm: HitGroupBucket,
    pub leg: HitGroupBucket,
    pub neck: HitGroupBucket,
    pub other: HitGroupBucket,
    pub unknown: HitGroupBucket,
    pub events: Vec<HitGroupEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngagementEndReason {
    Death,
    IdleTimeout,
    RoundEnd,
    DataEnd,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WinReason {
    FirstDamage,
    FirstSeen,
    FirstShot,
    FirstShotAccurate,
    CrosshairAdvantage,
    Other,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DuelSideSummary {
    pub first_seen_tick: Option<Tick>,
    pub first_mutual_seen_tick: Option<Tick>,
    pub first_shot_tick: Option<Tick>,
    pub first_damage_tick: Option<Tick>,
    pub first_shot_under_limit: Option<bool>,
    pub crosshair_angle_deg: Option<f32>,
    pub reaction_ms: Option<f32>,
    pub evidence_event_indices: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngagementAnalysis {
    pub round: i32,
    pub player_a: PlayerId,
    pub player_b: PlayerId,
    pub team_a: Team,
    pub team_b: Team,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub end_reason: EngagementEndReason,
    pub winner: Option<PlayerId>,
    pub primary_reason: WinReason,
    pub side_a: DuelSideSummary,
    pub side_b: DuelSideSummary,
    pub evidence_event_indices: Vec<usize>,
    pub alternatives: Vec<WinReason>,
    pub confidence: f32,
    pub ambiguous: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlindEventRecord {
    pub tick: Tick,
    pub round: i32,
    pub thrower: Option<PlayerId>,
    pub victim: Option<PlayerId>,
    pub thrower_team: Team,
    pub victim_team: Team,
    pub relation: String,
    pub duration_seconds_raw: f32,
    pub duration_ticks_derived: f32,
    pub source_event_index: usize,
    pub source: String,
    pub quality: Quality,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BlindBucket {
    pub unique_victims: usize,
    pub total_duration_seconds: f64,
    pub event_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmokeBlockRecord {
    pub smoke_index: usize,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub position: WorldPoint,
    pub blocked_pair_ticks: usize,
    pub exposed_seconds: f32,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FireDamageRecord {
    pub round: i32,
    pub victim: Option<PlayerId>,
    pub attacker: Option<PlayerId>,
    pub fire_record_index: Option<usize>,
    pub event_count: usize,
    pub sum_dmg_health: i64,
    pub sum_dmg_armor: i64,
    pub source_event_indices: Vec<usize>,
    pub quality: Quality,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UtilityAnalysis {
    pub blinds: Vec<BlindEventRecord>,
    pub enemy_blinded: BlindBucket,
    pub teammate_blinded: BlindBucket,
    pub unknown_team_blinded: BlindBucket,
    pub smoke_blocks: Vec<SmokeBlockRecord>,
    /// Raw smoke intervals and positions in `DemoDocument::smokes()` order,
    /// kept verbatim for AC3 equivalence and per-tick traceability.
    pub raw_smoke_records: Vec<SmokeRecord>,
    pub fire_damages: Vec<FireDamageRecord>,
    /// Raw fire intervals and positions in `DemoDocument::fires()` order.
    pub raw_fire_records: Vec<FireRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeRecord {
    pub tick: Tick,
    pub round: i32,
    pub victim: Option<PlayerId>,
    pub killer: Option<PlayerId>,
    pub revenger: Option<PlayerId>,
    pub traded_victim: Option<PlayerId>,
    pub victim_traded: bool,
    pub is_trade: bool,
    pub traded_death_tick: Option<Tick>,
    pub trade_delay_ticks: Option<i32>,
    pub trade_delay_ms: Option<f32>,
    pub source_event_index: usize,
    pub source: String,
    pub quality: Quality,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TradeAnalysis {
    pub records: Vec<TradeRecord>,
    pub traded_deaths: usize,
    pub revenge_kills: usize,
    pub fallback_count: usize,
    pub window_ticks: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EconomyDecision {
    pub round_num: i32,
    pub side: Team,
    pub equipment_value: i32,
    pub raw_buy_type: String,
    pub normalized_buy_type: demosight_domain::analysis::BuyType,
    pub recomputed_buy_type: demosight_domain::analysis::BuyType,
    pub matches_economy_rules: bool,
    pub n_players: i32,
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EconomyAnalysis {
    pub available: bool,
    pub reason: Option<String>,
    pub decisions: Vec<EconomyDecision>,
    pub mismatch_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GridCellSummary {
    pub cell_x: i32,
    pub cell_y: i32,
    pub count: usize,
    pub min_z: f32,
    pub max_z: f32,
    pub mean_z: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PositionSample {
    pub tick: Tick,
    pub round: i32,
    pub player: PlayerId,
    pub team: Team,
    pub position: WorldPoint,
    pub cell_x: i32,
    pub cell_y: i32,
    pub source_event_index: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MovementDistribution {
    pub samples: Vec<PositionSample>,
    pub grid: Vec<GridCellSummary>,
    pub per_round_counts: Vec<(i32, usize)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MovementAnalysis {
    pub grid_size: f32,
    pub standing: MovementDistribution,
    pub deaths: MovementDistribution,
    pub shots: MovementDistribution,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisResult {
    pub schema_version: u32,
    pub analysis_format_version: u32,
    pub tick_rate: f32,
    pub first_tick: Tick,
    pub last_tick: Tick,
    pub player_order: Vec<PlayerId>,
    pub visibility: VisibilityTimeline,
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
    pub diagnostics: Vec<AnalysisDiagnostic>,
    /// Derived measurement counters kept in serialized results for cache diagnostics.
    pub compute_count: u32,
    pub rays_cast: u64,
}
