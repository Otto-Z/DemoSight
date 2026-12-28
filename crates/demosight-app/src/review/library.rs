//! The list of matches, and the screen while one is being opened.

use super::data::ReviewMatch;
use super::names::map_label;
use super::paint::{Canvas, Icon, fade, on_baseline, put, radius};
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use crate::demo_library::{DemoLibraryEntry, filter_and_sort};
use crate::loading::LoadState;
use crate::practice_settings::LibrarySort;
use demosight_platform::dialogs::{self, FileKind};
use eframe::egui;
use egui::{Align2, Color32, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{SystemTime, UNIX_EPOCH};

const MARGIN: Vec2 = Vec2::new(64.0, 44.0);
const ROW_HEIGHT: f32 = 58.0;
const HINT: &str = "把 .dem 文件拖进窗口就能打开。在设置里添加文件夹后，新 demo 会自动出现在这里。";

/// The result of a match that was opened before. A demo's header does not hold it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchCard {
    size_bytes: u64,
    teams: [String; 2],
    score: [u32; 2],
    rounds: usize,
    seconds: u32,
}

impl MatchCard {
    fn new(game: &ReviewMatch, size_bytes: u64) -> Option<Self> {
        let (first, last) = (game.rounds.first()?, game.rounds.last()?);
        Some(Self {
            size_bytes,
            teams: game.team_names.clone(),
            score: last.score,
            rounds: game.rounds.len(),
            seconds: ((last.off - first.live) as f32 / game.tick_rate).max(0.0) as u32,
        })
    }
}

/// Cards by the path of their demo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchCards(BTreeMap<String, MatchCard>);

impl MatchCards {
    /// Cards only save opening a demo again to see its result, so a file that cannot be read
    /// counts as empty.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        demosight_platform::atomic_write(path, &serde_json::to_vec_pretty(self)?)
    }

    fn of(&self, entry: &DemoLibraryEntry) -> Option<&MatchCard> {
        self.0
            .get(&*entry.path.to_string_lossy())
            .filter(|card| card.size_bytes == entry.size_bytes)
    }
}

pub fn cards_path() -> PathBuf {
    demosight_platform::library_cache_path().with_file_name("match-results.json")
}

/// What a file is chosen for.
pub(super) enum Picked {
    Demo(PathBuf),
    Folder(PathBuf),
    Notes(PathBuf),
    Export(PathBuf),
    Video(PathBuf),
    VideoFolder(PathBuf),
}

/// A file dialog that is open in a thread of its own.
pub struct Asking(Receiver<Option<Picked>>);

impl DemoSightApp {
    /// Go to the list of matches, with the ones that came in meanwhile.
    pub fn open_library(&mut self) {
        self.review.library = true;
        self.start_library_scan();
    }

    pub fn draw_library(&mut self, c: &mut Canvas<'_>) {
        if self.library_generation.current() == 0 {
            self.start_library_scan();
        }
        let window = c.backdrop.window;
        let page = window.shrink2(MARGIN);
        let entries = filter_and_sort(&self.library_entries, "", LibrarySort::default());
        let recent = self.settings.recent_demos.first().map(PathBuf::from);
        let first = entries
            .iter()
            .position(|entry| Some(&entry.path) == recent.as_ref())
            .unwrap_or(0);
        let map = entries
            .get(first)
            .and_then(|entry| entry.map_name.as_deref());
        // The latest match and the others sit at the foot of the page, under the picture.
        let foot = page.bottom();
        let others = entries.len().saturating_sub(1) as f32 * ROW_HEIGHT;
        let hero_size = (window.width() * 0.074).clamp(64.0, 112.0);
        let problem = self.open_problem();
        let between = if problem.is_some() { 26.0 + 51.0 } else { 26.0 };
        let list_top = foot - 34.0 - others.min(window.height() * 0.4).max(16.0);
        let hero = Rect::from_min_size(
            pos2(page.left(), list_top - between - hero_size - 44.0),
            vec2(page.width(), hero_size + 44.0),
        );
        let words = (hero.top() - window.top()) / window.height();
        let stops = [
            (0.0, 0.66),
            // Down to the buttons at the top, whatever is behind them.
            (0.11, 0.46),
            ((words * 0.6).max(0.18), 0.16),
            (words, 0.58),
            (1.0, 0.94),
        ];
        self.draw_cover(c, map, &stops);
        let title = Line::new("对局", text(15.0, theme::TEXT).medium());
        let top = page.top() + 20.0;
        put(
            c.painter(),
            pos2(page.left(), top),
            Align2::LEFT_CENTER,
            title,
        );
        let button = Rect::from_min_size(pos2(page.right() - 144.0, page.top()), vec2(144.0, 40.0));
        if c.main_button(button, "打开 demo 文件").clicked() {
            self.pick_file("打开 demo", FileKind::Demo);
        }
        let settings = pos2(button.left() - 27.0, top);
        if c.icon_button(Icon::Sliders, settings, 34.0, "设置")
            .clicked()
        {
            self.review.settings = Some(self.review.settings.unwrap_or_default());
        }
        let mut right = settings.x - 25.0;
        let mut before = |c: &Canvas<'_>, label: &str| {
            let width = super::screen::width_of(c, label, text(13.5, theme::TEXT)) + 28.0;
            let rect = Rect::from_min_size(pos2(right - width, top - 17.0), vec2(width, 34.0));
            right = rect.left();
            rect
        };
        let label = "跨场统计";
        let rect = before(c, label);
        if c.quiet_button(rect, label).clicked() {
            self.open_history();
        }
        if self.review.game.is_some() {
            let label = "回到正在看的对局";
            let rect = before(c, label);
            if c.quiet_button(rect, label).clicked() {
                self.review.library = false;
            }
        }

        let mut open = None;
        match entries.get(first) {
            Some(entry) => {
                if self.draw_hero(c, hero, entry, hero_size) {
                    open = Some(entry.path.clone());
                }
            }
            None => {
                let words = if self.library_scanning {
                    "正在找 demo"
                } else {
                    "还没有 demo"
                };
                let kind = text(hero_size * 0.6, theme::TEXT).light().tracking(-0.035);
                let at = hero.left_center();
                put(c.painter(), at, Align2::LEFT_CENTER, Line::new(words, kind));
            }
        }
        let mut below = hero.bottom() + 26.0;
        if let Some((problem, retryable)) = problem {
            below = self.draw_problem(c, pos2(page.left(), below), &problem, retryable);
        }
        let list = Rect::from_min_max(
            pos2(page.left() - 14.0, below),
            pos2(page.right() + 14.0, foot - 34.0),
        );
        if entries.len() > 1 {
            c.scroll("matches", list, |c| {
                for (index, entry) in entries.iter().enumerate() {
                    if index != first && self.draw_entry(c, index, entry) {
                        open = Some(entry.path.clone());
                    }
                }
            });
        }
        let hint = Line::new(HINT, text(13.0, theme::third()));
        put(
            c.painter(),
            pos2(page.left(), foot),
            Align2::LEFT_CENTER,
            hint,
        );
        if let Some(path) = open {
            self.open_match(path);
        }
    }

    /// The match that was opened last, large.
    fn draw_hero(
        &self,
        c: &mut Canvas<'_>,
        rect: Rect,
        entry: &DemoLibraryEntry,
        size: f32,
    ) -> bool {
        let map = entry.map_name.as_deref().map(map_label);
        let title = map.as_deref().unwrap_or(&entry.file_name);
        let response = c.touch("latest match", rect.expand(12.0), title);
        let strength = 1.0 - 0.12 * c.over(&response);
        let painter = c.painter();
        let base = rect.top() + size * 0.86;
        let kind = text(size, fade(theme::TEXT, strength))
            .light()
            .tracking(-0.045);
        on_baseline(painter, pos2(rect.left(), base), &[(0.0, title, kind)]);
        let card = self.review.cards.of(entry);
        let mut facts = vec![entry.file_name.clone()];
        if let Some(card) = card {
            facts.push(format!("{} 回合", card.rounds));
            facts.push(length_words(card.seconds));
        }
        facts.push(age_words(entry.modified_unix_secs));
        facts.retain(|fact| !fact.is_empty());
        let line = Line::new(&facts.join("，"), text(15.0, theme::second()));
        let below = pos2(rect.left(), rect.bottom() - 11.0);
        put(painter, below, Align2::LEFT_CENTER, line);

        let button = pos2(rect.right() - 30.0, base - size * 0.36);
        painter.circle_filled(button, 30.0, fade(theme::TEXT, strength));
        Icon::Play.paint(painter, button, 22.0, theme::ON_WHITE);
        let mut right = button.x - 30.0 - 28.0;
        if let Some(card) = card {
            let score = (c.backdrop.window.width() * 0.05).clamp(48.0, 80.0);
            let number = |color| text(score, color).light().figures().tracking(-0.04);
            let small = |words| Line::new(words, text(15.0, theme::second()));
            let middle = Align2::RIGHT_CENTER;
            right = put(
                painter,
                pos2(right, button.y),
                middle,
                small(&card.teams[1]),
            )
            .left()
                - 28.0;
            let gap = score * 0.16;
            let (ours, theirs) = (card.score[0].to_string(), card.score[1].to_string());
            let pieces = [
                (0.0, ours.as_str(), number(theme::TEXT)),
                (gap, ":", number(theme::third())),
                (gap, theirs.as_str(), number(theme::second())),
            ];
            right -= super::paint::baseline_width(painter, &pieces);
            on_baseline(painter, pos2(right, button.y + score * 0.36), &pieces);
            put(
                painter,
                pos2(right - 28.0, button.y),
                middle,
                small(&card.teams[0]),
            );
        }
        response.clicked()
    }

    fn draw_entry(&self, c: &mut Canvas<'_>, index: usize, entry: &DemoLibraryEntry) -> bool {
        let rect = c.row(ROW_HEIGHT);
        if !c.ui.is_rect_visible(rect) {
            return false;
        }
        let name = &entry.file_name;
        let response = c.press(("match", index), rect, 12.0, Color32::TRANSPARENT, name);
        let inner = rect.shrink2(vec2(14.0, 0.0));
        let painter = c.painter();
        let line = Stroke::new(1.0, white(0.09));
        painter.hline(inner.x_range(), rect.top() + 0.5, line);
        let middle = rect.center().y;
        let map = entry.map_name.as_deref().map(map_label).unwrap_or_default();
        let at = pos2(inner.left(), middle);
        let title = Line::new(&map, text(17.0, theme::TEXT).medium().tracking(-0.01));
        put(
            painter,
            at,
            Align2::LEFT_CENTER,
            title.within(inner.width() * 0.2),
        );
        let quiet = |words: &str| Line::new(words, text(13.5, theme::second()));
        let at = pos2(inner.left() + inner.width() * 0.22, middle);
        let room = inner.width() * 0.34;
        put(painter, at, Align2::LEFT_CENTER, quiet(name).within(room));
        if let Some(card) = self.review.cards.of(entry) {
            let at = pos2(inner.left() + inner.width() * 0.72, middle);
            let score = format!("{} : {}", card.score[0], card.score[1]);
            let number = text(17.0, theme::TEXT).light();
            put(
                painter,
                at,
                Align2::CENTER_CENTER,
                Line::new(&score, number),
            );
            let (left, right) = (at - vec2(38.0, 0.0), at + vec2(38.0, 0.0));
            put(
                painter,
                left,
                Align2::RIGHT_CENTER,
                quiet(&card.teams[0]).within(150.0),
            );
            put(
                painter,
                right,
                Align2::LEFT_CENTER,
                quiet(&card.teams[1]).within(150.0),
            );
        }
        let age = Line::new(
            &age_words(entry.modified_unix_secs),
            text(13.5, theme::third()),
        );
        put(
            painter,
            pos2(inner.right(), middle),
            Align2::RIGHT_CENTER,
            age,
        );
        response.clicked()
    }

    /// Why the last demo could not be opened and whether retrying can help.
    fn open_problem(&self) -> Option<(String, bool)> {
        match self.loading.state() {
            LoadState::Failed {
                error, retryable, ..
            } if self.demo.is_none() => Some((error.user_message.clone(), *retryable)),
            _ => None,
        }
    }

    /// Returns where the list may start below it.
    fn draw_problem(
        &mut self,
        c: &mut Canvas<'_>,
        at: Pos2,
        problem: &str,
        retryable: bool,
    ) -> f32 {
        let room = c.backdrop.window.right() - MARGIN.x - at.x - 260.0;
        let line = Line::new(problem, text(14.0, theme::RED_TEXT)).within(room);
        let middle = at.y + 17.0;
        let mut x = put(c.painter(), pos2(at.x, middle), Align2::LEFT_CENTER, line).right() + 16.0;
        let mut button = |c: &mut Canvas<'_>, label: &str| {
            let width = super::screen::width_of(c, label, text(13.5, theme::TEXT)) + 28.0;
            let rect = Rect::from_min_size(pos2(x, middle - 17.0), vec2(width, 34.0));
            x = rect.right() + 6.0;
            c.painter().rect_filled(rect, radius(17.0), white(0.08));
            c.quiet_button(rect, label).clicked()
        };
        if retryable && button(c, "重试") {
            self.retry_last();
        }
        if button(c, "复制诊断信息") {
            self.copy_diagnostic_to_clipboard(c.ui.ctx());
            self.review.say("已复制诊断信息");
        }
        middle + 34.0
    }

    pub fn draw_loading(&mut self, c: &mut Canvas<'_>) {
        let window = c.backdrop.window;
        let (left, right) = (window.left() + MARGIN.x, window.right() - MARGIN.x);
        let foot = window.bottom() - 60.0;
        let map = self.demo.as_ref().map(|demo| demo.map_name.clone());
        let map = map.or_else(|| self.review.opening.clone());
        self.draw_cover(c, map.as_deref(), &[(0.0, 0.55), (0.4, 0.45), (1.0, 0.95)]);
        let painter = c.painter();
        let title = match (&self.demo, &self.review.opening) {
            (Some(demo), _) => map_label(&demo.map_name),
            (None, Some(map)) => map_label(map),
            (None, None) => "正在打开".to_string(),
        };
        let (words, part) = if self.demo.is_some() {
            ("整理回合和时刻", 1.0)
        } else {
            ("读取 demo", self.loading_progress / 100.0)
        };
        let line = Line::new(words, text(14.0, theme::second()));
        put(painter, pos2(left, foot), Align2::LEFT_CENTER, line);
        let track = foot - 36.0;
        painter.hline(left..=right, track, Stroke::new(1.0, white(0.22)));
        let done = left + (right - left) * part.clamp(0.02, 1.0);
        painter.hline(left..=done, track, Stroke::new(1.0, theme::TEXT));
        let size = (window.width() * 0.074).clamp(64.0, 112.0);
        let kind = text(size, theme::TEXT).light().tracking(-0.045);
        let base = pos2(left, track - 26.0 - size * 0.14);
        on_baseline(painter, base, &[(0.0, &title, kind)]);
        c.ui.ctx().request_repaint();
    }

    /// Open a demo and show its name while that takes.
    pub fn open_match(&mut self, path: PathBuf) {
        self.review.opening = self
            .library_entries
            .iter()
            .find(|entry| entry.path == path)
            .and_then(|entry| entry.map_name.clone());
        self.open_demo(path);
    }

    /// Remember the result of the match on screen for the list.
    pub fn keep_card(&mut self, game: &ReviewMatch) {
        let Some(demo) = &self.demo else {
            return;
        };
        let path = demo.doc.path();
        let size = std::fs::metadata(path).map_or(0, |file| file.len());
        let Some(card) = MatchCard::new(game, size) else {
            return;
        };
        let key = path.to_string_lossy().into_owned();
        if self.review.cards.0.get(&key) == Some(&card) {
            return;
        }
        self.review.cards.0.insert(key, card);
        if let Err(error) = self.review.cards.save(&cards_path()) {
            tracing::warn!("match results were not saved: {error}");
        }
    }

    // ---- choosing files ----

    pub fn pick_file(&mut self, title: &'static str, kind: FileKind) {
        self.ask(move || {
            let path = dialogs::choose_file(title, kind)?;
            Some(match kind {
                FileKind::Demo => Picked::Demo(path),
                FileKind::Notes => Picked::Notes(path),
                // Videos are only written.
                FileKind::Video => return None,
            })
        });
    }

    /// The system has no simple dialog for folders, so any demo inside stands for its folder.
    pub fn pick_folder(&mut self) {
        self.ask(|| {
            let title = "选择文件夹里的任意一个 demo";
            let path = dialogs::choose_file(title, FileKind::Demo)?;
            path.parent().map(|folder| Picked::Folder(folder.into()))
        });
    }

    pub fn choose_export_file(&mut self) {
        let demo = self.demo.as_ref().and_then(|demo| {
            let name = demo.doc.path().file_stem()?;
            Some(name.to_string_lossy().into_owned())
        });
        let name = format!("{} 的笔记.json", demo.unwrap_or_default());
        self.ask(move || {
            dialogs::choose_new_file("导出笔记", FileKind::Notes, &name).map(Picked::Export)
        });
    }

    pub(super) fn ask(&mut self, choose: impl FnOnce() -> Option<Picked> + Send + 'static) {
        // One dialog at a time.
        if self.review.asking.is_some() {
            return;
        }
        let (done, asking) = channel();
        std::thread::spawn(move || {
            // The program may have been closed in the meantime.
            let _ = done.send(choose());
        });
        self.review.asking = Some(Asking(asking));
    }

    pub fn take_picked_file(&mut self) {
        let Some(asking) = &self.review.asking else {
            return;
        };
        let picked = match asking.0.try_recv() {
            Ok(picked) => picked,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        self.review.asking = None;
        match picked {
            Some(Picked::Demo(path)) => self.open_match(path),
            Some(Picked::Folder(path)) => self.add_demo_folder(&path),
            Some(Picked::Notes(path)) => self.import_notes(&path),
            Some(Picked::Export(path)) => self.export_notes(&path),
            Some(Picked::Video(path)) => self.start_clip(path),
            Some(Picked::VideoFolder(path)) => self.start_clip_batch(path),
            None => {}
        }
    }

    fn add_demo_folder(&mut self, folder: &Path) {
        let folder = folder.to_string_lossy().into_owned();
        if self.b1_settings.custom_demo_folders.contains(&folder) {
            self.review.say("这个文件夹已经加过了");
            return;
        }
        self.b1_settings.custom_demo_folders.push(folder);
        self.b1_settings.clamp_values();
        self.save_b1_settings();
        self.start_library_scan();
        self.review.say("已添加，新 demo 会出现在对局列表里");
    }
}

fn length_words(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How long ago a file was written.
pub fn age_words(modified_unix_secs: Option<u64>) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs());
    modified_unix_secs
        .map(|then| age(now.saturating_sub(then)))
        .unwrap_or_default()
}

fn age(seconds: u64) -> String {
    const HOUR: u64 = 3600;
    const DAY: u64 = 24 * HOUR;
    match seconds {
        0..HOUR => "刚刚".to_string(),
        HOUR..DAY => format!("{} 小时前", seconds / HOUR),
        _ if seconds < 60 * DAY => format!("{} 天前", seconds / DAY),
        _ => format!("{} 个月前", seconds / (30 * DAY)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_are_given_in_the_largest_fitting_unit() {
        assert_eq!(age(60), "刚刚");
        assert_eq!(age(3 * 3600), "3 小时前");
        assert_eq!(age(26 * 3600), "1 天前");
        assert_eq!(age(90 * 24 * 3600), "3 个月前");
    }

    #[test]
    fn results_survive_a_restart_and_a_broken_file_counts_as_empty() {
        let folder = std::env::temp_dir().join(format!("otto-cards-{}", std::process::id()));
        let path = folder.join("match-results.json");
        let card = MatchCard {
            size_bytes: 5,
            teams: ["甲".to_string(), "乙".to_string()],
            score: [13, 11],
            rounds: 24,
            seconds: 2208,
        };
        let cards = MatchCards(BTreeMap::from([("a.dem".to_string(), card)]));
        cards.save(&path).expect("write");
        assert_eq!(MatchCards::load(&path), cards);
        std::fs::write(&path, b"{").expect("write");
        assert_eq!(MatchCards::load(&path), MatchCards::default());
        std::fs::remove_dir_all(&folder).expect("clean up");
    }
}
