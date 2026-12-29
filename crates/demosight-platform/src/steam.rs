//! Read-only Steam installation and CS2 library discovery.
//!
//! This module never writes the registry, Steam libraries, or any CS2 directory.
//! The default locator reads only `HKCU\Software\Valve\Steam\SteamPath` and Steam's
//! `libraryfolders.vdf`; registry, VDF text and filesystem existence are injectable.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const STEAM_REGISTRY_KEY: &str = r"HKCU\Software\Valve\Steam";
pub const STEAM_REGISTRY_VALUE: &str = "SteamPath";
pub const LIBRARY_FOLDERS_VDF: &str = "libraryfolders.vdf";
pub const CS2_APP_ID: &str = "730";
pub const CS2_RELATIVE_DIR: &str = "steamapps/common/Counter-Strike Global Offensive";

const CSGO_DIR: &str = "game/csgo";
const REPLAYS_DIR: &str = "replays";
const DEFAULT_VDF_RELATIVE: &str = "steamapps/libraryfolders.vdf";

/// An on-disk Steam library root as reported by `libraryfolders.vdf`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteamLibrary {
    pub path: PathBuf,
    pub apps: Vec<String>,
}

/// One candidate CS2 installation discovered in a Steam library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cs2Installation {
    /// CS2 root, normally `<library>/steamapps/common/Counter-Strike Global Offensive`.
    pub root: PathBuf,
    /// Read-only replay directory `<root>/game/csgo/replays`.
    pub replays: PathBuf,
    /// The Steam library that contained this installation.
    pub library: PathBuf,
    /// Steam app id if supplied by `libraryfolders.vdf` (checked for `730`).
    pub app_id: String,
}

impl Cs2Installation {
    pub fn from_library(library: &Path, app_id: impl Into<String>) -> Self {
        let root = library.join(CS2_RELATIVE_DIR);
        let replays = root.join(CSGO_DIR).join(REPLAYS_DIR);
        Self {
            root,
            replays,
            library: library.to_path_buf(),
            app_id: app_id.into(),
        }
    }

    pub fn csgo_dir(&self) -> PathBuf {
        self.root.join(CSGO_DIR)
    }

    pub fn replays_dir(&self) -> &Path {
        &self.replays
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SteamLocateError {
    #[error("无法读取 Steam 注册表 SteamPath：{detail}")]
    RegistryRead { detail: String },
    #[error("SteamPath 为空或无效：{detail}")]
    InvalidSteamPath { detail: String },
    #[error("无法读取或解析 libraryfolders.vdf：{detail}")]
    LibraryFolders { detail: String },
    #[error("未在 Steam 库中找到 CS2（app 730）：{detail}")]
    Cs2NotFound { detail: String },
    #[error("CS2 的 replays 目录不存在：{path}")]
    ReplaysMissing { path: PathBuf },
}

/// Read-only interface used by the app and by tests with fake installs.
pub trait SteamLocator: Send + Sync {
    fn locate_cs2(&self) -> Result<Cs2Installation, SteamLocateError>;

    /// All CS2 candidates known to the locator, default library first.
    fn locate_all_cs2(&self) -> Result<Vec<Cs2Installation>, SteamLocateError> {
        Ok(vec![self.locate_cs2()?])
    }
}

/// Optional readers allow deterministic unit tests and fake locators without touching the
/// real registry or filesystem.
pub trait SteamEnvironment: Send + Sync {
    fn read_registry_steam_path(&self) -> Result<String, String>;
    fn read_library_folders_vdf(&self, steam_root: &Path) -> Result<String, String>;
    fn path_exists(&self, path: &Path) -> bool;
}

/// Production environment: read-only Win32 registry query and ordinary file reads.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsSteamEnvironment;

impl SteamEnvironment for WindowsSteamEnvironment {
    fn read_registry_steam_path(&self) -> Result<String, String> {
        read_registry_steam_path()
    }

    fn read_library_folders_vdf(&self, steam_root: &Path) -> Result<String, String> {
        let path = steam_root.join(DEFAULT_VDF_RELATIVE);
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// Production locator for Windows; uses only read-only registry and VDF reads.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsSteamLocator;

impl SteamLocator for WindowsSteamLocator {
    fn locate_cs2(&self) -> Result<Cs2Installation, SteamLocateError> {
        locate_cs2_with(&WindowsSteamEnvironment)
    }

    fn locate_all_cs2(&self) -> Result<Vec<Cs2Installation>, SteamLocateError> {
        locate_all_cs2_with(&WindowsSteamEnvironment)
    }
}

/// Locate CS2 through the live Windows environment.
pub fn locate_cs2() -> Result<Cs2Installation, SteamLocateError> {
    WindowsSteamLocator.locate_cs2()
}

/// Injectable locator backed by fixed registry/VDF text and a fixed filesystem view.
#[derive(Clone, Debug)]
pub struct InjectedSteamLocator {
    pub steam_path: Result<String, String>,
    pub library_folders_vdf: Result<String, String>,
    pub existing_paths: HashSet<PathBuf>,
    pub app_id_for_fallback: String,
}

impl InjectedSteamLocator {
    pub fn from_vdf(
        steam_path: impl Into<String>,
        vdf: impl Into<String>,
        existing_paths: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        Self {
            steam_path: Ok(steam_path.into()),
            library_folders_vdf: Ok(vdf.into()),
            existing_paths: existing_paths.into_iter().collect(),
            app_id_for_fallback: CS2_APP_ID.to_string(),
        }
    }
}

impl SteamEnvironment for InjectedSteamLocator {
    fn read_registry_steam_path(&self) -> Result<String, String> {
        self.steam_path.clone()
    }

    fn read_library_folders_vdf(&self, _steam_root: &Path) -> Result<String, String> {
        self.library_folders_vdf.clone()
    }

    fn path_exists(&self, path: &Path) -> bool {
        self.existing_paths.contains(path)
    }
}

/// Locate through an explicit Steam environment implementation.
pub fn locate_cs2_with(env: &dyn SteamEnvironment) -> Result<Cs2Installation, SteamLocateError> {
    locate_all_cs2_with(env)?
        .into_iter()
        .next()
        .ok_or_else(|| SteamLocateError::Cs2NotFound {
            detail: "所有 Steam 库均未发现 CS2".to_string(),
        })
}

/// Locate every CS2 installation in the Steam environment, default library first.
pub fn locate_all_cs2_with(
    env: &dyn SteamEnvironment,
) -> Result<Vec<Cs2Installation>, SteamLocateError> {
    let steam_path = env
        .read_registry_steam_path()
        .map_err(|detail| SteamLocateError::RegistryRead { detail })?;
    let steam_root = parse_steam_path(Some(&steam_path))?;
    let vdf = env
        .read_library_folders_vdf(&steam_root)
        .map_err(|detail| SteamLocateError::LibraryFolders { detail })?;
    let libraries = parse_library_folders_vdf(&vdf)?;
    let chosen = collect_installations(&steam_root, &libraries, |p| env.path_exists(p));
    if chosen.is_empty() {
        return Err(SteamLocateError::Cs2NotFound {
            detail: format!(
                "已扫描 {} 个 Steam 库，未找到 {} 或 {}",
                libraries.len().max(1),
                CS2_RELATIVE_DIR,
                CSGO_DIR
            ),
        });
    }
    Ok(chosen)
}

/// Discover every existing `<Steam library>/.../game/csgo/replays` directory without writing.
///
/// Uses the same read-only registry/VDF/path-existence contract as `locate_all_cs2_with`.
/// Missing/unreadable libraries are skipped; results are normalized and deduplicated by a
/// case-insensitive path key. The order is deterministic (Steam root first, then VDF order).
pub fn discover_replay_dirs_with(env: &dyn SteamEnvironment) -> Vec<PathBuf> {
    let Ok(steam_path) = env.read_registry_steam_path() else {
        return Vec::new();
    };
    let Ok(steam_root) = parse_steam_path(Some(&steam_path)) else {
        return Vec::new();
    };
    let libraries = env
        .read_library_folders_vdf(&steam_root)
        .ok()
        .and_then(|text| parse_library_folders_vdf(&text).ok())
        .unwrap_or_default();
    let mut candidates = Vec::with_capacity(libraries.len() + 1);
    candidates.push(steam_root);
    candidates.extend(libraries.into_iter().map(|library| library.path));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for library in candidates {
        let replay = normalize_path(
            &library
                .join(CS2_RELATIVE_DIR)
                .join(CSGO_DIR)
                .join(REPLAYS_DIR),
        );
        let key = replay
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if env.path_exists(&replay) {
            out.push(replay);
        }
    }
    out
}

/// Production replay-directory discovery. Read-only and never panics on missing Steam/VDF.
pub fn discover_replay_dirs() -> Vec<PathBuf> {
    discover_replay_dirs_with(&WindowsSteamEnvironment)
}
/// Validate a CS2 installation root and derive its replay directory without creating anything.
pub fn installation_from_root(root: &Path) -> Result<Cs2Installation, SteamLocateError> {
    let root = normalize_path(root);
    let csgo = root.join(CSGO_DIR);
    if !root.is_dir() || !csgo.is_dir() {
        return Err(SteamLocateError::Cs2NotFound {
            detail: format!("{} 不是有效的 CS2 根目录（缺少 game/csgo）", root.display()),
        });
    }
    let replays = csgo.join(REPLAYS_DIR);
    if !replays.is_dir() {
        return Err(SteamLocateError::ReplaysMissing { path: replays });
    }
    // The parent of steamapps/common/<game> is the Steam library; if the layout does
    // not have that shape, still expose the root's grandparent as the library identity.
    let library = root
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.clone());
    Ok(Cs2Installation {
        root,
        replays,
        library,
        app_id: CS2_APP_ID.to_string(),
    })
}

fn parse_steam_path(raw: Option<&str>) -> Result<PathBuf, SteamLocateError> {
    let raw = raw.ok_or_else(|| SteamLocateError::InvalidSteamPath {
        detail: "未提供 SteamPath".to_string(),
    })?;
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(SteamLocateError::InvalidSteamPath {
            detail: "SteamPath 为空".to_string(),
        });
    }
    let path = PathBuf::from(trimmed.replace('/', std::path::MAIN_SEPARATOR_STR));
    if !path.is_absolute() {
        return Err(SteamLocateError::InvalidSteamPath {
            detail: format!("SteamPath 不是绝对路径：{}", path.display()),
        });
    }
    Ok(normalize_path(&path))
}

#[cfg(target_os = "windows")]
fn read_registry_steam_path() -> Result<String, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
        RegGetValueW,
    };

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let subkey = to_wide_nul(r"Software\Valve\Steam");
    let value = to_wide_nul(STEAM_REGISTRY_VALUE);
    // Read-only Win32 registry query: returns UTF-16 directly so non-ASCII paths are preserved.
    for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
        let flags = RRF_RT_REG_SZ | view;
        let mut byte_len: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if status != ERROR_SUCCESS || byte_len == 0 {
            continue;
        }
        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf = vec![0u16; u16_len];
        let mut actual_bytes = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut actual_bytes,
            )
        };
        if status != ERROR_SUCCESS {
            continue;
        }
        let used = (actual_bytes as usize / 2).min(buf.len());
        let trimmed = match buf[..used].iter().position(|&c| c == 0) {
            Some(pos) => &buf[..pos],
            None => &buf[..used],
        };
        let path = OsString::from_wide(trimmed)
            .to_string_lossy()
            .trim()
            .to_string();
        if !path.is_empty() {
            return Ok(path);
        }
    }
    Err(format!(
        "注册表 {STEAM_REGISTRY_KEY} 中没有可读的 {STEAM_REGISTRY_VALUE}"
    ))
}

#[cfg(not(target_os = "windows"))]
fn read_registry_steam_path() -> Result<String, String> {
    Err("Steam 注册表定位仅支持 Windows".to_string())
}

/// Parse `reg.exe query HKCU\Software\Valve\Steam /v SteamPath` output.
pub fn parse_reg_query_steam_path(output: &str) -> Option<String> {
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("steampath") {
            continue;
        }
        let mut columns = line.split_whitespace();
        let _name = columns.next()?;
        let kind = columns.next()?;
        if !kind.eq_ignore_ascii_case("REG_SZ") && !kind.eq_ignore_ascii_case("REG_EXPAND_SZ") {
            continue;
        }
        let value = line
            .split_once(kind)
            .map(|(_, rest)| rest.trim().trim_matches('"').to_string())
            .unwrap_or_default();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// Parse Steam's Valve KeyValues text format for library paths.
///
/// Handles both older `"1" "D:\\SteamLibrary"` entries and newer nested library
/// blocks with `path`/`apps`, quoted or unquoted keys, comments and duplicate paths.
/// Returned order is VDF order (normally default library first).
pub fn parse_library_folders_vdf(text: &str) -> Result<Vec<SteamLibrary>, SteamLocateError> {
    let tokens =
        tokenize_vdf(text).map_err(|detail| SteamLocateError::LibraryFolders { detail })?;
    let mut cursor = 0usize;
    // Real files are `"libraryfolders" { ... }`; accept an already-braced root too.
    let root = match tokens.get(cursor) {
        Some(KvToken::Str(root_key)) => {
            let root_key = root_key.clone();
            cursor += 1;
            vec![(
                root_key,
                KvValue::Object(parse_object(&tokens, &mut cursor, 0)?),
            )]
        }
        Some(KvToken::Open) => parse_object(&tokens, &mut cursor, 0)?,
        _ => {
            return Err(SteamLocateError::LibraryFolders {
                detail: "VDF 缺少根对象".to_string(),
            });
        }
    };
    if cursor != tokens.len() {
        return Err(SteamLocateError::LibraryFolders {
            detail: "VDF 根对象后存在多余内容".to_string(),
        });
    }
    let library_root = root
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("libraryfolders"))
        .and_then(|(_, value)| match value {
            KvValue::Object(entries) => Some(entries),
            KvValue::String(_) => None,
        })
        .ok_or_else(|| SteamLocateError::LibraryFolders {
            detail: "VDF 缺少 libraryfolders 对象".to_string(),
        })?;
    let mut seen = HashSet::new();
    let mut libraries = Vec::new();
    for (key, value) in library_root {
        let library = match value {
            KvValue::String(path) => SteamLibrary {
                path: normalize_path(Path::new(path)),
                apps: Vec::new(),
            },
            KvValue::Object(entries) => {
                let mut library = SteamLibrary {
                    path: PathBuf::new(),
                    apps: Vec::new(),
                };
                for (field, field_value) in entries {
                    if field.eq_ignore_ascii_case("path")
                        && let KvValue::String(path) = field_value
                    {
                        library.path = normalize_path(Path::new(path));
                    } else if field.eq_ignore_ascii_case("apps")
                        && let KvValue::Object(apps) = field_value
                    {
                        library.apps = apps
                            .iter()
                            .filter_map(|(app_id, version)| match version {
                                KvValue::String(_) => Some(app_id.clone()),
                                KvValue::Object(_) => None,
                            })
                            .collect();
                    }
                }
                let _ = key;
                library
            }
        };
        if library.path.as_os_str().is_empty() {
            continue;
        }
        let dedup = library
            .path
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if seen.insert(dedup) {
            libraries.push(library);
        }
    }
    if libraries.is_empty() {
        return Err(SteamLocateError::LibraryFolders {
            detail: "libraryfolders.vdf 中没有库条目".to_string(),
        });
    }
    Ok(libraries)
}

#[derive(Clone, Debug)]
enum KvValue {
    String(String),
    Object(Vec<(String, KvValue)>),
}

fn parse_object(
    tokens: &[KvToken],
    cursor: &mut usize,
    depth: usize,
) -> Result<Vec<(String, KvValue)>, SteamLocateError> {
    if depth > 32 {
        return Err(SteamLocateError::LibraryFolders {
            detail: "VDF 嵌套过深".to_string(),
        });
    }
    if !matches!(tokens.get(*cursor), Some(KvToken::Open)) {
        return Err(SteamLocateError::LibraryFolders {
            detail: "VDF 缺少对象起始 '{'".to_string(),
        });
    }
    *cursor += 1;
    let mut entries = Vec::new();
    loop {
        match tokens.get(*cursor) {
            Some(KvToken::Close) => {
                *cursor += 1;
                return Ok(entries);
            }
            Some(KvToken::Str(key)) => {
                let key = key.clone();
                *cursor += 1;
                let value = match tokens.get(*cursor) {
                    Some(KvToken::Str(value)) => {
                        let value = value.clone();
                        *cursor += 1;
                        KvValue::String(value)
                    }
                    Some(KvToken::Open) => {
                        KvValue::Object(parse_object(tokens, cursor, depth + 1)?)
                    }
                    _ => {
                        return Err(SteamLocateError::LibraryFolders {
                            detail: format!("VDF 键 {key} 缺少值或对象"),
                        });
                    }
                };
                entries.push((key, value));
            }
            Some(KvToken::Open) => {
                return Err(SteamLocateError::LibraryFolders {
                    detail: "VDF 对象缺少键名".to_string(),
                });
            }
            None => {
                return Err(SteamLocateError::LibraryFolders {
                    detail: "VDF 对象未闭合".to_string(),
                });
            }
        }
    }
}

fn tokenize_vdf(text: &str) -> Result<Vec<KvToken>, String> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{feff}' => {}
            c if c.is_whitespace() => {}
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '{' => tokens.push(KvToken::Open),
            '}' => tokens.push(KvToken::Close),
            '"' => {
                let mut value = String::new();
                let mut closed = false;
                while let Some(next) = chars.next() {
                    match next {
                        '\\' => match chars.next() {
                            Some('"') => value.push('"'),
                            Some('\\') => value.push('\\'),
                            Some(other) => {
                                value.push('\\');
                                value.push(other);
                            }
                            None => return Err("VDF 字符串在转义符后结束".to_string()),
                        },
                        '"' => {
                            closed = true;
                            break;
                        }
                        other => value.push(other),
                    }
                }
                if !closed {
                    return Err("VDF 字符串未闭合".to_string());
                }
                tokens.push(KvToken::Str(value));
            }
            other => {
                let mut value = String::from(other);
                while let Some(next) = chars.peek().copied() {
                    if next.is_whitespace() || matches!(next, '{' | '}' | '"') {
                        break;
                    }
                    value.push(next);
                    chars.next();
                }
                tokens.push(KvToken::Str(value));
            }
        }
    }
    Ok(tokens)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum KvToken {
    Str(String),
    Open,
    Close,
}

fn collect_installations(
    steam_root: &Path,
    libraries: &[SteamLibrary],
    path_exists: impl Fn(&Path) -> bool,
) -> Vec<Cs2Installation> {
    let mut seen = HashSet::new();
    let mut out: Vec<(bool, Cs2Installation)> = Vec::new();
    let mut all: Vec<SteamLibrary> = Vec::with_capacity(libraries.len() + 1);
    // Some older VDF files omit the default library; try SteamPath first as well.
    all.push(SteamLibrary {
        path: steam_root.to_path_buf(),
        apps: Vec::new(),
    });
    all.extend_from_slice(libraries);
    for library in all {
        let key = library
            .path
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let root = library.path.join(CS2_RELATIVE_DIR);
        let csgo = root.join(CSGO_DIR);
        let replays = csgo.join(REPLAYS_DIR);
        if !path_exists(&root) || !path_exists(&csgo) || !path_exists(&replays) {
            continue;
        }
        let app_id = CS2_APP_ID.to_string();
        let listed_as_cs2 = library.apps.iter().any(|id| id == CS2_APP_ID);
        out.push((
            listed_as_cs2,
            Cs2Installation {
                root,
                replays,
                library: library.path.clone(),
                app_id,
            },
        ));
    }
    // A library listing app 730 in libraryfolders.vdf wins over stale directories in
    // other libraries; stable order is preserved within each group.
    out.sort_by_key(|(listed, _)| !*listed);
    out.into_iter()
        .map(|(_, installation)| installation)
        .collect()
}

fn normalize_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy().replace('/', "\\");
    let trimmed = text.trim_end_matches('\\');
    if trimmed.is_empty() {
        PathBuf::from(&text)
    } else if trimmed.len() == 2 && trimmed.ends_with(':') {
        PathBuf::from(format!("{trimmed}\\"))
    } else {
        PathBuf::from(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vdf(libraries: &[(&str, &[&str])]) -> String {
        let mut text = String::from("\"libraryfolders\"\n{\n");
        for (index, (path, apps)) in libraries.iter().enumerate() {
            text.push_str(&format!(
                "  \"{}\"\n  {{\n    \"path\" \"{}\"\n    \"label\" \"\"\n    \"apps\"\n    {{\n",
                index, path
            ));
            for app in *apps {
                text.push_str(&format!("      \"{app}\" \"1\"\n"));
            }
            text.push_str("    }\n  }\n");
        }
        text.push_str("}\n");
        text
    }

    fn injected(steam: &str, vdf_text: &str, roots: &[PathBuf]) -> InjectedSteamLocator {
        let mut paths = HashSet::new();
        for library in roots {
            let root = library.join(CS2_RELATIVE_DIR);
            paths.insert(root.clone());
            paths.insert(root.join(CSGO_DIR));
            paths.insert(root.join(CSGO_DIR).join(REPLAYS_DIR));
        }
        InjectedSteamLocator::from_vdf(steam, vdf_text, paths)
    }

    #[test]
    fn parse_registry_query_extracts_steampath() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\r\n    SteamPath    REG_SZ    C:\\Program Files (x86)\\Steam\r\n";
        assert_eq!(
            parse_reg_query_steam_path(output).as_deref(),
            Some("C:\\Program Files (x86)\\Steam")
        );
        assert!(parse_reg_query_steam_path("no value").is_none());
    }

    #[test]
    fn parses_current_vdf_with_apps_and_multiple_libraries() {
        let text = vdf(&[
            ("C:\\\\Program Files (x86)\\\\Steam", &["730", "570"]),
            ("D:\\\\SteamLibrary", &["730"]),
        ]);
        let libraries = parse_library_folders_vdf(&text).expect("current vdf");
        assert_eq!(libraries.len(), 2);
        assert_eq!(
            libraries[0].path,
            PathBuf::from("C:\\Program Files (x86)\\Steam")
        );
        assert_eq!(libraries[1].path, PathBuf::from("D:\\SteamLibrary"));
        assert_eq!(libraries[0].apps, vec!["730", "570"]);
    }

    #[test]
    fn parses_legacy_unquoted_and_deduplicates_libraries() {
        let text = r#"
            // legacy layout with unquoted key/value and duplicate path
            libraryfolders
            {
                "1" "D:\\SteamLibrary"
                "2" "E:/Games/Steam"
                "3" "D:\\SteamLibrary"
            }
        "#;
        let libraries = parse_library_folders_vdf(text).expect("legacy vdf");
        assert_eq!(libraries.len(), 2);
        assert_eq!(libraries[0].path, PathBuf::from("D:\\SteamLibrary"));
        assert_eq!(libraries[1].path, PathBuf::from("E:\\Games\\Steam"));
    }

    #[test]
    fn locates_cs2_in_non_default_drive_library() {
        let steam = "C:\\Program Files (x86)\\Steam";
        let default_library = PathBuf::from("C:\\SteamLibrary");
        let extra_library = PathBuf::from("D:\\Games\\SteamLibrary");
        let text = vdf(&[
            ("C:\\\\SteamLibrary", &["570"]),
            ("D:\\\\Games\\\\SteamLibrary", &["730"]),
        ]);
        let env = injected(steam, &text, &[default_library, extra_library.clone()]);
        let located = locate_cs2_with(&env).expect("non-default drive");
        assert_eq!(located.library, extra_library);
        assert_eq!(located.root, extra_library.join(CS2_RELATIVE_DIR));
        assert_eq!(
            located.replays,
            extra_library
                .join(CS2_RELATIVE_DIR)
                .join(CSGO_DIR)
                .join(REPLAYS_DIR)
        );
        assert_eq!(located.app_id, "730");
    }

    #[test]
    fn reports_missing_replays_and_missing_vdf_clearly() {
        let steam = "C:\\Steam";
        let text = vdf(&[("D:\\\\SteamLibrary", &["730"])]);
        let library = PathBuf::from("D:\\SteamLibrary");
        let root = library.join(CS2_RELATIVE_DIR);
        let mut env =
            InjectedSteamLocator::from_vdf(steam, text, [root.clone(), root.join(CSGO_DIR)]);
        let err = locate_cs2_with(&env).expect_err("replays missing");
        assert!(matches!(err, SteamLocateError::Cs2NotFound { .. }));
        env.library_folders_vdf = Err("access denied".into());
        let err = locate_cs2_with(&env).expect_err("vdf missing");
        assert!(matches!(err, SteamLocateError::LibraryFolders { .. }));
    }

    #[test]
    fn malformed_vdf_is_rejected() {
        assert!(parse_library_folders_vdf("\"libraryfolders\" { \"0\" {").is_err());
        assert!(parse_library_folders_vdf("\"other\" { }").is_err());
    }
    #[test]
    fn discovers_replay_dirs_from_all_libraries_deduplicates_and_ignores_missing() {
        let steam = "C:\\Program Files (x86)\\Steam";
        let default_library = PathBuf::from("C:\\SteamLibrary");
        let extra_library = PathBuf::from("D:\\SteamLibrary");
        let missing_library = PathBuf::from("E:\\SteamLibrary");
        let text = vdf(&[
            ("C:\\\\SteamLibrary", &["730"]),
            ("D:\\\\SteamLibrary", &["730"]),
            ("E:\\\\SteamLibrary", &["730"]),
        ]);
        let mut env = injected(
            steam,
            &text,
            &[default_library.clone(), extra_library.clone()],
        );
        let dirs = discover_replay_dirs_with(&env);
        assert_eq!(dirs.len(), 2);
        assert_eq!(
            dirs[0],
            default_library
                .join(CS2_RELATIVE_DIR)
                .join(CSGO_DIR)
                .join(REPLAYS_DIR)
        );
        assert_eq!(
            dirs[1],
            extra_library
                .join(CS2_RELATIVE_DIR)
                .join(CSGO_DIR)
                .join(REPLAYS_DIR)
        );
        assert!(dirs.iter().all(|p| !p.starts_with(&missing_library)));
        // Duplicate library entries and the implicit Steam root must not duplicate output.
        let duplicate = vdf(&[
            ("D:\\\\SteamLibrary", &["730"]),
            ("D:\\\\SteamLibrary", &["730"]),
        ]);
        env = injected(steam, &duplicate, std::slice::from_ref(&extra_library));
        let deduped = discover_replay_dirs_with(&env);
        assert_eq!(deduped.len(), 1);
        assert_eq!(
            deduped[0],
            extra_library
                .join(CS2_RELATIVE_DIR)
                .join(CSGO_DIR)
                .join(REPLAYS_DIR)
        );
    }

    #[test]
    fn normalize_path_preserves_windows_drive_root() {
        assert_eq!(normalize_path(Path::new(r"D:\")), PathBuf::from(r"D:\"));
        assert_eq!(normalize_path(Path::new("D:/")), PathBuf::from(r"D:\"));
        assert_eq!(
            normalize_path(Path::new(r"D:\Steam\")),
            PathBuf::from(r"D:\Steam")
        );
    }

    #[test]
    fn replay_discovery_returns_empty_on_missing_registry_or_vdf() {
        let mut env = InjectedSteamLocator::from_vdf("C:\\Steam", "", HashSet::new());
        env.steam_path = Err("not installed".into());
        assert!(discover_replay_dirs_with(&env).is_empty());
        let mut env = InjectedSteamLocator::from_vdf("C:\\Steam", "", HashSet::new());
        env.library_folders_vdf = Err("missing".into());
        assert!(discover_replay_dirs_with(&env).is_empty());
    }
}
