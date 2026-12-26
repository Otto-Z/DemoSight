//! Versioned, integrity-checked disk cache for parsed TickStore documents.

use crate::events::BuiltEvents;
use crate::hudstore::{HudPlayerMatchStats, HudStore};
use crate::tickstore::{BuildDiagnostics, TickStore};
use bincode::Options as _;
use demosight_domain::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CACHE_FORMAT_VERSION: u32 = 12;
pub const CACHE_MAGIC: &[u8; 8] = b"DSCACH01";
pub const PREFIX_HASH_LIMIT: usize = 1024 * 1024;
pub const MAX_PAYLOAD_BYTES: u64 = 1_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    pub format_version: u32,
    pub file_size: u64,
    pub modified_ticks: u128,
    pub prefix_blake3: [u8; 32],
}

/// Location and source fingerprint for C1 analysis sidecar files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisCacheContext {
    pub dir: PathBuf,
    pub source: CacheKey,
    pub source_path: PathBuf,
}

impl CacheOptions {
    pub fn cache_dir(&self) -> Option<PathBuf> {
        if !self.enabled {
            return None;
        }
        if let Some(dir) = &self.dir {
            return Some(dir.clone());
        }
        Some(default_cache_dir())
    }

    pub fn analysis_context(
        &self,
        source_path: &Path,
    ) -> std::io::Result<Option<AnalysisCacheContext>> {
        let Some(dir) = self.cache_dir() else {
            return Ok(None);
        };
        let source = CacheKey::from_source(source_path, self.format_version)?;
        Ok(Some(AnalysisCacheContext {
            dir,
            source,
            source_path: source_path.to_path_buf(),
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheStatus {
    Miss,
    Hit,
    CorruptRebuilt,
    Disabled,
}

#[derive(Debug, Clone)]
pub struct CacheOptions {
    pub enabled: bool,
    pub dir: Option<PathBuf>,
    pub format_version: u32,
    pub memory_budget_bytes: usize,
}

impl Default for CacheOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: None,
            format_version: CACHE_FORMAT_VERSION,
            memory_budget_bytes: crate::tickstore::TICKSTORE_MEMORY_BUDGET_BYTES,
        }
    }
}

impl CacheOptions {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    pub fn with_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            ..Self::default()
        }
    }
}

impl CacheKey {
    pub fn from_source(path: &Path, format_version: u32) -> std::io::Result<Self> {
        let metadata = fs::metadata(path)?;
        let modified_ticks = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut file = File::open(path)?;
        let mut prefix = vec![0u8; PREFIX_HASH_LIMIT.min(metadata.len() as usize)];
        file.read_exact(&mut prefix)?;
        let hash = *blake3::hash(&prefix).as_bytes();
        Ok(Self {
            format_version,
            file_size: metadata.len(),
            modified_ticks,
            prefix_blake3: hash,
        })
    }

    pub fn filename(&self) -> String {
        format!(
            "{}-{}-{}-{}.dscache",
            self.format_version,
            self.file_size,
            self.modified_ticks,
            hex(&self.prefix_blake3)
        )
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedDocument {
    pub summary: DemoSummary,
    pub events: BuiltEvents,
    pub rounds: Vec<RoundInfo>,
    pub players: Vec<PlayerInfo>,
    pub smokes: Vec<SmokeRecord>,
    pub fires: Vec<FireRecord>,
    pub grenades: Vec<GrenadeSample>,
    pub tick_store: TickStore,
    pub hud_store: HudStore,
    pub hud_scoreboard: Vec<HudPlayerMatchStats>,
    pub diagnostics: Vec<Diagnostic>,
    pub build_diagnostics: BuildDiagnostics,
    pub event_counts: BTreeMap<String, usize>,
}

#[derive(Debug, PartialEq)]
pub enum CacheLoad {
    Hit(Box<CachedDocument>),
    Miss,
    CorruptRebuilt,
}

/// Wire representation of `DemoEvent` for bincode. `serde_json::Value` uses
/// `deserialize_any`, which bincode rejects; JSON text preserves every event's
/// diagnostics and values without changing the in-memory domain type.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireDemoEvent {
    tick: demosight_domain::Tick,
    kind: demosight_domain::EventKind,
    raw_name: String,
    actor: Option<demosight_domain::PlayerId>,
    actor_name: Option<String>,
    target: Option<demosight_domain::PlayerId>,
    target_name: Option<String>,
    position: Option<demosight_domain::WorldPoint>,
    target_position: Option<demosight_domain::WorldPoint>,
    weapon: Option<String>,
    description: String,
    round: Option<i32>,
    duration_ticks: Option<i32>,
    extra_json: String,
}

impl WireDemoEvent {
    fn from_event(event: &DemoEvent) -> Self {
        Self {
            tick: event.tick,
            kind: event.kind,
            raw_name: event.raw_name.clone(),
            actor: event.actor.clone(),
            actor_name: event.actor_name.clone(),
            target: event.target.clone(),
            target_name: event.target_name.clone(),
            position: event.position,
            target_position: event.target_position,
            weapon: event.weapon.clone(),
            description: event.description.clone(),
            round: event.round,
            duration_ticks: event.duration_ticks,
            extra_json: serde_json::to_string(&event.extra).unwrap_or_else(|_| "null".to_string()),
        }
    }
    fn into_event(self) -> Result<DemoEvent, String> {
        let extra = serde_json::from_str(&self.extra_json).map_err(|e| e.to_string())?;
        Ok(DemoEvent {
            tick: self.tick,
            kind: self.kind,
            raw_name: self.raw_name,
            actor: self.actor,
            actor_name: self.actor_name,
            target: self.target,
            target_name: self.target_name,
            position: self.position,
            target_position: self.target_position,
            weapon: self.weapon,
            description: self.description,
            round: self.round,
            duration_ticks: self.duration_ticks,
            extra,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireBuiltEvents {
    events: Vec<WireDemoEvent>,
    kills: Vec<WireDemoEvent>,
    damages: Vec<WireDemoEvent>,
    shots: Vec<WireDemoEvent>,
    bombs: Vec<WireDemoEvent>,
    blinds: Vec<WireDemoEvent>,
    scoreboard: Vec<PlayerMatchStats>,
    duplicate_counts: BTreeMap<crate::events::EventOwner, usize>,
}

impl WireBuiltEvents {
    fn into_built(self) -> Result<BuiltEvents, String> {
        fn unmap(v: Vec<WireDemoEvent>) -> Result<Vec<DemoEvent>, String> {
            v.into_iter().map(WireDemoEvent::into_event).collect()
        }
        Ok(BuiltEvents {
            events: unmap(self.events)?,
            kills: unmap(self.kills)?,
            damages: unmap(self.damages)?,
            shots: unmap(self.shots)?,
            bombs: unmap(self.bombs)?,
            blinds: unmap(self.blinds)?,
            scoreboard: self.scoreboard,
            duplicate_counts: self.duplicate_counts,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireCachedDocument {
    summary: DemoSummary,
    events: WireBuiltEvents,
    rounds: Vec<RoundInfo>,
    players: Vec<PlayerInfo>,
    smokes: Vec<SmokeRecord>,
    fires: Vec<FireRecord>,
    grenades: Vec<GrenadeSample>,
    tick_store: TickStore,
    hud_store: HudStore,
    hud_scoreboard: Vec<HudPlayerMatchStats>,
    diagnostics: Vec<Diagnostic>,
    build_diagnostics: BuildDiagnostics,
    event_counts: BTreeMap<String, usize>,
}

impl WireCachedDocument {
    fn into_doc(self) -> Result<CachedDocument, String> {
        Ok(CachedDocument {
            summary: self.summary,
            events: self.events.into_built()?,
            rounds: self.rounds,
            players: self.players,
            smokes: self.smokes,
            fires: self.fires,
            grenades: self.grenades,
            tick_store: self.tick_store,
            hud_store: self.hud_store,
            hud_scoreboard: self.hud_scoreboard,
            diagnostics: self.diagnostics,
            build_diagnostics: self.build_diagnostics,
            event_counts: self.event_counts,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
struct WireBuiltEventsRef<'a> {
    events: Vec<WireDemoEvent>,
    kills: Vec<WireDemoEvent>,
    damages: Vec<WireDemoEvent>,
    shots: Vec<WireDemoEvent>,
    bombs: Vec<WireDemoEvent>,
    blinds: Vec<WireDemoEvent>,
    scoreboard: &'a [PlayerMatchStats],
    duplicate_counts: &'a BTreeMap<crate::events::EventOwner, usize>,
}

impl<'a> WireBuiltEventsRef<'a> {
    fn from_built(b: &'a BuiltEvents) -> Self {
        fn map(v: &[DemoEvent]) -> Vec<WireDemoEvent> {
            v.iter().map(WireDemoEvent::from_event).collect()
        }
        Self {
            events: map(&b.events),
            kills: map(&b.kills),
            damages: map(&b.damages),
            shots: map(&b.shots),
            bombs: map(&b.bombs),
            blinds: map(&b.blinds),
            scoreboard: &b.scoreboard,
            duplicate_counts: &b.duplicate_counts,
        }
    }
}

pub struct CachedDocumentRef<'a> {
    pub summary: &'a DemoSummary,
    pub events: &'a BuiltEvents,
    pub rounds: &'a [RoundInfo],
    pub players: &'a [PlayerInfo],
    pub smokes: &'a [SmokeRecord],
    pub fires: &'a [FireRecord],
    pub grenades: &'a [GrenadeSample],
    pub tick_store: &'a TickStore,
    pub hud_store: &'a HudStore,
    pub hud_scoreboard: &'a [HudPlayerMatchStats],
    pub diagnostics: &'a [Diagnostic],
    pub build_diagnostics: &'a BuildDiagnostics,
    pub event_counts: &'a BTreeMap<String, usize>,
}

#[derive(Serialize)]
struct WireCachedDocumentRef<'a> {
    summary: &'a DemoSummary,
    events: WireBuiltEventsRef<'a>,
    rounds: &'a [RoundInfo],
    players: &'a [PlayerInfo],
    smokes: &'a [SmokeRecord],
    fires: &'a [FireRecord],
    grenades: &'a [GrenadeSample],
    tick_store: &'a TickStore,
    hud_store: &'a HudStore,
    hud_scoreboard: &'a [HudPlayerMatchStats],
    diagnostics: &'a [Diagnostic],
    build_diagnostics: &'a BuildDiagnostics,
    event_counts: &'a BTreeMap<String, usize>,
}

/// Serialize into a fixed binary header + zstd-compressed bincode payload.
pub fn encode_cache(key: &CacheKey, payload: &CachedDocument) -> std::io::Result<Vec<u8>> {
    encode_cache_ref(
        key,
        CachedDocumentRef {
            summary: &payload.summary,
            events: &payload.events,
            rounds: &payload.rounds,
            players: &payload.players,
            smokes: &payload.smokes,
            fires: &payload.fires,
            grenades: &payload.grenades,
            tick_store: &payload.tick_store,
            hud_store: &payload.hud_store,
            hud_scoreboard: &payload.hud_scoreboard,
            diagnostics: &payload.diagnostics,
            build_diagnostics: &payload.build_diagnostics,
            event_counts: &payload.event_counts,
        },
    )
}

/// Serialize a borrowed document into a fixed binary header + zstd-compressed bincode payload
/// without cloning `TickStore` or `HudStore`.
pub fn encode_cache_ref(
    key: &CacheKey,
    payload: CachedDocumentRef<'_>,
) -> std::io::Result<Vec<u8>> {
    let wire = WireCachedDocumentRef {
        summary: payload.summary,
        events: WireBuiltEventsRef::from_built(payload.events),
        rounds: payload.rounds,
        players: payload.players,
        smokes: payload.smokes,
        fires: payload.fires,
        grenades: payload.grenades,
        tick_store: payload.tick_store,
        hud_store: payload.hud_store,
        hud_scoreboard: payload.hud_scoreboard,
        diagnostics: payload.diagnostics,
        build_diagnostics: payload.build_diagnostics,
        event_counts: payload.event_counts,
    };
    let serialized = bincode::DefaultOptions::new()
        .with_limit(MAX_PAYLOAD_BYTES)
        .reject_trailing_bytes()
        .serialize(&wire)
        .map_err(other_io)?;
    let payload_hash = *blake3::hash(&serialized).as_bytes();
    let compressed = zstd::stream::encode_all(serialized.as_slice(), 3).map_err(other_io)?;
    let header_len = 8 + 4 + 8 + 16 + 32 + 8 + 32;
    let mut out = Vec::with_capacity(header_len + compressed.len());
    out.extend_from_slice(CACHE_MAGIC);
    push_u32(&mut out, key.format_version);
    push_u64(&mut out, key.file_size);
    out.extend_from_slice(&key.modified_ticks.to_le_bytes());
    out.extend_from_slice(&key.prefix_blake3);
    push_u64(&mut out, serialized.len() as u64);
    out.extend_from_slice(&payload_hash);
    out.extend_from_slice(&compressed);
    Ok(out)
}

pub fn decode_cache(key: &CacheKey, bytes: &[u8]) -> Result<CachedDocument, String> {
    let header_len = 8 + 4 + 8 + 16 + 32 + 8 + 32;
    if bytes.len() < header_len {
        return Err("cache header too short".into());
    }
    if &bytes[0..8] != CACHE_MAGIC {
        return Err("cache magic mismatch".into());
    }
    let mut cursor = 8usize;
    let version = read_u32(bytes, &mut cursor).ok_or("cache version truncated")?;
    if version != key.format_version {
        return Err(format!(
            "cache format version {} != requested {}",
            version, key.format_version
        ));
    }
    let file_size = read_u64(bytes, &mut cursor).ok_or("cache file size truncated")?;
    if file_size != key.file_size {
        return Err("cache source size changed".into());
    }
    let modified = read_u128(bytes, &mut cursor).ok_or("cache modified time truncated")?;
    if modified != key.modified_ticks {
        return Err("cache source modified time changed".into());
    }
    let prefix = bytes
        .get(cursor..cursor + 32)
        .ok_or("cache prefix hash truncated")?;
    if prefix != key.prefix_blake3 {
        return Err("cache prefix hash changed".into());
    }
    cursor += 32;
    let expected_len = read_u64(bytes, &mut cursor).ok_or("cache payload length truncated")?;
    if expected_len > MAX_PAYLOAD_BYTES {
        return Err("cache payload length exceeds limit".into());
    }
    let expected_hash = bytes
        .get(cursor..cursor + 32)
        .ok_or("cache checksum truncated")?;
    cursor += 32;
    let compressed = &bytes[cursor..];
    let decompressed = zstd::stream::decode_all(compressed).map_err(|e| e.to_string())?;
    if decompressed.len() as u64 != expected_len {
        return Err("cache payload length mismatch".into());
    }
    if blake3::hash(&decompressed).as_bytes() != expected_hash {
        return Err("cache payload checksum mismatch".into());
    }
    let wire: WireCachedDocument = bincode::DefaultOptions::new()
        .with_limit(MAX_PAYLOAD_BYTES)
        .reject_trailing_bytes()
        .deserialize(&decompressed)
        .map_err(|e| format!("cache bincode invalid: {e}"))?;
    let payload = wire.into_doc()?;
    payload
        .tick_store
        .validate()
        .map_err(|e| format!("cache TickStore invalid: {e}"))?;
    payload
        .hud_store
        .validate()
        .map_err(|e| format!("cache HudStore invalid: {e}"))?;
    Ok(payload)
}

fn other_io(error: impl ToString) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let slice = bytes.get(*cursor..*cursor + 4)?;
    *cursor += 4;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

fn read_u64(bytes: &[u8], cursor: &mut usize) -> Option<u64> {
    let slice = bytes.get(*cursor..*cursor + 8)?;
    *cursor += 8;
    Some(u64::from_le_bytes(slice.try_into().ok()?))
}

fn read_u128(bytes: &[u8], cursor: &mut usize) -> Option<u128> {
    let slice = bytes.get(*cursor..*cursor + 16)?;
    *cursor += 16;
    Some(u128::from_le_bytes(slice.try_into().ok()?))
}

pub fn default_cache_dir() -> PathBuf {
    demosight_platform::app_data_dir().join("demos")
}

fn cache_path(options: &CacheOptions, key: &CacheKey) -> PathBuf {
    options
        .dir
        .clone()
        .unwrap_or_else(default_cache_dir)
        .join(key.filename())
}

fn delete_corrupt(path: &Path) -> Option<String> {
    match fs::remove_file(path) {
        Ok(()) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(format!(
            "cannot delete corrupt cache {}: {error}",
            path.display()
        )),
    }
}

pub fn load_cache(
    options: &CacheOptions,
    _path: &Path,
    key: &CacheKey,
) -> (CacheLoad, Option<String>) {
    if !options.enabled {
        return (CacheLoad::Miss, None);
    }
    let path = cache_path(options, key);
    if !path.exists() {
        return (CacheLoad::Miss, None);
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let diag = delete_corrupt(&path);
            return (
                CacheLoad::CorruptRebuilt,
                diag.or_else(|| Some(format!("cache read failed {}: {error}", path.display()))),
            );
        }
    };
    match decode_cache(key, &bytes) {
        Ok(payload) => (CacheLoad::Hit(Box::new(payload)), None),
        Err(error) => {
            let diag = delete_corrupt(&path);
            let detail = match diag {
                Some(existing) => format!("{existing}; cache invalid {}: {error}", path.display()),
                None => format!("cache invalid {}: {error}", path.display()),
            };
            (CacheLoad::CorruptRebuilt, Some(detail))
        }
    }
}

pub fn save_cache(
    options: &CacheOptions,
    path: &Path,
    key: &CacheKey,
    payload: &CachedDocument,
) -> Result<PathBuf, String> {
    save_cache_ref(
        options,
        path,
        key,
        CachedDocumentRef {
            summary: &payload.summary,
            events: &payload.events,
            rounds: &payload.rounds,
            players: &payload.players,
            smokes: &payload.smokes,
            fires: &payload.fires,
            grenades: &payload.grenades,
            tick_store: &payload.tick_store,
            hud_store: &payload.hud_store,
            hud_scoreboard: &payload.hud_scoreboard,
            diagnostics: &payload.diagnostics,
            build_diagnostics: &payload.build_diagnostics,
            event_counts: &payload.event_counts,
        },
    )
}

pub fn save_cache_ref(
    options: &CacheOptions,
    path: &Path,
    key: &CacheKey,
    payload: CachedDocumentRef<'_>,
) -> Result<PathBuf, String> {
    if !options.enabled {
        return Err("cache disabled".into());
    }
    let _source = path;
    let target = cache_path(options, key);
    let parent = target
        .parent()
        .ok_or_else(|| "cache target has no parent".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create cache directory {}: {e}", parent.display()))?;
    let bytes = encode_cache_ref(key, payload).map_err(|e| e.to_string())?;
    let thread_tag: String = std::thread::current()
        .name()
        .unwrap_or("thread")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(32)
        .collect();
    let unique = format!(
        ".{}.{}.{}.tmp",
        std::process::id(),
        thread_tag,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let temp = target.with_file_name(format!("{}{}", key.filename(), unique));
    {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|e| format!("cannot create cache temp {}: {e}", temp.display()))?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
    }
    let payload_digest = *blake3::hash(&bytes).as_bytes();
    match fs::rename(&temp, &target) {
        Ok(()) => Ok(target),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            if let Ok(existing) = fs::read(&target)
                && *blake3::hash(&existing).as_bytes() == payload_digest
            {
                return Ok(target);
            }
            Err(format!(
                "cannot publish cache {}: {error}",
                target.display()
            ))
        }
    }
}

pub fn cache_path_for(options: &CacheOptions, key: &CacheKey) -> PathBuf {
    cache_path(options, key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tickstore::VelocityStorage;

    fn payload_with(store: TickStore) -> CachedDocument {
        CachedDocument {
            summary: DemoSummary::default(),
            events: BuiltEvents::default(),
            rounds: vec![],
            players: vec![],
            smokes: vec![],
            fires: vec![],
            grenades: vec![],
            tick_store: store,
            hud_store: HudStore::default(),
            hud_scoreboard: Vec::new(),
            diagnostics: vec![],
            build_diagnostics: crate::tickstore::BuildDiagnostics {
                missing_ticks: 0,
                duplicate_tick_rows: 0,
                out_of_range_rows: 0,
                derived_velocity: false,
                memory_bytes: 0,
                build_wall_ms: 0,
                tick_rate_source: crate::fields::TickRateSource::DemoHeader,
            },
            event_counts: BTreeMap::new(),
        }
    }

    fn tiny_hud_store() -> HudStore {
        crate::hudstore::HudStore {
            first_tick: 0,
            last_tick: 1,
            players: vec![crate::hudstore::PlayerHudColumns {
                id: PlayerId::canonical(Some(42), None),
                clip_ammo: vec![30, 29],
                reserve_ammo: vec![90, 90],
                inventory: vec![[u16::MAX; 8]; 2],
                grenade_counts: vec![[0; 5]; 2],
                crosshair_history: vec![(
                    0,
                    "CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi".into(),
                )],
                mvps: vec![u32::MAX, u32::MAX],
            }],
            match_clock: crate::hudstore::MatchClockColumns {
                round_time_remaining_ticks: vec![u16::MAX; 2],
                bomb_planted: vec![false; 2],
                bomb_countdown_ticks: vec![u16::MAX; 2],
            },
            hands: Vec::new(),
            fires: Vec::new(),
            loose: Vec::new(),
        }
    }

    fn tiny_store() -> TickStore {
        TickStore {
            first_tick: 0,
            last_tick: 1,
            tick_rate: 64.0,
            players: vec![crate::tickstore::PlayerColumns {
                id: PlayerId::canonical(Some(42), None),
                alive: vec![true, true],
                pos: vec![[0.0; 3], [1.0, 2.0, 3.0]],
                vel: vec![[0.0; 3], [0.0; 3]],
                eye: vec![[0.0; 2], [1.0, 2.0]],
                eye_height: vec![64.0, 64.0],
                duck: Vec::new(),
                punch: vec![[0.0; 2], [0.0; 2]],
                buttons: vec![0, 0],
                flags: vec![0, 0],
                weapon: vec![u16::MAX, u16::MAX],
                hp_armor: vec![[100, 100], [100, 100]],
                money: vec![800, 800],
                equipment_value: vec![0, 0],
                flash: vec![0.0, 0.0],
                fov: vec![90, 90],
                team: vec![1, 1],
                pos_valid: vec![true, true],
            }],
            player_info: vec![],
            weapon_names: vec![],
            velocity_storage: VelocityStorage::Stored,
        }
    }

    #[test]
    fn cache_key_invalidates_on_size_mtime_and_prefix_change() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, b"abc").unwrap();
        let base = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        std::fs::write(&source, b"abcd").unwrap();
        let size_changed = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        assert_ne!(base.file_size, size_changed.file_size);
        assert_ne!(base.filename(), size_changed.filename());

        let mtime = std::fs::metadata(&source).unwrap().modified().unwrap();
        let new_time = mtime + std::time::Duration::from_secs(2);
        let file = OpenOptions::new().write(true).open(&source).unwrap();
        file.set_modified(new_time).unwrap();
        let mtime_changed = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        assert_ne!(size_changed.modified_ticks, mtime_changed.modified_ticks);
        assert_ne!(size_changed.filename(), mtime_changed.filename());

        std::fs::write(&source, b"XYcd").unwrap();
        let prefix_changed = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        assert_ne!(mtime_changed.prefix_blake3, prefix_changed.prefix_blake3);
        assert_ne!(mtime_changed.filename(), prefix_changed.filename());

        let version_changed = CacheKey::from_source(&source, CACHE_FORMAT_VERSION + 1).unwrap();
        assert_ne!(prefix_changed.filename(), version_changed.filename());
    }

    #[test]
    fn cache_rejects_truncated_garbage_checksum_and_trailing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, b"same").unwrap();
        let key = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        let payload = payload_with(tiny_store());
        let bytes = encode_cache(&key, &payload).unwrap();
        assert!(decode_cache(&key, &bytes).is_ok());
        assert!(decode_cache(&key, &bytes[..bytes.len() - 1]).is_err());
        assert!(decode_cache(&key, b"not a cache").is_err());
        let mut bad_checksum = bytes.clone();
        let checksum_offset = 8 + 4 + 8 + 16 + 32 + 8;
        bad_checksum[checksum_offset] ^= 0xFF;
        assert!(decode_cache(&key, &bad_checksum).is_err());
        let mut trailing = bytes;
        trailing.push(0xAA);
        assert!(decode_cache(&key, &trailing).is_err());
        let decoy_key = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        let _ = decoy_key;
    }

    #[test]
    fn cache_save_is_atomic_and_publishes_valid_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, b"atomic-source").unwrap();
        let options = CacheOptions::with_dir(dir.path().join("cache"));
        let key = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        let payload = payload_with(tiny_store());
        let path = save_cache(&options, &source, &key, &payload).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(decode_cache(&key, &bytes).is_ok());
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        // A concurrent writer with identical content may reuse the already-published file.
        let again = save_cache(&options, &source, &key, &payload).unwrap();
        assert_eq!(path, again);
    }

    #[test]
    fn cache_corrupt_file_is_deleted_and_miss_after_key_change() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, b"x").unwrap();
        let options = CacheOptions::with_dir(dir.path().join("cache"));
        let key = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        let cache_path = cache_path_for(&options, &key);
        std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        std::fs::write(&cache_path, b"corrupt").unwrap();
        assert!(matches!(
            load_cache(&options, &source, &key).0,
            CacheLoad::CorruptRebuilt
        ));
        assert!(!cache_path.exists());
        std::fs::write(&source, b"changed").unwrap();
        let changed = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        assert!(!cache_path_for(&options, &changed).exists());
    }

    #[test]
    fn analysis_cache_context_uses_source_key_and_respects_disabled_cache() {
        assert_eq!(CACHE_FORMAT_VERSION, 12);
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, b"analysis-context").unwrap();
        let options = CacheOptions::with_dir(dir.path().join("cache"));
        let ctx = options.analysis_context(&source).unwrap().unwrap();
        assert_eq!(ctx.dir, dir.path().join("cache"));
        assert_eq!(ctx.source_path, source);
        assert_eq!(ctx.source.format_version, 12);
        assert!(
            CacheOptions::disabled()
                .analysis_context(&source)
                .unwrap()
                .is_none()
        );
        let v1 = CacheKey::from_source(&source, 1).unwrap();
        let v2 = CacheKey::from_source(&source, 2).unwrap();
        assert_ne!(v1.filename(), v2.filename());
    }

    #[test]
    fn cache_v3_roundtrip_preserves_hud_sidecar_and_invalidates_v2() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, b"hud-sidecar").unwrap();
        let key = CacheKey::from_source(&source, CACHE_FORMAT_VERSION).unwrap();
        let mut payload = payload_with(tiny_store());
        payload.hud_store = tiny_hud_store();
        let bytes = encode_cache(&key, &payload).unwrap();
        let decoded = decode_cache(&key, &bytes).unwrap();
        assert_eq!(decoded.hud_store, payload.hud_store);
        assert_eq!(CACHE_FORMAT_VERSION, 12);
        let old = CacheKey::from_source(&source, 2).unwrap();
        let options = CacheOptions::with_dir(dir.path().join("cache"));
        assert!(matches!(
            load_cache(&options, &source, &old).0,
            CacheLoad::Miss
        ));
        assert!(!cache_path_for(&options, &old).exists());
    }
}
