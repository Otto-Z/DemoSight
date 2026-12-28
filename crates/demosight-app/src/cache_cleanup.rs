//! Background cleanup of obsolete or over-budget caches written by this application.
//!
//! Only recognized demo, analysis, and map cache entries under `app_data_root` are ever touched.
//! Notes, settings, match history, covers, logs, and unrecognized files are strictly left alone.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Total size limit kept across current-format caches before evicting least-recently-used entries.
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 10 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed_stale_entries: usize,
    pub removed_over_budget_entries: usize,
    pub freed_bytes: u64,
    pub remaining_bytes: u64,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    path: PathBuf,
    is_dir: bool,
    size_bytes: u64,
    last_used: SystemTime,
}

/// Start cache cleanup on a low-impact background thread against the default app data directory.
pub fn spawn_default_cleanup() {
    let root = demosight_platform::app_data_dir();
    let _ = std::thread::Builder::new()
        .name("demosight-cache-cleanup".into())
        .spawn(move || {
            let report = cleanup_app_data_dir(&root, DEFAULT_MAX_CACHE_BYTES);
            if report.removed_stale_entries > 0 || report.removed_over_budget_entries > 0 {
                tracing::info!(
                    stale = report.removed_stale_entries,
                    evicted = report.removed_over_budget_entries,
                    freed_mib = report.freed_bytes / (1024 * 1024),
                    remaining_mib = report.remaining_bytes / (1024 * 1024),
                    "background cache cleanup finished"
                );
            }
        });
}

/// Delete stale-format demo, analysis, and map caches, then evict least-recently-used
/// current-format caches until the combined size is within `max_cache_bytes`.
pub fn cleanup_app_data_dir(app_data_root: &Path, max_cache_bytes: u64) -> CleanupReport {
    let mut report = CleanupReport::default();
    let mut current_entries = Vec::new();

    scan_demos_dir(
        &app_data_root.join("demos"),
        &mut report,
        &mut current_entries,
    );
    scan_maps_dir(
        &app_data_root.join("cache").join("assets").join("maps"),
        &mut report,
        &mut current_entries,
    );
    scan_maps_dir(
        &app_data_root.join("cache").join("assets"),
        &mut report,
        &mut current_entries,
    );

    let mut total_bytes: u64 = current_entries
        .iter()
        .fold(0u64, |acc, entry| acc.saturating_add(entry.size_bytes));
    if total_bytes > max_cache_bytes {
        current_entries.sort_by(|a, b| {
            a.last_used
                .cmp(&b.last_used)
                .then_with(|| a.path.cmp(&b.path))
        });
        for entry in current_entries {
            if total_bytes <= max_cache_bytes {
                break;
            }
            if remove_entry(&entry) {
                total_bytes = total_bytes.saturating_sub(entry.size_bytes);
                report.removed_over_budget_entries += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(entry.size_bytes);
            }
        }
    }
    report.remaining_bytes = total_bytes;
    report
}

/// Kept in sync with `demosight-analysis/src/cache.rs` so stale `.dsanalysis` files are still
/// cleaned up without pulling the analysis crate into `demosight-app`.
const ANALYSIS_FORMAT_VERSION: u32 = 3;

fn scan_demos_dir(dir: &Path, report: &mut CleanupReport, current: &mut Vec<CacheEntry>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let (version, own) = if let Some(version) = parse_demo_cache_version(name) {
            (version, demosight_demo::cache::CACHE_FORMAT_VERSION)
        } else if let Some(version) = parse_analysis_cache_version(name) {
            (version, ANALYSIS_FORMAT_VERSION)
        } else {
            continue;
        };
        // A newer player on this computer still wants its own.
        if version > own {
            continue;
        }
        let is_current = version == own;
        let item = CacheEntry {
            path,
            is_dir: false,
            size_bytes: meta.len(),
            last_used: last_used_time(&meta),
        };
        if is_current {
            current.push(item);
        } else if remove_entry(&item) {
            report.removed_stale_entries += 1;
            report.freed_bytes = report.freed_bytes.saturating_add(item.size_bytes);
        }
    }
}

fn scan_maps_dir(dir: &Path, report: &mut CleanupReport, current: &mut Vec<CacheEntry>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with("mapbin-") {
            continue;
        }
        let Some(meta_parser_version) = is_program_asset_cache_dir(&path) else {
            continue;
        };
        let Some((size_bytes, last_used)) = dir_size_and_last_used(&path) else {
            continue;
        };
        let own = (
            demosight_assets::PARSER_VERSION,
            demosight_assets::map_cache::MAP_CACHE_FORMAT_VERSION,
        );
        let versions = parse_map_cache_versions(name);
        if versions.is_some_and(|versions| versions > own) {
            continue;
        }
        let is_current =
            versions == Some(own) && meta_parser_version == demosight_assets::PARSER_VERSION;
        let item = CacheEntry {
            path,
            is_dir: true,
            size_bytes,
            last_used,
        };
        if is_current {
            current.push(item);
        } else if remove_entry(&item) {
            report.removed_stale_entries += 1;
            report.freed_bytes = report.freed_bytes.saturating_add(item.size_bytes);
        }
    }
}

fn remove_entry(entry: &CacheEntry) -> bool {
    if entry.is_dir {
        fs::remove_dir_all(&entry.path).is_ok()
    } else {
        fs::remove_file(&entry.path).is_ok()
    }
}

fn last_used_time(meta: &fs::Metadata) -> SystemTime {
    let accessed = meta.accessed().unwrap_or(UNIX_EPOCH);
    let modified = meta.modified().unwrap_or(UNIX_EPOCH);
    accessed.max(modified)
}

fn dir_size_and_last_used(dir: &Path) -> Option<(u64, SystemTime)> {
    let mut total = 0u64;
    let mut latest = UNIX_EPOCH;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let meta = fs::symlink_metadata(entry.path()).ok()?;
        if meta.is_file() {
            total = total.saturating_add(meta.len());
            latest = latest.max(last_used_time(&meta));
        }
    }
    Some((total, latest))
}

/// Validate that a directory matches `AssetCache`'s on-disk shape and contains no foreign files.
/// Returns `meta.parser_version` when valid.
fn is_program_asset_cache_dir(dir: &Path) -> Option<u32> {
    let mut has_meta = false;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let meta = fs::symlink_metadata(entry.path()).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        let name = entry.file_name();
        let name = name.to_str()?;
        if name == "meta.json" {
            has_meta = true;
        } else if name != "payload.bin" && !name.ends_with(".tmp") {
            return None;
        }
    }
    if !has_meta {
        return None;
    }
    let meta_bytes = fs::read(dir.join("meta.json")).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&meta_bytes).ok()?;
    let obj = value.as_object()?;
    let key = obj.get("key")?.as_str()?;
    if key.is_empty() {
        return None;
    }
    let parser_version = obj.get("parser_version")?.as_u64()?;
    u32::try_from(parser_version).ok()
}

/// Parse `<format_version>-<file_size>-<modified_ticks>-<64_hex>.dscache`.
pub fn parse_demo_cache_version(file_name: &str) -> Option<u32> {
    let stem = file_name.strip_suffix(".dscache")?;
    let mut parts = stem.split('-');
    let version = parts.next()?.parse::<u32>().ok()?;
    let _size = parts.next()?.parse::<u64>().ok()?;
    let _mtime = parts.next()?.parse::<u128>().ok()?;
    let hash = parts.next()?;
    if parts.next().is_some() || hash.len() != 64 || !is_ascii_hex(hash) {
        return None;
    }
    Some(version)
}

/// Parse `<demo_stem>.v<analysis_version>-<fingerprint_hex>.dsanalysis`.
pub fn parse_analysis_cache_version(file_name: &str) -> Option<u32> {
    let stem = file_name.strip_suffix(".dsanalysis")?;
    let (prefix, fingerprint) = stem.rsplit_once('-')?;
    if fingerprint.len() < 16 || !is_ascii_hex(fingerprint) {
        return None;
    }
    let (demo_stem, version_str) = prefix.rsplit_once(".v")?;
    if demo_stem.is_empty() || version_str.is_empty() {
        return None;
    }
    version_str.parse::<u32>().ok()
}

/// Parse `(parser_version, format_version)` from `mapbin-<map>-...-p<P>-f<F>-pv<PX>`.
pub fn parse_map_cache_versions(dir_name: &str) -> Option<(u32, u32)> {
    let rest = dir_name.strip_prefix("mapbin-")?;
    let (before_pv, pv_str) = rest.rsplit_once("-pv")?;
    if pv_str.is_empty() || pv_str.parse::<u32>().is_err() {
        return None;
    }
    let (before_f, f_str) = before_pv.rsplit_once("-f")?;
    let format_version = f_str.parse::<u32>().ok()?;
    let (prefix, p_str) = before_f.rsplit_once("-p")?;
    if prefix.is_empty() {
        return None;
    }
    let parser_version = p_str.parse::<u32>().ok()?;
    Some((parser_version, format_version))
}

fn is_ascii_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::time::Duration;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "otto-t5-cleanup-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_map_entry(parent: &Path, name: &str, parser_version: u32, payload: &[u8]) -> PathBuf {
        let dir = parent.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("payload.bin"), payload).unwrap();
        let meta = serde_json::json!({
            "key": name,
            "parser_version": parser_version,
            "created_unix": 1u64,
            "payload_len": payload.len(),
        });
        fs::write(dir.join("meta.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        dir
    }

    fn demo_cache_name(version: u32, fill: char) -> String {
        let hash: String = std::iter::repeat_n(fill, 64).collect();
        format!("{version}-12345-67890-{hash}.dscache")
    }

    fn analysis_cache_name(version: u32, fill: char) -> String {
        let hash: String = std::iter::repeat_n(fill, 64).collect();
        format!("demo21.dem.v{version}-{hash}.dsanalysis")
    }

    fn map_cache_name(map: &str, parser: u32, format: u32) -> String {
        format!("mapbin-{map}-sz100-mt200-cs0123456789abcdef-p{parser}-f{format}-pv512")
    }

    #[test]
    fn parser_rejects_malformed_cache_names() {
        assert_eq!(parse_demo_cache_version("random.dscache"), None);
        assert_eq!(parse_demo_cache_version("9-1-2-short.dscache"), None);
        assert_eq!(parse_analysis_cache_version("demo.dsanalysis"), None);
        assert_eq!(
            parse_analysis_cache_version(".v3-0123456789abcdef.dsanalysis"),
            None
        );
        assert_eq!(parse_map_cache_versions("mapbin-user-custom"), None);
        assert_eq!(
            parse_map_cache_versions("other-de_mirage-p5-f25-pv512"),
            None
        );
    }

    #[test]
    fn cleanup_removes_only_stale_caches_and_preserves_notes_history_settings_and_unknown_files() {
        let root = temp_root("stale");
        let demos = root.join("demos");
        let maps = root.join("cache").join("assets").join("maps");
        let notes = root.join("notes");
        let history = root.join("history");
        fs::create_dir_all(&demos).unwrap();
        fs::create_dir_all(&maps).unwrap();
        fs::create_dir_all(&notes).unwrap();
        fs::create_dir_all(&history).unwrap();

        let cur_demo = demos.join(demo_cache_name(
            demosight_demo::cache::CACHE_FORMAT_VERSION,
            'a',
        ));
        let old_demo = demos.join(demo_cache_name(
            demosight_demo::cache::CACHE_FORMAT_VERSION.saturating_sub(1),
            'b',
        ));
        let cur_ana = demos.join(analysis_cache_name(ANALYSIS_FORMAT_VERSION, 'c'));
        let old_ana = demos.join(analysis_cache_name(
            ANALYSIS_FORMAT_VERSION.saturating_sub(1),
            'd',
        ));
        let unknown_in_demos = demos.join("user-note.dscache");

        fs::write(&cur_demo, vec![1u8; 64]).unwrap();
        fs::write(&old_demo, vec![2u8; 128]).unwrap();
        fs::write(&cur_ana, vec![3u8; 64]).unwrap();
        fs::write(&old_ana, vec![4u8; 256]).unwrap();
        fs::write(&unknown_in_demos, b"keep me").unwrap();

        let cur_map = write_map_entry(
            &maps,
            &map_cache_name(
                "de_mirage",
                demosight_assets::PARSER_VERSION,
                demosight_assets::map_cache::MAP_CACHE_FORMAT_VERSION,
            ),
            demosight_assets::PARSER_VERSION,
            &[5u8; 512],
        );
        let old_map = write_map_entry(
            &maps,
            &map_cache_name(
                "de_mirage",
                demosight_assets::PARSER_VERSION,
                demosight_assets::map_cache::MAP_CACHE_FORMAT_VERSION.saturating_sub(1),
            ),
            demosight_assets::PARSER_VERSION,
            &[6u8; 512],
        );
        let foreign_map = maps.join("mapbin-user-custom");
        fs::create_dir_all(&foreign_map).unwrap();
        fs::write(foreign_map.join("readme.txt"), b"keep me").unwrap();

        let note_file = notes.join("match1.json");
        let history_file = history.join("abc.json");
        let settings_file = root.join("settings.json");
        let layout_file = root.join("window-layout.json");
        let b1_file = root.join("b1-settings.json");
        let unknown_file = root.join("keep.txt");
        for path in [
            &note_file,
            &history_file,
            &settings_file,
            &layout_file,
            &b1_file,
            &unknown_file,
        ] {
            fs::write(path, b"keep").unwrap();
        }

        let report = cleanup_app_data_dir(&root, DEFAULT_MAX_CACHE_BYTES);
        assert_eq!(report.removed_stale_entries, 3);
        assert_eq!(report.removed_over_budget_entries, 0);

        assert!(!old_demo.exists());
        assert!(!old_ana.exists());
        assert!(!old_map.exists());

        assert!(cur_demo.exists());
        assert!(cur_ana.exists());
        assert!(cur_map.exists());
        assert!(unknown_in_demos.exists());
        assert!(foreign_map.exists());
        assert!(note_file.exists());
        assert!(history_file.exists());
        assert!(settings_file.exists());
        assert!(layout_file.exists());
        assert!(b1_file.exists());
        assert!(unknown_file.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_leaves_the_caches_of_a_newer_program_alone() {
        let root = temp_root("newer");
        let demos = root.join("demos");
        let maps = root.join("cache").join("assets").join("maps");
        fs::create_dir_all(&demos).unwrap();
        let parser = demosight_assets::PARSER_VERSION;
        let format = demosight_assets::map_cache::MAP_CACHE_FORMAT_VERSION;
        let newer = [
            demos.join(demo_cache_name(
                demosight_demo::cache::CACHE_FORMAT_VERSION + 1,
                'a',
            )),
            demos.join(analysis_cache_name(ANALYSIS_FORMAT_VERSION + 1, 'b')),
        ];
        for path in &newer {
            fs::write(path, [1u8; 64]).unwrap();
        }
        let newer_maps = [(parser, format + 1), (parser + 1, format)].map(|(parser, format)| {
            write_map_entry(
                &maps,
                &map_cache_name("de_mirage", parser, format),
                parser,
                &[2u8; 64],
            )
        });

        let report = cleanup_app_data_dir(&root, 0);
        assert_eq!(report, CleanupReport::default());
        assert!(newer.iter().chain(&newer_maps).all(|path| path.exists()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_evicts_oldest_current_caches_when_over_budget() {
        let root = temp_root("budget");
        let demos = root.join("demos");
        let notes = root.join("notes");
        fs::create_dir_all(&demos).unwrap();
        fs::create_dir_all(&notes).unwrap();

        let oldest = demos.join(demo_cache_name(
            demosight_demo::cache::CACHE_FORMAT_VERSION,
            '1',
        ));
        let middle = demos.join(demo_cache_name(
            demosight_demo::cache::CACHE_FORMAT_VERSION,
            '2',
        ));
        let newest = demos.join(demo_cache_name(
            demosight_demo::cache::CACHE_FORMAT_VERSION,
            '3',
        ));
        let note_file = notes.join("big-note.json");

        let base = SystemTime::now() - Duration::from_secs(600);
        for (idx, path) in [&oldest, &middle, &newest].into_iter().enumerate() {
            fs::write(path, vec![0u8; 1000]).unwrap();
            let file = OpenOptions::new().write(true).open(path).unwrap();
            let when = base + Duration::from_secs((idx as u64) * 120);
            let times = fs::FileTimes::new().set_accessed(when).set_modified(when);
            file.set_times(times).unwrap();
        }
        fs::write(&note_file, vec![9u8; 5000]).unwrap();

        let report = cleanup_app_data_dir(&root, 2200);
        assert_eq!(report.removed_stale_entries, 0);
        assert_eq!(report.removed_over_budget_entries, 1);
        assert_eq!(report.freed_bytes, 1000);
        assert_eq!(report.remaining_bytes, 2000);

        assert!(!oldest.exists());
        assert!(middle.exists());
        assert!(newest.exists());
        assert!(note_file.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
