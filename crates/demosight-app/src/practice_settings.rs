//! B1-specific settings kept in a separate versioned document.
//!
//! The existing A2/A5 settings files are intentionally left untouched. Every load path
//! distinguishes clean, migrated, corrupt and future documents; corrupt/future files are
//! never overwritten.

use demosight_platform::hotkeys::{
    GlobalHotkeyAction, GlobalHotkeyMap, HotkeyBinding, HotkeyModifiers,
};
use demosight_platform::{atomic_write, practice_settings_path};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const B1_SETTINGS_VERSION: u32 = 1;
pub const B1_DEFAULT_CS2_FPS_LIMIT: u32 = 60;
pub const B1_ALTERNATE_CS2_FPS_LIMIT: u32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cs2FpsLimit {
    Thirty,
    #[default]
    Sixty,
}

impl Cs2FpsLimit {
    pub fn fps(self) -> u32 {
        match self {
            Self::Thirty => B1_ALTERNATE_CS2_FPS_LIMIT,
            Self::Sixty => B1_DEFAULT_CS2_FPS_LIMIT,
        }
    }

    pub fn from_fps(fps: u32) -> Self {
        if fps <= 30 { Self::Thirty } else { Self::Sixty }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Thirty => "30 FPS",
            Self::Sixty => "60 FPS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PositionBasis {
    #[default]
    Foot,
    Eye,
}

impl PositionBasis {
    pub fn label(self) -> &'static str {
        match self {
            Self::Foot => "脚底高度（暂定）",
            Self::Eye => "眼睛高度",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySort {
    #[default]
    DateDesc,
    DateAsc,
    Name,
    Map,
    DurationDesc,
    DurationAsc,
}

impl LibrarySort {
    pub const ALL: [Self; 6] = [
        Self::DateDesc,
        Self::DateAsc,
        Self::Name,
        Self::Map,
        Self::DurationDesc,
        Self::DurationAsc,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::DateDesc => "日期（新→旧）",
            Self::DateAsc => "日期（旧→新）",
            Self::Name => "文件名",
            Self::Map => "地图",
            Self::DurationDesc => "时长（长→短）",
            Self::DurationAsc => "时长（短→长）",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct B1Settings {
    pub schema_version: u32,
    pub global_hotkeys_enabled: bool,
    pub global_hotkeys: GlobalHotkeyMap,
    pub side_screen_monitor: Option<String>,
    pub side_screen_always_on_top: bool,
    pub cs2_foreground_fps_limit: Cs2FpsLimit,
    pub reduce_effects_when_cs2: bool,
    pub ab_loop_pause_one_second: bool,
    pub position_z_basis: PositionBasis,
    pub custom_demo_folders: Vec<String>,
    pub library_sort: LibrarySort,
}

impl Default for B1Settings {
    fn default() -> Self {
        Self {
            schema_version: B1_SETTINGS_VERSION,
            global_hotkeys_enabled: true,
            global_hotkeys: GlobalHotkeyMap::default(),
            side_screen_monitor: None,
            side_screen_always_on_top: true,
            cs2_foreground_fps_limit: Cs2FpsLimit::Sixty,
            reduce_effects_when_cs2: true,
            ab_loop_pause_one_second: false,
            position_z_basis: PositionBasis::Foot,
            custom_demo_folders: Vec::new(),
            library_sort: LibrarySort::DateDesc,
        }
    }
}

impl B1Settings {
    pub fn clamp_values(&mut self) {
        self.schema_version = B1_SETTINGS_VERSION;
        self.global_hotkeys.missing_defaults_are_filled();
        self.side_screen_monitor = self
            .side_screen_monitor
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.custom_demo_folders = normalize_custom_folders(&self.custom_demo_folders);
    }
}

/// Trim, drop empty entries and deduplicate paths case-insensitively while preserving order.
pub fn normalize_custom_folders(folders: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in folders {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct B1SettingsLoad {
    pub settings: B1Settings,
    pub migrated: bool,
    pub future_version: bool,
    pub unknown_fields: BTreeMap<String, serde_json::Value>,
    pub preserved_original: Option<String>,
    pub diagnostic: Option<String>,
}

impl B1SettingsLoad {
    pub fn to_json_vec(&self) -> Result<Vec<u8>, B1SettingsWriteError> {
        if self.future_version {
            let declared = self
                .preserved_original
                .as_deref()
                .and_then(declared_b1_version)
                .unwrap_or(self.settings.schema_version);
            return Err(B1SettingsWriteError::FutureVersion(declared));
        }
        let mut settings = self.settings.clone();
        settings.clamp_values();
        let value = serde_json::to_value(&settings).map_err(B1SettingsWriteError::Serialize)?;
        let mut object = match value {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        object.insert(
            "schema_version".to_string(),
            serde_json::Value::from(B1_SETTINGS_VERSION),
        );
        for (key, value) in &self.unknown_fields {
            if !object.contains_key(key) {
                object.insert(key.clone(), value.clone());
            }
        }
        serde_json::to_vec_pretty(&serde_json::Value::Object(object))
            .map_err(B1SettingsWriteError::Serialize)
    }
}

#[derive(Debug)]
pub enum B1SettingsWriteError {
    FutureVersion(u32),
    Serialize(serde_json::Error),
}

impl std::fmt::Display for B1SettingsWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FutureVersion(version) => {
                write!(f, "未来版本的 B1 设置不能被旧程序覆盖（版本 {version}）")
            }
            Self::Serialize(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for B1SettingsWriteError {}

fn declared_b1_version(text: &str) -> Option<u32> {
    let value: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    value
        .as_object()?
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
}

fn b1_corrupt_load(text: &str, location: &str, detail: impl Into<String>) -> B1SettingsLoad {
    B1SettingsLoad {
        settings: B1Settings::default(),
        migrated: false,
        future_version: false,
        unknown_fields: BTreeMap::new(),
        preserved_original: Some(text.to_string()),
        diagnostic: Some(format!(
            "B1 设置损坏，已使用默认值；原文件未被覆盖（{location}）：{}",
            detail.into()
        )),
    }
}

/// Single pure entry point for `b1-settings.json` text.
pub fn load_b1_settings_text(text: &str, source_path: Option<&Path>) -> B1SettingsLoad {
    let location = source_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<memory>".to_string());
    let trimmed = text.trim_start_matches('\u{feff}');
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(error) => return b1_corrupt_load(trimmed, &location, error.to_string()),
    };
    let Some(object) = value.as_object() else {
        return b1_corrupt_load(trimmed, &location, "顶层不是 JSON 对象");
    };
    let declared = object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let version = u32::try_from(declared).unwrap_or(u32::MAX);
    if version > B1_SETTINGS_VERSION {
        return B1SettingsLoad {
            settings: B1Settings::default(),
            migrated: false,
            future_version: true,
            unknown_fields: BTreeMap::new(),
            preserved_original: Some(trimmed.to_string()),
            diagnostic: Some(format!(
                "B1 设置来自更新版本的程序（schema_version={version}，当前支持 {B1_SETTINGS_VERSION}），已保留原文件并仅使用内存默认值"
            )),
        };
    }
    const KNOWN_KEYS: &[&str] = &[
        "schema_version",
        "global_hotkeys_enabled",
        "global_hotkeys",
        "side_screen_monitor",
        "side_screen_always_on_top",
        "cs2_foreground_fps_limit",
        "reduce_effects_when_cs2",
        "ab_loop_pause_one_second",
        "position_z_basis",
        "custom_demo_folders",
        "library_sort",
    ];
    let mut known = serde_json::Map::new();
    let mut unknown = BTreeMap::new();
    for (key, value) in object {
        if KNOWN_KEYS.contains(&key.as_str()) {
            known.insert(key.clone(), value.clone());
        } else {
            unknown.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in &known {
        if key == "schema_version" {
            continue;
        }
        let probe = serde_json::Value::Object([(key.clone(), value.clone())].into_iter().collect());
        if let Err(error) = serde_json::from_value::<B1Settings>(probe) {
            return b1_corrupt_load(trimmed, &location, format!("{key}: {error}"));
        }
    }
    match serde_json::from_value::<B1Settings>(serde_json::Value::Object(known)) {
        Ok(mut settings) => {
            settings.clamp_values();
            let migrated = version == 0;
            B1SettingsLoad {
                settings,
                migrated,
                future_version: false,
                unknown_fields: unknown,
                preserved_original: None,
                diagnostic: None,
            }
        }
        Err(error) => b1_corrupt_load(trimmed, &location, error.to_string()),
    }
}

pub fn load_b1_settings_document_from(path: &Path) -> B1SettingsLoad {
    match std::fs::read_to_string(path) {
        Ok(text) => load_b1_settings_text(&text, Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => B1SettingsLoad {
            settings: B1Settings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: None,
        },
        Err(error) => B1SettingsLoad {
            settings: B1Settings::default(),
            migrated: false,
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: Some(format!(
                "无法读取 B1 设置 {}：{error}；使用内存默认值且不覆盖原文件",
                path.display()
            )),
        },
    }
}

pub fn load_b1_settings_document() -> B1SettingsLoad {
    load_b1_settings_document_from(&b1_settings_path())
}

pub fn b1_settings_path() -> PathBuf {
    practice_settings_path()
}

pub fn save_b1_settings_to(path: &Path, settings: &B1Settings) -> Result<(), String> {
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
        if declared > u64::from(B1_SETTINGS_VERSION) {
            return Err(format!(
                "B1 设置来自更新版本（schema_version={declared}），没有覆盖原文件"
            ));
        }
    }
    let load = B1SettingsLoad {
        settings: settings.clone(),
        migrated: false,
        future_version: false,
        unknown_fields: BTreeMap::new(),
        preserved_original: None,
        diagnostic: None,
    };
    let bytes = load.to_json_vec().map_err(|error| error.to_string())?;
    atomic_write(path, &bytes).map_err(|error| error.to_string())
}

pub fn save_b1_settings(settings: &B1Settings) -> Result<(), String> {
    save_b1_settings_to(&b1_settings_path(), settings)
}

/// Convert an egui modifier state into the platform-independent B1 modifier model.
pub fn binding_from_egui(modifiers: egui::Modifiers, key: &str) -> HotkeyBinding {
    HotkeyBinding::new(
        HotkeyModifiers::new(
            modifiers.ctrl || modifiers.command,
            modifiers.alt,
            modifiers.shift,
        ),
        key,
    )
}

/// Helper for UI labels: returns the action bound to a binding in the current map.
pub fn conflict_label(
    map: &GlobalHotkeyMap,
    binding: &HotkeyBinding,
    ignore: Option<GlobalHotkeyAction>,
) -> Option<&'static str> {
    map.conflict_for(binding, ignore).map(|a| a.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_seven_global_hotkeys_and_sixty_fps() {
        let settings = B1Settings::default();
        assert_eq!(settings.cs2_foreground_fps_limit, Cs2FpsLimit::Sixty);
        assert_eq!(settings.cs2_foreground_fps_limit.fps(), 60);
        assert_eq!(settings.global_hotkeys.bindings.len(), 7);
        assert!(settings.global_hotkeys_enabled);
        assert!(settings.reduce_effects_when_cs2);
        assert_eq!(settings.position_z_basis, PositionBasis::Foot);
        assert_eq!(settings.library_sort, LibrarySort::DateDesc);
        assert_eq!(
            settings
                .global_hotkeys
                .binding(GlobalHotkeyAction::PlayPause)
                .unwrap()
                .display(),
            "Ctrl+Alt+Space"
        );
    }

    #[test]
    fn version_roundtrip_preserves_unknown_fields() {
        let text = r#"{"schema_version":1,"cs2_foreground_fps_limit":"thirty","reduce_effects_when_cs2":false,"future_ui":{"x":1}}"#;
        let load = load_b1_settings_text(text, None);
        assert!(!load.migrated);
        assert!(!load.future_version);
        assert!(load.diagnostic.is_none());
        assert_eq!(load.settings.cs2_foreground_fps_limit, Cs2FpsLimit::Thirty);
        assert!(!load.settings.reduce_effects_when_cs2);
        assert_eq!(load.unknown_fields.len(), 1);
        let saved = String::from_utf8(load.to_json_vec().unwrap()).unwrap();
        assert!(saved.contains("future_ui"));
        let again = load_b1_settings_text(&saved, None);
        assert_eq!(again.settings, load.settings);
        assert_eq!(again.unknown_fields.len(), 1);
    }

    #[test]
    fn fps_limit_is_normalized_to_thirty_or_sixty() {
        assert_eq!(Cs2FpsLimit::from_fps(30).fps(), 30);
        assert_eq!(Cs2FpsLimit::from_fps(60).fps(), 60);
        assert_eq!(Cs2FpsLimit::from_fps(15).fps(), 30);
        assert_eq!(Cs2FpsLimit::from_fps(144).fps(), 60);
        let thirty = load_b1_settings_text(
            r#"{"schema_version":1,"cs2_foreground_fps_limit":"thirty"}"#,
            None,
        );
        assert_eq!(thirty.settings.cs2_foreground_fps_limit.fps(), 30);
    }

    #[test]
    fn corrupt_and_future_files_are_preserved_and_not_overwritten() {
        let original = "{ definitely broken";
        let corrupt = load_b1_settings_text(original, None);
        assert!(corrupt.diagnostic.is_some());
        assert_eq!(corrupt.settings, B1Settings::default());
        assert_eq!(corrupt.preserved_original.as_deref(), Some(original));
        let future = load_b1_settings_text(r#"{"schema_version":99,"new_field":true}"#, None);
        assert!(future.future_version);
        assert!(future.diagnostic.is_some());
        assert!(future.to_json_vec().is_err());
        assert_eq!(
            future.preserved_original.as_deref(),
            Some(r#"{"schema_version":99,"new_field":true}"#)
        );
    }

    #[test]
    fn custom_folders_trim_deduplicate_and_drop_empty() {
        let folders = vec![
            "  C:\\Demos  ".into(),
            "".into(),
            "   ".into(),
            "c:/demos/".into(),
            "D:\\Other".into(),
        ];
        assert_eq!(
            normalize_custom_folders(&folders),
            vec!["C:\\Demos".to_string(), "D:\\Other".to_string()]
        );
        let mut settings = B1Settings {
            custom_demo_folders: folders,
            ..B1Settings::default()
        };
        settings.clamp_values();
        assert_eq!(settings.custom_demo_folders.len(), 2);
    }

    #[test]
    fn file_roundtrip_survives_drop_and_reload() {
        let dir = std::env::temp_dir().join(format!(
            "otto-b1-practice-settings-test-{}",
            std::process::id()
        ));
        let path = dir.join("b1-settings.json");
        let settings = B1Settings {
            cs2_foreground_fps_limit: Cs2FpsLimit::Thirty,
            ab_loop_pause_one_second: true,
            position_z_basis: PositionBasis::Eye,
            ..B1Settings::default()
        };
        save_b1_settings_to(&path, &settings).unwrap();
        let loaded = load_b1_settings_document_from(&path);
        assert_eq!(loaded.settings, settings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_b1_settings_never_overwrites_a_newer_version() {
        let dir = std::env::temp_dir().join(format!(
            "otto-b1-practice-settings-future-save-{}",
            std::process::id()
        ));
        let path = dir.join("b1-settings.json");
        let raw = r#"{"schema_version":99,"global_hotkeys_enabled":false,"new":true}"#;
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, raw).unwrap();
        let refused = save_b1_settings_to(&path, &B1Settings::default());
        assert!(refused.is_err(), "a newer file must not be overwritten");
        assert!(refused.unwrap_err().contains("更新版本"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        // A version larger than u32 must not wrap around to an old, loadable version.
        let raw = r#"{"schema_version":4294967296,"global_hotkeys_enabled":false}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(save_b1_settings_to(&path, &B1Settings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        let huge = load_b1_settings_text(raw, None);
        assert!(huge.future_version);
        assert!(huge.diagnostic.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
