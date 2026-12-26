//! Content-addressed bookmarks and notes for demos.
//!
//! Notes live under `%LOCALAPPDATA%\DemoSight\notes\<blake3-hash>.json` by default. Tests
//! inject a temporary root and never touch the real user notes directory. Demo bytes are only
//! read for hashing; the source file/directory is never modified.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const NOTES_SCHEMA_VERSION: u32 = 1;
pub const HASH_CHUNK_SIZE: usize = 64 * 1024;
pub const MAX_NOTE_TEXT_CHARS: usize = 4000;
pub const MAX_TAG_CHARS: usize = 48;
pub const MAX_TAGS_PER_NOTE: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: String,
    pub tick: i32,
    pub time_seconds: f64,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Who was being watched, as `PlayerId::display_key`. Notes from older versions have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<String>,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesFile {
    pub schema_version: u32,
    pub demo_hash: String,
    pub path_hint: String,
    pub map_name: String,
    pub bookmarks: Vec<Bookmark>,
}

impl Default for NotesFile {
    fn default() -> Self {
        Self {
            schema_version: NOTES_SCHEMA_VERSION,
            demo_hash: String::new(),
            path_hint: String::new(),
            map_name: String::new(),
            bookmarks: Vec::new(),
        }
    }
}

impl NotesFile {
    pub fn new(demo_hash: impl Into<String>) -> Self {
        Self {
            schema_version: NOTES_SCHEMA_VERSION,
            demo_hash: demo_hash.into(),
            path_hint: String::new(),
            map_name: String::new(),
            bookmarks: Vec::new(),
        }
    }

    pub fn bookmarks_sorted_by_tick(&self) -> Vec<&Bookmark> {
        let mut bookmarks: Vec<&Bookmark> = self.bookmarks.iter().collect();
        bookmarks.sort_by(|a, b| {
            a.tick
                .cmp(&b.tick)
                .then_with(|| a.created_at_unix_ms.cmp(&b.created_at_unix_ms))
                .then_with(|| a.id.cmp(&b.id))
        });
        bookmarks
    }

    /// Add a bookmark after normalizing text/tags. Empty text is allowed only when tags exist.
    pub fn add_bookmark(
        &mut self,
        id: impl Into<String>,
        tick: i32,
        time_seconds: f64,
        text: &str,
        tags: &[String],
        now_unix_ms: u64,
    ) -> Result<usize, NotesError> {
        let normalized_text = normalize_note_text(text)?;
        let normalized_tags = normalize_tags(tags);
        if normalized_text.is_empty() && normalized_tags.is_empty() {
            return Err(NotesError::EmptyBookmark);
        }
        if time_seconds.is_nan() {
            return Err(NotesError::InvalidTime);
        }
        let bookmark = Bookmark {
            id: id.into(),
            tick,
            time_seconds,
            text: normalized_text,
            tags: normalized_tags,
            player: None,
            created_at_unix_ms: now_unix_ms,
            updated_at_unix_ms: now_unix_ms,
        };
        self.bookmarks.push(bookmark);
        Ok(self.bookmarks.len() - 1)
    }

    pub fn update_bookmark(
        &mut self,
        id: &str,
        text: &str,
        tags: &[String],
        now_unix_ms: u64,
    ) -> Result<(), NotesError> {
        let normalized_text = normalize_note_text(text)?;
        let normalized_tags = normalize_tags(tags);
        if normalized_text.is_empty() && normalized_tags.is_empty() {
            return Err(NotesError::EmptyBookmark);
        }
        let Some(bookmark) = self.bookmarks.iter_mut().find(|bookmark| bookmark.id == id) else {
            return Err(NotesError::BookmarkNotFound);
        };
        bookmark.text = normalized_text;
        bookmark.tags = normalized_tags;
        bookmark.updated_at_unix_ms = now_unix_ms;
        Ok(())
    }

    pub fn remove_bookmark(&mut self, id: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|bookmark| bookmark.id != id);
        self.bookmarks.len() != before
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesError {
    Io(String),
    InvalidHash,
    EmptyBookmark,
    InvalidTime,
    BookmarkNotFound,
    FutureVersion(u32),
}

impl std::fmt::Display for NotesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(detail) => write!(f, "笔记文件读写失败：{detail}"),
            Self::InvalidHash => f.write_str("demo 哈希无效（需要 64 位小写十六进制 BLAKE3）"),
            Self::EmptyBookmark => f.write_str("书签至少需要文字或一个标签"),
            Self::InvalidTime => f.write_str("书签时间无效"),
            Self::BookmarkNotFound => f.write_str("找不到要修改的书签"),
            Self::FutureVersion(version) => {
                write!(
                    f,
                    "笔记文件来自更新版本（schema_version={version}），原文件已保留"
                )
            }
        }
    }
}

impl std::error::Error for NotesError {}

pub fn normalize_note_text(text: &str) -> Result<String, NotesError> {
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string();
    if normalized.chars().count() > MAX_NOTE_TEXT_CHARS {
        return Err(NotesError::Io(format!(
            "笔记文字超过上限 {MAX_NOTE_TEXT_CHARS} 字符"
        )));
    }
    Ok(normalized)
}

/// Split tags on commas, Chinese commas, semicolons and whitespace; trim, dedupe and cap.
pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in tags {
        for part in
            raw.split(|c: char| c == ',' || c == '，' || c == ';' || c == '；' || c.is_whitespace())
        {
            let trimmed = part.trim().trim_start_matches('#').trim();
            if trimmed.is_empty() {
                continue;
            }
            let capped: String = trimmed.chars().take(MAX_TAG_CHARS).collect();
            let key = capped.to_lowercase();
            if seen.insert(key) {
                out.push(capped);
                if out.len() >= MAX_TAGS_PER_NOTE {
                    return out;
                }
            }
        }
    }
    out
}

pub fn parse_tags_input(input: &str) -> Vec<String> {
    normalize_tags(&[input.to_string()])
}

/// A valid content hash is exactly 64 lowercase hexadecimal characters.
pub fn is_valid_demo_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Stream a file through BLAKE3 in 64 KiB chunks without loading it into memory.
pub fn hash_demo_file(path: &Path) -> Result<String, NotesError> {
    let mut file = std::fs::File::open(path).map_err(|e| NotesError::Io(e.to_string()))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; HASH_CHUNK_SIZE];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| NotesError::Io(e.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Hash an in-memory slice using the same chunked update semantics (for deterministic tests).
pub fn hash_demo_bytes(bytes: &[u8]) -> String {
    let mut hasher = blake3::Hasher::new();
    for chunk in bytes.chunks(HASH_CHUNK_SIZE) {
        hasher.update(chunk);
    }
    hasher.finalize().to_hex().to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotesLoad {
    pub notes: NotesFile,
    pub exists: bool,
    pub future_version: bool,
    pub diagnostic: Option<String>,
    pub preserved_original: Option<String>,
}

pub fn load_notes_text(hash: &str, text: &str) -> NotesLoad {
    if !is_valid_demo_hash(hash) {
        return NotesLoad {
            notes: NotesFile::new(hash),
            exists: false,
            future_version: false,
            diagnostic: Some(NotesError::InvalidHash.to_string()),
            preserved_original: None,
        };
    }
    let trimmed = text.trim_start_matches('\u{feff}');
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(error) => {
            return NotesLoad {
                notes: NotesFile::new(hash),
                exists: true,
                future_version: false,
                diagnostic: Some(format!("笔记文件损坏，已使用空笔记且不覆盖原文件：{error}")),
                preserved_original: Some(trimmed.to_string()),
            };
        }
    };
    let version = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if version > u64::from(NOTES_SCHEMA_VERSION) {
        return NotesLoad {
            notes: NotesFile::new(hash),
            exists: true,
            future_version: true,
            diagnostic: Some(format!(
                "笔记文件来自更新版本（schema_version={version}，当前支持 {NOTES_SCHEMA_VERSION}），已保留原文件"
            )),
            preserved_original: Some(trimmed.to_string()),
        };
    }
    match serde_json::from_str::<NotesFile>(trimmed) {
        Ok(mut notes) => {
            notes.schema_version = NOTES_SCHEMA_VERSION;
            if notes.demo_hash.is_empty() {
                notes.demo_hash = hash.to_string();
            }
            // Keep tags normalized and deterministic even for hand-edited files.
            for bookmark in &mut notes.bookmarks {
                bookmark.tags = normalize_tags(&bookmark.tags);
            }
            NotesLoad {
                notes,
                exists: true,
                future_version: false,
                diagnostic: None,
                preserved_original: None,
            }
        }
        Err(error) => NotesLoad {
            notes: NotesFile::new(hash),
            exists: true,
            future_version: false,
            diagnostic: Some(format!(
                "笔记文件格式不合法，已使用空笔记且不覆盖原文件：{error}"
            )),
            preserved_original: Some(trimmed.to_string()),
        },
    }
}

/// Notes storage rooted at an injectable directory. Production uses `demosight_platform::notes_dir()`.
#[derive(Debug, Clone)]
pub struct NotesStore {
    root: PathBuf,
}

impl NotesStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn production() -> Self {
        Self::new(demosight_platform::notes_dir())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path_for_hash(&self, hash: &str) -> Result<PathBuf, NotesError> {
        if !is_valid_demo_hash(hash) {
            return Err(NotesError::InvalidHash);
        }
        Ok(self.root.join(format!("{hash}.json")))
    }

    pub fn load(&self, hash: &str) -> NotesLoad {
        let Ok(path) = self.path_for_hash(hash) else {
            return NotesLoad {
                notes: NotesFile::new(hash),
                exists: false,
                future_version: false,
                diagnostic: Some(NotesError::InvalidHash.to_string()),
                preserved_original: None,
            };
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => load_notes_text(hash, &text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => NotesLoad {
                notes: NotesFile::new(hash),
                exists: false,
                future_version: false,
                diagnostic: None,
                preserved_original: None,
            },
            Err(error) => NotesLoad {
                notes: NotesFile::new(hash),
                exists: true,
                future_version: false,
                diagnostic: Some(format!("无法读取笔记文件 {}：{error}", path.display())),
                preserved_original: None,
            },
        }
    }

    pub fn save(&self, notes: &NotesFile) -> Result<PathBuf, NotesError> {
        if !is_valid_demo_hash(&notes.demo_hash) {
            return Err(NotesError::InvalidHash);
        }
        let path = self.path_for_hash(&notes.demo_hash)?;
        // Never downgrade/overwrite a corrupt or future-version file on disk.
        let existing = self.load(&notes.demo_hash);
        if existing.exists && (existing.future_version || existing.diagnostic.is_some()) {
            return Err(NotesError::FutureVersion(if existing.future_version {
                NOTES_SCHEMA_VERSION + 1
            } else {
                NOTES_SCHEMA_VERSION
            }));
        }
        let mut to_save = notes.clone();
        to_save.schema_version = NOTES_SCHEMA_VERSION;
        let bytes =
            serde_json::to_vec_pretty(&to_save).map_err(|e| NotesError::Io(e.to_string()))?;
        demosight_platform::atomic_write(&path, &bytes)
            .map_err(|e| NotesError::Io(e.to_string()))?;
        Ok(path)
    }
}

/// Unix epoch milliseconds helper used by the app and tests.
pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("demosight-b1-notes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hash_matches_blake3_test_vector_and_chunk_boundaries() {
        assert_eq!(
            hash_demo_bytes(b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
        assert_eq!(
            hash_demo_bytes(b"abc"),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        let mut bytes = vec![0u8; HASH_CHUNK_SIZE * 2 + 17];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        let from_memory = hash_demo_bytes(&bytes);
        let root = temp_root("hash");
        let path = root.join("sample.dem");
        std::fs::write(&path, &bytes).unwrap();
        let from_file = hash_demo_file(&path).unwrap();
        assert_eq!(from_file, from_memory);
        assert!(is_valid_demo_hash(&from_file));
        bytes[0] ^= 1;
        assert_ne!(hash_demo_bytes(&bytes), from_memory);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn note_save_drop_reload_roundtrip_preserves_text_tags_and_timeline_order() {
        let root = temp_root("roundtrip");
        let hash = hash_demo_bytes(b"demo-content");
        let store = NotesStore::new(&root);
        let mut notes = NotesFile::new(&hash);
        notes.path_hint = "C:/demos/a.dem".into();
        notes.map_name = "de_mirage".into();
        notes
            .add_bookmark(
                "b2",
                900,
                14.0625,
                "  smoke lineup  ",
                &["smoke, T".into()],
                200,
            )
            .unwrap();
        notes
            .add_bookmark("b1", 120, 1.875, "entry", &["entry".into()], 100)
            .unwrap();
        let saved_path = store.save(&notes).unwrap();
        assert_eq!(saved_path, root.join(format!("{hash}.json")));
        drop(notes);
        drop(store);
        let store = NotesStore::new(&root);
        let loaded = store.load(&hash);
        assert!(loaded.exists);
        assert!(loaded.diagnostic.is_none());
        assert_eq!(loaded.notes.bookmarks.len(), 2);
        assert_eq!(loaded.notes.bookmarks[0].text, "smoke lineup");
        assert_eq!(loaded.notes.bookmarks[1].text, "entry");
        assert_eq!(loaded.notes.bookmarks[0].tags, vec!["smoke", "T"]);
        let sorted = loaded.notes.bookmarks_sorted_by_tick();
        assert_eq!(sorted[0].tick, 120);
        assert_eq!(sorted[1].tick, 900);
        assert_eq!(sorted[0].tags, vec!["entry"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn text_and_tag_normalization_and_limits() {
        assert_eq!(
            normalize_note_text("  line1\r\nline2  ").unwrap(),
            "line1\nline2"
        );
        let tags = normalize_tags(&[" #Smoke, entry ".into(), "smoke；T  entry".into()]);
        assert_eq!(tags, vec!["Smoke", "entry", "T"]);
        let too_long = "x".repeat(MAX_NOTE_TEXT_CHARS + 1);
        assert!(normalize_note_text(&too_long).is_err());
        let mut notes = NotesFile::new(hash_demo_bytes(b"x"));
        assert_eq!(
            notes.add_bookmark("a", 1, 0.0, "  ", &[], 1),
            Err(NotesError::EmptyBookmark)
        );
        assert_eq!(
            notes.update_bookmark("missing", "x", &[], 1),
            Err(NotesError::BookmarkNotFound)
        );
        notes.add_bookmark("b", 1, 0.0, "ok", &[], 1).unwrap();
        assert!(
            notes
                .update_bookmark("b", "changed", &["tag".into()], 2)
                .is_ok()
        );
        assert_eq!(notes.bookmarks[0].text, "changed");
        assert_eq!(notes.bookmarks[0].updated_at_unix_ms, 2);
        assert!(notes.remove_bookmark("b"));
        assert!(!notes.remove_bookmark("b"));
    }

    #[test]
    fn corrupt_future_and_invalid_hash_are_safe() {
        let root = temp_root("corrupt");
        let hash = hash_demo_bytes(b"corrupt-me");
        let store = NotesStore::new(&root);
        let path = store.path_for_hash(&hash).unwrap();
        std::fs::write(&path, "{ broken").unwrap();
        let corrupt = store.load(&hash);
        assert!(corrupt.exists);
        assert!(corrupt.diagnostic.is_some());
        assert!(corrupt.notes.bookmarks.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");

        std::fs::write(&path, r#"{"schema_version":99,"demo_hash":"future"}"#).unwrap();
        let future = store.load(&hash);
        assert!(future.future_version);
        assert!(future.diagnostic.is_some());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"schema_version":99,"demo_hash":"future"}"#
        );
        assert!(
            store.save(&future.notes).is_err(),
            "future notes must not overwrite"
        );
        // A version larger than u32 must not wrap around to an old, loadable version.
        let raw = r#"{"schema_version":4294967296,"demo_hash":"future"}"#;
        std::fs::write(&path, raw).unwrap();
        let huge = store.load(&hash);
        assert!(huge.future_version);
        assert!(huge.diagnostic.is_some());
        assert!(store.save(&huge.notes).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        assert!(matches!(
            store.path_for_hash("../evil"),
            Err(NotesError::InvalidHash)
        ));
        assert!(matches!(
            store.path_for_hash("ABC"),
            Err(NotesError::InvalidHash)
        ));
        assert!(
            NotesStore::new(&root)
                .load("not-a-hash")
                .diagnostic
                .is_some()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Five ways a notes file can be broken. Each one must come back as empty notes with a
    /// diagnostic, must not panic, and the file on disk must stay exactly as it was, even if
    /// the empty notes are handed back to `save`.
    #[test]
    fn five_kinds_of_damage_leave_notes_unreadable_but_untouched() {
        let root = temp_root("damage");
        let hash = hash_demo_bytes(b"damage-matrix");
        let store = NotesStore::new(&root);
        let path = store.path_for_hash(&hash).unwrap();
        let mut good = NotesFile::new(&hash);
        good.map_name = "de_mirage".into();
        good.add_bookmark("b1", 120, 1.875, "entry smoke", &["entry".into()], 100)
            .unwrap();
        good.add_bookmark("b2", 900, 14.0625, "rotate B", &[], 200)
            .unwrap();
        let whole = serde_json::to_vec_pretty(&good).unwrap();

        let mut middle = whole.clone();
        let at = middle.len() / 2;
        for byte in &mut middle[at..at + 16] {
            *byte ^= 0xFF;
        }
        let text = String::from_utf8(whole.clone()).unwrap();
        let version = "\"schema_version\": 1";
        let start = text.find(version).expect("version is written");
        let mut future = whole.clone();
        future.splice(
            start..start + version.len(),
            "\"schema_version\": 9999".bytes(),
        );

        let cases: [(&str, Vec<u8>); 5] = [
            ("empty", Vec::new()),
            ("half", whole[..whole.len() / 2].to_vec()),
            ("middle", middle),
            ("future", future),
            (
                "random",
                "只是随手写下的一段文字，不是笔记文件".as_bytes().to_vec(),
            ),
        ];
        for (name, bytes) in &cases {
            std::fs::write(&path, bytes).unwrap();
            let loaded = store.load(&hash);
            assert!(loaded.exists, "{name}: the file is there");
            assert!(loaded.diagnostic.is_some(), "{name}: says what is wrong");
            assert!(
                loaded.notes.bookmarks.is_empty(),
                "{name}: no half-read notes"
            );
            assert_eq!(
                loaded.future_version,
                *name == "future",
                "{name}: only the newer version waits"
            );
            assert_eq!(
                &std::fs::read(&path).unwrap(),
                bytes,
                "{name}: loading leaves the file alone"
            );
            assert!(
                store.save(&loaded.notes).is_err(),
                "{name}: saving the empty notes must not overwrite the file"
            );
            assert_eq!(
                &std::fs::read(&path).unwrap(),
                bytes,
                "{name}: still untouched after a refused save"
            );
            let direct = load_notes_text(&hash, &String::from_utf8_lossy(bytes));
            assert!(
                direct.diagnostic.is_some(),
                "{name}: same answer from the text"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
