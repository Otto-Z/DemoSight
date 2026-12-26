//! Deterministic golden summaries and manifest comparison.
//!
//! This module intentionally summarizes the current `DemoDocument` output verbatim. V1
//! contains known duplicate event rows; the baseline must preserve those observed values
//! until the data-layer batch explicitly regenerates it after the fix.

use crate::samples::{SampleIdentity, sha256_hex};
use demosight_demo::DemoDocument;
use demosight_domain::{DemoEvent, EventKind, PlayerId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: u32 = 1;
pub const TOOL_VERSION: &str = "0.1.0";
pub const GOLDEN_MANIFEST_FILE: &str = "golden-manifest.json";

/// All existing `EventKind` keys, in a fixed order so zero-count categories are still listed.
pub const EVENT_KIND_KEYS: [(&str, EventKind); 19] = [
    ("RoundStart", EventKind::RoundStart),
    ("RoundEnd", EventKind::RoundEnd),
    ("Kill", EventKind::Kill),
    ("Damage", EventKind::Damage),
    ("Shot", EventKind::Shot),
    ("BombPickup", EventKind::BombPickup),
    ("BombDrop", EventKind::BombDrop),
    ("BombPlantStart", EventKind::BombPlantStart),
    ("BombPlanted", EventKind::BombPlanted),
    ("BombDefuse", EventKind::BombDefuse),
    ("BombExplode", EventKind::BombExplode),
    ("GrenadeThrow", EventKind::GrenadeThrow),
    ("GrenadeDetonate", EventKind::GrenadeDetonate),
    ("SmokeStart", EventKind::SmokeStart),
    ("SmokeEnd", EventKind::SmokeEnd),
    ("FireStart", EventKind::FireStart),
    ("FireEnd", EventKind::FireEnd),
    ("Blind", EventKind::Blind),
    ("Other", EventKind::Other),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenManifest {
    pub schema_version: u32,
    pub tool_version: String,
    pub v1_duplicate_baseline: bool,
    pub entries: Vec<GoldenEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenEntry {
    pub sample: SampleIdentity,
    pub map_name: String,
    pub tick_range: TickRange,
    pub tick_rate_from_demo: String,
    pub round_count: usize,
    pub players: Vec<PlayerSummary>,
    pub event_counts: Vec<EventCount>,
    pub raw_event_total: usize,
    pub raw_event_by_name: Vec<EventCount>,
    pub datasets: DatasetCounts,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickRange {
    pub first: i32,
    pub last: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSummary {
    pub identity: String,
    pub name: String,
    pub kills: u64,
    pub deaths: u64,
    pub assists: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventCount {
    pub kind: String,
    pub count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetCounts {
    pub kills: usize,
    pub shots: usize,
    pub damages: usize,
    pub smokes: usize,
    pub fires: usize,
    pub grenades: usize,
    pub tracks: usize,
    pub track_samples: usize,
}

/// Document-level data used to build a golden entry. This small pure input makes summary
/// logic independently unit-testable without external `.dem` files.
#[derive(Debug, Clone)]
pub struct DocumentData<'a> {
    pub map_name: &'a str,
    pub tick_first: i32,
    pub tick_last: i32,
    pub tick_rate: f32,
    pub round_count: usize,
    pub players: &'a [demosight_domain::PlayerInfo],
    pub events: &'a [DemoEvent],
    pub kills: usize,
    pub shots: usize,
    pub smokes: usize,
    pub fires: usize,
    pub grenades: usize,
    pub tracks: &'a [demosight_domain::PlayerTrack],
}

impl<'a> DocumentData<'a> {
    pub fn from_document(document: &'a DemoDocument) -> Self {
        let summary = document.summary();
        Self {
            map_name: &summary.map_name,
            tick_first: summary.first_tick.get(),
            tick_last: summary.last_tick.get(),
            tick_rate: summary.tick_rate,
            round_count: document.rounds().len(),
            players: document.players(),
            events: document.events(),
            kills: document.kills().len(),
            shots: document.shots().len(),
            smokes: document.smokes().len(),
            fires: document.fires().len(),
            grenades: document.grenades().len(),
            tracks: &[],
        }
    }
}

/// Build one deterministic golden entry from the current document data.
pub fn summarize_document(sample: SampleIdentity, data: &DocumentData<'_>) -> GoldenEntry {
    let assists_available = data.events.iter().any(|event| {
        event.kind == EventKind::Kill
            && (event.extra.get("assister").is_some()
                || event.extra.get("assister_entity_id").is_some())
    });
    let mut counts: BTreeMap<&'static str, u64> =
        EVENT_KIND_KEYS.iter().map(|(key, _)| (*key, 0)).collect();
    let mut raw_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut kills: BTreeMap<String, u64> = BTreeMap::new();
    let mut deaths: BTreeMap<String, u64> = BTreeMap::new();
    let mut assists: BTreeMap<String, u64> = BTreeMap::new();

    for event in data.events {
        let kind_key = event_kind_key(event.kind);
        if let Some(count) = counts.get_mut(kind_key) {
            *count += 1;
        }
        *raw_counts.entry(event.raw_name.clone()).or_default() += 1;
        if event.kind == EventKind::Kill {
            if let Some(actor) = &event.actor {
                *kills.entry(actor.display_key()).or_default() += 1;
            }
            if let Some(target) = &event.target {
                *deaths.entry(target.display_key()).or_default() += 1;
            }
            // V1 raw events do not provide a reliable, documented assist actor mapping in
            // DemoEvent. Never infer assists from another field; report 0 and flag it.
            if let Some(assist) = assist_actor_from_event(event) {
                *assists.entry(assist.display_key()).or_default() += 1;
            }
        }
    }

    let mut players: Vec<PlayerSummary> = data
        .players
        .iter()
        .map(|player| {
            let identity = player.id.display_key();
            PlayerSummary {
                kills: kills.get(&identity).copied().unwrap_or(0),
                deaths: deaths.get(&identity).copied().unwrap_or(0),
                assists: assists.get(&identity).copied().unwrap_or(0),
                identity,
                name: player.name.clone(),
            }
        })
        .collect();
    // Include event-only identities too: a malformed/partial demo should not silently drop them.
    let known: BTreeSet<String> = players
        .iter()
        .map(|player| player.identity.clone())
        .collect();
    let mut extras: BTreeSet<String> = kills
        .keys()
        .chain(deaths.keys())
        .chain(assists.keys())
        .filter(|identity| !known.contains(*identity))
        .cloned()
        .collect();
    for identity in extras.iter() {
        players.push(PlayerSummary {
            identity: identity.clone(),
            name: String::new(),
            kills: kills.get(identity).copied().unwrap_or(0),
            deaths: deaths.get(identity).copied().unwrap_or(0),
            assists: assists.get(identity).copied().unwrap_or(0),
        });
    }
    extras.clear();
    players.sort_by(|a, b| a.identity.cmp(&b.identity));

    let event_counts = EVENT_KIND_KEYS
        .iter()
        .map(|(key, _)| EventCount {
            kind: (*key).to_string(),
            count: counts.get(key).copied().unwrap_or(0),
        })
        .collect();
    let raw_event_by_name: Vec<EventCount> = raw_counts
        .into_iter()
        .map(|(name, count)| EventCount { kind: name, count })
        .collect();

    let mut flags = Vec::new();
    if data.events.is_empty() {
        flags.push("empty_timeline".to_string());
    }
    if !assists_available {
        flags.push("assists_unavailable_in_raw_data".to_string());
    }

    let track_samples = data.tracks.iter().map(|track| track.samples.len()).sum();
    GoldenEntry {
        sample,
        map_name: data.map_name.to_string(),
        tick_range: TickRange {
            first: data.tick_first,
            last: data.tick_last,
        },
        tick_rate_from_demo: format!("{:.3}", data.tick_rate),
        round_count: data.round_count,
        players,
        event_counts,
        raw_event_total: data.events.len(),
        raw_event_by_name,
        datasets: DatasetCounts {
            kills: data.kills,
            shots: data.shots,
            damages: data
                .events
                .iter()
                .filter(|event| event.kind == EventKind::Damage)
                .count(),
            smokes: data.smokes,
            fires: data.fires,
            grenades: data.grenades,
            tracks: data.tracks.len(),
            track_samples,
        },
        flags,
    }
}

fn event_kind_key(kind: EventKind) -> &'static str {
    EVENT_KIND_KEYS
        .iter()
        .find(|(_, candidate)| *candidate == kind)
        .map(|(key, _)| *key)
        .unwrap_or("Other")
}

fn assist_actor_from_event(event: &DemoEvent) -> Option<PlayerId> {
    let steam_id = event
        .extra
        .get("assister")
        .and_then(serde_json::Value::as_u64);
    let entity_id = event
        .extra
        .get("assister_entity_id")
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| i32::try_from(value).ok());
    if steam_id.is_none() && entity_id.is_none() {
        return None;
    }
    Some(PlayerId::new(steam_id, entity_id))
}

/// Compare actual entries against a saved manifest and return JSON-pointer-like paths.
/// Missing entries, extra entries, and any field difference are reported deterministically.
pub fn diff_manifests(expected: &GoldenManifest, actual: &GoldenManifest) -> Vec<String> {
    let mut differences = Vec::new();
    if expected.schema_version != actual.schema_version {
        differences.push(format!(
            "$.schema_version: expected {}, actual {}",
            expected.schema_version, actual.schema_version
        ));
    }
    if expected.tool_version != actual.tool_version {
        differences.push(format!(
            "$.tool_version: expected {:?}, actual {:?}",
            expected.tool_version, actual.tool_version
        ));
    }
    if expected.v1_duplicate_baseline != actual.v1_duplicate_baseline {
        differences.push(format!(
            "$.v1_duplicate_baseline: expected {}, actual {}",
            expected.v1_duplicate_baseline, actual.v1_duplicate_baseline
        ));
    }
    let expected_by_name: BTreeMap<&str, &GoldenEntry> = expected
        .entries
        .iter()
        .map(|entry| (entry.sample.file_name.as_str(), entry))
        .collect();
    let actual_by_name: BTreeMap<&str, &GoldenEntry> = actual
        .entries
        .iter()
        .map(|entry| (entry.sample.file_name.as_str(), entry))
        .collect();
    let all_names: BTreeSet<&str> = expected_by_name
        .keys()
        .chain(actual_by_name.keys())
        .copied()
        .collect();
    for name in all_names {
        let index = name;
        match (expected_by_name.get(name), actual_by_name.get(name)) {
            (Some(_expected_entry), None) => {
                differences.push(format!(
                    "$.entries[{index:?}]: missing from actual manifest"
                ));
            }
            (None, Some(_actual_entry)) => {
                differences.push(format!("$.entries[{index:?}]: unexpected extra entry"));
            }
            (Some(expected_entry), Some(actual_entry)) => {
                diff_value(
                    &format!("$.entries[{index:?}]"),
                    &serde_json::to_value(expected_entry).expect("entry serializes"),
                    &serde_json::to_value(actual_entry).expect("entry serializes"),
                    &mut differences,
                );
            }
            (None, None) => {}
        }
    }
    if expected
        .entries
        .iter()
        .map(|entry| entry.sample.file_name.as_str())
        .collect::<Vec<_>>()
        != actual
            .entries
            .iter()
            .map(|entry| entry.sample.file_name.as_str())
            .collect::<Vec<_>>()
        && differences.is_empty()
    {
        differences.push("$.entries: order differs".to_string());
    }
    differences
}

fn diff_value(
    path: &str,
    expected: &serde_json::Value,
    actual: &serde_json::Value,
    out: &mut Vec<String>,
) {
    use serde_json::Value;
    match (expected, actual) {
        (Value::Object(expected_map), Value::Object(actual_map)) => {
            let keys: BTreeSet<&str> = expected_map
                .keys()
                .chain(actual_map.keys())
                .map(String::as_str)
                .collect();
            for key in keys {
                let child = format!("{path}.{key}");
                match (expected_map.get(key), actual_map.get(key)) {
                    (Some(left), Some(right)) => diff_value(&child, left, right, out),
                    (Some(left), None) => out.push(format!("{child}: missing (expected {left})")),
                    (None, Some(right)) => {
                        out.push(format!("{child}: unexpected (actual {right})"))
                    }
                    (None, None) => {}
                }
            }
        }
        (Value::Array(left), Value::Array(right)) => {
            if left.len() != right.len() {
                out.push(format!(
                    "{path}: array length expected {}, actual {}",
                    left.len(),
                    right.len()
                ));
            }
            for (index, (l, r)) in left.iter().zip(right.iter()).enumerate() {
                diff_value(&format!("{path}[{index}]"), l, r, out);
            }
        }
        _ if expected != actual => {
            out.push(format!("{path}: expected {expected}, actual {actual}"));
        }
        _ => {}
    }
}

/// Pure manifest builder from already-summarized entries. Entries are sorted by file name and
/// duplicate sample names are rejected rather than overwritten silently.
pub fn build_manifest(entries: Vec<GoldenEntry>) -> Result<GoldenManifest, GoldenError> {
    let mut sorted = entries;
    sorted.sort_by(|a, b| a.sample.file_name.cmp(&b.sample.file_name));
    for pair in sorted.windows(2) {
        if pair[0].sample.file_name == pair[1].sample.file_name {
            return Err(GoldenError::Invalid(format!(
                "duplicate sample file name in manifest: {}",
                pair[0].sample.file_name
            )));
        }
    }
    Ok(GoldenManifest {
        schema_version: SCHEMA_VERSION,
        tool_version: TOOL_VERSION.to_string(),
        v1_duplicate_baseline: false,
        entries: sorted,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoldenError {
    Invalid(String),
    Io(String),
}

impl fmt::Display for GoldenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for GoldenError {}

pub fn manifest_json(manifest: &GoldenManifest) -> Result<Vec<u8>, GoldenError> {
    let mut bytes = serde_json::to_vec_pretty(manifest).map_err(|error| {
        GoldenError::Invalid(format!("cannot serialize golden manifest: {error}"))
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Write a manifest atomically in the same directory. Existing baselines are only replaced when
/// the caller explicitly requested update mode.
pub fn write_manifest(path: &Path, manifest: &GoldenManifest) -> Result<(), GoldenError> {
    let bytes = manifest_json(manifest)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| {
        GoldenError::Io(format!(
            "cannot create golden directory {}: {error}",
            parent.display()
        ))
    })?;
    let temp = temp_manifest_path(path);
    fs::write(&temp, bytes).map_err(|error| {
        GoldenError::Io(format!(
            "cannot write temporary golden file {}: {error}",
            temp.display()
        ))
    })?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        GoldenError::Io(format!(
            "cannot publish golden manifest {}: {error}",
            path.display()
        ))
    })
}

fn temp_manifest_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| GOLDEN_MANIFEST_FILE.to_string());
    path.with_file_name(format!("{name}.{}.tmp", std::process::id()))
}

pub fn read_manifest(path: &Path) -> Result<GoldenManifest, GoldenError> {
    let bytes = fs::read(path).map_err(|error| {
        GoldenError::Io(format!(
            "cannot read golden manifest {}: {error}",
            path.display()
        ))
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        GoldenError::Invalid(format!(
            "cannot parse golden manifest {}: {error}",
            path.display()
        ))
    })
}

/// Default golden directory: `DEMOSIGHT_GOLDEN_DIR` (or legacy `OTTO_GOLDEN_DIR`) when set,
/// otherwise `docs/batches/goldens` in the current worktree. The manifest contains no absolute paths.
pub fn golden_dir(cli: Option<&Path>) -> PathBuf {
    if let Some(dir) = cli {
        return dir.to_path_buf();
    }
    if let Some(value) = std::env::var("DEMOSIGHT_GOLDEN_DIR")
        .or_else(|_| std::env::var("OTTO_GOLDEN_DIR"))
        .ok()
        && !value.trim().is_empty()
    {
        return PathBuf::from(value);
    }
    PathBuf::from("docs").join("batches").join("goldens")
}

pub fn manifest_digest(manifest: &GoldenManifest) -> String {
    manifest_json(manifest)
        .map(|bytes| sha256_hex(&bytes))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{PlayerInfo, PlayerTrack, Team};

    fn sample(name: &str) -> SampleIdentity {
        SampleIdentity {
            file_name: name.to_string(),
            size_bytes: 123,
            sha256: sha256_hex(name.as_bytes()),
        }
    }

    fn player(id: PlayerId, name: &str) -> PlayerInfo {
        PlayerInfo {
            id,
            name: name.to_string(),
            last_team: Team::CounterTerrorist,
            team_clan_name: None,
        }
    }

    fn event(
        kind: EventKind,
        raw: &str,
        actor: Option<PlayerId>,
        target: Option<PlayerId>,
    ) -> DemoEvent {
        DemoEvent {
            kind,
            raw_name: raw.to_string(),
            actor,
            target,
            ..DemoEvent::default()
        }
    }

    fn sample_data() -> (Vec<PlayerInfo>, Vec<DemoEvent>) {
        let alice = PlayerId::new(Some(10), Some(1));
        let bob = PlayerId::new(Some(20), Some(2));
        let players = vec![player(bob.clone(), "Bob"), player(alice.clone(), "Alice")];
        let events = vec![
            event(
                EventKind::Kill,
                "player_death",
                Some(alice.clone()),
                Some(bob.clone()),
            ),
            event(
                EventKind::Kill,
                "player_death",
                Some(alice.clone()),
                Some(bob.clone()),
            ),
            event(EventKind::Shot, "weapon_fire", Some(alice), None),
            event(EventKind::RoundStart, "round_start", None, None),
        ];
        (players, events)
    }

    #[test]
    fn summary_has_all_categories_players_and_preserves_duplicates() {
        let (players, events) = sample_data();
        let data = DocumentData {
            map_name: "de_dust2",
            tick_first: 100,
            tick_last: 900,
            tick_rate: 64.0,
            round_count: 3,
            players: &players,
            events: &events,
            kills: 2,
            shots: 1,
            smokes: 1,
            fires: 2,
            grenades: 3,
            tracks: &[],
        };
        let entry = summarize_document(sample("a.dem"), &data);
        assert_eq!(entry.sample.file_name, "a.dem");
        assert_eq!(entry.map_name, "de_dust2");
        assert_eq!(
            entry.tick_range,
            TickRange {
                first: 100,
                last: 900
            }
        );
        assert_eq!(entry.round_count, 3);
        assert_eq!(entry.players.len(), 2);
        assert_eq!(entry.players[0].identity, "steam:10");
        assert_eq!(entry.players[0].kills, 2);
        assert_eq!(entry.players[0].deaths, 0);
        assert_eq!(entry.players[0].assists, 0);
        assert_eq!(entry.players[1].identity, "steam:20");
        assert_eq!(entry.players[1].deaths, 2);
        assert_eq!(entry.event_counts.len(), 19);
        assert_eq!(
            entry
                .event_counts
                .iter()
                .find(|c| c.kind == "Kill")
                .unwrap()
                .count,
            2
        );
        assert_eq!(
            entry
                .event_counts
                .iter()
                .find(|c| c.kind == "Shot")
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            entry
                .event_counts
                .iter()
                .find(|c| c.kind == "Other")
                .unwrap()
                .count,
            0
        );
        assert_eq!(entry.raw_event_total, 4);
        assert_eq!(
            entry
                .raw_event_by_name
                .iter()
                .find(|c| c.kind == "player_death")
                .unwrap()
                .count,
            2
        );
        assert!(
            entry
                .flags
                .iter()
                .any(|flag| flag == "empty_timeline" || flag == "assists_unavailable_in_raw_data")
        );
        assert!(
            entry
                .flags
                .iter()
                .any(|flag| flag == "assists_unavailable_in_raw_data")
        );
    }

    #[test]
    fn assists_use_explicit_raw_assister_fields_only() {
        let (players, mut events) = sample_data();
        events[0].extra = serde_json::json!({"assister": 30_u64, "assister_entity_id": 3});
        events[1].extra = serde_json::json!({"assister": serde_json::Value::Null});
        let data = DocumentData {
            map_name: "de_dust2",
            tick_first: 1,
            tick_last: 2,
            tick_rate: 64.0,
            round_count: 1,
            players: &players,
            events: &events,
            kills: 2,
            shots: 1,
            smokes: 0,
            fires: 0,
            grenades: 0,
            tracks: &[],
        };
        let entry = summarize_document(sample("assist.dem"), &data);
        let assister = entry
            .players
            .iter()
            .find(|player| player.identity == "steam:30")
            .expect("assister identity is retained");
        assert_eq!(assister.assists, 1);
        assert!(
            !entry
                .flags
                .iter()
                .any(|flag| flag == "assists_unavailable_in_raw_data")
        );
    }

    #[test]
    fn manifest_is_deterministic_and_comparison_reports_changed_field() {
        let (players, events) = sample_data();
        let data = DocumentData {
            map_name: "de_dust2",
            tick_first: 1,
            tick_last: 2,
            tick_rate: 64.0,
            round_count: 1,
            players: &players,
            events: &events,
            kills: 2,
            shots: 1,
            smokes: 0,
            fires: 0,
            grenades: 0,
            tracks: &[],
        };
        let first = build_manifest(vec![summarize_document(sample("a.dem"), &data)]).unwrap();
        let second = build_manifest(vec![summarize_document(sample("a.dem"), &data)]).unwrap();
        assert_eq!(
            manifest_json(&first).unwrap(),
            manifest_json(&second).unwrap()
        );
        assert!(diff_manifests(&first, &second).is_empty());

        let mut changed = first.clone();
        changed.entries[0]
            .event_counts
            .iter_mut()
            .find(|entry| entry.kind == "Kill")
            .unwrap()
            .count = 1;
        let diff = diff_manifests(&first, &changed);
        assert!(
            diff.iter()
                .any(|line| line.contains("$.entries[\"a.dem\"].event_counts[2].count"))
        );
        assert!(
            diff.iter()
                .any(|line| line.contains("expected 2, actual 1"))
        );
    }

    #[test]
    fn comparison_reports_missing_extra_and_tick_difference() {
        let (players, events) = sample_data();
        let data = DocumentData {
            map_name: "de_dust2",
            tick_first: 1,
            tick_last: 2,
            tick_rate: 64.0,
            round_count: 1,
            players: &players,
            events: &events,
            kills: 2,
            shots: 1,
            smokes: 0,
            fires: 0,
            grenades: 0,
            tracks: &[],
        };
        let baseline = build_manifest(vec![summarize_document(sample("a.dem"), &data)]).unwrap();
        let mut changed = baseline.clone();
        changed.entries[0].tick_range.last = 3;
        let diff = diff_manifests(&baseline, &changed);
        assert!(diff.iter().any(|line| line.contains("tick_range.last")));
        let extra = build_manifest(vec![
            summarize_document(sample("a.dem"), &data),
            summarize_document(sample("b.dem"), &data),
        ])
        .unwrap();
        assert!(
            diff_manifests(&baseline, &extra)
                .iter()
                .any(|line| line.contains("unexpected extra entry"))
        );
        assert!(
            diff_manifests(&extra, &baseline)
                .iter()
                .any(|line| line.contains("missing from actual manifest"))
        );
    }

    #[test]
    fn write_read_roundtrip_and_no_absolute_paths() {
        let dir =
            std::env::temp_dir().join(format!("demosight-testkit-golden-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (players, events) = sample_data();
        let data = DocumentData {
            map_name: "de_anubis",
            tick_first: 0,
            tick_last: 10,
            tick_rate: 64.0,
            round_count: 0,
            players: &players,
            events: &events,
            kills: 2,
            shots: 1,
            smokes: 0,
            fires: 0,
            grenades: 0,
            tracks: &[],
        };
        let manifest = build_manifest(vec![summarize_document(sample("x.dem"), &data)]).unwrap();
        let path = dir.join(GOLDEN_MANIFEST_FILE);
        write_manifest(&path, &manifest).unwrap();
        let loaded = read_manifest(&path).unwrap();
        assert_eq!(manifest, loaded);
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&std::env::temp_dir().to_string_lossy().to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_file_names_are_rejected() {
        let (players, events) = sample_data();
        let data = DocumentData {
            map_name: "de_dust2",
            tick_first: 0,
            tick_last: 0,
            tick_rate: 64.0,
            round_count: 0,
            players: &players,
            events: &events,
            kills: 2,
            shots: 1,
            smokes: 0,
            fires: 0,
            grenades: 0,
            tracks: &[],
        };
        let error = build_manifest(vec![
            summarize_document(sample("same.dem"), &data),
            summarize_document(sample("same.dem"), &data),
        ])
        .unwrap_err();
        assert!(error.to_string().contains("duplicate sample file name"));
        let _ = PlayerTrack {
            id: PlayerId::new(None, None),
            name: String::new(),
            samples: Vec::new(),
        };
    }
}
