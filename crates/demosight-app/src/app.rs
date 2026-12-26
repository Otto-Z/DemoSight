//! Application state and background loading for DemoSight.

use crate::audio_cursor::AudioCueCursor;
use crate::body_pose::{self, Motion};
use crate::camera_settings::{CameraSettings, load_camera_settings, save_camera_settings};
use crate::errors::{LoadError, build_diagnostic};
use crate::five_view::{FiveViewState, FiveViewTeam};
use crate::grenade_index::GrenadeIndex;
use crate::input_panel_data::{InputPanelCache, InputPanelModel, build_input_panel_model};
use crate::loading::{InFlightMapLoads, LoadState, MapCacheKey, MapIdentity, SessionId};
use crate::render_settings::{RenderSettings, load_render_settings, save_render_settings};
use crate::state::{LoadingCoordinator, MapPayloadCache};
use crate::viewmodel::{WeaponActions, body_action, first_person_clip};
use crate::weapon_data::load_weapon_speed_table;
use demosight_assets::resource::MapSceneSummary;
use demosight_assets::sound::{SoundBank, SoundBankReport};
use demosight_assets::{AssetCache, Cs2Install, Vfs};
use demosight_audio::mixer::GameAudioEngine;
use demosight_audio::timeline::AudioTimeline;
use demosight_demo::DemoDocument;
use demosight_demo::tickstore::PlayerTickState;
use demosight_domain::*;
use demosight_map2d::*;
use demosight_playback::*;
use demosight_render3d::*;
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Split,
    Map2d,
    View3d,
    Inspector,
    Analysis,
}

pub struct LoadedDemo {
    pub session_id: SessionId,
    pub map_identity: MapIdentity,
    pub doc: Arc<DemoDocument>,
    pub map_name: String,
    pub bands: Vec<FloorBand>,
    pub bounds: MapBounds,
    pub diagnostics: Vec<Diagnostic>,
    pub demo_hash: String,
}

pub struct LoadedMap {
    pub scene: Arc<MapSceneSummary>,
    /// Ray-cast tree over `scene.collision`, built once on the loader thread because it is far
    /// too expensive to rebuild while playing. `None` when the map has no collision data.
    pub collision_bvh: Option<Arc<demosight_render3d::Bvh>>,
    pub diagnostics: Vec<Diagnostic>,
    pub ct_glb: Option<Vec<u8>>,
    pub t_glb: Option<Vec<u8>>,
    pub animation: Option<Arc<demosight_assets::animation::AnimationLibrary>>,
    pub load_ms: u64,
    /// Team-specific model selections and fallback diagnostics (CT/T each own a set).
    pub ct_model: demosight_assets::model::ModelSelection,
    pub t_model: demosight_assets::model::ModelSelection,
    /// D2 per-player model plan (team fallback with diagnostics; public demos have no personal path).
    pub model_plan: demosight_assets::model::ModelPlan,
}

/// How a weapon is held: see `demosight_assets::weapons::WeaponModel`.
pub struct HeldWeapon {
    pub grip: demosight_assets::animation::Affine3,
    pub skeleton: Option<demosight_assets::animation::ModelSkeleton>,
    pub clips: demosight_assets::weapons::FirstPersonClips,
}

/// One CPU-prepared weapon or arm model waiting for its turn to upload to the GPU.
pub(crate) enum PendingModelUpload {
    Weapon {
        session_id: SessionId,
        model_id: String,
        prepared: Box<demosight_render3d::PreparedAgentModel>,
        held: Box<HeldWeapon>,
    },
    FirstPersonArm {
        session_id: SessionId,
        model_id: String,
        prepared: Box<demosight_render3d::PreparedAgentModel>,
        skeleton: demosight_assets::animation::ModelSkeleton,
    },
}

impl PendingModelUpload {
    fn session_id(&self) -> SessionId {
        match self {
            Self::Weapon { session_id, .. } | Self::FirstPersonArm { session_id, .. } => {
                *session_id
            }
        }
    }
}

fn take_next_pending_upload(
    queue: &mut std::collections::VecDeque<PendingModelUpload>,
    active: Option<SessionId>,
) -> Option<PendingModelUpload> {
    let active = active?;
    while let Some(item) = queue.pop_front() {
        if item.session_id() == active {
            return Some(item);
        }
    }
    None
}

pub enum BackgroundMsg {
    Demo {
        session_id: SessionId,
        result: Result<LoadedDemo, LoadError>,
    },
    DemoProgress {
        session_id: SessionId,
        progress: demosight_demo::LoadProgress,
    },
    Map {
        session_id: SessionId,
        map_identity: MapIdentity,
        result: Result<LoadedMap, LoadError>,
    },
    FirstPersonArms {
        session_id: SessionId,
        skeleton: demosight_assets::animation::NmSkeleton,
        /// Model id, CPU-prepared GLB, and skeleton of each team's arms.
        arms: Vec<(
            String,
            Box<demosight_render3d::PreparedAgentModel>,
            demosight_assets::animation::ModelSkeleton,
        )>,
    },
    WeaponModel {
        session_id: SessionId,
        model_id: String,
        prepared: Box<demosight_render3d::PreparedAgentModel>,
        held: Box<HeldWeapon>,
    },
    Audio {
        session_id: SessionId,
        result: Result<AudioRuntimeData, String>,
    },
    LibraryScan(crate::demo_library::LibraryScanResult),
    AnalysisCatalog {
        generation: u64,
        session_id: SessionId,
        result: Result<Box<(crate::analysis_data::AnalysisCatalog, f64)>, String>,
    },
    RouteDemo {
        generation: u64,
        primary_session: SessionId,
        result: Result<crate::analysis_ui::RouteDemoLoaded, LoadError>,
    },
}

pub struct AudioRuntimeData {
    pub timeline: Arc<AudioTimeline>,
    pub bank: Arc<SoundBank>,
    pub report: crate::audio_scene::AudioSceneReport,
    pub bank_report: SoundBankReport,
    pub voice_available: bool,
    pub diagnostics: Vec<String>,
}

#[derive(Default)]
pub struct AudioRuntime {
    pub timeline: Option<Arc<AudioTimeline>>,
    pub bank: Option<Arc<SoundBank>>,
    pub report: Option<crate::audio_scene::AudioSceneReport>,
    pub bank_report: Option<SoundBankReport>,
    pub diagnostics: Vec<String>,
    pub voice_available: bool,
}

pub struct DemoSightApp {
    pub settings: demosight_platform::AppSettings,
    pub settings_diag: Option<Diagnostic>,
    pub demo: Option<LoadedDemo>,
    pub map: Option<LoadedMap>,
    /// Session/state-machine authority for all open/retry/map-load operations.
    pub loading: LoadingCoordinator,
    pub map_cache: MapPayloadCache<LoadedMap>,
    pub in_flight_maps: InFlightMapLoads,
    /// Compatibility mirrors derived from `loading.state()` for existing view code.
    pub loading_demo: bool,
    pub loading_progress: f32,
    pub loading_stage: String,
    pub loading_map: bool,
    pub status: String,
    pub error: Option<String>,
    pub error_detail: Option<LoadError>,
    pub view_mode: ViewMode,
    pub clock: PlaybackClock,
    pub shortcut_map: ShortcutMap,
    pub a2_settings: crate::settings::A2Settings,
    pub a2_settings_diag: Option<String>,
    pub shortcut_capture: Option<ShortcutAction>,
    pub frame_limit: crate::settings::FrameLimitSettings,
    pub live_monitor_refresh_rate: Option<f32>,
    pub show_recent: bool,
    pub selected_player: Option<PlayerId>,
    pub selected_event: Option<usize>,
    pub projection: MapProjection,
    pub visibility: LayerVisibility,
    pub bands: Vec<FloorBand>,
    pub floor: Option<usize>,
    pub follow_selected: bool,
    pub camera_mode: CameraMode,
    pub camera_settings: CameraSettings,
    pub camera_settings_diag: Option<Diagnostic>,
    pub render_settings: RenderSettings,
    pub render_settings_diag: Option<Diagnostic>,
    pub camera_last_dt: f32,
    pub show_settings: bool,
    pub show_help: bool,
    pub show_picker: bool,
    pub show_perf_panel: bool,
    pub picker_path: String,
    pub picker_candidates: Vec<String>,
    pub last_frame: Instant,
    pub frame_times: std::collections::VecDeque<f32>,
    frame_times_sum_ms: f64,
    last_fg_poll: Option<Instant>,
    last_monitors_poll: Option<Instant>,
    last_sent_muted: std::collections::BTreeSet<String>,
    pub fps: f32,
    pub render3d: Option<Render3d>,
    pub wgpu_state: Option<egui_wgpu::RenderState>,
    pub texture_id: Option<egui::TextureId>,
    pub floorplan_texture: Option<egui::TextureId>,
    pub floorplan_uploaded: bool,
    pub radar_texture: Option<egui::TextureId>,
    pub radar_uploaded: bool,
    pub viewport_size: [u32; 2],
    pub viewport_textures: [Option<egui::TextureId>; demosight_render3d::FIVE_VIEW_COUNT],
    pub five_view: FiveViewState,
    pub five_view_snapshots_tick: f64,
    pub five_view_last_small_render: [Option<Instant>; demosight_render3d::FIVE_VIEW_COUNT],
    pub five_view_last_click_at: Option<Instant>,
    pub five_view_swap_latency_ms: Option<f64>,
    pub last_tick: Tick,
    /// Last fractional tick projected into scene actors; invalidated on seek/preview.
    pub last_scene_tick: f64,
    pub map_upload_pending: bool,
    pub rx: Receiver<BackgroundMsg>,
    pub tx: Sender<BackgroundMsg>,
    pub cache: AssetCache,
    pub install: Option<Cs2Install>,
    pub demo_load_ms: Option<u64>,
    pub map_load_ms: Option<u64>,
    pub current_players: Vec<PlayerSnapshot>,
    pub last_uploaded_map: Option<String>,
    pub trail_ticks: i32,
    pub pending_seek_tick: Option<i32>,
    pub had_initial_seek: bool,
    pub audio: GameAudioEngine,
    pub audio_runtime: AudioRuntime,
    pub audio_settings: crate::audio_settings::AudioSettings,
    pub audio_settings_diag: Option<String>,
    pub audio_listener: demosight_audio::spatial::ListenerPose,
    pub animation: Option<Arc<demosight_assets::animation::AnimationLibrary>>,
    /// D2 on-demand animation cache (skeleton once + only demanded clips).
    pub animation_cache: demosight_assets::animation::AnimationCache,
    /// How far each player is in the loop of their steps, 0 to 1, at `loop_tick`.
    loop_phases: std::collections::HashMap<String, f32>,
    loop_tick: f64,
    pub clip_demand: demosight_assets::animation::ClipDemand,
    pub model_plan: demosight_assets::model::ModelPlan,
    pub world_item_timeline: crate::world_items::WorldItemTimeline,
    pub world_item_model_ids: std::collections::BTreeMap<String, String>,
    /// Put the follow camera behind the watched player on the next update.
    pub follow_from_behind: bool,
    /// Which pictures show the place where a dead player fell.
    watching_fallen: [bool; demosight_render3d::FIVE_VIEW_COUNT],
    pub show_input_panel: bool,
    pub input_panel_opacity: f32,
    pub input_panel_scale: f32,
    pub fire_effects: crate::fire_effects::FireEffectsModel,
    pub smoke_clouds: crate::smoke_clouds::SmokeClouds,
    pub fallen: crate::fallen::Fallen,
    pub flash_overlay_alpha: f32,
    pub fire_effects_cache_key: Option<String>,
    pub weapon_speed_table: WeaponSpeedTable,
    pub weapon_speed_loaded: bool,
    pub weapon_speed_diag: Option<String>,
    pub input_panel_cache: InputPanelCache,
    pub usercmd_mouse_frames: Vec<UserCmdMouseFrame>,
    /// How every weapon model on the GPU is held, by model id.
    pub held_weapons: std::collections::BTreeMap<String, HeldWeapon>,
    pending_model_uploads: std::collections::VecDeque<PendingModelUpload>,
    pub first_person_skeleton: Option<demosight_assets::animation::NmSkeleton>,
    /// The skeletons of the first-person arms on the GPU, by model id.
    pub arm_skeletons:
        std::collections::BTreeMap<String, demosight_assets::animation::ModelSkeleton>,
    pub model_skeletons:
        std::collections::HashMap<String, demosight_assets::animation::ModelSkeleton>,
    pub b1_settings: crate::practice_settings::B1Settings,
    pub b1_settings_diag: Option<String>,
    pub b1_hotkey_capture: Option<demosight_platform::hotkeys::GlobalHotkeyAction>,
    pub b1_hotkey_diag: Option<String>,
    pub global_hotkeys: demosight_platform::hotkeys::GlobalHotkeyService,
    pub window_controller: crate::window_controller::WindowController,
    pub window_sync_done: bool,
    pub fullscreen: bool,
    fullscreen_pending: Option<bool>,
    pub last_window_observe: Instant,
    pub foreground_decision: crate::foreground_policy::PracticePerformanceDecision,
    pub cs2_foreground: bool,
    pub low_effects_active: bool,
    pub last_scene_low_effects: bool,
    pub ab_loop: crate::ab_loop::AbLoopController,
    pub notes_store: crate::notes::NotesStore,
    pub notes_hash: Option<String>,
    pub notes: crate::notes::NotesFile,
    pub notes_diag: Option<String>,
    pub bookmark_editor: crate::practice_ui::BookmarkEditorState,
    pub show_notes_panel: bool,
    pub show_demo_library: bool,
    pub library_entries: Vec<crate::demo_library::DemoLibraryEntry>,
    pub library_diagnostics: Vec<String>,
    pub library_query: String,
    pub library_custom_folder_input: String,
    pub library_scanning: bool,
    pub library_generation: crate::demo_library::LibraryScanGeneration,
    pub library_cache: crate::demo_library::DemoLibraryCache,
    pub library_cache_diag: Option<String>,
    pub live_window_placement: Option<demosight_platform::window::WindowPlacement>,
    pub live_monitors: Vec<demosight_platform::window::MonitorInfo>,
    pub egui_ctx: Option<egui::Context>,
    pub grenade_index: GrenadeIndex,
    pub audio_cursor: AudioCueCursor,
    pub audio_cursor_scratch: Vec<(i32, demosight_audio::CueKind)>,
    pub analysis: crate::analysis_ui::AnalysisUiState,
    pub hud_settings: crate::hud_settings::HudSettings,
    pub hud_settings_diag: Option<String>,
    pub hud_model_cache: Option<HudModelCache>,
    pub hud_scoreboard_tab_down: bool,
    /// Evidence capture run, present only when `DEMOSIGHT_CAPTURE_DIR` is set.
    pub capture: Option<crate::capture::CaptureRun>,
    /// What the review screens show.
    pub review: crate::review::state::ReviewUi,
    /// Renders a clip: leaves settings and the library as they are, and shows no event markers.
    pub is_export: bool,
}

fn arms_model_id(team: Team) -> String {
    format!("arms:{team:?}")
}

pub fn preview_size_to_assets(
    size: crate::render_settings::PreviewTextureSize,
) -> demosight_assets::resource::PreviewTextureSize {
    match size {
        crate::render_settings::PreviewTextureSize::P512 => {
            demosight_assets::resource::PreviewTextureSize::P512
        }
        crate::render_settings::PreviewTextureSize::P1024 => {
            demosight_assets::resource::PreviewTextureSize::P1024
        }
    }
}

#[derive(Debug, Clone)]
pub struct HudModelCache {
    pub session_id: u64,
    pub tick: i32,
    pub selected: Option<PlayerId>,
    pub settings_revision: u64,
    pub model: crate::hud_data::HudModel,
}

/// The state a camera watches: the wanted player, or the first living one when there is no
/// wanted player at this tick.
fn camera_subject<'a>(
    wanted: Option<&PlayerId>,
    states: &'a [PlayerTickState],
) -> Option<&'a PlayerTickState> {
    wanted
        .and_then(|id| states.iter().find(|state| &state.id == id))
        .or_else(|| states.iter().find(|state| state.alive))
}

/// The eyes of a dead player drop to the floor and turn to the sky. In the first person their
/// last view stays instead: `state` as it was at the last tick before their death.
fn last_seen(
    store: &demosight_demo::tickstore::TickStore,
    state: PlayerTickState,
) -> PlayerTickState {
    if state.alive {
        return state;
    }
    store
        .last_living_tick(&state.id, state.tick.get())
        .and_then(|tick| store.player_row(&state.id, tick))
        .unwrap_or(state)
}

/// Distance and downward angle at which a player and what they face are both easy to see.
const FOLLOW_START_DISTANCE: f32 = 240.0;
const FOLLOW_START_PITCH_DEG: f32 = 18.0;

/// Start following `subject`, which `camera` is already aimed at, from behind. The user can
/// orbit and zoom from there; playback does not turn the camera.
fn place_follow_camera_behind(camera: &mut Camera, subject: Option<&PlayerTickState>) {
    if let Some(state) = subject {
        camera.place_behind(
            state.view.yaw,
            FOLLOW_START_PITCH_DEG,
            FOLLOW_START_DISTANCE,
        );
    }
}

/// Point `camera` at `subject` according to its current mode. A free camera is left alone.
fn aim_camera(camera: &mut Camera, subject: Option<&PlayerTickState>, apply_recoil: bool) {
    camera.apply_recoil = apply_recoil;
    let Some((state, position)) = subject.and_then(|state| Some((state, state.position?))) else {
        return;
    };
    if camera.mode != CameraMode::FirstPerson {
        // Do not keep the zoom of a scoped weapon after leaving the first-person view.
        camera.vertical_fov_rad = demosight_render3d::default_vertical_fov_rad();
    }
    match camera.mode {
        CameraMode::FirstPerson => {
            camera.apply_first_person(first_person_input_from_state(state, apply_recoil));
        }
        CameraMode::Follow => camera.follow_target(position, 72.0),
        CameraMode::Free => {}
    }
}

pub fn first_person_input_from_state(
    state: &PlayerTickState,
    apply_recoil: bool,
) -> FirstPersonCameraInput {
    FirstPersonCameraInput {
        foot: state.position.unwrap_or(WorldPoint::ZERO),
        view: state.view,
        eye_height: state.eye_height,
        is_crouched: state.is_crouched,
        punch: state.punch,
        fov: state.fov,
        is_scoped: state.is_scoped,
        apply_recoil,
    }
}

impl DemoSightApp {
    /// A player without a window, for exporting clips.
    pub fn for_export(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            is_export: true,
            ..Self::new(cc)
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(test)]
        demosight_platform::use_app_data_dir(
            std::env::temp_dir().join(format!("demosight-app-tests-{}", std::process::id())),
        );
        crate::review::theme::install_fonts(&cc.egui_ctx);
        crate::review::theme::install_style(&cc.egui_ctx);
        let loaded_settings = demosight_platform::load_settings_document();
        let settings = loaded_settings.settings.clone();
        let mut settings_diag = loaded_settings.diagnostic.clone();
        if loaded_settings.migrated && !loaded_settings.future_version && settings_diag.is_none() {
            // Explicit legacy migration: only write after a successful parse, never for a
            // corrupt or future-version file (those never reach this branch).
            match loaded_settings.to_json_vec() {
                Ok(bytes) => {
                    if let Err(error) = demosight_platform::atomic_write(
                        &demosight_platform::settings_path(),
                        &bytes,
                    ) {
                        settings_diag = Some(Diagnostic::warning(
                            "settings",
                            "SETTINGS_MIGRATION_SAVE_FAILED",
                            "旧版设置已迁移，但保存新版本失败；本次仍使用迁移后的内存值",
                            error.to_string(),
                        ));
                    }
                }
                Err(error) => {
                    settings_diag = Some(Diagnostic::warning(
                        "settings",
                        "SETTINGS_MIGRATION_SERIALIZE_FAILED",
                        "旧版设置已迁移，但无法序列化新版本；本次仍使用迁移后的内存值",
                        error.to_string(),
                    ));
                }
            }
        }
        let loaded_b1_settings = crate::practice_settings::load_b1_settings_document();
        let b1_settings = loaded_b1_settings.settings.clone();
        let b1_settings_diag = loaded_b1_settings.diagnostic.clone();
        let loaded_window_layouts = demosight_platform::window::load_window_layouts_from(
            &demosight_platform::window_layouts_path(),
        );
        let window_diag = loaded_window_layouts.diagnostic.clone();
        let window_controller = crate::window_controller::WindowController::production(
            loaded_window_layouts.layouts.clone(),
        );
        let global_hotkeys = demosight_platform::hotkeys::GlobalHotkeyService::new(
            b1_settings.global_hotkeys.clone(),
            b1_settings.global_hotkeys_enabled,
        );
        let loaded_a2_settings = crate::settings::load_a2_settings_document();
        let a2_settings = loaded_a2_settings.settings.clone();
        let a2_settings_diag = loaded_a2_settings.diagnostic.clone();
        // Keep the migrated A2 value in memory; future/corrupt inputs stay untouched. The
        // next explicit save stamps the current schema version.
        let _ = &loaded_a2_settings;
        let (camera_settings, camera_settings_diag) = load_camera_settings();
        let (render_settings, render_settings_diag) = load_render_settings();
        let (hud_settings, hud_settings_diag) = crate::hud_settings::load_hud_settings();
        let (tx, rx) = mpsc::channel();
        let wgpu_state = cc.wgpu_render_state.clone();
        let mut render3d = None;
        let mut texture_id = None;
        if let Some(rs) = &wgpu_state {
            let r = Render3d::new_with_config(
                &rs.device,
                &rs.queue,
                [1280, 720],
                Render3dConfig {
                    msaa_4x: render_settings.msaa_4x,
                },
            );
            let id = rs.renderer.write().register_native_texture(
                &rs.device,
                &r.color_view,
                wgpu::FilterMode::Linear,
            );
            render3d = Some(r);
            texture_id = Some(id);
        }
        let install = Cs2Install::discover(
            settings
                .cs2_install_path
                .as_deref()
                .map(std::path::Path::new),
        )
        .ok();
        let (audio_settings, audio_settings_diag) = crate::audio_settings::load_audio_settings();
        let mut app = Self {
            settings,
            settings_diag,
            demo: None,
            map: None,
            loading: LoadingCoordinator::new(),
            map_cache: MapPayloadCache::new(4),
            in_flight_maps: InFlightMapLoads::default(),
            loading_demo: false,
            loading_progress: 0.0,
            loading_stage: String::new(),
            loading_map: false,
            status: "就绪：打开或拖入一个 CS2 .dem 回放".into(),
            error: None,
            error_detail: None,
            view_mode: ViewMode::Split,
            clock: PlaybackClock::new(Tick::ZERO, Tick::ZERO, 64.0),
            shortcut_map: a2_settings.shortcuts.clone(),
            frame_limit: a2_settings.frame_limit.clone(),
            a2_settings,
            a2_settings_diag,
            shortcut_capture: None,
            live_monitor_refresh_rate: None,
            show_recent: false,
            selected_player: None,
            selected_event: None,
            projection: MapProjection::new(MapBounds::default(), 800.0, 600.0),
            visibility: LayerVisibility::default(),
            bands: Vec::new(),
            floor: None,
            follow_selected: false,
            camera_mode: CameraMode::Free,
            camera_settings,
            camera_settings_diag,
            render_settings: render_settings.clone(),
            render_settings_diag,
            camera_last_dt: 0.0,
            show_settings: false,
            show_help: false,
            show_picker: false,
            show_perf_panel: false,
            picker_path: String::new(),
            picker_candidates: Vec::new(),
            last_frame: Instant::now(),
            frame_times: std::collections::VecDeque::with_capacity(600),
            frame_times_sum_ms: 0.0,
            last_fg_poll: None,
            last_monitors_poll: None,
            last_sent_muted: std::collections::BTreeSet::new(),
            fps: 0.0,
            render3d,
            wgpu_state,
            texture_id,
            floorplan_texture: None,
            floorplan_uploaded: false,
            radar_texture: None,
            radar_uploaded: false,
            viewport_size: [1280, 720],
            viewport_textures: [None; demosight_render3d::FIVE_VIEW_COUNT],
            five_view: FiveViewState {
                layout: render_settings.five_view_layout,
                dead_behavior: render_settings.dead_view_behavior,
                small_view_fps: render_settings.small_view_fps,
                small_view_half_resolution: render_settings.small_view_half_resolution,
                ..FiveViewState::default()
            },
            // settings clone below is independent of the render_settings field move above
            five_view_snapshots_tick: f64::NAN,
            five_view_last_small_render: [None; demosight_render3d::FIVE_VIEW_COUNT],
            five_view_last_click_at: None,
            five_view_swap_latency_ms: None,
            last_tick: Tick(-1),
            last_scene_tick: f64::NAN,
            map_upload_pending: false,
            rx,
            tx,
            cache: AssetCache::new(AssetCache::default_dir()),
            install,
            demo_load_ms: None,
            map_load_ms: None,
            current_players: Vec::new(),
            last_uploaded_map: None,
            trail_ticks: 96,
            pending_seek_tick: None,
            had_initial_seek: false,
            audio: GameAudioEngine::new(Arc::new(AudioTimeline::default())),
            audio_runtime: AudioRuntime::default(),
            audio_settings,
            audio_settings_diag,
            audio_listener: demosight_audio::spatial::ListenerPose {
                position: WorldPoint::ZERO,
                view: ViewAngles::default(),
            },
            animation: None,
            animation_cache: demosight_assets::animation::AnimationCache::new(),
            loop_phases: std::collections::HashMap::new(),
            loop_tick: f64::NAN,
            clip_demand: demosight_assets::animation::ClipDemand::new(),
            model_plan: demosight_assets::model::ModelPlan::default(),
            world_item_timeline: crate::world_items::WorldItemTimeline::default(),
            held_weapons: std::collections::BTreeMap::new(),
            pending_model_uploads: std::collections::VecDeque::new(),
            first_person_skeleton: None,
            arm_skeletons: std::collections::BTreeMap::new(),
            world_item_model_ids: std::collections::BTreeMap::new(),
            model_skeletons: std::collections::HashMap::new(),
            grenade_index: GrenadeIndex::default(),
            audio_cursor: AudioCueCursor::default(),
            audio_cursor_scratch: Vec::with_capacity(256),
            analysis: crate::analysis_ui::AnalysisUiState::default(),
            follow_from_behind: true,
            watching_fallen: [false; demosight_render3d::FIVE_VIEW_COUNT],
            show_input_panel: false,
            input_panel_opacity: 0.92,
            input_panel_scale: 1.0,
            fire_effects: crate::fire_effects::FireEffectsModel::default(),
            smoke_clouds: Default::default(),
            fallen: Default::default(),
            flash_overlay_alpha: 0.0,
            fire_effects_cache_key: None,
            weapon_speed_table: WeaponSpeedTable::default(),
            weapon_speed_loaded: false,
            weapon_speed_diag: None,
            input_panel_cache: InputPanelCache::new(),
            usercmd_mouse_frames: Vec::new(),
            b1_settings: b1_settings.clone(),
            b1_settings_diag: b1_settings_diag.or(window_diag),
            b1_hotkey_capture: None,
            b1_hotkey_diag: None,
            global_hotkeys,
            window_controller,
            window_sync_done: false,
            fullscreen: false,
            fullscreen_pending: None,
            last_window_observe: Instant::now(),
            foreground_decision: crate::foreground_policy::PracticePerformanceDecision {
                repaint_interval: None,
                low_effects: false,
                pause_work: false,
            },
            cs2_foreground: false,
            low_effects_active: false,
            last_scene_low_effects: false,
            ab_loop: crate::ab_loop::AbLoopController::new(0, 0),
            notes_store: crate::notes::NotesStore::production(),
            notes_hash: None,
            notes: crate::notes::NotesFile::default(),
            notes_diag: None,
            bookmark_editor: crate::practice_ui::BookmarkEditorState::default(),
            show_notes_panel: false,
            show_demo_library: false,
            library_entries: Vec::new(),
            library_diagnostics: Vec::new(),
            library_query: String::new(),
            library_custom_folder_input: String::new(),
            library_scanning: false,
            library_generation: crate::demo_library::LibraryScanGeneration::default(),
            library_cache: crate::demo_library::DemoLibraryCache::default(),
            library_cache_diag: None,
            live_window_placement: None,
            live_monitors: Vec::new(),
            egui_ctx: Some(cc.egui_ctx.clone()),
            hud_settings,
            hud_settings_diag,
            hud_model_cache: None,
            hud_scoreboard_tab_down: false,
            capture: crate::capture::capture_dir_from_env().map(crate::capture::CaptureRun::new),
            review: crate::review::state::ReviewUi::default(),
            is_export: false,
        };
        app.refresh_candidates();
        app
    }

    /// Open the demo the program was started with, at the tick given after it, if any.
    pub fn open_arguments(&mut self, mut arguments: impl Iterator<Item = std::ffi::OsString>) {
        let Some(path) = arguments.next().map(PathBuf::from) else {
            return;
        };
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dem"))
        {
            let tick = arguments.next();
            self.pending_seek_tick = tick.and_then(|tick| tick.to_str()?.parse().ok());
            self.open_match(path);
        }
    }

    pub fn refresh_candidates(&mut self) {
        let mut candidates = Vec::new();
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let downloads = PathBuf::from(&profile).join("Downloads");
            if let Ok(rd) = std::fs::read_dir(&downloads) {
                candidates.extend(
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem"))),
                );
            }
        }
        // Replay directory comes from the read-only Steam locator (or manual install),
        // never a hard-coded drive/path. Also include DEMOSIGHT_SAMPLES / OTTO_SAMPLES for local verification.
        let mut replay_dirs = Vec::new();
        if let Some(install) = &self.install {
            replay_dirs.push(install.game_dir().join("csgo").join("replays"));
        }
        if let Ok(located) = demosight_platform::locate_cs2() {
            let replays = located.replays;
            if !replay_dirs.iter().any(|p| p == &replays) {
                replay_dirs.push(replays);
            }
        }
        if let Some(samples) =
            std::env::var_os("DEMOSIGHT_SAMPLES").or_else(|| std::env::var_os("OTTO_SAMPLES"))
        {
            replay_dirs.push(PathBuf::from(samples));
        }
        for replays in replay_dirs {
            if let Ok(rd) = std::fs::read_dir(&replays) {
                candidates.extend(
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem"))),
                );
            }
        }
        candidates.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        candidates.reverse();
        self.picker_candidates = candidates
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
    }

    /// Record one real UI frame interval for the in-app performance panel. Minimized or paused
    /// work is deliberately skipped instead of recording a synthetic zero-duration frame.
    pub fn record_frame_performance(&mut self, policy: FramePolicy, dt: f64) {
        if !Self::should_record_perf_frame(policy) {
            return;
        }
        let milliseconds = dt * 1000.0;
        if !milliseconds.is_finite() || milliseconds <= 0.0 {
            return;
        }
        if self.frame_times.len() == 600
            && let Some(old) = self.frame_times.pop_front()
        {
            self.frame_times_sum_ms -= f64::from(old);
        }
        let sample = milliseconds as f32;
        self.frame_times.push_back(sample);
        self.frame_times_sum_ms += f64::from(sample);
        let count = self.frame_times.len();
        if count > 0 {
            let mean = (self.frame_times_sum_ms / count as f64).max(0.0001);
            self.fps = (1000.0 / mean) as f32;
        }
    }

    /// Build the read-only snapshot shown by the performance panel. GPU counters are read
    /// directly from the renderer after its last render; they are never inferred by the UI.
    pub fn performance_stats(&self) -> PerfSnapshot {
        let mut frame = FrameTimeStats::new(600);
        for sample in &self.frame_times {
            frame.record_ms(*sample);
        }
        let gpu = self
            .render3d
            .as_ref()
            .map(Render3d::gpu_stats)
            .unwrap_or_default();
        let has_3d_view = matches!(self.view_mode, ViewMode::Split | ViewMode::View3d)
            && self.render3d.is_some()
            && self.map.is_some();
        PerfSnapshot {
            frame,
            gpu,
            has_3d_view,
        }
    }

    /// Viewport mode is sufficient to know whether the performance panel has a 3D view.
    pub fn has_3d_perf_view(mode: ViewMode) -> bool {
        matches!(mode, ViewMode::Split | ViewMode::View3d)
    }

    /// Policy gate used by tests and UI: minimized/paused work never records a synthetic frame.
    pub fn should_record_perf_frame(policy: FramePolicy) -> bool {
        !policy.should_pause_work() && policy.should_advance_clock()
    }

    pub fn open_picker(&mut self) {
        self.refresh_candidates();
        self.show_picker = true;
    }

    /// Refresh view-facing mirrors from the authoritative `LoadState`.
    pub fn sync_loading_mirrors(&mut self) {
        let state = self.loading.state();
        self.loading_demo = matches!(state, LoadState::Parsing { .. });
        self.loading_map = matches!(
            state,
            LoadState::LoadingMap { .. } | LoadState::Parsing { .. }
        );
        match state {
            LoadState::Idle => {
                self.loading_stage = "空闲".into();
                self.loading_progress = 0.0;
            }
            LoadState::Parsing { .. } => {}
            LoadState::LoadingMap { .. } => {
                self.loading_stage = "地图加载".into();
            }
            LoadState::Ready { .. } => {
                self.loading_progress = 100.0;
                self.loading_stage = "就绪".into();
            }
            LoadState::Failed { error, .. } => {
                self.error_detail = Some(error.clone());
                self.error = Some(error.user_message.clone());
                self.status = format!("加载失败：{}", error.user_message);
            }
        }
    }

    /// Open a demo under a fresh session id. If another demo or map is still loading,
    /// its cancellation token is triggered and the new session starts anyway (P1-1).
    pub fn open_demo(&mut self, path: PathBuf) {
        let (request, token) = self.loading.begin_demo(path.clone());
        self.reset_analysis_for_new_session(request.session_id);
        let session_id = request.session_id;
        // begin_demo already cancelled every previous session token; the fresh token must
        // remain live so this request can actually publish its result. Drop UI payloads and
        // cached map data from the older session immediately so memory can be reclaimed
        // while the new parse runs.
        // Session switch is a hard boundary: a map payload or in-flight key from the
        // previous demo must never survive into this session even when both demos share
        // the same display map name. Clear both trackers before retaining the new session.
        self.map_cache.clear();
        self.in_flight_maps.clear();
        self.in_flight_maps.retain_current_session(session_id);
        self.map_cache.retain_current_session(session_id);
        self.demo = None;
        self.notes_hash = None;
        self.notes = crate::notes::NotesFile::default();
        self.notes_diag = None;
        self.bookmark_editor = crate::practice_ui::BookmarkEditorState::default();
        self.ab_loop.disable();
        self.ab_loop.clear_wait();
        self.map = None;
        self.animation = None;
        self.animation_cache.clear();
        self.clip_demand = demosight_assets::animation::ClipDemand::new();
        self.model_plan = demosight_assets::model::ModelPlan::default();
        self.world_item_timeline = crate::world_items::WorldItemTimeline::default();
        self.world_item_model_ids.clear();
        self.held_weapons.clear();
        self.pending_model_uploads.clear();
        self.arm_skeletons.clear();
        self.model_skeletons.clear();
        self.grenade_index = GrenadeIndex::default();
        self.audio_cursor.reset();
        self.audio_runtime = AudioRuntime::default();
        self.audio.reset_cursor();
        self.audio.set_playing(false);
        self.smoke_clouds = crate::smoke_clouds::SmokeClouds::default();
        self.fallen = crate::fallen::Fallen::default();
        self.loop_phases = std::collections::HashMap::new();
        self.watching_fallen = [false; 5];
        self.first_person_skeleton = None;
        self.current_players.clear();
        self.had_initial_seek = false;
        self.five_view = FiveViewState {
            layout: self.render_settings.five_view_layout,
            dead_behavior: self.render_settings.dead_view_behavior,
            small_view_fps: self.render_settings.small_view_fps,
            small_view_half_resolution: self.render_settings.small_view_half_resolution,
            ..FiveViewState::default()
        };
        self.five_view_snapshots_tick = f64::NAN;
        self.last_uploaded_map = None;
        self.map_upload_pending = false;
        self.error = None;
        self.error_detail = None;
        self.loading_progress = 0.0;
        self.loading_stage = "缓存查找".into();
        self.sync_loading_mirrors();
        if !path.exists() {
            let error = LoadError::file_missing(&path);
            if self
                .loading
                .demo_failed(session_id, error.clone(), error.retryable)
                == crate::loading::Reduction::Applied
            {
                self.sync_loading_mirrors();
                self.status = "回放文件不存在".into();
            }
            return;
        }
        self.status = format!("正在解析回放：{}", path.display());
        tracing::info!(session = session_id.0, file = %path.file_name().unwrap_or_default().to_string_lossy(), "demo load requested");
        let tx = self.tx.clone();
        let progress_token = token.clone();
        let manual_install = self.install.clone();
        std::thread::spawn(move || {
            if progress_token.is_cancelled() {
                return;
            }
            let progress_tx = tx.clone();
            let result = DemoDocument::open_with_progress(
                &path,
                demosight_demo::OpenOptions::default(),
                |p| {
                    if !progress_token.is_cancelled() {
                        let _ = progress_tx.send(BackgroundMsg::DemoProgress {
                            session_id,
                            progress: p,
                        });
                    }
                },
            )
            .map_err(|e| LoadError::from_parse_string(e.to_string()))
            .and_then(|doc| {
                if progress_token.is_cancelled() {
                    return Err(LoadError::cancelled());
                }
                let map_name = doc.summary().map_name.clone();
                let demo_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let map_identity = MapIdentity::for_demo(&map_name, demo_bytes, doc.path());
                let store = doc.tick_store();
                let mut pts: Vec<WorldPoint> = store
                    .players
                    .iter()
                    .flat_map(|column| {
                        column
                            .pos_valid
                            .iter()
                            .zip(column.pos.iter())
                            .filter(|(valid, _)| **valid)
                            .map(|(_, pos)| WorldPoint::new(pos[0], pos[1], pos[2]))
                    })
                    .collect();
                if pts.is_empty() {
                    pts.push(WorldPoint::new(-1500.0, -1500.0, 0.0));
                    pts.push(WorldPoint::new(1500.0, 1500.0, 100.0));
                }
                let bounds = MapBounds::from_points(pts.iter().copied());
                let bands = derive_floor_bands(&pts, 160.0);
                let diagnostics = doc.diagnostics().to_vec();
                // Compute the content hash in this existing background parse worker; never
                // read the whole demo on the UI thread.
                let demo_hash = crate::notes::hash_demo_file(&path).unwrap_or_default();
                Ok(LoadedDemo {
                    session_id,
                    map_identity,
                    doc: Arc::new(doc),
                    map_name,
                    bands,
                    bounds,
                    diagnostics,
                    demo_hash,
                })
            });
            let audio_doc = result.as_ref().ok().map(|loaded| Arc::clone(&loaded.doc));
            let _ = tx.send(BackgroundMsg::Demo { session_id, result });
            if let Some(doc) = audio_doc {
                let audio_tx = tx.clone();
                let audio_token = progress_token.clone();
                std::thread::spawn(move || {
                    if audio_token.is_cancelled() {
                        return;
                    }
                    let outcome = (|| -> Result<AudioRuntimeData, String> {
                        let install = manual_install.or_else(|| Cs2Install::discover(None).ok());
                        let cache = demosight_platform::cache_dir().join("audio");
                        let tick_rate = doc.summary().tick_rate;
                        let sounds = demosight_assets::game_sounds::extract_demo_sounds(doc.path());
                        if audio_token.is_cancelled() {
                            return Err("cancelled".into());
                        }
                        let events = crate::audio_scene::needed_sound_events(&doc, &sounds);
                        let (bank, bank_report) =
                            SoundBank::load_with_events(install.as_ref(), &cache, &events);
                        if audio_token.is_cancelled() {
                            return Err("cancelled".into());
                        }
                        let (mut timeline, mut report) =
                            crate::audio_scene::build_audio_timeline_with_sounds(
                                &doc, &bank, &sounds, tick_rate,
                            );
                        let voice = demosight_assets::voice::extract_voice_clips(doc.path());
                        let voice_available = voice.available();
                        report.diagnostics.extend(voice.diagnostics.clone());
                        timeline
                            .cues
                            .extend(crate::audio_scene::voice_cues(&voice.clips, tick_rate));
                        timeline.cues.sort_by_key(|c| c.tick);
                        if report.recorded > 0 {
                            tracing::info!(
                                recorded = report.recorded,
                                cues = timeline.cues.len(),
                                "sounds taken from the demo"
                            );
                        } else {
                            tracing::warn!(
                                in_demo = sounds.sounds.len(),
                                failures = ?bank_report.failures.iter().take(8).collect::<Vec<_>>(),
                                "demo sounds could not be used; playing estimated ones"
                            );
                        }
                        Ok(AudioRuntimeData {
                            timeline: Arc::new(timeline),
                            bank,
                            report,
                            bank_report,
                            voice_available,
                            diagnostics: voice.diagnostics,
                        })
                    })();
                    if !audio_token.is_cancelled() {
                        let _ = audio_tx.send(BackgroundMsg::Audio {
                            session_id,
                            result: outcome,
                        });
                    }
                });
            }
        });
    }

    /// Record score/tick-rate facts only after a demo has been fully opened and parsed.
    pub fn record_library_score_for_loaded_demo(&mut self, loaded: &LoadedDemo) {
        let summary = loaded.doc.summary();
        let score = crate::demo_library::score_from_rounds(loaded.doc.rounds());
        let metadata = std::fs::metadata(loaded.doc.path()).ok();
        let size_bytes = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = metadata
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        self.library_cache.record_full_open(
            loaded.doc.path(),
            crate::demo_library::CachedDemoMeta {
                size_bytes,
                modified_unix_secs: modified,
                map_name: Some(loaded.map_name.clone()),
                recorded_at: crate::demo_library::date_of_stamp(&summary.demo_stamp),
                duration_secs: Some(f64::from(summary.playback_time)),
                tick_rate: Some(summary.tick_rate),
                build_num: Some(summary.build_num),
                score: Some(score),
            },
        );
        if let Err(error) = self
            .library_cache
            .save_to(&demosight_platform::library_cache_path())
        {
            self.library_cache_diag = Some(format!("保存 Demo 库缓存失败：{error}"));
        }
    }

    pub fn start_library_scan(&mut self) {
        let generation = self.library_generation.advance();
        self.library_scanning = true;
        self.library_diagnostics.clear();
        let mut places = self.b1_settings.custom_demo_folders.clone();
        // Matches opened from somewhere else stay in the list.
        places.extend(self.settings.recent_demos.iter().cloned());
        let cache_path = demosight_platform::library_cache_path();
        let tx = self.tx.clone();
        crate::demo_library::spawn_library_scan(generation, places, cache_path, move |result| {
            let _ = tx.send(BackgroundMsg::LibraryScan(result));
        });
    }

    pub fn poll_global_hotkeys(&mut self) {
        let actions = self.global_hotkeys.poll();
        for action in actions {
            self.handle_global_hotkey_action(action);
        }
    }

    pub fn handle_global_hotkey_action(
        &mut self,
        action: demosight_platform::hotkeys::GlobalHotkeyAction,
    ) {
        use demosight_platform::hotkeys::GlobalHotkeyAction as A;
        match action {
            A::PlayPause => self.clock.toggle(),
            A::SeekBack5s => self.seek_relative_seconds(-5.0),
            A::SeekForward5s => self.seek_relative_seconds(5.0),
            A::SpeedUp => self.clock.step_speed(1),
            A::SpeedDown => self.clock.step_speed(-1),
            A::CopyPosition => {
                let _ = self.copy_position_command();
            }
            A::ToggleAbLoop => {
                self.toggle_ab_loop();
            }
        }
    }

    /// Select the exact TickStore state at the current fractional clock tick and format it.
    pub fn current_position_command(
        &self,
    ) -> Result<String, crate::position_command::PositionCommandError> {
        let demo = self
            .demo
            .as_ref()
            .ok_or(crate::position_command::PositionCommandError::PositionUnavailable)?;
        let player = self
            .selected_player
            .as_ref()
            .ok_or(crate::position_command::PositionCommandError::PositionUnavailable)?;
        let players = demo
            .doc
            .tick_store()
            .players_at_fractional(self.clock.fractional_tick());
        let state = players
            .iter()
            .find(|state| &state.id == player)
            .ok_or(crate::position_command::PositionCommandError::PositionUnavailable)?;
        crate::position_command::format_position_command(
            state,
            crate::position_command::PositionCommandOptions {
                z_basis: self.b1_settings.position_z_basis,
                apply_recoil: self.camera_settings.apply_recoil,
            },
        )
    }

    pub fn copy_position_command(&mut self) -> Result<(), String> {
        match self.current_position_command() {
            Ok(command) => {
                demosight_platform::copy_text(&command).inspect_err(|error| {
                    self.b1_hotkey_diag = Some(error.clone());
                })?;
                self.status = format!("已复制站位命令：{command}");
                Ok(())
            }
            Err(error) => {
                self.status = format!("无法复制站位命令：{error}");
                Err(error.to_string())
            }
        }
    }

    pub fn copy_practice_config(&mut self) {
        let text = crate::practice_config::practice_server_config();
        match demosight_platform::copy_text(&text) {
            Ok(()) => self.status = "已复制练习服务器配置文本（未写 CS2 目录）".into(),
            Err(error) => {
                self.status = format!("复制练习配置失败：{error}");
                self.b1_hotkey_diag = Some(error);
            }
        }
    }

    pub fn save_b1_settings(&mut self) {
        self.b1_settings.global_hotkeys = self.global_hotkeys.map().clone();
        if let Err(error) = crate::practice_settings::save_b1_settings(&self.b1_settings) {
            self.b1_settings_diag = Some(format!("保存 B1 设置失败：{error}"));
        }
    }

    pub fn set_hotkeys_enabled(&mut self, enabled: bool) {
        self.b1_settings.global_hotkeys_enabled = enabled;
        self.global_hotkeys.set_enabled(enabled);
        self.b1_hotkey_diag = self
            .global_hotkeys
            .errors()
            .first()
            .map(ToString::to_string);
        self.save_b1_settings();
    }

    pub fn reset_global_hotkeys(&mut self) {
        let default_map = demosight_platform::hotkeys::GlobalHotkeyMap::default();
        self.b1_settings.global_hotkeys = default_map.clone();
        let enabled = self.b1_settings.global_hotkeys_enabled;
        self.global_hotkeys =
            demosight_platform::hotkeys::GlobalHotkeyService::new(default_map, enabled);
        self.b1_hotkey_diag = self
            .global_hotkeys
            .errors()
            .first()
            .map(ToString::to_string);
        self.save_b1_settings();
    }

    pub fn rebind_global_hotkey(
        &mut self,
        action: demosight_platform::hotkeys::GlobalHotkeyAction,
        binding: demosight_platform::hotkeys::HotkeyBinding,
    ) {
        match self.global_hotkeys.rebind_action(action, binding.clone()) {
            Ok(()) => {
                self.b1_hotkey_diag = None;
                self.status = format!("已改键：{} → {}", action.label(), binding.display());
                self.save_b1_settings();
            }
            Err(error) => {
                self.b1_hotkey_diag = Some(error.to_string());
                self.status = format!("全局热键未更改：{error}");
            }
        }
    }

    pub fn set_ab_a(&mut self) {
        let tick = self.clock.exact_tick().get();
        self.ab_loop.set_a(tick);
        self.sync_ab_pause_setting();
        self.status = format!("A-B 循环：A 设为 tick {tick}");
    }

    pub fn set_ab_b(&mut self) {
        let tick = self.clock.exact_tick().get();
        self.ab_loop.set_b(tick);
        self.sync_ab_pause_setting();
        self.status = format!("A-B 循环：B 设为 tick {tick}");
    }

    pub fn sync_ab_pause_setting(&mut self) {
        self.b1_settings.ab_loop_pause_one_second = self.ab_loop.state().pause_before_loop;
        self.save_b1_settings();
    }

    pub fn set_ab_pause(&mut self, pause: bool) {
        self.ab_loop.set_pause_one_second(pause);
        self.sync_ab_pause_setting();
    }

    pub fn toggle_ab_loop(&mut self) {
        let enabled = self.ab_loop.toggle_enabled();
        if enabled {
            self.status = "A-B 循环已开启".into();
        } else if self.ab_loop.can_enable() {
            self.status = "A-B 循环已关闭".into();
        } else {
            self.status = "A-B 循环未启用：需要先设置 A 和 B（且 A < B）".into();
        }
    }

    pub fn disable_ab_loop(&mut self) {
        self.ab_loop.disable();
        self.status = "A-B 循环已关闭".into();
    }

    /// Called once per UI frame after advancing the clock. Returns true if the clock was
    /// seeked/paused/resumed by the A-B controller.
    pub fn update_ab_loop(&mut self, manual_pause: bool) -> bool {
        let playing = self.clock.playing();
        let action = self.ab_loop.tick(
            self.clock.fractional_tick(),
            playing,
            manual_pause,
            Instant::now(),
        );
        match action {
            crate::ab_loop::AbLoopAction::None => {
                if self.ab_loop.state().waiting_until.is_some()
                    && !self.clock.playing()
                    && let Some(a) = self.ab_loop.state().a_tick
                {
                    self.clock.seek(a as f64);
                    self.invalidate_scene_cache();
                }
                false
            }
            crate::ab_loop::AbLoopAction::SeekTo(tick) => {
                self.clock.seek(tick as f64);
                if self.ab_loop.state().enabled {
                    self.clock.play();
                }
                self.invalidate_scene_cache();
                self.status = format!("A-B 循环回到 A：tick {tick}");
                true
            }
            crate::ab_loop::AbLoopAction::PauseUntil(_) => {
                if let Some(a) = self.ab_loop.state().a_tick {
                    self.clock.seek(a as f64);
                }
                self.clock.pause();
                self.invalidate_scene_cache();
                self.status = "A-B 循环：回到 A 前停 1 秒".into();
                true
            }
            crate::ab_loop::AbLoopAction::Resume => {
                self.clock.play();
                self.status = "A-B 循环继续播放".into();
                true
            }
        }
    }

    pub fn add_bookmark(&mut self, text: String, tags: String) {
        let Some(hash) = self.notes_hash.clone() else {
            self.notes_diag = Some("demo 哈希尚未就绪，无法保存书签".into());
            return;
        };
        let tick = self.clock.exact_tick().get();
        let time_seconds = self.clock.time_seconds();
        let id = format!(
            "{}-{}",
            crate::notes::now_unix_ms(),
            self.notes.bookmarks.len() + 1
        );
        let tag_list = crate::notes::parse_tags_input(&tags);
        match self.notes.add_bookmark(
            id,
            tick,
            time_seconds,
            &text,
            &tag_list,
            crate::notes::now_unix_ms(),
        ) {
            Ok(_) => {
                self.notes.demo_hash = hash;
                if let Some(demo) = &self.demo {
                    self.notes.path_hint = demo.doc.path().to_string_lossy().to_string();
                    self.notes.map_name = demo.map_name.clone();
                }
                self.save_notes();
                self.bookmark_editor.new_text.clear();
                self.bookmark_editor.new_tags.clear();
            }
            Err(error) => self.notes_diag = Some(error.to_string()),
        }
    }

    pub fn edit_bookmark(&mut self, id: &str, text: String, tags: String) {
        let tag_list = crate::notes::parse_tags_input(&tags);
        match self
            .notes
            .update_bookmark(id, &text, &tag_list, crate::notes::now_unix_ms())
        {
            Ok(()) => {
                self.bookmark_editor.editing_id = None;
                self.save_notes();
            }
            Err(error) => self.notes_diag = Some(error.to_string()),
        }
    }

    pub fn delete_bookmark(&mut self, id: &str) {
        if self.notes.remove_bookmark(id) {
            self.save_notes();
        }
    }

    pub(crate) fn save_notes(&mut self) {
        match self.notes_store.save(&self.notes) {
            Ok(_) => self.notes_diag = None,
            Err(error) => self.notes_diag = Some(error.to_string()),
        }
    }

    pub fn jump_to_bookmark(&mut self, tick: i32) {
        self.clock.seek(tick as f64);
        self.clock.pause();
        self.ab_loop.clear_wait();
        self.invalidate_scene_cache();
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if self.fullscreen == fullscreen && self.fullscreen_pending.is_none() {
            return;
        }
        self.fullscreen = fullscreen;
        self.fullscreen_pending = Some(fullscreen);
        if let Some(ctx) = &self.egui_ctx {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
            ctx.request_repaint();
        }
    }

    pub fn toggle_fullscreen(&mut self) {
        self.set_fullscreen(!self.fullscreen);
    }

    pub fn toggle_side_screen_mode(&mut self) {
        if self.fullscreen {
            self.set_fullscreen(false);
        }
        self.apply_window_mode_request(crate::window_controller::WindowModeRequest::Toggle);
    }

    /// Apply a mode change on the UI thread. Native winit commands are sent via egui
    /// `ViewportCommand`; when no window is available (unit tests), the controller state still
    /// transitions and records what would be issued.
    pub fn apply_window_mode_request(
        &mut self,
        request: crate::window_controller::WindowModeRequest,
    ) {
        let live = self.current_window_placement();
        let monitors = self.current_monitor_infos();
        let preferred = self.b1_settings.side_screen_monitor.clone();
        let always_on_top = self.b1_settings.side_screen_always_on_top;
        let commands = self.window_controller.request_mode(
            request,
            live,
            &monitors,
            preferred.as_deref(),
            always_on_top,
        );
        self.window_sync_done = true;
        self.execute_window_commands(&commands);
    }

    pub fn current_window_placement(&self) -> Option<demosight_platform::window::WindowPlacement> {
        // Egui exposes the current viewport rect in points; the winit handle gives physical pixels.
        self.live_window_placement
    }

    pub fn current_monitor_infos(&self) -> Vec<demosight_platform::window::MonitorInfo> {
        self.live_monitors.clone()
    }

    pub fn execute_window_commands(
        &mut self,
        commands: &crate::window_controller::PendingWindowCommands,
    ) {
        let ctx = self.egui_ctx.clone();
        let Some(ctx) = ctx else { return };
        if let Some(placement) = commands.placement {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                placement.x as f32,
                placement.y as f32,
            )));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                placement.width as f32,
                placement.height as f32,
            )));
        }
        if let Some(decorations) = commands.decorations {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(decorations));
        }
        if let Some(top) = commands.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
    }

    /// Sync fullscreen state and persist ordinary window geometry only while not fullscreen.
    pub fn sync_live_window_placement(
        &mut self,
        placement: Option<demosight_platform::window::WindowPlacement>,
        native_fullscreen: bool,
        now: Instant,
    ) {
        if self.fullscreen_pending == Some(native_fullscreen) {
            self.fullscreen_pending = None;
        } else if self.fullscreen_pending.is_none() {
            self.fullscreen = native_fullscreen;
        }
        if !native_fullscreen && !self.fullscreen {
            if let Some(placement) = placement.filter(|p| p.is_valid()) {
                self.live_window_placement = Some(placement);
            }
            if !self.window_sync_done {
                self.apply_window_mode_request(
                    crate::window_controller::WindowModeRequest::RestoreSaved,
                );
            }
            if let Some(placement) = self.live_window_placement {
                self.window_controller
                    .observe_live_placement(placement, now, false);
            }
        } else if !self.window_sync_done {
            self.apply_window_mode_request(
                crate::window_controller::WindowModeRequest::RestoreSaved,
            );
        }
    }

    /// Capture live monitor/physical placement once per frame from the native winit handle.
    pub fn sync_window_geometry(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let mut native_fullscreen = self.fullscreen;
        let mut placement = None;
        if let Some(window) = frame.winit_window() {
            native_fullscreen = window.fullscreen().is_some();
            let now = Instant::now();
            if self
                .last_monitors_poll
                .is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(1))
            {
                self.live_monitors = crate::window_controller::current_monitors(window);
                self.last_monitors_poll = Some(now);
            }
            if !native_fullscreen
                && !self.fullscreen
                && let Ok(position) = window.outer_position()
            {
                let size = window.inner_size();
                if size.width > 0 && size.height > 0 {
                    placement = Some(demosight_platform::window::WindowPlacement::new(
                        position.x,
                        position.y,
                        size.width,
                        size.height,
                    ));
                }
            }
        }
        self.sync_live_window_placement(placement, native_fullscreen, Instant::now());
        let _ = ctx;
    }

    /// Update the foreground decision and invalidate cached scene effects when the low-effects
    /// mode changes so returning to the app restores full effects immediately.
    pub fn update_foreground_policy(
        &mut self,
        app_focused: bool,
        minimized: bool,
    ) -> crate::foreground_policy::PracticePerformanceDecision {
        if app_focused {
            self.cs2_foreground = false;
        } else {
            let now = Instant::now();
            if self.last_fg_poll.is_none_or(|last| {
                now.duration_since(last) >= std::time::Duration::from_millis(250)
            }) {
                let title = demosight_platform::window::foreground_window_title();
                self.cs2_foreground = title
                    .as_deref()
                    .is_some_and(demosight_platform::window::is_cs2_window_title);
                self.last_fg_poll = Some(now);
            }
        }
        let base_policy = FramePolicy {
            minimized,
            focused: app_focused,
            paused_when_minimized: self.settings.paused_when_minimized,
            unfocused_fps: self.settings.unfocused_fps,
        };
        let decision = crate::foreground_policy::decide_with_settings(
            app_focused,
            self.cs2_foreground,
            &self.b1_settings,
            base_policy,
        );
        if decision.low_effects != self.low_effects_active {
            self.low_effects_active = decision.low_effects;
            self.invalidate_scene_cache();
        }
        self.foreground_decision = decision;
        decision
    }
    /// Start a new map load when the current session is Parsing/ready; old in-flight map
    /// loads are keyed separately and never block this request (P1-1).
    pub fn load_map(&mut self, map_name: &str) {
        if map_name.is_empty() {
            return;
        }
        let Some(session_id) = self.loading.current_session() else {
            return;
        };
        let map_identity = match self.loading.state() {
            LoadState::Parsing { .. } | LoadState::LoadingMap { .. } | LoadState::Ready { .. } => {
                self.demo
                    .as_ref()
                    .filter(|demo| demo.map_name == map_name)
                    .map(|demo| demo.map_identity.clone())
                    .unwrap_or_else(|| {
                        MapIdentity::new(map_name, format!("maps/{map_name}.vpk"), 0)
                    })
            }
            _ => return,
        };
        let key = MapCacheKey::new(session_id, map_identity.clone());
        if let Some(loaded) = self.map_cache.take(&key) {
            if self.loading.map_loaded(session_id, map_identity.clone())
                == crate::loading::Reduction::Applied
            {
                self.map = Some(loaded);
                self.map_upload_pending = true;
                self.sync_loading_mirrors();
            }
            return;
        }
        if !self.in_flight_maps.begin(key.clone()) {
            return;
        }
        let Some(install) = self.install.clone() else {
            self.in_flight_maps.finish(&key);
            let error = LoadError::steam_not_found("未找到 CS2 安装目录，可在设置中手动指定。");
            if self
                .loading
                .map_failed(session_id, error.clone(), error.retryable)
                == crate::loading::Reduction::Applied
            {
                self.sync_loading_mirrors();
                self.status = "未找到 CS2 安装目录".into();
            }
            return;
        };
        if !install.map_exists(map_name) {
            self.in_flight_maps.finish(&key);
            let error = LoadError::map_resources_missing(map_name);
            if self
                .loading
                .map_failed(session_id, error.clone(), error.retryable)
                == crate::loading::Reduction::Applied
            {
                self.sync_loading_mirrors();
                self.status = "地图资源包缺失".into();
            }
            return;
        }
        self.loading_map = true;
        self.status =
            format!("正在从本机 CS2 资源构建 3D 地图：{map_name}（首次可能需要 20–60 秒）");
        let tx = self.tx.clone();
        let map_name = map_name.to_string();
        let map_for_worker = map_name.clone();
        let preview_size = preview_size_to_assets(self.render_settings.preview_texture_size);
        let token = self.loading.token_for(session_id);
        std::thread::spawn(move || {
            let load_started = Instant::now();
            if token.as_ref().is_some_and(|t| t.is_cancelled()) {
                return;
            }
            let result = (|| -> Result<LoadedMap, LoadError> {
                let mut vfs = Vfs::new();
                vfs.mount_cs2(&install, &map_for_worker)
                    .map_err(|e| LoadError::from_asset_error(e.to_string()))?;
                if token.as_ref().is_some_and(|t| t.is_cancelled()) {
                    return Err(LoadError::cancelled());
                }
                let scene = MapSceneSummary::load_with_options(
                    &vfs,
                    &map_for_worker,
                    demosight_assets::resource::MapLoadOptions { preview_size },
                )
                .map_err(|e| LoadError::from_asset_error(e.to_string()))?;
                let diagnostics = scene.diagnostics.clone();
                let exported_models = std::cell::RefCell::new(std::collections::HashMap::<
                    String,
                    Option<Vec<u8>>,
                >::new());
                let is_loadable = |path: &str| {
                    let mut exported = exported_models.borrow_mut();
                    exported
                        .entry(path.to_string())
                        .or_insert_with(|| {
                            demosight_assets::resource::export_agent_glb_with_preview(
                                &install,
                                path,
                                preview_size,
                            )
                        })
                        .is_some()
                };
                let ct_model = demosight_assets::model::select_model(
                    demosight_assets::model::AgentTeam::CounterTerrorist,
                    None,
                    is_loadable,
                );
                let t_model = demosight_assets::model::select_model(
                    demosight_assets::model::AgentTeam::Terrorist,
                    None,
                    is_loadable,
                );
                let ct_glb = ct_model.selected.as_ref().and_then(|candidate| {
                    exported_models
                        .borrow()
                        .get(&candidate.path)
                        .cloned()
                        .flatten()
                });
                let t_glb = t_model.selected.as_ref().and_then(|candidate| {
                    exported_models
                        .borrow()
                        .get(&candidate.path)
                        .cloned()
                        .flatten()
                });
                let animation = Some(Arc::new(
                    demosight_assets::animation::AnimationLibrary::load(&vfs),
                ));
                let collision_bvh = (!scene.collision.is_empty())
                    .then(|| Arc::new(demosight_render3d::Bvh::from_scene(&scene.collision)));
                Ok(LoadedMap {
                    scene: Arc::new(scene),
                    collision_bvh,
                    diagnostics,
                    ct_glb,
                    t_glb,
                    animation,
                    load_ms: load_started.elapsed().as_millis() as u64,
                    ct_model,
                    t_model,
                    model_plan: demosight_assets::model::ModelPlan::default(),
                })
            })();
            let _ = tx.send(BackgroundMsg::Map {
                session_id,
                map_identity,
                result,
            });
        });
    }

    /// Retry the last failed demo under a new session id. Non-retryable errors keep their
    /// failure state and produce no background work.
    pub fn retry_last(&mut self) {
        if !matches!(
            self.loading.state(),
            LoadState::Failed {
                retryable: true,
                ..
            }
        ) {
            return;
        }
        let Some(path) = self
            .loading
            .last_request()
            .map(|request| request.demo_path.clone())
        else {
            return;
        };
        self.open_demo(path);
    }

    pub fn diagnostic_text(&self) -> String {
        let extra = self
            .error_detail
            .as_ref()
            .map(|e| vec![format!("技术细节：{}", e.detail)])
            .unwrap_or_default();
        build_diagnostic(self.loading.state(), env!("CARGO_PKG_VERSION"), &extra)
    }

    pub fn copy_diagnostic_to_clipboard(&self, ctx: &egui::Context) -> String {
        let text = self.diagnostic_text();
        ctx.copy_text(text.clone());
        text
    }

    pub fn poll_background(&mut self) {
        self.poll_analysis();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                BackgroundMsg::DemoProgress {
                    session_id,
                    progress,
                } => {
                    if self.loading.current_session() != Some(session_id) {
                        continue;
                    }
                    self.loading_progress = progress.percent.clamp(0.0, 100.0);
                    self.loading_stage = progress.stage.label().to_string();
                }
                BackgroundMsg::Demo { session_id, result } => {
                    if self.loading.current_session() != Some(session_id) {
                        tracing::debug!(session = session_id.0, "discarding stale demo result");
                        continue;
                    }
                    match result {
                        Ok(loaded) => {
                            let identity = loaded.map_identity.clone();
                            if self.loading.demo_parsed(session_id, identity.clone())
                                != crate::loading::Reduction::Applied
                            {
                                continue;
                            }
                            self.demo_load_ms = Some(loaded.doc.load_time_ms());
                            let summary = loaded.doc.summary().clone();
                            self.clock = PlaybackClock::new(
                                summary.first_tick,
                                summary.last_tick,
                                summary.tick_rate,
                            );
                            self.ab_loop
                                .reset_for_demo(summary.first_tick.get(), summary.last_tick.get());
                            self.ab_loop
                                .set_pause_one_second(self.b1_settings.ab_loop_pause_one_second);
                            self.notes_hash =
                                Some(loaded.demo_hash.clone()).filter(|h| !h.is_empty());
                            if let Some(hash) = self.notes_hash.clone() {
                                let loaded_notes = self.notes_store.load(&hash);
                                self.notes = loaded_notes.notes;
                                self.notes_diag = loaded_notes.diagnostic;
                                if let Some(demo) = loaded.doc.path().file_name() {
                                    self.notes.path_hint = demo.to_string_lossy().to_string();
                                }
                                self.notes.map_name = loaded.map_name.clone();
                            } else {
                                self.notes = crate::notes::NotesFile::default();
                                self.notes_diag =
                                    Some("无法计算 demo 内容哈希；笔记暂不可用".into());
                            }
                            self.bookmark_editor =
                                crate::practice_ui::BookmarkEditorState::default();
                            if !self.is_export {
                                self.record_library_score_for_loaded_demo(&loaded);
                            }
                            self.projection = MapProjection::new(
                                loaded.bounds,
                                self.projection.canvas_w,
                                self.projection.canvas_h,
                            );
                            self.bands = loaded.bands.clone();
                            self.floor = None;
                            self.selected_player =
                                loaded.doc.players().first().map(|p| p.id.clone());
                            self.five_view_snapshots_tick = f64::NAN;
                            self.five_view.preferred_main = self.selected_player.clone();
                            self.input_panel_cache = InputPanelCache::new();
                            self.invalidate_scene_cache();
                            self.audio.reset_cursor();
                            self.map = None;
                            self.last_uploaded_map = None;
                            self.map_upload_pending = false;
                            self.selected_event = None;
                            self.floorplan_uploaded = false;
                            self.radar_uploaded = false;
                            let map = loaded.map_name.clone();
                            let path = loaded.doc.path().to_path_buf();
                            self.fire_effects_cache_key = None;
                            self.fire_effects = crate::fire_effects::FireEffectsModel::default();
                            self.flash_overlay_alpha = 0.0;
                            self.grenade_index = GrenadeIndex::build(loaded.doc.grenades());
                            self.audio_cursor = AudioCueCursor::build(loaded.doc.events());
                            self.audio_cursor_scratch.clear();
                            self.clip_demand =
                                crate::actor_animation::clip_demand_for_document(&loaded.doc);
                            let requests: Vec<demosight_assets::model::PlayerModelRequest> = loaded
                                .doc
                                .players()
                                .iter()
                                .filter_map(|player| {
                                    demosight_assets::model::agent_team_from_team(player.last_team)
                                        .map(|team| demosight_assets::model::PlayerModelRequest {
                                            player_key: player.id.display_key(),
                                            team,
                                            personal_path:
                                                demosight_assets::model::personal_model_from_demo(
                                                    player,
                                                ),
                                        })
                                })
                                .collect();
                            self.model_plan =
                                demosight_assets::model::resolve_model_plan(&requests, |_| true);
                            let mut weapon_ids = std::collections::BTreeMap::new();
                            for name in loaded.doc.tick_store().weapon_names.iter() {
                                if !name.is_empty() {
                                    let key = crate::world_items::normalize_weapon_key(name);
                                    let model_id = format!("weapon:{key}");
                                    weapon_ids.entry(key).or_insert(model_id);
                                }
                            }
                            weapon_ids
                                .entry("c4".to_string())
                                .or_insert("weapon:c4".to_string());
                            self.world_item_model_ids = weapon_ids;
                            self.world_item_timeline =
                                crate::world_items::build_world_item_timeline(
                                    &loaded.doc,
                                    &self.world_item_model_ids,
                                );
                            self.demo = Some(loaded);
                            self.status = format!(
                                "已加载 {} · {} 个事件 · {} 个回合 · {:.1} 秒",
                                summary.map_name,
                                summary.event_count,
                                summary.round_count,
                                summary.playback_time
                            );
                            if !self.is_export {
                                self.settings.add_recent(&path);
                                let _ = demosight_platform::save_settings(&self.settings);
                            }
                            if let Some(t) = self.pending_seek_tick.take() {
                                self.clock.seek(t as f64);
                                self.clock.pause();
                                self.invalidate_scene_cache();
                                self.audio.reset_cursor();
                                self.had_initial_seek = true;
                            }
                            self.sync_loading_mirrors();
                            self.load_map(&map);
                        }
                        Err(error) => {
                            if self
                                .loading
                                .demo_failed(session_id, error.clone(), error.retryable)
                                == crate::loading::Reduction::Applied
                            {
                                self.status = "回放加载失败".into();
                                tracing::error!(session = session_id.0, error = %error.detail, "demo load failed");
                                self.sync_loading_mirrors();
                            }
                        }
                    }
                }
                BackgroundMsg::LibraryScan(result) => {
                    if let Some(accepted) = self
                        .library_generation
                        .accept(self.library_generation.current(), result)
                    {
                        self.library_entries = accepted.entries;
                        self.library_diagnostics = accepted.diagnostics;
                        self.library_scanning = false;
                    }
                }
                BackgroundMsg::Map {
                    session_id,
                    map_identity,
                    result,
                } => {
                    let key = MapCacheKey::new(session_id, map_identity.clone());
                    if self.loading.current_session() != Some(session_id) {
                        self.in_flight_maps.finish(&key);
                        tracing::debug!(session = session_id.0, "discarding stale map result");
                        continue;
                    }
                    self.in_flight_maps.finish(&key);
                    if self.loading.state().session_id() != Some(session_id) {
                        continue;
                    }
                    match result {
                        Ok(loaded) => {
                            if self.loading.map_loaded(session_id, map_identity.clone())
                                != crate::loading::Reduction::Applied
                            {
                                continue;
                            }
                            self.animation = loaded.animation.clone();
                            // D2: retain only the clips demanded by this demo in the
                            // on-demand cache; the legacy library stays for A5 compatibility.
                            self.animation_cache.clear();
                            if let Some(library) = self.animation.as_deref() {
                                self.animation_cache.skeleton = library.skeleton.clone();
                                for key in &self.clip_demand.keys {
                                    if let Some(clip) = library.clips.get(key.as_str()) {
                                        self.animation_cache
                                            .clips
                                            .insert(key.clone(), clip.clone());
                                    }
                                }
                                self.animation_cache.loaded_count =
                                    self.animation_cache.clips.len();
                                self.animation_cache.requested_count =
                                    self.animation_cache.clips.len();
                            }
                            self.model_skeletons.clear();
                            let ct_path = loaded
                                .ct_model
                                .selected
                                .as_ref()
                                .map(|candidate| candidate.path.clone());
                            let t_path = loaded
                                .t_model
                                .selected
                                .as_ref()
                                .map(|candidate| candidate.path.clone());
                            if let Some(glb) = loaded.ct_glb.as_deref() {
                                let model_id = model_id_for_team(
                                    Team::CounterTerrorist,
                                    ct_path.as_deref(),
                                    t_path.as_deref(),
                                );
                                if let Some(skeleton) =
                                    demosight_assets::animation::parse_model_skeleton_from_glb(glb)
                                {
                                    self.model_skeletons.insert(model_id, skeleton);
                                }
                            }
                            if let Some(glb) = loaded.t_glb.as_deref() {
                                let model_id = model_id_for_team(
                                    Team::Terrorist,
                                    ct_path.as_deref(),
                                    t_path.as_deref(),
                                );
                                if let Some(skeleton) =
                                    demosight_assets::animation::parse_model_skeleton_from_glb(glb)
                                {
                                    self.model_skeletons.insert(model_id, skeleton);
                                }
                            }
                            for diag in loaded
                                .ct_model
                                .diagnostics
                                .iter()
                                .chain(loaded.t_model.diagnostics.iter())
                            {
                                tracing::warn!(diagnostic = %diag, "agent model selection fallback");
                            }
                            self.map_load_ms = Some(loaded.load_ms);
                            let scene = loaded.scene.clone();
                            self.status = format!(
                                "3D 地图已就绪：{} 个网格，{} 个模型，{} 个材质，{} 个贴图",
                                scene.static_meshes.len(),
                                scene.model_count,
                                scene.material_count,
                                scene.texture_count
                            );
                            // Store the active map in the bounded runtime cache, replacing
                            // any older session payload so memory can fall back after switches.
                            self.map_cache.clear();
                            self.map_cache.insert(key, loaded);
                            self.map = self
                                .map_cache
                                .take(&MapCacheKey::new(session_id, map_identity));
                            self.map_upload_pending = true;
                            self.floorplan_uploaded = false;
                            self.radar_uploaded = false;
                            self.sync_loading_mirrors();
                        }
                        Err(error) => {
                            if self
                                .loading
                                .map_failed(session_id, error.clone(), error.retryable)
                                == crate::loading::Reduction::Applied
                            {
                                self.status = "3D 地图加载失败（2D 与检查器仍可用）".into();
                                tracing::error!(session = session_id.0, error = %error.detail, "3D map load failed");
                                self.sync_loading_mirrors();
                            }
                        }
                    }
                }
                BackgroundMsg::WeaponModel {
                    session_id,
                    model_id,
                    prepared,
                    held,
                } => {
                    if self.loading.current_session() == Some(session_id) {
                        self.pending_model_uploads
                            .push_back(PendingModelUpload::Weapon {
                                session_id,
                                model_id,
                                prepared,
                                held,
                            });
                    }
                }
                BackgroundMsg::FirstPersonArms {
                    session_id,
                    skeleton,
                    arms,
                } => {
                    if self.loading.current_session() == Some(session_id) {
                        self.first_person_skeleton = Some(skeleton);
                        for (model_id, prepared, arm_skeleton) in arms.into_iter().rev() {
                            self.pending_model_uploads.push_front(
                                PendingModelUpload::FirstPersonArm {
                                    session_id,
                                    model_id,
                                    prepared,
                                    skeleton: arm_skeleton,
                                },
                            );
                        }
                    }
                }
                BackgroundMsg::Audio {
                    session_id,
                    result: Ok(data),
                } => {
                    if self.demo.as_ref().map(|d| d.session_id) != Some(session_id) {
                        continue;
                    }
                    self.audio_runtime.timeline = Some(data.timeline.clone());
                    self.audio_runtime.bank = Some(data.bank.clone());
                    self.audio_runtime.report = Some(data.report);
                    self.audio_runtime.bank_report = Some(data.bank_report);
                    self.audio_runtime.diagnostics = data.diagnostics;
                    self.audio_runtime.voice_available = data.voice_available;
                    self.audio = GameAudioEngine::new(data.timeline);
                    self.audio.reset_cursor();
                }
                BackgroundMsg::AnalysisCatalog {
                    generation,
                    session_id,
                    result,
                } => {
                    if generation != self.analysis.generation
                        || self.analysis.session_id != Some(session_id)
                    {
                        continue;
                    }
                    match result {
                        Ok(catalog) => {
                            self.analysis.last_catalog_build_ms = Some(catalog.1);
                            self.analysis.catalog = Some(Arc::new(catalog.0));
                            self.analysis.phase = crate::analysis_ui::AnalysisPhase::Ready;
                            self.analysis.job = None;
                            self.analysis.filter_result = None;
                            self.refresh_analysis_filter();
                        }
                        Err(error) => {
                            self.analysis.phase = crate::analysis_ui::AnalysisPhase::Failed;
                            self.analysis
                                .diagnostics
                                .push(format!("分析目录构建失败：{error}"));
                        }
                    }
                }
                BackgroundMsg::RouteDemo {
                    generation,
                    primary_session,
                    result,
                } => {
                    self.handle_route_demo_loaded(generation, primary_session, result);
                }
                BackgroundMsg::Audio {
                    session_id,
                    result: Err(e),
                } => {
                    if self.demo.as_ref().map(|d| d.session_id) != Some(session_id) {
                        continue;
                    }
                    self.audio_runtime
                        .diagnostics
                        .push(format!("真实音频加载失败：{e}"));
                    self.audio_runtime.timeline = None;
                }
            }
        }
        self.upload_one_pending_model();
    }

    pub(crate) fn upload_one_pending_model(&mut self) -> bool {
        let Some(renderer) = self.render3d.as_mut() else {
            return false;
        };
        let Some(item) = take_next_pending_upload(
            &mut self.pending_model_uploads,
            self.loading.current_session(),
        ) else {
            return false;
        };
        match item {
            PendingModelUpload::Weapon {
                model_id,
                prepared,
                held,
                ..
            } => {
                renderer.set_prepared_agent_model_for(&model_id, *prepared);
                self.held_weapons.insert(model_id, *held);
            }
            PendingModelUpload::FirstPersonArm {
                model_id,
                prepared,
                skeleton,
                ..
            } => {
                renderer.set_prepared_agent_model_for(&model_id, *prepared);
                self.arm_skeletons.insert(model_id, skeleton);
            }
        }
        // Also a paused scene shows it.
        self.invalidate_scene_cache();
        if !self.pending_model_uploads.is_empty()
            && let Some(ctx) = &self.egui_ctx
        {
            ctx.request_repaint();
        }
        true
    }

    pub fn refresh_analysis_lifecycle(&mut self) {
        self.poll_analysis();
        self.maybe_start_analysis();
    }

    /// Load and cache the local weapon speed table once, read-only.
    pub fn ensure_weapon_speed_table(&mut self) {
        if self.weapon_speed_loaded || self.weapon_speed_diag.is_some() {
            return;
        }
        let Some(install) = self.install.as_ref() else {
            self.weapon_speed_diag = Some("未发现 CS2 安装目录".to_string());
            return;
        };
        match load_weapon_speed_table(install) {
            Ok(table) => {
                self.weapon_speed_table = table;
                self.weapon_speed_loaded = true;
            }
            Err(error) => {
                self.weapon_speed_diag = Some(error);
            }
        }
    }

    /// Build the current input/speed panel model from the selected player and exact clock tick.
    pub fn current_input_panel_model(&mut self) -> Option<InputPanelModel> {
        let player = self.selected_player.clone()?;
        let demo = self.demo.as_ref()?.doc.clone();
        let tick = self.clock.exact_tick().get();
        build_input_panel_model(
            &demo,
            &player,
            tick,
            &mut self.input_panel_cache,
            &self.weapon_speed_table,
            &self.usercmd_mouse_frames,
        )
    }
    /// Execute one keyboard shortcut action against playback/application state.
    pub fn handle_shortcut_action(&mut self, action: ShortcutAction) {
        if self.review_shortcut(action) {
            return;
        }
        match action {
            ShortcutAction::PlayPause => {
                self.clock.toggle();
            }
            ShortcutAction::SeekBack5s => self.seek_relative_seconds(-5.0),
            ShortcutAction::SeekForward5s => self.seek_relative_seconds(5.0),
            ShortcutAction::SeekBack1s => self.seek_relative_seconds(-1.0),
            ShortcutAction::SeekForward1s => self.seek_relative_seconds(1.0),
            ShortcutAction::StepBackward => {
                self.clock.step_ticks(-1);
                self.invalidate_scene_cache();
            }
            ShortcutAction::StepForward => {
                self.clock.step_ticks(1);
                self.invalidate_scene_cache();
            }
            ShortcutAction::SpeedUp => self.clock.step_speed(1),
            ShortcutAction::SpeedDown => self.clock.step_speed(-1),
            ShortcutAction::RoundStart => self.seek_round_boundary(false),
            ShortcutAction::RoundEnd => self.seek_round_boundary(true),
            ShortcutAction::PrevRound => self.jump_round(-1),
            ShortcutAction::NextRound => self.jump_round(1),
            ShortcutAction::FollowPlayer => self.toggle_follow_selected(),
            ShortcutAction::CycleCamera => self.cycle_camera_mode(),
            ShortcutAction::NextKill => self.jump_next_kill(),
            ShortcutAction::OpenFile => {
                self.pick_file("打开 demo", demosight_platform::dialogs::FileKind::Demo)
            }
            other => {
                if let Some(rank) = other.player_rank() {
                    self.select_player_rank(rank);
                }
            }
        }
    }

    pub fn seek_relative_seconds(&mut self, seconds: f64) {
        self.clock.seek_relative_seconds(seconds);
        self.audio_cursor.reset();
        self.invalidate_scene_cache();
    }

    pub fn seek_round_boundary(&mut self, end: bool) {
        let Some(demo) = &self.demo else {
            return;
        };
        let tick = demo.doc.round_at(self.clock.exact_tick()).map(|round| {
            if end {
                round.official_end_tick.unwrap_or(round.end_tick)
            } else {
                round.first_tick()
            }
        });
        if let Some(tick) = tick {
            self.clock.seek(tick.get() as f64);
            self.clock.pause();
            self.audio_cursor.reset();
            self.invalidate_scene_cache();
        }
    }

    pub fn jump_round(&mut self, delta: isize) {
        let Some(demo) = &self.demo else {
            return;
        };
        let rounds = demo.doc.rounds();
        if rounds.is_empty() {
            return;
        }
        let current = self.clock.exact_tick();
        let index = rounds
            .iter()
            .position(|round| round.contains(current))
            .unwrap_or(0) as isize;
        let next = (index + delta).clamp(0, rounds.len() as isize - 1) as usize;
        self.select_round(rounds[next].number);
        self.invalidate_scene_cache();
    }

    pub fn select_player_rank(&mut self, rank: usize) {
        let Some(demo) = &self.demo else {
            return;
        };
        if let Some(player) = demo.doc.players().get(rank.saturating_sub(1)) {
            let player = player.id.clone();
            self.select_player(player);
        }
    }

    /// Watch `player`: the main 3D camera, the HUD and the 2D highlight all follow this choice.
    /// Picking someone while the camera flies freely starts following them, because otherwise
    /// the 3D view would not react to the choice at all.
    pub fn select_player(&mut self, player: PlayerId) {
        self.selected_player = Some(player);
        self.follow_from_behind = true;
        if self.camera_mode == CameraMode::Free {
            self.set_camera_mode(CameraMode::Follow);
        }
        self.five_view_snapshots_tick = f64::NAN;
        self.last_scene_tick = f64::NAN;
        self.hud_model_cache = None;
    }

    pub fn toggle_follow_selected(&mut self) {
        if self.selected_player.is_none()
            && let Some(demo) = &self.demo
            && let Some(player) = demo.doc.players().first()
        {
            self.selected_player = Some(player.id.clone());
        }
        if self.selected_player.is_some() {
            self.follow_selected = !self.follow_selected;
        }
        self.invalidate_scene_cache();
    }

    pub fn cycle_camera_mode(&mut self) {
        let next = match self.camera_mode {
            CameraMode::Free => CameraMode::Follow,
            CameraMode::Follow => CameraMode::FirstPerson,
            CameraMode::FirstPerson => CameraMode::Free,
        };
        self.follow_selected = matches!(next, CameraMode::Follow | CameraMode::FirstPerson);
        self.set_camera_mode(next);
    }

    pub fn jump_next_kill(&mut self) {
        let Some(demo) = &self.demo else {
            return;
        };
        let current = self.clock.exact_tick();
        if let Some(event) = demo
            .doc
            .events()
            .iter()
            .find(|event| event.kind == EventKind::Kill && event.tick > current)
        {
            let tick = event.tick.get() as f64;
            self.clock.seek(tick);
            self.clock.pause();
            self.invalidate_scene_cache();
        }
    }

    pub fn save_a2_settings(&mut self) {
        self.a2_settings.shortcuts = self.shortcut_map.clone();
        self.a2_settings.frame_limit = self.frame_limit.clone();
        if let Err(error) = crate::settings::save_a2_settings(&self.a2_settings) {
            self.a2_settings_diag = Some(format!("保存 A2 设置失败：{error}"));
        } else {
            self.a2_settings_diag = None;
        }
    }

    /// Invalidate the per-frame scene projection cache after any seek, jump or preview. The
    /// fire-effects model covers the whole demo, so it only depends on the loaded demo and map.
    pub fn invalidate_scene_cache(&mut self) {
        self.last_tick = Tick(-1);
        self.last_scene_tick = f64::NAN;
        self.current_players.clear();
        self.hud_model_cache = None;
    }

    pub fn save_hud_settings(&mut self) {
        match crate::hud_settings::save_hud_settings(&self.hud_settings) {
            Ok(()) => self.hud_settings_diag = None,
            Err(error) => self.hud_settings_diag = Some(format!("保存 HUD 设置失败：{error}")),
        }
        self.hud_model_cache = None;
    }

    /// Return a cached HUD model for the current session/tick/selection/settings,
    /// rebuilding only when one of those inputs changes.
    pub fn current_hud_model(&mut self) -> Option<&crate::hud_data::HudModel> {
        let session_id = self.demo.as_ref()?.session_id.0;
        let tick = self.clock.exact_tick().get();
        let selected = self.selected_player.clone();
        let settings_revision = self.hud_settings.revision();
        let fresh = self.hud_model_cache.as_ref().is_some_and(|cache| {
            cache.session_id == session_id
                && cache.tick == tick
                && cache.selected == selected
                && cache.settings_revision == settings_revision
        });
        if !fresh {
            let demo = self.demo.as_ref()?;
            let model = crate::hud_data::build_hud_model(
                &demo.doc,
                selected.as_ref(),
                tick,
                &self.hud_settings,
            );
            self.hud_model_cache = Some(HudModelCache {
                session_id,
                tick,
                selected,
                settings_revision,
                model,
            });
        }
        self.hud_model_cache.as_ref().map(|cache| &cache.model)
    }

    pub fn upload_map_to_gpu(&mut self) {
        if !self.map_upload_pending {
            return;
        }
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        let Some(map) = self.map.as_ref() else {
            return;
        };
        renderer.upload_scene(&map.scene.map, &map.scene.static_meshes);
        renderer.upload_materials(&map.scene);
        renderer.clear_agent_models();
        let ct_path = map.ct_model.selected.as_ref().map(|c| c.path.as_str());
        let t_path = map.t_model.selected.as_ref().map(|c| c.path.as_str());
        if let Some(glb) = &map.ct_glb {
            let model_id = model_id_for_team(Team::CounterTerrorist, ct_path, t_path);
            renderer.set_agent_model_for(&model_id, glb, "ctm_fbi");
        }
        if let Some(glb) = &map.t_glb {
            let model_id = model_id_for_team(Team::Terrorist, ct_path, t_path);
            renderer.set_agent_model_for(&model_id, glb, "tm_balkan");
        }
        renderer.stretch_4_3 = self.camera_settings.stretch_4_3;
        renderer.set_msaa_enabled(self.render_settings.msaa_4x);
        renderer.set_lightmap_enabled(self.render_settings.use_map_lightmap);
        renderer.frame_all(map.scene.bounds);
        renderer.set_camera_collision(map.collision_bvh.clone());
        renderer.update_camera_uniform(renderer.aspect());
        let uploaded_map = map.scene.map.clone();
        if let Some(scene) = self
            .map
            .as_mut()
            .and_then(|map| Arc::get_mut(&mut map.scene))
        {
            scene.release_uploaded();
        }
        self.invalidate_scene_cache();
        self.map_upload_pending = false;
        self.last_uploaded_map = Some(uploaded_map);
        self.load_weapon_models();
    }

    /// Read the models of the weapons in this demo, and the first-person arms, in the
    /// background. The map is shown at once and the weapons appear as they are ready.
    fn load_weapon_models(&mut self) {
        self.held_weapons.clear();
        self.arm_skeletons.clear();
        self.pending_model_uploads.clear();
        let (Some(session_id), Some(install), Some(map)) = (
            self.loading.current_session(),
            self.install.clone(),
            self.map.as_ref(),
        ) else {
            return;
        };
        let mut names: Vec<String> = self.world_item_model_ids.keys().cloned().collect();
        if names.iter().any(|name| name == "knife") && !names.iter().any(|name| name == "knife_t") {
            names.push("knife_t".to_string());
        }
        let agents: Vec<(String, String)> = [
            (Team::CounterTerrorist, &map.ct_model),
            (Team::Terrorist, &map.t_model),
        ]
        .into_iter()
        .filter_map(|(team, model)| {
            Some((arms_model_id(team), model.selected.as_ref()?.path.clone()))
        })
        .collect();
        let preview_size = preview_size_to_assets(self.render_settings.preview_texture_size);
        let token = self.loading.token_for(session_id);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let Some(source) =
                demosight_assets::weapons::WeaponSource::open(&install, preview_size)
            else {
                tracing::warn!("weapon models not available");
                return;
            };
            if let Some(skeleton) = source.first_person_skeleton() {
                let arms = agents
                    .into_iter()
                    .filter_map(|(id, path)| {
                        let arm = source.first_person_arms(&path)?;
                        let prepared = Box::new(demosight_render3d::PreparedAgentModel::from_glb(
                            &arm.glb, &id,
                        ));
                        Some((id, prepared, arm.skeleton))
                    })
                    .collect();
                let _ = tx.send(BackgroundMsg::FirstPersonArms {
                    session_id,
                    skeleton,
                    arms,
                });
            }
            let mut missing = Vec::new();
            for name in names {
                if token.as_ref().is_some_and(|token| token.is_cancelled()) {
                    return;
                }
                match source.weapon(&name) {
                    Some(model) => {
                        let model_id = format!("weapon:{}", model.name);
                        let prepared = Box::new(demosight_render3d::PreparedAgentModel::from_glb(
                            &model.glb,
                            &model.path,
                        ));
                        let held = Box::new(HeldWeapon {
                            grip: model.grip,
                            skeleton: model.skeleton,
                            clips: model.clips,
                        });
                        let _ = tx.send(BackgroundMsg::WeaponModel {
                            session_id,
                            model_id,
                            prepared,
                            held,
                        });
                    }
                    None => missing.push(name),
                }
            }
            tracing::info!(
                ms = started.elapsed().as_millis() as u64,
                ?missing,
                "weapon models read"
            );
        });
    }

    pub fn set_camera_mode(&mut self, mode: CameraMode) {
        if self.camera_mode == mode {
            return;
        }
        self.camera_mode = mode;
        self.follow_from_behind = true;
        if let Some(renderer) = self.render3d.as_mut() {
            renderer.camera.set_mode(mode);
        }
        self.invalidate_scene_cache();
    }

    pub fn sync_follow_camera_pose(camera: &mut Camera, target: Option<WorldPoint>, dt: f32) {
        if camera.mode == CameraMode::Follow
            && let Some(pos) = target
        {
            camera.follow_target(pos, 72.0);
        }
        camera.update_transition(dt);
    }

    pub fn sync_camera(&mut self, dt: f32) {
        self.camera_last_dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let dt = self.camera_last_dt;
        let mode = self.camera_mode;
        let apply_recoil = self.camera_settings.apply_recoil;
        if self.render3d.is_none() {
            return;
        }
        let states = self
            .demo
            .as_ref()
            .map(|demo| {
                let store = demo.doc.tick_store();
                let states = store.players_at_fractional(self.clock.tick());
                if mode == CameraMode::FirstPerson {
                    let seen = states.into_iter().map(|state| last_seen(store, state));
                    seen.collect()
                } else {
                    states
                }
            })
            .unwrap_or_default();
        // The main camera always belongs to the selected player, in every view.
        let wanted = std::iter::once(self.selected_player.clone())
            .chain(
                self.five_view
                    .plan
                    .slots
                    .iter()
                    .skip(1)
                    .map(|slot| slot.player.clone()),
            )
            .collect::<Vec<_>>();
        let fallen: Vec<_> = wanted
            .iter()
            .map(|player| self.fallen(player.as_ref()?))
            .collect();
        let placing = !states.is_empty() && std::mem::take(&mut self.follow_from_behind);
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        renderer.stretch_4_3 = self.camera_settings.stretch_4_3;
        for (index, (wanted, fallen)) in wanted.iter().zip(&fallen).enumerate() {
            let subject = fallen
                .as_ref()
                .or_else(|| camera_subject(wanted.as_ref(), &states));
            // The dead have no view of their own any more: show the place from behind them.
            let mode = match mode {
                CameraMode::FirstPerson if fallen.is_some() => CameraMode::Follow,
                mode => mode,
            };
            let just_fell = fallen.is_some() && !self.watching_fallen[index];
            self.watching_fallen[index] = fallen.is_some();
            // Each first-person camera sits inside the head of the player it belongs to.
            let hidden = subject
                .filter(|_| mode == CameraMode::FirstPerson)
                .map(|state| state.id.display_key());
            renderer.set_hidden_actor(index, hidden);
            let camera = if index == 0 {
                Some(&mut renderer.camera)
            } else {
                renderer.viewport_camera_mut(index)
            };
            let Some(camera) = camera else {
                continue;
            };
            camera.apply_recoil = apply_recoil;
            camera.set_mode(mode);
            aim_camera(camera, subject, apply_recoil);
            if (placing || just_fell) && mode == CameraMode::Follow {
                place_follow_camera_behind(camera, subject);
            }
            if let Some(state) = subject {
                camera.turn_away_from_walls(state.view.yaw, dt);
            }
            camera.update_transition(dt);
        }
    }

    pub fn save_camera_preferences(&self) {
        let _ = save_camera_settings(&self.camera_settings);
    }

    pub fn save_render_preferences(&mut self) {
        match save_render_settings(&self.render_settings) {
            Ok(()) => self.render_settings_diag = None,
            Err(error) => {
                self.render_settings_diag = Some(Diagnostic::warning(
                    "render-settings",
                    "RENDER_SETTINGS_SAVE_FAILED",
                    "保存渲染设置失败",
                    error.to_string(),
                ));
            }
        }
    }

    pub fn apply_render_settings_to_renderer(&mut self) {
        self.five_view.layout = self.render_settings.five_view_layout;
        self.five_view.dead_behavior = self.render_settings.dead_view_behavior;
        self.five_view.small_view_fps = self.render_settings.small_view_fps;
        self.five_view.small_view_half_resolution = self.render_settings.small_view_half_resolution;
        if let Some(renderer) = self.render3d.as_mut() {
            renderer.set_msaa_enabled(self.render_settings.msaa_4x);
            renderer.set_lightmap_enabled(self.render_settings.use_map_lightmap);
            for index in 1..demosight_render3d::FIVE_VIEW_COUNT {
                renderer.set_viewport_quality(index, self.render_settings.small_view_quality());
            }
        }
    }

    /// Refresh the pure five-view plan from the already-projected same-tick snapshots.
    /// Never advances or reads the clock; caller passes the shared fractional tick.
    pub fn rebuild_five_view_plan(&mut self) {
        let Some(demo) = &self.demo else {
            return;
        };
        let tick = self.clock.fractional_tick();
        let snapshots = if (self.five_view_snapshots_tick - tick).abs() <= f64::EPSILON
            && !self.current_players.is_empty()
        {
            self.current_players.clone()
        } else {
            project_players_fractional(&demo.doc, tick)
        };
        self.five_view.refresh(&snapshots, demo.doc.kills(), tick);
        self.five_view_snapshots_tick = tick;
        self.selected_player = self.five_view.selected_player();
        self.camera_mode = CameraMode::FirstPerson;
        self.follow_selected = true;
        self.invalidate_scene_cache();
    }

    /// Pure state swap for slot 0 <-> slot index; used by the UI click path and AC3 probe.
    pub fn swap_five_view_slot(&mut self, slot_index: usize) -> bool {
        let changed = self.five_view.swap_main_with_slot(slot_index);
        if changed {
            self.selected_player = self.five_view.selected_player();
            self.camera_mode = CameraMode::FirstPerson;
            self.follow_selected = true;
            if let Some(renderer) = self.render3d.as_mut() {
                renderer.camera.set_mode(CameraMode::FirstPerson);
            }
            self.invalidate_scene_cache();
        }
        changed
    }

    /// Shared T/CT switch path for both the toolbar button and the shortcut.
    pub fn switch_five_view_team(&mut self, team: FiveViewTeam) {
        self.five_view.switch_team(team);
        if let Some(demo) = &self.demo {
            let tick = self.clock.fractional_tick();
            let snapshots = project_players_fractional(&demo.doc, tick);
            self.five_view.refresh(&snapshots, demo.doc.kills(), tick);
            self.five_view_snapshots_tick = tick;
        }
        self.selected_player = self.five_view.selected_player();
        self.invalidate_scene_cache();
    }

    pub fn toggle_five_view_team(&mut self) {
        self.switch_five_view_team(self.five_view.selected_team.toggled());
    }

    pub fn toggle_five_view_layout(&mut self) {
        self.five_view.toggle_layout();
        self.render_settings.five_view_layout = self.five_view.layout;
        self.save_render_preferences();
    }

    /// The first-person arms and weapon of the selected player, in the main view only. They follow
    /// the camera, so this comes after it on every frame, also while the demo is paused.
    /// Give the first-person pictures on the screen the gun and the arms of their player.
    pub fn place_viewmodels(&mut self) {
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        let pictures = self.review.picture_count();
        let mut poses = vec![renderer.camera.current_pose()];
        poses.extend(
            (1..pictures)
                .filter_map(|view| Some(renderer.viewport_camera_mut(view)?.current_pose())),
        );
        let others = self.five_view.plan.slots.iter().skip(1);
        let players = std::iter::once(self.selected_player.as_ref())
            .chain(others.map(|slot| slot.player.as_ref()));
        let held: Vec<_> = poses
            .iter()
            .zip(players)
            .map(|(camera, player)| self.viewmodel_of(camera, player?))
            .collect();
        if let Some(renderer) = self.render3d.as_mut() {
            renderer.upload_viewmodels(&held);
        }
    }

    fn viewmodel_of(&self, camera: &CameraPose, id: &PlayerId) -> Option<ViewModelVisual> {
        if self.camera_mode != CameraMode::FirstPerson {
            return None;
        }
        let player = self.current_players.iter().find(|p| &p.id == id)?;
        // In the game a scope fills the screen instead.
        if !player.alive || player.is_scoped {
            return None;
        }
        let fractional_tick = self.clock.fractional_tick();
        let tick_rate = self.clock.tick_rate().max(1.0);
        let demo = self.demo.as_ref()?;
        let name = player.active_weapon.as_deref()?;
        let weapon_model_id = crate::world_items::weapon_model_id(name, player.team);
        let held = self.held_weapons.get(&weapon_model_id)?;
        let actions = WeaponActions::at(
            demo.doc.tick_store(),
            demo.doc.shots(),
            &player.id,
            fractional_tick,
        );
        let posed = self.first_person_skeleton.as_ref().and_then(|nm| {
            let tick = fractional_tick as f32;
            let (clip, seconds) = first_person_clip(&held.clips, &actions, tick, tick_rate)?;
            let arms = demosight_assets::animation::sample_clip(&clip.arms, seconds);
            let parts = clip.weapon.as_ref().map(|(skeleton, clip)| {
                let pose = demosight_assets::animation::sample_clip(clip, seconds);
                (skeleton.as_ref(), pose)
            });
            Some((nm, arms, parts))
        });
        let hand = posed.as_ref().and_then(|(nm, pose, _)| {
            demosight_assets::animation::attachment_transform(nm, pose, &["wpn"])
        });
        let hand = hand.map_or_else(
            || {
                let kind = demosight_assets::model::WeaponKind::from_name(name);
                demosight_assets::animation::resting_first_person_weapon(
                    kind == demosight_assets::model::WeaponKind::Pistol,
                )
            },
            |hand| hand.matrix,
        );
        let arms_id = arms_model_id(player.team);
        let weapon_palette = posed.as_ref().and_then(|(_, _, parts)| {
            let (parts, pose) = parts.as_ref()?;
            let model = held.skeleton.as_ref()?;
            demosight_assets::animation::weapon_palette(hand, parts, pose, model)
        });
        let arms = posed.as_ref().and_then(|(nm, pose, _)| {
            let arms = self.arm_skeletons.get(&arms_id)?;
            let palette = demosight_assets::animation::skin_palette_by_name(nm, pose, arms);
            Some((arms_id.clone(), palette))
        });
        let hud = demo.doc.hud_store();
        let hands = hud.hands_at(&player.id, fractional_tick.floor() as i32);
        Some(ViewModelVisual {
            eye: camera.eye,
            view: camera.view,
            fov_deg: hands.fov,
            offset: hands.offset,
            is_left_handed: hands.is_left,
            weapon_model_id,
            attachment: demosight_assets::animation::Affine3::compose(hand, held.grip).m,
            weapon_palette,
            arms,
        })
    }

    /// Who is in which of the five views at this tick.
    pub fn update_five_view(&mut self) {
        let fractional_tick = self.clock.fractional_tick();
        if !fractional_tick.is_finite() {
            return;
        }
        if (self.five_view_snapshots_tick.to_bits() != fractional_tick.to_bits()
            || self.current_players.is_empty())
            && let Some(demo) = &self.demo
        {
            let snapshots = project_players_fractional(&demo.doc, fractional_tick);
            if let Some(player) = self.selected_player.as_ref() {
                self.five_view.focus_player(&snapshots, player);
            }
            self.five_view
                .refresh(&snapshots, demo.doc.kills(), fractional_tick);
            self.five_view_snapshots_tick = fractional_tick;
        }
    }

    pub fn update_scene_actors(&mut self) {
        let tick = self.clock.exact_tick();
        let fractional_tick = self.clock.fractional_tick();
        if !fractional_tick.is_finite() {
            return;
        }
        if self.last_tick == tick
            && self.last_scene_tick.is_finite()
            && (self.last_scene_tick - fractional_tick).abs() <= f64::EPSILON
            && !self.current_players.is_empty()
            && self.last_scene_low_effects == self.low_effects_active
        {
            return;
        }
        self.last_tick = tick;
        self.last_scene_tick = fractional_tick;
        self.last_scene_low_effects = self.low_effects_active;
        let Some(demo) = &self.demo else {
            return;
        };
        // Player state comes exclusively from TickStore's adjacent-tick projection. The
        // fractional tick is preserved so movement and view angles update every rendered frame.
        let players = project_players_fractional(&demo.doc, fractional_tick);
        self.current_players = players.clone();
        let animation_tick = fractional_tick as f32;
        // After a jump the players take up their steps where they were.
        let seconds_passed =
            Some((fractional_tick - self.loop_tick) / self.clock.tick_rate().max(1.0) as f64)
                .filter(|seconds| seconds.abs() < 1.0)
                .unwrap_or(0.0) as f32;
        self.loop_tick = fractional_tick;
        let tick_rate = self.clock.tick_rate().max(1.0);
        // B4 pure-data model: rebuild only when demo/map changes; per-frame
        // filtering and GPU uploads never re-parse or allocate GPU buffers.
        let model_key = format!(
            "{}|{}|{}",
            demo.map_name,
            self.map
                .as_ref()
                .map(|m| m.scene.collision.triangles.len())
                .unwrap_or(0),
            demo.doc.path().display()
        );
        if self.fire_effects_cache_key.as_deref() != Some(&model_key) {
            self.fire_effects =
                crate::fire_effects::build_fire_effects_model(&crate::fire_effects::ModelInputs {
                    shots: demo.doc.shots(),
                    damages: demo.doc.damages(),
                    blinds: demo.doc.blinds(),
                    smokes: demo.doc.smokes(),
                    fires: demo.doc.fires(),
                    grenades: demo.doc.grenades(),
                    rounds: demo.doc.rounds(),
                    tick_rate: self.clock.tick_rate(),
                    tick_store: demo.doc.tick_store(),
                    collision: self.map.as_ref().and_then(|m| m.collision_bvh.as_deref()),
                });
            self.smoke_clouds.clear();
            self.fallen.clear();
            self.fire_effects_cache_key = Some(model_key);
        }
        // First-person flash overlay alpha: pure FlashModel output for the current victim.
        self.flash_overlay_alpha = self
            .selected_player
            .as_ref()
            .filter(|_| self.camera_mode == CameraMode::FirstPerson)
            .map(|player| self.fire_effects.flashes.alpha_at(player, fractional_tick))
            .unwrap_or(0.0);
        let mut heatmap_decals: Vec<EffectDecal> = Vec::new();
        for layer in self.heatmap_layers() {
            let color = match layer.kind {
                HeatmapKind::Standing => [0.25, 0.85, 0.45],
                HeatmapKind::Death => [0.95, 0.25, 0.25],
                HeatmapKind::Shot => [1.0, 0.72, 0.2],
            };
            for cell in &layer.cells {
                if heatmap_decals.len() >= MAX_EFFECT_DECALS {
                    break;
                }
                let alpha = (0.16 + 0.42 * cell.intensity.clamp(0.0, 1.0)).clamp(0.0, 0.75);
                heatmap_decals.push(effect_decal_from_world(
                    [cell.center.x, cell.center.y, cell.center.z],
                    [0.0, 0.0, 1.0],
                    cell.half_size_world,
                    color,
                    alpha,
                ));
            }
        }
        let mut route_lines: Vec<EffectLine> = Vec::new();
        if let Some(comparison) = self.analysis.route_compare.comparison.as_ref() {
            let overlay = crate::analysis_route::overlay_from_comparison(
                comparison,
                self.analysis.route_compare.time_seconds,
            );
            for segment in &overlay.segments {
                if route_lines.len() >= 4096 {
                    break;
                }
                let color = match segment.role {
                    crate::analysis_route::RouteOverlayRole::Primary => [0.25, 0.85, 1.0, 0.85],
                    crate::analysis_route::RouteOverlayRole::Secondary => [1.0, 0.45, 0.85, 0.85],
                };
                route_lines.push(effect_line_from_world(
                    [segment.from.x, segment.from.y, segment.from.z],
                    [segment.to.x, segment.to.y, segment.to.z],
                    4.0,
                    color,
                ));
            }
        }
        if let Some(renderer) = self.render3d.as_mut() {
            let ct_model_path = self
                .map
                .as_ref()
                .and_then(|m| m.ct_model.selected.as_ref())
                .map(|c| c.path.clone());
            let t_model_path = self
                .map
                .as_ref()
                .and_then(|m| m.t_model.selected.as_ref())
                .map(|c| c.path.clone());
            let mut actors: Vec<ActorVisual> = players
                .iter()
                .filter_map(|p| {
                    p.position.map(|pos| {
                        let model_id = model_id_for_team(
                            p.team,
                            ct_model_path.as_deref(),
                            t_model_path.as_deref(),
                        );
                        ActorVisual {
                            position: pos,
                            yaw_deg: p.view.yaw,
                            color: team_color(
                                p.team,
                                self.selected_player.as_ref().is_some_and(|s| s == &p.id),
                            ),
                            alive: p.alive,
                            // Each viewport hides its own player; see `set_hidden_actor`.
                            is_local: false,
                            animation_id: p.id.display_key(),
                            model_id,
                        }
                    })
                })
                .collect();
            // Animate real skinned agents with CS2 NM clips. Each actor selects a clip from its
            // current weapon / stance / movement state and evaluates the 75-bone pose into the
            // 94-bone mesh skeleton palette.
            let mut palettes: Vec<Option<Vec<[[f32; 4]; 3]>>> = vec![None; actors.len()];
            let mut weapon_visuals: Vec<WeaponVisual> = Vec::new();
            let mut bodies: Vec<PlayerId> = Vec::new();
            let cache_nm = self.animation_cache.skeleton.as_ref();
            let library_nm = self.animation.as_deref().and_then(|a| a.skeleton.as_ref());
            if let Some(nm) = cache_nm.or(library_nm) {
                let mut ai = 0usize;
                for p in players.iter() {
                    if p.position.is_none() {
                        continue;
                    }
                    if ai >= palettes.len() {
                        break;
                    }
                    let actor_model_id = model_id_for_team(
                        p.team,
                        ct_model_path.as_deref(),
                        t_model_path.as_deref(),
                    );
                    let model = self.model_skeletons.get(&actor_model_id);
                    let store = demo.doc.tick_store();
                    let find_clip = |key: &str| {
                        self.animation_cache.clip(key).or_else(|| {
                            let library = self.animation.as_deref()?;
                            library.clips.get(key)
                        })
                    };
                    let player = p.id.display_key();
                    let phase =
                        self.loop_phases
                            .entry(player.clone())
                            .or_insert_with_key(|player| {
                                demosight_assets::animation::normalized_phase(player)
                            });
                    // Everyone breathes at their own time.
                    let own = 10.0 * demosight_assets::animation::normalized_phase(&player);
                    let breath = animation_tick / tick_rate + own;
                    if !p.alive
                        && let Some(model) = model
                        && let Some(fall) =
                            body_pose::fall_at(store, demo.doc.kills(), &p.id, fractional_tick)
                        && let Some(clip) = find_clip(fall.clip)
                    {
                        // How they stood a tick before: at the last one their speed is lost.
                        let last = f64::from(fall.alive_tick - 1);
                        let stood = || {
                            let motion = Motion::at(store, &p.id, last)?;
                            body_pose::pose_of(&find_clip, &motion, *phase, breath)
                        };
                        let map = self.map.as_ref();
                        let (pose, drop) = self.fallen.pose(
                            nm,
                            clip,
                            &p.id,
                            &fall,
                            stood,
                            map.and_then(|map| map.collision_bvh.as_deref()),
                        );
                        palettes[ai] =
                            Some(demosight_assets::animation::skin_palette(nm, &pose, model));
                        if let Some(actor) = actors.get_mut(ai) {
                            actor.position = fall.position.offset(0.0, 0.0, -drop);
                            actor.yaw_deg = fall.yaw_deg;
                            // Its body is there to be drawn.
                            actor.alive = true;
                        }
                        bodies.push(p.id.clone());
                    }
                    if p.alive
                        && let Some(model) = model
                        && let Some(motion) = Motion::at(store, &p.id, fractional_tick)
                    {
                        let w = p.active_weapon.as_deref().unwrap_or("");
                        let kind = if p.is_defusing {
                            "c4"
                        } else {
                            demosight_assets::model::WeaponKind::from_name(w).clip_prefix()
                        };
                        *phase = motion.step_on(&find_clip, *phase, seconds_passed);
                        if let Some(pose) = body_pose::pose_of(&find_clip, &motion, *phase, breath)
                        {
                            let actions = WeaponActions::at(
                                demo.doc.tick_store(),
                                demo.doc.shots(),
                                &p.id,
                                fractional_tick,
                            );
                            let action = body_action(
                                demosight_assets::model::WeaponKind::from_name(w),
                                |action| find_clip(&format!("{kind}_{action}")),
                                &actions,
                                animation_tick,
                                tick_rate,
                            );
                            let (mut pose, held_at) =
                                demosight_assets::animation::with_body_action(nm, pose, action);
                            let held_at = demosight_assets::animation::look_up_or_down(
                                nm,
                                &mut pose,
                                held_at,
                                p.view.pitch,
                            );
                            palettes[ai] =
                                Some(demosight_assets::animation::skin_palette(nm, &pose, model));
                            let held_at = held_at.or_else(|| {
                                let bones = ["wpn", "hand_r", "righthand", "hand_R"];
                                demosight_assets::animation::attachment_transform(nm, &pose, &bones)
                                    .map(|hand| hand.matrix)
                            });
                            if let Some(held_at) = held_at {
                                let model_id = crate::world_items::weapon_model_id(
                                    p.active_weapon.as_deref().unwrap_or(""),
                                    p.team,
                                );
                                if let (Some(held), Some(position)) =
                                    (self.held_weapons.get(&model_id), p.position)
                                {
                                    weapon_visuals.push(WeaponVisual {
                                        model_id,
                                        position,
                                        yaw_deg: p.view.yaw,
                                        attachment: demosight_assets::animation::Affine3::compose(
                                            held_at, held.grip,
                                        )
                                        .m,
                                        owner: p.id.display_key(),
                                    });
                                }
                            }
                        }
                    }
                    ai += 1;
                }
            }
            renderer.upload_skinned_actors(&actors, &palettes);
            if renderer.stats.actors == 0 && self.animation.is_none() {
                renderer.upload_actors(&actors);
            }
            renderer.upload_weapon_instances(&weapon_visuals);
            let active_grenades = self.grenade_index.sample_at(fractional_tick);
            let mut world_items = self.world_item_timeline.visuals_at(fractional_tick);
            // From above, the balls drawn below are easier to find.
            if self.camera_mode != CameraMode::Free {
                let flying = active_grenades
                    .iter()
                    .filter_map(crate::world_items::grenade);
                world_items
                    .extend(flying.filter(|item| self.held_weapons.contains_key(&item.model_id)));
            }
            renderer.upload_world_items(&world_items);
            let mut effects: Vec<EffectVisual> = Vec::new();
            let settings = self.render_settings.clone();
            let mut effect_lines: Vec<EffectLine> = Vec::new();
            let mut effect_decals: Vec<EffectDecal> = Vec::new();
            let mut smokes = Vec::new();
            let mut flames = Vec::new();
            if !self.low_effects_active {
                if settings.show_smoke_soft {
                    smokes = self.smoke_clouds.at(
                        demo.doc.smokes(),
                        fractional_tick,
                        tick_rate,
                        self.map.as_ref().and_then(|map| map.collision_bvh.as_ref()),
                    );
                }
                if settings.show_fire {
                    let spreads = &demo.doc.hud_store().fires;
                    let zones = self.fire_effects.fires.iter();
                    flames.extend(
                        zones.flat_map(|zone| zone.flames_at(spreads, fractional_tick, tick_rate)),
                    );
                }
                // Paths and sprays stay for a second; all of a match at once hides the game.
                let linger = tick_rate as i32;
                // Grenades: complete path + travelled trail + current projectile marker.
                if settings.show_grenade_trails {
                    for path in &self.fire_effects.grenade_paths {
                        if !path.visible_at(tick, linger) {
                            continue;
                        }
                        for pair in path.samples.windows(2) {
                            let a = pair[0].position;
                            let b = pair[1].position;
                            let alive = pair[0].tick <= tick
                                && tick >= path.start_tick
                                && tick <= path.end_tick;
                            effect_lines.push(demosight_render3d::effect_line_from_world(
                                [a.x, a.y, a.z],
                                [b.x, b.y, b.z],
                                if alive { 2.6 } else { 0.9 },
                                if alive {
                                    [0.95, 0.78, 0.35, 0.85]
                                } else {
                                    [0.6, 0.65, 0.7, 0.28]
                                },
                            ));
                        }
                    }
                }
                for g in &active_grenades {
                    let model = crate::world_items::grenade(g);
                    if self.camera_mode != CameraMode::Free
                        && model
                            .is_some_and(|model| self.held_weapons.contains_key(&model.model_id))
                    {
                        continue;
                    }
                    let radius = if g.grenade_type.contains("smoke") {
                        10.0
                    } else {
                        7.0
                    };
                    let color = match g.grenade_type.as_str() {
                        "smoke" => [0.75, 0.78, 0.82, 1.0],
                        "molotov" | "incendiary" => [1.0, 0.42, 0.12, 1.0],
                        "he" | "flashbang" => [0.95, 0.86, 0.35, 1.0],
                        _ => [0.9, 0.9, 0.9, 1.0],
                    };
                    effects.push(EffectVisual {
                        position: g.position,
                        radius,
                        color,
                        kind: EffectKind::Grenade,
                    });
                }
                // Bullet tracers: shots within a short visible window; wall/body endpoint is the model's estimated endpoint.
                if settings.show_tracers {
                    // A line that shows the way of a bullet from above is far too thick when
                    // one stands among the players.
                    let is_among_players = self.camera_mode != CameraMode::Free;
                    let width = if is_among_players { 0.7 } else { 2.2 };
                    let max_age = (tick_rate * 0.10).max(4.0) as i32;
                    let min_tick = tick.get() - max_age;
                    let lo = self
                        .fire_effects
                        .shots
                        .partition_point(|s| s.tick.get() < min_tick);
                    let hi = self
                        .fire_effects
                        .shots
                        .partition_point(|s| s.tick.get() <= tick.get());
                    let seen_from = self
                        .selected_player
                        .as_ref()
                        .filter(|_| self.camera_mode == CameraMode::FirstPerson)
                        .and_then(|selected| players.iter().find(|p| &p.id == selected));
                    for shot in &self.fire_effects.shots[lo..hi] {
                        {
                            // One's own bullets leave the gun in the picture; from the eye they
                            // could not be seen at all.
                            let own = seen_from
                                .filter(|player| player.id == shot.shooter)
                                .filter(|_| shot.start.distance(shot.end) > 60.0);
                            let start = own.map_or(shot.start, |player| {
                                let view = player.view.basis();
                                let at = |i: usize| {
                                    view.forward[i] * 28.0 + view.right[i] * 5.0 - view.up[i] * 4.0
                                };
                                shot.start.offset(at(0), at(1), at(2))
                            });
                            let age = fractional_tick - f64::from(shot.tick.get());
                            let left = 1.0 - (age / f64::from(max_age)).clamp(0.0, 1.0) as f32;
                            let opacity = if is_among_players { 0.6 * left } else { 0.9 };
                            effect_lines.push(demosight_render3d::effect_line_from_world(
                                [start.x, start.y, start.z],
                                [shot.end.x, shot.end.y, shot.end.z],
                                if own.is_some() { 0.4 } else { width },
                                if shot.estimated {
                                    [1.0, 0.82, 0.35, opacity]
                                } else {
                                    [0.45, 0.85, 1.0, opacity]
                                },
                            ));
                        }
                    }
                }
                // Spray bursts: ordered hit points connected as a polyline, optionally with standard pattern.
                // From the eye of the shooter they are a fan over the whole picture.
                if settings.show_spray_paths && self.camera_mode != CameraMode::FirstPerson {
                    for burst in &self.fire_effects.spray_bursts {
                        for pair in burst.points_at(demo.doc.shots(), tick, linger).windows(2) {
                            effect_lines.push(demosight_render3d::effect_line_from_world(
                                [pair[0].x, pair[0].y, pair[0].z],
                                [pair[1].x, pair[1].y, pair[1].z],
                                3.2,
                                [1.0, 0.35, 0.25, 0.9],
                            ));
                        }
                    }
                }
                if settings.show_impacts {
                    let ttl = settings.decal_ttl_ticks.max(1);
                    let min_tick = tick.get() - ttl;
                    let lo = self
                        .fire_effects
                        .impact_marks
                        .partition_point(|m| m.created_tick.get() < min_tick);
                    let hi = self
                        .fire_effects
                        .impact_marks
                        .partition_point(|m| m.created_tick.get() <= tick.get());
                    for mark in self.fire_effects.impact_marks[lo..hi]
                        .iter()
                        .rev()
                        // Those of hits on players would hang in the air.
                        .filter(|m| m.source == crate::fire_effects::ImpactSource::RaycastWall)
                        .take(demosight_render3d::MAX_EFFECT_DECALS)
                    {
                        effect_decals.push(demosight_render3d::effect_decal_from_world(
                            [mark.position.x, mark.position.y, mark.position.z],
                            mark.normal,
                            1.6,
                            [0.03, 0.027, 0.025],
                            0.9,
                        ));
                    }
                }
                // Bomb/kill event markers remain opaque instanced spheres.
                for e in demo
                    .doc
                    .events_in_range(Tick(tick.get().saturating_sub(6)), tick)
                {
                    // A kill is marked where the player fell, not where the shot came from.
                    let marked = if e.kind == EventKind::Kill {
                        e.target_position.or(e.position)
                    } else {
                        e.position
                    };
                    if let Some(pos) = marked.filter(|_| !self.is_export) {
                        match e.kind {
                            EventKind::BombPlanted => effects.push(EffectVisual {
                                position: pos,
                                radius: 22.0,
                                color: [1.0, 0.82, 0.1, 1.0],
                                kind: EffectKind::Bomb,
                            }),
                            EventKind::BombExplode => effects.push(EffectVisual {
                                position: pos,
                                radius: 360.0,
                                color: [1.0, 0.45, 0.1, 0.85],
                                kind: EffectKind::Bomb,
                            }),
                            // The body shows where it was, if there is one.
                            EventKind::Kill
                                if e.target.as_ref().is_some_and(|id| bodies.contains(id)) => {}
                            EventKind::Kill => effects.push(EffectVisual {
                                position: pos,
                                radius: 16.0,
                                color: [1.0, 0.15, 0.15, 0.9],
                                kind: EffectKind::Event,
                            }),
                            _ => {}
                        }
                    }
                }
            }
            effect_decals.extend(heatmap_decals);
            effect_lines.extend(route_lines);
            renderer.upload_effects(&effects);
            renderer.upload_smokes(&smokes);
            renderer.upload_flames(&flames);
            renderer.upload_effect_lines(&effect_lines);
            renderer.upload_effect_decals(&effect_decals);
            let mut outline_slots = Vec::new();
            if settings.xray_enabled {
                let local = self.selected_player.clone();
                if let Some(local) = local {
                    let states = demo.doc.tick_store().players_at_exact(tick.get());
                    let actors_outline = crate::fire_effects::builds_outline_actors(
                        &states,
                        &local,
                        settings.xray_only_enemies,
                    );
                    for o in actors_outline {
                        let slot = renderer.skinned_slot_of(&o.player.display_key());
                        outline_slots.extend(slot.map(|slot| (slot, o.team)));
                    }
                }
            }
            renderer.upload_outline_actors(&outline_slots);
        }
    }
    pub fn update_audio(&mut self) {
        self.audio.set_master_volume(self.settings.audio_volume);
        self.audio
            .set_group_volumes(self.audio_settings.group_volumes);
        if self.last_sent_muted != self.audio_settings.muted_players {
            self.last_sent_muted
                .clone_from(&self.audio_settings.muted_players);
            self.audio
                .set_muted_players(self.audio_settings.muted_players.clone());
        }
        if !self.settings.audio_enabled {
            self.audio.reset_cursor();
            self.audio_cursor.reset();
            return;
        }
        let Some(demo) = &self.demo else {
            return;
        };
        let camera = self
            .render3d
            .as_mut()
            .map(|r| crate::audio_scene::CameraPose {
                eye: r.camera.eye(),
                pitch_deg: r.camera.pitch_deg,
                yaw_deg: r.camera.yaw_deg,
            })
            .unwrap_or(crate::audio_scene::CameraPose {
                eye: WorldPoint::ZERO,
                pitch_deg: 0.0,
                yaw_deg: 0.0,
            });
        let mode = match self.camera_mode {
            CameraMode::FirstPerson => crate::audio_scene::ListenerCameraMode::FirstPerson,
            CameraMode::Follow => crate::audio_scene::ListenerCameraMode::Follow,
            CameraMode::Free => crate::audio_scene::ListenerCameraMode::Free,
        };
        let mut diags = Vec::new();
        self.audio_listener = crate::audio_scene::build_listener(
            &demo.doc,
            self.clock.fractional_tick(),
            self.selected_player.as_ref(),
            mode,
            camera,
            &mut diags,
        );
        self.audio.set_listener(self.audio_listener);
        // The same note comes up every frame while the selected player is dead.
        for diag in diags {
            if !self.audio_runtime.diagnostics.contains(&diag) {
                self.audio_runtime.diagnostics.push(diag);
            }
        }
        let own_ears = mode == crate::audio_scene::ListenerCameraMode::FirstPerson;
        self.audio
            .set_listener_player(self.selected_player.clone().filter(|_| own_ears));
        self.audio.set_tick_rate(self.clock.tick_rate());
        self.audio.set_playing(self.clock.playing());
        // D1's GameAudioEngine owns the live incremental AudioDirector cursor over the
        // AudioTimeline. A4's tested AudioCueCursor remains available for event-to-cue
        // mapping and is reset at the same seek/disable boundaries below.
        let tick = self.clock.fractional_tick();
        let speed = self.clock.speed();
        self.audio.advance_to(tick, speed);
    }

    pub fn save_audio_settings(&mut self) {
        if let Err(error) = crate::audio_settings::save_audio_settings(&self.audio_settings) {
            self.audio_settings_diag = Some(format!("保存音频设置失败：{error}"));
        } else {
            self.audio_settings_diag = None;
        }
    }

    pub fn toggle_player_mute(&mut self, player_key: &str, muted: bool) {
        self.audio_settings.set_player_muted(player_key, muted);
        self.save_audio_settings();
    }
    pub fn select_round(&mut self, number: i32) {
        if let Some(demo) = &self.demo
            && let Some(r) = demo.doc.rounds().iter().find(|r| r.number == number)
        {
            self.clock.seek(r.first_tick().get() as f64);
            self.clock.pause();
            self.audio_cursor.reset();
            self.invalidate_scene_cache();
        }
    }
    pub fn seek_event(&mut self, idx: usize) {
        if let Some(demo) = &self.demo
            && let Some(e) = demo.doc.events().get(idx)
        {
            self.clock.seek(e.tick.get() as f64);
            self.clock.pause();
            self.audio_cursor.reset();
            self.selected_event = Some(idx);
            self.invalidate_scene_cache();
        }
    }
    pub fn jump_event(&mut self, delta: isize) {
        let Some(demo) = &self.demo else {
            return;
        };
        let events = demo.doc.events();
        if events.is_empty() {
            return;
        }
        let current_tick = self.clock.exact_tick();
        let idx = ((events.partition_point(|e| e.tick < current_tick) as isize) + delta)
            .clamp(0, events.len() as isize - 1);
        self.seek_event(idx as usize);
    }
}

pub fn model_id_for_team(team: Team, ct_path: Option<&str>, t_path: Option<&str>) -> String {
    match team {
        Team::CounterTerrorist => format!("ct:{}", ct_path.unwrap_or("ctm_fbi")),
        Team::Terrorist => format!("t:{}", t_path.unwrap_or("tm_balkan")),
        _ => "spectator".to_string(),
    }
}

pub fn team_color(team: Team, selected: bool) -> [f32; 4] {
    let c = team.color();
    let boost = if selected { 1.0 } else { 0.82 };
    [
        c[0] as f32 / 255.0 * boost,
        c[1] as f32 / 255.0 * boost,
        c[2] as f32 / 255.0 * boost,
        1.0,
    ]
}

/// Project the TickStore column store at a fractional tick into display snapshots.
/// This is the only app-side path for player motion; `TickStore` applies adjacent-tick
/// lookup, linear position interpolation and shortest-arc angle interpolation through
/// `demosight-domain` helpers.
pub fn project_players_fractional(doc: &DemoDocument, fractional_tick: f64) -> Vec<PlayerSnapshot> {
    let store = doc.tick_store();
    store
        .players_at_fractional(fractional_tick)
        .into_iter()
        .map(|state| {
            let name = doc
                .players()
                .iter()
                .find(|player| player.id == state.id)
                .map(|player| player.name.clone())
                .or_else(|| {
                    store
                        .player_info
                        .iter()
                        .find(|info| info.id == state.id)
                        .map(|info| info.name.clone())
                })
                .unwrap_or_default();
            state.to_player_snapshot(name, &store.weapon_names)
        })
        .collect()
}

#[cfg(test)]
mod a2_scene_tests {
    use super::*;
    use demosight_demo::tickstore::{PlayerColumns, TickStore, VelocityStorage};

    fn sample_store() -> TickStore {
        let id = PlayerId::canonical(Some(76561198000000001), Some(1));
        let base = PlayerColumns {
            id: id.clone(),
            alive: vec![true, true],
            pos: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            eye: vec![[0.0, 170.0], [0.0, -170.0]],
            hp_armor: vec![[100, 0], [100, 0]],
            team: vec![1, 1],
            pos_valid: vec![true, true],
            // column lengths must match tick_count for the test store
            vel: vec![[0.0; 3], [0.0; 3]],
            eye_height: vec![0.0, 0.0],
            duck: Vec::new(),
            punch: vec![[0.0; 2], [0.0; 2]],
            buttons: vec![0, 0],
            flags: vec![0, 0],
            weapon: vec![u16::MAX, u16::MAX],
            money: vec![0, 0],
            equipment_value: vec![0, 0],
            flash: vec![0.0, 0.0],
            fov: vec![0, 0],
        };
        TickStore {
            first_tick: 10,
            last_tick: 11,
            tick_rate: 64.0,
            players: vec![base],
            player_info: vec![PlayerInfo {
                id,
                name: "A".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            }],
            weapon_names: Vec::new(),
            velocity_storage: VelocityStorage::DerivedFromPosition,
        }
    }

    #[test]
    fn tickstore_fractional_projection_is_linear_and_shortest_arc() {
        let store = sample_store();
        let states = store.players_at_fractional(10.5);
        assert_eq!(states.len(), 1);
        let position = states[0].position.unwrap();
        assert!((position.x - 5.0).abs() < 1e-4);
        assert!((states[0].view.yaw.abs() - 180.0).abs() < 1e-3);
    }

    #[test]
    fn tickstore_fractional_projection_snaps_respawn_and_transfer() {
        let mut store = sample_store();
        store.players[0].alive = vec![false, true];
        let respawn = store.players_at_fractional(10.25);
        assert!(!respawn[0].alive);
        let late = store.players_at_fractional(10.75);
        assert!(late[0].alive);
        let mut transfer = sample_store();
        transfer.players[0].pos[1] = [100.0, 0.0, 0.0];
        let mid = transfer.players_at_fractional(10.25);
        assert!((mid[0].position.unwrap().x).abs() < 1e-4);
    }

    #[test]
    fn fractional_cache_key_changes_between_frames() {
        let mut store = sample_store();
        let a = store.players_at_fractional(10.1);
        store.players[0].pos[1] = [20.0, 0.0, 0.0];
        let b = store.players_at_fractional(10.1);
        assert_ne!(a[0].position.unwrap().x, b[0].position.unwrap().x);
    }
}

#[cfg(test)]
mod a2_action_tests {
    use super::*;
    use demosight_demo::tickstore::{PlayerColumns, TickStore, VelocityStorage};

    pub(super) fn one_player_store() -> TickStore {
        let id = PlayerId::canonical(Some(76561198000000002), Some(1));
        TickStore {
            first_tick: 0,
            last_tick: 1000,
            tick_rate: 64.0,
            players: vec![PlayerColumns {
                id: id.clone(),
                alive: vec![true; 1001],
                pos: vec![[0.0, 0.0, 0.0]; 1001],
                eye: vec![[0.0, 0.0]; 1001],
                hp_armor: vec![[100, 0]; 1001],
                team: vec![1; 1001],
                pos_valid: vec![true; 1001],
                vel: vec![[0.0; 3]; 1001],
                eye_height: vec![0.0; 1001],
                duck: Vec::new(),
                punch: vec![[0.0; 2]; 1001],
                buttons: vec![0; 1001],
                flags: vec![0; 1001],
                weapon: vec![u16::MAX; 1001],
                money: vec![0; 1001],
                equipment_value: vec![0; 1001],
                flash: vec![0.0; 1001],
                fov: vec![0; 1001],
            }],
            player_info: vec![PlayerInfo {
                id,
                name: "P".into(),
                last_team: Team::Terrorist,
                team_clan_name: None,
            }],
            weapon_names: Vec::new(),
            velocity_storage: VelocityStorage::DerivedFromPosition,
        }
    }

    // The action method is exercised by lightweight state checks without constructing an
    // eframe window. Full UI keyboard dispatch is covered in shortcuts::tests.
    #[test]
    fn speed_ladder_and_round_helpers_are_side_effect_free() {
        let store = one_player_store();
        assert_eq!(store.players_at_exact(500).len(), 1);
        let mut clock = PlaybackClock::new(Tick(0), Tick(1000), 64.0);
        clock.seek(400.0);
        clock.step_speed(1);
        assert_eq!(clock.speed(), 2.0);
        clock.step_speed(-1);
        assert_eq!(clock.speed(), 1.0);
        clock.seek_relative_seconds(-5.0);
        assert!((clock.tick() - 80.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod camera_tests {
    use super::*;
    use demosight_domain::{Tick, ViewAngles};

    fn state() -> PlayerTickState {
        PlayerTickState {
            id: PlayerId::new(Some(76561198000000001), Some(1)),
            tick: Tick(10),
            alive: true,
            position: Some(WorldPoint::new(10.0, 20.0, 30.0)),
            velocity: [0.0; 3],
            view: ViewAngles::new(-12.0, 34.0),
            eye_height: 63.5,
            punch: [1.5, -2.5],
            buttons: 0,
            flags: 0,
            weapon_id: None,
            health: 100,
            armor: 0,
            money: 0,
            equipment_value: 0,
            flash: 0.0,
            fov: 40,
            team: Team::CounterTerrorist,
            is_crouched: true,
            is_walking: false,
            is_jumping: true,
            is_scoped: true,
            is_defusing: false,
            has_bomb: false,
            has_defuser: false,
            has_helmet: false,
        }
    }

    #[test]
    fn first_person_input_comes_from_tick_store_state() {
        let input = first_person_input_from_state(&state(), true);
        assert_eq!(input.foot, WorldPoint::new(10.0, 20.0, 30.0));
        assert_eq!(input.view, ViewAngles::new(-12.0, 34.0));
        assert_eq!(input.eye_height, 63.5);
        assert!(input.is_crouched);
        assert!(state().is_jumping);
        assert!(input.is_scoped);
        assert_eq!(input.fov, 40);
        assert_eq!(input.punch, [1.5, -2.5]);
        assert!(input.apply_recoil);
        let off = first_person_input_from_state(&state(), false);
        assert!(!off.apply_recoil);
    }

    #[test]
    fn camera_aims_at_the_wanted_player_not_the_first_one() {
        let other = state();
        let mut wanted = state();
        wanted.id = PlayerId::new(Some(76561198000000002), Some(2));
        wanted.position = Some(WorldPoint::new(-900.0, 400.0, 8.0));
        let states = [other, wanted.clone()];
        let subject = camera_subject(Some(&wanted.id), &states);
        for mode in [CameraMode::FirstPerson, CameraMode::Follow] {
            let mut camera = Camera::default();
            camera.set_mode(mode);
            camera.transition = None;
            aim_camera(&mut camera, subject, false);
            assert_eq!((camera.target.x, camera.target.y), (-900.0, 400.0));
        }
        let mut free = Camera::default();
        free.set_mode(CameraMode::Free);
        let before = free.free.position;
        aim_camera(&mut free, subject, false);
        assert_eq!(free.free.position, before);
    }

    #[test]
    fn camera_falls_back_to_a_living_player() {
        let mut dead = state();
        dead.alive = false;
        let mut living = state();
        living.id = PlayerId::new(Some(76561198000000002), Some(2));
        let states = [dead.clone(), living.clone()];
        assert_eq!(camera_subject(None, &states).unwrap().id, living.id);
        assert_eq!(camera_subject(Some(&dead.id), &states).unwrap().id, dead.id);
        assert!(camera_subject(None, &[dead]).is_none());
    }

    #[test]
    fn the_last_view_of_a_dead_player_stays() {
        let mut store = super::a2_action_tests::one_player_store();
        let player = &mut store.players[0];
        player.eye[600] = [5.0, 80.0];
        player.alive[601..700].fill(false);
        player.eye[601..700].fill([-89.0, 10.0]);
        let id = player.id.clone();
        let seen = |tick| last_seen(&store, store.player_row(&id, tick).unwrap());
        assert_eq!((seen(650).tick, seen(650).view.yaw), (Tick(600), 80.0));
        assert_eq!(seen(700).tick, Tick(700));
        store.players[0].alive.fill(false);
        assert_eq!(store.last_living_tick(&id, 650), None);
        assert_eq!(store.last_living_tick(&id, 5000), None);
    }

    #[test]
    fn follow_angle_persists_during_playback() {
        let mut camera = Camera::default();
        camera.set_mode(CameraMode::Follow);
        camera.transition = None;
        camera.yaw_deg = 123.0;
        camera.pitch_deg = -27.0;
        camera.distance = 420.0;
        for i in 0..100 {
            let target = Some(WorldPoint::new(i as f32, i as f32 * 1.5, 12.0));
            DemoSightApp::sync_follow_camera_pose(&mut camera, target, 1.0 / 64.0);
            assert_eq!(camera.yaw_deg, 123.0);
            assert_eq!(camera.pitch_deg, -27.0);
            assert_eq!(camera.distance, 420.0);
        }
        camera.zoom(0.5);
        assert_eq!(camera.distance, 210.0);
        assert_eq!(camera.effective_distance, 560.0);
    }

    #[test]
    fn camera_mode_switch_starts_transition_once() {
        let mut camera = Camera::default();
        camera.set_mode(CameraMode::Follow);
        assert!(camera.transition.is_some());
        camera.update_transition(0.1);
        camera.update_transition(0.1);
        assert!(camera.transition.is_none());
        camera.set_mode(CameraMode::Follow);
        assert!(camera.transition.is_none());
    }
}

#[cfg(test)]
mod a5_model_animation_tests {

    #[test]
    fn ct_uses_ct_model_id_and_t_uses_t_model_id() {
        // Mirror the deterministic model-id rule used by update_scene_actors: team prefix
        // plus the selected team model set, so CT and T never share a skin cache slot.
        let ct = demosight_assets::model::select_model(
            demosight_assets::model::AgentTeam::CounterTerrorist,
            None,
            |p| demosight_assets::model::CT_TEAM_MODELS.contains(&p),
        );
        let t = demosight_assets::model::select_model(
            demosight_assets::model::AgentTeam::Terrorist,
            None,
            |p| demosight_assets::model::T_TEAM_MODELS.contains(&p),
        );
        let ct_path = ct.selected.expect("ct model").path;
        let t_path = t.selected.expect("t model").path;
        assert!(ct_path.contains("ctm_"));
        assert!(t_path.contains("tm_"));
        let ct_id = format!("ct:{ct_path}");
        let t_id = format!("t:{t_path}");
        assert_ne!(ct_id, t_id);
    }

    #[test]
    fn ct_and_t_selection_fallback_records_diagnostics() {
        let missing_ct = demosight_assets::model::select_model(
            demosight_assets::model::AgentTeam::CounterTerrorist,
            Some("characters/models/custom/broken.vmdl_c"),
            |p| demosight_assets::model::T_TEAM_MODELS.contains(&p),
        );
        assert!(missing_ct.used_fallback);
        assert_eq!(
            missing_ct.selected.unwrap().source,
            demosight_assets::model::ModelSource::OpposingTeamFallback
        );
        assert!(!missing_ct.diagnostics.is_empty());
    }
}

#[cfg(test)]
mod t3_model_upload_tests {
    use super::*;

    fn fake_weapon(session: u64, name: &str) -> PendingModelUpload {
        PendingModelUpload::Weapon {
            session_id: SessionId(session),
            model_id: format!("weapon:{name}"),
            prepared: Box::new(demosight_render3d::PreparedAgentModel::from_glb(&[], name)),
            held: Box::new(HeldWeapon {
                grip: demosight_assets::animation::Affine3::IDENTITY,
                skeleton: None,
                clips: demosight_assets::weapons::FirstPersonClips::default(),
            }),
        }
    }

    #[test]
    fn take_next_pending_upload_skips_stale_sessions_and_pops_one() {
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(fake_weapon(1, "stale_a"));
        queue.push_back(fake_weapon(2, "current_a"));
        queue.push_back(fake_weapon(2, "current_b"));

        let first = take_next_pending_upload(&mut queue, Some(SessionId(2)));
        assert!(matches!(
            first,
            Some(PendingModelUpload::Weapon { model_id, .. }) if model_id == "weapon:current_a"
        ));
        assert_eq!(queue.len(), 1);

        let second = take_next_pending_upload(&mut queue, Some(SessionId(2)));
        assert!(matches!(
            second,
            Some(PendingModelUpload::Weapon { model_id, .. }) if model_id == "weapon:current_b"
        ));
        assert!(queue.is_empty());
        assert!(take_next_pending_upload(&mut queue, Some(SessionId(2))).is_none());
    }
}

#[cfg(test)]
mod fullscreen_layout_tests {
    use super::*;
    use demosight_platform::window::{WindowLayouts, WindowPlacement, load_window_layouts_text};
    use std::time::Duration;

    #[test]
    fn a_player_in_a_test_never_saves_into_the_users_folder() {
        let mut app = DemoSightApp::new(&eframe::CreationContext::_new_kittest(
            egui::Context::default(),
        ));
        let tests =
            std::env::temp_dir().join(format!("demosight-app-tests-{}", std::process::id()));
        assert_eq!(demosight_platform::app_data_dir(), tests);
        app.set_hotkeys_enabled(false);
        assert!(tests.join("b1-settings.json").exists());
    }

    #[test]
    fn closing_the_window_keeps_what_the_open_settings_sheet_changed() {
        let mut app = DemoSightApp::new(&eframe::CreationContext::_new_kittest(
            egui::Context::default(),
        ));
        app.set_hotkeys_enabled(false);
        let _ = std::fs::remove_file(crate::audio_settings::audio_settings_path());
        app.review.settings = Some(Default::default());
        eframe::App::on_exit(&mut app);
        assert!(crate::audio_settings::audio_settings_path().exists());
        assert!(app.review.settings.is_none());
    }

    #[test]
    fn fullscreen_never_overwrites_saved_window_layout() {
        let dir = std::env::temp_dir().join(format!(
            "otto-t1-fullscreen-layout-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout_path = dir.join("window-layout.json");

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = DemoSightApp::new(&cc);
        app.set_hotkeys_enabled(false);
        app.window_controller = crate::window_controller::WindowController::new(
            WindowLayouts::default(),
            layout_path.clone(),
        );
        app.window_sync_done = true;

        let normal = WindowPlacement::new(100, 80, 1480, 900);
        let fullscreen_rect = WindowPlacement::new(0, 0, 2560, 1440);
        let t0 = Instant::now();

        app.sync_live_window_placement(Some(normal), false, t0);
        app.window_controller.flush(t0);
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        // Request entering fullscreen: transition frame still reports native_fullscreen = false.
        app.set_fullscreen(true);
        app.sync_live_window_placement(Some(fullscreen_rect), false, t0 + Duration::from_secs(1));
        app.window_controller.flush(t0 + Duration::from_secs(1));
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        // Active fullscreen frame.
        app.sync_live_window_placement(Some(fullscreen_rect), true, t0 + Duration::from_secs(2));
        app.window_controller.flush(t0 + Duration::from_secs(2));
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        // Request exiting fullscreen: transition frame still reports native_fullscreen = true.
        app.set_fullscreen(false);
        app.sync_live_window_placement(Some(fullscreen_rect), true, t0 + Duration::from_secs(3));
        app.window_controller.flush(t0 + Duration::from_secs(3));
        assert_eq!(app.window_controller.layouts().normal, Some(normal));

        let loaded =
            load_window_layouts_text(&std::fs::read_to_string(&layout_path).unwrap(), None);
        assert_eq!(loaded.layouts.normal, Some(normal));

        // After exit completes, ordinary geometry updates resume.
        let resized = WindowPlacement::new(120, 90, 1500, 920);
        app.sync_live_window_placement(Some(resized), false, t0 + Duration::from_secs(4));
        app.window_controller.flush(t0 + Duration::from_secs(4));
        assert_eq!(app.window_controller.layouts().normal, Some(resized));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
