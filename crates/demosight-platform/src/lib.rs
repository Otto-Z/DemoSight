//! Windows-facing platform utilities: user data directory, versioned settings,
//! process-aware low-interference helpers and read-only Steam discovery.

use demosight_domain::Diagnostic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub mod dialogs;
pub mod hotkeys;
pub mod steam;
pub mod window;
pub use hotkeys::{
    GLOBAL_HOTKEY_VERSION, GlobalHotkeyAction, GlobalHotkeyMap, GlobalHotkeyService,
    GlobalRebindResult, HotkeyBinding, HotkeyModifiers, HotkeyRegistrationError, copy_text,
};
pub use steam::{
    CS2_APP_ID, Cs2Installation, InjectedSteamLocator, SteamEnvironment, SteamLibrary,
    SteamLocateError, SteamLocator, WindowsSteamEnvironment, WindowsSteamLocator,
    installation_from_root, locate_cs2, locate_cs2_with,
};

pub use window::{
    MonitorInfo, WINDOW_LAYOUT_VERSION, WindowLayouts, WindowLayoutsLoad, WindowMode,
    WindowPlacement, choose_secondary_monitor, fit_placement_to_monitor, foreground_window_title,
    is_cs2_window_title, load_window_layouts_from, load_window_layouts_text,
    save_window_layouts_to,
};

pub const APP_DIR_NAME: &str = "DemoSight";
/// Legacy app data folder name from before the rename to DemoSight.
pub const LEGACY_APP_DIR_NAME: &str = "OttoDemoCs2";
/// Current on-disk settings schema. Version 1 is the original unversioned/legacy layout;
/// version 2 is the A5 explicit-version layout. `schema_version` is the canonical field.
pub const SETTINGS_VERSION: u32 = 2;
/// The pre-A5 settings schema written without an explicit `schema_version`.
pub const LEGACY_SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Canonical schema version. Older files used `version` (or no version at all).
    #[serde(skip_serializing_if = "is_zero")]
    #[serde(default)]
    pub schema_version: u32,
    /// Legacy alias kept for A2 settings and older tooling. Serialized as the same value.
    pub version: u32,
    pub cs2_install_path: Option<String>,
    pub recent_demos: Vec<String>,
    pub memory_budget_mib: u64,
    pub worker_threads: Option<usize>,
    pub low_interference: bool,
    pub paused_when_minimized: bool,
    pub unfocused_fps: u32,
    pub render_quality: RenderQuality,
    pub audio_enabled: bool,
    pub audio_volume: f32,
    pub show_diagnostics: bool,
    pub language: String,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderQuality {
    Low,
    Medium,
    High,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_VERSION,
            version: SETTINGS_VERSION,
            cs2_install_path: None,
            recent_demos: Vec::new(),
            memory_budget_mib: 1536,
            worker_threads: None,
            low_interference: true,
            paused_when_minimized: true,
            unfocused_fps: 15,
            render_quality: RenderQuality::High,
            audio_enabled: false,
            audio_volume: 0.6,
            show_diagnostics: true,
            language: "zh-CN".to_string(),
        }
    }
}

impl AppSettings {
    pub fn effective_worker_threads(&self) -> usize {
        self.worker_threads
            .unwrap_or_else(default_worker_threads)
            .clamp(1, 8)
    }

    pub fn add_recent(&mut self, path: &Path) {
        let s = path.to_string_lossy().to_string();
        self.recent_demos.retain(|p| p != &s);
        self.recent_demos.insert(0, s);
        self.recent_demos.truncate(12);
    }

    pub fn clamp_values(&mut self) {
        self.memory_budget_mib = self.memory_budget_mib.clamp(256, 16 * 1024);
        self.unfocused_fps = self.unfocused_fps.clamp(5, 60);
        self.audio_volume = self.audio_volume.clamp(0.0, 1.0);
        self.worker_threads = Some(self.effective_worker_threads());
    }
}

/// Outcome of loading a settings document. All branches are explicit so callers can
/// distinguish a clean load, a migrated legacy file, a corrupt file and a future file.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsLoad {
    pub settings: AppSettings,
    /// True when the input was a legacy (v1 / unversioned) file that was upgraded in memory.
    pub migrated: bool,
    /// True when the input declared a schema newer than this binary understands.
    pub future_version: bool,
    /// Fields this binary does not know about, preserved for lossless round-trips.
    pub unknown_fields: BTreeMap<String, serde_json::Value>,
    /// Redacted original text for diagnostics (only populated for future/corrupt files).
    pub preserved_original: Option<String>,
    pub diagnostic: Option<Diagnostic>,
}

impl SettingsLoad {
    /// Serialize the loaded settings, preserving unknown fields. Refuses to write a future
    /// schema over the original file so newer data is never silently downgraded.
    pub fn to_json_vec(&self) -> Result<Vec<u8>, SettingsWriteError> {
        if self.future_version {
            let declared = self
                .preserved_original
                .as_deref()
                .and_then(declared_schema_version)
                .unwrap_or(self.settings.schema_version);
            return Err(SettingsWriteError::FutureVersion(declared));
        }
        let mut settings = self.settings.clone();
        settings.clamp_values();
        settings.schema_version = SETTINGS_VERSION;
        settings.version = SETTINGS_VERSION;
        let mut object = serde_json::to_value(&settings).map_err(SettingsWriteError::Serialize)?;
        let serde_json::Value::Object(ref mut map) = object else {
            return Err(SettingsWriteError::Serialize(serde_json::Error::io(
                std::io::Error::other("settings not object"),
            )));
        };
        for (key, value) in &self.unknown_fields {
            if !map.contains_key(key) {
                map.insert(key.clone(), value.clone());
            }
        }
        serde_json::to_vec_pretty(&object).map_err(SettingsWriteError::Serialize)
    }
}

#[derive(Debug)]
pub enum SettingsWriteError {
    FutureVersion(u32),
    Serialize(serde_json::Error),
}

impl std::fmt::Display for SettingsWriteError {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FutureVersion(version) => {
                write!(fmt, "未来版本的设置文件不能被旧程序覆盖（版本 {version}）")
            }
            Self::Serialize(error) => write!(fmt, "{error}"),
        }
    }
}

impl std::error::Error for SettingsWriteError {}

/// The explicit v1 -> v2 migration chain. A legacy file may omit all fields; missing
/// fields are filled from defaults. Unknown fields are separated before migration.
fn migrate_settings_object(
    mut object: serde_json::Map<String, serde_json::Value>,
    source_version: u32,
) -> Result<(AppSettings, u32, BTreeMap<String, serde_json::Value>), serde_json::Error> {
    const KNOWN_KEYS: &[&str] = &[
        "schema_version",
        "version",
        "cs2_install_path",
        "recent_demos",
        "memory_budget_mib",
        "worker_threads",
        "low_interference",
        "paused_when_minimized",
        "unfocused_fps",
        "render_quality",
        "audio_enabled",
        "audio_volume",
        "show_diagnostics",
        "language",
    ];
    let mut unknown = BTreeMap::new();
    for (key, value) in std::mem::take(&mut object) {
        if KNOWN_KEYS.contains(&key.as_str()) {
            object.insert(key, value);
        } else {
            unknown.insert(key, value);
        }
    }
    // A missing version (or the old `version` key) is the legacy v1 schema.
    // Migration is explicit: v1 -> v2 only normalizes the version markers and fills
    // missing fields with defaults. Current v2 also validates field types strictly.
    let target = match source_version {
        0 | LEGACY_SETTINGS_VERSION => SETTINGS_VERSION,
        SETTINGS_VERSION => SETTINGS_VERSION,
        other => {
            return Err(serde_json::Error::io(std::io::Error::other(format!(
                "unsupported settings version {other}"
            ))));
        }
    };
    // `serde(default)` on AppSettings would mask wrong-typed known fields if we deserialized
    // directly. Validate each known field that is present before applying defaults.
    for (key, value) in &object {
        if *key == "schema_version" || *key == "version" {
            continue;
        }
        let probe = serde_json::Value::Object([(key.clone(), value.clone())].into_iter().collect());
        let _ = serde_json::from_value::<AppSettings>(probe).map_err(|error| {
            serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{key}: {error}"),
            ))
        })?;
    }
    let mut settings = serde_json::from_value::<AppSettings>(serde_json::Value::Object(object))?;
    settings.schema_version = target;
    settings.version = target;
    settings.clamp_values();
    Ok((settings, target, unknown))
}

/// Read only the declared version from a raw JSON document without trusting any fields.
fn declared_schema_version(text: &str) -> Option<u32> {
    let value: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let object = value.as_object()?;
    object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| object.get("version").and_then(serde_json::Value::as_u64))
        // A version beyond u32 is still newer than any version this binary supports; never
        // turn it into None and let the save overwrite it.
        .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
}

/// Parse settings text without touching the filesystem. This is the single migration entry
/// point: missing/legacy versions are upgraded explicitly, current versions are validated,
/// unknown fields are retained, corrupt JSON yields safe defaults and future versions are
/// preserved without downgrade.
pub fn load_settings_text(text: &str, source_path: Option<&Path>) -> SettingsLoad {
    let location = source_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<memory>".to_string());
    let trimmed = text.trim_start_matches('\u{feff}');
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(error) => {
            return SettingsLoad {
                settings: AppSettings::default(),
                migrated: false,
                future_version: false,
                unknown_fields: BTreeMap::new(),
                preserved_original: Some(trimmed.to_string()),
                diagnostic: Some(Diagnostic::warning(
                    "settings",
                    "SETTINGS_CORRUPT",
                    "设置文件损坏，已使用安全默认值；原文件未被覆盖",
                    format!("{location}: {error}"),
                )),
            };
        }
    };
    let Some(object) = value.as_object() else {
        return SettingsLoad {
            settings: AppSettings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: Some(trimmed.to_string()),
            diagnostic: Some(Diagnostic::warning(
                "settings",
                "SETTINGS_CORRUPT",
                "设置文件损坏（顶层不是 JSON 对象），已使用安全默认值；原文件未被覆盖",
                location,
            )),
        };
    };
    // Version discovery: canonical `schema_version` first, then legacy `version`, then
    // missing => legacy v1. A declared version wins over defaults even if it is unknown.
    let declared_version = object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| object.get("version").and_then(serde_json::Value::as_u64));
    let version = declared_version
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX))
        .unwrap_or(LEGACY_SETTINGS_VERSION);
    if version > SETTINGS_VERSION {
        // Future schema: never deserialize into the older struct and never overwrite.
        // Keep the raw document in `preserved_original` for diagnostics and preserve the
        // parsed value as much as possible for callers that only display.
        return SettingsLoad {
            settings: AppSettings::default(),
            migrated: false,
            future_version: true,
            unknown_fields: BTreeMap::new(),
            preserved_original: Some(trimmed.to_string()),
            diagnostic: Some(Diagnostic::warning(
                "settings",
                "SETTINGS_FUTURE_VERSION",
                "设置文件来自更新版本的程序，已保留原文件并仅使用内存默认值",
                format!("{location}: schema_version={version}，当前支持 {SETTINGS_VERSION}"),
            )),
        };
    }
    match migrate_settings_object(object.clone(), version) {
        Ok((settings, _target, unknown_fields)) => {
            let migrated = version < SETTINGS_VERSION;
            SettingsLoad {
                settings,
                migrated,
                future_version: false,
                unknown_fields,
                preserved_original: None,
                diagnostic: None,
            }
        }
        Err(error) => SettingsLoad {
            settings: AppSettings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: Some(trimmed.to_string()),
            diagnostic: Some(Diagnostic::warning(
                "settings",
                "SETTINGS_CORRUPT",
                "设置字段类型不合法，已使用安全默认值；原文件未被覆盖",
                format!("{location}: {error}"),
            )),
        },
    }
}

pub fn logical_cpu_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

/// Default worker pool: min(4, max(1, logical_cores / 4)).
pub fn default_worker_threads() -> usize {
    (logical_cpu_count() / 4).clamp(1, 4)
}

static APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keep the program's files in `dir` for as long as this process runs. For tests: a whole player
/// saves its settings, and those must not land in the folder of whoever runs the tests. Only the
/// first call counts.
pub fn use_app_data_dir(dir: PathBuf) {
    let _ = APP_DATA_DIR.set(dir);
}

pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = APP_DATA_DIR.get() {
        return dir.clone();
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join(APP_DIR_NAME);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local/share").join(APP_DIR_NAME);
    }
    std::env::temp_dir().join(APP_DIR_NAME)
}

pub fn cache_dir() -> PathBuf {
    app_data_dir().join("cache")
}

pub fn logs_dir() -> PathBuf {
    app_data_dir().join("logs")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn practice_settings_path() -> PathBuf {
    app_data_dir().join("b1-settings.json")
}

pub fn window_layouts_path() -> PathBuf {
    app_data_dir().join("window-layout.json")
}

pub fn notes_dir() -> PathBuf {
    app_data_dir().join("notes")
}

pub fn library_cache_path() -> PathBuf {
    app_data_dir().join("demo-library-cache.json")
}

pub fn ensure_app_dirs() -> std::io::Result<()> {
    fs::create_dir_all(app_data_dir())?;
    fs::create_dir_all(cache_dir())?;
    fs::create_dir_all(logs_dir())?;
    Ok(())
}

/// One-time copy-only migration from `%LOCALAPPDATA%\OttoDemoCs2` to `%LOCALAPPDATA%\DemoSight`.
/// Only copies user settings, notes, and match history; never touches caches/logs or deletes the
/// legacy folder, and skips if `DemoSight` already exists.
pub fn migrate_legacy_user_data_if_needed() -> std::io::Result<bool> {
    if APP_DATA_DIR.get().is_some() {
        return Ok(false);
    }
    let Some(base_dir) = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    else {
        return Ok(false);
    };
    migrate_legacy_user_data_in(&base_dir)
}

pub fn migrate_legacy_user_data_in(base_dir: &Path) -> std::io::Result<bool> {
    let legacy = base_dir.join(LEGACY_APP_DIR_NAME);
    let target = base_dir.join(APP_DIR_NAME);
    if !legacy.is_dir() || target.exists() {
        return Ok(false);
    }
    fs::create_dir_all(&target)?;
    for entry in fs::read_dir(&legacy)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if path.is_file()
            && path.extension().and_then(|ext| ext.to_str()) == Some("json")
            && name != "demo-library-cache.json"
        {
            fs::copy(&path, target.join(&file_name))?;
        }
    }
    for subdir in ["notes", "history"] {
        let src = legacy.join(subdir);
        if src.is_dir() {
            copy_dir_recursive(&src, &target.join(subdir))?;
        }
    }
    Ok(true)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if from.is_file() {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Write bytes atomically: temp file then replace. Avoids half-written config/cache manifests.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT_TEMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let seq = NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("file");
    let tmp = path.with_extension(format!("{ext}.{}.{}.tmp", std::process::id(), seq));
    let result = (|| {
        let mut file = fs::File::create(&tmp)?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Load settings together with migration/unknown-field/future-version metadata.
/// This read path never writes the file; callers that want to persist an explicit
/// migration can serialize `SettingsLoad::to_json_vec()` after reviewing the flags.
pub fn load_settings_document_from(path: &Path) -> SettingsLoad {
    match fs::read_to_string(path) {
        Ok(text) => load_settings_text(&text, Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => SettingsLoad {
            settings: AppSettings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: None,
        },
        Err(error) => SettingsLoad {
            settings: AppSettings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: Some(Diagnostic::warning(
                "settings",
                "SETTINGS_READ_FAILED",
                "读取设置文件失败，已使用安全默认值",
                format!("{}: {error}", path.display()),
            )),
        },
    }
}

pub fn load_settings_document() -> SettingsLoad {
    load_settings_document_from(&settings_path())
}

/// Load settings from disk. Missing files are clean defaults. Corrupt, future and legacy
/// files are diagnosed and never rewritten by this read path.
pub fn load_settings_from(path: &Path) -> (AppSettings, Option<Diagnostic>) {
    let loaded = load_settings_document_from(path);
    (loaded.settings, loaded.diagnostic)
}

pub fn load_settings() -> (AppSettings, Option<Diagnostic>) {
    load_settings_from(&settings_path())
}

/// Save settings in the current schema, preserving `schema_version` and the legacy `version`.
pub fn save_settings_to(path: &Path, settings: &AppSettings) -> std::io::Result<()> {
    // Never overwrite a file that declares a newer schema than this program knows.
    if let Ok(text) = std::fs::read_to_string(path)
        && let Some(declared) = declared_schema_version(&text)
        && declared > SETTINGS_VERSION
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("设置来自更新版本（schema_version={declared}），没有覆盖原文件"),
        ));
    }
    let mut s = settings.clone();
    s.clamp_values();
    s.schema_version = SETTINGS_VERSION;
    s.version = SETTINGS_VERSION;
    let text = serde_json::to_vec_pretty(&s).map_err(std::io::Error::other)?;
    atomic_write(path, &text)
}

pub fn save_settings(settings: &AppSettings) -> std::io::Result<()> {
    save_settings_to(&settings_path(), settings)
}

/// Best-effort check whether cs2.exe is running. Uses only the ordinary process list;
/// never opens, attaches to, or inspects the process.
pub fn is_cs2_running() -> bool {
    #[cfg(target_os = "windows")]
    {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq cs2.exe", "/NH"])
            .output();
        if let Some(encoded) = output.ok().map(|o| o.stdout) {
            // `tasklist` output is localized. An empty result contains no `cs2.exe`.
            let text = String::from_utf8_lossy(&encoded).to_lowercase();
            return text.contains("cs2.exe");
        }
        false
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "demosight-platform-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_respect_budget_and_threads() {
        let s = AppSettings::default();
        assert_eq!(s.memory_budget_mib, 1536);
        assert!(s.effective_worker_threads() >= 1 && s.effective_worker_threads() <= 4);
        assert!(s.low_interference);
        assert!(s.paused_when_minimized);
        assert_eq!(s.unfocused_fps, 15);
    }

    #[test]
    fn corrupt_settings_fall_back_with_diagnostic() {
        let p = temp_file("corrupt");
        fs::write(&p, "{ not json").unwrap();
        let (s, diag) = load_settings_from(&p);
        assert_eq!(s, AppSettings::default());
        assert!(diag.is_some());
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn settings_roundtrip_and_recent_dedup() {
        let p = temp_file("roundtrip");
        let mut s = AppSettings::default();
        s.add_recent(Path::new("C:/a.dem"));
        s.add_recent(Path::new("C:/b.dem"));
        s.add_recent(Path::new("C:/a.dem"));
        assert_eq!(s.recent_demos, vec!["C:/a.dem", "C:/b.dem"]);
        s.memory_budget_mib = 10;
        save_settings_to(&p, &s).unwrap();
        let (loaded, diag) = load_settings_from(&p);
        assert!(diag.is_none());
        assert_eq!(loaded.memory_budget_mib, 256);
        assert_eq!(loaded.recent_demos, s.recent_demos);
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn atomic_write_replaces_existing() {
        let p = temp_file("atomic");
        atomic_write(&p, b"one").unwrap();
        atomic_write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn saving_app_settings_never_overwrites_a_newer_schema() {
        let p = temp_file("future-save");
        let raw = r#"{"schema_version":99,"unfocused_fps":30}"#;
        fs::write(&p, raw).unwrap();
        assert!(save_settings_to(&p, &AppSettings::default()).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), raw);
        // A legacy file that declares only `version` 99 is newer too.
        let raw = r#"{"version":99}"#;
        fs::write(&p, raw).unwrap();
        assert!(save_settings_to(&p, &AppSettings::default()).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), raw);
        // A version too large for u32 is still newer and must not wrap to "no version".
        for raw in [
            r#"{"schema_version":4294967296,"unfocused_fps":30}"#,
            r#"{"version":4294967296,"unfocused_fps":30}"#,
        ] {
            fs::write(&p, raw).unwrap();
            assert!(save_settings_to(&p, &AppSettings::default()).is_err());
            assert_eq!(fs::read_to_string(&p).unwrap(), raw);
        }
        // A missing or old file is saved normally.
        fs::remove_file(&p).unwrap();
        save_settings_to(&p, &AppSettings::default()).unwrap();
        let (loaded, diag) = load_settings_from(&p);
        assert!(diag.is_none());
        // Saving fills in the clamped values, so the round trip equals saving the loaded
        // settings again; the schema is the current one.
        assert_eq!(loaded.schema_version, SETTINGS_VERSION);
        let saved = fs::read_to_string(&p).unwrap();
        save_settings_to(&p, &loaded).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), saved);
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn missing_or_unversioned_legacy_settings_migrate_to_current_schema() {
        let load = load_settings_text(
            r#"{"recent_demos":["a.dem"],"extra_from_old":"keep-me"}"#,
            None,
        );
        assert!(load.migrated);
        assert!(!load.future_version);
        assert_eq!(load.settings.schema_version, SETTINGS_VERSION);
        assert_eq!(load.settings.version, SETTINGS_VERSION);
        assert_eq!(load.settings.recent_demos, vec!["a.dem"]);
        assert!(load.diagnostic.is_none());
        let json = String::from_utf8(load.to_json_vec().unwrap()).unwrap();
        assert!(json.contains("\"schema_version\": 2"));
        assert!(json.contains("\"extra_from_old\": \"keep-me\""));

        let v1 = load_settings_text(r#"{"version":1,"memory_budget_mib":512}"#, None);
        assert!(v1.migrated);
        assert_eq!(v1.settings.memory_budget_mib, 512);
        assert_eq!(v1.settings.schema_version, SETTINGS_VERSION);
    }

    #[test]
    fn current_settings_validate_and_preserve_unknown_fields_roundtrip() {
        let load = load_settings_text(
            r#"{"schema_version":2,"version":2,"unfocused_fps":999,"future_ui":{"theme":"dark"}}"#,
            None,
        );
        assert!(!load.migrated);
        assert!(!load.future_version);
        assert!(load.diagnostic.is_none());
        assert_eq!(load.settings.unfocused_fps, 60, "values are clamped safely");
        let json = String::from_utf8(load.to_json_vec().unwrap()).unwrap();
        assert!(json.contains("\"future_ui\""));
        assert!(json.contains("\"theme\": \"dark\""));
        let again = load_settings_text(&json, None);
        assert!(again.diagnostic.is_none());
        assert_eq!(again.settings.schema_version, SETTINGS_VERSION);
        assert_eq!(again.unknown_fields.len(), 1);
    }

    #[test]
    fn future_version_is_rejected_for_writes_and_original_is_preserved() {
        let original = r#"{"schema_version":99,"brand_new":true}"#;
        let load = load_settings_text(original, None);
        assert!(load.future_version);
        assert_eq!(load.preserved_original.as_deref(), Some(original));
        assert!(load.diagnostic.is_some());
        let message = load.diagnostic.as_ref().unwrap().title.clone();
        assert!(message.contains("更新版本"));
        let error = load
            .to_json_vec()
            .expect_err("future settings must not be overwritten");
        assert!(matches!(error, SettingsWriteError::FutureVersion(99)));
    }

    #[test]
    fn corrupt_or_wrong_type_settings_fall_back_without_overwriting_file() {
        let p = temp_file("corrupt-preserve");
        let original = "{ broken";
        fs::write(&p, original).unwrap();
        let (settings, diag) = load_settings_from(&p);
        assert_eq!(settings, AppSettings::default());
        assert!(diag.is_some());
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            original,
            "load never rewrites corrupt input"
        );

        let wrong = load_settings_text(r#"{"schema_version":2,"memory_budget_mib":"lots"}"#, None);
        assert!(wrong.diagnostic.is_some());
        assert_eq!(wrong.settings, AppSettings::default());
        assert!(wrong.preserved_original.is_some());
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn legacy_migration_copies_user_data_without_caches_or_deleting_legacy() {
        let base =
            std::env::temp_dir().join(format!("demosight-platform-migrate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let legacy = base.join(LEGACY_APP_DIR_NAME);
        fs::create_dir_all(legacy.join("notes")).unwrap();
        fs::create_dir_all(legacy.join("history").join("nested")).unwrap();
        fs::create_dir_all(legacy.join("cache")).unwrap();
        fs::create_dir_all(legacy.join("demos")).unwrap();
        fs::create_dir_all(legacy.join("logs")).unwrap();
        fs::write(legacy.join("settings.json"), r#"{"schema_version":2}"#).unwrap();
        fs::write(legacy.join("demo-library-cache.json"), "{}").unwrap();
        fs::write(legacy.join("notes").join("n1.json"), "{}").unwrap();
        fs::write(legacy.join("history").join("nested").join("h1.json"), "{}").unwrap();
        fs::write(legacy.join("cache").join("big.bin"), "x").unwrap();
        fs::write(legacy.join("demos").join("d.ottocache"), "x").unwrap();
        fs::write(legacy.join("logs").join("otto.log"), "x").unwrap();

        assert!(migrate_legacy_user_data_in(&base).unwrap());
        let target = base.join(APP_DIR_NAME);
        assert!(target.join("settings.json").is_file());
        assert!(target.join("notes").join("n1.json").is_file());
        assert!(
            target
                .join("history")
                .join("nested")
                .join("h1.json")
                .is_file()
        );
        assert!(!target.join("demo-library-cache.json").exists());
        assert!(!target.join("cache").exists());
        assert!(!target.join("demos").exists());
        assert!(!target.join("logs").exists());
        assert!(legacy.join("settings.json").is_file());
        // Running again when DemoSight already exists is a no-op.
        assert!(!migrate_legacy_user_data_in(&base).unwrap());
        let _ = fs::remove_dir_all(&base);
    }
}
