//! Daily tracing logs and panic crash reports for DemoSight.
//!
//! The logging path is always derived from the platform app-data root: on Windows that is
//! `%LOCALAPPDATA%\\DemoSight\\logs\\`. A synchronous daily rolling writer is used on purpose:
//! when a panic occurs the hook can read the already-flushed current log file immediately, without
//! a non-blocking worker race. Tests use an explicit temp directory and never write into the CS2
//! installation.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::time::ChronoUtc;

const MAX_TAIL_LINES: usize = 200;
const LOG_PREFIX: &str = "demosight";
const LOG_SUFFIX: &str = "log";

/// Keeps the global subscriber alive for the lifetime of the application. The synchronous
/// rolling appender itself does not require a background guard, but holding this value makes
/// ownership explicit at the call site.
#[derive(Debug, Clone, Copy, Default)]
pub struct LoggingGuard;

/// Path used by the application. `DEMOSIGHT_LOG_DIR` (or legacy `OTTO_LOG_DIR`) is an explicit
/// test/developer override; without it this is `demosight_platform::logs_dir()`.
pub fn logs_dir() -> PathBuf {
    for key in ["DEMOSIGHT_LOG_DIR", "OTTO_LOG_DIR"] {
        if let Ok(value) = std::env::var(key)
            && !value.trim().is_empty()
        {
            return PathBuf::from(value);
        }
    }
    demosight_platform::logs_dir()
}

/// Format a UTC instant as `YYYY-MM-DD`. The daily rolling appender itself uses UTC filenames.
pub fn utc_date_from_unix(unix_seconds: u64) -> String {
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

pub fn current_utc_date() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    utc_date_from_unix(seconds)
}

/// File name prefix used with `tracing_appender::rolling::Builder`: the resulting file is
/// `demosight.YYYY-MM-DD.log` (UTC day).
pub fn daily_log_file_name(utc_date: &str) -> String {
    format!("{LOG_PREFIX}.{utc_date}.{LOG_SUFFIX}")
}

/// Install the process-wide subscriber and panic hook once. Calling it repeatedly is safe and
/// returns the same guard. Logs are INFO by default; `DEMOSIGHT_LOG` (or legacy `OTTO_LOG`)
/// accepts a tracing filter such as `debug` or `demosight_app=trace`.
pub fn init_logging() -> LoggingGuard {
    static INSTANCE: OnceLock<LoggingGuard> = OnceLock::new();
    *INSTANCE.get_or_init(|| init_logging_with_dir(&logs_dir()))
}

/// Same as [`init_logging`] with an explicit directory. Used by the controlled probe and tests;
/// the application uses the default `%LOCALAPPDATA%\DemoSight\logs\` root.
pub fn init_logging_with_dir(dir: &Path) -> LoggingGuard {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let _ = fs::create_dir_all(dir);
        let filter = ["DEMOSIGHT_LOG", "OTTO_LOG"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok())
            .and_then(|value| EnvFilter::try_new(value).ok())
            .or_else(|| EnvFilter::try_from_default_env().ok())
            .unwrap_or_else(|| EnvFilter::new("info"));
        let file_appender = tracing_appender::rolling::Builder::new()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix(LOG_PREFIX)
            .filename_suffix(LOG_SUFFIX)
            .build(dir)
            .ok();
        if let Some(appender) = file_appender {
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_timer(ChronoUtc::rfc_3339())
                .with_writer(appender)
                .finish();
            let _ = tracing::subscriber::set_global_default(subscriber);
        }
        install_panic_hook();
    });
    LoggingGuard
}

/// Install the panic hook once. The hook writes the crash report first and then delegates to
/// the previous hook, preserving the normal panic/exit behavior. All report generation returns
/// `Result`; failures are ignored rather than panicking inside the hook.
pub fn install_panic_hook() {
    static HOOK: OnceLock<()> = OnceLock::new();
    HOOK.get_or_init(|| {
        let previous = std::panic::take_hook();
        let log_dir = logs_dir();
        std::panic::set_hook(Box::new(move |info| {
            let payload = panic_payload(info.payload());
            let location = info
                .location()
                .map(|location| {
                    format!(
                        "{}:{}:{}",
                        location.file(),
                        location.line(),
                        location.column()
                    )
                })
                .unwrap_or_else(|| "unknown".to_string());
            let _ = write_crash_report(
                &log_dir,
                &payload,
                &location,
                std::thread::current().name().unwrap_or("unnamed"),
                &std::backtrace::Backtrace::force_capture().to_string(),
            );
            previous(info);
        }));
    });
}

fn panic_payload(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

/// Write a crash report using the current log files as the tail source. The caller normally is
/// the panic hook; tests call this directly to verify all required sections deterministically.
pub fn write_crash_report(
    log_dir: &Path,
    payload: &str,
    location: &str,
    thread: &str,
    backtrace: &str,
) -> std::io::Result<PathBuf> {
    fs::create_dir_all(log_dir)?;
    let tail = collect_recent_log_lines(log_dir, MAX_TAIL_LINES)?;
    let (stamp, millis) = utc_stamp_parts();
    let pid = std::process::id();
    let mut name = format!("crash-{stamp}-{pid}.log");
    let mut suffix = 1u32;
    while log_dir.join(&name).exists() {
        name = format!("crash-{stamp}-{pid}-{suffix}.log");
        suffix += 1;
    }
    let report = format_crash_report(
        &utc_timestamp_rfc3339(),
        payload,
        location,
        thread,
        backtrace,
        &tail,
        millis,
    );
    let path = log_dir.join(name);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    file.write_all(report.as_bytes())?;
    file.flush()?;
    Ok(path)
}

/// Render the crash report body. This is a pure function so tests can assert required sections
/// without touching a filesystem or inventing a panic.
pub fn format_crash_report(
    timestamp: &str,
    payload: &str,
    location: &str,
    thread: &str,
    backtrace: &str,
    tail_lines: &[String],
    _millis: u32,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "DemoSight crash report");
    let _ = writeln!(out, "timestamp_utc: {timestamp}");
    let _ = writeln!(out, "thread: {thread}");
    let _ = writeln!(out, "location: {location}");
    let _ = writeln!(out, "payload: {payload}");
    let _ = writeln!(out, "version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "pid: {}", std::process::id());
    let _ = writeln!(out, "--- backtrace ---");
    if backtrace.trim().is_empty() {
        let _ = writeln!(out, "<backtrace unavailable>");
    } else {
        out.push_str(backtrace);
        if !backtrace.ends_with('\n') {
            out.push('\n');
        }
    }
    let _ = writeln!(out, "--- last 200 log lines ---");
    if tail_lines.is_empty() {
        let _ = writeln!(out, "<no log lines were available>");
    } else {
        for line in tail_lines {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Read all daily log files in chronological name order and return only the last `limit`
/// lines. Missing log files are not an error (the panic may happen before the first log line).
pub fn collect_recent_log_lines(log_dir: &Path, limit: usize) -> std::io::Result<Vec<String>> {
    let mut files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(log_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if path.is_file()
                && name.starts_with(&format!("{LOG_PREFIX}."))
                && name.ends_with(&format!(".{LOG_SUFFIX}"))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut lines = Vec::new();
    for path in files {
        let bytes = fs::read(&path)?;
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            lines.push(line.to_string());
        }
    }
    let start = lines.len().saturating_sub(limit);
    Ok(lines[start..].to_vec())
}

fn utc_stamp_parts() -> (String, u32) {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = duration.as_secs();
    let day_seconds = seconds % 86_400;
    let hour = day_seconds / 3_600;
    let minute = (day_seconds % 3_600) / 60;
    let second = day_seconds % 60;
    let date = utc_date_from_unix(seconds).replace('-', "");
    (
        format!("{date}-{hour:02}{minute:02}{second:02}"),
        duration.subsec_millis(),
    )
}

fn utc_timestamp_rfc3339() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = duration.as_secs();
    let day_seconds = seconds % 86_400;
    let hour = day_seconds / 3_600;
    let minute = (day_seconds % 3_600) / 60;
    let second = day_seconds % 60;
    format!(
        "{}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        utc_date_from_unix(seconds),
        duration.subsec_millis()
    )
}

/// Initialize a test/helper subscriber that writes to a caller-provided file. This avoids
/// mutating process-global environment variables in unit tests.
pub fn write_test_log_file(path: &Path, lines: &[&str]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    for line in lines {
        writeln!(file, "{line}")?;
    }
    file.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "demosight-logging-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn date_and_daily_filename_are_fixed_format() {
        assert_eq!(utc_date_from_unix(0), "1970-01-01");
        assert_eq!(utc_date_from_unix(946_684_800), "2000-01-01");
        assert_eq!(utc_date_from_unix(1_709_164_800), "2024-02-29");
        assert_eq!(
            daily_log_file_name("2026-12-19"),
            "demosight.2026-12-19.log"
        );
    }

    #[test]
    fn tail_keeps_last_200_lines_across_rollover_and_utf8() {
        let dir = temp_dir("tail");
        write_test_log_file(&dir.join("demosight.2026-12-18.log"), &["old-1", "old-2"]).unwrap();
        let lines: Vec<String> = (0..205).map(|index| format!("line-{index}-中文")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_test_log_file(&dir.join("demosight.2026-12-19.log"), &refs).unwrap();
        let tail = collect_recent_log_lines(&dir, MAX_TAIL_LINES).unwrap();
        assert_eq!(tail.len(), 200);
        assert_eq!(tail.first().unwrap(), "line-5-中文");
        assert_eq!(tail.last().unwrap(), "line-204-中文");
        assert!(
            collect_recent_log_lines(&dir.join("missing"), MAX_TAIL_LINES)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn crash_report_contains_all_required_sections() {
        let tail: Vec<String> = vec!["first log line".into(), "last log line".into()];
        let report = format_crash_report(
            "2026-12-19T01:02:03.004Z",
            "boom payload",
            "crates/example.rs:12:3",
            "main",
            "   0: std::panicking::begin_panic\n   1: demosight::main",
            &tail,
            4,
        );
        assert!(report.contains("timestamp_utc: 2026-12-19T01:02:03.004Z"));
        assert!(report.contains("payload: boom payload"));
        assert!(report.contains("location: crates/example.rs:12:3"));
        assert!(report.contains("--- backtrace ---"));
        assert!(report.contains("0: std::panicking::begin_panic"));
        assert!(report.contains("--- last 200 log lines ---"));
        assert!(report.contains("last log line"));
    }

    #[test]
    fn write_crash_report_creates_unique_file_with_log_tail() {
        let dir = temp_dir("crash");
        write_test_log_file(&dir.join("demosight.2026-12-19.log"), &["alpha", "beta"]).unwrap();
        let first = write_crash_report(&dir, "boom", "src/lib.rs:1:1", "main", "   0: frame")
            .expect("write crash");
        let second = write_crash_report(&dir, "boom2", "src/lib.rs:2:1", "main", "   0: frame2")
            .expect("write second crash");
        assert_ne!(first, second);
        let text = fs::read_to_string(&first).unwrap();
        assert!(text.contains("payload: boom"));
        assert!(text.contains("0: frame"));
        assert!(text.contains("alpha"));
        assert!(text.contains("beta"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn payload_conversion_is_safe_for_non_strings() {
        let value = 42u32;
        assert_eq!(panic_payload(&value), "<non-string panic payload>");
        assert_eq!(panic_payload(&"text"), "text");
        assert_eq!(panic_payload(&"owned".to_string()), "owned");
    }
}
