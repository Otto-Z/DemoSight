//! Persisted per-item HUD switches, kept separate from legacy AppSettings.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const HUD_SETTINGS_VERSION: u32 = 1;

fn default_true() -> bool {
    true
}

fn default_flash_opacity_pct() -> u8 {
    45
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudSettings {
    pub schema_version: u32,
    pub bottom_enabled: bool,
    pub bottom_health: bool,
    pub bottom_armor: bool,
    pub bottom_defuser: bool,
    pub bottom_weapon: bool,
    pub bottom_ammo: bool,
    pub bottom_money: bool,
    pub bottom_utility: bool,
    pub top_enabled: bool,
    pub top_score: bool,
    pub top_round_timer: bool,
    pub top_bomb: bool,
    pub top_alive: bool,
    pub kill_feed_enabled: bool,
    pub scoreboard_enabled: bool,
    pub minimap_enabled: bool,
    pub crosshair_enabled: bool,
    #[serde(default = "default_true")]
    pub sniper_move_blur: bool,
    /// Spectator flashbang white-out opacity percentage (0..=100). Defaults to 45%.
    #[serde(default = "default_flash_opacity_pct")]
    pub flash_opacity_pct: u8,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            schema_version: HUD_SETTINGS_VERSION,
            bottom_enabled: true,
            bottom_health: true,
            bottom_armor: true,
            bottom_defuser: true,
            bottom_weapon: true,
            bottom_ammo: true,
            bottom_money: true,
            bottom_utility: true,
            top_enabled: true,
            top_score: true,
            top_round_timer: true,
            top_bomb: true,
            top_alive: true,
            kill_feed_enabled: true,
            scoreboard_enabled: true,
            minimap_enabled: true,
            crosshair_enabled: true,
            sniper_move_blur: true,
            flash_opacity_pct: default_flash_opacity_pct(),
        }
    }
}

impl HudSettings {
    /// Spectator flashbang white-out multiplier in `0.0..=1.0`.
    pub fn flash_opacity(&self) -> f32 {
        f32::from(self.flash_opacity_pct.min(100)) / 100.0
    }

    pub fn revision(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in serde_json::to_vec(self).unwrap_or_default() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        hash
    }
}

pub fn hud_settings_path() -> PathBuf {
    demosight_platform::app_data_dir().join("hud-settings.json")
}

pub fn load_hud_settings_from(path: &Path) -> (HudSettings, Option<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (HudSettings::default(), None);
    };
    match serde_json::from_str::<HudSettings>(&text) {
        Ok(settings) if settings.schema_version <= HUD_SETTINGS_VERSION => (settings, None),
        Ok(settings) => (
            HudSettings::default(),
            Some(format!(
                "HUD 设置版本 {} 高于当前支持的版本 {}，未覆盖原文件",
                settings.schema_version, HUD_SETTINGS_VERSION
            )),
        ),
        Err(error) => (
            HudSettings::default(),
            Some(format!("HUD 设置损坏，已使用默认值：{error}")),
        ),
    }
}

pub fn load_hud_settings() -> (HudSettings, Option<String>) {
    load_hud_settings_from(&hud_settings_path())
}

pub fn save_hud_settings_to(path: &Path, settings: &HudSettings) -> std::io::Result<()> {
    refuse_newer(path)?;
    let mut settings = settings.clone();
    settings.schema_version = HUD_SETTINGS_VERSION;
    let bytes = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
    demosight_platform::atomic_write(path, &bytes)
}

/// Refuses to write over a file that a newer version of the program made.
fn refuse_newer(path: &Path) -> std::io::Result<()> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let declared = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| {
            value
                .get("schema_version")
                .and_then(serde_json::Value::as_u64)
        })
        .unwrap_or(0);
    if declared > u64::from(HUD_SETTINGS_VERSION) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("HUD 设置来自更新版本（schema_version={declared}），没有覆盖原文件"),
        ));
    }
    Ok(())
}

pub fn save_hud_settings(settings: &HudSettings) -> std::io::Result<()> {
    save_hud_settings_to(&hud_settings_path(), settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "otto-b3-hud-settings-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_are_all_enabled() {
        let s = HudSettings::default();
        assert_eq!(s.schema_version, 1);
        assert!(s.bottom_enabled && s.bottom_health && s.bottom_ammo);
        assert!(s.top_enabled && s.top_score && s.top_bomb);
        assert!(
            s.kill_feed_enabled
                && s.scoreboard_enabled
                && s.minimap_enabled
                && s.crosshair_enabled
                && s.sniper_move_blur
        );
    }

    #[test]
    fn roundtrip_and_single_item_disable() {
        let path = temp_path("roundtrip");
        let s = HudSettings {
            bottom_ammo: false,
            crosshair_enabled: false,
            ..Default::default()
        };
        save_hud_settings_to(&path, &s).unwrap();
        let (loaded, diag) = load_hud_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, s);
        assert!(!loaded.bottom_ammo);
        assert!(loaded.bottom_health);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn every_hud_boolean_can_be_disabled_independently_and_parent_preserves_children() {
        type HudFlag = fn(&mut HudSettings) -> &mut bool;
        let flags: [(&str, HudFlag); 18] = [
            ("bottom_enabled", |s| &mut s.bottom_enabled),
            ("bottom_health", |s| &mut s.bottom_health),
            ("bottom_armor", |s| &mut s.bottom_armor),
            ("bottom_defuser", |s| &mut s.bottom_defuser),
            ("bottom_weapon", |s| &mut s.bottom_weapon),
            ("bottom_ammo", |s| &mut s.bottom_ammo),
            ("bottom_money", |s| &mut s.bottom_money),
            ("bottom_utility", |s| &mut s.bottom_utility),
            ("top_enabled", |s| &mut s.top_enabled),
            ("top_score", |s| &mut s.top_score),
            ("top_round_timer", |s| &mut s.top_round_timer),
            ("top_bomb", |s| &mut s.top_bomb),
            ("top_alive", |s| &mut s.top_alive),
            ("kill_feed_enabled", |s| &mut s.kill_feed_enabled),
            ("scoreboard_enabled", |s| &mut s.scoreboard_enabled),
            ("minimap_enabled", |s| &mut s.minimap_enabled),
            ("crosshair_enabled", |s| &mut s.crosshair_enabled),
            ("sniper_move_blur", |s| &mut s.sniper_move_blur),
        ];
        for (name, setter) in flags {
            let mut s = HudSettings::default();
            *setter(&mut s) = false;
            let path = temp_path(name);
            save_hud_settings_to(&path, &s).unwrap();
            let (loaded, diag) = load_hud_settings_from(&path);
            assert!(diag.is_none(), "{name} diagnostic");
            assert_eq!(loaded, s, "{name} roundtrip");
            assert!(!*setter(&mut loaded.clone()), "{name} should stay disabled");
            let _ = std::fs::remove_file(path);
        }
        let mut parent = HudSettings {
            bottom_enabled: false,
            top_enabled: false,
            ..Default::default()
        };
        assert!(parent.bottom_ammo && parent.top_bomb);
        parent.bottom_enabled = true;
        parent.top_enabled = true;
        assert!(parent.bottom_ammo && parent.top_bomb);
    }

    #[test]
    fn corrupt_and_future_versions_fall_back_without_overwrite() {
        let path = temp_path("future");
        std::fs::write(&path, "{\"schema_version\":99,\"bottom_enabled\":false}").unwrap();
        let (loaded, diag) = load_hud_settings_from(&path);
        assert!(diag.is_some());
        assert_eq!(loaded, HudSettings::default());
        assert!(std::fs::read_to_string(&path).unwrap().contains("99"));
        std::fs::write(&path, "{ broken").unwrap();
        let (loaded, diag) = load_hud_settings_from(&path);
        assert!(diag.is_some());
        assert_eq!(loaded, HudSettings::default());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn saving_never_overwrites_a_newer_version_file() {
        let path = temp_path("future-save");
        let raw = "{\"schema_version\":99,\"bottom_enabled\":false,\"new\":1}";
        std::fs::write(&path, raw).unwrap();
        assert!(save_hud_settings_to(&path, &HudSettings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        // The current version is saved as before.
        std::fs::write(&path, "{\"schema_version\":1,\"bottom_enabled\":false}").unwrap();
        save_hud_settings_to(&path, &HudSettings::default()).unwrap();
        let (loaded, diag) = load_hud_settings_from(&path);
        assert!(diag.is_none());
        assert_eq!(loaded, HudSettings::default());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn old_json_without_sniper_move_blur_defaults_to_true() {
        let path = temp_path("old-no-blur");
        std::fs::write(&path, "{\"schema_version\":1,\"crosshair_enabled\":false}").unwrap();
        let (loaded, diag) = load_hud_settings_from(&path);
        assert!(diag.is_none());
        assert!(!loaded.crosshair_enabled);
        assert!(loaded.sniper_move_blur);
        assert_eq!(loaded.flash_opacity_pct, 45);
        assert!((loaded.flash_opacity() - 0.45).abs() < 1e-6);
        let _ = std::fs::remove_file(path);
    }
}
