//! Read-only demo library: directory discovery, header facts, optional score cache, search/sort.
//!
//! Scanning only calls `awpy::Parser::from_file(...).file_header()/file_info()` and never opens
//! `DemoDocument` or parses events/ticks. Source directories are read-only and never modified.

use crate::practice_settings::LibrarySort;
use demosight_platform::steam::discover_replay_dirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const LIBRARY_CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TeamScore {
    pub ct: u16,
    pub t: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DemoHeaderFacts {
    pub map_name: Option<String>,
    pub recorded_at: Option<String>,
    pub duration_secs: Option<f64>,
    pub tick_rate: Option<f32>,
    pub build_num: Option<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DemoLibraryEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
    pub modified_unix_secs: Option<u64>,
    pub map_name: Option<String>,
    pub recorded_at: Option<String>,
    pub duration_secs: Option<f64>,
    pub tick_rate: Option<f32>,
    pub build_num: Option<i32>,
    pub score: Option<TeamScore>,
    pub cached: bool,
    pub diagnostic: Option<String>,
}

pub trait DemoHeaderReader {
    fn read_header(&self, path: &Path) -> Result<DemoHeaderFacts, String>;
}

/// Production reader: read only the two file-level protobuf messages via awpy's mmap parser.
pub struct AwpyHeaderReader;

impl DemoHeaderReader for AwpyHeaderReader {
    fn read_header(&self, path: &Path) -> Result<DemoHeaderFacts, String> {
        let parser = awpy::Parser::from_file(path).map_err(|e| e.to_string())?;
        let header = parser.file_header().map_err(|e| e.to_string())?;
        let info = parser.file_info().map_err(|e| e.to_string())?;
        let map_name = header
            .map_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let recorded_at = date_of_stamp(&header.demo_file_stamp);
        let duration_secs = info
            .playback_time
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(f64::from)
            .or_else(|| {
                let ticks = info.playback_ticks.filter(|v| *v > 0)?;
                let rate = 64.0_f32;
                Some(f64::from(ticks) / f64::from(rate))
            });
        Ok(DemoHeaderFacts {
            map_name,
            recorded_at,
            duration_secs,
            tick_rate: None,
            build_num: header.build_num,
        })
    }
}

/// The date in a demo's `demo_file_stamp`, if there is one.
///
/// Some awpy 3.7.0 builds expose this required field as the raw demo magic string (`PBDEMS2\0`)
/// rather than a date. Treat that sentinel as unknown instead of showing or sorting by it; a real
/// stamp is kept verbatim.
pub fn date_of_stamp(stamp: &str) -> Option<String> {
    let stamp = stamp.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let known = !stamp.is_empty() && !stamp.eq_ignore_ascii_case("PBDEMS2");
    known.then(|| stamp.to_string())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedDemoMeta {
    pub size_bytes: u64,
    pub modified_unix_secs: Option<u64>,
    pub map_name: Option<String>,
    pub recorded_at: Option<String>,
    pub duration_secs: Option<f64>,
    pub tick_rate: Option<f32>,
    pub build_num: Option<i32>,
    pub score: Option<TeamScore>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DemoLibraryCache {
    pub schema_version: u32,
    pub entries: BTreeMap<String, CachedDemoMeta>,
}

impl Default for DemoLibraryCache {
    fn default() -> Self {
        Self {
            schema_version: LIBRARY_CACHE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

impl DemoLibraryCache {
    pub fn load_from(path: &Path) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                match serde_json::from_str::<DemoLibraryCache>(text.trim_start_matches('\u{feff}'))
                {
                    Ok(mut cache) => {
                        if cache.schema_version > LIBRARY_CACHE_VERSION {
                            return (
                                Self::default(),
                                Some("Demo 库缓存来自更新版本，已忽略并保留原文件".to_string()),
                            );
                        }
                        cache.schema_version = LIBRARY_CACHE_VERSION;
                        (cache, None)
                    }
                    Err(error) => (
                        Self::default(),
                        Some(format!(
                            "Demo 库缓存损坏，已使用空缓存且不覆盖原文件：{error}"
                        )),
                    ),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Self::default(), None),
            Err(error) => (
                Self::default(),
                Some(format!("无法读取 Demo 库缓存：{error}")),
            ),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        // Never overwrite a cache that declares a newer schema than this program knows.
        if let Ok(text) = std::fs::read_to_string(path) {
            let declared =
                serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
                    .ok()
                    .and_then(|value| {
                        value
                            .get("schema_version")
                            .and_then(serde_json::Value::as_u64)
                    })
                    .unwrap_or(0);
            if declared > u64::from(LIBRARY_CACHE_VERSION) {
                return Err(format!(
                    "Demo 库缓存来自更新版本（schema_version={declared}），没有覆盖原文件"
                ));
            }
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        demosight_platform::atomic_write(path, &bytes).map_err(|e| e.to_string())
    }

    pub fn lookup(
        &self,
        path: &Path,
        size_bytes: u64,
        modified_unix_secs: Option<u64>,
    ) -> Option<&CachedDemoMeta> {
        let key = cache_key(path);
        self.entries.get(&key).filter(|meta| {
            meta.size_bytes == size_bytes && meta.modified_unix_secs == modified_unix_secs
        })
    }

    pub fn insert_from_entry(&mut self, entry: &DemoLibraryEntry) {
        self.entries.insert(
            cache_key(&entry.path),
            CachedDemoMeta {
                size_bytes: entry.size_bytes,
                modified_unix_secs: entry.modified_unix_secs,
                map_name: entry.map_name.clone(),
                recorded_at: entry.recorded_at.clone(),
                duration_secs: entry.duration_secs,
                tick_rate: entry.tick_rate,
                build_num: entry.build_num,
                score: entry.score,
            },
        );
    }

    /// Record score/duration after a full `DemoDocument` open. The file size/mtime are supplied
    /// by the caller so a changed demo file never inherits an old score.
    pub fn record_full_open(&mut self, path: &Path, meta: CachedDemoMeta) {
        self.entries.insert(cache_key(path), meta);
    }
}

fn cache_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Collect candidate demo files from replay dirs, Downloads, custom dirs and DEMOSIGHT_SAMPLES.
/// Missing/unreadable dirs are skipped with diagnostics; only `.dem` (case-insensitive) files.
/// One of the `dirs` can also be a demo itself, which is left out once it is gone.
pub fn collect_demo_paths(dirs: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let mut paths = Vec::new();
    let mut diagnostics = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let is_demo = |path: &Path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dem"))
    };
    for dir in dirs {
        if is_demo(dir) && !dir.is_dir() {
            if dir.is_file() && seen.insert(cache_key(dir)) {
                paths.push(dir.clone());
            }
            continue;
        }
        if !dir.is_dir() {
            diagnostics.push(format!("目录不存在，已忽略：{}", dir.display()));
            continue;
        }
        let read_dir = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(error) => {
                diagnostics.push(format!("无法读取目录 {}：{error}", dir.display()));
                continue;
            }
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if !is_demo(&path) {
                continue;
            }
            let key = cache_key(&path);
            if seen.insert(key) {
                paths.push(path);
            }
        }
    }
    paths.sort_by(|a, b| {
        a.to_string_lossy()
            .to_lowercase()
            .cmp(&b.to_string_lossy().to_lowercase())
    });
    (paths, diagnostics)
}

/// Production directory list: all Steam replay dirs + Downloads + custom + DEMOSIGHT_SAMPLES.
pub fn default_library_dirs(custom_folders: &[String]) -> Vec<PathBuf> {
    let mut dirs = discover_replay_dirs();
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Downloads"));
    }
    if let Some(samples) =
        std::env::var_os("DEMOSIGHT_SAMPLES").or_else(|| std::env::var_os("OTTO_SAMPLES"))
    {
        dirs.push(PathBuf::from(samples));
    }
    dirs.extend(custom_folders.iter().map(PathBuf::from));
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| {
        let key = dir
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        seen.insert(key)
    });
    dirs
}

fn metadata_facts(path: &Path) -> (u64, Option<u64>) {
    let metadata = std::fs::metadata(path).ok();
    let size = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
    let modified = metadata
        .and_then(|m| m.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    (size, modified)
}

/// Scan one directory set using an injectable header reader. No full parser is ever called.
pub fn scan_demo_library_with<R: DemoHeaderReader>(
    dirs: &[PathBuf],
    reader: &R,
    cache: &DemoLibraryCache,
    include_scores: bool,
) -> (Vec<DemoLibraryEntry>, Vec<String>) {
    let (paths, mut diagnostics) = collect_demo_paths(dirs);
    let mut entries = Vec::with_capacity(paths.len());
    for path in paths {
        let (size_bytes, modified_unix_secs) = metadata_facts(&path);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let cached_meta = cache.lookup(&path, size_bytes, modified_unix_secs);
        let (mut facts, diagnostic) = match reader.read_header(&path) {
            Ok(facts) => (facts, None),
            Err(error) => (
                DemoHeaderFacts {
                    map_name: None,
                    recorded_at: None,
                    duration_secs: None,
                    tick_rate: None,
                    build_num: None,
                },
                Some(error),
            ),
        };
        if let Some(meta) = cached_meta {
            if facts.map_name.is_none() {
                facts.map_name = meta.map_name.clone();
            }
            if facts.recorded_at.is_none() {
                // Older versions kept the magic string of an opened demo as its date.
                facts.recorded_at = meta.recorded_at.as_deref().and_then(date_of_stamp);
            }
            if facts.duration_secs.is_none() {
                facts.duration_secs = meta.duration_secs;
            }
            if facts.tick_rate.is_none() {
                facts.tick_rate = meta.tick_rate;
            }
            if facts.build_num.is_none() {
                facts.build_num = meta.build_num;
            }
        }
        entries.push(DemoLibraryEntry {
            path,
            file_name,
            size_bytes,
            modified_unix_secs,
            map_name: facts.map_name,
            recorded_at: facts.recorded_at,
            duration_secs: facts.duration_secs,
            tick_rate: facts.tick_rate,
            build_num: facts.build_num,
            score: if include_scores {
                cached_meta.and_then(|meta| meta.score)
            } else {
                None
            },
            cached: cached_meta.is_some(),
            diagnostic,
        });
    }
    if entries.is_empty() && !diagnostics.is_empty() {
        diagnostics.truncate(32);
    }
    (entries, diagnostics)
}

pub fn scan_demo_library(
    custom_folders: &[String],
    cache_path: &Path,
) -> (Vec<DemoLibraryEntry>, Vec<String>) {
    let dirs = default_library_dirs(custom_folders);
    let (cache, cache_diag) = DemoLibraryCache::load_from(cache_path);
    let (entries, mut diagnostics) = scan_demo_library_with(&dirs, &AwpyHeaderReader, &cache, true);
    if let Some(diag) = cache_diag {
        diagnostics.push(diag);
    }
    (entries, diagnostics)
}

/// Pure search + sort. Does not mutate the input vector.
pub fn filter_and_sort(
    entries: &[DemoLibraryEntry],
    query: &str,
    sort: LibrarySort,
) -> Vec<DemoLibraryEntry> {
    let needle = query.trim().to_lowercase();
    let mut out: Vec<DemoLibraryEntry> = entries
        .iter()
        .filter(|entry| {
            if needle.is_empty() {
                return true;
            }
            entry.file_name.to_lowercase().contains(&needle)
                || entry
                    .map_name
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&needle)
                || entry
                    .recorded_at
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&needle)
                || entry
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&needle)
        })
        .cloned()
        .collect();
    let date = |entry: &DemoLibraryEntry| (entry.recorded_at.clone(), entry.modified_unix_secs);
    out.sort_by(|a, b| {
        let primary = match sort {
            // Demos seldom say when they were recorded; then the date of the file counts.
            LibrarySort::DateDesc => date(b).cmp(&date(a)),
            LibrarySort::DateAsc => date(a).cmp(&date(b)),
            LibrarySort::Name => a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()),
            LibrarySort::Map => a
                .map_name
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b.map_name.as_deref().unwrap_or("").to_lowercase()),
            LibrarySort::DurationDesc => b
                .duration_secs
                .unwrap_or(-1.0)
                .partial_cmp(&a.duration_secs.unwrap_or(-1.0))
                .unwrap_or(std::cmp::Ordering::Equal),
            LibrarySort::DurationAsc => a
                .duration_secs
                .unwrap_or(f64::MAX)
                .partial_cmp(&b.duration_secs.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal),
        };
        primary.then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
    });
    out
}

/// Background scan message tagged with a generation number so stale results are discarded.
#[derive(Debug, Clone)]
pub struct LibraryScanResult {
    pub generation: u64,
    pub entries: Vec<DemoLibraryEntry>,
    pub diagnostics: Vec<String>,
}

/// Monotonic generation counter used by the UI to reject stale background scans.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LibraryScanGeneration(u64);

impl LibraryScanGeneration {
    pub fn advance(&mut self) -> u64 {
        self.0 = self.0.saturating_add(1);
        self.0
    }

    pub fn current(self) -> u64 {
        self.0
    }

    pub fn accept(
        self,
        current_generation: u64,
        result: LibraryScanResult,
    ) -> Option<LibraryScanResult> {
        (result.generation == current_generation).then_some(result)
    }
}

/// Spawn a cancellable-by-generation background scan. Only one result per generation is accepted.
pub fn spawn_library_scan<F>(
    generation: u64,
    custom_folders: Vec<String>,
    cache_path: PathBuf,
    on_result: F,
) where
    F: FnOnce(LibraryScanResult) + Send + 'static,
{
    std::thread::spawn(move || {
        let (entries, diagnostics) = scan_demo_library(&custom_folders, &cache_path);
        on_result(LibraryScanResult {
            generation,
            entries,
            diagnostics,
        });
    });
}
/// Team score from fully opened demo rounds. Uses winner_team only; unknown rounds are ignored.
pub fn score_from_rounds(rounds: &[demosight_domain::RoundInfo]) -> TeamScore {
    let mut score = TeamScore::default();
    for round in rounds {
        match round.winner_team {
            demosight_domain::Team::CounterTerrorist => score.ct = score.ct.saturating_add(1),
            demosight_domain::Team::Terrorist => score.t = score.t.saturating_add(1),
            _ => {}
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeReader {
        calls: AtomicUsize,
        fail_on: Option<String>,
    }

    impl DemoHeaderReader for FakeReader {
        fn read_header(&self, path: &Path) -> Result<DemoHeaderFacts, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_on.as_deref() == path.file_name().and_then(|n| n.to_str()) {
                return Err("corrupt demo header".into());
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            Ok(DemoHeaderFacts {
                map_name: Some(
                    if name.contains("mirage") {
                        "de_mirage"
                    } else {
                        "de_dust2"
                    }
                    .into(),
                ),
                recorded_at: Some(
                    if name.contains("old") {
                        "2024-01-01"
                    } else {
                        "2025-01-01"
                    }
                    .into(),
                ),
                duration_secs: Some(if name.contains("long") {
                    3600.0
                } else {
                    1800.0
                }),
                tick_rate: Some(64.0),
                build_num: Some(13900),
            })
        }
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("otto-b1-library-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(
        name: &str,
        map: Option<&str>,
        date: Option<&str>,
        duration: Option<f64>,
    ) -> DemoLibraryEntry {
        DemoLibraryEntry {
            path: PathBuf::from("C:/demos").join(name),
            file_name: name.into(),
            size_bytes: 100,
            modified_unix_secs: Some(1),
            map_name: map.map(str::to_string),
            recorded_at: date.map(str::to_string),
            duration_secs: duration,
            tick_rate: Some(64.0),
            build_num: Some(1),
            score: None,
            cached: false,
            diagnostic: None,
        }
    }

    #[test]
    fn directory_collection_only_accepts_dem_case_insensitively_and_deduplicates() {
        let root = temp_root("collect");
        std::fs::write(root.join("a.dem"), b"a").unwrap();
        std::fs::write(root.join("B.DEM"), b"b").unwrap();
        std::fs::write(root.join("ignore.txt"), b"c").unwrap();
        std::fs::create_dir(root.join("folder.dem")).unwrap();
        let (paths, diags) =
            collect_demo_paths(&[root.clone(), root.clone(), root.join("missing")]);
        assert_eq!(paths.len(), 2);
        assert!(
            paths
                .iter()
                .all(|p| p.extension().unwrap().eq_ignore_ascii_case("dem"))
        );
        assert!(diags.iter().any(|d| d.contains("不存在")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_demo_from_elsewhere_is_collected_once_and_left_out_when_it_is_gone() {
        let root = temp_root("elsewhere");
        let (inside, outside) = (root.join("library"), root.join("b.dem"));
        std::fs::create_dir(&inside).unwrap();
        std::fs::write(inside.join("a.dem"), b"a").unwrap();
        std::fs::write(&outside, b"b").unwrap();
        let places = [
            inside.clone(),
            inside.join("a.dem"),
            outside.clone(),
            root.join("gone.dem"),
        ];
        let (paths, diagnostics) = collect_demo_paths(&places);
        assert_eq!(paths, [outside, inside.join("a.dem")]);
        assert!(diagnostics.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_magic_string_of_a_demo_is_not_a_date() {
        assert_eq!(date_of_stamp("PBDEMS2\0"), None);
        assert_eq!(date_of_stamp(" \0"), None);
        assert_eq!(date_of_stamp("2026-12-01\0").as_deref(), Some("2026-12-01"));

        // Nor is it one in a cache that an older version wrote.
        let root = temp_root("stamp");
        let path = root.join("opened.dem");
        std::fs::write(&path, b"one").unwrap();
        let (size_bytes, modified_unix_secs) = metadata_facts(&path);
        let mut cache = DemoLibraryCache::default();
        cache.record_full_open(
            &path,
            CachedDemoMeta {
                size_bytes,
                modified_unix_secs,
                map_name: None,
                recorded_at: Some("PBDEMS2".into()),
                duration_secs: None,
                tick_rate: None,
                build_num: None,
                score: None,
            },
        );
        let reader = FakeReader {
            calls: AtomicUsize::new(0),
            fail_on: Some("opened.dem".into()),
        };
        let (entries, _) =
            scan_demo_library_with(std::slice::from_ref(&root), &reader, &cache, false);
        assert!(entries[0].cached);
        assert_eq!(entries[0].recorded_at, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fake_reader_is_called_once_per_demo_and_corrupt_file_is_isolated() {
        let root = temp_root("scan");
        std::fs::write(root.join("good.dem"), b"one").unwrap();
        std::fs::write(root.join("bad.dem"), b"two").unwrap();
        let reader = FakeReader {
            calls: AtomicUsize::new(0),
            fail_on: Some("bad.dem".into()),
        };
        let (entries, _) = scan_demo_library_with(
            std::slice::from_ref(&root),
            &reader,
            &DemoLibraryCache::default(),
            false,
        );
        assert_eq!(reader.calls.load(Ordering::SeqCst), 2);
        assert_eq!(entries.len(), 2);
        let bad = entries.iter().find(|e| e.file_name == "bad.dem").unwrap();
        assert!(bad.diagnostic.is_some());
        assert!(bad.map_name.is_none());
        let good = entries.iter().find(|e| e.file_name == "good.dem").unwrap();
        assert_eq!(good.map_name.as_deref(), Some("de_dust2"));
        assert_eq!(good.score, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_returns_score_only_when_metadata_matches() {
        let root = temp_root("cache");
        std::fs::write(root.join("long_mirage.dem"), b"one").unwrap();
        let reader = FakeReader {
            calls: AtomicUsize::new(0),
            fail_on: None,
        };
        let (entries, _) = scan_demo_library_with(
            std::slice::from_ref(&root),
            &reader,
            &DemoLibraryCache::default(),
            true,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].score, None);
        let mut cache = DemoLibraryCache::default();
        cache.record_full_open(
            &entries[0].path,
            CachedDemoMeta {
                size_bytes: entries[0].size_bytes,
                modified_unix_secs: entries[0].modified_unix_secs,
                map_name: Some("de_mirage".into()),
                recorded_at: Some("2025-01-01".into()),
                duration_secs: Some(3600.0),
                tick_rate: Some(64.0),
                build_num: Some(13900),
                score: Some(TeamScore { ct: 13, t: 8 }),
            },
        );
        let (cached, _) =
            scan_demo_library_with(std::slice::from_ref(&root), &reader, &cache, true);
        assert_eq!(cached[0].score, Some(TeamScore { ct: 13, t: 8 }));
        assert!(cached[0].cached);
        // A changed file size invalidates the cached score.
        std::fs::write(root.join("long_mirage.dem"), b"changed-size").unwrap();
        let (changed, _) =
            scan_demo_library_with(std::slice::from_ref(&root), &reader, &cache, true);
        assert_eq!(changed[0].score, None);
        assert!(!changed[0].cached);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn demos_without_a_recorded_date_go_by_the_date_of_the_file() {
        let written = |name: &str, at: u64| DemoLibraryEntry {
            modified_unix_secs: Some(at),
            ..entry(name, None, None, None)
        };
        let entries = [
            written("a.dem", 20),
            written("b.dem", 30),
            written("c.dem", 10),
        ];
        let names = |sort| {
            let sorted = filter_and_sort(&entries, "", sort);
            sorted.into_iter().map(|e| e.file_name).collect::<Vec<_>>()
        };
        assert_eq!(names(LibrarySort::DateDesc), ["b.dem", "a.dem", "c.dem"]);
        assert_eq!(names(LibrarySort::DateAsc), ["c.dem", "a.dem", "b.dem"]);
    }

    #[test]
    fn search_and_every_sort_are_stable_and_do_not_mutate_input() {
        let entries = vec![
            entry(
                "b_mirage.dem",
                Some("de_mirage"),
                Some("2025-01-02"),
                Some(2000.0),
            ),
            entry(
                "a_dust_old.dem",
                Some("de_dust2"),
                Some("2024-01-01"),
                Some(1000.0),
            ),
            entry("c_unknown.dem", None, None, None),
        ];
        let original = entries.clone();
        assert_eq!(
            filter_and_sort(&entries, "mirage", LibrarySort::Name).len(),
            1
        );
        assert_eq!(
            filter_and_sort(&entries, "C:/DEMOS", LibrarySort::Name).len(),
            3
        );
        assert_eq!(
            filter_and_sort(&entries, "2024", LibrarySort::Name)[0].file_name,
            "a_dust_old.dem"
        );
        let dates_desc = filter_and_sort(&entries, "", LibrarySort::DateDesc);
        assert_eq!(dates_desc[0].file_name, "b_mirage.dem");
        assert_eq!(dates_desc[1].file_name, "a_dust_old.dem");
        let dates_asc = filter_and_sort(&entries, "", LibrarySort::DateAsc);
        assert_eq!(dates_asc[2].file_name, "b_mirage.dem");
        let names = filter_and_sort(&entries, "", LibrarySort::Name);
        assert_eq!(names[0].file_name, "a_dust_old.dem");
        let maps = filter_and_sort(&entries, "", LibrarySort::Map);
        assert_eq!(maps[0].file_name, "c_unknown.dem");
        let duration_desc = filter_and_sort(&entries, "", LibrarySort::DurationDesc);
        assert_eq!(duration_desc[0].file_name, "b_mirage.dem");
        let duration_asc = filter_and_sort(&entries, "", LibrarySort::DurationAsc);
        assert_eq!(duration_asc[0].file_name, "a_dust_old.dem");
        assert_eq!(duration_asc[2].file_name, "c_unknown.dem");
        assert_eq!(entries, original, "filter_and_sort must not mutate input");
    }

    #[test]
    fn score_from_rounds_counts_only_known_winners() {
        let round = |winner_team| demosight_domain::RoundInfo {
            number: 0,
            start_tick: None,
            freeze_end_tick: None,
            end_tick: demosight_domain::Tick::ZERO,
            official_end_tick: None,
            winner_team,
            reason: String::new(),
            is_knife_round: false,
        };
        let rounds = vec![
            round(demosight_domain::Team::CounterTerrorist),
            round(demosight_domain::Team::Terrorist),
            round(demosight_domain::Team::Terrorist),
            round(demosight_domain::Team::Unknown),
        ];
        assert_eq!(score_from_rounds(&rounds), TeamScore { ct: 1, t: 2 });
    }
    #[test]
    fn stale_generation_results_are_rejected() {
        let mut generation = LibraryScanGeneration::default();
        let first = generation.advance();
        let second = generation.advance();
        let result = LibraryScanResult {
            generation: first,
            entries: Vec::new(),
            diagnostics: Vec::new(),
        };
        assert!(generation.accept(second, result.clone()).is_none());
        let accepted = generation.accept(
            second,
            LibraryScanResult {
                generation: second,
                ..result
            },
        );
        assert!(accepted.is_some());
        assert_eq!(accepted.unwrap().generation, second);
    }

    #[test]
    fn real_awpy_header_reader_reads_sample_when_present_without_writing_source() {
        let Some(samples) =
            std::env::var_os("DEMOSIGHT_SAMPLES").or_else(|| std::env::var_os("OTTO_SAMPLES"))
        else {
            return;
        };
        let dir = PathBuf::from(samples);
        if !dir.is_dir() {
            return;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return;
        };
        let Some(path) = rd
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem")))
        else {
            return;
        };
        let before = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        let facts = AwpyHeaderReader
            .read_header(&path)
            .expect("sample header should parse");
        assert!(
            facts
                .map_name
                .as_deref()
                .is_some_and(|m| m.starts_with("de_")),
            "facts={facts:?}"
        );
        assert!(facts.duration_secs.is_some_and(|d| d > 0.0));
        let after = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        assert_eq!(before, after, "header read must not modify source demo");
    }

    #[test]
    fn saving_the_library_cache_never_overwrites_a_newer_version() {
        let path = std::env::temp_dir().join(format!(
            "demosight-demo-library-cache-future-{}.json",
            std::process::id()
        ));
        let raw = r#"{"schema_version":99,"entries":{},"new_key":true}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(DemoLibraryCache::default().save_to(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        std::fs::write(&path, r#"{"schema_version":1,"entries":{}}"#).unwrap();
        DemoLibraryCache::default().save_to(&path).unwrap();
        let (loaded, diag) = DemoLibraryCache::load_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, DemoLibraryCache::default());
        let _ = std::fs::remove_file(path);
    }
}
