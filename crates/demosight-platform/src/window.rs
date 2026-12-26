//! Window mode, placement persistence, monitor selection and read-only foreground title lookup.
//!
//! All data logic is pure and testable. Win32 is only used to read the foreground window title;
//! no process handle is opened and no CS2 directory is touched.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const WINDOW_LAYOUT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Normal,
    SideScreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Default for WindowPlacement {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 1480,
            height: 900,
        }
    }
}

impl WindowPlacement {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_valid(self) -> bool {
        self.width > 0 && self.height > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowLayouts {
    pub schema_version: u32,
    pub active_mode: WindowMode,
    pub normal: Option<WindowPlacement>,
    pub side_screen: Option<WindowPlacement>,
    pub side_screen_monitor: Option<String>,
}

impl Default for WindowLayouts {
    fn default() -> Self {
        Self {
            schema_version: WINDOW_LAYOUT_VERSION,
            active_mode: WindowMode::Normal,
            normal: None,
            side_screen: None,
            side_screen_monitor: None,
        }
    }
}

impl WindowLayouts {
    pub fn clamp_values(&mut self) {
        self.schema_version = WINDOW_LAYOUT_VERSION;
        if self.normal.is_some_and(|p| !p.is_valid()) {
            self.normal = None;
        }
        if self.side_screen.is_some_and(|p| !p.is_valid()) {
            self.side_screen = None;
        }
        self.side_screen_monitor = self
            .side_screen_monitor
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }

    /// Remember the ordinary window placement without touching the side-screen slot.
    pub fn remember_normal(&mut self, placement: WindowPlacement) {
        if placement.is_valid() {
            self.normal = Some(placement);
        }
    }

    /// Remember the side-screen placement together with its monitor key.
    pub fn remember_side_screen(
        &mut self,
        placement: WindowPlacement,
        monitor_key: Option<String>,
    ) {
        if placement.is_valid() {
            self.side_screen = Some(placement);
        }
        self.side_screen_monitor = monitor_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowLayoutsLoad {
    pub layouts: WindowLayouts,
    pub future_version: bool,
    pub unknown_fields: BTreeMap<String, serde_json::Value>,
    pub preserved_original: Option<String>,
    pub diagnostic: Option<String>,
}

impl WindowLayoutsLoad {
    pub fn to_json_vec(&self) -> Result<Vec<u8>, WindowLayoutsWriteError> {
        if self.future_version {
            let declared = self
                .preserved_original
                .as_deref()
                .and_then(declared_window_version)
                .unwrap_or(self.layouts.schema_version);
            return Err(WindowLayoutsWriteError::FutureVersion(declared));
        }
        let mut layouts = self.layouts.clone();
        layouts.clamp_values();
        let mut object = serde_json::Map::new();
        object.insert(
            "schema_version".to_string(),
            serde_json::Value::from(WINDOW_LAYOUT_VERSION),
        );
        let value = serde_json::to_value(&layouts).map_err(WindowLayoutsWriteError::Serialize)?;
        if let serde_json::Value::Object(map) = value {
            for (key, value) in map {
                if key != "schema_version" {
                    object.insert(key, value);
                }
            }
        }
        for (key, value) in &self.unknown_fields {
            if !object.contains_key(key) {
                object.insert(key.clone(), value.clone());
            }
        }
        serde_json::to_vec_pretty(&serde_json::Value::Object(object))
            .map_err(WindowLayoutsWriteError::Serialize)
    }
}

#[derive(Debug)]
pub enum WindowLayoutsWriteError {
    FutureVersion(u32),
    Serialize(serde_json::Error),
}

impl std::fmt::Display for WindowLayoutsWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FutureVersion(version) => {
                write!(
                    f,
                    "未来版本的窗口布局文件不能被旧程序覆盖（版本 {version}）"
                )
            }
            Self::Serialize(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for WindowLayoutsWriteError {}

fn declared_window_version(text: &str) -> Option<u32> {
    let value: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    value
        .as_object()?
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
}

fn corrupt_window_load(text: &str, location: &str, detail: impl Into<String>) -> WindowLayoutsLoad {
    WindowLayoutsLoad {
        layouts: WindowLayouts::default(),
        future_version: false,
        unknown_fields: BTreeMap::new(),
        preserved_original: Some(text.to_string()),
        diagnostic: Some(format!(
            "窗口布局文件损坏，已使用默认布局；原文件未被覆盖（{location}）：{}",
            detail.into()
        )),
    }
}

pub fn load_window_layouts_text(text: &str, source_path: Option<&Path>) -> WindowLayoutsLoad {
    let location = source_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<memory>".to_string());
    let trimmed = text.trim_start_matches('\u{feff}');
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(error) => return corrupt_window_load(trimmed, &location, error.to_string()),
    };
    let Some(object) = value.as_object() else {
        return corrupt_window_load(trimmed, &location, "顶层不是 JSON 对象");
    };
    let version = object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX))
        .unwrap_or(WINDOW_LAYOUT_VERSION);
    if version > WINDOW_LAYOUT_VERSION {
        return WindowLayoutsLoad {
            layouts: WindowLayouts::default(),
            future_version: true,
            unknown_fields: BTreeMap::new(),
            preserved_original: Some(trimmed.to_string()),
            diagnostic: Some(format!(
                "窗口布局来自更新版本的程序（schema_version={version}，当前支持 {WINDOW_LAYOUT_VERSION}），已保留原文件并仅使用默认布局"
            )),
        };
    }
    const KNOWN_KEYS: &[&str] = &[
        "schema_version",
        "active_mode",
        "normal",
        "side_screen",
        "side_screen_monitor",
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
    // Validate present known fields strictly; serde(default) would otherwise mask wrong types.
    for (key, value) in &known {
        if key == "schema_version" {
            continue;
        }
        let probe = serde_json::Value::Object([(key.clone(), value.clone())].into_iter().collect());
        if let Err(error) = serde_json::from_value::<WindowLayouts>(probe) {
            return corrupt_window_load(trimmed, &location, format!("{key}: {error}"));
        }
    }
    match serde_json::from_value::<WindowLayouts>(serde_json::Value::Object(known)) {
        Ok(mut layouts) => {
            layouts.clamp_values();
            WindowLayoutsLoad {
                layouts,
                future_version: false,
                unknown_fields: unknown,
                preserved_original: None,
                diagnostic: None,
            }
        }
        Err(error) => corrupt_window_load(trimmed, &location, error.to_string()),
    }
}

pub fn load_window_layouts_from(path: &Path) -> WindowLayoutsLoad {
    match std::fs::read_to_string(path) {
        Ok(text) => load_window_layouts_text(&text, Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => WindowLayoutsLoad {
            layouts: WindowLayouts::default(),
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: None,
        },
        Err(error) => WindowLayoutsLoad {
            layouts: WindowLayouts::default(),
            future_version: false,
            unknown_fields: BTreeMap::new(),
            preserved_original: None,
            diagnostic: Some(format!(
                "无法读取窗口布局文件 {}：{error}；使用默认布局且不覆盖原文件",
                path.display()
            )),
        },
    }
}

pub fn save_window_layouts_to(path: &Path, layouts: &WindowLayouts) -> Result<(), String> {
    // Never overwrite a layout file that declares a newer schema than this program knows.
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
        if declared > u64::from(WINDOW_LAYOUT_VERSION) {
            return Err(format!(
                "窗口布局来自更新版本（schema_version={declared}），没有覆盖原文件"
            ));
        }
    }
    let load = WindowLayoutsLoad {
        layouts: layouts.clone(),
        future_version: false,
        unknown_fields: BTreeMap::new(),
        preserved_original: None,
        diagnostic: None,
    };
    let bytes = load.to_json_vec().map_err(|error| error.to_string())?;
    crate::atomic_write(path, &bytes).map_err(|error| error.to_string())
}

/// Physical-pixel monitor description. `key` is stable enough to reject stale hot-plug data.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    pub key: String,
    pub name: Option<String>,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn stable_key(name: Option<&str>, x: i32, y: i32, width: u32, height: u32) -> String {
        let name = name.unwrap_or("monitor").trim().to_ascii_lowercase();
        format!("{name}@{x},{y}:{width}x{height}")
    }

    pub fn contains_placement(&self, placement: WindowPlacement) -> bool {
        let right = self.x.saturating_add(self.width as i32);
        let bottom = self.y.saturating_add(self.height as i32);
        placement.x >= self.x
            && placement.y >= self.y
            && placement.x.saturating_add(placement.width as i32) <= right
            && placement.y.saturating_add(placement.height as i32) <= bottom
    }
}

/// Select the preferred monitor by key, otherwise the first non-primary monitor, otherwise
/// the current monitor, otherwise the primary monitor.
pub fn choose_secondary_monitor(
    monitors: &[MonitorInfo],
    preferred: Option<&str>,
    current: Option<&str>,
) -> Option<usize> {
    if let Some(preferred) = preferred
        && let Some(index) = monitors.iter().position(|m| m.key == preferred)
    {
        return Some(index);
    }
    if let Some(index) = monitors.iter().position(|m| !m.is_primary) {
        return Some(index);
    }
    if let Some(current) = current
        && let Some(index) = monitors.iter().position(|m| m.key == current)
    {
        return Some(index);
    }
    monitors
        .iter()
        .position(|m| m.is_primary)
        .or(if monitors.is_empty() { None } else { Some(0) })
}

/// Keep a saved placement inside a monitor while enforcing the minimum usable size.
pub fn fit_placement_to_monitor(
    placement: WindowPlacement,
    monitor: &MonitorInfo,
    min_width: u32,
    min_height: u32,
) -> WindowPlacement {
    let max_width = monitor.width.max(min_width).max(1);
    let max_height = monitor.height.max(min_height).max(1);
    let width = placement.width.clamp(min_width.max(1), max_width);
    let height = placement.height.clamp(min_height.max(1), max_height);
    let max_x = monitor
        .x
        .saturating_add(monitor.width.saturating_sub(width) as i32);
    let max_y = monitor
        .y
        .saturating_add(monitor.height.saturating_sub(height) as i32);
    let x = if max_x < monitor.x {
        monitor.x
    } else {
        placement.x.clamp(monitor.x, max_x)
    };
    let y = if max_y < monitor.y {
        monitor.y
    } else {
        placement.y.clamp(monitor.y, max_y)
    };
    WindowPlacement {
        x,
        y,
        width,
        height,
    }
}

/// Read the foreground window title without opening or inspecting any process.
pub fn foreground_window_title() -> Option<String> {
    foreground_window_title_impl()
}

#[cfg(target_os = "windows")]
fn foreground_window_title_impl() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    };
    // SAFETY: both calls are read-only Win32 window-manager queries. We do not open or
    // inspect a process; a null/invalid HWND simply yields no title.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return None;
        }
        let mut buffer = vec![0u16; length as usize + 1];
        let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if copied <= 0 {
            return None;
        }
        buffer.truncate(copied as usize);
        let title = String::from_utf16_lossy(&buffer);
        let trimmed = title.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn foreground_window_title_impl() -> Option<String> {
    None
}

/// Match only the documented CS2 window title variants; this is a heuristic, not a process check.
pub fn is_cs2_window_title(title: &str) -> bool {
    let normalized = title.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "counter-strike 2" | "counter strike 2" | "cs2"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(key: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            key: key.to_string(),
            name: Some(key.to_string()),
            x,
            y,
            width: w,
            height: h,
            scale_factor: 1.0,
            is_primary: primary,
        }
    }

    #[test]
    fn ordinary_and_side_screen_layouts_are_independent() {
        let mut layouts = WindowLayouts::default();
        layouts.remember_normal(WindowPlacement::new(10, 20, 1200, 800));
        layouts.remember_side_screen(
            WindowPlacement::new(-1920, 0, 1920, 1080),
            Some("DELL@-1920,0:1920x1080".into()),
        );
        assert_eq!(
            layouts.normal,
            Some(WindowPlacement::new(10, 20, 1200, 800))
        );
        assert_eq!(
            layouts.side_screen,
            Some(WindowPlacement::new(-1920, 0, 1920, 1080))
        );
        assert_eq!(
            layouts.side_screen_monitor.as_deref(),
            Some("DELL@-1920,0:1920x1080")
        );
        layouts.remember_normal(WindowPlacement::new(50, 60, 1000, 700));
        assert_eq!(
            layouts.side_screen,
            Some(WindowPlacement::new(-1920, 0, 1920, 1080)),
            "ordinary updates must not overwrite side-screen placement"
        );
    }

    #[test]
    fn monitor_choice_priority_and_fit_clamp() {
        let monitors = vec![
            monitor("primary@0,0:1920x1080", 0, 0, 1920, 1080, true),
            monitor("side@1920,0:2560x1440", 1920, 0, 2560, 1440, false),
        ];
        assert_eq!(
            choose_secondary_monitor(&monitors, Some("side@1920,0:2560x1440"), None),
            Some(1)
        );
        assert_eq!(
            choose_secondary_monitor(&monitors, Some("missing"), None),
            Some(1)
        );
        let one = vec![monitors[0].clone()];
        assert_eq!(
            choose_secondary_monitor(&one, Some("missing"), None),
            Some(0)
        );
        let fitted = fit_placement_to_monitor(
            WindowPlacement::new(9999, -500, 100, 50),
            &monitors[1],
            1000,
            640,
        );
        assert_eq!(fitted.width, 1000);
        assert_eq!(fitted.height, 640);
        assert!(fitted.x >= 1920 && fitted.x + fitted.width as i32 <= 1920 + 2560);
        assert!(fitted.y >= 0 && fitted.y + fitted.height as i32 <= 1440);
        assert_eq!(
            fit_placement_to_monitor(
                WindowPlacement::new(-9999, 9999, 5000, 5000),
                &monitors[0],
                1000,
                640
            ),
            WindowPlacement::new(0, 0, 1920, 1080)
        );
    }

    #[test]
    fn layouts_roundtrip_preserve_unknown_and_protect_corrupt_or_future_files() {
        let text = r#"{"schema_version":1,"active_mode":"side_screen","normal":{"x":1,"y":2,"width":800,"height":600},"side_screen":{"x":-100,"y":0,"width":1600,"height":900},"side_screen_monitor":"side","future_key":42}"#;
        let load = load_window_layouts_text(text, None);
        assert!(load.diagnostic.is_none());
        assert_eq!(load.layouts.active_mode, WindowMode::SideScreen);
        assert_eq!(load.unknown_fields.len(), 1);
        let saved = String::from_utf8(load.to_json_vec().unwrap()).unwrap();
        assert!(saved.contains("future_key"));
        let again = load_window_layouts_text(&saved, None);
        assert_eq!(again.layouts, load.layouts);

        let future = load_window_layouts_text(r#"{"schema_version":99,"new":true}"#, None);
        assert!(future.future_version);
        assert!(future.to_json_vec().is_err());
        assert_eq!(
            future.preserved_original.as_deref(),
            Some(r#"{"schema_version":99,"new":true}"#)
        );
        let corrupt = load_window_layouts_text("{ broken", None);
        assert!(corrupt.diagnostic.is_some());
        assert_eq!(corrupt.layouts, WindowLayouts::default());
    }

    #[test]
    fn cs2_title_matching_is_case_insensitive_and_conservative() {
        assert!(is_cs2_window_title("Counter-Strike 2"));
        assert!(is_cs2_window_title("  cs2 "));
        assert!(is_cs2_window_title("COUNTER-STRIKE 2"));
        assert!(!is_cs2_window_title("DemoSight"));
        assert!(!is_cs2_window_title("cs2.dem - editor"));
        assert!(!is_cs2_window_title(""));
    }

    #[test]
    fn saving_window_layouts_never_overwrites_a_newer_version() {
        let path = std::env::temp_dir().join(format!(
            "otto-window-layout-future-save-{}.json",
            std::process::id()
        ));
        let raw = r#"{"schema_version":99,"active_mode":"side_screen","new_key":1}"#;
        std::fs::write(&path, raw).unwrap();
        let refused = save_window_layouts_to(&path, &WindowLayouts::default());
        assert!(
            refused.is_err(),
            "a newer layout file must not be overwritten"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        std::fs::write(&path, r#"{"schema_version":1,"active_mode":"side_screen"}"#).unwrap();
        save_window_layouts_to(&path, &WindowLayouts::default()).unwrap();
        let loaded = load_window_layouts_from(&path);
        assert!(loaded.diagnostic.is_none());
        assert_eq!(loaded.layouts, WindowLayouts::default());
        let _ = std::fs::remove_file(path);
    }
}
