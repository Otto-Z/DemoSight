//! CS2 demo parsing adapter around awpy/pbdems2.
//! All public types come from demosight-domain; parser-specific types never leak into UI/render crates.

pub mod bullets;
pub mod cache;
pub mod events;
pub mod fields;
mod fires;
pub mod hudstore;
pub mod index;
pub mod loose;
pub mod places;
pub mod tickstore;

use awpy::{EventDatasetSelection, Parser as AwpyParser};
use cache::{CacheLoad, CacheOptions, CacheStatus, CachedDocument, load_cache};
use demosight_domain::*;
use events::{EventSources, build_events, round_at_tick};
use index::{
    map_fire_record, map_grenade_sample, map_player, map_player_state, map_round, map_smoke_record,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use thiserror::Error;
use tickstore::{BuildDiagnostics, TickStore, build_tick_store_and_hud_from_parser};

#[derive(Debug, Error)]
pub enum DemoError {
    #[error("无法读取回放文件 {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("回放解析失败: {0}")]
    Parse(String),
    #[error("回放文件不完整或格式无效: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, DemoError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStage {
    CacheLookup,
    Events,
    Rounds,
    TickStore,
    WriteCache,
    LoadCache,
    Complete,
}

impl LoadStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::CacheLookup => "缓存查找",
            Self::Events => "事件",
            Self::Rounds => "回合",
            Self::TickStore => "TickStore",
            Self::WriteCache => "写缓存",
            Self::LoadCache => "读缓存",
            Self::Complete => "完成",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoadProgress {
    pub stage: LoadStage,
    pub stage_percent: f32,
    pub percent: f32,
}

#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    pub cache: CacheOptions,
}

impl OpenOptions {
    pub fn with_cache(cache: CacheOptions) -> Self {
        Self { cache }
    }
}

/// Owns a memory-mapped demo, parsed events/rounds, and the dense TickStore.
pub struct DemoDocument {
    path: PathBuf,
    parser: Arc<AwpyParser>,
    summary: DemoSummary,
    events: Vec<DemoEvent>,
    rounds: Vec<RoundInfo>,
    players: Vec<PlayerInfo>,
    smokes: Vec<SmokeRecord>,
    fires: Vec<FireRecord>,
    grenades: Vec<GrenadeSample>,
    kills: Vec<DemoEvent>,
    damages: Vec<DemoEvent>,
    shots: Vec<DemoEvent>,
    bombs: Vec<DemoEvent>,
    blinds: Vec<DemoEvent>,
    scoreboard: Vec<PlayerMatchStats>,
    hud_scoreboard: Vec<hudstore::HudPlayerMatchStats>,
    tick_store: TickStore,
    hud_store: hudstore::HudStore,
    diagnostics: Vec<Diagnostic>,
    load_time_ms: u64,
    cache_status: CacheStatus,
    analysis_cache_context: Option<cache::AnalysisCacheContext>,
    round_economy_cache:
        OnceLock<std::result::Result<Vec<demosight_domain::analysis::RoundEconomyRecord>, String>>,
    duplicate_counts: BTreeMap<events::EventOwner, usize>,
    build_diagnostics: BuildDiagnostics,
}

/// Build the HUD-side scoreboard without mutating the shared
/// `PlayerMatchStats` type used by C1 and earlier batches.
fn build_hud_scoreboard(
    scoreboard: &[PlayerMatchStats],
    damages: &[DemoEvent],
    rounds: &[RoundInfo],
    store: &hudstore::HudStore,
) -> Vec<hudstore::HudPlayerMatchStats> {
    let mut mvps = HashMap::new();
    for column in &store.players {
        if let Some(max) = column
            .mvps
            .iter()
            .copied()
            .filter(|value| *value != u32::MAX)
            .max()
        {
            mvps.insert(column.id.clone(), max);
        }
    }
    hudstore::enrich_scoreboard(scoreboard, damages, rounds, &mvps)
}

/// How many bytes, at least, are missing from the end of a demo that was cut short.
///
/// The header states where the closing file info starts. It is zero when a recording was
/// interrupted, and such a file can still be read up to its last tick.
fn missing_bytes(path: &Path) -> Option<u64> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).ok()?;
    let actual = file.metadata().ok()?.len();
    let offset = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let missing = u64::from(offset).checked_sub(actual)?;
    header.starts_with(b"PBDEMS2\0").then_some(missing)
}

impl DemoDocument {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_options(path, OpenOptions::default())
    }

    pub fn open_with_options(path: impl AsRef<Path>, options: OpenOptions) -> Result<Self> {
        Self::open_with_progress(path, options, |_| {})
    }

    /// Open a demo, reporting progress. A damaged file is an error, never a panic: the parsing
    /// libraries still unwrap in places, and callers load on a thread nobody would hear die.
    pub fn open_with_progress<F>(
        path: impl AsRef<Path>,
        options: OpenOptions,
        on_progress: F,
    ) -> Result<Self>
    where
        F: FnMut(LoadProgress),
    {
        let path = path.as_ref().to_path_buf();
        if let Some(missing) = missing_bytes(&path) {
            let missing = match missing >> 20 {
                0 => format!("{} KB", (missing >> 10).max(1)),
                megabytes => format!("{megabytes} MB"),
            };
            return Err(DemoError::Invalid(format!(
                "文件末尾至少缺了 {missing}，可能没有下载或复制完，请重新获取"
            )));
        }
        let open = std::panic::AssertUnwindSafe(|| Self::open_file(path, options, on_progress));
        std::panic::catch_unwind(open).unwrap_or_else(|_| {
            Err(DemoError::Parse(
                "文件里有无法识别的数据，可能已损坏".into(),
            ))
        })
    }

    fn open_file<F>(path: PathBuf, options: OpenOptions, mut on_progress: F) -> Result<Self>
    where
        F: FnMut(LoadProgress),
    {
        let started = Instant::now();
        if !path.exists() {
            return Err(DemoError::Io {
                path: path.display().to_string(),
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "文件不存在"),
            });
        }
        let parser = AwpyParser::from_file(&path).map_err(|e| DemoError::Parse(e.to_string()))?;
        parser
            .verify()
            .map_err(|e| DemoError::Invalid(e.to_string()))?;
        on_progress(LoadProgress {
            stage: LoadStage::CacheLookup,
            stage_percent: 0.0,
            percent: 0.0,
        });
        let format_version = options.cache.format_version;
        let cache_key = cache::CacheKey::from_source(&path, format_version).map_err(|source| {
            DemoError::Io {
                path: path.display().to_string(),
                source,
            }
        })?;
        on_progress(LoadProgress {
            stage: LoadStage::CacheLookup,
            stage_percent: 100.0,
            percent: 5.0,
        });
        if !options.cache.enabled {
            on_progress(LoadProgress {
                stage: LoadStage::CacheLookup,
                stage_percent: 100.0,
                percent: 5.0,
            });
            return Self::parse_uncached(
                path,
                parser,
                started,
                &options,
                &cache_key,
                CacheStatus::Disabled,
                None,
                on_progress,
            );
        }
        let (load, cache_diag) = load_cache(&options.cache, &path, &cache_key);
        match load {
            CacheLoad::Hit(cached) => {
                on_progress(LoadProgress {
                    stage: LoadStage::LoadCache,
                    stage_percent: 0.0,
                    percent: 5.0,
                });
                let mut summary = cached.summary;
                summary.path = path.display().to_string();
                let mut diagnostics = cached.diagnostics;
                if let Some(diag) = cache_diag {
                    diagnostics.push(Diagnostic::warning(
                        "cache",
                        "CACHE_DIAGNOSTIC",
                        "缓存诊断",
                        diag,
                    ));
                }
                let CachedDocument {
                    events,
                    rounds,
                    players,
                    smokes,
                    fires,
                    grenades,
                    tick_store,
                    hud_store,
                    hud_scoreboard,
                    build_diagnostics,
                    ..
                } = *cached;
                let duplicate_counts = events.duplicate_counts.clone();
                on_progress(LoadProgress {
                    stage: LoadStage::LoadCache,
                    stage_percent: 100.0,
                    percent: 100.0,
                });
                on_progress(LoadProgress {
                    stage: LoadStage::Complete,
                    stage_percent: 100.0,
                    percent: 100.0,
                });
                let load_time_ms = started.elapsed().as_millis() as u64;
                summary.diagnostics = diagnostics.clone();
                let analysis_cache_context = options.cache.analysis_context(&path).ok().flatten();
                Ok(Self {
                    path,
                    parser: Arc::new(parser),
                    summary,
                    events: events.events,
                    rounds,
                    players,
                    smokes,
                    fires,
                    grenades,
                    kills: events.kills,
                    damages: events.damages,
                    shots: events.shots,
                    bombs: events.bombs,
                    blinds: events.blinds,
                    scoreboard: events.scoreboard,
                    hud_scoreboard,
                    tick_store,
                    hud_store,
                    diagnostics,
                    load_time_ms,
                    cache_status: CacheStatus::Hit,
                    analysis_cache_context,
                    round_economy_cache: OnceLock::new(),
                    duplicate_counts,
                    build_diagnostics,
                })
            }
            CacheLoad::Miss => Self::parse_uncached(
                path,
                parser,
                started,
                &options,
                &cache_key,
                CacheStatus::Miss,
                cache_diag,
                on_progress,
            ),
            CacheLoad::CorruptRebuilt => Self::parse_uncached(
                path,
                parser,
                started,
                &options,
                &cache_key,
                CacheStatus::CorruptRebuilt,
                cache_diag,
                on_progress,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_uncached<F>(
        path: PathBuf,
        parser: AwpyParser,
        started: Instant,
        options: &OpenOptions,
        cache_key: &cache::CacheKey,
        cache_status: CacheStatus,
        cache_diag: Option<String>,
        mut on_progress: F,
    ) -> Result<Self>
    where
        F: FnMut(LoadProgress),
    {
        let mut diagnostics = Vec::new();
        if cache_status == CacheStatus::CorruptRebuilt {
            diagnostics.push(Diagnostic::warning(
                "cache",
                "CACHE_CORRUPT_REBUILT",
                "缓存损坏，已删除并重建",
                cache_diag
                    .unwrap_or_else(|| "缓存文件校验失败，已从源 demo 重新解析。".to_string()),
            ));
        }
        let header = parser
            .file_header()
            .map_err(|e| DemoError::Parse(e.to_string()))?;
        let info = parser.file_info().ok();
        let raw_events = parser.events(None).unwrap_or_default();
        let raw_death_events = raw_events
            .iter()
            .filter(|event| event.name == "player_death")
            .cloned()
            .collect::<Vec<_>>();
        on_progress(LoadProgress {
            stage: LoadStage::Events,
            stage_percent: 100.0,
            percent: 35.0,
        });

        on_progress(LoadProgress {
            stage: LoadStage::Rounds,
            stage_percent: 0.0,
            percent: 35.0,
        });
        // One filtered awpy pass yields rounds, roster, and all combat datasets.
        // A second pass yields projectile trajectories; neither path is repeated per dataset.
        let init = parser
            .parse_init()
            .map_err(|e| DemoError::Parse(e.to_string()))?;
        let tick_rate_info = fields::tick_rate_from_context(&init);
        let stats_inputs = parser
            .player_stats_inputs_selected(None, EventDatasetSelection::ALL)
            .map_err(|e| DemoError::Parse(e.to_string()))?;
        let rounds_raw = stats_inputs.rounds().to_vec();
        let players_raw = stats_inputs.players().to_vec();
        let event_data = stats_inputs.event_datasets();
        let kills_raw = event_data.kills.clone();
        let damages_raw = event_data.damages.clone();
        let shots_raw = event_data.shots.clone();
        let bomb_raw = event_data.bomb.clone();
        let mut blinds_raw = event_data.blinds.clone();
        let has_blind_events = raw_events.iter().any(|event| event.name == "player_blind");
        let (projectiles, blind_events, bullets) = std::thread::scope(|scope| {
            let bullets = scope.spawn(|| bullets::read_fired_bullets(&path));
            let blind_events = has_blind_events.then(|| {
                scope.spawn(|| parser.events_with_players(&HashSet::from(["player_blind"])))
            });
            let projectiles = parser.projectiles();
            (
                projectiles,
                blind_events.map(|thread| thread.join()),
                bullets.join(),
            )
        });
        let projectiles = projectiles.map_err(|e| DemoError::Parse(e.to_string()))?;
        match blind_events {
            Some(Ok(Ok(events))) => events::add_missed_blinds(&mut blinds_raw, &events),
            Some(_) => diagnostics.push(Diagnostic::warning(
                "events",
                "BLIND_EVENTS_UNREADABLE",
                "闪光记录可能不全",
                "player_blind 事件读取失败，连续被闪时可能漏掉较短的一次。",
            )),
            None => {}
        }
        let bullets = match bullets {
            Ok(Ok(bullets)) => bullets,
            _ => {
                diagnostics.push(Diagnostic::warning(
                    "events",
                    "FIRE_BULLETS_UNREADABLE",
                    "没有子弹方向",
                    "读取子弹方向失败，压枪分析改用准星方向估算。",
                ));
                Vec::new()
            }
        };
        let shooters: BTreeMap<(i32, i32), PlayerId> = shots_raw
            .iter()
            .filter_map(|shot| {
                let entity = shot.entity_id?;
                Some((
                    (shot.tick, entity),
                    PlayerId::new(shot.steamid, Some(entity)),
                ))
            })
            .collect();
        let grenades_raw = projectiles.grenades;
        let fires_raw = projectiles.fires;
        let smokes_raw = projectiles.smokes;
        let rounds: Vec<RoundInfo> = rounds_raw.iter().map(map_round).collect();
        let mut players: Vec<PlayerInfo> = players_raw.iter().map(map_player).collect();
        let smokes: Vec<SmokeRecord> = smokes_raw.iter().map(map_smoke_record).collect();
        let fires: Vec<FireRecord> = fires_raw.iter().map(map_fire_record).collect();
        let grenades: Vec<GrenadeSample> = grenades_raw.iter().map(map_grenade_sample).collect();
        on_progress(LoadProgress {
            stage: LoadStage::Rounds,
            stage_percent: 100.0,
            percent: 42.0,
        });
        let sources = EventSources {
            raw_events,
            kills: kills_raw,
            damages: damages_raw,
            shots: shots_raw,
            bombs: bomb_raw,
            blinds: blinds_raw,
            grenades: grenades_raw,
            smokes: smokes_raw,
            fires: fires_raw,
        };
        let mut built_events = build_events(sources, &rounds, tick_rate_info.tick_rate);
        hudstore::attach_attacker_blind_flags(&mut built_events.kills, &raw_death_events);
        hudstore::attach_attacker_blind_flags(&mut built_events.events, &raw_death_events);
        bullets::attach_bullets(
            built_events
                .shots
                .iter_mut()
                .chain(&mut built_events.events),
            &shooters,
            &bullets,
        );

        on_progress(LoadProgress {
            stage: LoadStage::TickStore,
            stage_percent: 0.0,
            percent: 42.0,
        });
        let (built_tick, hud_store) =
            build_tick_store_and_hud_from_parser(&parser, &init, tick_rate_info)?;
        let tick_store = built_tick.store;
        let build_diagnostics = built_tick.diagnostics;
        let hud_scoreboard = build_hud_scoreboard(
            &built_events.scoreboard,
            &built_events.damages,
            &rounds,
            &hud_store,
        );
        if let Err(error) = tick_store.validate() {
            return Err(DemoError::Invalid(format!("TickStore 校验失败: {error}")));
        }
        if let Err(error) = hud_store.validate() {
            return Err(DemoError::Invalid(format!("HudStore 校验失败: {error}")));
        }
        // Merge TickStore player identities (canonical/reconnects/bots) with awpy metadata.
        let mut player_names: HashMap<PlayerId, String> = players
            .iter()
            .map(|p| {
                (
                    PlayerId::canonical(p.id.steam_id, p.id.slot),
                    p.name.clone(),
                )
            })
            .collect();
        for info in &tick_store.player_info {
            player_names
                .entry(info.id.clone())
                .or_insert_with(|| info.name.clone());
        }
        let mut merged_players: Vec<PlayerInfo> = tick_store
            .player_info
            .iter()
            .map(|info| {
                let name = player_names
                    .get(&info.id)
                    .cloned()
                    .filter(|name| !name.is_empty() && name != "未知玩家")
                    .unwrap_or_else(|| info.name.clone());
                PlayerInfo {
                    id: info.id.clone(),
                    name,
                    last_team: info.last_team,
                    team_clan_name: players
                        .iter()
                        .find(|p| PlayerId::canonical(p.id.steam_id, p.id.slot) == info.id)
                        .and_then(|p| p.team_clan_name.clone()),
                }
            })
            .collect();
        merged_players.sort_by_key(|p| p.id.display_key());
        players = merged_players;
        on_progress(LoadProgress {
            stage: LoadStage::TickStore,
            stage_percent: 100.0,
            percent: 82.0,
        });

        let first_tick = tick_store.first_tick;
        let last_tick = tick_store.last_tick;
        let tick_rate = tick_store.tick_rate;
        let playback_time = info
            .as_ref()
            .and_then(|i| i.playback_time)
            .filter(|t| t.is_finite() && *t > 0.0)
            .unwrap_or_else(|| (last_tick - first_tick).max(0) as f32 / tick_rate);
        let mut summary = DemoSummary {
            path: path.display().to_string(),
            map_name: header.map_name.clone().unwrap_or_default(),
            server_name: header.server_name.clone().unwrap_or_default(),
            demo_stamp: header.demo_file_stamp.clone(),
            build_num: header.build_num.unwrap_or_default(),
            tick_rate,
            first_tick: Tick(first_tick),
            last_tick: Tick(last_tick),
            playback_ticks: last_tick.saturating_sub(first_tick).max(0),
            playback_time,
            message_count: 0,
            event_count: built_events.events.len(),
            player_count: players.len(),
            round_count: rounds.len(),
            players: players.clone(),
            diagnostics: Vec::new(),
        };
        if summary.map_name.is_empty() {
            diagnostics.push(Diagnostic::warning(
                "demo",
                "MAP_NAME_MISSING",
                "未能识别地图名",
                "回放头缺少 map_name，2D/3D 资源无法定位。",
            ));
        }
        if last_tick <= 0 {
            diagnostics.push(Diagnostic::warning(
                "demo",
                "NO_TICKS",
                "回放没有可用 tick",
                "文件可能为空或只包含 signon 数据。",
            ));
        }
        if build_diagnostics.tick_rate_source == fields::TickRateSource::Fallback64 {
            diagnostics.push(Diagnostic::warning(
                "demo",
                "TICK_RATE_FALLBACK_64",
                "回放头缺少 tick 间隔，使用 64 tick/s 回退",
                "demo 初始化流没有提供有限且大于 0 的 tick interval；tick 率使用 64 并显式标记。",
            ));
        }
        if build_diagnostics.derived_velocity {
            diagnostics.push(Diagnostic::warning(
                "tickstore",
                "TICKSTORE_DERIVED_VELOCITY",
                "速度列改为按需差分",
                "TickStore 超出内存预算，已释放速度列，不再声称原始网络速度。",
            ));
        }
        diagnostics.push(Diagnostic::info(
            "demo",
            "DEMO_LOADED",
            "回放已解析",
            format!(
                "{} 个事件，{} 个回合，{} 位玩家，TickStore {} tick / {} 字节，用时 {} ms",
                built_events.events.len(),
                rounds.len(),
                players.len(),
                tick_store.tick_count(),
                tick_store.memory_bytes(),
                started.elapsed().as_millis()
            ),
        ));
        summary.diagnostics = diagnostics.clone();

        let event_counts = build_event_counts(&built_events);
        let cached_summary = DemoSummary {
            path: String::new(),
            ..summary.clone()
        };
        on_progress(LoadProgress {
            stage: LoadStage::WriteCache,
            stage_percent: 0.0,
            percent: 82.0,
        });
        if options.cache.enabled {
            let cached_ref = cache::CachedDocumentRef {
                summary: &cached_summary,
                events: &built_events,
                rounds: &rounds,
                players: &players,
                smokes: &smokes,
                fires: &fires,
                grenades: &grenades,
                tick_store: &tick_store,
                hud_store: &hud_store,
                hud_scoreboard: &hud_scoreboard,
                diagnostics: &diagnostics,
                build_diagnostics: &build_diagnostics,
                event_counts: &event_counts,
            };
            if let Err(error) = cache::save_cache_ref(&options.cache, &path, cache_key, cached_ref)
            {
                diagnostics.push(Diagnostic::warning(
                    "cache",
                    "CACHE_WRITE_FAILED",
                    "缓存写入失败",
                    error,
                ));
                summary.diagnostics = diagnostics.clone();
            }
        }
        on_progress(LoadProgress {
            stage: LoadStage::WriteCache,
            stage_percent: 100.0,
            percent: 100.0,
        });
        on_progress(LoadProgress {
            stage: LoadStage::Complete,
            stage_percent: 100.0,
            percent: 100.0,
        });
        let load_time_ms = started.elapsed().as_millis() as u64;
        let analysis_cache_context = options.cache.analysis_context(&path).ok().flatten();
        Ok(Self {
            path,
            parser: Arc::new(parser),
            summary,
            events: built_events.events,
            rounds,
            players,
            smokes,
            fires,
            grenades,
            kills: built_events.kills,
            damages: built_events.damages,
            shots: built_events.shots,
            bombs: built_events.bombs,
            blinds: built_events.blinds,
            scoreboard: built_events.scoreboard,
            hud_scoreboard,
            tick_store,
            hud_store,
            diagnostics,
            load_time_ms,
            cache_status,
            analysis_cache_context,
            round_economy_cache: OnceLock::new(),
            duplicate_counts: built_events.duplicate_counts,
            build_diagnostics,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn parser(&self) -> &AwpyParser {
        &self.parser
    }
    pub fn summary(&self) -> &DemoSummary {
        &self.summary
    }
    pub fn tick_store(&self) -> &TickStore {
        &self.tick_store
    }
    pub fn hud_store(&self) -> &hudstore::HudStore {
        &self.hud_store
    }
    pub fn events(&self) -> &[DemoEvent] {
        &self.events
    }
    pub fn rounds(&self) -> &[RoundInfo] {
        &self.rounds
    }
    pub fn players(&self) -> &[PlayerInfo] {
        &self.players
    }
    pub fn smokes(&self) -> &[SmokeRecord] {
        &self.smokes
    }
    pub fn fires(&self) -> &[FireRecord] {
        &self.fires
    }
    pub fn grenades(&self) -> &[GrenadeSample] {
        &self.grenades
    }
    pub fn kills(&self) -> &[DemoEvent] {
        &self.kills
    }
    pub fn damages(&self) -> &[DemoEvent] {
        &self.damages
    }
    pub fn shots(&self) -> &[DemoEvent] {
        &self.shots
    }
    pub fn bombs(&self) -> &[DemoEvent] {
        &self.bombs
    }
    pub fn blinds(&self) -> &[DemoEvent] {
        &self.blinds
    }
    pub fn match_clock_at(&self, tick: i32) -> Option<hudstore::MatchClockSample> {
        self.hud_store.match_clock_at(tick)
    }

    pub fn crosshair_at(&self, player: &PlayerId, tick: i32) -> Option<&str> {
        self.hud_store.crosshair_at(player, tick)
    }

    pub fn scoreboard(&self) -> &[PlayerMatchStats] {
        &self.scoreboard
    }
    pub fn hud_scoreboard(&self) -> &[hudstore::HudPlayerMatchStats] {
        &self.hud_scoreboard
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    pub fn load_time_ms(&self) -> u64 {
        self.load_time_ms
    }
    pub fn cache_status(&self) -> CacheStatus {
        self.cache_status
    }
    pub fn duplicate_counts(&self) -> &BTreeMap<events::EventOwner, usize> {
        &self.duplicate_counts
    }

    /// Independent awpy stats path used only by testkit to cross-check scoreboard.
    pub fn independent_awpy_scoreboard(&self) -> Result<Vec<awpy::stats::PlayerStats>> {
        self.parser
            .player_stats(true)
            .map_err(|e| DemoError::Parse(e.to_string()))
    }
    /// Lazily read awpy 3.7.0 round economy. Success is memoized; failures are
    /// returned as explicit diagnostics rather than coerced to zero.
    pub fn round_economy(
        &self,
    ) -> std::result::Result<Vec<demosight_domain::analysis::RoundEconomyRecord>, String> {
        let cached = self.round_economy_cache.get_or_init(|| {
            let rows = self
                .parser
                .round_economy()
                .map_err(|e| format!("AWFY_ROUND_ECONOMY_FAILED: {e}"))?;
            Ok(rows
                .into_iter()
                .map(|row| {
                    let normalized_buy_type =
                        demosight_domain::analysis::BuyType::from_awpy(row.buy_type);
                    demosight_domain::analysis::RoundEconomyRecord {
                        round_num: row.round_num,
                        side: Team::from_side(Some(row.side)),
                        equipment_value: row.equipment_value,
                        raw_buy_type: row.buy_type.to_string(),
                        normalized_buy_type,
                        n_players: row.n_players,
                        source: "awpy_round_economy".into(),
                    }
                })
                .collect())
        });
        cached.clone()
    }

    /// Context for a versioned analysis sidecar next to the demo cache.
    pub fn analysis_cache_context(&self) -> Option<cache::AnalysisCacheContext> {
        self.analysis_cache_context.clone()
    }

    pub fn build_diagnostics(&self) -> &BuildDiagnostics {
        &self.build_diagnostics
    }

    /// Independent truth snapshot directly from the parser. Intended only for tests/verification.
    pub fn snapshot_at(&self, tick: i32) -> Result<TickSnapshot> {
        let rows = self
            .parser
            .snapshot(tick)
            .map_err(|e| DemoError::Parse(e.to_string()))?;
        let players = rows.iter().map(map_player_state).collect();
        Ok(TickSnapshot {
            tick: Tick(tick),
            players,
        })
    }

    /// TickStore-backed display projection with interpolation only between adjacent ticks.
    pub fn interpolated_tracks_at(&self, tick: Tick) -> Vec<PlayerSnapshot> {
        self.tick_store
            .players_at_fractional(tick.get() as f64)
            .into_iter()
            .map(|state| {
                let name = self
                    .players
                    .iter()
                    .find(|player| player.id == state.id)
                    .map(|player| player.name.clone())
                    .unwrap_or_default();
                state.to_player_snapshot(name, &self.tick_store.weapon_names)
            })
            .collect()
    }

    pub fn events_in_range(&self, start: Tick, end: Tick) -> impl Iterator<Item = &DemoEvent> {
        events_slice_in_range(&self.events, start, end).iter()
    }

    pub fn round_at(&self, tick: Tick) -> Option<&RoundInfo> {
        round_at_tick(&self.rounds, tick)
    }
}

pub(crate) fn events_slice_in_range(events: &[DemoEvent], start: Tick, end: Tick) -> &[DemoEvent] {
    let lo = events.partition_point(|e| e.tick < start);
    let hi = events.partition_point(|e| e.tick <= end);
    &events[lo..hi.max(lo)]
}

fn build_event_counts(events: &events::BuiltEvents) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for (owner, count) in &events.duplicate_counts {
        counts.insert(format!("duplicate_{owner:?}"), *count);
    }
    // Preserve duplicate audit JSON in an auxiliary key is not ideal; cache deserialization
    // recomputes the duplicate map from the serialized event data when available.
    counts
}

#[cfg(test)]
mod tests;
