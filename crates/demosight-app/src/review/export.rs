//! Saving a moment as a video: the sheet to choose it on, and how far the export is.
//!
//! To take this feature out again, delete this file and what the compiler then complains about.

use super::library::Picked;
use super::names::map_label;
use super::overlays::{open_sheet, sheet_title};
use super::paint::{Canvas, put, radius};
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use crate::clip_export::{
    ClipBatchExportJob, ClipBatchSummary, ClipExportError, ClipExportJob, ClipProgress,
    ClipRequest, ClipSource, moments_of,
};
use demosight_clip::moments::Timing;
use demosight_clip::{ClipCamera, ClipPlan, ClipSegment, ClipSummary, VideoQuality};
use demosight_demo::DemoDocument;
use demosight_domain::DemoEvent;
use demosight_platform::dialogs::{self, FileKind};
use demosight_review::data::{Kill, KillRef, Metric, ReviewMatch, StatMoment};
use eframe::egui;
use egui::{Align2, Color32, Rect, Stroke, pos2, vec2};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FPS: u32 = 60;
/// How much of the match "from here" shows.
const FROM_HERE_SECONDS: f64 = 15.0;
const HEIGHTS: [(u32, &str); 3] = [(720, "720p"), (1080, "1080p"), (1440, "1440p")];
/// What chat programs commonly take without paying, with a little room.
const SMALL_FILE_BYTES: u64 = 9_500_000;
/// Longer names than this do not fit into every folder.
const LONGEST_NAME: usize = 90;

/// What the video shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Death(KillRef),
    RoundKills { player: usize, round: usize },
    MatchKills { player: usize },
    MatchKillFiles { player: usize },
    MatchMultiKillFiles { player: usize },
    FromHere { player: usize, tick: i32 },
}

/// One segment of a multi-file kill export.
#[derive(Debug, Clone)]
pub struct SegmentOrder {
    pub round_number: i32,
    pub kill_count: usize,
    pub file_name: String,
    pub plan: ClipPlan,
}

/// One line of the list to choose from.
struct Offer {
    title: String,
    about: String,
    file_name: String,
    plan: Result<ClipPlan, String>,
    batch: Option<Vec<SegmentOrder>>,
}

struct Form {
    offers: Vec<Offer>,
    chosen: usize,
}

/// An export that only misses the name of its file (or folder for batch exports).
enum Order {
    Single {
        source: ClipSource,
        request: ClipRequest,
    },
    Batch {
        source: ClipSource,
        segments: Vec<SegmentOrder>,
        size: [u32; 2],
        max_bytes: Option<u64>,
        overlay: bool,
        sound: bool,
    },
}

enum Running {
    Single { job: ClipExportJob, name: String },
    Batch { job: ClipBatchExportJob },
}

#[derive(Debug, Clone)]
enum Outcome {
    Single(ClipSummary),
    Batch(ClipBatchSummary),
}

struct Style {
    height: u32,
    small_file: bool,
    overlay: bool,
    sound: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            height: 1080,
            small_file: false,
            overlay: true,
            sound: true,
        }
    }
}

#[derive(Default)]
pub struct Export {
    pub open: bool,
    form: Option<Form>,
    style: Style,
    order: Option<Order>,
    running: Option<Running>,
    outcome: Option<Result<Outcome, String>>,
}

impl Export {
    /// How much of a running export is done.
    pub fn done(&self) -> Option<f32> {
        let running = self.running.as_ref()?;
        let step = match running {
            Running::Single { job, .. } => job.progress(),
            Running::Batch { job } => job.progress().step,
        };
        Some(match step {
            ClipProgress::Preparing => 0.0,
            ClipProgress::Rendering { done, total } => done as f32 / total.max(1) as f32,
            ClipProgress::Finishing => 1.0,
        })
    }

    /// What stays when another demo is opened: a running export goes on, but the moments to
    /// choose from were those of the last match.
    pub fn carried_over(self) -> Self {
        Self {
            open: false,
            form: None,
            order: None,
            ..self
        }
    }

    /// How many things there are to choose from.
    pub fn count(&self) -> usize {
        self.form.as_ref().map_or(0, |form| form.offers.len())
    }

    pub fn choose(&mut self, index: usize) {
        if let Some(form) = &mut self.form {
            form.chosen = index;
        }
    }
}

impl DemoSightApp {
    /// Offer what can be made of the moment on screen.
    pub fn start_choosing_clip(&mut self) {
        let Some(form) = self.clip_offers() else {
            return;
        };
        if self.review.replay.is_none() && self.review.export.running.is_none() {
            self.clock.pause();
        }
        let export = &mut self.review.export;
        export.form = Some(form);
        export.open = true;
        if export.running.is_none() {
            export.outcome = None;
        }
    }

    fn clip_offers(&self) -> Option<Form> {
        let game = self.game()?;
        let demo = self.demo.as_ref()?;
        let map = map_label(&demo.map_name);
        let (round, on_screen) = self.round_on_screen(&game)?;
        let player = self.review.watched();
        let death = match &self.review.replay {
            Some(replay) => Some(replay.at),
            None => self.death_on_screen(&game),
        };
        let kills = |only| !kills_of(&game, player, only).is_empty();
        let mut contents: Vec<Content> = death.map(Content::Death).into_iter().collect();
        if kills(Some(round)) {
            contents.push(Content::RoundKills { player, round });
        }
        if kills(None) {
            contents.push(Content::MatchKills { player });
            contents.push(Content::MatchKillFiles { player });
            let moments = moments_of(&demo.doc);
            let player_kills: Vec<&DemoEvent> = kills_of(&game, player, None)
                .into_iter()
                .filter_map(|kill| event_of(&game, &demo.doc, kill))
                .collect();
            let segments =
                moments.kill_segments(&game.players[player].id, &player_kills, Timing::KILL);
            let multikill_orders =
                filter_multikill_orders(kill_segment_orders(&game, &demo.doc, player, &segments));
            if !multikill_orders.is_empty() {
                contents.push(Content::MatchMultiKillFiles { player });
            }
        }
        let tick = self.clock.exact_tick().get();
        if self.review.replay.is_none() && tick < on_screen.end {
            contents.push(Content::FromHere { player, tick });
        }
        // Outside a replay the kills of the round come before the death.
        let first = |content: &Content| matches!(content, Content::RoundKills { .. });
        let chosen = match self.review.replay {
            Some(_) => 0,
            None => contents.iter().position(first).unwrap_or(0),
        };
        let offers: Vec<_> = contents
            .into_iter()
            .map(|content| Offer::new(&game, &demo.doc, &map, content))
            .collect();
        (!offers.is_empty()).then_some(Form { offers, chosen })
    }

    /// Ask where to put the file (or folder for a batch export). The export starts when that is
    /// answered.
    pub fn order_clip(&mut self) {
        let is_batch = self
            .review
            .export
            .form
            .as_ref()
            .and_then(|form| form.offers.get(form.chosen))
            .is_some_and(|offer| offer.batch.is_some());
        let Some(name) = self.prepare_clip() else {
            return;
        };
        if is_batch {
            self.ask(move || {
                dialogs::choose_save_folder("选择保存分段视频的文件夹", &name)
                    .map(Picked::VideoFolder)
            });
        } else {
            self.ask(move || {
                dialogs::choose_new_file("导出视频", FileKind::Video, &name).map(Picked::Video)
            });
        }
    }

    /// Keep what is chosen now for [`Self::start_clip`] / [`Self::start_clip_batch`].
    /// Returns a suggested file name.
    pub fn prepare_clip(&mut self) -> Option<String> {
        let Some(source) = ClipSource::from_player(self) else {
            self.review.say("3D 地图还没加载完，稍等一下再导出");
            return None;
        };
        let export = &mut self.review.export;
        let form = export.form.as_ref()?;
        let offer = form.offers.get(form.chosen)?;
        let height = export.style.height;
        let size = [height * 16 / 9, height];
        let max_bytes = export.style.small_file.then_some(SMALL_FILE_BYTES);
        let overlay = export.style.overlay;
        let sound = export.style.sound;
        if let Some(segments) = &offer.batch {
            let name = segments
                .first()
                .map(|seg| seg.file_name.clone())
                .unwrap_or_else(|| offer.file_name.clone());
            export.order = Some(Order::Batch {
                source,
                segments: segments.clone(),
                size,
                max_bytes,
                overlay,
                sound,
            });
            return Some(name);
        }
        let plan = offer.plan.clone().ok()?;
        let name = offer.file_name.clone();
        export.order = Some(Order::Single {
            source,
            request: ClipRequest {
                plan,
                size,
                quality: VideoQuality::Good,
                max_bytes,
                overlay,
                sound,
                output: PathBuf::new(),
            },
        });
        Some(name)
    }

    pub fn start_clip(&mut self, output: PathBuf) {
        let export = &mut self.review.export;
        let Some(Order::Single {
            source,
            mut request,
        }) = export.order.take()
        else {
            return;
        };
        let name = output.file_name().unwrap_or_default().to_string_lossy();
        let name = name.into_owned();
        request.output = output;
        export.outcome = None;
        match ClipExportJob::start(source, request) {
            Ok(job) => export.running = Some(Running::Single { job, name }),
            Err(error) => export.outcome = Some(Err(error.to_string())),
        }
    }

    pub fn start_clip_batch(&mut self, dir: PathBuf) {
        let export = &mut self.review.export;
        let Some(Order::Batch {
            source,
            segments,
            size,
            max_bytes,
            overlay,
            sound,
        }) = export.order.take()
        else {
            return;
        };
        let requests: Vec<ClipRequest> = segments
            .into_iter()
            .map(|seg| ClipRequest {
                plan: seg.plan,
                size,
                quality: VideoQuality::Good,
                max_bytes,
                overlay,
                sound,
                output: unique_output_path(&dir, &seg.file_name),
            })
            .collect();
        export.outcome = None;
        match ClipBatchExportJob::start(source, dir, requests) {
            Ok(job) => export.running = Some(Running::Batch { job }),
            Err(error) => export.outcome = Some(Err(error.to_string())),
        }
    }

    /// Look whether the export is done. Runs every frame, also when the sheet is closed.
    pub fn follow_clip(&mut self, ctx: &egui::Context) {
        let export = &mut self.review.export;
        let Some(running) = &export.running else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(100));
        match running {
            Running::Single { job, name } => {
                let Some(outcome) = job.finished() else {
                    return;
                };
                let words = match &outcome {
                    Ok(_) => format!("视频已存好：{name}"),
                    Err(ClipExportError::Cancelled) => "已取消导出".to_string(),
                    Err(error) => format!("视频没有导出：{error}"),
                };
                export.running = None;
                export.outcome = match outcome {
                    Err(ClipExportError::Cancelled) => None,
                    outcome => Some(outcome.map(Outcome::Single).map_err(|e| e.to_string())),
                };
                if !export.open {
                    self.review.say(words);
                }
            }
            Running::Batch { job } => {
                let Some(outcome) = job.finished() else {
                    return;
                };
                let words = match &outcome {
                    Ok(summary) if summary.cancelled => {
                        format!("已取消，保留 {} 个视频", summary.files.len())
                    }
                    Ok(summary) => format!("已存好 {} 个视频", summary.files.len()),
                    Err(ClipExportError::Cancelled) => "已取消导出".to_string(),
                    Err(error) => format!("视频没有导出：{error}"),
                };
                export.running = None;
                export.outcome = match outcome {
                    Err(ClipExportError::Cancelled) => None,
                    outcome => Some(outcome.map(Outcome::Batch).map_err(|e| e.to_string())),
                };
                if !export.open {
                    self.review.say(words);
                }
            }
        }
    }

    pub fn draw_clip_sheet(&mut self, c: &mut Canvas<'_>) {
        const WIDTH: f32 = 560.0;
        // A dialog that was cancelled leaves its order behind.
        if self.review.asking.is_none() {
            self.review.export.order = None;
        }
        let export = &self.review.export;
        let asked = export.running.is_none() && export.outcome.is_none();
        let offers = export.count();
        let height = if asked {
            20.0 + 48.0 + offers as f32 * OFFER + 22.0 + 4.0 * STYLE + 74.0
        } else {
            262.0
        };
        let window = c.backdrop.window;
        let size = vec2(WIDTH, height.min(window.height() - 32.0));
        let sheet = Rect::from_center_size(window.center(), size);
        let mut close = open_sheet(c, sheet);
        let inner = Rect::from_min_max(sheet.min + vec2(26.0, 20.0), sheet.max - vec2(26.0, 20.0));
        let title = inner.with_max_x(sheet.right() - 20.0);
        close |= sheet_title(c, title, "导出视频");
        if asked {
            self.draw_clip_form(c, inner);
        } else if self.review.export.running.is_some() {
            close |= self.draw_clip_progress(c, inner);
        } else {
            close |= self.draw_clip_outcome(c, inner);
        }
        if close {
            self.review.export.open = false;
        }
    }

    fn draw_clip_form(&mut self, c: &mut Canvas<'_>, inner: Rect) {
        let export = &mut self.review.export;
        let Some(form) = &mut export.form else {
            return;
        };
        let foot = inner.bottom() - 36.0;
        let list = Rect::from_min_max(
            pos2(inner.left(), inner.top() + 48.0),
            pos2(inner.right(), foot - 18.0),
        );
        let style = &mut export.style;
        c.scroll("clip", list, |c| {
            for (index, offer) in form.offers.iter().enumerate() {
                if offer_row(c, offer, index == form.chosen) {
                    form.chosen = index;
                }
            }
            c.row(22.0);
            let heights = HEIGHTS.map(|(height, label)| (label, style.height == height));
            if let Some(pressed) = pick(c, "清晰度", &heights) {
                style.height = HEIGHTS[pressed].0;
            }
            let sizes = [
                ("不限", !style.small_file),
                ("10 MB 以内", style.small_file),
            ];
            if let Some(pressed) = pick(c, "文件大小", &sizes) {
                style.small_file = pressed == 1;
            }
            for (value, title) in [
                (&mut style.overlay, "准星、比分和击杀信息"),
                (&mut style.sound, "声音"),
            ] {
                if let Some(pressed) = pick(c, title, &[("有", *value), ("没有", !*value)]) {
                    *value = pressed == 0;
                }
            }
        });

        let Some(offer) = form.offers.get(form.chosen) else {
            return;
        };
        let (words, color) = match (&offer.plan, &offer.batch) {
            (Ok(plan), Some(orders)) => (
                format!("共 {} 段，总长 {}", orders.len(), length(plan.seconds())),
                theme::second(),
            ),
            (Ok(plan), None) => (
                format!("片段长 {}", length(plan.seconds())),
                theme::second(),
            ),
            (Err(why), _) => (why.clone(), theme::RED_TEXT),
        };
        let middle = foot + 18.0;
        let line = Line::new(&words, text(13.5, color)).within(inner.width() - 150.0);
        let at = pos2(inner.left(), middle);
        put(c.painter(), at, Align2::LEFT_CENTER, line);
        let button = Rect::from_min_max(pos2(inner.right() - 132.0, foot), inner.right_bottom());
        let ready = offer.plan.is_ok()
            && offer.batch.as_ref().is_none_or(|b| !b.is_empty())
            && self.review.asking.is_none();
        let label = if self.review.asking.is_some() {
            "正在选位置…"
        } else {
            "选位置并导出"
        };
        if ready {
            if c.main_button(button, label).clicked() {
                self.order_clip();
            }
        } else {
            c.painter()
                .rect_filled(button, radius(button.height() / 2.0), white(0.1));
            let line = Line::new(label, text(13.5, theme::third()));
            put(c.painter(), button.center(), Align2::CENTER_CENTER, line);
        }
    }

    /// Returns whether to close the sheet.
    fn draw_clip_progress(&mut self, c: &mut Canvas<'_>, inner: Rect) -> bool {
        let export = &self.review.export;
        let (Some(done), Some(running)) = (export.done(), &export.running) else {
            return false;
        };
        let (words, detail) = match running {
            Running::Single { job, name } => {
                let words = match job.progress() {
                    ClipProgress::Preparing => "正在准备".to_string(),
                    ClipProgress::Rendering { .. } => format!("{:.0}%", done * 100.0),
                    ClipProgress::Finishing => "正在写入文件".to_string(),
                };
                (words, name.clone())
            }
            Running::Batch { job } => {
                let progress = job.progress();
                let words = format!("第 {} 段，共 {} 段", progress.current, progress.total);
                let detail = match progress.step {
                    ClipProgress::Preparing => format!("{}（正在准备）", progress.file_name),
                    ClipProgress::Rendering { .. } => {
                        format!("{}（{:.0}%）", progress.file_name, done * 100.0)
                    }
                    ClipProgress::Finishing => format!("{}（正在写入文件）", progress.file_name),
                };
                (words, detail)
            }
        };
        draw_result(
            c,
            inner,
            &words,
            theme::TEXT,
            &[&detail, "导出在后面进行，可以先接着看"],
        );
        let track = Rect::from_min_size(inner.min + vec2(0.0, 104.0), vec2(inner.width(), 3.0));
        c.painter().rect_filled(track, radius(1.5), white(0.16));
        let part = track.with_max_x(track.left() + track.width() * done);
        c.painter().rect_filled(part, radius(1.5), theme::TEXT);
        let (first, second) = foot_buttons(inner, 84.0, 84.0);
        if c.quiet_button(second, "取消导出").clicked() {
            match running {
                Running::Single { job, .. } => job.cancel(),
                Running::Batch { job } => job.cancel(),
            }
        }
        c.main_button(first, "继续看").clicked()
    }

    /// Returns whether to close the sheet.
    fn draw_clip_outcome(&mut self, c: &mut Canvas<'_>, inner: Rect) -> bool {
        let Some(outcome) = &self.review.export.outcome else {
            return false;
        };
        let (first, second) = foot_buttons(inner, 112.0, 98.0);
        let mut again = false;
        let mut close = false;
        let mut failed = false;
        match outcome {
            Ok(Outcome::Single(summary)) => {
                let name = summary.path.file_name().unwrap_or_default();
                let about = format!(
                    "{}，{}p，{:.1} MB",
                    length(summary.seconds),
                    summary.size[1],
                    summary.bytes as f64 / 1e6
                );
                let lines = [&*name.to_string_lossy(), &about];
                draw_result(c, inner, "视频已存好", theme::TEXT, &lines);
                if c.main_button(first, "打开文件夹").clicked() {
                    close = true;
                    failed = dialogs::show_in_folder(&summary.path).is_err();
                }
                again = c.quiet_button(second, "再导出一段").clicked();
            }
            Ok(Outcome::Batch(summary)) => {
                let heading = if summary.cancelled {
                    format!("已取消，保留 {} 个视频", summary.files.len())
                } else {
                    format!("已存好 {} 个视频", summary.files.len())
                };
                let height = summary.files.first().map_or(1080, |f| f.size[1]);
                let about = format!(
                    "共 {}，{}p，{:.1} MB",
                    length(summary.total_seconds()),
                    height,
                    summary.total_bytes() as f64 / 1e6
                );
                let folder = summary.dir.to_string_lossy();
                let lines = [&*folder, &about];
                draw_result(c, inner, &heading, theme::TEXT, &lines);
                if c.main_button(first, "打开文件夹").clicked() {
                    close = true;
                    let target = summary
                        .files
                        .first()
                        .map(|f| f.path.as_path())
                        .unwrap_or(summary.dir.as_path());
                    failed = dialogs::show_in_folder(target).is_err();
                }
                again = c.quiet_button(second, "再导出一段").clicked();
            }
            Err(why) => {
                let lines = [why.as_str()];
                draw_result(c, inner, "视频没有导出", theme::RED_TEXT, &lines);
                again |= c.main_button(first, "重新选择").clicked();
            }
        }
        if again {
            self.review.export.outcome = None;
        }
        if failed {
            self.review.say("文件夹没能打开");
        }
        close
    }
}

impl Offer {
    fn new(game: &ReviewMatch, document: &DemoDocument, map: &str, content: Content) -> Self {
        let name = |player: usize| game.players[player].name.as_str();
        let number = |round: usize| game.rounds[round].number;
        let moments = moments_of(document);
        let kills = |player: usize, only: Option<usize>| {
            let kills: Vec<&DemoEvent> = kills_of(game, player, only)
                .into_iter()
                .filter_map(|kill| event_of(game, document, kill))
                .collect();
            let segments = moments.kill_segments(&game.players[player].id, &kills, Timing::KILL);
            (kills.len(), segments)
        };
        const AROUND_KILLS: &str = "每次击杀前 5 秒到后 2 秒";
        let (title, about, segments, batch) = match content {
            Content::Death(at) => {
                let kill = &game.rounds[at.round].kills[at.kill];
                let title = format!("{} 第 {} 回合阵亡", name(kill.victim), number(at.round));
                let about = match kill.attacker.filter(|killer| *killer != kill.victim) {
                    Some(killer) => format!(
                        "先看 {} 的视角，再用半速看 {} 的视角",
                        name(kill.victim),
                        name(killer)
                    ),
                    None => format!("看 {} 的视角", name(kill.victim)),
                };
                let segments = event_of(game, document, kill)
                    .map(|event| moments.death_segments(event, true))
                    .unwrap_or_default();
                (title, about, segments, None)
            }
            Content::RoundKills { player, round } => {
                let (count, segments) = kills(player, Some(round));
                let title = format!(
                    "{} 第 {} 回合的 {count} 次击杀",
                    name(player),
                    number(round)
                );
                (title, AROUND_KILLS.to_string(), segments, None)
            }
            Content::MatchKills { player } => {
                let (count, segments) = kills(player, None);
                let title = format!("{} 全场 {count} 次击杀", name(player));
                let about = format!("{AROUND_KILLS}，挨得近的连成一段");
                (title, about, segments, None)
            }
            Content::MatchKillFiles { player } => {
                let (count, segments) = kills(player, None);
                let orders = kill_segment_orders(game, document, player, &segments);
                let title = format!("{} 全场 {count} 次击杀（每段一个文件）", name(player));
                let about = format!("共 {} 段，{AROUND_KILLS}，分别存成独立文件", orders.len());
                (title, about, segments, Some(orders))
            }
            Content::MatchMultiKillFiles { player } => {
                let (_, all_segments) = kills(player, None);
                let orders = filter_multikill_orders(kill_segment_orders(
                    game,
                    document,
                    player,
                    &all_segments,
                ));
                let segments: Vec<ClipSegment> = orders
                    .iter()
                    .flat_map(|order| order.plan.segments().iter().cloned())
                    .collect();
                let title = format!(
                    "{} 全场多杀（{} 段，每段一个文件）",
                    name(player),
                    orders.len()
                );
                let about = format!("仅含 2 杀及以上，{AROUND_KILLS}，分别存成独立文件");
                (title, about, segments, Some(orders))
            }
            Content::FromHere { player, tick } => {
                let round = &game.rounds[game.round_at(tick)];
                let clock = round.clock(tick, game.tick_rate).text;
                let start_tick = f64::from(tick);
                let end = start_tick + FROM_HERE_SECONDS * f64::from(game.tick_rate);
                let segment = ClipSegment {
                    player: game.players[player].id.clone(),
                    camera: ClipCamera::FirstPerson,
                    start_tick,
                    end_tick: end.min(f64::from(round.end)),
                    speed: 1.0,
                };
                let title = format!("从现在开始的 {FROM_HERE_SECONDS:.0} 秒");
                let about = format!(
                    "{} 的视角，第 {} 回合 {clock} 起，到回合结束为止",
                    name(player),
                    round.number
                );
                (title, about, vec![segment], None)
            }
        };
        let file = match content {
            Content::FromHere { player, tick } => {
                let round = game.rounds[game.round_at(tick)].number;
                format!("{} 第 {round} 回合", name(player))
            }
            _ => title.clone(),
        };
        let rate = f64::from(game.tick_rate);
        Self {
            file_name: file_name(&format!("{map} {file}")),
            title,
            about,
            plan: ClipPlan::new(segments, rate, FPS).map_err(|error| error.to_string()),
            batch,
        }
    }
}

/// File name for one segment of a multi-file kill export, e.g. `03-R12-2kills.mp4`.
pub fn segment_file_name(index: usize, round_number: i32, kills: usize) -> String {
    let noun = if kills == 1 { "kill" } else { "kills" };
    format!("{:02}-R{:02}-{kills}{noun}.mp4", index, round_number.max(0))
}

/// Keep only multi-kill segments (`kill_count >= 2`) and renumber file names sequentially from
/// `01`.
pub fn filter_multikill_orders(orders: Vec<SegmentOrder>) -> Vec<SegmentOrder> {
    orders
        .into_iter()
        .filter(|order| order.kill_count >= 2)
        .enumerate()
        .map(|(new_index, mut order)| {
            order.file_name =
                segment_file_name(new_index + 1, order.round_number, order.kill_count);
            order
        })
        .collect()
}

/// Returns `dir.join(file_name)` if unused, or appends `-2`, `-3`, ... before `.mp4` so existing
/// files are never overwritten.
pub fn unique_output_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = file_name.strip_suffix(".mp4").unwrap_or(file_name);
    let mut n = 2usize;
    loop {
        let next = dir.join(format!("{stem}-{n}.mp4"));
        if !next.exists() {
            return next;
        }
        n += 1;
    }
}

/// Build per-segment export plans with round numbers, kill counts, and sequential file names.
pub fn kill_segment_orders(
    game: &ReviewMatch,
    document: &DemoDocument,
    player: usize,
    segments: &[ClipSegment],
) -> Vec<SegmentOrder> {
    let player_kills: Vec<(i32, i32)> = kills_of(game, player, None)
        .into_iter()
        .map(|kill| {
            let round_idx = game.round_at(kill.tick);
            (game.rounds[round_idx].number, kill.tick)
        })
        .collect();
    let rate = f64::from(document.tick_store().tick_rate);
    segments
        .iter()
        .enumerate()
        .filter_map(|(i, segment)| {
            let in_seg: Vec<(i32, i32)> = player_kills
                .iter()
                .copied()
                .filter(|&(_, tick)| {
                    let t = f64::from(tick);
                    t >= segment.start_tick && t <= segment.end_tick
                })
                .collect();
            let round_number = in_seg
                .first()
                .map(|(round, _)| *round)
                .unwrap_or_else(|| game.rounds[game.round_at(segment.start_tick as i32)].number);
            let kill_count = in_seg
                .iter()
                .filter(|(round, _)| *round == round_number)
                .count()
                .max(1);
            let plan = ClipPlan::new(vec![segment.clone()], rate, FPS).ok()?;
            Some(SegmentOrder {
                round_number,
                kill_count,
                file_name: segment_file_name(i + 1, round_number, kill_count),
                plan,
            })
        })
        .collect()
}

fn kills_of(game: &ReviewMatch, player: usize, only: Option<usize>) -> Vec<&Kill> {
    game.moments_of(player, Metric::Kills, only)
        .into_iter()
        .filter_map(|moment| match moment {
            StatMoment::Kill(at) => game.kill(at),
            _ => None,
        })
        .collect()
}

/// The entry of the demo that a kill was read from.
fn event_of<'a>(
    game: &ReviewMatch,
    document: &'a DemoDocument,
    kill: &Kill,
) -> Option<&'a DemoEvent> {
    let victim = &game.players[kill.victim].id;
    document
        .kills()
        .iter()
        .find(|event| event.tick.get() == kill.tick && event.target.as_ref() == Some(victim))
}

/// A name that Windows takes, for a player who may be called anything.
fn file_name(words: &str) -> String {
    let name: String = words
        .chars()
        .map(|letter| match letter {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            other if other.is_control() => '_',
            other => other,
        })
        .take(LONGEST_NAME)
        .collect();
    format!("{}.mp4", name.trim_matches([' ', '.']))
}

fn length(seconds: f64) -> String {
    let whole = seconds.round() as u64;
    match whole {
        0..60 => format!("{whole} 秒"),
        _ => format!("{} 分 {:02} 秒", whole / 60, whole % 60),
    }
}

const OFFER: f32 = 58.0;
const STYLE: f32 = 44.0;

fn rule(c: &Canvas<'_>, rect: Rect) {
    let line = Stroke::new(1.0, white(0.07));
    c.painter().hline(rect.x_range(), rect.top() + 0.5, line);
}

/// Returns whether it was pressed.
fn offer_row(c: &mut Canvas<'_>, offer: &Offer, on: bool) -> bool {
    let rect = c.row(OFFER);
    rule(c, rect);
    let response = c.touch(("offer", &offer.title), rect, &offer.title);
    let middle = rect.center().y;
    let over = c.over(&response);
    let mark = pos2(rect.left() + 9.0, middle);
    let ring = if on {
        theme::TEXT
    } else {
        white(0.3 + 0.3 * over)
    };
    let painter = c.painter();
    painter.circle_stroke(mark, 8.0, Stroke::new(1.5, ring));
    if on {
        painter.circle_filled(mark, 4.5, theme::TEXT);
    }
    let left = rect.left() + 32.0;
    let room = rect.width() - 32.0;
    let color = if on {
        theme::TEXT
    } else {
        theme::ink(0.8 + 0.2 * over)
    };
    let title = Line::new(&offer.title, text(14.0, color)).within(room);
    put(
        painter,
        pos2(left, middle - 10.0),
        Align2::LEFT_CENTER,
        title,
    );
    let about = Line::new(&offer.about, text(12.5, theme::third())).within(room);
    put(
        painter,
        pos2(left, middle + 10.0),
        Align2::LEFT_CENTER,
        about,
    );
    response.clicked()
}

/// A few values to choose from, at the right of their name. Returns the one that was pressed.
fn pick(c: &mut Canvas<'_>, title: &str, items: &[(&str, bool)]) -> Option<usize> {
    let rect = c.row(STYLE);
    rule(c, rect);
    let middle = rect.center().y;
    let name = Line::new(title, text(14.0, theme::TEXT));
    put(
        c.painter(),
        pos2(rect.left(), middle),
        Align2::LEFT_CENTER,
        name,
    );
    let mut right = rect.right();
    let mut pressed = None;
    for (index, (label, on)) in items.iter().enumerate().rev() {
        let (color, ground) = if *on {
            (theme::ON_WHITE, theme::TEXT)
        } else {
            (theme::second(), white(0.09))
        };
        let galley = Line::new(label, text(13.0, color)).galley(c.painter());
        let width = galley.size().x + 24.0;
        let pill = Rect::from_min_size(pos2(right - width, middle - 14.0), vec2(width, 28.0));
        if c.press((title, index), pill, 14.0, ground, label).clicked() {
            pressed = Some(index);
        }
        let at = pill.center() - galley.size() / 2.0;
        c.painter().galley(at, galley, theme::TEXT);
        right = pill.left() - 6.0;
    }
    pressed
}

fn draw_result(c: &Canvas<'_>, inner: Rect, title: &str, color: Color32, lines: &[&str]) {
    let painter = c.painter();
    let line = Line::new(title, text(26.0, color).light().tracking(-0.02));
    let at = inner.min + vec2(0.0, 76.0);
    put(painter, at, Align2::LEFT_CENTER, line);
    let mut top = inner.top() + 122.0;
    for (index, words) in lines.iter().enumerate() {
        let color = if index == 0 {
            theme::ink(0.86)
        } else {
            theme::third()
        };
        let line = Line::new(words, text(13.0, color)).within(inner.width());
        put(painter, pos2(inner.left(), top), Align2::LEFT_CENTER, line);
        top += 21.0;
    }
}

/// The places of the main button and the one to its left.
fn foot_buttons(inner: Rect, first: f32, second: f32) -> (Rect, Rect) {
    let foot = inner.bottom() - 36.0;
    let main = Rect::from_min_max(pos2(inner.right() - first, foot), inner.right_bottom());
    let quiet = Rect::from_min_max(
        pos2(main.left() - 8.0 - second, foot),
        pos2(main.left() - 8.0, inner.bottom()),
    );
    (main, quiet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_windows_refuses_are_changed() {
        assert_eq!(
            file_name("Mirage a/b\\c:d*?\"<>|\n 阵亡"),
            "Mirage a_b_c_d_______ 阵亡.mp4"
        );
        assert_eq!(file_name(" name. . "), "name.mp4");
        assert_eq!(file_name(&"长".repeat(300)).chars().count(), 94);
    }

    #[test]
    fn lengths_are_written_in_minutes_from_one_minute_on() {
        assert_eq!(length(18.6), "19 秒");
        assert_eq!(length(59.7), "1 分 00 秒");
        assert_eq!(length(161.0), "2 分 41 秒");
    }

    #[test]
    fn segment_file_names_include_index_round_and_kill_count() {
        assert_eq!(segment_file_name(1, 3, 1), "01-R03-1kill.mp4");
        assert_eq!(segment_file_name(3, 12, 2), "03-R12-2kills.mp4");
        assert_eq!(segment_file_name(11, 24, 5), "11-R24-5kills.mp4");
    }

    #[test]
    fn unique_output_path_never_overwrites_existing_files() {
        let dir = std::env::temp_dir().join(format!("demosight-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_output_path(&dir, "01-R03-1kill.mp4");
        assert_eq!(first, dir.join("01-R03-1kill.mp4"));
        std::fs::write(&first, b"a").unwrap();
        let second = unique_output_path(&dir, "01-R03-1kill.mp4");
        assert_eq!(second, dir.join("01-R03-1kill-2.mp4"));
        std::fs::write(&second, b"b").unwrap();
        let third = unique_output_path(&dir, "01-R03-1kill.mp4");
        assert_eq!(third, dir.join("01-R03-1kill-3.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_segment_order(index: usize, round_number: i32, kill_count: usize) -> SegmentOrder {
        let start_tick = (index as f64) * 1000.0;
        let plan = ClipPlan::new(
            vec![ClipSegment {
                player: demosight_domain::PlayerId::canonical(None, Some(1)),
                camera: ClipCamera::FirstPerson,
                start_tick,
                end_tick: start_tick + 448.0,
                speed: 1.0,
            }],
            64.0,
            FPS,
        )
        .unwrap();
        SegmentOrder {
            round_number,
            kill_count,
            file_name: segment_file_name(index, round_number, kill_count),
            plan,
        }
    }

    #[test]
    fn filter_multikill_orders_keeps_2k_plus_and_renumbers_from_01() {
        let input = vec![
            test_segment_order(1, 1, 1),
            test_segment_order(2, 3, 2),
            test_segment_order(3, 4, 1),
            test_segment_order(4, 7, 3),
            test_segment_order(5, 9, 4),
            test_segment_order(6, 12, 1),
            test_segment_order(7, 15, 5),
        ];
        let got = filter_multikill_orders(input);
        let summary: Vec<(i32, usize, String)> = got
            .into_iter()
            .map(|o| (o.round_number, o.kill_count, o.file_name))
            .collect();
        assert_eq!(
            summary,
            vec![
                (3, 2, "01-R03-2kills.mp4".to_string()),
                (7, 3, "02-R07-3kills.mp4".to_string()),
                (9, 4, "03-R09-4kills.mp4".to_string()),
                (15, 5, "04-R15-5kills.mp4".to_string()),
            ]
        );
    }

    #[test]
    fn filter_multikill_orders_returns_empty_when_only_1k() {
        let input = vec![
            test_segment_order(1, 2, 1),
            test_segment_order(2, 5, 1),
            test_segment_order(3, 8, 1),
        ];
        let got = filter_multikill_orders(input);
        assert!(got.is_empty());
    }
}
