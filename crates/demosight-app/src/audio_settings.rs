//! D1 persisted audio settings kept separate from legacy AppSettings.

use demosight_audio::mixer::GroupVolumes;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const AUDIO_SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub version: u32,
    pub group_volumes: GroupVolumes,
    pub muted_players: BTreeSet<String>,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            version: AUDIO_SETTINGS_VERSION,
            group_volumes: GroupVolumes::default(),
            muted_players: BTreeSet::new(),
        }
    }
}

impl AudioSettings {
    pub fn clamp_values(&mut self) {
        self.group_volumes = self.group_volumes.clamped();
        self.version = AUDIO_SETTINGS_VERSION;
    }

    pub fn is_player_muted(&self, key: &str) -> bool {
        self.muted_players.contains(key)
    }

    pub fn set_player_muted(&mut self, key: impl Into<String>, muted: bool) {
        let key = key.into();
        if key.is_empty() || key == "unknown" {
            return;
        }
        if muted {
            self.muted_players.insert(key);
        } else {
            self.muted_players.remove(&key);
        }
    }
}

pub fn audio_settings_path() -> PathBuf {
    demosight_platform::app_data_dir().join("audio-settings.json")
}

pub fn load_audio_settings_from(path: &Path) -> (AudioSettings, Option<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (AudioSettings::default(), None);
    };
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            return (
                AudioSettings::default(),
                Some(format!("音频设置损坏，已使用默认值：{error}")),
            );
        }
    };
    let declared = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(u64::from(AUDIO_SETTINGS_VERSION));
    if declared > u64::from(AUDIO_SETTINGS_VERSION) {
        return (
            AudioSettings::default(),
            Some(format!(
                "音频设置来自更新版本（version={declared}，当前支持 {AUDIO_SETTINGS_VERSION}），已保留原文件并使用默认值"
            )),
        );
    }
    match serde_json::from_value::<AudioSettings>(value) {
        Ok(mut settings) => {
            settings.clamp_values();
            (settings, None)
        }
        Err(error) => (
            AudioSettings::default(),
            Some(format!("音频设置损坏，已使用默认值：{error}")),
        ),
    }
}

pub fn load_audio_settings() -> (AudioSettings, Option<String>) {
    load_audio_settings_from(&audio_settings_path())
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
    if declared > u64::from(AUDIO_SETTINGS_VERSION) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("音频设置来自更新版本（version={declared}），没有覆盖原文件"),
        ));
    }
    Ok(())
}

pub fn save_audio_settings_to(path: &Path, settings: &AudioSettings) -> std::io::Result<()> {
    refuse_newer(path)?;
    let mut settings = settings.clone();
    settings.clamp_values();
    let bytes = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
    demosight_platform::atomic_write(path, &bytes)
}

pub fn save_audio_settings(settings: &AudioSettings) -> std::io::Result<()> {
    save_audio_settings_to(&audio_settings_path(), settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::SoundGroup;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "otto-d1-audio-settings-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_and_roundtrip_with_mute_dedup() {
        let s = AudioSettings::default();
        assert_eq!(s.group_volumes.gunshots, 1.0);
        assert_eq!(s.group_volumes.voice, 1.0);
        assert!(s.muted_players.is_empty());
        let path = temp_path("roundtrip");
        let mut s = s;
        s.group_volumes.set(SoundGroup::Footsteps, 0.3);
        s.set_player_muted("steam:1", true);
        s.set_player_muted("steam:1", true);
        s.set_player_muted("steam:2", true);
        s.set_player_muted("steam:2", false);
        save_audio_settings_to(&path, &s).unwrap();
        let (loaded, diag) = load_audio_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, s);
        assert!(loaded.is_player_muted("steam:1"));
        assert!(!loaded.is_player_muted("steam:2"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn clamps_out_of_range_and_corrupt_falls_back() {
        let mut s = AudioSettings::default();
        s.group_volumes.gunshots = 9.0;
        s.group_volumes.items = -2.0;
        s.group_volumes.voice = f32::NAN;
        s.clamp_values();
        assert_eq!(s.group_volumes.gunshots, 1.0);
        assert_eq!(s.group_volumes.items, 0.0);
        assert_eq!(s.group_volumes.voice, 1.0);
        let path = temp_path("corrupt");
        std::fs::write(&path, "{ broken").unwrap();
        let (fallback, diag) = load_audio_settings_from(&path);
        assert!(diag.is_some());
        assert_eq!(fallback, AudioSettings::default());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_newer_version_is_not_loaded_and_is_never_overwritten() {
        let path = temp_path("future");
        let raw = r#"{"version":9999,"group_volumes":{"gunshots":0.2},"muted_players":["steam:1"],"new_field":true}"#;
        std::fs::write(&path, raw).unwrap();
        let (loaded, diag) = load_audio_settings_from(&path);
        assert_eq!(
            loaded,
            AudioSettings::default(),
            "a newer file is not understood"
        );
        let diag = diag.expect("the fallback is reported");
        assert!(diag.contains("更新版本"), "{diag}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "loading leaves it alone"
        );
        assert!(save_audio_settings_to(&path, &AudioSettings::default()).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "saving must not overwrite it"
        );
        // A version larger than u32 must not wrap around to an old, loadable version.
        let raw = r#"{"version":4294967296,"group_volumes":{"gunshots":0.2}}"#;
        std::fs::write(&path, raw).unwrap();
        let (loaded, diag) = load_audio_settings_from(&path);
        assert_eq!(loaded, AudioSettings::default());
        assert!(
            diag.expect("a huge version is reported")
                .contains("更新版本")
        );
        assert!(save_audio_settings_to(&path, &AudioSettings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_older_file_without_a_version_is_still_loaded_and_saved_as_current() {
        let path = temp_path("older");
        std::fs::write(&path, r#"{"group_volumes":{"footsteps":0.4}}"#).unwrap();
        let (loaded, diag) = load_audio_settings_from(&path);
        assert!(diag.is_none());
        assert!((loaded.group_volumes.footsteps - 0.4).abs() < 1e-6);
        assert_eq!(loaded.version, AUDIO_SETTINGS_VERSION);
        save_audio_settings_to(&path, &loaded).unwrap();
        let (again, diag) = load_audio_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(again, loaded);
        let _ = std::fs::remove_file(path);
    }
}
