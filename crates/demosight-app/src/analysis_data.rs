//! Pure analysis catalog, filters, heatmap samples, jump planning, and realtime queries.
//!
//! This module consumes an already-computed `demosight_analysis::AnalysisResult`. It never
//! reparses a demo or recomputes C1 metrics; player-related values that require tick
//! context come from `DemoDocument`'s `TickStore` only.

use demosight_analysis::{AnalysisResult, DuelSideSummary, FireDamageRecord, Quality};
use demosight_domain::{
    PlayerId, RoundInfo, Team, Tick, WorldPoint, seconds_to_tick, tick_to_seconds,
};
use demosight_map2d::HeatmapKind;
use demosight_playback::{WeaponSpeedSpec, WeaponSpeedTable};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

pub const ENGAGEMENT_PREROLL_SECONDS: f64 = 3.0;
pub const DEFAULT_HISTOGRAM_BUCKETS: usize = 16;
pub const DEFAULT_HEATMAP_CELL_SIZE: f32 = 256.0;
pub const DEFAULT_HEATMAP_MAX_CELLS: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MetricSeries {
    Crosshair,
    Reaction,
    CounterStrafe,
    Spray,
    HitGroup,
    Engagement,
    UtilityBlind,
    UtilitySmoke,
    UtilityFire,
    Trade,
    Economy,
    MovementStanding,
    MovementDeath,
    MovementShot,
}

impl MetricSeries {
    pub const ALL: [MetricSeries; 14] = [
        Self::Crosshair,
        Self::Reaction,
        Self::CounterStrafe,
        Self::Spray,
        Self::HitGroup,
        Self::Engagement,
        Self::UtilityBlind,
        Self::UtilitySmoke,
        Self::UtilityFire,
        Self::Trade,
        Self::Economy,
        Self::MovementStanding,
        Self::MovementDeath,
        Self::MovementShot,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Crosshair => "准星",
            Self::Reaction => "反应",
            Self::CounterStrafe => "急停",
            Self::Spray => "压枪",
            Self::HitGroup => "命中部位",
            Self::Engagement => "交火",
            Self::UtilityBlind => "致盲",
            Self::UtilitySmoke => "烟雾",
            Self::UtilityFire => "燃烧",
            Self::Trade => "补枪",
            Self::Economy => "经济",
            Self::MovementStanding => "站位",
            Self::MovementDeath => "死亡位置",
            Self::MovementShot => "开枪位置",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Crosshair => "deg",
            Self::Reaction => "ms",
            Self::CounterStrafe => "u/s",
            Self::Spray => "u",
            Self::HitGroup => "hp",
            Self::Engagement => "confidence",
            Self::UtilityBlind | Self::UtilitySmoke => "s",
            Self::UtilityFire => "hp",
            Self::Trade => "ms",
            Self::Economy => "$",
            Self::MovementStanding | Self::MovementDeath | Self::MovementShot => "samples",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct GridLocation {
    pub cell_x: i32,
    pub cell_y: i32,
}

impl std::fmt::Display for GridLocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "网格 ({},{})", self.cell_x, self.cell_y)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnalysisFilter {
    pub player: Option<usize>,
    pub round: Option<i32>,
    pub weapon: Option<usize>,
    pub location: Option<GridLocation>,
    pub opponent: Option<usize>,
}

impl AnalysisFilter {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FilterDimension {
    Player,
    Round,
    Weapon,
    Location,
    Opponent,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CatalogSource {
    Crosshair(usize),
    Reaction(usize),
    CounterStrafe(usize),
    Spray(usize),
    HitGroup(usize),
    Engagement(usize),
    Blind(usize),
    SmokeBlock(usize),
    FireDamage(usize),
    Trade(usize),
    Economy(usize),
    Standing(usize),
    Death(usize),
    Shot(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    pub series: MetricSeries,
    pub source: CatalogSource,
    pub round: Option<i32>,
    pub tick: Option<Tick>,
    pub player: Option<usize>,
    pub opponent: Option<usize>,
    pub weapon: Option<usize>,
    pub grid: Option<GridLocation>,
    pub numeric: Option<f64>,
    pub unit: &'static str,
    pub outcome: Option<String>,
    pub quality: Option<Quality>,
    pub detail: Option<String>,
    pub jump: Option<JumpTarget>,
    pub jump_disabled_reason: Option<String>,
    pub position: Option<WorldPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NumericSummary {
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
    pub p95: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistogramBin {
    pub lo: f64,
    pub hi: f64,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricSummary {
    pub series: MetricSeries,
    pub total: usize,
    pub numeric: Option<NumericSummary>,
    pub histogram: Vec<HistogramBin>,
    pub categories: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeatSample {
    pub kind: HeatmapKind,
    pub position: WorldPoint,
    pub tick: Option<Tick>,
    pub round: Option<i32>,
    pub player: Option<usize>,
    pub weapon: Option<usize>,
    pub weight: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EngagementRow {
    pub engagement_index: usize,
    pub perspective: PlayerId,
    pub round: i32,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub start_seconds: f64,
    pub opponent: PlayerId,
    pub opponent_name: String,
    pub won: Option<bool>,
    pub end_reason: demosight_analysis::EngagementEndReason,
    pub primary_reason: demosight_analysis::WinReason,
    pub first_seen_tick: Option<Tick>,
    pub first_shot_tick: Option<Tick>,
    pub first_damage_tick: Option<Tick>,
    pub reaction_ms: Option<f32>,
    pub crosshair_angle_deg: Option<f32>,
    pub first_shot_under_limit: Option<bool>,
    pub confidence: f32,
    pub ambiguous: bool,
    pub jump: JumpTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum JumpCamera {
    FirstPerson,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JumpTarget {
    pub tick: Tick,
    pub player: PlayerId,
    pub camera: JumpCamera,
    pub pause: bool,
    pub clamp_from_round_start: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RealtimeShot {
    pub tick: Tick,
    pub age_seconds: f64,
    pub speed_horizontal: Option<f32>,
    pub speed_limit: Option<f32>,
    pub over_limit: Option<bool>,
    pub weapon: Option<String>,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RealtimeEngagement {
    pub engagement_index: usize,
    pub round: i32,
    pub opponent: PlayerId,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub elapsed_seconds: f64,
    pub reaction_ms: Option<f32>,
    pub first_shot_under_limit: Option<bool>,
    pub last_shot: Option<RealtimeShot>,
    pub crosshair_angle_deg: Option<f32>,
    pub quality_notes: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct FilterIndex {
    pub player: BTreeMap<usize, Vec<usize>>,
    pub round: BTreeMap<i32, Vec<usize>>,
    pub weapon: BTreeMap<usize, Vec<usize>>,
    pub location: BTreeMap<GridLocation, Vec<usize>>,
    pub opponent: BTreeMap<usize, Vec<usize>>,
}

#[derive(Debug, Clone)]
pub struct RealtimeIndex {
    engagements: Vec<RealtimeEngagementSource>,
    counter_strafes_by_player: HashMap<PlayerId, Vec<usize>>,
    crosshairs_by_player: HashMap<PlayerId, Vec<usize>>,
    tick_rate: f32,
}

#[derive(Debug, Clone)]
struct RealtimeEngagementSource {
    index: usize,
    round: i32,
    player_a: PlayerId,
    player_b: PlayerId,
    start_tick: Tick,
    end_tick: Tick,
    side_a: DuelSideSummary,
    side_b: DuelSideSummary,
}

impl RealtimeIndex {
    pub fn build(result: &AnalysisResult) -> Self {
        let mut counter_strafes_by_player: HashMap<PlayerId, Vec<usize>> = HashMap::new();
        for (index, sample) in result.counter_strafes.iter().enumerate() {
            counter_strafes_by_player
                .entry(sample.player.clone())
                .or_default()
                .push(index);
        }
        for indices in counter_strafes_by_player.values_mut() {
            indices.sort_by_key(|&i| (result.counter_strafes[i].tick, i));
        }
        let mut crosshairs_by_player: HashMap<PlayerId, Vec<usize>> = HashMap::new();
        for (index, placement) in result.crosshair_placements.iter().enumerate() {
            crosshairs_by_player
                .entry(placement.observer.clone())
                .or_default()
                .push(index);
        }
        for indices in crosshairs_by_player.values_mut() {
            indices.sort_by_key(|&i| (result.crosshair_placements[i].tick, i));
        }
        let engagements = result
            .engagements
            .iter()
            .enumerate()
            .map(|(index, engagement)| RealtimeEngagementSource {
                index,
                round: engagement.round,
                player_a: engagement.player_a.clone(),
                player_b: engagement.player_b.clone(),
                start_tick: engagement.start_tick,
                end_tick: engagement.end_tick,
                side_a: engagement.side_a.clone(),
                side_b: engagement.side_b.clone(),
            })
            .collect();
        Self {
            engagements,
            counter_strafes_by_player,
            crosshairs_by_player,
            tick_rate: result.tick_rate,
        }
    }

    pub fn query(
        &self,
        result: &AnalysisResult,
        player: &PlayerId,
        tick: Tick,
    ) -> Option<RealtimeEngagement> {
        let mut active: Vec<&RealtimeEngagementSource> = self
            .engagements
            .iter()
            .filter(|engagement| {
                engagement.start_tick <= tick
                    && tick <= engagement.end_tick
                    && (&engagement.player_a == player || &engagement.player_b == player)
            })
            .collect();
        if active.is_empty() {
            return None;
        }
        active.sort_by_key(|engagement| (engagement.start_tick, engagement.index));
        let engagement = active[0];
        let quality_notes = if active.len() > 1 {
            vec![format!(
                "多个活跃交火，取最近开始/索引最小者（共 {} 个）",
                active.len()
            )]
        } else {
            Vec::new()
        };
        let (opponent, side) = if &engagement.player_a == player {
            (&engagement.player_b, &engagement.side_a)
        } else {
            (&engagement.player_a, &engagement.side_b)
        };
        let last_shot = self.last_counter_strafe(result, player, engagement.start_tick, tick);
        let crosshair_angle_deg =
            self.last_crosshair_angle(result, player, opponent, engagement.start_tick, tick);
        let elapsed_seconds = tick_to_seconds(tick, engagement.start_tick, self.tick_rate).max(0.0);
        Some(RealtimeEngagement {
            engagement_index: engagement.index,
            round: engagement.round,
            opponent: opponent.clone(),
            start_tick: engagement.start_tick,
            end_tick: engagement.end_tick,
            elapsed_seconds,
            reaction_ms: side.reaction_ms,
            first_shot_under_limit: side.first_shot_under_limit,
            last_shot,
            crosshair_angle_deg,
            quality_notes,
        })
    }

    fn last_counter_strafe(
        &self,
        result: &AnalysisResult,
        player: &PlayerId,
        engagement_start: Tick,
        current_tick: Tick,
    ) -> Option<RealtimeShot> {
        let indices = self.counter_strafes_by_player.get(player)?;
        let upper = indices.partition_point(|&i| result.counter_strafes[i].tick <= current_tick);
        let sample = indices[..upper]
            .iter()
            .rev()
            .copied()
            .map(|i| &result.counter_strafes[i])
            .find(|sample| sample.tick >= engagement_start && sample.tick <= current_tick)?;
        Some(RealtimeShot {
            tick: sample.tick,
            age_seconds: tick_to_seconds(current_tick, sample.tick, self.tick_rate).max(0.0),
            speed_horizontal: sample.speed_horizontal.filter(|v| v.is_finite()),
            speed_limit: sample.speed_limit.filter(|v| v.is_finite()),
            over_limit: sample.over_limit,
            weapon: Some(sample.weapon.clone()).filter(|w| !w.is_empty()),
            quality: sample.quality,
        })
    }

    fn last_crosshair_angle(
        &self,
        result: &AnalysisResult,
        player: &PlayerId,
        opponent: &PlayerId,
        engagement_start: Tick,
        current_tick: Tick,
    ) -> Option<f32> {
        let indices = self.crosshairs_by_player.get(player)?;
        let upper =
            indices.partition_point(|&i| result.crosshair_placements[i].tick <= current_tick);
        indices[..upper]
            .iter()
            .rev()
            .copied()
            .map(|i| &result.crosshair_placements[i])
            .find(|placement| {
                placement.tick >= engagement_start
                    && placement.tick <= current_tick
                    && &placement.target == opponent
            })
            .and_then(|placement| placement.angle_deg.filter(|v| v.is_finite()))
    }
}

#[derive(Debug)]
pub struct AnalysisCatalog {
    pub result: Arc<AnalysisResult>,
    pub players: Vec<PlayerId>,
    pub player_names: Vec<String>,
    pub weapons: Vec<String>,
    pub entries: Vec<CatalogEntry>,
    pub engagement_rows: Vec<EngagementRow>,
    pub heat_samples: Vec<HeatSample>,
    pub realtime: RealtimeIndex,
    pub filter_index: FilterIndex,
    pub rounds: Vec<RoundInfo>,
    pub tick_rate: f32,
    pub map_name: String,
    pub demo_name: String,
    pub config_grid_size: f32,
    pub catalog_build_ms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilterResult {
    pub entry_indices: Vec<usize>,
    pub summaries: Vec<MetricSummary>,
    pub excluded_missing: Vec<(FilterDimension, usize)>,
}

pub struct CatalogBuildInput<'a> {
    pub doc: &'a demosight_demo::DemoDocument,
    pub result: Arc<AnalysisResult>,
    pub map_name: &'a str,
}

/// Build the analysis catalog once from C1 results plus read-only TickStore metadata.
pub fn build_analysis_catalog(input: &CatalogBuildInput<'_>) -> AnalysisCatalog {
    let started = std::time::Instant::now();
    let doc = input.doc;
    let store = doc.tick_store();
    let result = input.result.clone();
    let rounds = doc.rounds().to_vec();
    let grid = if result.movement.grid_size.is_finite() && result.movement.grid_size > 0.0 {
        result.movement.grid_size
    } else {
        demosight_analysis::AnalysisConfig::default().movement_grid_hammer_units
    };

    let mut players = result.player_order.clone();
    for info in doc.players() {
        if !players.contains(&info.id) {
            players.push(info.id.clone());
        }
    }
    let mut player_names = Vec::with_capacity(players.len());
    for id in &players {
        player_names.push(
            doc.players()
                .iter()
                .find(|p| &p.id == id)
                .map(|p| p.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.display_key()),
        );
    }
    let player_indices: HashMap<PlayerId, usize> = players
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i))
        .collect();

    let mut weapon_set: BTreeSet<String> = BTreeSet::new();
    for info in doc.tick_store().weapon_names.iter() {
        if !info.trim().is_empty() {
            weapon_set.insert(info.clone());
        }
    }
    for w in result
        .reaction_times
        .iter()
        .map(|r| r.weapon.as_str())
        .chain(result.counter_strafes.iter().map(|c| c.weapon.as_str()))
        .chain(result.sprays.iter().map(|s| s.weapon.as_str()))
        .chain(
            result
                .hit_groups
                .events
                .iter()
                .filter_map(|h| h.weapon.as_deref()),
        )
    {
        if !w.trim().is_empty() {
            weapon_set.insert(w.to_string());
        }
    }
    let weapons: Vec<String> = weapon_set.into_iter().collect();
    let weapon_indices: BTreeMap<String, usize> = weapons
        .iter()
        .enumerate()
        .map(|(i, w)| (w.clone(), i))
        .collect();

    let mut entries: Vec<CatalogEntry> = Vec::new();
    let mut engagement_rows = Vec::new();
    let mut heat_samples = Vec::new();

    let grid_for = |pos: WorldPoint| -> Option<GridLocation> {
        (pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite()).then(|| GridLocation {
            cell_x: (pos.x / grid).floor() as i32,
            cell_y: (pos.y / grid).floor() as i32,
        })
    };
    let weapon_for_name = |name: Option<&str>| -> Option<usize> {
        name.map(str::trim)
            .filter(|w| !w.is_empty())
            .and_then(|w| weapon_indices.get(w).copied())
    };
    let player_for = |id: Option<&PlayerId>| -> Option<usize> {
        id.and_then(|p| player_indices.get(p).copied())
    };
    let player_for_required = |id: &PlayerId| -> Option<usize> { player_indices.get(id).copied() };
    let owner_for_side = |round_num: i32, side: Team| -> Option<usize> {
        let round = rounds.iter().find(|r| r.number == round_num)?;
        let tick = round.first_tick();
        let states = store.players_at_exact(tick.get());
        let state = states
            .iter()
            .find(|s| s.team == side && (s.alive || s.position.is_some()))
            .or_else(|| states.iter().find(|s| s.team == side))?;
        player_for_required(&state.id)
    };
    let push = |entries: &mut Vec<CatalogEntry>,
                series: MetricSeries,
                source: CatalogSource,
                round: Option<i32>,
                tick: Option<Tick>,
                player: Option<usize>,
                opponent: Option<usize>,
                weapon: Option<usize>,
                grid: Option<GridLocation>,
                numeric: Option<f64>,
                outcome: Option<String>,
                quality: Option<Quality>,
                detail: Option<String>,
                position: Option<WorldPoint>| {
        let jump = plan_entry_jump(
            tick,
            round,
            player,
            &players,
            &rounds,
            input.result.first_tick,
        );
        let jump_disabled_reason = if jump.is_none() {
            Some("此记录缺少可跳转的球员或时间".to_string())
        } else {
            None
        };
        entries.push(CatalogEntry {
            series,
            source,
            round,
            tick,
            player,
            opponent,
            weapon,
            grid,
            numeric: numeric.filter(|v| v.is_finite()),
            unit: series.unit(),
            outcome,
            quality,
            detail,
            jump,
            jump_disabled_reason,
            position,
        });
    };

    for (index, item) in result.crosshair_placements.iter().enumerate() {
        let player = player_for(Some(&item.observer));
        let opponent = player_for(Some(&item.target));
        push(
            &mut entries,
            MetricSeries::Crosshair,
            CatalogSource::Crosshair(index),
            Some(item.round),
            Some(item.tick),
            player,
            opponent,
            None,
            None,
            item.angle_deg.map(f64::from),
            Some(format!("{:?}", item.quality)),
            Some(item.quality),
            Some(format!(
                "observer={},target={},angle_raw={:?},source={}",
                item.observer.display_key(),
                item.target.display_key(),
                item.angle_raw_deg,
                item.source
            )),
            None,
        );
    }

    for (index, item) in result.reaction_times.iter().enumerate() {
        let player = player_for(Some(&item.observer));
        let opponent = player_for(Some(&item.target));
        let weapon = weapon_for_name(Some(&item.weapon));
        push(
            &mut entries,
            MetricSeries::Reaction,
            CatalogSource::Reaction(index),
            Some(item.round),
            Some(item.shot_tick),
            player,
            opponent,
            weapon,
            None,
            Some(f64::from(item.reaction_ms)),
            Some(item.source.clone()),
            Some(item.quality),
            Some(format!(
                "reaction_ms={},ambiguous={},candidates={}",
                item.reaction_ms, item.ambiguous, item.candidate_target_count
            )),
            None,
        );
    }

    for (index, item) in result.counter_strafes.iter().enumerate() {
        let player = player_for(Some(&item.player));
        let weapon = weapon_for_name(Some(&item.weapon));
        push(
            &mut entries,
            MetricSeries::CounterStrafe,
            CatalogSource::CounterStrafe(index),
            Some(item.round),
            Some(item.tick),
            player,
            None,
            weapon,
            None,
            item.speed_horizontal.map(f64::from),
            item.over_limit.map(|b| b.to_string()),
            Some(item.quality),
            Some(format!(
                "speed_limit={:?},max_accurate_speed={:?},delta={:?},scoped={:?},limit_known={},source={}",
                item.speed_limit,
                item.max_accurate_speed,
                item.delta,
                item.scoped,
                item.limit_known,
                item.source
            )),
            None,
        );
    }

    for (index, item) in result.sprays.iter().enumerate() {
        let player = player_for(Some(&item.shooter));
        let weapon = weapon_for_name(Some(&item.weapon));
        push(
            &mut entries,
            MetricSeries::Spray,
            CatalogSource::Spray(index),
            Some(item.round),
            Some(item.start_tick),
            player,
            None,
            weapon,
            None,
            item.max_abs_delta.map(f64::from),
            item.reference_source.clone(),
            None,
            Some(format!(
                "start={},end={},samples={},mean_abs_delta={:?}",
                item.start_tick,
                item.end_tick,
                item.samples.len(),
                item.mean_abs_delta
            )),
            None,
        );
    }

    for (index, item) in result.hit_groups.events.iter().enumerate() {
        let player = player_for(item.actor.as_ref());
        let opponent = player_for(item.target.as_ref());
        let weapon = weapon_for_name(item.weapon.as_deref());
        push(
            &mut entries,
            MetricSeries::HitGroup,
            CatalogSource::HitGroup(index),
            Some(item.round),
            Some(item.tick),
            player,
            opponent,
            weapon,
            None,
            item.dmg_health.map(|v| v as f64),
            item.raw_hitgroup.map(|v| v.to_string()),
            Some(item.quality),
            Some(format!(
                "dmg_armor={:?},health_pre={:?},health_post={:?},source_event_index={}",
                item.dmg_armor, item.health_pre, item.health_post, item.source_event_index
            )),
            None,
        );
    }

    for (index, item) in result.engagements.iter().enumerate() {
        for (perspective, opponent, side) in [
            (&item.player_a, &item.player_b, &item.side_a),
            (&item.player_b, &item.player_a, &item.side_b),
        ] {
            let player = player_for_required(perspective);
            let opponent_index = player_for_required(opponent);
            let round_start = rounds
                .iter()
                .find(|r| r.number == item.round)
                .map(|r| r.first_tick())
                .unwrap_or(result.first_tick);
            let (jump_tick, clamped) = engagement_jump_tick(
                item.start_tick,
                round_start,
                result.first_tick,
                store.tick_rate,
            );
            let jump = JumpTarget {
                tick: jump_tick,
                player: perspective.clone(),
                camera: JumpCamera::FirstPerson,
                pause: true,
                clamp_from_round_start: clamped,
            };
            let opponent_name = doc
                .players()
                .iter()
                .find(|p| &p.id == opponent)
                .map(|p| p.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| opponent.display_key());
            let won = item.winner.as_ref().map(|w| w == perspective);
            engagement_rows.push(EngagementRow {
                engagement_index: index,
                perspective: perspective.clone(),
                round: item.round,
                start_tick: item.start_tick,
                end_tick: item.end_tick,
                start_seconds: tick_to_seconds(item.start_tick, round_start, store.tick_rate),
                opponent: opponent.clone(),
                opponent_name,
                won,
                end_reason: item.end_reason,
                primary_reason: item.primary_reason,
                first_seen_tick: side.first_seen_tick,
                first_shot_tick: side.first_shot_tick,
                first_damage_tick: side.first_damage_tick,
                reaction_ms: side.reaction_ms,
                crosshair_angle_deg: side.crosshair_angle_deg,
                first_shot_under_limit: side.first_shot_under_limit,
                confidence: item.confidence,
                ambiguous: item.ambiguous,
                jump: jump.clone(),
            });
            push(
                &mut entries,
                MetricSeries::Engagement,
                CatalogSource::Engagement(index),
                Some(item.round),
                Some(item.start_tick),
                player,
                opponent_index,
                None,
                None,
                Some(f64::from(item.confidence)),
                Some(
                    match won {
                        Some(true) => "won",
                        Some(false) => "lost",
                        None => "unresolved",
                    }
                    .to_string(),
                ),
                None,
                Some(format!(
                    "perspective={},opponent={},winner={:?},end_reason={:?},primary={:?},ambiguous={},evidence={:?}",
                    perspective.display_key(),
                    opponent.display_key(),
                    item.winner,
                    item.end_reason,
                    item.primary_reason,
                    item.ambiguous,
                    item.evidence_event_indices
                )),
                None,
            );
        }
    }

    for (index, item) in result.utility.blinds.iter().enumerate() {
        let player = player_for(item.victim.as_ref()).or_else(|| player_for(item.thrower.as_ref()));
        let opponent_id = item
            .thrower
            .as_ref()
            .filter(|t| Some(*t) != item.victim.as_ref());
        let opponent = player_for(opponent_id);
        push(
            &mut entries,
            MetricSeries::UtilityBlind,
            CatalogSource::Blind(index),
            Some(item.round),
            Some(item.tick),
            player,
            opponent,
            None,
            None,
            Some(f64::from(item.duration_seconds_raw)),
            Some(item.relation.clone()),
            Some(item.quality),
            Some(format!(
                "duration_ticks_derived={},source={}",
                item.duration_ticks_derived, item.source
            )),
            None,
        );
    }

    for (index, item) in result.utility.smoke_blocks.iter().enumerate() {
        let grid = grid_for(item.position);
        let round = rounds
            .iter()
            .find(|r| r.contains(item.start_tick))
            .map(|r| r.number);
        push(
            &mut entries,
            MetricSeries::UtilitySmoke,
            CatalogSource::SmokeBlock(index),
            round,
            Some(item.start_tick),
            None,
            None,
            None,
            grid,
            Some(f64::from(item.exposed_seconds)),
            Some(format!("blocked_pair_ticks={}", item.blocked_pair_ticks)),
            Some(item.quality),
            Some(format!("smoke_index={}", item.smoke_index)),
            Some(item.position),
        );
    }

    for (index, item) in result.utility.fire_damages.iter().enumerate() {
        let player =
            player_for(item.attacker.as_ref()).or_else(|| player_for(item.victim.as_ref()));
        let opponent_id = item
            .victim
            .as_ref()
            .filter(|v| Some(*v) != item.attacker.as_ref());
        let opponent = player_for(opponent_id);
        let tick = fire_damage_tick(doc, item);
        let grid = tick
            .and_then(|t| {
                let attacker = item.attacker.as_ref()?;
                store.player_row(attacker, t.get())
            })
            .and_then(|s| s.position)
            .and_then(grid_for);
        let position = tick
            .and_then(|t| {
                let attacker = item.attacker.as_ref()?;
                store.player_row(attacker, t.get())
            })
            .and_then(|s| s.position);
        push(
            &mut entries,
            MetricSeries::UtilityFire,
            CatalogSource::FireDamage(index),
            Some(item.round),
            tick,
            player,
            opponent,
            None,
            grid,
            Some(item.sum_dmg_health as f64),
            Some(format!("events={}", item.event_count)),
            Some(item.quality),
            Some(format!("sum_dmg_armor={}", item.sum_dmg_armor)),
            position,
        );
    }

    for (index, item) in result.trades.records.iter().enumerate() {
        let player_id = item
            .revenger
            .as_ref()
            .or(item.killer.as_ref())
            .or(item.victim.as_ref());
        let player = player_for(player_id);
        let opponent_id = item
            .victim
            .as_ref()
            .filter(|v| Some(*v) != player_id)
            .or(item.killer.as_ref());
        let opponent = player_for(opponent_id);
        push(
            &mut entries,
            MetricSeries::Trade,
            CatalogSource::Trade(index),
            Some(item.round),
            Some(item.tick),
            player,
            opponent,
            None,
            None,
            item.trade_delay_ms.map(f64::from),
            Some(format!(
                "traded={},is_trade={}",
                item.victim_traded, item.is_trade
            )),
            Some(item.quality),
            Some(format!(
                "source={},delay_ticks={:?}",
                item.source, item.trade_delay_ticks
            )),
            None,
        );
    }

    for (index, item) in result.economy.decisions.iter().enumerate() {
        let owner = owner_for_side(item.round_num, item.side);
        let tick = rounds
            .iter()
            .find(|r| r.number == item.round_num)
            .map(|r| r.first_tick());
        push(
            &mut entries,
            MetricSeries::Economy,
            CatalogSource::Economy(index),
            Some(item.round_num),
            tick,
            owner,
            None,
            None,
            None,
            Some(item.equipment_value as f64),
            Some(item.recomputed_buy_type.label().to_string()),
            None,
            Some(format!(
                "raw={},normalized={:?},matches={},n_players={},source={},side={:?}",
                item.raw_buy_type,
                item.normalized_buy_type,
                item.matches_economy_rules,
                item.n_players,
                item.source,
                item.side
            )),
            None,
        );
    }

    let movement_distributions = [
        (
            MetricSeries::MovementStanding,
            &result.movement.standing,
            HeatmapKind::Standing,
        ),
        (
            MetricSeries::MovementDeath,
            &result.movement.deaths,
            HeatmapKind::Death,
        ),
        (
            MetricSeries::MovementShot,
            &result.movement.shots,
            HeatmapKind::Shot,
        ),
    ];
    for (series, distribution, kind) in movement_distributions {
        for (index, sample) in distribution.samples.iter().enumerate() {
            let player = player_for(Some(&sample.player));
            let weapon = store
                .player_row(&sample.player, sample.tick.get())
                .and_then(|s| s.weapon_id)
                .and_then(|wid| store.weapon_names.get(wid as usize))
                .cloned()
                .and_then(|w| weapon_for_name(Some(&w)));
            let grid = grid_for(sample.position);
            let source = match kind {
                HeatmapKind::Standing => CatalogSource::Standing(index),
                HeatmapKind::Death => CatalogSource::Death(index),
                HeatmapKind::Shot => CatalogSource::Shot(index),
            };
            push(
                &mut entries,
                series,
                source,
                Some(sample.round),
                Some(sample.tick),
                player,
                None,
                weapon,
                grid,
                None,
                Some(format!(
                    "team={:?},source_event_index={:?}",
                    sample.team, sample.source_event_index
                )),
                None,
                Some(format!("position={:?}", sample.position)),
                Some(sample.position),
            );
            heat_samples.push(HeatSample {
                kind,
                position: sample.position,
                tick: Some(sample.tick),
                round: Some(sample.round),
                player,
                weapon,
                weight: 1.0,
            });
        }
    }

    let mut filter_index = FilterIndex::default();
    for (index, entry) in entries.iter().enumerate() {
        if let Some(p) = entry.player {
            filter_index.player.entry(p).or_default().push(index);
        }
        if let Some(r) = entry.round {
            filter_index.round.entry(r).or_default().push(index);
        }
        if let Some(w) = entry.weapon {
            filter_index.weapon.entry(w).or_default().push(index);
        }
        if let Some(g) = entry.grid {
            filter_index.location.entry(g).or_default().push(index);
        }
        if let Some(o) = entry.opponent {
            filter_index.opponent.entry(o).or_default().push(index);
        }
    }

    let realtime = RealtimeIndex::build(&result);
    let catalog_build_ms = started.elapsed().as_secs_f64() * 1000.0;
    AnalysisCatalog {
        result,
        players,
        player_names,
        weapons,
        entries,
        engagement_rows,
        heat_samples,
        realtime,
        filter_index,
        rounds,
        tick_rate: store.tick_rate,
        map_name: input.map_name.to_string(),
        demo_name: doc
            .path()
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        config_grid_size: grid,
        catalog_build_ms,
    }
}

fn fire_damage_tick(doc: &demosight_demo::DemoDocument, item: &FireDamageRecord) -> Option<Tick> {
    item.source_event_indices
        .first()
        .and_then(|idx| doc.damages().get(*idx))
        .map(|event| event.tick)
        .or_else(|| {
            item.fire_record_index
                .and_then(|idx| doc.fires().get(idx))
                .map(|fire| fire.start_tick)
        })
}

fn plan_entry_jump(
    tick: Option<Tick>,
    round: Option<i32>,
    player: Option<usize>,
    players: &[PlayerId],
    rounds: &[RoundInfo],
    first_tick: Tick,
) -> Option<JumpTarget> {
    let (tick, player_index) = match (tick, player) {
        (Some(tick), Some(player_index)) => (tick, player_index),
        _ => return None,
    };
    let target_player = players.get(player_index)?.clone();
    let round_start = round
        .and_then(|r| rounds.iter().find(|x| x.number == r))
        .map(|r| r.first_tick())
        .unwrap_or(first_tick);
    let effective = tick.max(round_start).max(first_tick);
    Some(JumpTarget {
        tick: effective,
        player: target_player,
        camera: JumpCamera::FirstPerson,
        pause: true,
        clamp_from_round_start: tick < round_start,
    })
}

pub fn engagement_jump_tick(
    start_tick: Tick,
    round_start: Tick,
    first_tick: Tick,
    tick_rate: f32,
) -> (Tick, bool) {
    let preroll =
        seconds_to_tick(-ENGAGEMENT_PREROLL_SECONDS, start_tick, tick_rate).round() as i32;
    let pre = Tick(preroll);
    let floor = round_start.max(first_tick);
    let clamped = pre < floor;
    (pre.max(floor), clamped)
}

pub fn filter_and_summarize(catalog: &AnalysisCatalog, filter: &AnalysisFilter) -> FilterResult {
    let mut excluded_missing: BTreeMap<FilterDimension, usize> = BTreeMap::new();
    let mut candidates: Option<Vec<usize>> = None;

    let requested: [(FilterDimension, bool, Option<&Vec<usize>>); 5] = [
        (
            FilterDimension::Player,
            filter.player.is_some(),
            filter
                .player
                .and_then(|p| catalog.filter_index.player.get(&p)),
        ),
        (
            FilterDimension::Round,
            filter.round.is_some(),
            filter
                .round
                .and_then(|r| catalog.filter_index.round.get(&r)),
        ),
        (
            FilterDimension::Weapon,
            filter.weapon.is_some(),
            filter
                .weapon
                .and_then(|w| catalog.filter_index.weapon.get(&w)),
        ),
        (
            FilterDimension::Location,
            filter.location.is_some(),
            filter
                .location
                .and_then(|l| catalog.filter_index.location.get(&l)),
        ),
        (
            FilterDimension::Opponent,
            filter.opponent.is_some(),
            filter
                .opponent
                .and_then(|o| catalog.filter_index.opponent.get(&o)),
        ),
    ];
    for (dim, active, bucket) in requested {
        if !active {
            continue;
        }
        let Some(bucket) = bucket else {
            for entry in &catalog.entries {
                if entry_missing(entry, dim) {
                    *excluded_missing.entry(dim).or_default() += 1;
                }
            }
            return FilterResult {
                entry_indices: Vec::new(),
                summaries: summarize_by_series(catalog, &[]),
                excluded_missing: excluded_missing.into_iter().collect(),
            };
        };
        candidates = Some(match candidates {
            None => bucket.clone(),
            Some(current) => {
                // Both buckets are sorted by catalog index; intersection is O(n + m).
                let mut out = Vec::new();
                let (mut i, mut j) = (0usize, 0usize);
                while i < current.len() && j < bucket.len() {
                    match current[i].cmp(&bucket[j]) {
                        std::cmp::Ordering::Less => i += 1,
                        std::cmp::Ordering::Greater => j += 1,
                        std::cmp::Ordering::Equal => {
                            out.push(current[i]);
                            i += 1;
                            j += 1;
                        }
                    }
                }
                out
            }
        });
        if candidates.as_ref().is_some_and(Vec::is_empty) {
            break;
        }
    }

    for entry in &catalog.entries {
        for (dim, active, _) in requested {
            if active && entry_missing(entry, dim) {
                *excluded_missing.entry(dim).or_default() += 1;
            }
        }
    }
    let indices = candidates.unwrap_or_else(|| (0..catalog.entries.len()).collect());
    let summaries = summarize_by_series(catalog, &indices);
    FilterResult {
        entry_indices: indices,
        summaries,
        excluded_missing: excluded_missing.into_iter().collect(),
    }
}

fn entry_missing(entry: &CatalogEntry, dim: FilterDimension) -> bool {
    match dim {
        FilterDimension::Player => entry.player.is_none(),
        FilterDimension::Round => entry.round.is_none(),
        FilterDimension::Weapon => entry.weapon.is_none(),
        FilterDimension::Location => entry.grid.is_none(),
        FilterDimension::Opponent => entry.opponent.is_none(),
    }
}

fn summarize_by_series(catalog: &AnalysisCatalog, indices: &[usize]) -> Vec<MetricSummary> {
    let mut per_series: BTreeMap<MetricSeries, Vec<&CatalogEntry>> = BTreeMap::new();
    for series in MetricSeries::ALL {
        per_series.insert(series, Vec::new());
    }
    for &index in indices {
        if let Some(entry) = catalog.entries.get(index) {
            per_series.entry(entry.series).or_default().push(entry);
        }
    }
    MetricSeries::ALL
        .iter()
        .map(|series| summarize_series(*series, &per_series[series]))
        .collect()
}

fn summarize_series(series: MetricSeries, entries: &[&CatalogEntry]) -> MetricSummary {
    let mut values: Vec<f64> = Vec::new();
    let mut categories: BTreeMap<String, usize> = BTreeMap::new();
    for entry in entries {
        if let Some(v) = entry.numeric.filter(|v| v.is_finite()) {
            values.push(v);
        }
        let category = entry
            .outcome
            .clone()
            .or_else(|| entry.quality.map(|q| format!("{q:?}")))
            .unwrap_or_else(|| "unknown".to_string());
        *categories.entry(category).or_default() += 1;
    }
    let mut sorted = values.clone();
    let numeric = numeric_summary(&mut sorted);
    let histogram = histogram_counts(&values, DEFAULT_HISTOGRAM_BUCKETS);
    let mut categories: Vec<(String, usize)> = categories.into_iter().collect();
    categories.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    MetricSummary {
        series,
        total: entries.len(),
        numeric,
        histogram,
        categories,
    }
}

pub fn numeric_summary(values: &mut [f64]) -> Option<NumericSummary> {
    let mut finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let count = finite.len();
    let sum: f64 = finite.iter().sum();
    let mean = sum / count as f64;
    let median = percentile_sorted(&finite, 0.5);
    let p95 = percentile_sorted(&finite, 0.95);
    Some(NumericSummary {
        count,
        min: finite[0],
        max: finite[count - 1],
        mean,
        median,
        p95,
    })
}

fn percentile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let pos = (sorted.len() - 1) as f64 * q.clamp(0.0, 1.0);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] + (sorted[hi] - sorted[lo]) * frac
}

pub fn histogram_counts(values: &[f64], buckets: usize) -> Vec<HistogramBin> {
    let buckets = buckets.max(1);
    let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return Vec::new();
    }
    let lo = finite.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if (hi - lo).abs() < f64::EPSILON {
        return vec![HistogramBin {
            lo,
            hi,
            count: finite.len(),
        }];
    }
    let width = (hi - lo) / buckets as f64;
    let mut bins: Vec<HistogramBin> = (0..buckets)
        .map(|i| HistogramBin {
            lo: lo + width * i as f64,
            hi: if i + 1 == buckets {
                hi
            } else {
                lo + width * (i + 1) as f64
            },
            count: 0,
        })
        .collect();
    for value in finite {
        let mut idx = ((value - lo) / width).floor() as usize;
        if idx >= buckets {
            idx = buckets - 1;
        }
        bins[idx].count += 1;
    }
    bins
}

#[derive(Debug, Clone)]
pub struct WeaponSpeedLimitProvider {
    table: WeaponSpeedTable,
}

impl WeaponSpeedLimitProvider {
    pub fn new(table: WeaponSpeedTable) -> Self {
        Self { table }
    }

    pub fn table(&self) -> &WeaponSpeedTable {
        &self.table
    }
}

impl demosight_analysis::WeaponLimitProvider for WeaponSpeedLimitProvider {
    fn lookup(&self, weapon: &str, scoped: bool) -> Option<f32> {
        let spec = self.table.resolve(weapon)?;
        let mode_speed = if scoped && valid_positive(spec.max_speed[1]) {
            spec.max_speed[1]
        } else {
            spec.max_speed[0]
        };
        valid_positive(mode_speed).then_some(mode_speed)
    }

    fn source_label(&self) -> &str {
        self.table.source()
    }

    fn fingerprint(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"otto-c2-weapon-limits-v1");
        hasher.update(self.table.source().as_bytes());
        for (name, spec) in self.table.iter() {
            hasher.update(name.as_bytes());
            for value in spec.max_speed {
                hasher.update(&value.to_bits().to_le_bytes());
            }
            if let Some(inacc) = spec.inaccuracy_move {
                for value in inacc {
                    hasher.update(&value.to_bits().to_le_bytes());
                }
            } else {
                hasher.update(&[0u8; 4]);
            }
        }
        *hasher.finalize().as_bytes()
    }
}

fn valid_positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

#[allow(dead_code)]
fn _unused_spec(_: &WeaponSpeedSpec) {}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_analysis::{
        CounterStrafeSample, CrosshairPlacement, DuelSideSummary, EngagementAnalysis,
        EngagementEndReason, HitGroupAnalysis, HitGroupEvent, Quality, ReactionTime, SprayAnalysis,
        TradeAnalysis, UtilityAnalysis, VisibilityTimeline, WinReason,
    };
    use demosight_domain::analysis::BuyType;

    fn player(n: u64) -> PlayerId {
        PlayerId::new(Some(n), None)
    }

    fn round(number: i32, first: i32) -> RoundInfo {
        RoundInfo {
            number,
            start_tick: Some(Tick(first)),
            freeze_end_tick: None,
            end_tick: Tick(first + 640),
            official_end_tick: None,
            winner_team: Team::Terrorist,
            reason: String::new(),
            is_knife_round: false,
        }
    }

    fn empty_result() -> AnalysisResult {
        AnalysisResult {
            schema_version: demosight_analysis::RESULT_SCHEMA_VERSION,
            analysis_format_version: demosight_analysis::ANALYSIS_FORMAT_VERSION,
            tick_rate: 64.0,
            first_tick: Tick::ZERO,
            last_tick: Tick::ZERO,
            player_order: vec![],
            visibility: VisibilityTimeline {
                first_tick: Tick::ZERO,
                player_count: 0,
                tick_count: 0,
                words_per_tick: 0,
                visible_bits: vec![],
                head_bits: vec![],
                chest_bits: vec![],
                smoke_blocked_bits: vec![],
                unknown_bits: vec![],
                ray_count: 0,
                visible_pairs: 0,
            },
            crosshair_placements: vec![],
            reaction_times: vec![],
            counter_strafes: vec![],
            sprays: vec![],
            hit_groups: HitGroupAnalysis::default(),
            engagements: vec![],
            utility: UtilityAnalysis::default(),
            trades: TradeAnalysis::default(),
            economy: demosight_analysis::EconomyAnalysis::default(),
            movement: demosight_analysis::MovementAnalysis::default(),
            diagnostics: vec![],
            compute_count: 0,
            rays_cast: 0,
        }
    }

    fn synthetic_result() -> AnalysisResult {
        let mut r = empty_result();
        r.tick_rate = 64.0;
        r.first_tick = Tick(50);
        r.last_tick = Tick(200);
        let a = player(1);
        let b = player(2);
        r.player_order = vec![a.clone(), b.clone()];
        r.crosshair_placements.push(CrosshairPlacement {
            tick: Tick(130),
            round: 1,
            observer: a.clone(),
            target: b.clone(),
            observer_team: Team::Terrorist,
            target_team: Team::CounterTerrorist,
            angle_deg: Some(2.5),
            angle_raw_deg: Some(2.0),
            aim: None,
            target_dir: None,
            observer_eye: None,
            target_head_anchor: None,
            first_observed: false,
            source: "test".into(),
            quality: Quality::AnchorApprox,
        });
        r.crosshair_placements.push(CrosshairPlacement {
            tick: Tick(132),
            round: 1,
            observer: b.clone(),
            target: a.clone(),
            observer_team: Team::CounterTerrorist,
            target_team: Team::Terrorist,
            angle_deg: Some(3.5),
            angle_raw_deg: None,
            aim: None,
            target_dir: None,
            observer_eye: None,
            target_head_anchor: None,
            first_observed: false,
            source: "test".into(),
            quality: Quality::AnchorApprox,
        });
        r.reaction_times.push(ReactionTime {
            onset_tick: Tick(100),
            shot_tick: Tick(140),
            round: 1,
            observer: a.clone(),
            target: b.clone(),
            reaction_ms: 120.0,
            candidate_target_count: 1,
            ambiguous: false,
            weapon: "ak47".into(),
            source_event_index: 0,
            source: "test".into(),
            quality: Quality::Derived,
        });
        r.counter_strafes.push(CounterStrafeSample {
            tick: Tick(140),
            round: 1,
            player: a.clone(),
            weapon: "ak47".into(),
            scoped: None,
            speed_horizontal: Some(120.0),
            max_accurate_speed: Some(73.0),
            speed_limit: Some(73.0),
            delta: Some(47.0),
            limit_known: true,
            over_limit: Some(true),
            velocity_storage: "Stored".into(),
            source_event_index: 0,
            source: "test".into(),
            quality: Quality::Derived,
        });
        r.sprays.push(SprayAnalysis {
            round: 1,
            shooter: a.clone(),
            weapon: "ak47".into(),
            start_tick: Tick(140),
            end_tick: Tick(180),
            samples: vec![],
            max_abs_delta: Some(4.0),
            mean_abs_delta: None,
            reference_source: None,
            source: "test".into(),
        });
        r.hit_groups.events.push(HitGroupEvent {
            tick: Tick(141),
            round: 1,
            actor: Some(a.clone()),
            target: Some(b.clone()),
            weapon: Some("ak47".into()),
            raw_hitgroup: Some(1),
            dmg_health: Some(100),
            dmg_armor: Some(0),
            health_pre: Some(100),
            health_post: Some(0),
            source_event_index: 0,
            quality: Quality::ExactRaw,
        });
        let side_a = DuelSideSummary {
            first_seen_tick: Some(Tick(100)),
            first_mutual_seen_tick: Some(Tick(100)),
            first_shot_tick: Some(Tick(140)),
            first_damage_tick: Some(Tick(142)),
            first_shot_under_limit: Some(false),
            crosshair_angle_deg: Some(2.5),
            reaction_ms: Some(120.0),
            evidence_event_indices: vec![1],
        };
        let mut side_b = side_a.clone();
        side_b.crosshair_angle_deg = Some(3.5);
        side_b.reaction_ms = Some(180.0);
        r.engagements.push(EngagementAnalysis {
            round: 1,
            player_a: a.clone(),
            player_b: b.clone(),
            team_a: Team::Terrorist,
            team_b: Team::CounterTerrorist,
            start_tick: Tick(100),
            end_tick: Tick(160),
            end_reason: EngagementEndReason::Death,
            winner: Some(a.clone()),
            primary_reason: WinReason::FirstDamage,
            side_a,
            side_b,
            evidence_event_indices: vec![1],
            alternatives: vec![],
            confidence: 0.8,
            ambiguous: false,
        });
        r.utility.blinds.push(demosight_analysis::BlindEventRecord {
            tick: Tick(110),
            round: 1,
            thrower: Some(b.clone()),
            victim: Some(a.clone()),
            thrower_team: Team::CounterTerrorist,
            victim_team: Team::Terrorist,
            relation: "enemy_blinded".into(),
            duration_seconds_raw: 1.5,
            duration_ticks_derived: 96.0,
            source_event_index: 0,
            source: "test".into(),
            quality: Quality::ExactRaw,
        });
        r.utility
            .smoke_blocks
            .push(demosight_analysis::SmokeBlockRecord {
                smoke_index: 0,
                start_tick: Tick(120),
                end_tick: Tick(130),
                position: WorldPoint::new(12.0, 34.0, 5.0),
                blocked_pair_ticks: 2,
                exposed_seconds: 0.25,
                quality: Quality::SphereApprox,
            });
        r.utility.fire_damages.push(FireDamageRecord {
            round: 1,
            victim: Some(b.clone()),
            attacker: Some(a.clone()),
            fire_record_index: None,
            event_count: 2,
            sum_dmg_health: 20,
            sum_dmg_armor: 0,
            source_event_indices: vec![],
            quality: Quality::Derived,
        });
        r.trades.records.push(demosight_analysis::TradeRecord {
            tick: Tick(150),
            round: 1,
            victim: Some(b.clone()),
            killer: Some(a.clone()),
            revenger: Some(a.clone()),
            traded_victim: Some(b.clone()),
            victim_traded: true,
            is_trade: true,
            traded_death_tick: Some(Tick(140)),
            trade_delay_ticks: Some(10),
            trade_delay_ms: Some(156.25),
            source_event_index: 2,
            source: "test".into(),
            quality: Quality::Derived,
        });
        r.economy
            .decisions
            .push(demosight_analysis::EconomyDecision {
                round_num: 1,
                side: Team::Terrorist,
                equipment_value: 5000,
                raw_buy_type: "force".into(),
                normalized_buy_type: BuyType::Force,
                recomputed_buy_type: BuyType::Force,
                matches_economy_rules: true,
                n_players: 5,
                source: "test".into(),
            });
        r.movement.grid_size = 256.0;
        for (series, x) in [
            (&mut r.movement.standing, 10.0_f32),
            (&mut r.movement.deaths, 20.0_f32),
            (&mut r.movement.shots, 30.0_f32),
        ] {
            series.samples.push(demosight_analysis::PositionSample {
                tick: Tick(125),
                round: 1,
                player: a.clone(),
                team: Team::Terrorist,
                position: WorldPoint::new(x, 40.0, 5.0),
                cell_x: 0,
                cell_y: 0,
                source_event_index: None,
            });
        }
        r
    }

    #[test]
    fn numeric_summary_computes_median_and_p95() {
        let mut values = vec![1.0, 2.0, 3.0, 4.0, 5.0, f64::NAN, f64::INFINITY];
        let summary = numeric_summary(&mut values).unwrap();
        assert_eq!(summary.count, 5);
        assert_eq!(summary.min, 1.0);
        assert_eq!(summary.max, 5.0);
        assert_eq!(summary.mean, 3.0);
        assert_eq!(summary.median, 3.0);
        assert!((summary.p95 - 4.8).abs() < 1e-9);
    }

    #[test]
    fn histogram_boundaries_assign_high_edge_to_last_bin() {
        let bins = histogram_counts(&[0.0, 1.0, 2.0, 3.0, 4.0], 4);
        assert_eq!(bins.len(), 4);
        assert_eq!(bins.iter().map(|b| b.count).sum::<usize>(), 5);
        assert_eq!(bins[3].count, 2);
    }

    #[test]
    fn engagement_jump_clamps_to_round_start() {
        let (tick, clamped) = engagement_jump_tick(Tick(110), Tick(100), Tick(0), 64.0);
        assert_eq!(tick, Tick(100));
        assert!(clamped);
        let (tick, clamped) = engagement_jump_tick(Tick(400), Tick(100), Tick(0), 64.0);
        assert_eq!(tick, Tick(208));
        assert!(!clamped);
    }

    #[test]
    fn engagement_jump_uses_domain_roundtrip() {
        let (tick, _) = engagement_jump_tick(Tick(1000), Tick(0), Tick(0), 128.0);
        assert_eq!(tick, Tick(616));
    }

    #[test]
    fn realtime_query_before_during_after_and_side_swap() {
        let result = synthetic_result();
        let index = RealtimeIndex::build(&result);
        let a = player(1);
        let b = player(2);
        assert!(index.query(&result, &a, Tick(99)).is_none());
        let active = index.query(&result, &a, Tick(150)).expect("active");
        assert_eq!(active.opponent, b);
        assert_eq!(active.reaction_ms, Some(120.0));
        assert_eq!(active.crosshair_angle_deg, Some(2.5));
        let shot = active.last_shot.expect("shot");
        assert_eq!(shot.tick, Tick(140));
        assert!((shot.age_seconds - 0.15625).abs() < 1e-6);
        assert_eq!(shot.over_limit, Some(true));
        let reverse = index.query(&result, &b, Tick(150)).expect("active b");
        assert_eq!(reverse.opponent, a);
        assert_eq!(reverse.reaction_ms, Some(180.0));
        assert_eq!(reverse.crosshair_angle_deg, Some(3.5));
        assert!(index.query(&result, &a, Tick(161)).is_none());
    }

    #[test]
    fn realtime_missing_fields_stay_none() {
        let result = synthetic_result();
        let index = RealtimeIndex::build(&result);
        let a = player(1);
        let active = index.query(&result, &a, Tick(120)).expect("active");
        assert!(active.last_shot.is_none());
        assert!(active.crosshair_angle_deg.is_none());
        let empty = empty_result();
        let index = RealtimeIndex::build(&empty);
        assert!(index.query(&empty, &a, Tick(100)).is_none());
    }

    #[test]
    fn filters_intersect_buckets_and_preserve_catalog() {
        let result = Arc::new(synthetic_result());
        let players = vec![player(1), player(2)];
        let weapons = vec!["ak47".to_string()];
        let grid = GridLocation {
            cell_x: 0,
            cell_y: 0,
        };
        let mut entries = Vec::new();
        let mut push = |series, round, tick, player_idx, weapon, grid, numeric| {
            entries.push(CatalogEntry {
                series,
                source: CatalogSource::Crosshair(0),
                round,
                tick,
                player: player_idx,
                opponent: player_idx.map(|p| 1 - p),
                weapon,
                grid,
                numeric,
                unit: series.unit(),
                outcome: None,
                quality: Some(Quality::Derived),
                detail: None,
                jump: None,
                jump_disabled_reason: None,
                position: None,
            });
        };
        push(
            MetricSeries::Reaction,
            Some(1),
            Some(Tick(140)),
            Some(0),
            Some(0),
            None,
            Some(120.0),
        );
        push(
            MetricSeries::Crosshair,
            Some(1),
            Some(Tick(130)),
            Some(0),
            None,
            Some(grid),
            Some(2.5),
        );
        push(
            MetricSeries::UtilitySmoke,
            Some(1),
            Some(Tick(120)),
            None,
            None,
            Some(grid),
            Some(0.25),
        );
        push(
            MetricSeries::Economy,
            Some(1),
            None,
            Some(1),
            None,
            None,
            Some(1.0),
        );
        let mut filter_index = FilterIndex::default();
        for (i, e) in entries.iter().enumerate() {
            if let Some(p) = e.player {
                filter_index.player.entry(p).or_default().push(i);
            }
            if let Some(r) = e.round {
                filter_index.round.entry(r).or_default().push(i);
            }
            if let Some(w) = e.weapon {
                filter_index.weapon.entry(w).or_default().push(i);
            }
            if let Some(g) = e.grid {
                filter_index.location.entry(g).or_default().push(i);
            }
            if let Some(o) = e.opponent {
                filter_index.opponent.entry(o).or_default().push(i);
            }
        }
        let catalog = AnalysisCatalog {
            result,
            players,
            player_names: vec!["a".into(), "b".into()],
            weapons,
            entries,
            engagement_rows: vec![],
            heat_samples: vec![],
            realtime: RealtimeIndex::build(&synthetic_result()),
            filter_index,
            rounds: vec![round(1, 100)],
            tick_rate: 64.0,
            map_name: "de_test".into(),
            demo_name: "test.dem".into(),
            config_grid_size: 256.0,
            catalog_build_ms: 0.0,
        };
        let before = catalog.entries.clone();
        let all = filter_and_summarize(&catalog, &AnalysisFilter::default());
        assert_eq!(all.summaries.len(), 14);
        assert_eq!(
            all.summaries.iter().map(|s| s.total).sum::<usize>(),
            catalog.entries.len()
        );
        let f = AnalysisFilter {
            player: Some(0),
            round: Some(1),
            weapon: Some(0),
            ..AnalysisFilter::default()
        };
        let out = filter_and_summarize(&catalog, &f);
        assert_eq!(out.entry_indices, vec![0]);
        assert!(
            out.excluded_missing
                .iter()
                .any(|(d, n)| *d == FilterDimension::Weapon && *n == 3)
        );
        assert_eq!(catalog.entries, before);
        let none = filter_and_summarize(
            &catalog,
            &AnalysisFilter {
                location: Some(GridLocation {
                    cell_x: 99,
                    cell_y: 99,
                }),
                ..AnalysisFilter::default()
            },
        );
        assert!(none.entry_indices.is_empty());
        assert_eq!(none.summaries.len(), 14);
    }

    #[test]
    fn weapon_limit_provider_handles_modes_and_fingerprint() {
        let table = WeaponSpeedTable::from_specs(
            vec![
                WeaponSpeedSpec {
                    name: "weapon_ak47".into(),
                    max_speed: [215.0, 0.0],
                    inaccuracy_move: None,
                    base: None,
                },
                WeaponSpeedSpec {
                    name: "awp".into(),
                    max_speed: [200.0, 100.0],
                    inaccuracy_move: None,
                    base: None,
                },
            ],
            "test",
        );
        let provider = WeaponSpeedLimitProvider::new(table);
        use demosight_analysis::WeaponLimitProvider;
        assert_eq!(provider.lookup("ak47", false), Some(215.0));
        assert_eq!(provider.lookup("weapon_awp", true), Some(100.0));
        assert_eq!(provider.lookup("awp", false), Some(200.0));
        assert_eq!(provider.lookup("unknown", false), None);
        assert_eq!(provider.fingerprint(), provider.fingerprint());
        assert_eq!(provider.source_label(), "test");
    }
}
