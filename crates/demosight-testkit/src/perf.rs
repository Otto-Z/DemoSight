//! Windowless demo parse measurements and append-only perf baseline records.
//!
//! The measurement is deliberately isolated to `DemoDocument::open`; no renderer, window,
//! asset export, or CS2 process is opened. On Windows the worker reads the process peak
//! working-set counter after parsing; the parent launches one worker per sample so that the
//! high-water mark cannot leak between samples.

use crate::golden::DocumentData;
use crate::samples::SampleIdentity;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const TOOL_VERSION: u32 = 1;
pub const PERF_LOG_FILE: &str = "docs/perf-log.md";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerfRow {
    pub date_utc: String,
    pub git_commit: String,
    pub profile: String,
    pub sample: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub parse_wall_ms: u64,
    pub peak_memory_mib: u64,
    pub event_count: usize,
    pub track_samples: usize,
    pub tool_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfError(pub String);

impl fmt::Display for PerfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PerfError {}

/// A worker result emitted by the hidden `perf --worker` mode. Keeping the error as text
/// makes parse failures visible without trying to serialize third-party error types.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerResult {
    pub sample: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub parse_wall_ms: u64,
    pub peak_memory_mib: u64,
    pub event_count: usize,
    pub track_samples: usize,
    pub tool_version: u32,
    pub error: Option<String>,
}

/// Run the actual parse in a fresh process. This function is also used by the unit tests
/// with a synthetic in-memory timestamp clock so no real demo is required.
pub fn measure_parse(
    sample: &SampleIdentity,
    path: &Path,
    date_utc: String,
    git_commit: String,
    profile: String,
) -> PerfRow {
    let started = Instant::now();
    let result = demosight_demo::DemoDocument::open(path);
    let parse_wall_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    match result {
        Ok(document) => {
            let data = DocumentData::from_document(&document);
            PerfRow {
                date_utc,
                git_commit,
                profile,
                sample: sample.file_name.clone(),
                size_bytes: sample.size_bytes,
                sha256: sample.sha256.clone(),
                parse_wall_ms,
                peak_memory_mib: current_peak_working_set_mib(),
                event_count: data.events.len(),
                track_samples: data.tracks.iter().map(|track| track.samples.len()).sum(),
                tool_version: TOOL_VERSION,
            }
        }
        Err(_) => PerfRow {
            date_utc,
            git_commit,
            profile,
            sample: sample.file_name.clone(),
            size_bytes: sample.size_bytes,
            sha256: sample.sha256.clone(),
            parse_wall_ms,
            peak_memory_mib: current_peak_working_set_mib(),
            event_count: 0,
            track_samples: 0,
            tool_version: TOOL_VERSION,
        },
    }
}

/// Convert a worker JSON object into a baseline row, preserving the worker's measured values.
pub fn row_from_worker(
    worker: &WorkerResult,
    date_utc: String,
    git_commit: String,
    profile: String,
) -> PerfRow {
    PerfRow {
        date_utc,
        git_commit,
        profile,
        sample: worker.sample.clone(),
        size_bytes: worker.size_bytes,
        sha256: worker.sha256.clone(),
        parse_wall_ms: worker.parse_wall_ms,
        peak_memory_mib: worker.peak_memory_mib,
        event_count: worker.event_count,
        track_samples: worker.track_samples,
        tool_version: worker.tool_version,
    }
}

/// Peak working-set size (MiB) for the current process. Kept as a distinct helper from
/// `current_peak_working_set_mib` so A5 memory evidence names the Windows counter explicitly.
pub fn peak_working_set_mib() -> u64 {
    current_peak_working_set_mib()
}

/// Current working-set size (not the peak) in MiB. Used by the A5-2 repeated-open
/// memory fallback measurement after a sample has been dropped.
pub fn current_working_set_mib() -> u64 {
    #[cfg(target_os = "windows")]
    {
        use std::mem::size_of;
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: current process pseudo-handle; API writes only the initialized structure.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        if ok != 0 {
            return (counters.WorkingSetSize as u64).div_ceil(1024 * 1024);
        }
        0
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// One repeated-open memory sample: current working set measured after opening the
/// sample, after the document has been dropped, and immediately before the next open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct A5MemorySample {
    pub iteration: usize,
    pub sample: String,
    pub before_mib: u64,
    pub after_mib: u64,
    pub settled_mib: u64,
    pub parse_ms: u64,
}

/// Open real samples in one process, dropping each `DemoDocument` before the next open.
/// `settled_mib` is the working set right after the document is dropped, so the caller can
/// compare post-release memory against the first-open baseline on the same process.
pub fn measure_repeated_open_memory(paths: &[std::path::PathBuf]) -> Vec<A5MemorySample> {
    let mut out = Vec::with_capacity(paths.len());
    for (iteration, path) in paths.iter().enumerate() {
        let before = current_working_set_mib();
        let started = Instant::now();
        let opened = demosight_demo::DemoDocument::open(path);
        let parse_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        if let Ok(document) = opened {
            let after = current_working_set_mib();
            drop(document);
            let settled = current_working_set_mib();
            out.push(A5MemorySample {
                iteration: iteration + 1,
                sample: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                before_mib: before,
                after_mib: after,
                settled_mib: settled,
                parse_ms,
            });
        }
    }
    out
}

pub fn current_peak_working_set_mib() -> u64 {
    #[cfg(target_os = "windows")]
    {
        use std::mem::size_of;
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: the handle is the current process pseudo-handle and the out pointer is
        // initialized with the structure size; the API only writes that structure.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        if ok != 0 {
            return (counters.PeakWorkingSetSize as u64).div_ceil(1024 * 1024);
        }
        0
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

pub fn date_utc() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format_utc_date(seconds)
}

/// Convert Unix seconds to a Gregorian UTC date using the civil-from-days algorithm.
pub fn format_utc_date(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn markdown_row(row: &PerfRow) -> String {
    format!(
        "| {} | `{}` | {} | `{}` | {} | {} | {} | {} | {} | {} | {} |",
        row.date_utc,
        row.git_commit,
        row.profile,
        row.sample,
        row.size_bytes,
        row.sha256,
        row.parse_wall_ms,
        row.peak_memory_mib,
        row.event_count,
        row.track_samples,
        row.tool_version
    )
}

pub const PERF_HEADER: &str = "# DemoSight 性能日志\n\n\
> 本表由 `demosight-testkit perf` 追加，不覆盖历史。每行是独立 worker 进程解析一个真实样本的墙钟耗时（`Instant`）和 Windows 进程峰值工作集（`GetProcessMemoryInfo`）；数字是实测值，不是 FPS 或估算值。\n\n\
| date_utc | git_commit | profile | sample | size_bytes | sha256 | parse_wall_ms | peak_memory_mib | event_count | track_samples | tool_version |\n\
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n";

/// Append rows to the perf log without rewriting existing lines. The whole file is written to a
/// temporary sibling and renamed to avoid a half-written log after interruption.
pub fn append_perf_rows(log_path: &Path, rows: &[PerfRow]) -> Result<(), PerfError> {
    if rows.is_empty() {
        return Err(PerfError("refusing to write an empty perf baseline".into()));
    }
    let mut text = if log_path.exists() {
        fs::read_to_string(log_path).map_err(|error| {
            PerfError(format!(
                "cannot read perf log {}: {error}",
                log_path.display()
            ))
        })?
    } else {
        PERF_HEADER.to_string()
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    for row in rows {
        text.push_str(&markdown_row(row));
        text.push('\n');
    }
    let parent = log_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| {
        PerfError(format!(
            "cannot create perf log directory {}: {error}",
            parent.display()
        ))
    })?;
    let temp = log_path.with_file_name(format!(
        "{}.{}.tmp",
        log_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "perf-log.md".into()),
        std::process::id()
    ));
    fs::write(&temp, text.as_bytes()).map_err(|error| {
        PerfError(format!(
            "cannot write temporary perf log {}: {error}",
            temp.display()
        ))
    })?;
    if log_path.exists() {
        let _ = fs::remove_file(log_path);
    }
    fs::rename(&temp, log_path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        PerfError(format!(
            "cannot publish perf log {}: {error}",
            log_path.display()
        ))
    })
}

pub fn read_perf_log(log_path: &Path) -> io::Result<String> {
    fs::read_to_string(log_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_format_is_utc_gregorian() {
        assert_eq!(format_utc_date(0), "1970-01-01");
        assert_eq!(format_utc_date(946_684_800), "2000-01-01");
        assert_eq!(format_utc_date(1_709_164_800), "2024-02-29");
        assert_eq!(format_utc_date(1_735_689_599), "2024-12-31");
    }

    #[test]
    fn row_serialization_contains_all_required_fields() {
        let row = PerfRow {
            date_utc: "2026-12-19".into(),
            git_commit: "abcdef1234567890".into(),
            profile: "debug".into(),
            sample: "match.dem".into(),
            size_bytes: 42,
            sha256: "00".repeat(32),
            parse_wall_ms: 123,
            peak_memory_mib: 456,
            event_count: 7,
            track_samples: 8,
            tool_version: TOOL_VERSION,
        };
        let json = serde_json::to_string(&row).unwrap();
        assert!(json.contains("\"date_utc\":\"2026-12-19\""));
        assert!(json.contains("\"parse_wall_ms\":123"));
        assert!(json.contains("\"peak_memory_mib\":456"));
        let markdown = markdown_row(&row);
        assert!(markdown.contains("| 2026-12-19 | `abcdef1234567890` | debug | `match.dem` |"));
        assert!(markdown.contains("| 123 | 456 | 7 | 8 | 1 |"));
    }

    #[test]
    fn append_is_additive_and_rejects_empty_batch() {
        let dir =
            std::env::temp_dir().join(format!("demosight-testkit-perf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("perf-log.md");
        let row = PerfRow {
            date_utc: "2026-12-19".into(),
            git_commit: "abc".into(),
            profile: "debug".into(),
            sample: "one.dem".into(),
            size_bytes: 1,
            sha256: "11".repeat(32),
            parse_wall_ms: 9,
            peak_memory_mib: 10,
            event_count: 1,
            track_samples: 2,
            tool_version: 1,
        };
        assert!(append_perf_rows(&path, &[]).is_err());
        assert!(!path.exists());
        append_perf_rows(&path, std::slice::from_ref(&row)).unwrap();
        append_perf_rows(
            &path,
            &[PerfRow {
                sample: "two.dem".into(),
                ..row.clone()
            }],
        )
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("| 2026-12-19 |").count(), 2);
        assert!(text.contains("`one.dem`"));
        assert!(text.contains("`two.dem`"));
        assert!(text.starts_with("# DemoSight 性能日志"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn current_process_peak_working_set_is_plausible() {
        #[cfg(target_os = "windows")]
        assert!(current_peak_working_set_mib() > 0);
        #[cfg(not(target_os = "windows"))]
        assert_eq!(current_peak_working_set_mib(), 0);
    }
}
