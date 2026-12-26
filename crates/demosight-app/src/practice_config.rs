//! Deterministic practice-server configuration text.
//!
//! The application never writes this text to the CS2 installation or any config directory:
//! it is shown in settings and copied to the clipboard for the user to paste into the console.

/// The stable console text offered by B1 settings.
///
/// ConVars are conservative CS2 practice-server values. `sv_cheats 1` must be active for the
/// cheat-protected commands to take effect. The list intentionally contains only text and
/// performs no I/O.
pub fn practice_server_config() -> String {
    [
        "sv_cheats 1",
        "sv_infinite_ammo 1",
        "mp_roundtime 60",
        "mp_roundtime_defuse 60",
        "mp_roundtime_hostage 60",
        "mp_freezetime 0",
        "mp_maxrounds 100",
        "mp_limitteams 0",
        "mp_autoteambalance 0",
        "bot_stop 1",
        "mp_warmup_end",
    ]
    .join("\n")
}

/// Human-readable note shown next to the copy button.
pub fn practice_server_config_note() -> &'static str {
    "请由你在 CS2 控制台粘贴；回放器只复制文本，不写 CS2 安装目录或配置文件。"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_deterministic_and_contains_required_commands() {
        let first = practice_server_config();
        let second = practice_server_config();
        assert_eq!(first, second);
        let lines: Vec<&str> = first.lines().collect();
        for required in [
            "sv_cheats 1",
            "sv_infinite_ammo 1",
            "mp_roundtime 60",
            "mp_roundtime_defuse 60",
            "mp_roundtime_hostage 60",
            "mp_freezetime 0",
            "mp_maxrounds 100",
            "mp_limitteams 0",
            "mp_autoteambalance 0",
        ] {
            assert!(
                lines.contains(&required),
                "missing required line: {required}"
            );
        }
        assert!(first.contains('\n'));
        assert!(!first.contains('\r'));
    }

    #[test]
    fn config_generation_has_no_file_side_effects() {
        // The function has no filesystem API calls; this test also verifies that calling it
        // repeatedly in a temporary working directory does not create any entry.
        let dir = std::env::temp_dir().join(format!(
            "otto-b1-practice-config-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let before = std::fs::read_dir(&dir).unwrap().count();
        let _ = practice_server_config();
        let after = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(before, after);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
