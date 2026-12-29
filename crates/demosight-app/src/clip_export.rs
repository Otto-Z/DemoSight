//! Renders a stretch of the demo to a video file, without a window.
//!
//! The export has its own copy of the player: it steps that copy from frame to frame, reads
//! every picture back from the GPU and hands it to `demosight-clip`. The player on screen keeps
//! running meanwhile; both share the parsed demo, the map data and the GPU device.
//!
//! From the interface: build a [`ClipRequest`], then [`ClipExportJob::start`] it with
//! [`ClipSource::from_player`], and look at [`ClipExportJob::progress`] once per frame.

use crate::app::{BackgroundMsg, DemoSightApp, LoadedDemo};
use crate::audio_scene::{self, ListenerCameraMode};
use crate::clip_overlay::{self, ClipOverlay};
use crate::hud_settings::HudSettings;
use crate::render_settings::RenderSettings;
use demosight_audio::spatial::ListenerPose;
use demosight_audio::timeline::AudioTimeline;
use demosight_clip::moments::Match;
use demosight_clip::sound::{self, SoundSettings};
use demosight_clip::video::quantizer_for_size;
use demosight_clip::yuv::{self, YuvFrame};
use demosight_clip::{
    ClipCamera, ClipError, ClipFrame, ClipPlan, ClipSummary, ClipWriter, SOUND_SAMPLE_RATE,
    VideoQuality, VideoSettings,
};
use demosight_demo::DemoDocument;
use demosight_domain::Team;
use demosight_render3d::{CameraMode, CameraPose};
use eframe::{egui, egui_wgpu, wgpu};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Animations need a moment to settle before the first picture of a segment.
const WARM_UP_SECONDS: f64 = 1.0;
/// The GPU works on this many pictures while earlier ones are encoded.
const PICTURES_IN_FLIGHT: usize = 3;
const LOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// Weapon models arrive one by one, and nothing says which one is the last.
const WEAPONS_QUIET: Duration = Duration::from_millis(1500);
const WEAPONS_TIMEOUT: Duration = Duration::from_secs(60);
/// The part of a size limit that is used, because sizes are estimated from samples.
const SIZE_MARGIN: f64 = 0.85;
/// From here on, blocks and smeared walls are easy to see.
const POOR_QUANTIZER: u8 = 31;
/// Sizes to fall back to where a size limit would need more than that.
const SMALLER_HEIGHTS: [u32; 2] = [720, 540];
/// Where in the clip the samples are taken, and how many frames each has: one complete picture,
/// then as many of either kind of difference.
const SAMPLE_PLACES: [f64; 4] = [0.1, 0.4, 0.65, 0.9];
const SAMPLE_FRAMES: usize = 7;

#[derive(Debug, thiserror::Error)]
pub enum ClipExportError {
    #[error("已取消")]
    Cancelled,
    #[error("显卡出错：{0}")]
    Gpu(String),
    #[error("加载失败：{0}")]
    Load(String),
    #[error(transparent)]
    Clip(#[from] ClipError),
}

type Result<T> = std::result::Result<T, ClipExportError>;

#[derive(Debug, Clone)]
pub struct ClipRequest {
    pub plan: ClipPlan,
    /// Width and height in pixels, both even.
    pub size: [u32; 2],
    pub quality: VideoQuality,
    /// Lowers the quality, then the size of the picture, where the file would become larger than
    /// this many bytes.
    pub max_bytes: Option<u64>,
    /// Crosshair, player, kill feed and score on the picture.
    pub overlay: bool,
    pub sound: bool,
    pub output: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipProgress {
    Preparing,
    /// Rendering and encoding happen together.
    Rendering {
        done: usize,
        total: usize,
    },
    Finishing,
}

/// The kills and rounds of a demo, to pick moments from.
pub fn moments_of(document: &DemoDocument) -> Match<'_> {
    Match {
        kills: document.kills(),
        rounds: document.rounds(),
        tick_rate: f64::from(document.tick_store().tick_rate),
    }
}

/// An export running on its own thread. Dropping it cancels the export.
pub struct ClipExportJob {
    state: Arc<JobState>,
    result: Receiver<Result<ClipSummary>>,
}

struct JobState {
    progress: Mutex<ClipProgress>,
    cancelled: AtomicBool,
}

impl ClipExportJob {
    pub fn start(source: ClipSource, request: ClipRequest) -> std::io::Result<Self> {
        let state = Arc::new(JobState {
            progress: Mutex::new(ClipProgress::Preparing),
            cancelled: AtomicBool::new(false),
        });
        let (sender, result) = channel();
        let shared = state.clone();
        std::thread::Builder::new()
            .name("clip-export".into())
            .stack_size(16 << 20)
            .spawn(move || {
                let mut report = |progress| {
                    if let Ok(mut current) = shared.progress.lock() {
                        *current = progress;
                    }
                    !shared.cancelled.load(Ordering::Relaxed)
                };
                let outcome = ClipSession::from_player(source, &mut report)
                    .and_then(|mut session| session.export(&request, &mut report));
                if let Err(error) = &outcome {
                    tracing::warn!(%error, "clip export ended without a file");
                }
                // Nobody waits for a cancelled export.
                let _ = sender.send(outcome);
            })?;
        Ok(Self { state, result })
    }

    pub fn progress(&self) -> ClipProgress {
        self.state
            .progress
            .lock()
            .map_or(ClipProgress::Preparing, |progress| *progress)
    }

    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Relaxed);
    }

    /// The outcome, once and only once.
    pub fn finished(&self) -> Option<Result<ClipSummary>> {
        match self.result.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(ClipExportError::Load("导出意外停止".into())))
            }
        }
    }
}

impl Drop for ClipExportJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Progress of a multi-file batch export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipBatchProgress {
    /// 1-based index of the segment currently being exported.
    pub current: usize,
    pub total: usize,
    pub file_name: String,
    pub step: ClipProgress,
}

/// Result of a multi-file batch export.
#[derive(Debug, Clone)]
pub struct ClipBatchSummary {
    pub dir: PathBuf,
    pub files: Vec<ClipSummary>,
    pub cancelled: bool,
}

impl ClipBatchSummary {
    pub fn total_seconds(&self) -> f64 {
        self.files.iter().map(|file| file.seconds).sum()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

/// Exports several segments in sequence on a single background thread while reusing one
/// [`ClipSession`] (so the demo, map, and GPU resources are loaded only once).
pub struct ClipBatchExportJob {
    state: Arc<BatchJobState>,
    result: Receiver<Result<ClipBatchSummary>>,
}

struct BatchJobState {
    progress: Mutex<ClipBatchProgress>,
    cancelled: AtomicBool,
}

impl ClipBatchExportJob {
    pub fn start(
        source: ClipSource,
        dir: PathBuf,
        requests: Vec<ClipRequest>,
    ) -> std::io::Result<Self> {
        let total = requests.len();
        let first_name = requests
            .first()
            .and_then(|req| req.output.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let state = Arc::new(BatchJobState {
            progress: Mutex::new(ClipBatchProgress {
                current: usize::from(total > 0),
                total,
                file_name: first_name,
                step: ClipProgress::Preparing,
            }),
            cancelled: AtomicBool::new(false),
        });
        let (sender, result) = channel();
        let shared = state.clone();
        std::thread::Builder::new()
            .name("clip-batch-export".into())
            .stack_size(16 << 20)
            .spawn(move || {
                let outcome = run_batch_export(source, dir, requests, &shared);
                if let Err(error) = &outcome {
                    tracing::warn!(%error, "clip batch export ended without finishing");
                }
                let _ = sender.send(outcome);
            })?;
        Ok(Self { state, result })
    }

    pub fn progress(&self) -> ClipBatchProgress {
        self.state
            .progress
            .lock()
            .map(|progress| progress.clone())
            .unwrap_or_else(|_| ClipBatchProgress {
                current: 0,
                total: 0,
                file_name: String::new(),
                step: ClipProgress::Preparing,
            })
    }

    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Relaxed);
    }

    /// The outcome, once and only once.
    pub fn finished(&self) -> Option<Result<ClipBatchSummary>> {
        match self.result.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(ClipExportError::Load("导出意外停止".into())))
            }
        }
    }
}

impl Drop for ClipBatchExportJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn run_batch_export(
    source: ClipSource,
    dir: PathBuf,
    requests: Vec<ClipRequest>,
    shared: &BatchJobState,
) -> Result<ClipBatchSummary> {
    let total = requests.len();
    let update = |current: usize, file_name: &str, step: ClipProgress| -> bool {
        if let Ok(mut progress) = shared.progress.lock() {
            progress.current = current;
            progress.total = total;
            progress.file_name.clear();
            progress.file_name.push_str(file_name);
            progress.step = step;
        }
        !shared.cancelled.load(Ordering::Relaxed)
    };
    if requests.is_empty() {
        return Ok(ClipBatchSummary {
            dir,
            files: Vec::new(),
            cancelled: false,
        });
    }
    std::fs::create_dir_all(&dir)
        .map_err(|error| ClipExportError::Load(format!("无法创建输出文件夹：{error}")))?;
    let first_name = requests[0]
        .output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut init_report = |step: ClipProgress| update(1, &first_name, step);
    let mut session = ClipSession::from_player(source, &mut init_report)?;
    let mut done = Vec::with_capacity(total);
    for (index, request) in requests.iter().enumerate() {
        let name = request
            .output
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if shared.cancelled.load(Ordering::Relaxed) {
            return if done.is_empty() {
                Err(ClipExportError::Cancelled)
            } else {
                Ok(ClipBatchSummary {
                    dir,
                    files: done,
                    cancelled: true,
                })
            };
        }
        let mut step_report = |step: ClipProgress| update(index + 1, &name, step);
        match session.export(request, &mut step_report) {
            Ok(summary) => done.push(summary),
            Err(ClipExportError::Cancelled) => {
                return if done.is_empty() {
                    Err(ClipExportError::Cancelled)
                } else {
                    Ok(ClipBatchSummary {
                        dir,
                        files: done,
                        cancelled: true,
                    })
                };
            }
            Err(error) => return Err(error),
        }
    }
    Ok(ClipBatchSummary {
        dir,
        files: done,
        cancelled: false,
    })
}

/// What the player on screen has loaded, for an export to use as well.
pub struct ClipSource {
    demo: LoadedDemo,
    sound: Option<Arc<AudioTimeline>>,
    gpu: Gpu,
}

impl ClipSource {
    /// `None` until the demo and its 3D map are loaded.
    pub fn from_player(player: &DemoSightApp) -> Option<Self> {
        let demo = player.demo.as_ref()?;
        player.map.as_ref()?;
        let state = player.wgpu_state.as_ref()?;
        Some(Self {
            demo: LoadedDemo {
                session_id: demo.session_id,
                map_identity: demo.map_identity.clone(),
                doc: demo.doc.clone(),
                map_name: demo.map_name.clone(),
                bands: demo.bands.clone(),
                bounds: demo.bounds,
                diagnostics: Vec::new(),
                demo_hash: demo.demo_hash.clone(),
            },
            sound: player.audio_runtime.timeline.clone(),
            gpu: Gpu {
                instance: state.instance.clone(),
                adapter: state.adapter.clone(),
                device: state.device.clone(),
                queue: state.queue.clone(),
            },
        })
    }
}

struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Gpu {
    fn open() -> Result<Self> {
        let failed = |reason: String| ClipExportError::Gpu(reason);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|error| failed(error.to_string()))?;
        let mut limits = wgpu::Limits::default();
        limits.max_buffer_size = adapter.limits().max_buffer_size;
        limits.max_texture_array_layers = adapter.limits().max_texture_array_layers;
        let required_features = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("clip export"),
            required_features,
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|error| failed(error.to_string()))?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }
}

/// Returns false to cancel.
pub type Report<'a> = dyn FnMut(ClipProgress) -> bool + 'a;

fn check(report: &mut Report<'_>, progress: ClipProgress) -> Result<()> {
    if report(progress) {
        Ok(())
    } else {
        Err(ClipExportError::Cancelled)
    }
}

/// A player without a window, ready to export clips of one demo.
pub struct ClipSession {
    player: DemoSightApp,
    gpu: Gpu,
    overlay: OverlayPainter,
    has_map: bool,
}

impl ClipSession {
    pub fn from_player(source: ClipSource, report: &mut Report<'_>) -> Result<Self> {
        let ClipSource {
            mut demo,
            sound,
            gpu,
        } = source;
        let mut session = Self::new(gpu);
        let player = &mut session.player;
        let path = demo.doc.path().to_path_buf();
        demo.session_id = player.loading.begin_demo(path).0.session_id;
        // The player owns the receiver, so it is still there. It reads the map itself: the window
        // keeps nothing of it but what is on the graphics card.
        let _ = player.tx.send(BackgroundMsg::Demo {
            session_id: demo.session_id,
            result: Ok(demo),
        });
        session.wait_until_loaded(report)?;
        session.needs_map()?;
        session.player.audio_runtime.timeline = sound;
        Ok(session)
    }

    /// Load `demo` from disk. Without `needs_map`, players are shown in an empty world when the
    /// map cannot be read, which is only useful to test exporting.
    pub fn open(demo: &Path, needs_map: bool, report: &mut Report<'_>) -> Result<Self> {
        let mut session = Self::new(Gpu::open()?);
        session.player.open_demo(demo.to_path_buf());
        session.wait_until_loaded(report)?;
        if needs_map {
            session.needs_map()?;
        }
        let started = Instant::now();
        while session.player.audio_runtime.timeline.is_none()
            && session.player.audio_runtime.diagnostics.is_empty()
            && started.elapsed() < LOAD_TIMEOUT
        {
            session.wait_a_moment(report)?;
        }
        Ok(session)
    }

    fn needs_map(&self) -> Result<()> {
        if self.has_map {
            return Ok(());
        }
        let reason = self.player.error.clone();
        Err(ClipExportError::Load(
            reason.unwrap_or_else(|| "没有 3D 地图".into()),
        ))
    }

    fn new(gpu: Gpu) -> Self {
        let context = egui::Context::default();
        let mut creation = eframe::CreationContext::_new_kittest(context.clone());
        let format = wgpu::TextureFormat::Rgba8Unorm;
        creation.wgpu_render_state = Some(egui_wgpu::RenderState {
            adapter: gpu.adapter.clone(),
            available_adapters: Vec::new(),
            instance: gpu.instance.clone(),
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
            target_format: format,
            renderer: Arc::new(egui::mutex::RwLock::new(egui_wgpu::Renderer::new(
                &gpu.device,
                format,
                egui_wgpu::RendererOptions::default(),
            ))),
        });
        let mut player = DemoSightApp::for_export(&creation);
        // These are choices for the window, never saved from here.
        player.capture = None;
        player.pending_seek_tick = None;
        player.camera_settings.stretch_4_3 = false;
        player.render_settings = clip_look(player.render_settings.clone());
        Self {
            overlay: OverlayPainter::new(context, &gpu.device),
            player,
            gpu,
            has_map: false,
        }
    }

    pub fn player(&self) -> &DemoSightApp {
        &self.player
    }

    pub fn document(&self) -> Option<&Arc<DemoDocument>> {
        self.player.demo.as_ref().map(|demo| &demo.doc)
    }

    fn wait_a_moment(&mut self, report: &mut Report<'_>) -> Result<()> {
        check(report, ClipProgress::Preparing)?;
        self.player.poll_background();
        std::thread::sleep(Duration::from_millis(5));
        Ok(())
    }

    fn wait_until_loaded(&mut self, report: &mut Report<'_>) -> Result<()> {
        let started = Instant::now();
        while self.player.map.is_none() && self.player.error.is_none() {
            if started.elapsed() > LOAD_TIMEOUT {
                return Err(ClipExportError::Load("等待超时".into()));
            }
            self.wait_a_moment(report)?;
        }
        if self.player.demo.is_none() {
            let reason = self.player.error.clone().unwrap_or_default();
            return Err(ClipExportError::Load(reason));
        }
        self.has_map = self.player.map.is_some();
        self.player.upload_map_to_gpu();
        let started = Instant::now();
        let (mut models, mut last_arrival) = (0, Instant::now());
        while self.has_map
            && last_arrival.elapsed() < WEAPONS_QUIET
            && started.elapsed() < WEAPONS_TIMEOUT
        {
            self.wait_a_moment(report)?;
            let now = self.player.held_weapons.len() + self.player.arm_skeletons.len();
            // Finding the weapon files takes longer than reading one of them.
            if now != models || now == 0 && started.elapsed() < WEAPONS_QUIET * 4 {
                (models, last_arrival) = (now, Instant::now());
            }
        }
        Ok(())
    }

    /// Render, encode and write one clip. Nothing is left on disk after an error.
    pub fn export(
        &mut self,
        request: &ClipRequest,
        report: &mut Report<'_>,
    ) -> Result<ClipSummary> {
        check(report, ClipProgress::Preparing)?;
        let plan = &request.plan;
        let mut settings = VideoSettings {
            width: request.size[0],
            height: request.size[1],
            fps: plan.fps(),
            quantizer: request.quality.quantizer(),
        };
        settings.check()?;
        if let Some(max_bytes) = request.max_bytes {
            settings = self.fit(request, settings, max_bytes, report)?;
        }
        let size = [settings.width, settings.height];
        let mut writer = ClipWriter::new(settings)?;
        let mut pictures = PictureReader::new(&self.gpu.device, size);
        let total = plan.frame_count();
        let mut poses = Vec::with_capacity(total);
        for index in 0..total {
            check(report, ClipProgress::Rendering { done: index, total })?;
            let Some(frame) = plan.frame(index) else {
                break;
            };
            poses.push(self.render(request, frame, &mut pictures)?);
            if pictures.waiting() >= PICTURES_IN_FLIGHT {
                let (picture, is_cut) = pictures.read(&self.gpu.device)?;
                writer.push(picture, is_cut)?;
            }
        }
        check(report, ClipProgress::Finishing)?;
        while pictures.waiting() > 0 {
            let (picture, is_cut) = pictures.read(&self.gpu.device)?;
            writer.push(picture, is_cut)?;
        }
        if request.sound
            && let Some(sound) = self.sound(plan, &poses)
        {
            writer.set_sound(sound);
        }
        check(report, ClipProgress::Finishing)?;
        Ok(writer.finish(&request.output)?)
    }

    /// Settings with which the clip stays below `max_bytes`. A smaller picture looks better than a
    /// large one without detail, so the size goes down before the quality gets poor.
    fn fit(
        &mut self,
        request: &ClipRequest,
        mut settings: VideoSettings,
        max_bytes: u64,
        report: &mut Report<'_>,
    ) -> Result<VideoSettings> {
        let wanted = settings;
        loop {
            settings.quantizer = self.quantizer_for(
                request,
                &VideoSettings {
                    quantizer: wanted.quantizer,
                    ..settings
                },
                max_bytes,
                report,
            )?;
            let smaller = SMALLER_HEIGHTS.iter().find(|h| **h < settings.height);
            match smaller {
                Some(&height) if settings.quantizer > POOR_QUANTIZER => {
                    let width = f64::from(wanted.width) * f64::from(height);
                    settings.width = (width / f64::from(wanted.height) / 2.0).round() as u32 * 2;
                    settings.height = height;
                }
                _ => return Ok(settings),
            }
        }
    }

    /// Render a few short samples to learn how coarse the picture has to be for `max_bytes`.
    fn quantizer_for(
        &mut self,
        request: &ClipRequest,
        settings: &VideoSettings,
        max_bytes: u64,
        report: &mut Report<'_>,
    ) -> Result<u8> {
        let total = request.plan.frame_count();
        let size = [settings.width, settings.height];
        let mut pictures = PictureReader::new(&self.gpu.device, size);
        let mut samples: Vec<Vec<YuvFrame>> = Vec::new();
        for place in SAMPLE_PLACES {
            check(report, ClipProgress::Preparing)?;
            let first = (total as f64 * place) as usize;
            let mut sample = Vec::new();
            for index in first..(first + SAMPLE_FRAMES).min(total) {
                if let Some(mut frame) = request.plan.frame(index) {
                    frame.is_cut = index == first;
                    self.render(request, frame, &mut pictures)?;
                    sample.push(pictures.read(&self.gpu.device)?.0);
                }
            }
            samples.push(sample);
        }
        let seconds = request.plan.seconds();
        let sound = if request.sound {
            ClipWriter::sound_bytes(seconds)
        } else {
            0.0
        };
        let available = max_bytes as f64 * SIZE_MARGIN - sound;
        Ok(quantizer_for_size(settings, &samples, available / seconds)?)
    }

    /// Draw one frame and queue it for reading. Returns where the camera was.
    fn render(
        &mut self,
        request: &ClipRequest,
        frame: ClipFrame,
        pictures: &mut PictureReader,
    ) -> Result<CameraPose> {
        let plan = &request.plan;
        let step = 1.0 / f64::from(plan.fps());
        if frame.is_cut {
            self.cut_to(plan, frame, step);
        }
        self.show(frame.tick, step as f32);
        let overlay = request
            .overlay
            .then(|| OverlayFacts::collect(&self.player, plan, frame))
            .flatten();
        let Some(renderer) = self.player.render3d.as_mut() else {
            return Err(ClipExportError::Gpu("3D 渲染器不可用".into()));
        };
        renderer.resize_viewport(0, pictures.size);
        renderer.render();
        let pose = renderer.camera.current_pose();
        let Some(picture) = renderer.viewport_texture(0) else {
            return Err(ClipExportError::Gpu("3D 画面不可用".into()));
        };
        let mut commands = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let prepared = overlay.map(|facts| {
            self.overlay
                .paint(&self.gpu, &mut commands, picture, |painter, rect| {
                    facts.paint(painter, rect);
                })
        });
        pictures.copy(&self.gpu.device, &mut commands, picture, frame.is_cut);
        self.gpu.queue.submit(
            prepared
                .into_iter()
                .flatten()
                .chain(std::iter::once(commands.finish())),
        );
        pictures.submitted();
        Ok(pose)
    }

    /// Jump to the start of a segment and let the scene settle there.
    fn cut_to(&mut self, plan: &ClipPlan, frame: ClipFrame, step: f64) {
        let segment = &plan.segments()[frame.segment];
        let player = &mut self.player;
        player.select_player(segment.player.clone());
        player.set_camera_mode(camera_mode(segment.camera));
        player.follow_from_behind = true;
        player.invalidate_scene_cache();
        let steps = (WARM_UP_SECONDS / step).ceil();
        for back in (1..=steps as u32).rev() {
            let earlier = f64::from(back) * step * plan.tick_rate() * segment.speed;
            self.show(frame.tick - earlier, step as f32);
            self.gpu.queue.submit([]);
        }
        // The camera may have started somewhere else entirely.
        self.player.follow_from_behind = true;
        if let Some(renderer) = self.player.render3d.as_mut() {
            renderer.camera.transition = None;
        }
    }

    /// The same steps the window takes for a frame, at a chosen tick.
    fn show(&mut self, tick: f64, seconds: f32) {
        let player = &mut self.player;
        player.clock.seek(tick);
        player.sync_camera(seconds);
        player.update_scene_actors();
        player.place_viewmodels();
    }

    fn sound(&self, plan: &ClipPlan, poses: &[CameraPose]) -> Option<Vec<f32>> {
        let timeline = self.player.audio_runtime.timeline.as_ref()?;
        let document = self.document()?;
        let settings = SoundSettings {
            // The volume on this computer says nothing about how loud the file should be.
            master_volume: 1.0,
            group_volumes: self.player.audio_settings.group_volumes,
            muted_players: self.player.audio_settings.muted_players.clone(),
        };
        let listener = |index: usize, tick: f64| -> ListenerPose {
            let segment = &plan.segments()[index];
            let frames = plan.segment_frames(index);
            let seconds = (tick - segment.start_tick) / plan.tick_rate() / segment.speed;
            let shown = frames.start + (seconds * f64::from(plan.fps())) as usize;
            let pose = poses[shown.min(frames.end - 1)];
            let mode = match segment.camera {
                ClipCamera::FirstPerson => ListenerCameraMode::FirstPerson,
                ClipCamera::Follow => ListenerCameraMode::Follow,
            };
            audio_scene::build_listener(
                document,
                tick,
                Some(&segment.player),
                mode,
                audio_scene::CameraPose {
                    eye: pose.eye,
                    pitch_deg: pose.view.pitch,
                    yaw_deg: pose.view.yaw,
                },
                &mut Vec::new(),
            )
        };
        Some(sound::mix(
            plan,
            timeline,
            &settings,
            SOUND_SAMPLE_RATE,
            listener,
        ))
    }
}

/// A clip looks like the game: without the lines that help to analyse a demo. Smoke, fire and
/// bullet holes belong to the game.
fn clip_look(settings: RenderSettings) -> RenderSettings {
    RenderSettings {
        msaa_4x: true,
        xray_enabled: false,
        show_tracers: false,
        show_spray_paths: false,
        show_standard_spray: false,
        show_grenade_trails: false,
        show_impacts: true,
        show_smoke_soft: true,
        show_fire: true,
        ..settings
    }
}

fn camera_mode(camera: ClipCamera) -> CameraMode {
    match camera {
        ClipCamera::FirstPerson => CameraMode::FirstPerson,
        ClipCamera::Follow => CameraMode::Follow,
    }
}

/// Everything [`ClipOverlay`] borrows.
struct OverlayFacts {
    hud: crate::hud_data::HudModel,
    team: Team,
    first_person: bool,
    alive: bool,
    scoped: bool,
    player_speed_xy: f32,
    sniper_move_blur: bool,
    flash: f32,
    speed: f64,
    teams: HashMap<String, Team>,
}

impl OverlayFacts {
    fn collect(player: &DemoSightApp, plan: &ClipPlan, frame: ClipFrame) -> Option<Self> {
        let document = &player.demo.as_ref()?.doc;
        let segment = &plan.segments()[frame.segment];
        let settings = HudSettings {
            minimap_enabled: false,
            scoreboard_enabled: false,
            ..HudSettings::default()
        };
        let tick = player.clock.exact_tick().get();
        let player_speed_xy = document
            .tick_store()
            .velocity_at(&segment.player, tick)
            .map_or(0.0, |v| v[0].hypot(v[1]));
        let watched = player
            .current_players
            .iter()
            .find(|snapshot| snapshot.id == segment.player);
        Some(Self {
            hud: crate::hud_data::build_hud_model(document, Some(&segment.player), tick, &settings),
            team: watched.map_or(Team::Unknown, |snapshot| snapshot.team),
            first_person: segment.camera == ClipCamera::FirstPerson,
            alive: watched.is_some_and(|snapshot| snapshot.alive),
            scoped: watched.is_some_and(|snapshot| snapshot.is_scoped),
            player_speed_xy,
            sniper_move_blur: player.hud_settings.sniper_move_blur,
            flash: player.flash_overlay_alpha * player.hud_settings.flash_opacity(),
            speed: segment.speed,
            teams: player
                .current_players
                .iter()
                .map(|snapshot| (snapshot.name.clone(), snapshot.team))
                .collect(),
        })
    }

    fn paint(&self, painter: &egui::Painter, rect: egui::Rect) {
        let overlay = ClipOverlay {
            hud: &self.hud,
            team: self.team,
            first_person: self.first_person,
            alive: self.alive,
            scoped: self.scoped,
            player_speed_xy: self.player_speed_xy,
            sniper_move_blur: self.sniper_move_blur,
            flash: self.flash,
            speed: self.speed,
            team_of: &|name| self.teams.get(name).copied().unwrap_or(Team::Unknown),
        };
        clip_overlay::paint(painter, rect, &overlay);
    }
}

/// Draws egui shapes onto a finished 3D picture.
struct OverlayPainter {
    context: egui::Context,
    renderer: egui_wgpu::Renderer,
}

impl OverlayPainter {
    /// The overlay is laid out for a picture this many points high.
    const HEIGHT: f32 = 720.0;

    fn new(context: egui::Context, device: &wgpu::Device) -> Self {
        Self {
            context,
            renderer: egui_wgpu::Renderer::new(
                device,
                wgpu::TextureFormat::Rgba8Unorm,
                egui_wgpu::RendererOptions::default(),
            ),
        }
    }

    /// Returns commands that must run before `commands`.
    fn paint(
        &mut self,
        gpu: &Gpu,
        commands: &mut wgpu::CommandEncoder,
        picture: &wgpu::Texture,
        paint: impl Fn(&egui::Painter, egui::Rect),
    ) -> Vec<wgpu::CommandBuffer> {
        let size = [picture.width(), picture.height()];
        let scale = size[1] as f32 / Self::HEIGHT;
        let rect = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size[0] as f32 / scale, Self::HEIGHT),
        );
        self.context.set_pixels_per_point(scale);
        let input = egui::RawInput {
            screen_rect: Some(rect),
            ..Default::default()
        };
        let output = self.context.run_ui(input, |ui| {
            let layer = egui::LayerId::background();
            // The first time, the area egui thinks it has does not fit the scale yet.
            paint(&egui::Painter::new(ui.ctx().clone(), layer, rect), rect);
        });
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }
        let shapes = self.context.tessellate(output.shapes, scale);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: scale,
        };
        let prepared =
            self.renderer
                .update_buffers(&gpu.device, &gpu.queue, commands, &shapes, &screen);
        // egui blends its colours as they are stored, not as light.
        let view = picture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8Unorm),
            usage: Some(wgpu::TextureUsages::RENDER_ATTACHMENT),
            ..Default::default()
        });
        let mut pass = commands
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clip overlay"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        self.renderer.render(&mut pass, &shapes, &screen);
        drop(pass);
        for id in &output.textures_delta.free {
            self.renderer.free_texture(id);
        }
        prepared
    }
}

/// Brings finished pictures from the GPU to memory, a few frames behind the rendering.
struct PictureReader {
    size: [u32; 2],
    stride: u32,
    spare: Vec<wgpu::Buffer>,
    copying: Option<(wgpu::Buffer, bool)>,
    waiting: VecDeque<WaitingPicture>,
}

struct WaitingPicture {
    buffer: wgpu::Buffer,
    is_cut: bool,
    ready: Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
}

impl PictureReader {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let stride = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = |_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("clip picture"),
                size: u64::from(stride) * u64::from(size[1]),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };
        Self {
            size,
            stride,
            spare: (0..PICTURES_IN_FLIGHT).map(buffer).collect(),
            copying: None,
            waiting: VecDeque::new(),
        }
    }

    fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Record the copy; call [`Self::submitted`] when the commands are on their way.
    fn copy(
        &mut self,
        device: &wgpu::Device,
        commands: &mut wgpu::CommandEncoder,
        picture: &wgpu::Texture,
        is_cut: bool,
    ) {
        let buffer = self.spare.pop().unwrap_or_else(|| {
            let mut more = Self::new(device, self.size);
            more.spare.swap_remove(0)
        });
        commands.copy_texture_to_buffer(
            picture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: Some(self.size[1]),
                },
            },
            picture.size(),
        );
        self.copying = Some((buffer, is_cut));
    }

    fn submitted(&mut self) {
        let Some((buffer, is_cut)) = self.copying.take() else {
            return;
        };
        let (sender, ready) = channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                // The export may have been cancelled meanwhile.
                let _ = sender.send(result);
            });
        self.waiting.push_back(WaitingPicture {
            buffer,
            is_cut,
            ready,
        });
    }

    /// The oldest picture, and whether it starts a segment.
    fn read(&mut self, device: &wgpu::Device) -> Result<(YuvFrame, bool)> {
        let failed = |reason: String| ClipExportError::Gpu(reason);
        let picture = self
            .waiting
            .pop_front()
            .ok_or_else(|| failed("没有等待读取的画面".into()))?;
        let result = loop {
            match picture.ready.recv_timeout(Duration::ZERO) {
                Ok(result) => break result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    device
                        .poll(wgpu::PollType::wait_indefinitely())
                        .map_err(|error| failed(error.to_string()))?;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(failed("GPU 映射回调断开".into()));
                }
            }
        };
        result.map_err(|error| failed(error.to_string()))?;
        let frame = {
            let pixels = picture
                .buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|error| failed(error.to_string()))?;
            let [width, height] = self.size.map(|size| size as usize);
            yuv::from_rgba(&pixels, self.stride as usize, width, height)
        };
        picture.buffer.unmap();
        self.spare.push(picture.buffer);
        Ok((frame, picture.is_cut))
    }
}
