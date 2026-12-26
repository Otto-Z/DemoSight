//! Evidence capture: drives the real window through fixed viewing scenarios, records frame
//! times while the demo is playing and saves one window screenshot per scenario.
//!
//! Enabled only when `DEMOSIGHT_CAPTURE_DIR` (or legacy `OTTO_CAPTURE_DIR`) is set, for example:
//! `DEMOSIGHT_CAPTURE_DIR=out demosight match.dem`. Results go to that directory as
//! `<scenario>.png` plus `capture.json`, and the window closes when the run is finished.
//! `DEMOSIGHT_CAPTURE_SCENES` may name a text file with more pictures to take, see [`Scene`].

use crate::app::DemoSightApp;
use crate::review::state::{Tab, View};
use demosight_domain::{EventKind, PlayerId, Team, WorldPoint};
use demosight_render3d::{CameraMode, FrameTimeStats};
use eframe::egui;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub const CAPTURE_DIR_ENV: &str = "DEMOSIGHT_CAPTURE_DIR";
pub const LEGACY_CAPTURE_DIR_ENV: &str = "OTTO_CAPTURE_DIR";
pub const CAPTURE_SCENES_ENV: &str = "DEMOSIGHT_CAPTURE_SCENES";
pub const LEGACY_CAPTURE_SCENES_ENV: &str = "OTTO_CAPTURE_SCENES";
/// How the names of the scenarios to go through begin, for example `01,08`. All without it.
pub const CAPTURE_ONLY_ENV: &str = "DEMOSIGHT_CAPTURE_ONLY";
pub const LEGACY_CAPTURE_ONLY_ENV: &str = "OTTO_CAPTURE_ONLY";

const WARMUP: Duration = Duration::from_millis(1500);
const MEASURE: Duration = Duration::from_secs(5);
const LOAD_TIMEOUT: Duration = Duration::from_secs(600);
const SEEK_COUNT: usize = 60;
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a scenario may wait for an export or for demos being read.
const WORK_TIMEOUT: Duration = Duration::from_secs(180);
/// Demos of the list that are read for the page over several matches.
const DEMOS_READ: usize = 3;

/// Capture output directory requested by the environment, if any.
pub fn capture_dir_from_env() -> Option<PathBuf> {
    [CAPTURE_DIR_ENV, LEGACY_CAPTURE_DIR_ENV]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scenario {
    name: &'static str,
    show: Show,
    camera: CameraMode,
    team: Team,
}

/// Which screen a scenario shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Show {
    /// Watching, with the panels or with nothing but the picture.
    Watch {
        view: View,
        panels: bool,
    },
    /// The first death of that player in the middle round, or else in the match.
    Replay,
    Page(Tab),
    Library,
    /// Choosing what of a replay to save as a video.
    Export,
    /// Watching while the video from before is being made.
    Exporting,
    /// The finished video.
    Exported,
    /// The numbers over several matches, once a few demos are read.
    Statistics,
}

const ONE: Show = Show::Watch {
    view: View::One,
    panels: true,
};
const PICTURE: Show = Show::Watch {
    view: View::One,
    panels: false,
};

const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "01-first-person-t",
        show: ONE,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "02-follow-ct",
        show: ONE,
        camera: CameraMode::Follow,
        team: Team::CounterTerrorist,
    },
    Scenario {
        name: "03-picture-first-person-t",
        show: PICTURE,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "04-picture-follow-t",
        show: PICTURE,
        camera: CameraMode::Follow,
        team: Team::Terrorist,
    },
    Scenario {
        name: "05-picture-first-person-ct",
        show: PICTURE,
        camera: CameraMode::FirstPerson,
        team: Team::CounterTerrorist,
    },
    Scenario {
        name: "06-map",
        show: Show::Watch {
            view: View::Map,
            panels: true,
        },
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "07-five",
        show: Show::Watch {
            view: View::Five,
            panels: true,
        },
        camera: CameraMode::FirstPerson,
        team: Team::CounterTerrorist,
    },
    Scenario {
        name: "08-replay",
        show: Show::Replay,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "09-utility",
        show: Show::Page(Tab::Utility),
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "10-summary",
        show: Show::Page(Tab::Summary),
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "11-library",
        show: Show::Library,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "12-export",
        show: Show::Export,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "13-exporting",
        show: Show::Exporting,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "14-exported",
        show: Show::Exported,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
    Scenario {
        name: "15-statistics",
        show: Show::Statistics,
        camera: CameraMode::FirstPerson,
        team: Team::Terrorist,
    },
];

/// How a scene gets to its tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrive {
    /// Playing at normal speed for the last second and a half.
    Play,
    /// Paused and jumped there.
    Jump,
    /// Paused and jumped there in the follow view, then changed to the scene's camera.
    Switch,
}

/// One picture of the 3D view at a tick of the demo, from a line `name|player|tick|camera|arrive`
/// where camera is `first` or `follow` and arrive is `play`, `jump` or `switch`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scene {
    name: String,
    player: String,
    tick: i32,
    camera: CameraMode,
    arrive: Arrive,
}

impl Scene {
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, player, tick, camera, arrive] = fields.as_slice() else {
            return None;
        };
        Some(Self {
            name: (*name).to_string(),
            player: (*player).to_string(),
            tick: tick.parse().ok()?,
            camera: match *camera {
                "first" => CameraMode::FirstPerson,
                "follow" => CameraMode::Follow,
                _ => return None,
            },
            arrive: match *arrive {
                "play" => Arrive::Play,
                "jump" => Arrive::Jump,
                "switch" => Arrive::Switch,
                _ => return None,
            },
        })
    }
}

/// The scenes in the file named by the environment. Empty lines and `#` lines are skipped.
fn only_from_env() -> Vec<String> {
    let text = [CAPTURE_ONLY_ENV, LEGACY_CAPTURE_ONLY_ENV]
        .into_iter()
        .find_map(|key| std::env::var(key).ok())
        .unwrap_or_default();
    let starts = text.split(',').map(str::trim).filter(|s| !s.is_empty());
    starts.map(str::to_owned).collect()
}

/// The first scenario from `from` on that `only` asks for.
fn scenario_from(from: usize, only: &[String]) -> Option<usize> {
    (from..SCENARIOS.len()).find(|&index| {
        let name = SCENARIOS[index].name;
        only.is_empty() || only.iter().any(|start| name.starts_with(start.as_str()))
    })
}

fn scenes_from_env() -> Result<Vec<Scene>, String> {
    let Some(path) = [CAPTURE_SCENES_ENV, LEGACY_CAPTURE_SCENES_ENV]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|value| !value.is_empty()))
    else {
        return Ok(Vec::new());
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("{}: {error}", Path::new(&path).display()))?;
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| Scene::parse(line).ok_or_else(|| format!("not a scene: {line}")))
        .collect()
}

#[derive(Debug, Clone, Serialize)]
struct SceneResult {
    name: String,
    player_found: bool,
    asked_tick: i32,
    tick: i32,
    screenshot: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ScenarioResult {
    name: String,
    frames: usize,
    mean_frame_ms: Option<f32>,
    fps: Option<f32>,
    worst_one_percent_ms: Option<f32>,
    /// CPU time spent inside the app's own per-frame UI/scene update, excluding presentation.
    mean_ui_cpu_ms: Option<f32>,
    draw_calls: u32,
    triangles: u64,
    start_tick: i32,
    end_tick: i32,
    selected_player: Option<String>,
    selected_alive: bool,
    /// Horizontal distance between the 3D camera and the selected player, in Hammer units.
    camera_to_selected: Option<f32>,
    window_focused: bool,
    screenshot: Option<String>,
}

#[derive(Debug, Serialize)]
struct CaptureReport {
    demo: String,
    map: String,
    adapter: String,
    window_points: [f32; 2],
    pixels_per_point: f32,
    demo_load_ms: Option<u64>,
    map_load_ms: Option<u64>,
    /// Set when the 3D map could not be loaded; the scenarios then only show the demo itself.
    failure: Option<String>,
    scenarios: Vec<ScenarioResult>,
    /// Frame times while jumping to a different tick on every frame in the 3D view.
    seek_frames: usize,
    seek_mean_ms: Option<f32>,
    seek_worst_one_percent_ms: Option<f32>,
    scenes: Vec<SceneResult>,
}

enum Phase {
    Loading {
        since: Instant,
    },
    Warmup {
        until: Instant,
    },
    Measure {
        until: Instant,
        start_tick: i32,
    },
    Screenshot {
        since: Instant,
    },
    Seeking {
        remaining: usize,
    },
    Scene {
        index: usize,
        since: Instant,
        switched: bool,
    },
    ScenePicture {
        index: usize,
        since: Instant,
    },
    Done,
}

pub struct CaptureRun {
    dir: PathBuf,
    phase: Phase,
    index: usize,
    only: Vec<String>,
    start_tick: i32,
    frames: FrameTimeStats,
    ui_cpu_ms: Vec<f32>,
    last_frame: Option<Instant>,
    screenshot: Option<Receiver<Result<(), String>>>,
    results: Vec<ScenarioResult>,
    scenes: Vec<Scene>,
    scene_results: Vec<SceneResult>,
    failure: Option<String>,
}

impl CaptureRun {
    pub fn new(dir: PathBuf) -> Self {
        let scenes = scenes_from_env().unwrap_or_else(|error| {
            tracing::error!(%error, "capture scenes could not be read");
            Vec::new()
        });
        Self {
            dir,
            phase: Phase::Loading {
                since: Instant::now(),
            },
            index: 0,
            only: only_from_env(),
            start_tick: 0,
            frames: FrameTimeStats::new(100_000),
            ui_cpu_ms: Vec::new(),
            last_frame: None,
            screenshot: None,
            results: Vec::new(),
            scenes,
            scene_results: Vec::new(),
            failure: None,
        }
    }

    /// Advance after one app frame. `ui_cpu` is the time the app spent building that frame.
    pub fn after_frame(&mut self, app: &mut DemoSightApp, ctx: &egui::Context, ui_cpu: Duration) {
        let now = Instant::now();
        let interval = self.last_frame.replace(now).map(|last| now - last);
        match self.phase {
            Phase::Loading { since } => {
                let map_ready = app.map.is_some() && !app.map_upload_pending;
                if app.game().is_some() && (map_ready || app.error.is_some()) {
                    self.failure = app.error.clone();
                    self.start_tick = action_tick(app);
                    if let Some(first) = scenario_from(0, &self.only) {
                        self.index = first;
                        self.begin_scenario(app, now);
                    } else {
                        self.failure = Some("no scenario begins like that".into());
                        self.finish(app, ctx);
                    }
                } else if app.error.is_some() && app.demo.is_none() || now - since > LOAD_TIMEOUT {
                    self.failure = app
                        .error
                        .clone()
                        .or_else(|| Some("timed out while loading demo and map".into()));
                    self.finish(app, ctx);
                }
            }
            Phase::Warmup { until } => {
                let waits_for_work = match SCENARIOS[self.index].show {
                    Show::Exported => app.review.export.done().is_some(),
                    Show::Statistics => app.review.history.progress().is_some(),
                    _ => false,
                };
                if now >= until && (!waits_for_work || now - until > WORK_TIMEOUT) {
                    self.frames = FrameTimeStats::new(100_000);
                    self.ui_cpu_ms.clear();
                    self.phase = Phase::Measure {
                        until: now + MEASURE,
                        start_tick: app.clock.exact_tick().get(),
                    };
                }
            }
            Phase::Measure { until, start_tick } => {
                if let Some(interval) = interval {
                    self.frames.record_ms(interval.as_secs_f32() * 1000.0);
                }
                self.ui_cpu_ms.push(ui_cpu.as_secs_f32() * 1000.0);
                if now >= until {
                    self.record_result(app, ctx, start_tick);
                    app.clock.pause();
                    self.request_screenshot(ctx, SCENARIOS[self.index].name);
                    self.phase = Phase::Screenshot { since: now };
                }
            }
            Phase::Screenshot { since } => {
                if let Some(saved) = self.screenshot_saved(now - since) {
                    if let Some(result) = self.results.last_mut().filter(|_| saved) {
                        result.screenshot = Some(format!("{}.png", result.name));
                    }
                    if let Some(next) = scenario_from(self.index + 1, &self.only) {
                        self.index = next;
                        self.begin_scenario(app, now);
                    } else {
                        show(app, ONE, CameraMode::FirstPerson);
                        self.frames = FrameTimeStats::new(SEEK_COUNT);
                        self.phase = Phase::Seeking {
                            remaining: SEEK_COUNT,
                        };
                        seek_spread(app, SEEK_COUNT);
                    }
                }
            }
            Phase::Seeking { remaining } => {
                if let Some(interval) = interval {
                    self.frames.record_ms(interval.as_secs_f32() * 1000.0);
                }
                if remaining > 1 {
                    seek_spread(app, remaining - 1);
                    self.phase = Phase::Seeking {
                        remaining: remaining - 1,
                    };
                } else {
                    self.begin_scene(app, ctx, 0, now);
                }
            }
            Phase::Scene {
                index,
                since,
                switched,
            } => {
                let scene = self.scenes[index].clone();
                let waited = now - since;
                let there = match scene.arrive {
                    Arrive::Play => {
                        app.clock.exact_tick().get() >= scene.tick || waited > SCREENSHOT_TIMEOUT
                    }
                    Arrive::Jump | Arrive::Switch => waited >= WARMUP,
                };
                if there && scene.arrive == Arrive::Switch && !switched {
                    app.set_camera_mode(scene.camera);
                    self.phase = Phase::Scene {
                        index,
                        since: now,
                        switched: true,
                    };
                } else if there {
                    app.clock.pause();
                    app.invalidate_scene_cache();
                    self.scene_results.push(SceneResult {
                        name: scene.name.clone(),
                        player_found: player_named(app, &scene.player, scene.tick).is_some(),
                        asked_tick: scene.tick,
                        tick: app.clock.exact_tick().get(),
                        screenshot: None,
                    });
                    self.request_screenshot(ctx, &scene.name);
                    self.phase = Phase::ScenePicture { index, since: now };
                }
            }
            Phase::ScenePicture { index, since } => {
                if let Some(saved) = self.screenshot_saved(now - since) {
                    if let Some(result) = self.scene_results.last_mut().filter(|_| saved) {
                        result.screenshot = Some(format!("{}.png", result.name));
                    }
                    self.begin_scene(app, ctx, index + 1, now);
                }
            }
            Phase::Done => {}
        }
        ctx.request_repaint();
    }

    fn begin_scenario(&mut self, app: &mut DemoSightApp, now: Instant) {
        let scenario = SCENARIOS[self.index];
        app.leave_replay();
        app.move_clock(self.start_tick);
        let player = first_alive(app, scenario.team, self.start_tick)
            .and_then(|id| app.game()?.player_of(&id));
        if let Some(player) = player {
            app.choose_player(player);
        }
        show(app, scenario.show, scenario.camera);
        if scenario.show == Show::Exporting && app.prepare_clip().is_some() {
            app.start_clip(self.dir.join("export.mp4"));
        }
        self.phase = Phase::Warmup {
            until: now + WARMUP,
        };
    }

    /// Go to the start of a scene, or finish the run after the last one.
    fn begin_scene(
        &mut self,
        app: &mut DemoSightApp,
        ctx: &egui::Context,
        index: usize,
        now: Instant,
    ) {
        let Some(scene) = self.scenes.get(index).cloned() else {
            self.finish(app, ctx);
            return;
        };
        let lead = if scene.arrive == Arrive::Play {
            (app.clock.tick_rate() * WARMUP.as_secs_f32()) as i32
        } else {
            0
        };
        app.leave_replay();
        app.move_clock(scene.tick - lead);
        let player =
            player_named(app, &scene.player, scene.tick).and_then(|id| app.game()?.player_of(&id));
        if let Some(player) = player {
            app.choose_player(player);
        }
        app.show_input_panel = false;
        let camera = if scene.arrive == Arrive::Switch {
            CameraMode::Follow
        } else {
            scene.camera
        };
        // The scenarios before end on another page; this goes back to watching, and plays.
        show(app, ONE, camera);
        if scene.arrive != Arrive::Play {
            app.clock.pause();
        }
        self.phase = Phase::Scene {
            index,
            since: now,
            switched: false,
        };
    }

    /// Whether the requested screenshot was written, once that is known.
    fn screenshot_saved(&mut self, waited: Duration) -> Option<bool> {
        let outcome = self
            .screenshot
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        if outcome.is_none() && waited <= SCREENSHOT_TIMEOUT {
            return None;
        }
        self.screenshot = None;
        if let Some(Err(error)) = &outcome {
            tracing::error!(%error, "capture screenshot failed");
        }
        Some(matches!(outcome, Some(Ok(()))))
    }

    fn record_result(&mut self, app: &DemoSightApp, ctx: &egui::Context, start_tick: i32) {
        let gpu = app
            .render3d
            .as_ref()
            .map(demosight_render3d::Render3d::gpu_stats)
            .unwrap_or_default();
        let selected = app.selected_player.as_ref().and_then(|id| {
            app.current_players
                .iter()
                .find(|snapshot| &snapshot.id == id)
        });
        let camera_eye = app
            .render3d
            .as_ref()
            .map(|renderer| renderer.camera.current_pose().eye);
        let mean = self.frames.mean_ms();
        self.results.push(ScenarioResult {
            name: SCENARIOS[self.index].name.to_string(),
            frames: self.ui_cpu_ms.len(),
            mean_frame_ms: mean,
            fps: mean.filter(|ms| *ms > 0.0).map(|ms| 1000.0 / ms),
            worst_one_percent_ms: self.frames.worst_one_percent_ms(),
            mean_ui_cpu_ms: (!self.ui_cpu_ms.is_empty())
                .then(|| self.ui_cpu_ms.iter().sum::<f32>() / self.ui_cpu_ms.len() as f32),
            draw_calls: gpu.draw_calls,
            triangles: gpu.triangles,
            start_tick,
            end_tick: app.clock.exact_tick().get(),
            selected_player: selected.map(|snapshot| snapshot.name.clone()),
            selected_alive: selected.is_some_and(|snapshot| snapshot.alive),
            camera_to_selected: camera_eye
                .zip(selected.and_then(|snapshot| snapshot.position))
                .map(|(eye, position)| horizontal_distance(eye, position)),
            window_focused: ctx.input(|input| input.viewport().focused.unwrap_or(false)),
            screenshot: None,
        });
    }

    fn request_screenshot(&mut self, ctx: &egui::Context, name: &str) {
        let (sender, receiver) = channel();
        let path = self.dir.join(format!("{name}.png"));
        let repaint = ctx.clone();
        ctx.request_screenshot(move |image| {
            // Dropping the result only happens after the capture gave up on this screenshot.
            let _ = sender.send(write_png(&path, &image));
            repaint.request_repaint();
        });
        self.screenshot = Some(receiver);
    }

    fn finish(&mut self, app: &DemoSightApp, ctx: &egui::Context) {
        let window = ctx.content_rect().size();
        let report = CaptureReport {
            demo: app
                .demo
                .as_ref()
                .and_then(|demo| demo.doc.path().file_name())
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default(),
            map: app
                .demo
                .as_ref()
                .map(|demo| demo.map_name.clone())
                .unwrap_or_default(),
            adapter: app
                .wgpu_state
                .as_ref()
                .map(|state| {
                    let info = state.adapter.get_info();
                    format!("{} ({:?})", info.name, info.backend)
                })
                .unwrap_or_default(),
            window_points: [window.x, window.y],
            pixels_per_point: ctx.pixels_per_point(),
            demo_load_ms: app.demo_load_ms,
            map_load_ms: app.map_load_ms,
            failure: self.failure.take(),
            seek_frames: if self.results.is_empty() {
                0
            } else {
                SEEK_COUNT
            },
            seek_mean_ms: self.frames.mean_ms(),
            seek_worst_one_percent_ms: self.frames.worst_one_percent_ms(),
            scenarios: std::mem::take(&mut self.results),
            scenes: std::mem::take(&mut self.scene_results),
        };
        if let Err(error) = write_report(&self.dir, &report) {
            tracing::error!(%error, "capture report could not be written");
        }
        self.phase = Phase::Done;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

fn show(app: &mut DemoSightApp, what: Show, camera: CameraMode) {
    if what == Show::Library {
        app.keep_cover();
        app.open_library();
        return;
    }
    if what == Show::Statistics {
        app.review.export.open = false;
        app.review.library = true;
        app.open_history();
        let mut demos = app.unread_demos();
        demos.truncate(DEMOS_READ);
        app.read_into_history(demos);
        return;
    }
    app.review.library = false;
    app.review.history.open = false;
    app.review.export.open = what == Show::Exported;
    app.review.panels = true;
    app.open_tab(Tab::Watch);
    app.show_view(View::One);
    app.set_camera_mode(camera);
    match what {
        Show::Watch { view, panels } => {
            app.show_view(view);
            app.review.panels = panels;
            app.clock.play();
        }
        Show::Exporting => app.clock.play(),
        Show::Replay | Show::Export => {
            let death = app.game().and_then(|game| {
                let round = game.round_at(app.clock.exact_tick().get());
                let deaths = game.deaths_of(app.review.selected);
                let here = deaths.iter().find(|death| death.round == round);
                here.or(deaths.first()).copied()
            });
            if let Some(death) = death {
                app.start_replay(death);
            }
            if what == Show::Export {
                app.start_choosing_clip();
            }
        }
        Show::Page(tab) => app.open_tab(tab),
        Show::Library | Show::Exported | Show::Statistics => {}
    }
}

/// A busy moment every scenario starts from: eight seconds before the first kill of the
/// middle round, so players, weapons and shots are all visible during the measurement.
fn action_tick(app: &DemoSightApp) -> i32 {
    let Some(demo) = &app.demo else {
        return 0;
    };
    let rounds = demo.doc.rounds();
    let Some(round) = rounds.get(rounds.len() / 2) else {
        return app.clock.first_tick().get();
    };
    let start = round.first_tick();
    let lead = (app.clock.tick_rate() * 8.0) as i32;
    demo.doc
        .events()
        .iter()
        .find(|event| event.kind == EventKind::Kill && round.contains(event.tick))
        .map(|event| (event.tick.get() - lead).max(start.get()))
        .unwrap_or(start.get())
}

/// Jump to one of `SEEK_COUNT` evenly spread ticks, as dragging the timeline would.
fn seek_spread(app: &mut DemoSightApp, step: usize) {
    let first = app.clock.first_tick().get() as f64;
    let last = app.clock.last_tick().get() as f64;
    app.clock
        .seek(first + (last - first) * step as f64 / (SEEK_COUNT + 1) as f64);
    app.invalidate_scene_cache();
}

fn first_alive(app: &DemoSightApp, team: Team, tick: i32) -> Option<PlayerId> {
    app.demo
        .as_ref()?
        .doc
        .tick_store()
        .players_at_fractional(tick as f64)
        .into_iter()
        .find(|state| state.team == team && state.alive && state.position.is_some())
        .map(|state| state.id)
}

/// `T` and `CT` stand for whoever of that team comes first and lives at `tick`, so that a list
/// of scenes needs no names.
fn player_named(app: &DemoSightApp, name: &str, tick: i32) -> Option<PlayerId> {
    match name {
        "T" => return first_alive(app, Team::Terrorist, tick),
        "CT" => return first_alive(app, Team::CounterTerrorist, tick),
        _ => {}
    }
    let players = app.demo.as_ref()?.doc.players();
    let player = players.iter().find(|player| player.name == name)?;
    Some(player.id.clone())
}

fn horizontal_distance(a: WorldPoint, b: WorldPoint) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

fn write_report(dir: &Path, report: &CaptureReport) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let json = serde_json::to_vec_pretty(report).map_err(|error| error.to_string())?;
    std::fs::write(dir.join("capture.json"), json).map_err(|error| error.to_string())
}

fn write_png(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        image.resolution()[0] as u32,
        image.resolution()[1] as u32,
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    let rgb: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
        .collect();
    writer
        .write_image_data(&rgb)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_names_are_unique_file_names() {
        let mut names: Vec<_> = SCENARIOS.iter().map(|scenario| scenario.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SCENARIOS.len());
        assert!(names.iter().all(|name| {
            name.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        }));
    }

    #[test]
    fn only_the_asked_scenarios_are_gone_through() {
        let through = |only: &[&str]| {
            let only: Vec<_> = only.iter().map(|start| start.to_string()).collect();
            let mut names = Vec::new();
            let mut at = scenario_from(0, &only);
            while let Some(index) = at {
                names.push(&SCENARIOS[index].name[..2]);
                at = scenario_from(index + 1, &only);
            }
            names
        };
        assert_eq!(through(&[]).len(), SCENARIOS.len());
        assert_eq!(through(&["08", "01"]), ["01", "08"]);
        assert!(through(&["99"]).is_empty());
    }

    #[test]
    fn a_scene_line_names_player_tick_camera_and_way_there() {
        let scene = Scene::parse("ak-reload | Player One | 90837 | first | switch");
        let expected = Scene {
            name: "ak-reload".into(),
            player: "Player One".into(),
            tick: 90837,
            camera: CameraMode::FirstPerson,
            arrive: Arrive::Switch,
        };
        assert_eq!(scene, Some(expected));
        assert_eq!(Scene::parse("ak-reload|Player One|soon|first|play"), None);
        assert_eq!(Scene::parse("ak-reload|Player One|1|above|play"), None);
        assert_eq!(Scene::parse("ak-reload|Player One|1|first"), None);
    }

    #[test]
    fn camera_distance_ignores_eye_height() {
        let eye = WorldPoint::new(3.0, 4.0, 500.0);
        assert_eq!(horizontal_distance(eye, WorldPoint::ZERO), 5.0);
    }

    #[test]
    fn png_round_trips_window_pixels() {
        let dir = std::env::temp_dir().join(format!("otto-capture-{}", std::process::id()));
        let path = dir.join("frame.png");
        let image = egui::ColorImage::new(
            [2, 1],
            vec![
                egui::Color32::from_rgb(10, 20, 30),
                egui::Color32::from_rgb(200, 100, 50),
            ],
        );
        write_png(&path, &image).expect("png written");
        let decoder = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&path).expect("png exists"),
        ));
        let mut reader = decoder.read_info().expect("png header");
        let mut pixels = vec![0; reader.output_buffer_size().expect("buffer size")];
        reader.next_frame(&mut pixels).expect("png frame");
        assert_eq!(pixels, [10, 20, 30, 200, 100, 50]);
        std::fs::remove_dir_all(&dir).expect("temp dir removed");
    }
}
