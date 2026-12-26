//! A3 camera preferences, persisted independently of the general app settings.

use demosight_domain::Diagnostic;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const CAMERA_SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraSettings {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_apply_recoil")]
    pub apply_recoil: bool,
    #[serde(default)]
    pub stretch_4_3: bool,
}

fn default_version() -> u32 {
    CAMERA_SETTINGS_VERSION
}

fn default_apply_recoil() -> bool {
    true
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            version: CAMERA_SETTINGS_VERSION,
            apply_recoil: true,
            stretch_4_3: false,
        }
    }
}

impl CameraSettings {
    pub fn normalized(mut self) -> Self {
        if self.version == 0 {
            self.version = CAMERA_SETTINGS_VERSION;
        }
        self
    }
}

pub fn camera_settings_path() -> std::path::PathBuf {
    demosight_platform::app_data_dir().join("camera-settings.json")
}

pub fn load_camera_settings_from(path: &Path) -> (CameraSettings, Option<Diagnostic>) {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let value: Result<serde_json::Value, _> = serde_json::from_str(&text);
            let value = match value {
                Ok(value) => value,
                Err(err) => {
                    let diag = Diagnostic::warning(
                        "camera-settings",
                        "CAMERA_SETTINGS_CORRUPT",
                        "相机设置损坏，已回退默认值",
                        format!("{}: {err}", path.display()),
                    );
                    return (CameraSettings::default(), Some(diag));
                }
            };
            let declared = value
                .get("version")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(u64::from(CAMERA_SETTINGS_VERSION));
            if declared > u64::from(CAMERA_SETTINGS_VERSION) {
                let diag = Diagnostic::warning(
                    "camera-settings",
                    "CAMERA_SETTINGS_FUTURE_VERSION",
                    "相机设置来自更新版本，已保留原文件并使用默认值",
                    format!("{}: version={declared}", path.display()),
                );
                return (CameraSettings::default(), Some(diag));
            }
            match serde_json::from_value::<CameraSettings>(value) {
                Ok(settings) => (settings.normalized(), None),
                Err(err) => {
                    let diag = Diagnostic::warning(
                        "camera-settings",
                        "CAMERA_SETTINGS_CORRUPT",
                        "相机设置损坏，已回退默认值",
                        format!("{}: {err}", path.display()),
                    );
                    (CameraSettings::default(), Some(diag))
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (CameraSettings::default(), None),
        Err(err) => {
            let diag = Diagnostic::warning(
                "camera-settings",
                "CAMERA_SETTINGS_READ_FAILED",
                "读取相机设置失败，已回退默认值",
                format!("{}: {err}", path.display()),
            );
            (CameraSettings::default(), Some(diag))
        }
    }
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
    if declared > u64::from(CAMERA_SETTINGS_VERSION) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("相机设置来自更新版本（version={declared}），没有覆盖原文件"),
        ));
    }
    Ok(())
}

pub fn save_camera_settings_to(path: &Path, settings: &CameraSettings) -> std::io::Result<()> {
    refuse_newer(path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn load_camera_settings() -> (CameraSettings, Option<Diagnostic>) {
    load_camera_settings_from(&camera_settings_path())
}

pub fn save_camera_settings(settings: &CameraSettings) -> std::io::Result<()> {
    save_camera_settings_to(&camera_settings_path(), settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_settings_defaults_and_roundtrip() {
        let d = CameraSettings::default();
        assert!(d.apply_recoil);
        assert!(!d.stretch_4_3);
        let dir =
            std::env::temp_dir().join(format!("otto-camera-settings-test-{}", std::process::id()));
        let path = dir.join("camera-settings.json");
        let _ = std::fs::remove_file(&path);
        save_camera_settings_to(&path, &d).unwrap();
        let (loaded, diag) = load_camera_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, d);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_camera_settings_fall_back_with_diagnostic() {
        let dir = std::env::temp_dir().join(format!(
            "otto-camera-settings-corrupt-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("camera-settings.json");
        std::fs::write(&path, "{not json").unwrap();
        let (loaded, diag) = load_camera_settings_from(&path);
        assert_eq!(loaded, CameraSettings::default());
        assert!(diag.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let dir = std::env::temp_dir().join(format!(
            "otto-camera-settings-missing-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("camera-settings.json");
        std::fs::write(&path, r#"{"stretch_4_3":true}"#).unwrap();
        let (loaded, diag) = load_camera_settings_from(&path);
        assert!(diag.is_none());
        assert!(loaded.apply_recoil);
        assert!(loaded.stretch_4_3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_newer_version_is_not_loaded_as_settings_and_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!(
            "otto-camera-settings-future-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("camera-settings.json");
        let raw = r#"{"version":9999,"apply_recoil":false,"stretch_4_3":true,"new_field":7}"#;
        std::fs::write(&path, raw).unwrap();
        let (loaded, diag) = load_camera_settings_from(&path);
        assert_eq!(
            loaded,
            CameraSettings::default(),
            "a newer file is not understood"
        );
        let diag = diag.expect("the fallback is reported");
        assert_eq!(diag.code, "CAMERA_SETTINGS_FUTURE_VERSION");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "loading leaves it alone"
        );
        let saved = save_camera_settings_to(&path, &CameraSettings::default());
        assert!(
            saved.is_err(),
            "saving must refuse to overwrite a newer version"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "still untouched after save"
        );
        // A version larger than u32 must not wrap around to an old, loadable version.
        let raw = r#"{"version":4294967296,"apply_recoil":false}"#;
        std::fs::write(&path, raw).unwrap();
        let (loaded, diag) = load_camera_settings_from(&path);
        assert_eq!(loaded, CameraSettings::default());
        assert_eq!(
            diag.expect("a huge version is reported").code,
            "CAMERA_SETTINGS_FUTURE_VERSION"
        );
        assert!(save_camera_settings_to(&path, &CameraSettings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_current_version_and_older_files_are_still_loaded_and_saved() {
        let dir =
            std::env::temp_dir().join(format!("otto-camera-settings-older-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("camera-settings.json");
        // No version field at all: an old file still works and is saved as the current version.
        std::fs::write(&path, r#"{"stretch_4_3":true}"#).unwrap();
        let (loaded, diag) = load_camera_settings_from(&path);
        assert!(diag.is_none());
        assert!(loaded.stretch_4_3);
        assert!(save_camera_settings_to(&path, &loaded).is_ok());
        let (again, diag) = load_camera_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(again, loaded);
        assert_eq!(again.version, CAMERA_SETTINGS_VERSION);
        let _ = std::fs::remove_dir_all(dir);
    }
}
