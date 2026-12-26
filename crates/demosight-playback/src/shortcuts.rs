//! Keyboard shortcut model and deterministic action mapping. No UI dependency.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// High-level playback/UI action triggered by a window-local shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ShortcutAction {
    PlayPause,
    SeekBack5s,
    SeekForward5s,
    SeekBack1s,
    SeekForward1s,
    StepBackward,
    StepForward,
    SpeedUp,
    SpeedDown,
    RoundStart,
    RoundEnd,
    PrevRound,
    NextRound,
    SelectPlayer1,
    SelectPlayer2,
    SelectPlayer3,
    SelectPlayer4,
    SelectPlayer5,
    SelectPlayer6,
    SelectPlayer7,
    SelectPlayer8,
    SelectPlayer9,
    SelectPlayer10,
    FollowPlayer,
    CycleCamera,
    NextKill,
    OpenFile,
}

impl ShortcutAction {
    pub const ALL: [Self; 27] = [
        Self::PlayPause,
        Self::SeekBack5s,
        Self::SeekForward5s,
        Self::SeekBack1s,
        Self::SeekForward1s,
        Self::StepBackward,
        Self::StepForward,
        Self::SpeedUp,
        Self::SpeedDown,
        Self::RoundStart,
        Self::RoundEnd,
        Self::PrevRound,
        Self::NextRound,
        Self::SelectPlayer1,
        Self::SelectPlayer2,
        Self::SelectPlayer3,
        Self::SelectPlayer4,
        Self::SelectPlayer5,
        Self::SelectPlayer6,
        Self::SelectPlayer7,
        Self::SelectPlayer8,
        Self::SelectPlayer9,
        Self::SelectPlayer10,
        Self::FollowPlayer,
        Self::CycleCamera,
        Self::NextKill,
        Self::OpenFile,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "播放/暂停",
            Self::SeekBack5s => "后退 5 秒",
            Self::SeekForward5s => "前进 5 秒",
            Self::SeekBack1s => "后退 1 秒",
            Self::SeekForward1s => "前进 1 秒",
            Self::StepBackward => "逐帧后退",
            Self::StepForward => "逐帧前进",
            Self::SpeedUp => "提高倍速",
            Self::SpeedDown => "降低倍速",
            Self::RoundStart => "本回合开头",
            Self::RoundEnd => "本回合结尾",
            Self::PrevRound => "上一回合",
            Self::NextRound => "下一回合",
            Self::SelectPlayer1 => "选择第 1 名玩家",
            Self::SelectPlayer2 => "选择第 2 名玩家",
            Self::SelectPlayer3 => "选择第 3 名玩家",
            Self::SelectPlayer4 => "选择第 4 名玩家",
            Self::SelectPlayer5 => "选择第 5 名玩家",
            Self::SelectPlayer6 => "选择第 6 名玩家",
            Self::SelectPlayer7 => "选择第 7 名玩家",
            Self::SelectPlayer8 => "选择第 8 名玩家",
            Self::SelectPlayer9 => "选择第 9 名玩家",
            Self::SelectPlayer10 => "选择第 10 名玩家",
            Self::FollowPlayer => "跟随玩家",
            Self::CycleCamera => "切换镜头",
            Self::NextKill => "下一次击杀",
            Self::OpenFile => "打开回放",
        }
    }

    pub fn player_rank(self) -> Option<usize> {
        match self {
            Self::SelectPlayer1 => Some(1),
            Self::SelectPlayer2 => Some(2),
            Self::SelectPlayer3 => Some(3),
            Self::SelectPlayer4 => Some(4),
            Self::SelectPlayer5 => Some(5),
            Self::SelectPlayer6 => Some(6),
            Self::SelectPlayer7 => Some(7),
            Self::SelectPlayer8 => Some(8),
            Self::SelectPlayer9 => Some(9),
            Self::SelectPlayer10 => Some(10),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ModifierMask {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl ModifierMask {
    pub const NONE: Self = Self {
        ctrl: false,
        shift: false,
        alt: false,
    };
    pub const SHIFT: Self = Self {
        ctrl: false,
        shift: true,
        alt: false,
    };
    pub const CTRL: Self = Self {
        ctrl: true,
        shift: false,
        alt: false,
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShortcutBinding {
    #[serde(default)]
    pub modifiers: ModifierMask,
    /// Stable key name: Space, ArrowLeft, ArrowRight, Comma, Period, Home, End,
    /// PageUp, PageDown, Num0..Num9, letters A..Z, F1..F12, etc.
    pub key: String,
}

impl ShortcutBinding {
    pub fn new(modifiers: ModifierMask, key: impl Into<String>) -> Self {
        Self {
            modifiers,
            key: key.into(),
        }
    }

    pub fn plain(key: impl Into<String>) -> Self {
        Self {
            modifiers: ModifierMask::NONE,
            key: key.into(),
        }
    }

    pub fn shift(key: impl Into<String>) -> Self {
        Self {
            modifiers: ModifierMask::SHIFT,
            key: key.into(),
        }
    }

    pub fn ctrl(key: impl Into<String>) -> Self {
        Self {
            modifiers: ModifierMask::CTRL,
            key: key.into(),
        }
    }

    pub fn display(&self) -> String {
        let mut out = String::new();
        if self.modifiers.ctrl {
            out.push_str("Ctrl+");
        }
        if self.modifiers.alt {
            out.push_str("Alt+");
        }
        if self.modifiers.shift {
            out.push_str("Shift+");
        }
        out.push_str(&pretty_key(&self.key));
        out
    }
}

fn pretty_key(key: &str) -> String {
    match key {
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "Comma" => ",".into(),
        "Period" => ".".into(),
        "Space" => "Space".into(),
        "PageUp" => "PgUp".into(),
        "PageDown" => "PgDn".into(),
        "Num0" => "0".into(),
        other => other
            .strip_prefix("Num")
            .map(str::to_owned)
            .unwrap_or_else(|| other.to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebindResult {
    Applied,
    Unchanged,
    Conflict(ShortcutAction),
    UnknownKey,
}

/// Versioned shortcut map persisted by the app layer. Unknown/missing fields fall back to
/// defaults through serde(default) and load_shortcut_json.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutMap {
    pub version: u32,
    pub bindings: BTreeMap<String, ShortcutBinding>,
}

impl Default for ShortcutMap {
    fn default() -> Self {
        let mut bindings = BTreeMap::new();
        let mut insert = |action: ShortcutAction, binding: ShortcutBinding| {
            bindings.insert(action_key(action), binding);
        };
        insert(ShortcutAction::PlayPause, ShortcutBinding::plain("Space"));
        insert(
            ShortcutAction::SeekBack5s,
            ShortcutBinding::plain("ArrowLeft"),
        );
        insert(
            ShortcutAction::SeekForward5s,
            ShortcutBinding::plain("ArrowRight"),
        );
        insert(
            ShortcutAction::SeekBack1s,
            ShortcutBinding::shift("ArrowLeft"),
        );
        insert(
            ShortcutAction::SeekForward1s,
            ShortcutBinding::shift("ArrowRight"),
        );
        insert(
            ShortcutAction::StepBackward,
            ShortcutBinding::plain("Comma"),
        );
        insert(
            ShortcutAction::StepForward,
            ShortcutBinding::plain("Period"),
        );
        insert(ShortcutAction::SpeedUp, ShortcutBinding::plain("ArrowUp"));
        insert(
            ShortcutAction::SpeedDown,
            ShortcutBinding::plain("ArrowDown"),
        );
        insert(ShortcutAction::RoundStart, ShortcutBinding::plain("Home"));
        insert(ShortcutAction::RoundEnd, ShortcutBinding::plain("End"));
        insert(ShortcutAction::PrevRound, ShortcutBinding::plain("PageUp"));
        insert(
            ShortcutAction::NextRound,
            ShortcutBinding::plain("PageDown"),
        );
        insert(
            ShortcutAction::SelectPlayer1,
            ShortcutBinding::plain("Num1"),
        );
        insert(
            ShortcutAction::SelectPlayer2,
            ShortcutBinding::plain("Num2"),
        );
        insert(
            ShortcutAction::SelectPlayer3,
            ShortcutBinding::plain("Num3"),
        );
        insert(
            ShortcutAction::SelectPlayer4,
            ShortcutBinding::plain("Num4"),
        );
        insert(
            ShortcutAction::SelectPlayer5,
            ShortcutBinding::plain("Num5"),
        );
        insert(
            ShortcutAction::SelectPlayer6,
            ShortcutBinding::plain("Num6"),
        );
        insert(
            ShortcutAction::SelectPlayer7,
            ShortcutBinding::plain("Num7"),
        );
        insert(
            ShortcutAction::SelectPlayer8,
            ShortcutBinding::plain("Num8"),
        );
        insert(
            ShortcutAction::SelectPlayer9,
            ShortcutBinding::plain("Num9"),
        );
        insert(
            ShortcutAction::SelectPlayer10,
            ShortcutBinding::plain("Num0"),
        );
        insert(ShortcutAction::FollowPlayer, ShortcutBinding::plain("F"));
        insert(ShortcutAction::CycleCamera, ShortcutBinding::plain("V"));
        insert(ShortcutAction::NextKill, ShortcutBinding::plain("K"));
        insert(ShortcutAction::OpenFile, ShortcutBinding::ctrl("O"));
        Self {
            version: 1,
            bindings,
        }
    }
}

pub fn action_key(action: ShortcutAction) -> String {
    format!("{action:?}")
}

impl ShortcutMap {
    pub fn binding(&self, action: ShortcutAction) -> Option<&ShortcutBinding> {
        self.bindings.get(&action_key(action))
    }

    pub fn binding_mut(&mut self, action: ShortcutAction) -> Option<&mut ShortcutBinding> {
        self.bindings.get_mut(&action_key(action))
    }

    pub fn action_for(&self, modifiers: ModifierMask, key: &str) -> Option<ShortcutAction> {
        ShortcutAction::ALL.into_iter().find(|&action| {
            self.binding(action)
                .is_some_and(|binding| binding.modifiers == modifiers && binding.key == key)
        })
    }

    /// Validate and change one binding. Conflict is rejected and the original binding retained.
    pub fn rebind(&mut self, action: ShortcutAction, binding: ShortcutBinding) -> RebindResult {
        if binding.key.trim().is_empty() {
            return RebindResult::UnknownKey;
        }
        if let Some(existing_action) = self.action_for(binding.modifiers, &binding.key) {
            if existing_action == action {
                return RebindResult::Unchanged;
            }
            return RebindResult::Conflict(existing_action);
        }
        self.bindings.insert(action_key(action), binding);
        RebindResult::Applied
    }

    pub fn reset_to_defaults(&mut self) {
        *self = Self::default();
    }

    pub fn missing_defaults_are_filled(&mut self) {
        let defaults = Self::default();
        for action in ShortcutAction::ALL {
            let key = action_key(action);
            if let std::collections::btree_map::Entry::Vacant(entry) = self.bindings.entry(key)
                && let Some(binding) = defaults.bindings.get(entry.key())
            {
                entry.insert(binding.clone());
            }
        }
        self.version = defaults.version;
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    /// Parse persisted JSON. Unknown/malformed bindings are discarded and defaults fill gaps.
    pub fn from_json_lenient(text: &str) -> (Self, bool) {
        match serde_json::from_str::<Self>(text) {
            Ok(mut map) => {
                map.missing_defaults_are_filled();
                (map, false)
            }
            Err(_) => (Self::default(), true),
        }
    }

    /// Keys that are valid binding targets (used by the capture UI).
    pub fn is_known_key(key: &str) -> bool {
        matches!(
            key,
            "Space"
                | "ArrowLeft"
                | "ArrowRight"
                | "ArrowUp"
                | "ArrowDown"
                | "Comma"
                | "Period"
                | "Home"
                | "End"
                | "PageUp"
                | "PageDown"
                | "Escape"
                | "Tab"
                | "Backspace"
                | "Enter"
                | "Insert"
                | "Delete"
                | "Backslash"
                | "Slash"
                | "Minus"
                | "Equals"
                | "Semicolon"
                | "Quote"
                | "Backtick"
        ) || key.starts_with("Num") && key.len() == 4 && key.as_bytes()[3].is_ascii_digit()
            || (key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic())
            || (key.starts_with('F') && key[1..].parse::<u8>().is_ok_and(|n| (1..=35).contains(&n)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_cover_every_task_shortcut() {
        let map = ShortcutMap::default();
        let cases = [
            (ShortcutAction::PlayPause, ModifierMask::NONE, "Space"),
            (ShortcutAction::SeekBack5s, ModifierMask::NONE, "ArrowLeft"),
            (
                ShortcutAction::SeekForward5s,
                ModifierMask::NONE,
                "ArrowRight",
            ),
            (ShortcutAction::SeekBack1s, ModifierMask::SHIFT, "ArrowLeft"),
            (
                ShortcutAction::SeekForward1s,
                ModifierMask::SHIFT,
                "ArrowRight",
            ),
            (ShortcutAction::StepBackward, ModifierMask::NONE, "Comma"),
            (ShortcutAction::StepForward, ModifierMask::NONE, "Period"),
            (ShortcutAction::SpeedUp, ModifierMask::NONE, "ArrowUp"),
            (ShortcutAction::SpeedDown, ModifierMask::NONE, "ArrowDown"),
            (ShortcutAction::RoundStart, ModifierMask::NONE, "Home"),
            (ShortcutAction::RoundEnd, ModifierMask::NONE, "End"),
            (ShortcutAction::PrevRound, ModifierMask::NONE, "PageUp"),
            (ShortcutAction::NextRound, ModifierMask::NONE, "PageDown"),
            (ShortcutAction::FollowPlayer, ModifierMask::NONE, "F"),
            (ShortcutAction::CycleCamera, ModifierMask::NONE, "V"),
            (ShortcutAction::NextKill, ModifierMask::NONE, "K"),
            (ShortcutAction::OpenFile, ModifierMask::CTRL, "O"),
        ];
        for (action, modifiers, key) in cases {
            let bindings = map.binding(action).expect("default binding");
            assert_eq!(bindings.modifiers, modifiers);
            assert_eq!(bindings.key, key);
            assert_eq!(map.action_for(modifiers, key), Some(action));
        }
        for rank in 1..=10 {
            let key = if rank == 10 {
                "Num0".to_string()
            } else {
                format!("Num{rank}")
            };
            let action = match rank {
                1 => ShortcutAction::SelectPlayer1,
                2 => ShortcutAction::SelectPlayer2,
                3 => ShortcutAction::SelectPlayer3,
                4 => ShortcutAction::SelectPlayer4,
                5 => ShortcutAction::SelectPlayer5,
                6 => ShortcutAction::SelectPlayer6,
                7 => ShortcutAction::SelectPlayer7,
                8 => ShortcutAction::SelectPlayer8,
                9 => ShortcutAction::SelectPlayer9,
                _ => ShortcutAction::SelectPlayer10,
            };
            assert_eq!(map.action_for(ModifierMask::NONE, &key), Some(action));
            assert_eq!(action.player_rank(), Some(rank));
        }
    }

    #[test]
    fn rebind_conflict_and_reset_are_deterministic() {
        let mut map = ShortcutMap::default();
        let result = map.rebind(
            ShortcutAction::FollowPlayer,
            ShortcutBinding::plain("Space"),
        );
        assert_eq!(result, RebindResult::Conflict(ShortcutAction::PlayPause));
        assert_eq!(map.binding(ShortcutAction::FollowPlayer).unwrap().key, "F");
        assert_eq!(
            map.rebind(ShortcutAction::FollowPlayer, ShortcutBinding::plain("Num1")),
            RebindResult::Conflict(ShortcutAction::SelectPlayer1)
        );
        assert_eq!(
            map.rebind(ShortcutAction::FollowPlayer, ShortcutBinding::plain("G")),
            RebindResult::Applied
        );
        assert_eq!(
            map.action_for(ModifierMask::NONE, "G"),
            Some(ShortcutAction::FollowPlayer)
        );
        map.reset_to_defaults();
        assert_eq!(map.binding(ShortcutAction::FollowPlayer).unwrap().key, "F");
    }

    #[test]
    fn persistence_roundtrip_and_corrupt_fallback() {
        let map = ShortcutMap::default();
        let json = map.to_json_pretty();
        let (loaded, corrupt) = ShortcutMap::from_json_lenient(&json);
        assert!(!corrupt);
        assert_eq!(loaded, map);
        let mut partial: serde_json::Value = serde_json::from_str(&json).unwrap();
        partial["bindings"]
            .as_object_mut()
            .unwrap()
            .remove("NextKill");
        let (filled, corrupt) = ShortcutMap::from_json_lenient(&partial.to_string());
        assert!(!corrupt);
        assert_eq!(filled.binding(ShortcutAction::NextKill).unwrap().key, "K");
        let (fallback, corrupt) = ShortcutMap::from_json_lenient("{not json");
        assert!(corrupt);
        assert_eq!(fallback, ShortcutMap::default());
    }

    #[test]
    fn key_validation_and_display_cover_modified_bindings() {
        assert!(ShortcutMap::is_known_key("Space"));
        assert!(ShortcutMap::is_known_key("Num0"));
        assert!(ShortcutMap::is_known_key("G"));
        assert!(ShortcutMap::is_known_key("F12"));
        assert!(!ShortcutMap::is_known_key("NotAKey"));
        assert_eq!(ShortcutBinding::ctrl("O").display(), "Ctrl+O");
        assert_eq!(ShortcutBinding::shift("ArrowLeft").display(), "Shift+←");
        assert_eq!(ShortcutBinding::plain("Num0").display(), "0");
    }
}
