//! Persistent render-quality settings (A4): 4x MSAA toggle and map preview texture size.
//! Kept in a separate versioned file so A5's frozen A2 settings schema is unchanged.

use crate::five_view::{DeadViewBehavior, FiveViewLayout, small_view_quality};
use demosight_domain::Diagnostic;
use demosight_render3d::ViewQuality;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 4: the small views of the five-view page are as sharp and smooth as the main one.
pub const RENDER_SETTINGS_VERSION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewTextureSize {
    P512,
    P1024,
}

impl PreviewTextureSize {
    pub fn pixels(self) -> u32 {
        match self {
            Self::P512 => 512,
            Self::P1024 => 1024,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::P512 => "512 px",
            Self::P1024 => "1024 px",
        }
    }

    pub fn from_pixels(px: u32) -> Option<Self> {
        match px {
            512 => Some(Self::P512),
            1024 => Some(Self::P1024),
            _ => None,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderSettings {
    pub version: u32,
    pub msaa_4x: bool,
    #[serde(default = "default_true")]
    pub use_map_lightmap: bool,
    pub preview_texture_size: PreviewTextureSize,
    pub xray_enabled: bool,
    pub xray_only_enemies: bool,
    pub decal_ttl_ticks: i32,
    pub show_tracers: bool,
    pub show_spray_paths: bool,
    pub show_standard_spray: bool,
    pub show_grenade_trails: bool,
    pub show_smoke_soft: bool,
    pub show_fire: bool,
    pub show_impacts: bool,
    #[serde(default)]
    pub five_view_layout: FiveViewLayout,
    pub small_view_fps: u32,
    pub small_view_half_resolution: bool,
    pub small_view_effects_reduced: bool,
    #[serde(default)]
    pub dead_view_behavior: DeadViewBehavior,
}
impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            version: RENDER_SETTINGS_VERSION,
            msaa_4x: true,
            use_map_lightmap: true,
            preview_texture_size: PreviewTextureSize::P512,
            xray_enabled: false,
            xray_only_enemies: true,
            decal_ttl_ticks: crate::fire_effects::DEFAULT_DECAL_TTL_TICKS,
            show_tracers: true,
            show_spray_paths: true,
            show_standard_spray: false,
            show_grenade_trails: true,
            show_smoke_soft: true,
            show_fire: true,
            show_impacts: true,
            five_view_layout: FiveViewLayout::RightColumn,
            small_view_fps: 60,
            small_view_half_resolution: false,
            small_view_effects_reduced: false,
            dead_view_behavior: DeadViewBehavior::Gray,
        }
    }
}

impl RenderSettings {
    /// How the four small views of the five-view page are drawn.
    pub fn small_view_quality(&self) -> ViewQuality {
        let reduced = small_view_quality(self.small_view_fps);
        if self.small_view_effects_reduced {
            return reduced;
        }
        ViewQuality {
            max_fps: reduced.max_fps,
            ..ViewQuality::full(self.msaa_4x)
        }
    }

    pub fn normalized(mut self) -> Self {
        if self.version < RENDER_SETTINGS_VERSION {
            // Older files hold what used to be the defaults, made for a much slower renderer.
            let now = Self::default();
            self.version = now.version;
            self.small_view_fps = now.small_view_fps;
            self.small_view_half_resolution = now.small_view_half_resolution;
            self.small_view_effects_reduced = now.small_view_effects_reduced;
        }
        self.small_view_fps = match self.small_view_fps {
            0 | 30 | 60 => self.small_view_fps,
            _ => 30,
        };
        self
    }
}

pub fn render_settings_path() -> PathBuf {
    demosight_platform::app_data_dir().join("render-settings.json")
}

/// Load render settings. Corrupt, future-version, and read-failed files fall back to
/// defaults with a diagnostic and are never rewritten here; missing fields use defaults.
pub fn load_render_settings_from(path: &Path) -> (RenderSettings, Option<Diagnostic>) {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let value: Result<serde_json::Value, _> = serde_json::from_str(&text);
            let value = match value {
                Ok(v) => v,
                Err(err) => {
                    return (
                        RenderSettings::default(),
                        Some(Diagnostic::warning(
                            "render-settings",
                            "RENDER_SETTINGS_CORRUPT",
                            "渲染设置损坏，已回退默认值",
                            format!("{}: {err}", path.display()),
                        )),
                    );
                }
            };
            let declared = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
            if declared > u64::from(RENDER_SETTINGS_VERSION) {
                return (
                    RenderSettings::default(),
                    Some(Diagnostic::warning(
                        "render-settings",
                        "RENDER_SETTINGS_FUTURE_VERSION",
                        "渲染设置来自更新版本，已保留原文件并使用默认值",
                        format!("{}: version={declared}", path.display()),
                    )),
                );
            }
            match serde_json::from_value::<RenderSettings>(value) {
                Ok(settings) => (settings.normalized(), None),
                Err(err) => (
                    RenderSettings::default(),
                    Some(Diagnostic::warning(
                        "render-settings",
                        "RENDER_SETTINGS_CORRUPT",
                        "渲染设置损坏，已回退默认值",
                        format!("{}: {err}", path.display()),
                    )),
                ),
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (RenderSettings::default(), None),
        Err(err) => (
            RenderSettings::default(),
            Some(Diagnostic::warning(
                "render-settings",
                "RENDER_SETTINGS_READ_FAILED",
                "读取渲染设置失败，已回退默认值",
                format!("{}: {err}", path.display()),
            )),
        ),
    }
}

pub fn save_render_settings_to(path: &Path, settings: &RenderSettings) -> std::io::Result<()> {
    refuse_newer(path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    demosight_platform::atomic_write(path, text.as_bytes())
}

/// Refuses to write over a file that a newer version of the program made.
fn refuse_newer(path: &Path) -> std::io::Result<()> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let declared = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| value.get("version").and_then(serde_json::Value::as_u64))
        .unwrap_or(0);
    if declared > u64::from(RENDER_SETTINGS_VERSION) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("渲染设置来自更新版本（version={declared}），没有覆盖原文件"),
        ));
    }
    Ok(())
}

pub fn load_render_settings() -> (RenderSettings, Option<Diagnostic>) {
    load_render_settings_from(&render_settings_path())
}

pub fn save_render_settings(settings: &RenderSettings) -> std::io::Result<()> {
    save_render_settings_to(&render_settings_path(), settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("otto-render-settings-{tag}-{}", std::process::id()))
    }

    #[test]
    fn defaults_are_msaa_on_and_512_preview() {
        let d = RenderSettings::default();
        assert_eq!(d.version, RENDER_SETTINGS_VERSION);
        assert!(d.msaa_4x);
        assert!(d.use_map_lightmap);
        assert_eq!(d.preview_texture_size, PreviewTextureSize::P512);
        assert_eq!(
            PreviewTextureSize::from_pixels(512),
            Some(PreviewTextureSize::P512)
        );
        assert_eq!(
            PreviewTextureSize::from_pixels(1024),
            Some(PreviewTextureSize::P1024)
        );
        assert_eq!(PreviewTextureSize::from_pixels(256), None);
    }

    #[test]
    fn roundtrip_persists_both_toggles() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("render-settings.json");
        let settings = RenderSettings {
            version: RENDER_SETTINGS_VERSION,
            msaa_4x: false,
            use_map_lightmap: false,
            preview_texture_size: PreviewTextureSize::P1024,
            ..RenderSettings::default()
        };
        save_render_settings_to(&path, &settings).unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, settings);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_fields_use_defaults_without_diagnostic() {
        let dir = temp_dir("missing");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("render-settings.json");
        std::fs::write(&path, r#"{"msaa_4x":false}"#).unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert!(diag.is_none());
        assert!(!loaded.msaa_4x);
        assert!(loaded.use_map_lightmap);
        assert_eq!(loaded.preview_texture_size, PreviewTextureSize::P512);
        assert_eq!(loaded.version, RENDER_SETTINGS_VERSION);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn small_views_of_older_files_become_sharp_and_a_later_choice_is_kept() {
        let dir = temp_dir("small-views");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("render-settings.json");
        let old = r#"{"version":3,"msaa_4x":false,"small_view_fps":30,
            "small_view_half_resolution":true,"small_view_effects_reduced":true}"#;
        std::fs::write(&path, old).unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert!(diag.is_none());
        assert!(!loaded.msaa_4x, "the rest stays as it was chosen");
        assert_eq!(loaded.small_view_fps, 60);
        assert!(!loaded.small_view_half_resolution);
        let chosen = RenderSettings {
            small_view_half_resolution: true,
            ..loaded
        };
        save_render_settings_to(&path, &chosen).unwrap();
        assert_eq!(load_render_settings_from(&path).0, chosen);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_falls_back_and_is_not_rewritten() {
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("render-settings.json");
        std::fs::write(&path, "{not json").unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert_eq!(loaded, RenderSettings::default());
        assert!(diag.is_some());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn future_version_is_preserved_and_falls_back() {
        let dir = temp_dir("future");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("render-settings.json");
        let raw = r#"{"version":99,"msaa_4x":false}"#;
        std::fs::write(&path, raw).unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert_eq!(loaded, RenderSettings::default());
        assert!(diag.is_some_and(|d| d.code == "RENDER_SETTINGS_FUTURE_VERSION"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_never_overwrites_a_newer_version_file() {
        let dir = temp_dir("future-save");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("render-settings.json");
        let raw = r#"{"version":99,"msaa_4x":false}"#;
        std::fs::write(&path, raw).unwrap();
        assert!(save_render_settings_to(&path, &RenderSettings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        // A version larger than u32 must not wrap around to an old, loadable version.
        let raw = r#"{"version":4294967296,"msaa_4x":false}"#;
        std::fs::write(&path, raw).unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert_eq!(loaded, RenderSettings::default());
        assert!(diag.is_some_and(|d| d.code == "RENDER_SETTINGS_FUTURE_VERSION"));
        assert!(save_render_settings_to(&path, &RenderSettings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        std::fs::write(&path, r#"{"version":4,"msaa_4x":false}"#).unwrap();
        save_render_settings_to(&path, &RenderSettings::default()).unwrap();
        let (loaded, diag) = load_render_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, RenderSettings::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
