//! Pure global-hotkey model, registration service and clipboard wrapper for B1.
//!
//! The model is deterministic and unit-tested without touching the OS. The OS service is
//! deliberately thin: all key-name validation and conflict checks happen in the pure model,
//! while `global-hotkey` is only used to register validated bindings on the UI thread.

use global_hotkey::hotkey::{Code, HotKey, Modifiers as GhModifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub const GLOBAL_HOTKEY_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlobalHotkeyAction {
    PlayPause,
    SeekBack5s,
    SeekForward5s,
    SpeedUp,
    SpeedDown,
    CopyPosition,
    ToggleAbLoop,
}

impl GlobalHotkeyAction {
    pub const ALL: [Self; 7] = [
        Self::PlayPause,
        Self::SeekBack5s,
        Self::SeekForward5s,
        Self::SpeedUp,
        Self::SpeedDown,
        Self::CopyPosition,
        Self::ToggleAbLoop,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::PlayPause => "play_pause",
            Self::SeekBack5s => "seek_back_5s",
            Self::SeekForward5s => "seek_forward_5s",
            Self::SpeedUp => "speed_up",
            Self::SpeedDown => "speed_down",
            Self::CopyPosition => "copy_position",
            Self::ToggleAbLoop => "toggle_ab_loop",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "播放/暂停",
            Self::SeekBack5s => "后退 5 秒",
            Self::SeekForward5s => "前进 5 秒",
            Self::SpeedUp => "倍速",
            Self::SpeedDown => "减速",
            Self::CopyPosition => "复制站位命令",
            Self::ToggleAbLoop => "开关 A-B 循环",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.key() == key)
    }
}

impl fmt::Display for GlobalHotkeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl HotkeyModifiers {
    pub const fn new(ctrl: bool, alt: bool, shift: bool) -> Self {
        Self { ctrl, alt, shift }
    }

    pub fn is_empty(self) -> bool {
        !self.ctrl && !self.alt && !self.shift
    }

    fn to_global(self) -> GhModifiers {
        let mut modifiers = GhModifiers::empty();
        if self.ctrl {
            modifiers |= GhModifiers::CONTROL;
        }
        if self.alt {
            modifiers |= GhModifiers::ALT;
        }
        if self.shift {
            modifiers |= GhModifiers::SHIFT;
        }
        modifiers
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBinding {
    #[serde(default)]
    pub modifiers: HotkeyModifiers,
    pub key: String,
}

impl HotkeyBinding {
    pub fn new(modifiers: HotkeyModifiers, key: impl Into<String>) -> Self {
        let key = key.into();
        Self {
            modifiers,
            key: canonical_key_name(&key).unwrap_or_else(|| key.trim().to_string()),
        }
    }

    pub fn ctrl_alt(key: impl Into<String>) -> Self {
        Self::new(HotkeyModifiers::new(true, true, false), key)
    }

    pub fn normalized(&self) -> Option<Self> {
        let key = canonical_key_name(&self.key)?;
        Some(Self {
            modifiers: self.modifiers,
            key,
        })
    }

    pub fn display(&self) -> String {
        let key = canonical_key_name(&self.key).unwrap_or_else(|| self.key.trim().to_string());
        let mut parts = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        parts.push(if key.is_empty() { "?".to_string() } else { key });
        parts.join("+")
    }

    pub fn to_global_hotkey(
        &self,
        action: GlobalHotkeyAction,
    ) -> Result<HotKey, HotkeyRegistrationError> {
        let key =
            canonical_key_name(&self.key).ok_or_else(|| HotkeyRegistrationError::InvalidKey {
                action,
                key: self.key.clone(),
            })?;
        let code = code_for_key(&key).ok_or_else(|| HotkeyRegistrationError::InvalidKey {
            action,
            key: self.key.clone(),
        })?;
        let modifiers = self.modifiers.to_global();
        let modifiers = if modifiers.is_empty() {
            None
        } else {
            Some(modifiers)
        };
        Ok(HotKey::new(modifiers, code))
    }
}

impl fmt::Display for HotkeyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// Canonicalize common key names. Returns `None` for unknown or empty names.
pub fn canonical_key_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    let key = match upper.as_str() {
        "SPACE" | "SPACEBAR" => "Space".to_string(),
        "ARROWLEFT" | "LEFT" => "ArrowLeft".to_string(),
        "ARROWRIGHT" | "RIGHT" => "ArrowRight".to_string(),
        "ARROWUP" | "UP" => "ArrowUp".to_string(),
        "ARROWDOWN" | "DOWN" => "ArrowDown".to_string(),
        "ENTER" | "RETURN" => "Enter".to_string(),
        "ESC" | "ESCAPE" => "Escape".to_string(),
        "TAB" => "Tab".to_string(),
        "BACKSPACE" => "Backspace".to_string(),
        "DELETE" | "DEL" => "Delete".to_string(),
        "INSERT" | "INS" => "Insert".to_string(),
        "HOME" => "Home".to_string(),
        "END" => "End".to_string(),
        "PAGEUP" | "PGUP" => "PageUp".to_string(),
        "PAGEDOWN" | "PGDN" => "PageDown".to_string(),
        "PAUSE" => "Pause".to_string(),
        "PRINTSCREEN" | "PRTSC" => "PrintScreen".to_string(),
        "SCROLLLOCK" => "ScrollLock".to_string(),
        "CAPSLOCK" => "CapsLock".to_string(),
        "NUMLOCK" => "NumLock".to_string(),
        _ if upper.len() == 1 && upper.as_bytes()[0].is_ascii_alphabetic() => upper,
        _ if upper.len() == 1 && upper.as_bytes()[0].is_ascii_digit() => upper,
        _ if upper.starts_with('F')
            && upper[1..]
                .parse::<u8>()
                .is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            upper
        }
        _ if upper.starts_with("NUMPAD") => {
            let suffix = &upper[6..];
            if suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit() {
                format!("Numpad{suffix}")
            } else {
                match suffix {
                    "ADD" | "PLUS" => "NumpadAdd".to_string(),
                    "SUBTRACT" | "MINUS" => "NumpadSubtract".to_string(),
                    "MULTIPLY" => "NumpadMultiply".to_string(),
                    "DIVIDE" => "NumpadDivide".to_string(),
                    "DECIMAL" => "NumpadDecimal".to_string(),
                    "ENTER" => "NumpadEnter".to_string(),
                    "EQUAL" => "NumpadEqual".to_string(),
                    _ => return None,
                }
            }
        }
        "PLUS" => "=".to_string(),
        "MINUS" => "-".to_string(),
        "COMMA" => ",".to_string(),
        "PERIOD" => ".".to_string(),
        "SLASH" => "/".to_string(),
        "SEMICOLON" => ";".to_string(),
        "QUOTE" => "'".to_string(),
        "BACKQUOTE" => "`".to_string(),
        "BACKSLASH" => "\\".to_string(),
        "BRACKETLEFT" => "[".to_string(),
        "BRACKETRIGHT" => "]".to_string(),
        "EQUAL" => "=".to_string(),
        _ => return None,
    };
    Some(key)
}

fn code_for_key(key: &str) -> Option<Code> {
    Some(match key {
        "A" => Code::KeyA,
        "B" => Code::KeyB,
        "C" => Code::KeyC,
        "D" => Code::KeyD,
        "E" => Code::KeyE,
        "F" => Code::KeyF,
        "G" => Code::KeyG,
        "H" => Code::KeyH,
        "I" => Code::KeyI,
        "J" => Code::KeyJ,
        "K" => Code::KeyK,
        "L" => Code::KeyL,
        "M" => Code::KeyM,
        "N" => Code::KeyN,
        "O" => Code::KeyO,
        "P" => Code::KeyP,
        "Q" => Code::KeyQ,
        "R" => Code::KeyR,
        "S" => Code::KeyS,
        "T" => Code::KeyT,
        "U" => Code::KeyU,
        "V" => Code::KeyV,
        "W" => Code::KeyW,
        "X" => Code::KeyX,
        "Y" => Code::KeyY,
        "Z" => Code::KeyZ,
        "0" => Code::Digit0,
        "1" => Code::Digit1,
        "2" => Code::Digit2,
        "3" => Code::Digit3,
        "4" => Code::Digit4,
        "5" => Code::Digit5,
        "6" => Code::Digit6,
        "7" => Code::Digit7,
        "8" => Code::Digit8,
        "9" => Code::Digit9,
        "Space" => Code::Space,
        "ArrowLeft" => Code::ArrowLeft,
        "ArrowRight" => Code::ArrowRight,
        "ArrowUp" => Code::ArrowUp,
        "ArrowDown" => Code::ArrowDown,
        "Enter" => Code::Enter,
        "Escape" => Code::Escape,
        "Tab" => Code::Tab,
        "Backspace" => Code::Backspace,
        "Delete" => Code::Delete,
        "Insert" => Code::Insert,
        "Home" => Code::Home,
        "End" => Code::End,
        "PageUp" => Code::PageUp,
        "PageDown" => Code::PageDown,
        "Pause" => Code::Pause,
        "PrintScreen" => Code::PrintScreen,
        "ScrollLock" => Code::ScrollLock,
        "CapsLock" => Code::CapsLock,
        "NumLock" => Code::NumLock,
        "Numpad0" => Code::Numpad0,
        "Numpad1" => Code::Numpad1,
        "Numpad2" => Code::Numpad2,
        "Numpad3" => Code::Numpad3,
        "Numpad4" => Code::Numpad4,
        "Numpad5" => Code::Numpad5,
        "Numpad6" => Code::Numpad6,
        "Numpad7" => Code::Numpad7,
        "Numpad8" => Code::Numpad8,
        "Numpad9" => Code::Numpad9,
        "NumpadAdd" => Code::NumpadAdd,
        "NumpadSubtract" => Code::NumpadSubtract,
        "NumpadMultiply" => Code::NumpadMultiply,
        "NumpadDivide" => Code::NumpadDivide,
        "NumpadDecimal" => Code::NumpadDecimal,
        "NumpadEnter" => Code::NumpadEnter,
        "NumpadEqual" => Code::NumpadEqual,
        "F1" => Code::F1,
        "F2" => Code::F2,
        "F3" => Code::F3,
        "F4" => Code::F4,
        "F5" => Code::F5,
        "F6" => Code::F6,
        "F7" => Code::F7,
        "F8" => Code::F8,
        "F9" => Code::F9,
        "F10" => Code::F10,
        "F11" => Code::F11,
        "F12" => Code::F12,
        "F13" => Code::F13,
        "F14" => Code::F14,
        "F15" => Code::F15,
        "F16" => Code::F16,
        "F17" => Code::F17,
        "F18" => Code::F18,
        "F19" => Code::F19,
        "F20" => Code::F20,
        "F21" => Code::F21,
        "F22" => Code::F22,
        "F23" => Code::F23,
        "F24" => Code::F24,
        "=" => Code::Equal,
        "-" => Code::Minus,
        "," => Code::Comma,
        "." => Code::Period,
        "/" => Code::Slash,
        ";" => Code::Semicolon,
        "'" => Code::Quote,
        "`" => Code::Backquote,
        "\\" => Code::Backslash,
        "[" => Code::BracketLeft,
        "]" => Code::BracketRight,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalRebindResult {
    Applied,
    Unchanged,
    Conflict(GlobalHotkeyAction),
    InvalidKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalHotkeyMap {
    pub version: u32,
    pub bindings: BTreeMap<String, HotkeyBinding>,
}

impl Default for GlobalHotkeyMap {
    fn default() -> Self {
        Self::default_map()
    }
}

impl GlobalHotkeyMap {
    pub fn default_map() -> Self {
        let mut bindings = BTreeMap::new();
        for action in GlobalHotkeyAction::ALL {
            let key = match action {
                GlobalHotkeyAction::PlayPause => "Space",
                GlobalHotkeyAction::SeekBack5s => "ArrowLeft",
                GlobalHotkeyAction::SeekForward5s => "ArrowRight",
                GlobalHotkeyAction::SpeedUp => "ArrowUp",
                GlobalHotkeyAction::SpeedDown => "ArrowDown",
                GlobalHotkeyAction::CopyPosition => "C",
                GlobalHotkeyAction::ToggleAbLoop => "L",
            };
            bindings.insert(action.key().to_string(), HotkeyBinding::ctrl_alt(key));
        }
        Self {
            version: GLOBAL_HOTKEY_VERSION,
            bindings,
        }
    }

    pub fn binding(&self, action: GlobalHotkeyAction) -> Option<&HotkeyBinding> {
        self.bindings.get(action.key())
    }

    pub fn binding_or_default(&self, action: GlobalHotkeyAction) -> HotkeyBinding {
        self.binding(action).cloned().unwrap_or_else(|| {
            Self::default_map()
                .binding(action)
                .cloned()
                .expect("default")
        })
    }

    pub fn missing_defaults_are_filled(&mut self) {
        let defaults = Self::default_map();
        for action in GlobalHotkeyAction::ALL {
            if !self.bindings.contains_key(action.key())
                && let Some(binding) = defaults.binding(action)
            {
                self.bindings
                    .insert(action.key().to_string(), binding.clone());
            }
        }
        // Drop unknown action keys and normalize keys that are still valid.
        let mut normalized = BTreeMap::new();
        for action in GlobalHotkeyAction::ALL {
            if let Some(binding) = self.bindings.get(action.key())
                && let Some(binding) = binding.normalized()
            {
                normalized.insert(action.key().to_string(), binding);
            }
        }
        for action in GlobalHotkeyAction::ALL {
            if !normalized.contains_key(action.key())
                && let Some(binding) = defaults.binding(action)
            {
                normalized.insert(action.key().to_string(), binding.clone());
            }
        }
        self.bindings = normalized;
        self.version = GLOBAL_HOTKEY_VERSION;
    }

    /// Return the action already using `binding`, if any. Comparison is normalized.
    pub fn conflict_for(
        &self,
        binding: &HotkeyBinding,
        ignore: Option<GlobalHotkeyAction>,
    ) -> Option<GlobalHotkeyAction> {
        let normalized = binding.normalized()?;
        GlobalHotkeyAction::ALL.into_iter().find(|action| {
            Some(*action) != ignore
                && self
                    .binding(*action)
                    .and_then(HotkeyBinding::normalized)
                    .is_some_and(|existing| existing == normalized)
        })
    }

    pub fn action_for(&self, binding: &HotkeyBinding) -> Option<GlobalHotkeyAction> {
        let normalized = binding.normalized()?;
        GlobalHotkeyAction::ALL.into_iter().find(|action| {
            self.binding(*action)
                .and_then(HotkeyBinding::normalized)
                .is_some_and(|existing| existing == normalized)
        })
    }

    pub fn rebind(
        &mut self,
        action: GlobalHotkeyAction,
        binding: HotkeyBinding,
    ) -> GlobalRebindResult {
        let Some(normalized) = binding.normalized() else {
            return GlobalRebindResult::InvalidKey;
        };
        if let Some(other) = self.conflict_for(&normalized, Some(action)) {
            return GlobalRebindResult::Conflict(other);
        }
        if self.binding(action) == Some(&normalized) {
            return GlobalRebindResult::Unchanged;
        }
        self.bindings.insert(action.key().to_string(), normalized);
        GlobalRebindResult::Applied
    }

    pub fn reset_to_defaults(&mut self) {
        *self = Self::default_map();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyRegistrationError {
    Conflict {
        action: GlobalHotkeyAction,
        binding: HotkeyBinding,
    },
    InvalidKey {
        action: GlobalHotkeyAction,
        key: String,
    },
    Unsupported {
        action: GlobalHotkeyAction,
        detail: String,
    },
    ManagerUnavailable(String),
}

impl fmt::Display for HotkeyRegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { action, binding } => {
                write!(
                    f,
                    "全局热键冲突：{} 已被占用（{}）",
                    binding.display(),
                    action.label()
                )
            }
            Self::InvalidKey { action, key } => {
                write!(f, "全局热键无效：{} 的按键 {key:?} 不支持", action.label())
            }
            Self::Unsupported { action, detail } => {
                write!(f, "全局热键不可用：{}：{detail}", action.label())
            }
            Self::ManagerUnavailable(detail) => write!(f, "无法创建全局热键管理器：{detail}"),
        }
    }
}

impl std::error::Error for HotkeyRegistrationError {}

/// Thin OS service. It is constructed on the UI/main thread and keeps the manager alive.
pub struct GlobalHotkeyService {
    manager: Option<GlobalHotKeyManager>,
    map: GlobalHotkeyMap,
    enabled: bool,
    registered: BTreeMap<u32, GlobalHotkeyAction>,
    errors: Vec<HotkeyRegistrationError>,
    manager_error: Option<String>,
}

impl GlobalHotkeyService {
    pub fn new(map: GlobalHotkeyMap, enabled: bool) -> Self {
        let (manager, manager_error) = if enabled {
            match GlobalHotKeyManager::new() {
                Ok(manager) => (Some(manager), None),
                Err(error) => (None, Some(error.to_string())),
            }
        } else {
            (None, None)
        };
        let mut service = Self {
            manager,
            map,
            enabled,
            registered: BTreeMap::new(),
            errors: Vec::new(),
            manager_error,
        };
        if enabled {
            service.register_all();
        }
        service
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn map(&self) -> &GlobalHotkeyMap {
        &self.map
    }

    pub fn errors(&self) -> &[HotkeyRegistrationError] {
        &self.errors
    }

    pub fn manager_error(&self) -> Option<&str> {
        self.manager_error.as_deref()
    }

    pub fn registered_count(&self) -> usize {
        self.registered.len()
    }

    pub fn is_registered(&self, action: GlobalHotkeyAction) -> bool {
        self.registered.values().any(|a| *a == action)
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            if self.manager.is_none() {
                match GlobalHotKeyManager::new() {
                    Ok(manager) => self.manager = Some(manager),
                    Err(error) => self.manager_error = Some(error.to_string()),
                }
            }
            self.register_all();
        } else {
            self.unregister_all();
        }
    }

    fn register_all(&mut self) {
        self.registered.clear();
        self.errors.clear();
        if !self.enabled {
            return;
        }
        let Some(manager) = self.manager.as_ref() else {
            self.errors
                .push(HotkeyRegistrationError::ManagerUnavailable(
                    self.manager_error
                        .clone()
                        .unwrap_or_else(|| "未知错误".to_string()),
                ));
            return;
        };
        for action in GlobalHotkeyAction::ALL {
            let binding = self.map.binding_or_default(action);
            let hotkey = match binding.to_global_hotkey(action) {
                Ok(hotkey) => hotkey,
                Err(error) => {
                    self.errors.push(error);
                    continue;
                }
            };
            match manager.register(hotkey) {
                Ok(()) => {
                    self.registered.insert(hotkey.id(), action);
                }
                Err(error) => {
                    self.errors
                        .push(map_register_error(action, &binding, error));
                }
            }
        }
    }

    fn unregister_all(&mut self) {
        let Some(manager) = self.manager.as_ref() else {
            self.registered.clear();
            return;
        };
        let actions: Vec<GlobalHotkeyAction> = self.registered.values().copied().collect();
        for action in actions {
            if let Some(binding) = self.map.binding(action)
                && let Ok(hotkey) = binding.to_global_hotkey(action)
            {
                let _ = manager.unregister(hotkey);
            }
        }
        self.registered.clear();
    }

    /// Rebind one action. The old binding is restored if the OS rejects the new one.
    pub fn rebind_action(
        &mut self,
        action: GlobalHotkeyAction,
        new_binding: HotkeyBinding,
    ) -> Result<(), HotkeyRegistrationError> {
        let Some(normalized) = new_binding.normalized() else {
            let error = HotkeyRegistrationError::InvalidKey {
                action,
                key: new_binding.key.clone(),
            };
            self.errors.push(error.clone());
            return Err(error);
        };
        if let Some(other) = self.map.conflict_for(&normalized, Some(action)) {
            let error = HotkeyRegistrationError::Conflict {
                action: other,
                binding: normalized,
            };
            self.errors.push(error.clone());
            return Err(error);
        }
        let old_binding = self.map.binding_or_default(action);
        if old_binding == normalized {
            return Ok(());
        }
        let old_hotkey = old_binding.to_global_hotkey(action)?;
        let new_hotkey = normalized.to_global_hotkey(action)?;
        let was_registered = self.registered.contains_key(&old_hotkey.id());
        if self.enabled {
            let Some(manager) = self.manager.as_ref() else {
                let error = HotkeyRegistrationError::ManagerUnavailable(
                    self.manager_error
                        .clone()
                        .unwrap_or_else(|| "未知错误".to_string()),
                );
                self.errors.push(error.clone());
                return Err(error);
            };
            if was_registered {
                let _ = manager.unregister(old_hotkey);
            }
            if let Err(error) = manager.register(new_hotkey) {
                let mapped = map_register_error(action, &normalized, error);
                self.errors.push(mapped.clone());
                if was_registered {
                    let _ = manager.register(old_hotkey);
                }
                return Err(mapped);
            }
            self.registered.remove(&old_hotkey.id());
            self.registered.insert(new_hotkey.id(), action);
        }
        self.map.rebind(action, normalized);
        Ok(())
    }

    /// Drain pending press events without blocking the UI.
    pub fn poll(&mut self) -> Vec<GlobalHotkeyAction> {
        let mut actions = Vec::new();
        let receiver = GlobalHotKeyEvent::receiver();
        while let Ok(event) = receiver.try_recv() {
            if event.state == HotKeyState::Pressed
                && let Some(action) = self.registered.get(&event.id)
            {
                actions.push(*action);
            }
        }
        actions
    }
}

fn map_register_error(
    action: GlobalHotkeyAction,
    binding: &HotkeyBinding,
    error: global_hotkey::Error,
) -> HotkeyRegistrationError {
    match error {
        global_hotkey::Error::AlreadyRegistered(_) | global_hotkey::Error::FailedToRegister(_) => {
            HotkeyRegistrationError::Conflict {
                action,
                binding: binding.clone(),
            }
        }
        global_hotkey::Error::HotKeyParseError(detail)
        | global_hotkey::Error::UnrecognizedHotKeyCode(detail)
        | global_hotkey::Error::EmptyHotKeyToken(detail)
        | global_hotkey::Error::UnexpectedHotKeyFormat(detail) => {
            HotkeyRegistrationError::InvalidKey {
                action,
                key: detail,
            }
        }
        other => HotkeyRegistrationError::Unsupported {
            action,
            detail: other.to_string(),
        },
    }
}

/// Copy text through the OS clipboard. Errors are returned as readable diagnostics and never panic.
pub fn copy_text(text: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法打开剪贴板：{e}"))?;
    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("写入剪贴板失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_map_has_seven_documented_bindings() {
        let map = GlobalHotkeyMap::default();
        assert_eq!(map.bindings.len(), 7);
        let expected = [
            (GlobalHotkeyAction::PlayPause, "Ctrl+Alt+Space"),
            (GlobalHotkeyAction::SeekBack5s, "Ctrl+Alt+ArrowLeft"),
            (GlobalHotkeyAction::SeekForward5s, "Ctrl+Alt+ArrowRight"),
            (GlobalHotkeyAction::SpeedUp, "Ctrl+Alt+ArrowUp"),
            (GlobalHotkeyAction::SpeedDown, "Ctrl+Alt+ArrowDown"),
            (GlobalHotkeyAction::CopyPosition, "Ctrl+Alt+C"),
            (GlobalHotkeyAction::ToggleAbLoop, "Ctrl+Alt+L"),
        ];
        for (action, display) in expected {
            assert_eq!(map.binding(action).unwrap().display(), display);
            assert_eq!(map.action_for(map.binding(action).unwrap()), Some(action));
        }
    }

    #[test]
    fn rebind_accepts_case_aliases_and_rejects_conflicts_and_unknown() {
        let mut map = GlobalHotkeyMap::default();
        let new_binding = HotkeyBinding::new(HotkeyModifiers::new(true, true, true), "f8");
        assert_eq!(
            map.rebind(GlobalHotkeyAction::PlayPause, new_binding),
            GlobalRebindResult::Applied
        );
        assert_eq!(
            map.binding(GlobalHotkeyAction::PlayPause)
                .unwrap()
                .display(),
            "Ctrl+Alt+Shift+F8"
        );
        let conflict = HotkeyBinding::ctrl_alt("c");
        assert_eq!(
            map.rebind(GlobalHotkeyAction::PlayPause, conflict),
            GlobalRebindResult::Conflict(GlobalHotkeyAction::CopyPosition)
        );
        assert_eq!(
            map.binding(GlobalHotkeyAction::PlayPause)
                .unwrap()
                .display(),
            "Ctrl+Alt+Shift+F8",
            "conflict leaves original binding intact"
        );
        let unknown = HotkeyBinding::ctrl_alt("DefinitelyNotAKey");
        assert_eq!(
            map.rebind(GlobalHotkeyAction::PlayPause, unknown),
            GlobalRebindResult::InvalidKey
        );
        assert!(canonical_key_name("arrowleft").is_some());
        assert!(canonical_key_name("").is_none());
    }

    #[test]
    fn map_roundtrips_json_and_fills_missing_defaults() {
        let mut map = GlobalHotkeyMap::default();
        map.rebind(
            GlobalHotkeyAction::CopyPosition,
            HotkeyBinding::new(HotkeyModifiers::new(true, true, true), "C"),
        );
        let json = serde_json::to_string(&map).unwrap();
        let decoded: GlobalHotkeyMap = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, map);

        let broken: GlobalHotkeyMap =
            serde_json::from_str(r#"{"version":1,"bindings":{}}"#).unwrap();
        let mut broken = broken;
        broken.missing_defaults_are_filled();
        assert_eq!(broken.bindings.len(), 7);
        assert_eq!(
            broken
                .binding(GlobalHotkeyAction::PlayPause)
                .unwrap()
                .display(),
            "Ctrl+Alt+Space"
        );
    }

    #[test]
    fn every_default_binding_converts_to_platform_hotkey() {
        let map = GlobalHotkeyMap::default();
        for action in GlobalHotkeyAction::ALL {
            let binding = map.binding(action).unwrap();
            let hotkey = binding
                .to_global_hotkey(action)
                .expect("default binding must convert");
            assert_eq!(hotkey.key, code_for_key(&binding.key).unwrap());
        }
    }
}
