//! Unified error mapping, utf8-safe redaction and bounded diagnostic assembly.
//!
//! All functions in this module are pure data transforms so UI code only displays or copies
//! the computed result. Diagnostics never include raw file contents or CS2 process memory.

use crate::loading::{LoadState, SessionId};
use std::path::Path;

/// A user-facing error plus controlled technical detail and a retry hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    pub kind: LoadErrorKind,
    pub user_message: String,
    pub detail: String,
    pub retryable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadErrorKind {
    FileMissing,
    PermissionDenied,
    InvalidDemo,
    ParseFailed,
    MapResourcesMissing,
    AssetDecodeFailed,
    SteamNotFound,
    Cancelled,
    Internal,
}

impl LoadErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::FileMissing => "DEMO_FILE_MISSING",
            Self::PermissionDenied => "DEMO_PERMISSION_DENIED",
            Self::InvalidDemo => "DEMO_INVALID",
            Self::ParseFailed => "DEMO_PARSE_FAILED",
            Self::MapResourcesMissing => "MAP_RESOURCES_MISSING",
            Self::AssetDecodeFailed => "ASSET_DECODE_FAILED",
            Self::SteamNotFound => "STEAM_CS2_NOT_FOUND",
            Self::Cancelled => "LOAD_CANCELLED",
            Self::Internal => "INTERNAL_ERROR",
        }
    }
}

impl LoadError {
    pub fn new(kind: LoadErrorKind, detail: impl Into<String>, retryable: bool) -> Self {
        let detail = detail.into();
        Self {
            kind,
            user_message: kind.user_message_zh().to_string(),
            detail,
            retryable,
        }
    }

    pub fn file_missing(path: &Path) -> Self {
        Self::new(
            LoadErrorKind::FileMissing,
            format!("文件不存在：{}", path.display()),
            true,
        )
    }

    pub fn map_resources_missing(map_name: &str) -> Self {
        Self::new(
            LoadErrorKind::MapResourcesMissing,
            format!("未找到地图资源包：{map_name}.vpk"),
            true,
        )
    }

    pub fn steam_not_found(detail: impl Into<String>) -> Self {
        Self::new(LoadErrorKind::SteamNotFound, detail, true)
    }

    pub fn cancelled() -> Self {
        Self::new(LoadErrorKind::Cancelled, "旧会话任务已取消", true)
    }

    pub fn from_io(error: &std::io::Error, path: &Path) -> Self {
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::file_missing(path),
            std::io::ErrorKind::PermissionDenied => Self::new(
                LoadErrorKind::PermissionDenied,
                format!("无权限读取 {}：{error}", path.display()),
                true,
            ),
            _ => Self::new(
                LoadErrorKind::ParseFailed,
                format!("读取回放失败：{error}"),
                true,
            ),
        }
    }

    /// Map an underlying demo/asset error string (already user-mode, never raw file bytes).
    pub fn from_parse_string(message: impl Into<String>) -> Self {
        let detail = message.into();
        let lower = detail.to_ascii_lowercase();
        if lower.contains("not found")
            || lower.contains("no such file")
            || detail.contains("不存在")
        {
            return Self::new(LoadErrorKind::FileMissing, detail, true);
        }
        if lower.contains("permission") || detail.contains("权限") {
            return Self::new(LoadErrorKind::PermissionDenied, detail, true);
        }
        if lower.contains("invalid") || detail.contains("损坏") || detail.contains("不支持") {
            return Self::new(LoadErrorKind::InvalidDemo, detail, false);
        }
        Self::new(LoadErrorKind::ParseFailed, detail, true)
    }

    pub fn from_steam_error(error: &demosight_platform::SteamLocateError) -> Self {
        Self::steam_not_found(error.to_string())
    }

    pub fn from_asset_error(message: impl Into<String>) -> Self {
        let detail = message.into();
        let lower = detail.to_ascii_lowercase();
        if lower.contains("map") && (lower.contains("not found") || lower.contains("missing")) {
            return Self::new(LoadErrorKind::MapResourcesMissing, detail, true);
        }
        Self::new(LoadErrorKind::AssetDecodeFailed, detail, true)
    }

    pub fn cancel(self) -> Self {
        Self::cancelled()
    }
}

impl LoadErrorKind {
    pub fn user_message_zh(self) -> &'static str {
        match self {
            Self::FileMissing => "找不到回放文件，请确认文件未被移动或删除后重试。",
            Self::PermissionDenied => "没有权限读取该回放或资源文件，请检查文件权限后重试。",
            Self::InvalidDemo => "回放文件已损坏或不是受支持的 CS2 回放，无法打开。",
            Self::ParseFailed => "解析回放时发生错误，请重试或换一个回放文件。",
            Self::MapResourcesMissing => "本机未找到该地图的 CS2 资源包，请确认游戏安装完整。",
            Self::AssetDecodeFailed => "地图或模型资源解码失败，将保留已解析的数据并继续运行。",
            Self::SteamNotFound => "未自动找到 CS2 安装目录，请在设置中手动指定有效的安装目录。",
            Self::Cancelled => "上一次加载已取消。",
            Self::Internal => "程序内部加载失败，请复制诊断信息后重试。",
        }
    }
}

/// Mask user names, Steam/CS2 absolute roots, account identifiers, emails, tokens and secrets.
pub fn redact_diagnostic(input: &str) -> String {
    let mut out = input.replace("\r\n", "\n").replace('\r', "\n");
    // Never allow unbounded raw material in a copied diagnostic.
    if out.len() > 32 * 1024 {
        let mut cut = 32 * 1024;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n…[已截断]");
    }

    // Normalize and mask absolute Windows paths with a drive letter (including forward-slash
    // forms emitted by the registry). Preserve the file name only when it is a well-known
    // extension so diagnostics stay useful without exposing the user's directory tree.
    let mut sanitized = String::with_capacity(out.len());
    let bytes = out.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let is_drive_letter = bytes[i].is_ascii_alphabetic()
            && i + 2 < bytes.len()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/');
        if is_drive_letter {
            let start = i;
            let mut j = i;
            while j < bytes.len()
                && !matches!(
                    bytes[j],
                    b'\n' | b'"' | b'\'' | b'<' | b'>' | b' ' | b'\t' | b',' | b';'
                )
            {
                j += 1;
            }
            let path = &out[start..j];
            let file = path
                .rsplit(['\\', '/'])
                .next()
                .filter(|name| {
                    let lower = name.to_ascii_lowercase();
                    lower.ends_with(".dem")
                        || lower.ends_with(".vpk")
                        || lower.ends_with(".json")
                        || lower.ends_with(".vdf")
                })
                .unwrap_or("");
            if file.is_empty() {
                sanitized.push_str("<CS2_PATH>");
            } else {
                sanitized.push_str("<CS2_PATH>/");
                sanitized.push_str(&redact_token_like(file));
            }
            i = j;
            continue;
        }
        // Extract a character safely.
        let ch = out[i..].chars().next().unwrap_or('\u{fffd}');
        sanitized.push(ch);
        i += ch.len_utf8();
    }

    let mut lines = Vec::new();
    for line in sanitized.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("steamid")
            || lower.contains("accountid")
            || lower.contains("account_id")
            || lower.contains("user_id")
            || lower.contains("userid")
        {
            lines.push(mask_after_label(line));
        } else {
            lines.push(redact_token_like(line));
        }
    }
    redact_emails(&lines.join("\n"))
}

fn mask_after_label(line: &str) -> String {
    let out = line.to_string();
    for sep in [':', '='] {
        if let Some(at) = out.find(sep) {
            let keep = out[..=at].to_string();
            let tail = out[at + 1..].trim();
            if !tail.is_empty() {
                return format!("{keep} <REDACTED>");
            }
        }
    }
    "<REDACTED_ACCOUNT_FIELD>".to_string()
}

fn redact_token_like(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut token = String::new();
    let flush = |token: &mut String, result: &mut String| {
        if token.is_empty() {
            return;
        }
        let lower = token.to_ascii_lowercase();
        let long_hex = token.len() >= 24 && token.chars().all(|c| c.is_ascii_hexdigit());
        let contains_secret_label = lower.contains("token")
            || lower.contains("secret")
            || lower.contains("password")
            || lower.contains("bearer");
        let long_steam_id = token.len() >= 12 && token.chars().all(|c| c.is_ascii_digit());
        if long_hex || long_steam_id || contains_secret_label {
            result.push_str("<REDACTED>");
        } else {
            result.push_str(token);
        }
        token.clear();
    };
    for ch in text.chars() {
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';' | ')' | '(') {
            flush(&mut token, &mut result);
            result.push(ch);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut result);
    result
}

fn redact_emails(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim_end_matches(char::is_whitespace);
        let suffix = &word[trimmed.len()..];
        let looks_email = trimmed.contains('@')
            && trimmed.contains('.')
            && !trimmed.starts_with('<')
            && !trimmed.ends_with('>');
        if looks_email {
            out.push_str("<EMAIL>");
            out.push_str(suffix);
        } else {
            out.push_str(word);
        }
    }
    out
}

/// Assemble a bounded, redacted diagnostic block for the "copy diagnostic" button.
pub fn build_diagnostic(state: &LoadState, app_version: &str, extra: &[String]) -> String {
    let mut lines = Vec::new();
    lines.push(format!("DemoSight 诊断信息 · 版本 {app_version}"));
    lines.push(format!("状态：{}", state.label_zh()));
    lines.push(format!(
        "会话号：{}",
        state.session_id().map(|s| s.0).unwrap_or(0)
    ));
    match state {
        LoadState::Idle => {}
        LoadState::Parsing { session_id } => {
            lines.push(format!("阶段：解析中（会话 {}）", session_id.0));
        }
        LoadState::LoadingMap {
            session_id,
            map_identity,
        } => {
            lines.push(format!("阶段：地图加载中（会话 {}）", session_id.0));
            lines.push(format!(
                "地图身份：{} / {} / {:016x}",
                map_identity.map_name, map_identity.resource_id, map_identity.content_hash
            ));
        }
        LoadState::Ready {
            session_id,
            map_identity,
        } => {
            lines.push(format!("阶段：就绪（会话 {}）", session_id.0));
            lines.push(format!(
                "地图身份：{} / {} / {:016x}",
                map_identity.map_name, map_identity.resource_id, map_identity.content_hash
            ));
        }
        LoadState::Failed {
            session_id,
            error,
            retryable,
        } => {
            lines.push(format!("阶段：失败（会话 {}）", session_id.0));
            lines.push(format!("错误码：{}", error.kind.code()));
            lines.push(format!("可重试：{}", if *retryable { "是" } else { "否" }));
            lines.push(format!("中文说明：{}", error.user_message));
            lines.push(format!("技术细节：{}", error.detail));
        }
    }
    for line in lines.iter_mut() {
        *line = redact_diagnostic(line);
    }
    for extra_line in extra.iter().take(64) {
        lines.push(redact_diagnostic(extra_line));
    }
    let mut result = lines.join("\n");
    if result.len() > 8 * 1024 {
        let mut cut = 8 * 1024;
        while cut > 0 && !result.is_char_boundary(cut) {
            cut -= 1;
        }
        result.truncate(cut);
        result.push_str("\n…[诊断已截断]");
    }
    result
}

pub fn session_from_state(state: &LoadState) -> Option<SessionId> {
    state.session_id()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loading::MapIdentity;

    #[test]
    fn chinese_error_mapping_and_retry_flags() {
        let missing = LoadError::from_io(
            &std::io::Error::new(std::io::ErrorKind::NotFound, "x"),
            Path::new("C:\\Users\\alice\\Downloads\\a.dem"),
        );
        assert_eq!(missing.kind, LoadErrorKind::FileMissing);
        assert_eq!(
            missing.user_message,
            "找不到回放文件，请确认文件未被移动或删除后重试。"
        );
        assert!(missing.retryable);
        let invalid = LoadError::from_parse_string("invalid demo header");
        assert_eq!(invalid.kind, LoadErrorKind::InvalidDemo);
        assert!(!invalid.retryable);
        assert!(invalid.user_message.contains("损坏"));
    }

    #[test]
    fn redaction_masks_paths_accounts_emails_and_tokens() {
        let raw = "打开失败：C:\\Users\\alice\\Downloads\\secret.dem\nSteamPath=D:\\SteamLibrary\naccount_id: 76561198000000001\nuser@example.com token=abcdef0123456789abcdef0123456789";
        let out = redact_diagnostic(raw);
        assert!(!out.contains("alice"));
        assert!(!out.contains("D:\\SteamLibrary"));
        assert!(!out.contains("76561198000000001"));
        assert!(!out.contains("user@example.com"));
        assert!(!out.contains("abcdef0123456789abcdef0123456789"));
        assert!(out.contains("<CS2_PATH>"));
        assert!(out.contains("<REDACTED>"));
        assert!(out.contains("<EMAIL>"));
    }

    #[test]
    fn diagnostic_is_bounded_and_contains_state() {
        let state = LoadState::Failed {
            session_id: SessionId(7),
            error: LoadError::map_resources_missing("de_dust2"),
            retryable: true,
        };
        let huge = vec!["x".repeat(100_000)];
        let out = build_diagnostic(&state, "0.1.0", &huge);
        assert!(out.len() <= 8 * 1024 + 64);
        assert!(out.contains("会话号：7"));
        assert!(out.contains("MAP_RESOURCES_MISSING"));
        assert!(!out.contains("地图加载中"));
        let ready = LoadState::LoadingMap {
            session_id: SessionId(8),
            map_identity: MapIdentity::new("de_dust2", "maps/de_dust2.vpk", 42),
        };
        assert!(build_diagnostic(&ready, "0.1.0", &[]).contains("地图加载中"));
    }
}
