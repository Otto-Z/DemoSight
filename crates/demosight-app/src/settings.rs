//! Versioned app settings kept separate from the legacy `AppSettings` schema.
//!
//! A2 originally stored `a2-settings.json` as an unversioned `version: 1` document.
//! A5 introduces the canonical `schema_version` and a single migration entry point so
//! missing, legacy, current, corrupt, future and unknown-field documents all have an
//! explicit, tested outcome.

use demosight_playback::ShortcutMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const A2_SETTINGS_VERSION: u32 = 2;
/// The pre-A5 layout used only `version: 1` and no `schema_version` field.
pub const LEGACY_A2_SETTINGS_VERSION: u32 = 1;
pub const MIN_FRAME_LIMIT_FPS: u32 = 15;
pub const MAX_FRAME_LIMIT_FPS: u32 = 1000;
pub const DEFAULT_CUSTOM_FRAME_LIMIT_FPS: u32 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameLimitSettings {
    /// Follow the current monitor refresh rate in the foreground.
    pub follow_display_refresh: bool,
    /// Optional user foreground cap. Ignored when follow_display_refresh is false and None.
    pub foreground_fps_limit: Option<u32>,
}

impl Default for FrameLimitSettings {
    fn default() -> Self {
        Self {
            follow_display_refresh: true,
            foreground_fps_limit: None,
        }
    }
}

impl FrameLimitSettings {
    pub fn effective_limit(&self) -> Option<u32> {
        if self.follow_display_refresh {
            None
        } else {
            Some(
                self.foreground_fps_limit
                    .unwrap_or(DEFAULT_CUSTOM_FRAME_LIMIT_FPS)
                    .clamp(MIN_FRAME_LIMIT_FPS, MAX_FRAME_LIMIT_FPS),
            )
        }
    }

    pub fn clamp_values(&mut self) {
        if let Some(limit) = self.foreground_fps_limit {
            self.foreground_fps_limit = Some(limit.clamp(MIN_FRAME_LIMIT_FPS, MAX_FRAME_LIMIT_FPS));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct A2Settings {
    /// Canonical schema version (A5+). Legacy files only had `version`.
    #[serde(default)]
    pub schema_version: u32,
    /// Legacy alias kept for backward-compatible JSON and A2 consumers.
    pub version: u32,
    pub shortcuts: ShortcutMap,
    pub frame_limit: FrameLimitSettings,
}

impl Default for A2Settings {
    fn default() -> Self {
        Self {
            schema_version: A2_SETTINGS_VERSION,
            version: A2_SETTINGS_VERSION,
            shortcuts: ShortcutMap::default(),
            frame_limit: FrameLimitSettings::default(),
        }
    }
}

impl A2Settings {
    pub fn clamp_values(&mut self) {
        self.frame_limit.clamp_values();
        self.shortcuts.missing_defaults_are_filled();
        self.schema_version = A2_SETTINGS_VERSION;
        self.version = A2_SETTINGS_VERSION;
    }
}

/// Outcome of loading a settings document. `future_version` documents are never written
/// back by this binary, and `preserved_original` keeps the raw text for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A2SettingsLoad {
    pub settings: A2Settings,
    pub migrated: bool,
    pub future_version: bool,
    pub unknown_fields: BTreeMap<String, serde_json::Value>,
    pub preserved_original: Option<String>,
    pub diagnostic: Option<String>,
}

impl A2SettingsLoad {
    /// Serialize with unknown fields preserved. Refuses to downgrade a future schema.
    pub fn to_json_vec(&self) -> Result<Vec<u8>, SettingsWriteError> {
        if self.future_version {
            let declared = self
                .preserved_original
                .as_deref()
                .and_then(declared_a2_version)
                .unwrap_or(self.settings.schema_version);
            return Err(SettingsWriteError::FutureVersion(declared));
        }
        let mut settings = self.settings.clone();
        settings.clamp_values();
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

fn declared_a2_version(text: &str) -> Option<u32> {
    let value: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let object = value.as_object()?;
    object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| object.get("version").and_then(serde_json::Value::as_u64))
        .and_then(|value| u32::try_from(value).ok())
}

fn a2_corrupt_load(text: &str, location: &str, detail: String) -> A2SettingsLoad {
    A2SettingsLoad {
        settings: A2Settings::default(),
        migrated: false,
        future_version: false,
        unknown_fields: BTreeMap::new(),
        preserved_original: Some(text.to_string()),
        diagnostic: Some(format!(
            "A2 设置损坏，已使用默认快捷键与帧率设置；原文件未被覆盖（{location}）：{detail}"
        )),
    }
}

/// Single pure migration entry point for `a2-settings.json` text.
pub fn load_a2_settings_text(text: &str, source_path: Option<&Path>) -> A2SettingsLoad {
    let location = source_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<memory>".to_string());
    let trimmed = text.trim_start_matches('\u{feff}');
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(error) => return a2_corrupt_load(trimmed, &location, error.to_string()),
    };
    let Some(object) = value.as_object() else {
        return a2_corrupt_load(trimmed, &location, "顶层不是 JSON 对象".to_string());
    };
    let declared = object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| object.get("version").and_then(serde_json::Value::as_u64));
    let version = declared
        .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
        .unwrap_or(LEGACY_A2_SETTINGS_VERSION);
    if version > A2_SETTINGS_VERSION {
        return A2SettingsLoad {
            settings: A2Settings::default(),
            migrated: false,
            future_version: true,
            unknown_fields: BTreeMap::new(),
            preserved_original: Some(trimmed.to_string()),
            diagnostic: Some(format!(
                "A2 设置来自更新版本的程序（schema_version={version}，当前支持 {A2_SETTINGS_VERSION}），已保留原文件并仅使用内存默认值"
            )),
        };
    }
    const KNOWN_KEYS: &[&str] = &["schema_version", "version", "shortcuts", "frame_limit"];
    let mut known = serde_json::Map::new();
    let mut unknown = BTreeMap::new();
    for (key, value) in object {
        if KNOWN_KEYS.contains(&key.as_str()) {
            known.insert(key.clone(), value.clone());
        } else {
            unknown.insert(key.clone(), value.clone());
        }
    }
    // Validate present known fields strictly (serde(default) masks wrong types otherwise).
    for (key, value) in &known {
        if key == "schema_version" || key == "version" {
            continue;
        }
        let probe = serde_json::Value::Object([(key.clone(), value.clone())].into_iter().collect());
        if let Err(error) = serde_json::from_value::<A2Settings>(probe) {
            return a2_corrupt_load(trimmed, &location, format!("{key}: {error}"));
        }
    }
    match serde_json::from_value::<A2Settings>(serde_json::Value::Object(known)) {
        Ok(mut settings) => {
            settings.clamp_values();
            let migrated = version < A2_SETTINGS_VERSION;
            A2SettingsLoad {
                settings,
                migrated,
                future_version: false,
                unknown_fields: unknown,
                preserved_original: None,
                diagnostic: None,
            }
        }
        Err(error) => a2_corrupt_load(trimmed, &location, error.to_string()),
    }
}

pub fn a2_settings_path() -> PathBuf {
    demosight_platform::app_data_dir().join("a2-settings.json")
}

/// Read A2 settings with migration/future/unknown metadata; never writes the file.
pub fn load_a2_settings_document_from(path: &Path) -> A2SettingsLoad {
    match std::fs::read_to_string(path) {
        Ok(text) => load_a2_settings_text(&text, Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => A2SettingsLoad {
            settings: A2Settings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: None,
        },
        Err(error) => A2SettingsLoad {
            settings: A2Settings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: Some(format!("读取 A2 设置失败，已使用默认值：{error}")),
        },
    }
}

pub fn load_a2_settings_document() -> A2SettingsLoad {
    load_a2_settings_document_from(&a2_settings_path())
}

pub fn load_a2_settings_from(path: &Path) -> (A2Settings, Option<String>) {
    let loaded = load_a2_settings_document_from(path);
    (loaded.settings, loaded.diagnostic)
}

pub fn load_a2_settings() -> (A2Settings, Option<String>) {
    load_a2_settings_from(&a2_settings_path())
}

/// Save A2 settings with the current schema version, atomic replacement and validation.
pub fn save_a2_settings_to(path: &Path, settings: &A2Settings) -> std::io::Result<()> {
    refuse_newer(path)?;
    let mut settings = settings.clone();
    settings.clamp_values();
    let bytes = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
    demosight_platform::atomic_write(path, &bytes)
}

/// Refuses to write over a file that a newer version of the program made. The declared
/// version is read the same way the loader reads it: `schema_version`, then `version`.
fn refuse_newer(path: &Path) -> std::io::Result<()> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let declared = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
        .ok()
        .and_then(|value| {
            let object = value.as_object()?;
            object
                .get("schema_version")
                .and_then(serde_json::Value::as_u64)
                .or_else(|| object.get("version").and_then(serde_json::Value::as_u64))
        })
        .unwrap_or(u64::from(LEGACY_A2_SETTINGS_VERSION));
    if declared > u64::from(A2_SETTINGS_VERSION) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("A2 设置来自更新版本（schema_version={declared}），没有覆盖原文件"),
        ));
    }
    Ok(())
}

pub fn save_a2_settings(settings: &A2Settings) -> std::io::Result<()> {
    save_a2_settings_to(&a2_settings_path(), settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_playback::{ShortcutAction, ShortcutBinding};

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "otto-a2-settings-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_follow_display_and_include_shortcut_defaults() {
        let s = A2Settings::default();
        assert!(s.frame_limit.follow_display_refresh);
        assert_eq!(s.frame_limit.effective_limit(), None);
        assert_eq!(
            s.shortcuts.binding(ShortcutAction::PlayPause).unwrap().key,
            "Space"
        );
        assert_eq!(s.schema_version, A2_SETTINGS_VERSION);
    }

    #[test]
    fn roundtrip_and_corrupt_fallback_are_diagnostic() {
        let path = temp_path("roundtrip");
        let mut s = A2Settings::default();
        s.frame_limit.follow_display_refresh = false;
        s.frame_limit.foreground_fps_limit = Some(144);
        s.shortcuts
            .rebind(ShortcutAction::FollowPlayer, ShortcutBinding::plain("G"));
        save_a2_settings_to(&path, &s).unwrap();
        let (loaded, diag) = load_a2_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, s);
        std::fs::write(&path, "{ broken").unwrap();
        let (fallback, diag) = load_a2_settings_from(&path);
        assert!(diag.is_some());
        assert_eq!(fallback, A2Settings::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn saving_a2_settings_never_overwrites_a_newer_version() {
        let path = temp_path("future-save");
        let raw = r#"{"schema_version":99,"version":99,"shortcuts":{"version":1,"bindings":{}}}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(save_a2_settings_to(&path, &A2Settings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        // Only the legacy version field saying 99 is also a newer file.
        let raw = r#"{"version":99}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(save_a2_settings_to(&path, &A2Settings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        // A version larger than u32 must not wrap around to an old, loadable version.
        let raw = r#"{"schema_version":4294967296}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(save_a2_settings_to(&path, &A2Settings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        let huge = load_a2_settings_text(raw, None);
        assert!(huge.future_version);
        assert!(huge.diagnostic.is_some());
        // An old unversioned file is upgraded by saving as before.
        std::fs::write(
            &path,
            r#"{"frame_limit":{"follow_display_refresh":false,"foreground_fps_limit":60}}"#,
        )
        .unwrap();
        save_a2_settings_to(&path, &A2Settings::default()).unwrap();
        let (loaded, diag) = load_a2_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, A2Settings::default());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn custom_limit_is_clamped_to_safe_range() {
        let mut f = FrameLimitSettings {
            follow_display_refresh: false,
            foreground_fps_limit: Some(10000),
        };
        f.clamp_values();
        assert_eq!(f.effective_limit(), Some(1000));
        f.foreground_fps_limit = Some(1);
        f.clamp_values();
        assert_eq!(f.effective_limit(), Some(15));
    }

    #[test]
    fn legacy_v1_and_unversioned_settings_migrate_and_keep_unknown_fields() {
        let legacy = load_a2_settings_text(
            r#"{"version":1,"frame_limit":{"follow_display_refresh":false,"foreground_fps_limit":120},"old_ui":"keep"}"#,
            None,
        );
        assert!(legacy.migrated);
        assert!(!legacy.future_version);
        assert!(legacy.diagnostic.is_none());
        assert_eq!(legacy.settings.schema_version, A2_SETTINGS_VERSION);
        assert_eq!(legacy.settings.version, A2_SETTINGS_VERSION);
        assert_eq!(legacy.settings.frame_limit.effective_limit(), Some(120));
        let json = String::from_utf8(legacy.to_json_vec().unwrap()).unwrap();
        assert!(json.contains("\"schema_version\": 2"));
        assert!(json.contains("\"old_ui\": \"keep\""));

        let unversioned =
            load_a2_settings_text(r#"{"shortcuts":{"version":1,"bindings":{}}}"#, None);
        assert!(unversioned.migrated);
        assert!(unversioned.diagnostic.is_none());
        assert_eq!(unversioned.settings.schema_version, A2_SETTINGS_VERSION);
    }

    #[test]
    fn current_unknown_fields_roundtrip_and_future_version_never_written() {
        let current = load_a2_settings_text(
            r#"{"schema_version":2,"version":2,"third_party":{"note":"保留"}}"#,
            None,
        );
        assert!(!current.migrated);
        assert!(!current.future_version);
        assert!(current.diagnostic.is_none());
        let json = String::from_utf8(current.to_json_vec().unwrap()).unwrap();
        assert!(json.contains("\"third_party\""));
        assert!(json.contains("保留"));
        let again = load_a2_settings_text(&json, None);
        assert_eq!(again.unknown_fields.len(), 1);

        let original = r#"{"schema_version":9,"future_field":true}"#;
        let future = load_a2_settings_text(original, None);
        assert!(future.future_version);
        assert_eq!(future.preserved_original.as_deref(), Some(original));
        assert!(future.diagnostic.as_deref().unwrap().contains("更新版本"));
        let error = future
            .to_json_vec()
            .expect_err("future must not be written");
        assert!(matches!(error, SettingsWriteError::FutureVersion(9)));
    }

    #[test]
    fn corrupt_and_wrong_type_settings_fall_back_without_overwriting() {
        let original = r#"{"schema_version":2,"frame_limit":{"foreground_fps_limit":"fast"}}"#;
        let wrong = load_a2_settings_text(original, None);
        assert!(wrong.diagnostic.is_some());
        assert_eq!(wrong.settings, A2Settings::default());
        assert_eq!(wrong.preserved_original.as_deref(), Some(original));
    }
}
