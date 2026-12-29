//! Application state and background loading for DemoSight.

mod background;
mod camera_sync;
mod practice;
mod scene_sync;
#[cfg(test)]
mod tests;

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
pub use camera_sync::first_person_input_from_state;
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

pub(super) fn take_next_pending_upload(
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
    pub(super) last_fg_poll: Option<Instant>,
    pub(super) last_monitors_poll: Option<Instant>,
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
    pub(super) loop_phases: std::collections::HashMap<String, f32>,
    pub(super) loop_tick: f64,
    pub clip_demand: demosight_assets::animation::ClipDemand,
    pub model_plan: demosight_assets::model::ModelPlan,
    pub world_item_timeline: crate::world_items::WorldItemTimeline,
    pub world_item_model_ids: std::collections::BTreeMap<String, String>,
    /// Put the follow camera behind the watched player on the next update.
    pub follow_from_behind: bool,
    /// Which pictures show the place where a dead player fell.
    pub(super) watching_fallen: [bool; demosight_render3d::FIVE_VIEW_COUNT],
    pub show_input_panel: bool,
    pub input_panel_expanded: bool,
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
    pub(super) pending_model_uploads: std::collections::VecDeque<PendingModelUpload>,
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
    pub(super) fullscreen_pending: Option<bool>,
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

pub(super) fn arms_model_id(team: Team) -> String {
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

impl DemoSightApp {
    /// A player without a window, for exporting clips.
    pub fn for_export(cc: &eframe::CreationContext<'_>) -> Self {
        Self::new_inner(cc, true)
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::new_inner(cc, false)
    }

    fn new_inner(cc: &eframe::CreationContext<'_>, is_export: bool) -> Self {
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
            !is_export && b1_settings.global_hotkeys_enabled,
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
            follow_from_behind: true,
            watching_fallen: [false; demosight_render3d::FIVE_VIEW_COUNT],
            show_input_panel: false,
            input_panel_expanded: false,
            input_panel_opacity: 0.72,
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
            is_export,
        };
        if !is_export {
            app.refresh_candidates();
        }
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
