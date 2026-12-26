//! A1 acceptance probes: TickStore truth checks, event invariants, scoreboard
//! cross-checks, cache trajectories, and release cache-mode measurements.
//!
//! This module only consumes public demosight-demo accessors and the external sample
//! library. It never launches CS2 and never writes into the sample directory.

use demosight_demo::cache::{
    CACHE_FORMAT_VERSION, CacheKey, CacheOptions, CacheStatus, cache_path_for,
};
use demosight_demo::events::kill_semantic_key;
use demosight_demo::{DemoDocument, LoadProgress, LoadStage, OpenOptions};
use demosight_domain::{EventKind, PlayerId, Tick};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions as FsOpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const A1_PERF_MARKER: &str = "## A1 TickStore 缓存性能（release，实测）";
pub const COLD_LIMIT_MS: u64 = 10_000;
pub const WARM_LIMIT_MS: u64 = 2_000;

#[derive(Debug, Clone, Serialize)]
pub struct TickStoreCheck {
    pub sample: String,
    pub tick: i32,
    pub player: String,
    pub position_match: bool,
    pub view_match: bool,
    pub health_match: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct TickStoreSampleReport {
    pub sample: String,
    pub tick_first: i32,
    pub tick_last: i32,
    pub tick_rate: f32,
    pub tick_store_bytes: usize,
    pub velocity_storage: String,
    pub candidate_count: u64,
    pub requested: usize,
    pub checked: usize,
    pub mismatches: Vec<String>,
    pub checks: Vec<TickStoreCheck>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct TickStoreVerification {
    pub seed: u64,
    pub requested_total: usize,
    pub checked_total: usize,
    pub mismatch_count: usize,
    pub samples: Vec<TickStoreSampleReport>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct EventSampleReport {
    pub sample: String,
    pub event_count: usize,
    pub kill_count: usize,
    pub kill_timeline_count: usize,
    pub typed_counts: BTreeMap<String, usize>,
    pub duplicate_kill_keys: usize,
    pub sequence_mismatches: Vec<String>,
    pub round_attribution_mismatches: usize,
    pub duplicate_source_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct EventVerification {
    pub samples: Vec<EventSampleReport>,
    pub mismatch_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsRow {
    pub player: String,
    pub ours: [u32; 3],
    pub awpy: [u32; 3],
    pub equal: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct StatsSampleReport {
    pub sample: String,
    pub rows: Vec<StatsRow>,
    pub mismatch_count: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct StatsVerification {
    pub samples: Vec<StatsSampleReport>,
    pub mismatch_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheOpenStep {
    pub step: String,
    pub wall_ms: u64,
    pub status: String,
    pub tick_store_bytes: usize,
    pub stages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CacheTrajectoryReport {
    pub sample: String,
    pub cache_dir: String,
    pub steps: Vec<CacheOpenStep>,
    pub rebuilt_cache_exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A1PerfRow {
    pub date_utc: String,
    pub git_commit: String,
    pub profile: String,
    pub mode: String,
    pub sample: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub run: usize,
    pub parse_wall_ms: u64,
    pub cache_status: String,
    pub tick_store_bytes: usize,
    pub first_tick: i32,
    pub last_tick: i32,
    pub tick_rate: f32,
    pub actual_minutes: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct A1PerfReport {
    pub mode: String,
    pub sample: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub cache_dir: String,
    pub warmup: Option<A1PerfRow>,
    pub rows: Vec<A1PerfRow>,
    pub worst_parse_wall_ms: u64,
    pub limit_ms: u64,
    pub threshold_pass: bool,
    pub profile: String,
    pub commit: String,
}

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn name_seed(name: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in name.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

fn same_position(
    a: Option<demosight_domain::WorldPoint>,
    b: Option<demosight_domain::WorldPoint>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.x.to_bits() == b.x.to_bits()
                && a.y.to_bits() == b.y.to_bits()
                && a.z.to_bits() == b.z.to_bits()
        }
        _ => false,
    }
}

pub fn verify_tickstore_sample(
    document: &DemoDocument,
    sample: &str,
    count: usize,
    seed: u64,
) -> Result<TickStoreSampleReport, String> {
    let store = document.tick_store();
    let tick_count = store.tick_count();
    if tick_count == 0 || store.players.is_empty() {
        return Err(format!("{sample}: TickStore is empty"));
    }
    let mut candidate_count = 0_u64;
    for column in &store.players {
        if column.id.is_steam_identity() {
            candidate_count += column
                .alive
                .iter()
                .zip(column.pos_valid.iter())
                .filter(|(alive, valid)| **alive && **valid)
                .count() as u64;
        }
    }
    let mut report = TickStoreSampleReport {
        sample: sample.to_string(),
        tick_first: store.first_tick,
        tick_last: store.last_tick,
        tick_rate: store.tick_rate,
        tick_store_bytes: store.memory_bytes(),
        velocity_storage: format!("{:?}", store.velocity_storage),
        candidate_count,
        requested: count,
        ..TickStoreSampleReport::default()
    };
    let mut rng = SplitMix64::new(seed ^ name_seed(sample));
    let mut picked = BTreeSet::new();
    let mut attempts = 0_u64;
    let max_attempts = u64::from((count as u32).max(1)).saturating_mul(100_000);
    while report.checked < count && attempts < max_attempts {
        attempts += 1;
        let row_index = (rng.next() % tick_count as u64) as usize;
        let player_index = (rng.next() % store.players.len() as u64) as usize;
        let column = &store.players[player_index];
        if !column.id.is_steam_identity()
            || !column.alive[row_index]
            || !column.pos_valid[row_index]
        {
            continue;
        }
        let tick = store.first_tick + row_index as i32;
        if !picked.insert((player_index, row_index)) {
            continue;
        }
        let Some(state) = store.player_row(&column.id, tick) else {
            report.mismatches.push(format!(
                "{sample} tick={tick} player={} missing TickStore row",
                column.id.display_key()
            ));
            report.checked += 1;
            continue;
        };
        let snapshot = match document.snapshot_at(tick) {
            Ok(value) => value,
            Err(error) => {
                report.mismatches.push(format!(
                    "{sample} tick={tick} player={} snapshot error: {error}",
                    column.id.display_key()
                ));
                report.checked += 1;
                continue;
            }
        };
        let matches: Vec<_> = snapshot
            .players
            .iter()
            .filter(|player| player.id == column.id)
            .collect();
        if matches.len() != 1 {
            report.mismatches.push(format!(
                "{sample} tick={tick} player={} snapshot identity count={} (expected 1)",
                column.id.display_key(),
                matches.len()
            ));
            report.checked += 1;
            continue;
        }
        let truth = matches[0];
        let position_match = same_position(state.position, truth.position);
        let view_match = state.view.pitch.to_bits() == truth.view.pitch.to_bits()
            && state.view.yaw.to_bits() == truth.view.yaw.to_bits();
        let health_match = state.health == truth.health;
        if !position_match || !view_match || !health_match {
            report.mismatches.push(format!(
                "{sample} tick={tick} player={} store(pos={:?},view={:?},hp={}) truth(pos={:?},view={:?},hp={})",
                column.id.display_key(),
                state.position,
                state.view,
                state.health,
                truth.position,
                truth.view,
                truth.health
            ));
        }
        report.checks.push(TickStoreCheck {
            sample: sample.to_string(),
            tick,
            player: column.id.display_key(),
            position_match,
            view_match,
            health_match,
        });
        report.checked += 1;
    }
    if report.checked < count {
        report.mismatches.push(format!(
            "{sample}: only {} of {count} samples found after {attempts} attempts (candidates={candidate_count})",
            report.checked
        ));
    }
    Ok(report)
}

fn join_tickstore(report: &mut TickStoreVerification, sample_report: TickStoreSampleReport) {
    report.checked_total += sample_report.checked;
    report.mismatch_count += sample_report.mismatches.len();
    report.samples.push(sample_report);
}

pub fn new_tickstore_verification(seed: u64, requested_total: usize) -> TickStoreVerification {
    TickStoreVerification {
        seed,
        requested_total,
        ..TickStoreVerification::default()
    }
}

pub fn add_tickstore_sample(
    report: &mut TickStoreVerification,
    sample_report: TickStoreSampleReport,
) {
    join_tickstore(report, sample_report);
}

pub fn verify_events_sample(document: &DemoDocument, sample: &str) -> EventSampleReport {
    let events = document.events();
    let mut sequence_mismatches = Vec::new();
    for pair in events.windows(2) {
        if pair[0].tick > pair[1].tick {
            sequence_mismatches.push(format!(
                "tick sequence decreases: {} after {}",
                pair[1].tick, pair[0].tick
            ));
            break;
        }
    }
    for (index, event) in events.iter().enumerate() {
        let expected = demosight_demo::events::round_at_tick(document.rounds(), event.tick)
            .map(|round| round.number);
        if event.round != expected {
            sequence_mismatches.push(format!(
                "event[{index}] tick={} round={:?} expected={:?}",
                event.tick, event.round, expected
            ));
        }
    }
    let mut kill_keys = BTreeSet::new();
    let mut duplicate_kill_keys = 0_usize;
    for event in document.kills() {
        if !kill_keys.insert(kill_semantic_key(event)) {
            duplicate_kill_keys += 1;
        }
    }
    let timeline_kills = events
        .iter()
        .filter(|event| event.kind == EventKind::Kill)
        .count();
    let typed_counts = BTreeMap::from([
        ("kills".to_string(), document.kills().len()),
        ("damages".to_string(), document.damages().len()),
        ("shots".to_string(), document.shots().len()),
        ("bombs".to_string(), document.bombs().len()),
        ("blinds".to_string(), document.blinds().len()),
    ]);
    let duplicate_source_counts = document
        .duplicate_counts()
        .iter()
        .map(|(owner, count)| (format!("{owner:?}"), *count))
        .collect();
    if timeline_kills != document.kills().len() {
        sequence_mismatches.push(format!(
            "timeline Kill count {} != kills() {}",
            timeline_kills,
            document.kills().len()
        ));
    }
    if timeline_kills > events.len()
        || events
            .iter()
            .filter(|e| e.kind == EventKind::Kill)
            .any(|e| e.raw_name != "player_death")
    {
        sequence_mismatches.push("timeline contains malformed Kill rows".to_string());
    }
    EventSampleReport {
        sample: sample.to_string(),
        event_count: events.len(),
        kill_count: document.kills().len(),
        kill_timeline_count: timeline_kills,
        typed_counts,
        duplicate_kill_keys,
        sequence_mismatches,
        round_attribution_mismatches: 0,
        duplicate_source_counts,
    }
}

pub fn add_event_sample(report: &mut EventVerification, sample_report: EventSampleReport) {
    report.mismatch_count += sample_report.duplicate_kill_keys
        + sample_report.sequence_mismatches.len()
        + sample_report.round_attribution_mismatches;
    report.samples.push(sample_report);
}

pub fn verify_stats_sample(
    document: &DemoDocument,
    sample: &str,
) -> Result<StatsSampleReport, String> {
    let mut ours: BTreeMap<u64, [u32; 3]> = BTreeMap::new();
    for row in document.scoreboard() {
        if let Some(steam_id) = row.player.steam_id.filter(|id| *id != 0) {
            ours.insert(steam_id, [row.kills, row.deaths, row.assists]);
        }
    }
    let independent = document
        .independent_awpy_scoreboard()
        .map_err(|error| format!("{sample}: independent awpy stats failed: {error}"))?;
    let mut truth: BTreeMap<u64, [u32; 3]> = BTreeMap::new();
    for row in &independent {
        if row.steamid != 0 {
            truth.insert(
                row.steamid,
                [
                    u32::try_from(row.kills).unwrap_or(0),
                    u32::try_from(row.deaths).unwrap_or(0),
                    u32::try_from(row.assists).unwrap_or(0),
                ],
            );
        }
    }
    let mut ids: BTreeSet<u64> = ours.keys().copied().collect();
    ids.extend(truth.keys().copied());
    let mut rows = Vec::with_capacity(ids.len());
    let mut mismatch_count = 0_usize;
    for steam_id in ids {
        let our = ours.get(&steam_id).copied().unwrap_or([0, 0, 0]);
        let awpy = truth.get(&steam_id).copied().unwrap_or([0, 0, 0]);
        let equal = our == awpy;
        if !equal {
            mismatch_count += 1;
        }
        rows.push(StatsRow {
            player: PlayerId::canonical(Some(steam_id), None).display_key(),
            ours: our,
            awpy,
            equal,
        });
    }
    Ok(StatsSampleReport {
        sample: sample.to_string(),
        rows,
        mismatch_count,
    })
}

pub fn add_stats_sample(report: &mut StatsVerification, sample_report: StatsSampleReport) {
    report.mismatch_count += sample_report.mismatch_count;
    report.samples.push(sample_report);
}

fn stages_text(stages: &[LoadProgress]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for progress in stages {
        let label = format!(
            "{:?}:{:.1}:{:.1}",
            progress.stage, progress.stage_percent, progress.percent
        );
        if out.last().is_none_or(|last| last != &label) {
            out.push(label);
        }
    }
    out
}

fn open_once(
    path: &Path,
    options: &OpenOptions,
) -> Result<(DemoDocument, u64, Vec<LoadProgress>), String> {
    let started = Instant::now();
    let mut stages = Vec::new();
    let document =
        DemoDocument::open_with_progress(path, options.clone(), |progress| stages.push(progress))
            .map_err(|error| error.to_string())?;
    Ok((document, started.elapsed().as_millis() as u64, stages))
}

pub fn verify_cache_trajectory(
    path: &Path,
    sample: &str,
    cache_dir: &Path,
) -> Result<CacheTrajectoryReport, String> {
    let options = CacheOptions::with_dir(cache_dir);
    let mut report = CacheTrajectoryReport {
        sample: sample.to_string(),
        cache_dir: cache_dir.display().to_string(),
        ..CacheTrajectoryReport::default()
    };
    let mut push_step =
        |step: &str, document: &DemoDocument, wall_ms: u64, stages: &[LoadProgress]| {
            report.steps.push(CacheOpenStep {
                step: step.to_string(),
                wall_ms,
                status: format!("{:?}", document.cache_status()),
                tick_store_bytes: document.tick_store().memory_bytes(),
                stages: stages_text(stages),
            });
        };
    let (first, wall_ms, stages) = open_once(path, &OpenOptions::with_cache(options.clone()))?;
    if first.cache_status() != CacheStatus::Miss {
        return Err(format!(
            "{sample}: first isolated open was {:?}, expected Miss",
            first.cache_status()
        ));
    }
    for required in [
        LoadStage::CacheLookup,
        LoadStage::Events,
        LoadStage::Rounds,
        LoadStage::TickStore,
        LoadStage::WriteCache,
        LoadStage::Complete,
    ] {
        if !stages.iter().any(|p| p.stage == required) {
            return Err(format!("{sample}: cold progress missing {required:?}"));
        }
    }
    push_step("first_miss", &first, wall_ms, &stages);
    drop(first);
    let (second, wall_ms, stages) = open_once(path, &OpenOptions::with_cache(options.clone()))?;
    if second.cache_status() != CacheStatus::Hit {
        return Err(format!(
            "{sample}: second isolated open was {:?}, expected Hit; diagnostics={:?}",
            second.cache_status(),
            second
                .diagnostics()
                .iter()
                .map(|d| format!("{}:{}:{}", d.code, d.title, d.detail))
                .collect::<Vec<_>>()
        ));
    }
    for required in [
        LoadStage::CacheLookup,
        LoadStage::LoadCache,
        LoadStage::Complete,
    ] {
        if !stages.iter().any(|p| p.stage == required) {
            return Err(format!("{sample}: hot progress missing {required:?}"));
        }
    }
    push_step("second_hit", &second, wall_ms, &stages);
    drop(second);
    let key =
        CacheKey::from_source(path, CACHE_FORMAT_VERSION).map_err(|error| error.to_string())?;
    let cache_path = cache_path_for(&options, &key);
    let mut bytes = std::fs::read(&cache_path).map_err(|error| {
        format!(
            "{sample}: cannot read isolated cache {}: {error}",
            cache_path.display()
        )
    })?;
    if bytes.is_empty() {
        return Err(format!("{sample}: isolated cache is empty"));
    }
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5A;
    std::fs::write(&cache_path, bytes).map_err(|error| error.to_string())?;
    let (third, wall_ms, stages) = open_once(path, &OpenOptions::with_cache(options.clone()))?;
    if third.cache_status() != CacheStatus::CorruptRebuilt {
        return Err(format!(
            "{sample}: corrupted cache open was {:?}, expected CorruptRebuilt",
            third.cache_status()
        ));
    }
    push_step("corrupt_rebuilt", &third, wall_ms, &stages);
    drop(third);
    let (fourth, wall_ms, stages) = open_once(path, &OpenOptions::with_cache(options))?;
    if fourth.cache_status() != CacheStatus::Hit {
        return Err(format!(
            "{sample}: rebuilt cache reopen was {:?}, expected Hit",
            fourth.cache_status()
        ));
    }
    push_step("rebuilt_hit", &fourth, wall_ms, &stages);
    report.rebuilt_cache_exists = cache_path.exists();
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn run_summary(
    mode: &str,
    sample: &str,
    size_bytes: u64,
    sha256: &str,
    date_utc: &str,
    commit: &str,
    profile: &str,
    run: usize,
    document: &DemoDocument,
    wall_ms: u64,
) -> A1PerfRow {
    let store = document.tick_store();
    let actual_minutes = if store.tick_rate > 0.0 {
        f64::from(store.last_tick - store.first_tick) / f64::from(store.tick_rate) / 60.0
    } else {
        0.0
    };
    A1PerfRow {
        date_utc: date_utc.to_string(),
        git_commit: commit.to_string(),
        profile: profile.to_string(),
        mode: mode.to_string(),
        sample: sample.to_string(),
        size_bytes,
        sha256: sha256.to_string(),
        run,
        parse_wall_ms: wall_ms,
        cache_status: format!("{:?}", document.cache_status()),
        tick_store_bytes: store.memory_bytes(),
        first_tick: store.first_tick,
        last_tick: store.last_tick,
        tick_rate: store.tick_rate,
        actual_minutes,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn measure_a1_perf(
    path: &Path,
    sample: &str,
    size_bytes: u64,
    sha256: &str,
    cache_root: &Path,
    mode: &str,
    repetitions: usize,
    date_utc: &str,
    commit: &str,
    profile: &str,
) -> Result<A1PerfReport, String> {
    if repetitions == 0 {
        return Err("repetitions must be positive".into());
    }
    let mut rows = Vec::new();
    let mut warmup = None;
    match mode {
        "cold" => {
            for run in 1..=repetitions {
                let dir: PathBuf = cache_root.join(format!("cold-{run}"));
                let options = OpenOptions::with_cache(CacheOptions::with_dir(&dir));
                let (document, wall_ms, _) = open_once(path, &options)?;
                if document.cache_status() != CacheStatus::Miss {
                    return Err(format!(
                        "{sample}: cold run {run} status was {:?}, expected Miss",
                        document.cache_status()
                    ));
                }
                rows.push(run_summary(
                    mode, sample, size_bytes, sha256, date_utc, commit, profile, run, &document,
                    wall_ms,
                ));
            }
        }
        "warm" => {
            let dir = cache_root.join("warm");
            let options = OpenOptions::with_cache(CacheOptions::with_dir(&dir));
            let (document, wall_ms, _) = open_once(path, &options)?;
            if document.cache_status() != CacheStatus::Miss {
                return Err(format!(
                    "{sample}: warm-up status was {:?}, expected Miss in isolated cache",
                    document.cache_status()
                ));
            }
            warmup = Some(run_summary(
                "warmup", sample, size_bytes, sha256, date_utc, commit, profile, 0, &document,
                wall_ms,
            ));
            drop(document);
            for run in 1..=repetitions {
                let (document, wall_ms, _) = open_once(path, &options)?;
                if document.cache_status() != CacheStatus::Hit {
                    return Err(format!(
                        "{sample}: warm run {run} status was {:?}, expected Hit",
                        document.cache_status()
                    ));
                }
                rows.push(run_summary(
                    mode, sample, size_bytes, sha256, date_utc, commit, profile, run, &document,
                    wall_ms,
                ));
            }
        }
        other => return Err(format!("unknown perf mode {other}; expected cold or warm")),
    }
    let worst_parse_wall_ms = rows.iter().map(|row| row.parse_wall_ms).max().unwrap_or(0);
    let limit_ms = if mode == "cold" {
        COLD_LIMIT_MS
    } else {
        WARM_LIMIT_MS
    };
    Ok(A1PerfReport {
        mode: mode.to_string(),
        sample: sample.to_string(),
        size_bytes,
        sha256: sha256.to_string(),
        cache_dir: cache_root.display().to_string(),
        warmup,
        rows,
        worst_parse_wall_ms,
        limit_ms,
        threshold_pass: worst_parse_wall_ms <= limit_ms,
        profile: profile.to_string(),
        commit: commit.to_string(),
    })
}

fn perf_markdown_row(row: &A1PerfRow) -> String {
    format!(
        "| {} | `{}` | {} | {} | `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {:.3} | {:.2} |",
        row.date_utc,
        row.git_commit,
        row.profile,
        row.mode,
        row.sample,
        row.size_bytes,
        row.sha256,
        row.run,
        row.parse_wall_ms,
        row.cache_status,
        row.tick_store_bytes,
        row.first_tick,
        row.last_tick,
        row.tick_rate,
        row.actual_minutes
    )
}

/// Append A1 rows in a dedicated section so the historical A0 perf table is
/// preserved byte-for-byte. The file is opened in append mode only.
pub fn append_a1_perf_rows(log_path: &Path, report: &A1PerfReport) -> Result<(), String> {
    if report.rows.is_empty() {
        return Err("refusing to append empty A1 perf rows".into());
    }
    let existing = if log_path.exists() {
        std::fs::read_to_string(log_path).map_err(|error| error.to_string())?
    } else {
        String::from("# DemoSight 性能日志\n")
    };
    let mut file = FsOpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .map_err(|error| format!("cannot append {}: {error}", log_path.display()))?;
    let mut text = String::new();
    if !existing.ends_with('\n') {
        text.push('\n');
    }
    if !existing.contains(A1_PERF_MARKER) {
        text.push('\n');
        text.push_str(A1_PERF_MARKER);
        text.push_str("\n\n> 由 `demosight-testkit a1-perf` 追加；release 独立进程逐次打开，冷模式每次拥有全新隔离 cache 目录，热模式先预热再连续打开同一 key。数字为实测值，不修改上方历史表。\n\n");
        text.push_str("| date_utc | git_commit | profile | mode | sample | size_bytes | sha256 | run | parse_wall_ms | cache_status | tick_store_bytes | first_tick | last_tick | tick_rate | actual_minutes |\n");
        text.push_str("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n");
    }
    for row in &report.rows {
        text.push_str(&perf_markdown_row(row));
        text.push('\n');
    }
    file.write_all(text.as_bytes())
        .map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(())
}

/// Deterministic summary helper used by unit tests and the CLI.
pub fn count_unique_players(rows: &[StatsRow]) -> usize {
    rows.iter()
        .map(|row| row.player.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

pub fn tick_label(tick: i32) -> Tick {
    Tick(tick)
}
