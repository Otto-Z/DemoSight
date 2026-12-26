//! Analysis background state, lifecycle wiring, heatmap layers, and route comparison state.

use crate::analysis_data::{
    AnalysisCatalog, AnalysisFilter, MetricSeries, WeaponSpeedLimitProvider,
    build_analysis_catalog, filter_and_summarize,
};
use crate::analysis_route::{RouteCompareError, RouteRole, RouteSource};
use crate::app::{BackgroundMsg, DemoSightApp};
use crate::errors::LoadError;
use crate::loading::{LoadState, SessionId};
use demosight_analysis::{
    AnalysisCacheStatus, AnalysisConfig, AnalysisJob, AnalysisProgress, AnalysisResult,
    AnalysisRunResult, AnalysisSource,
};
use demosight_demo::DemoDocument;
use demosight_domain::raycast::{Bvh, Triangle};
use demosight_domain::{PlayerId, RoundInfo};
use demosight_map2d::{HeatmapInput, HeatmapKind, HeatmapLayer, HeatmapPoint};
use std::sync::Arc;
use std::time::Instant;

pub const HEATMAP_CELL_SIZE: f32 = 256.0;
pub const HEATMAP_MAX_CELLS: usize = 2048;
pub const ROUTE_STEP_SECONDS: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnalysisPhase {
    #[default]
    Idle,
    WaitingForMap,
    Running,
    BuildingCatalog,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeatmapSelection {
    pub standing: bool,
    pub death: bool,
    pub shot: bool,
}

impl HeatmapSelection {
    pub fn any(self) -> bool {
        self.standing || self.death || self.shot
    }

    pub fn kinds(self) -> Vec<HeatmapKind> {
        let mut out = Vec::new();
        if self.standing {
            out.push(HeatmapKind::Standing);
        }
        if self.death {
            out.push(HeatmapKind::Death);
        }
        if self.shot {
            out.push(HeatmapKind::Shot);
        }
        out
    }
}

#[derive(Clone)]
pub struct RouteDemoLoaded {
    pub doc: Arc<DemoDocument>,
    pub map_name: String,
    pub demo_hash: String,
    pub file_name: String,
    pub players: Vec<PlayerId>,
    pub player_names: Vec<String>,
    pub rounds: Vec<RoundInfo>,
}

#[derive(Default)]
pub struct RouteCompareState {
    pub load_generation: u64,
    pub loading: bool,
    pub secondary: Option<Arc<RouteDemoLoaded>>,
    pub selected_round: Option<i32>,
    pub primary_player: Option<PlayerId>,
    pub secondary_player: Option<PlayerId>,
    pub time_seconds: f64,
    pub comparison: Option<crate::analysis_route::RouteComparison>,
    pub error: Option<String>,
    pub secondary_input: String,
}

#[derive(Default)]
pub struct AnalysisUiState {
    pub generation: u64,
    pub session_id: Option<SessionId>,
    pub phase: AnalysisPhase,
    pub progress: Option<AnalysisProgress>,
    pub result: Option<Arc<AnalysisResult>>,
    pub catalog: Option<Arc<AnalysisCatalog>>,
    pub cache_status: Option<AnalysisCacheStatus>,
    pub compute_count: u32,
    pub worker_thread: Option<String>,
    pub total_ms: u128,
    pub diagnostics: Vec<String>,
    pub job: Option<AnalysisJob>,
    pub filter: AnalysisFilter,
    pub selected_series: Option<MetricSeries>,
    pub selected_engagement: Option<usize>,
    pub heatmap_kinds: HeatmapSelection,
    pub show_realtime: bool,
    pub route_compare: RouteCompareState,
    pub export_status: Option<String>,
    pub last_filter_ms: Option<f64>,
    pub last_catalog_build_ms: Option<f64>,
    pub started_generation: bool,
    pub filter_result: Option<crate::analysis_data::FilterResult>,
}

fn domain_bvh(collision: &demosight_assets::collision::CollisionScene) -> Bvh {
    let mut triangles = Vec::new();
    for (index, tri) in collision.triangles.iter().enumerate() {
        let solid = collision
            .triangle_attributes
            .get(index)
            .and_then(|attr| collision.attributes.get(*attr as usize))
            .is_none_or(|attr| attr.solid);
        let mut vertices = [[0.0_f32; 3]; 3];
        let mut valid = true;
        for (i, idx) in tri.iter().enumerate() {
            match collision.vertices.get(*idx as usize) {
                Some(v) if v.iter().all(|x| x.is_finite()) => vertices[i] = *v,
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if valid {
            triangles.push(Triangle {
                vertices,
                attribute_index: collision
                    .triangle_attributes
                    .get(index)
                    .copied()
                    .unwrap_or(0),
                solid,
            });
        }
    }
    Bvh::from_triangles(triangles)
}

impl DemoSightApp {
    /// Cancel any active analysis job and clear analysis state. Called on demo switch/close.
    pub fn reset_analysis_for_new_session(&mut self, session_id: SessionId) {
        if let Some(job) = self.analysis.job.take() {
            job.cancel();
        }
        self.analysis.generation = self.analysis.generation.wrapping_add(1);
        self.analysis.session_id = Some(session_id);
        self.analysis.phase = AnalysisPhase::WaitingForMap;
        self.analysis.progress = None;
        self.analysis.result = None;
        self.analysis.catalog = None;
        self.analysis.filter_result = None;
        self.analysis.cache_status = None;
        self.analysis.compute_count = 0;
        self.analysis.worker_thread = None;
        self.analysis.total_ms = 0;
        self.analysis.diagnostics.clear();
        self.analysis.selected_series = None;
        self.analysis.selected_engagement = None;
        self.analysis.last_filter_ms = None;
        self.analysis.last_catalog_build_ms = None;
        self.analysis.export_status = None;
        self.analysis.started_generation = false;
        self.analysis.route_compare.secondary = None;
        self.analysis.route_compare.comparison = None;
        self.analysis.route_compare.error = None;
        self.analysis.route_compare.loading = false;
        self.analysis.route_compare.load_generation =
            self.analysis.route_compare.load_generation.wrapping_add(1);
    }

    /// Start C1 analysis once the current demo/map collision state is settled.
    pub fn maybe_start_analysis(&mut self) {
        if self.analysis.started_generation {
            return;
        }
        let Some(demo) = self.demo.as_ref() else {
            return;
        };
        let session_id = demo.session_id;
        let doc = Arc::clone(&demo.doc);
        let map_name = demo.map_name.clone();
        let cache_context = doc.analysis_cache_context();
        if self.analysis.session_id != Some(session_id) {
            self.reset_analysis_for_new_session(session_id);
        }
        match self.loading.state() {
            LoadState::Parsing { .. } | LoadState::LoadingMap { .. } | LoadState::Idle => return,
            LoadState::Ready { .. } | LoadState::Failed { .. } => {}
        }
        self.analysis.started_generation = true;
        self.analysis.generation = self.analysis.generation.wrapping_add(1);
        let generation = self.analysis.generation;
        self.analysis.phase = AnalysisPhase::Running;
        self.analysis.diagnostics.clear();
        self.analysis.result = None;
        self.analysis.catalog = None;
        if let Some(job) = self.analysis.job.take() {
            job.cancel();
        }
        let collision = self.map.as_ref().and_then(|m| {
            m.collision_bvh
                .as_ref()
                .map(|b| Arc::new(b.as_domain().clone()))
                .or_else(|| {
                    (!m.scene.collision.is_empty())
                        .then(|| Arc::new(domain_bvh(&m.scene.collision)))
                })
        });
        let limits = if self.weapon_speed_loaded {
            Arc::new(WeaponSpeedLimitProvider::new(
                self.weapon_speed_table.clone(),
            )) as Arc<dyn demosight_analysis::WeaponLimitProvider>
        } else {
            Arc::new(demosight_analysis::config::UnknownWeaponLimits)
                as Arc<dyn demosight_analysis::WeaponLimitProvider>
        };
        let source = AnalysisSource::from_document(doc, collision, limits, None, cache_context);
        let job = demosight_analysis::spawn_analysis(source, AnalysisConfig::default());
        self.analysis.job = Some(job);
        let _ = (generation, map_name);
    }

    /// Poll the C1 job, forward progress, and build the catalog off the UI thread on completion.
    pub fn poll_analysis(&mut self) {
        let Some(session_id) = self.demo.as_ref().map(|d| d.session_id) else {
            return;
        };
        let Some(job) = self.analysis.job.as_ref() else {
            return;
        };
        while let Ok(progress) = job.progress_rx.try_recv() {
            self.analysis.progress = Some(progress);
        }
        let result = job.result_rx.try_recv();
        if let Ok(run) = result {
            let generation = self.analysis.generation;
            self.handle_analysis_run_result(generation, session_id, run);
        }
    }

    pub fn handle_analysis_run_result(
        &mut self,
        generation: u64,
        session_id: SessionId,
        run: AnalysisRunResult,
    ) {
        if generation != self.analysis.generation || self.analysis.session_id != Some(session_id) {
            return;
        }
        self.analysis.cache_status = Some(run.cache_status);
        self.analysis.compute_count = run.compute_count;
        self.analysis.worker_thread = run.worker_thread.clone();
        self.analysis.total_ms = run.total_ms;
        tracing::info!(
            total_ms = run.total_ms,
            rays = run.rays_cast,
            status = ?run.cache_status,
            "analysis run finished"
        );
        match run.result {
            Ok(result) => {
                self.analysis.result = Some(Arc::new(result));
                self.analysis.phase = AnalysisPhase::BuildingCatalog;
                let result_arc = Arc::clone(self.analysis.result.as_ref().unwrap());
                let Some(demo) = self.demo.as_ref() else {
                    return;
                };
                let doc = Arc::clone(&demo.doc);
                let map_name = demo.map_name.clone();
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let started = Instant::now();
                    let catalog =
                        build_analysis_catalog(&crate::analysis_data::CatalogBuildInput {
                            doc: &doc,
                            result: Arc::clone(&result_arc),
                            map_name: &map_name,
                        });
                    let build_ms = started.elapsed().as_secs_f64() * 1000.0;
                    let _ = tx.send(BackgroundMsg::AnalysisCatalog {
                        generation,
                        session_id,
                        result: Ok(Box::new((catalog, build_ms))),
                    });
                });
            }
            Err(error) => {
                self.analysis.phase = AnalysisPhase::Failed;
                self.analysis
                    .diagnostics
                    .push(format!("分析失败：{error:?}"));
            }
        }
    }

    pub fn handle_route_demo_loaded(
        &mut self,
        generation: u64,
        primary_session: SessionId,
        result: Result<RouteDemoLoaded, LoadError>,
    ) {
        if generation != self.analysis.route_compare.load_generation {
            return;
        }
        if self.demo.as_ref().map(|d| d.session_id) != Some(primary_session) {
            return;
        }
        self.analysis.route_compare.loading = false;
        match result {
            Ok(loaded) => {
                let loaded = Arc::new(loaded);
                self.analysis.route_compare.secondary_player = loaded.players.first().cloned();
                self.analysis.route_compare.selected_round =
                    loaded.rounds.first().map(|r| r.number).or_else(|| {
                        self.demo
                            .as_ref()
                            .and_then(|d| d.doc.rounds().first().map(|r| r.number))
                    });
                if self.analysis.route_compare.primary_player.is_none() {
                    self.analysis.route_compare.primary_player = self.selected_player.clone();
                }
                self.analysis.route_compare.secondary = Some(loaded);
                self.analysis.route_compare.error = None;
                self.rebuild_route_comparison();
            }
            Err(error) => {
                self.analysis.route_compare.error = Some(error.user_message);
            }
        }
    }

    pub fn rebuild_route_comparison(&mut self) {
        let Some(primary_demo) = self.demo.as_ref() else {
            return;
        };
        let Some(secondary) = self.analysis.route_compare.secondary.clone() else {
            return;
        };
        let primary_player = self
            .analysis
            .route_compare
            .primary_player
            .clone()
            .or_else(|| self.selected_player.clone());
        let Some(primary_player) = primary_player else {
            self.analysis.route_compare.error = Some("主回放没有可选球员".into());
            return;
        };
        let Some(secondary_player) = self.analysis.route_compare.secondary_player.clone() else {
            self.analysis.route_compare.error = Some("对比回放没有可选球员".into());
            return;
        };
        let Some(round_num) = self.analysis.route_compare.selected_round else {
            self.analysis.route_compare.error = Some("请选择回合".into());
            return;
        };
        let Some(primary_round) = primary_demo
            .doc
            .rounds()
            .iter()
            .find(|r| r.number == round_num)
        else {
            self.analysis.route_compare.error = Some(format!("主回放缺少回合 {round_num}"));
            return;
        };
        let Some(secondary_round) = secondary.rounds.iter().find(|r| r.number == round_num) else {
            self.analysis.route_compare.error = Some(format!("对比回放缺少回合 {round_num}"));
            return;
        };
        let primary_name = primary_demo
            .doc
            .players()
            .iter()
            .find(|p| p.id == primary_player)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| primary_player.display_key());
        let secondary_name = secondary
            .players
            .iter()
            .enumerate()
            .find(|(_, id)| **id == secondary_player)
            .and_then(|(i, _)| secondary.player_names.get(i).cloned())
            .unwrap_or_else(|| secondary_player.display_key());
        let result = crate::analysis_route::compare_routes(
            RouteSource {
                role: RouteRole::Primary,
                map_name: &primary_demo.map_name,
                tick_store: primary_demo.doc.tick_store(),
                round: primary_round,
                player: &primary_player,
                player_name: &primary_name,
            },
            RouteSource {
                role: RouteRole::Secondary,
                map_name: &secondary.map_name,
                tick_store: secondary.doc.tick_store(),
                round: secondary_round,
                player: &secondary_player,
                player_name: &secondary_name,
            },
            ROUTE_STEP_SECONDS,
        );
        match result {
            Ok(comparison) => {
                self.analysis.route_compare.time_seconds = self
                    .analysis
                    .route_compare
                    .time_seconds
                    .min(comparison.duration_seconds)
                    .max(0.0);
                self.analysis.route_compare.error = None;
                self.analysis.route_compare.comparison = Some(comparison);
            }
            Err(error) => {
                self.analysis.route_compare.comparison = None;
                self.analysis.route_compare.error = Some(match &error {
                    RouteCompareError::MapMismatch { primary, secondary } => {
                        format!("地图不一致（{primary} vs {secondary}），不画世界空间叠加")
                    }
                    RouteCompareError::RoundMissing { role, round } => {
                        format!("{role:?} 缺少回合 {round}")
                    }
                    RouteCompareError::PlayerMissing { role, player } => {
                        format!("{role:?} 缺少球员 {}", player.display_key())
                    }
                    RouteCompareError::InvalidStep => "无效的路线步长".into(),
                });
            }
        }
    }

    pub fn heatmap_layers(&self) -> Vec<HeatmapLayer> {
        let Some(catalog) = self.analysis.catalog.as_ref() else {
            return Vec::new();
        };
        let mut layers = Vec::new();
        for kind in self.analysis.heatmap_kinds.kinds() {
            let points: Vec<HeatmapPoint> = catalog
                .heat_samples
                .iter()
                .filter(|s| s.kind == kind)
                .filter(|s| {
                    self.analysis
                        .filter
                        .player
                        .is_none_or(|p| s.player == Some(p))
                        && self
                            .analysis
                            .filter
                            .round
                            .is_none_or(|r| s.round == Some(r))
                        && self
                            .analysis
                            .filter
                            .weapon
                            .is_none_or(|w| s.weapon == Some(w))
                })
                .map(|sample| HeatmapPoint {
                    position: sample.position,
                    weight: sample.weight,
                })
                .collect();
            layers.push(demosight_map2d::build_heatmap_layer(&HeatmapInput {
                projection: &self.projection,
                points: &points,
                kind,
                cell_size: HEATMAP_CELL_SIZE,
                floor: self.floor,
                bands: &self.bands,
                max_cells: HEATMAP_MAX_CELLS,
            }));
        }
        layers
    }

    pub fn refresh_analysis_filter(&mut self) {
        let Some(catalog) = self.analysis.catalog.as_ref().cloned() else {
            self.analysis.filter_result = None;
            return;
        };
        let started = Instant::now();
        let result = filter_and_summarize(&catalog, &self.analysis.filter);
        self.analysis.last_filter_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
        self.analysis.filter_result = Some(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heatmap_selection_maps_to_kinds() {
        let selection = HeatmapSelection {
            standing: true,
            death: false,
            shot: true,
        };
        assert_eq!(
            selection.kinds(),
            vec![HeatmapKind::Standing, HeatmapKind::Shot]
        );
        assert!(selection.any());
        assert!(!HeatmapSelection::default().any());
    }

    #[test]
    fn analysis_phase_default_is_idle() {
        assert_eq!(AnalysisPhase::default(), AnalysisPhase::Idle);
    }
}
