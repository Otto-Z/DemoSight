use crate::config::{SprayReference, WeaponLimitProvider, collision_digest};
use crate::engine::{AnalysisInput, NoopObserver, compute_analysis_with_observer};
use crate::model::{AnalysisResult, RESULT_SCHEMA_VERSION};
use bincode::Options as _;
use demosight_demo::cache::{AnalysisCacheContext, CacheKey};
use demosight_demo::tickstore::TickStore;
use demosight_domain::analysis::RoundEconomyRecord;
use demosight_domain::raycast::Bvh;
use demosight_domain::{DemoEvent, FireRecord, RoundInfo, SmokeRecord};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const ANALYSIS_FORMAT_VERSION: u32 = 3;
pub const ANALYSIS_CACHE_MAGIC: &[u8; 8] = b"DSANALY2";
pub const ANALYSIS_CACHE_EXTENSION: &str = ".dsanalysis";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisCacheKey {
    pub source: CacheKey,
    pub analysis_format_version: u32,
    pub collision_digest: [u8; 32],
    pub weapon_limits_digest: [u8; 32],
    pub spray_reference_digest: [u8; 32],
    pub config_digest: [u8; 32],
}

impl AnalysisCacheKey {
    pub fn new(
        source: CacheKey,
        collision: Option<&Bvh>,
        weapon_limits: &dyn WeaponLimitProvider,
        spray_reference: Option<&SprayReference>,
        config_digest: [u8; 32],
    ) -> Self {
        Self {
            source,
            analysis_format_version: ANALYSIS_FORMAT_VERSION,
            collision_digest: collision_digest(collision),
            weapon_limits_digest: weapon_limits.fingerprint(),
            spray_reference_digest: spray_reference
                .map(SprayReference::fingerprint)
                .unwrap_or([0u8; 32]),
            config_digest,
        }
    }

    pub fn fingerprint(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(b"demosight-analysis-cache-key-v1");
        h.update(&self.analysis_format_version.to_le_bytes());
        h.update(&self.source.format_version.to_le_bytes());
        h.update(&self.source.file_size.to_le_bytes());
        h.update(&self.source.modified_ticks.to_le_bytes());
        h.update(&self.source.prefix_blake3);
        h.update(&self.collision_digest);
        h.update(&self.weapon_limits_digest);
        h.update(&self.spray_reference_digest);
        h.update(&self.config_digest);
        hex(h.finalize().as_bytes())
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn cache_path_for(ctx: &AnalysisCacheContext, key: &AnalysisCacheKey) -> PathBuf {
    let stem = ctx
        .source_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("demo");
    ctx.dir.join(format!(
        "{stem}.v{}-{}{}",
        key.analysis_format_version,
        key.fingerprint(),
        ANALYSIS_CACHE_EXTENSION
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisCacheStatus {
    Miss,
    Hit,
    CorruptRebuilt,
    Disabled,
}

#[derive(Debug, Clone)]
pub struct AnalysisCacheOutcome {
    pub result: AnalysisResult,
    pub status: AnalysisCacheStatus,
    pub cache_path: Option<PathBuf>,
    pub compute_count: u32,
    pub rays_cast: u64,
    pub write_ms: u128,
    pub total_ms: u128,
}

#[derive(Debug)]
pub enum AnalysisCacheError {
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for AnalysisCacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(m) => write!(f, "invalid analysis cache: {m}"),
            Self::Io(m) => write!(f, "analysis cache I/O: {m}"),
        }
    }
}

impl std::error::Error for AnalysisCacheError {}

#[derive(Serialize, Deserialize)]
struct CacheEnvelope {
    magic: [u8; 8],
    format_version: u32,
    key: AnalysisCacheKey,
    key_fingerprint: String,
    payload_len: u64,
    payload_blake3: [u8; 32],
    payload: Vec<u8>,
}

fn encode_cache(
    key: &AnalysisCacheKey,
    result: &AnalysisResult,
) -> Result<Vec<u8>, AnalysisCacheError> {
    let payload = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize(result)
        .map_err(|e| AnalysisCacheError::Invalid(e.to_string()))?;
    let compressed = zstd::stream::encode_all(&payload[..], 3)
        .map_err(|e| AnalysisCacheError::Io(e.to_string()))?;
    let hash = *blake3::hash(&compressed).as_bytes();
    let envelope = CacheEnvelope {
        magic: *ANALYSIS_CACHE_MAGIC,
        format_version: ANALYSIS_FORMAT_VERSION,
        key: key.clone(),
        key_fingerprint: key.fingerprint(),
        payload_len: compressed.len() as u64,
        payload_blake3: hash,
        payload: compressed,
    };
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize(&envelope)
        .map_err(|e| AnalysisCacheError::Invalid(e.to_string()))
}

fn validate_result(
    result: &AnalysisResult,
    key: &AnalysisCacheKey,
) -> Result<(), AnalysisCacheError> {
    if result.schema_version != RESULT_SCHEMA_VERSION
        || result.analysis_format_version != ANALYSIS_FORMAT_VERSION
        || result.analysis_format_version != key.analysis_format_version
    {
        return Err(AnalysisCacheError::Invalid(
            "schema/version mismatch".into(),
        ));
    }
    if result.visibility.player_count != result.player_order.len() {
        return Err(AnalysisCacheError::Invalid(
            "player_count/player_order mismatch".into(),
        ));
    }
    let expected_words = result
        .visibility
        .tick_count
        .saturating_mul(result.visibility.words_per_tick);
    for words in [
        &result.visibility.visible_bits,
        &result.visibility.head_bits,
        &result.visibility.chest_bits,
        &result.visibility.smoke_blocked_bits,
        &result.visibility.unknown_bits,
    ] {
        if words.len() != expected_words {
            return Err(AnalysisCacheError::Invalid(
                "visibility bitmap length mismatch".into(),
            ));
        }
    }
    let expected_ticks = if result.last_tick < result.first_tick {
        0
    } else {
        (result.last_tick.get() - result.first_tick.get() + 1) as usize
    };
    if result.visibility.tick_count != expected_ticks {
        return Err(AnalysisCacheError::Invalid(
            "visibility tick_count mismatch".into(),
        ));
    }
    Ok(())
}

fn decode_cache(
    key: &AnalysisCacheKey,
    bytes: &[u8],
) -> Result<AnalysisResult, AnalysisCacheError> {
    if bytes.len() < 16 || &bytes[..8] != ANALYSIS_CACHE_MAGIC {
        return Err(AnalysisCacheError::Invalid("bad magic or truncated".into()));
    }
    let envelope: CacheEnvelope = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|e| AnalysisCacheError::Invalid(e.to_string()))?;
    if envelope.magic != *ANALYSIS_CACHE_MAGIC || envelope.format_version != ANALYSIS_FORMAT_VERSION
    {
        return Err(AnalysisCacheError::Invalid(
            "envelope version mismatch".into(),
        ));
    }
    if envelope.key != *key || envelope.key_fingerprint != key.fingerprint() {
        return Err(AnalysisCacheError::Invalid("cache key mismatch".into()));
    }
    if envelope.payload.len() as u64 != envelope.payload_len {
        return Err(AnalysisCacheError::Invalid(
            "payload length mismatch".into(),
        ));
    }
    if *blake3::hash(&envelope.payload).as_bytes() != envelope.payload_blake3 {
        return Err(AnalysisCacheError::Invalid(
            "payload checksum mismatch".into(),
        ));
    }
    let decompressed = zstd::stream::decode_all(&envelope.payload[..])
        .map_err(|e| AnalysisCacheError::Invalid(format!("zstd: {e}")))?;
    let result: AnalysisResult = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .deserialize(&decompressed)
        .map_err(|e| AnalysisCacheError::Invalid(format!("bincode: {e}")))?;
    validate_result(&result, key)?;
    Ok(result)
}

pub fn load_analysis_cache(
    ctx: &AnalysisCacheContext,
    key: &AnalysisCacheKey,
) -> (Option<AnalysisResult>, Option<PathBuf>, Option<String>) {
    let path = cache_path_for(ctx, key);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, Some(path), None),
        Err(e) => {
            return (
                None,
                Some(path),
                Some(format!("ANALYSIS_CACHE_READ_FAILED: {e}")),
            );
        }
    };
    match decode_cache(key, &bytes) {
        Ok(result) => (Some(result), Some(path), None),
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            (
                None,
                Some(path),
                Some(format!("ANALYSIS_CACHE_REBUILT: {error}")),
            )
        }
    }
}

pub fn save_analysis_cache(
    ctx: &AnalysisCacheContext,
    key: &AnalysisCacheKey,
    result: &AnalysisResult,
) -> Result<PathBuf, AnalysisCacheError> {
    std::fs::create_dir_all(&ctx.dir).map_err(|e| AnalysisCacheError::Io(e.to_string()))?;
    let bytes = encode_cache(key, result)?;
    let final_path = cache_path_for(ctx, key);
    let tmp_path = ctx.dir.join(format!(
        ".{}.{}.{}.tmp",
        final_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("analysis"),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| AnalysisCacheError::Io(e.to_string()))?;
        file.write_all(&bytes)
            .map_err(|e| AnalysisCacheError::Io(e.to_string()))?;
        file.sync_all()
            .map_err(|e| AnalysisCacheError::Io(e.to_string()))?;
    }
    if let Err(error) = std::fs::rename(&tmp_path, &final_path) {
        if final_path.exists() {
            let _ = std::fs::remove_file(&final_path);
            std::fs::rename(&tmp_path, &final_path)
                .map_err(|e| AnalysisCacheError::Io(format!("{error}; retry: {e}")))?;
        } else {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AnalysisCacheError::Io(error.to_string()));
        }
    }
    Ok(final_path)
}

/// Source bundle with owned data so background workers never borrow the caller.
pub type RoundEconomyProvider = dyn Fn() -> Result<Vec<RoundEconomyRecord>, String> + Send + Sync;

#[derive(Clone)]
pub struct AnalysisSource {
    pub tick_store: std::sync::Arc<TickStore>,
    pub rounds: std::sync::Arc<Vec<RoundInfo>>,
    pub shots: std::sync::Arc<Vec<DemoEvent>>,
    pub damages: std::sync::Arc<Vec<DemoEvent>>,
    pub kills: std::sync::Arc<Vec<DemoEvent>>,
    pub blinds: std::sync::Arc<Vec<DemoEvent>>,
    pub smokes: std::sync::Arc<Vec<SmokeRecord>>,
    pub fires: std::sync::Arc<Vec<FireRecord>>,
    /// Invoked only after an analysis cache miss. A hit never touches
    /// round_economy, so cached opens do not parse the demo for economy facts.
    pub round_economy: Option<std::sync::Arc<RoundEconomyProvider>>,
    pub collision: Option<std::sync::Arc<Bvh>>,
    pub weapon_limits: std::sync::Arc<dyn WeaponLimitProvider>,
    pub spray_reference: Option<std::sync::Arc<SprayReference>>,
    pub cache_context: Option<AnalysisCacheContext>,
}

impl AnalysisSource {
    /// Build an owned background source from an already-open demo document.
    /// Round economy is read lazily by the worker only on an analysis cache miss.
    pub fn from_document(
        doc: std::sync::Arc<demosight_demo::DemoDocument>,
        collision: Option<std::sync::Arc<Bvh>>,
        weapon_limits: std::sync::Arc<dyn WeaponLimitProvider>,
        spray_reference: Option<std::sync::Arc<SprayReference>>,
        cache_context: Option<AnalysisCacheContext>,
    ) -> Self {
        let eager = doc.clone();
        let round_economy: std::sync::Arc<RoundEconomyProvider> =
            std::sync::Arc::new(move || eager.round_economy());
        Self {
            tick_store: std::sync::Arc::new(doc.tick_store().clone()),
            rounds: std::sync::Arc::new(doc.rounds().to_vec()),
            shots: std::sync::Arc::new(doc.shots().to_vec()),
            damages: std::sync::Arc::new(doc.damages().to_vec()),
            kills: std::sync::Arc::new(doc.kills().to_vec()),
            blinds: std::sync::Arc::new(doc.blinds().to_vec()),
            smokes: std::sync::Arc::new(doc.smokes().to_vec()),
            fires: std::sync::Arc::new(doc.fires().to_vec()),
            round_economy: Some(round_economy),
            collision,
            weapon_limits,
            spray_reference,
            cache_context,
        }
    }
}

pub fn config_digest(config: &crate::AnalysisConfig) -> [u8; 32] {
    let bytes = serde_json::to_vec(&format!("{config:?}")).unwrap_or_default();
    *blake3::hash(&bytes).as_bytes()
}

pub fn run_with_cache(
    source: &AnalysisSource,
    config: &crate::AnalysisConfig,
) -> Result<AnalysisCacheOutcome, String> {
    let mut observer = NoopObserver;
    run_with_cache_with_observer(source, config, &mut observer)
}

pub fn run_with_cache_with_observer(
    source: &AnalysisSource,
    config: &crate::AnalysisConfig,
    observer: &mut dyn crate::engine::AnalysisObserver,
) -> Result<AnalysisCacheOutcome, String> {
    let started = std::time::Instant::now();
    let key_opt = source.cache_context.as_ref().map(|ctx| {
        AnalysisCacheKey::new(
            ctx.source.clone(),
            source.collision.as_deref(),
            source.weapon_limits.as_ref(),
            source.spray_reference.as_deref(),
            config_digest(config),
        )
    });
    let mut cache_diagnostic = None;
    let mut status = AnalysisCacheStatus::Disabled;
    let mut cache_path = None;
    if let (Some(ctx), Some(key)) = (source.cache_context.as_ref(), key_opt.as_ref()) {
        let (hit, path, diag) = load_analysis_cache(ctx, key);
        cache_path = path;
        cache_diagnostic = diag;
        if let Some(result) = hit {
            let mut result = result;
            result.compute_count = 0;
            result.rays_cast = 0;
            if let Some(diag) = &cache_diagnostic {
                result
                    .diagnostics
                    .push(crate::model::AnalysisDiagnostic::warning(
                        "ANALYSIS_CACHE_REBUILT",
                        None,
                        diag.clone(),
                        "cache",
                    ));
            }
            return Ok(AnalysisCacheOutcome {
                result,
                status: if cache_diagnostic.is_some() {
                    AnalysisCacheStatus::CorruptRebuilt
                } else {
                    AnalysisCacheStatus::Hit
                },
                cache_path,
                compute_count: 0,
                rays_cast: 0,
                write_ms: 0,
                total_ms: started.elapsed().as_millis(),
            });
        }
        status = if cache_diagnostic.is_some() {
            AnalysisCacheStatus::CorruptRebuilt
        } else {
            AnalysisCacheStatus::Miss
        };
    }
    if observer.cancelled() {
        return Err("CANCELLED".into());
    }
    let lazy_economy = source.round_economy.as_ref().map(|provider| provider());
    let economy_slice = lazy_economy
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(Vec::as_slice);
    let input = AnalysisInput {
        tick_store: source.tick_store.as_ref(),
        rounds: source.rounds.as_ref(),
        shots: source.shots.as_ref(),
        damages: source.damages.as_ref(),
        kills: source.kills.as_ref(),
        blinds: source.blinds.as_ref(),
        smokes: source.smokes.as_ref(),
        fires: source.fires.as_ref(),
        round_economy: economy_slice,
        collision: source.collision.as_deref(),
        weapon_limits: source.weapon_limits.as_ref(),
        spray_reference: source.spray_reference.as_deref(),
        config: config.clone(),
    };
    let (mut result, _) = compute_analysis_with_observer(&input, observer)?;
    if let Some(Err(error)) = &lazy_economy {
        result
            .diagnostics
            .push(crate::model::AnalysisDiagnostic::warning(
                "ROUND_ECONOMY_READ_FAILED",
                None,
                error.clone(),
                "economy",
            ));
    }
    if let Some(diag) = cache_diagnostic {
        result
            .diagnostics
            .push(crate::model::AnalysisDiagnostic::warning(
                "ANALYSIS_CACHE_REBUILT",
                None,
                diag,
                "cache",
            ));
    }
    let write_started = std::time::Instant::now();
    if let (Some(ctx), Some(key)) = (source.cache_context.as_ref(), key_opt.as_ref()) {
        match save_analysis_cache(ctx, key, &result) {
            Ok(path) => {
                cache_path = Some(path);
            }
            Err(error) => {
                result
                    .diagnostics
                    .push(crate::model::AnalysisDiagnostic::warning(
                        "ANALYSIS_CACHE_WRITE_FAILED",
                        None,
                        error.to_string(),
                        "cache",
                    ));
            }
        }
    }
    let write_ms = write_started.elapsed().as_millis();
    let rays_cast = result.visibility.ray_count;
    Ok(AnalysisCacheOutcome {
        result,
        status,
        cache_path,
        compute_count: 1,
        rays_cast,
        write_ms,
        total_ms: started.elapsed().as_millis(),
    })
}
