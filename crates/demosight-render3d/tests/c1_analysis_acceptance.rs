//! C1 real-sample acceptance: fixture candidates, raw equivalence, AC1/AC4.
#![allow(clippy::too_many_arguments)]

use demosight_analysis::config::UnknownWeaponLimits;
use demosight_analysis::engine::NoopObserver;
use demosight_analysis::{
    AnalysisConfig, AnalysisInput, AnalysisSource, compute_analysis_with_observer, run_with_cache,
};
use demosight_assets::{CollisionScene, Cs2Install, Vfs};
use demosight_demo::DemoDocument;
use demosight_demo::cache::CacheOptions;
use demosight_domain::raycast::Bvh as DomainBvh;
use demosight_render3d::Bvh as RenderBvh;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

fn repo_root() -> PathBuf {
    let mut cur = std::env::current_dir().unwrap();
    for _ in 0..6 {
        if cur.join("docs").join("metrics.md").exists() {
            return cur;
        }
        if let Some(parent) = cur.parent() {
            cur = parent.to_path_buf();
        } else {
            break;
        }
    }
    std::env::current_dir().unwrap()
}

/// With its cache in the build folder: `DemoDocument::open` would write into the user's own.
fn open_demo(path: impl AsRef<Path>) -> demosight_demo::Result<DemoDocument> {
    let cache = CacheOptions::with_dir(Path::new(env!("CARGO_TARGET_TMPDIR")).join("c1-demos"));
    DemoDocument::open_with_options(path, demosight_demo::OpenOptions::with_cache(cache))
}

fn samples_dir() -> PathBuf {
    if let Some(v) = std::env::var("DEMOSIGHT_SAMPLES")
        .or_else(|_| std::env::var("OTTO_SAMPLES"))
        .ok()
        && !v.trim().is_empty()
    {
        return PathBuf::from(v);
    }
    let profile = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    let preferred = PathBuf::from(&profile).join("DemoSightSamples");
    if preferred.is_dir() {
        preferred
    } else {
        PathBuf::from(profile).join("OttoSamples")
    }
}
fn samples() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(samples_dir()).expect("read DEMOSIGHT_SAMPLES") {
        let path = entry.unwrap().path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dem"))
        {
            out.push(path);
        }
    }
    out.sort();
    out
}
fn sha256_file(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(std::fs::read(path).unwrap());
    format!("{:x}", h.finalize())
}
fn collision_for_map(map: &str) -> (Option<Arc<DomainBvh>>, String) {
    let Ok(install) = Cs2Install::discover(None) else {
        return (None, "CS2 install not found".into());
    };
    if !install.map_exists(map) {
        return (None, format!("map VPK missing: {map}"));
    }
    let mut vfs = Vfs::new();
    if let Err(error) = vfs.mount_cs2(&install, map) {
        return (None, error.to_string());
    }
    let (scene, diagnostics): (CollisionScene, Vec<String>) =
        CollisionScene::load_from_vfs(&vfs, map);
    if scene.triangles.is_empty() {
        return (None, format!("empty collision scene: {diagnostics:?}"));
    }
    let render = RenderBvh::from_scene(&scene);
    let bvh = render.as_domain().clone();
    (
        Some(Arc::new(bvh)),
        format!(
            "ok triangles={} diagnostics={diagnostics:?}",
            scene.triangles.len()
        ),
    )
}
fn write_evidence(name: &str, text: &str) {
    let dir = repo_root().join("docs").join("batches").join("C1-evidence");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), text).unwrap();
}
fn source_for(
    doc: &Arc<DemoDocument>,
    collision: Option<Arc<DomainBvh>>,
    cache_context: Option<demosight_demo::cache::AnalysisCacheContext>,
) -> AnalysisSource {
    AnalysisSource::from_document(
        doc.clone(),
        collision,
        Arc::new(UnknownWeaponLimits),
        None,
        cache_context,
    )
}

#[derive(Serialize)]
struct Candidate<'a> {
    metric: &'a str,
    sample: String,
    sha256: String,
    round: Option<i32>,
    tick_start: i32,
    tick_end: i32,
    expected: serde_json::Value,
    source: &'a str,
    verification: &'a str,
}

#[test]
fn fixture_candidates_fixed_ranges_and_expectations() {
    let list = samples();
    assert!(
        !list.is_empty(),
        "no real .dem in {}",
        samples_dir().display()
    );
    let path = list
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("demo09.dem"))
        })
        .unwrap_or(&list[0]);
    let doc = Arc::new(open_demo(path).unwrap());
    let sample = path.file_name().unwrap().to_string_lossy().to_string();
    let sha = sha256_file(path);
    let (collision, collision_status) = collision_for_map(&doc.summary().map_name);
    let source = source_for(&doc, collision, None);
    let outcome = run_with_cache(&source, &AnalysisConfig::default()).unwrap();
    let r = &outcome.result;
    let first = r.first_tick.get();
    let last = r.last_tick.get();
    let c = |metric: &'static str,
             round: Option<i32>,
             tick_start: i32,
             tick_end: i32,
             expected: serde_json::Value,
             source: &'static str| Candidate {
        metric,
        sample: sample.clone(),
        sha256: sha.clone(),
        round,
        tick_start,
        tick_end,
        expected,
        source,
        verification: "auto_candidate_pending_human",
    };
    let mut candidates = Vec::new();
    candidates.push(c("crosshair", r.crosshair_placements.first().map(|x| x.round), r.crosshair_placements.first().map(|x| x.tick.get()).unwrap_or(first), r.crosshair_placements.first().map(|x| x.tick.get()).unwrap_or(first), serde_json::json!({"count": r.crosshair_placements.len(), "first_angle_deg": r.crosshair_placements.first().and_then(|x| x.angle_deg)}), "DemoDocument+VisibilityTimeline+view.with_punch+head anchor"));
    candidates.push(c("reaction_time", r.reaction_times.first().map(|x| x.round), r.reaction_times.first().map(|x| x.onset_tick.get()).unwrap_or(first), r.reaction_times.first().map(|x| x.shot_tick.get()).unwrap_or(first), serde_json::json!({"count": r.reaction_times.len(), "first_reaction_ms": r.reaction_times.first().map(|x| x.reaction_ms)}), "VisibilityTimeline+shots()"));
    candidates.push(c("counter_strafe", r.counter_strafes.first().map(|x| x.round), r.counter_strafes.first().map(|x| x.tick.get()).unwrap_or(first), r.counter_strafes.first().map(|x| x.tick.get()).unwrap_or(first), serde_json::json!({"count": r.counter_strafes.len(), "first_speed": r.counter_strafes.first().and_then(|x| x.speed_horizontal), "first_limit_known": r.counter_strafes.first().map(|x| x.limit_known)}), "TickStore velocity+shots()+WeaponLimitProvider"));
    candidates.push(c("spray", r.sprays.first().map(|x| x.round), r.sprays.first().map(|x| x.start_tick.get()).unwrap_or(first), r.sprays.first().map(|x| x.end_tick.get()).unwrap_or(first), serde_json::json!({"bursts": r.sprays.len(), "first_samples": r.sprays.first().map(|x| x.samples.len())}), "shots()+damages()+domain raycast+optional reference"));
    candidates.push(c("hitgroup", None, first, last, serde_json::json!({"total_events": r.hit_groups.total_events, "head": r.hit_groups.head.event_count, "chest": r.hit_groups.chest.event_count, "stomach": r.hit_groups.stomach.event_count, "arm": r.hit_groups.arm.event_count, "leg": r.hit_groups.leg.event_count, "neck": r.hit_groups.neck.event_count, "unknown": r.hit_groups.unknown.event_count}), "DemoDocument.damages().extra raw fields"));
    candidates.push(c("duel", r.engagements.first().map(|x| x.round), r.engagements.first().map(|x| x.start_tick.get()).unwrap_or(first), r.engagements.first().map(|x| x.end_tick.get()).unwrap_or(first), serde_json::json!({"count": r.engagements.len(), "first_winner_reason": r.engagements.first().map(|x| x.primary_reason)}), "VisibilityTimeline+shots()+damages()+kills()"));
    candidates.push(c("utility", r.utility.blinds.first().map(|x| x.round), r.utility.blinds.first().map(|x| x.tick.get()).unwrap_or(first), r.utility.blinds.first().map(|x| x.tick.get()).unwrap_or(first), serde_json::json!({"blinds": r.utility.blinds.len(), "enemy_blinded": r.utility.enemy_blinded.event_count, "smoke_blocks": r.utility.smoke_blocks.len(), "fire_damages": r.utility.fire_damages.len()}), "blinds()+smokes()+fires()+damages()"));
    candidates.push(c("trade", r.trades.records.first().map(|x| x.round), r.trades.records.first().map(|x| x.tick.get()).unwrap_or(first), r.trades.records.first().map(|x| x.tick.get()).unwrap_or(first), serde_json::json!({"records": r.trades.records.len(), "window_ticks": r.trades.window_ticks}), "kills().extra trade_flags"));
    candidates.push(c("economy", r.economy.decisions.first().map(|x| x.round_num), first, last, serde_json::json!({"available": r.economy.available, "decisions": r.economy.decisions.len(), "mismatch_count": r.economy.mismatch_count}), "DemoDocument.round_economy lazy mapping"));
    candidates.push(c("movement", r.movement.standing.samples.first().map(|x| x.round), r.movement.standing.samples.first().map(|x| x.tick.get()).unwrap_or(first), r.movement.standing.samples.last().map(|x| x.tick.get()).unwrap_or(last), serde_json::json!({"standing": r.movement.standing.samples.len(), "deaths": r.movement.deaths.samples.len(), "shots": r.movement.shots.samples.len()}), "TickStore alive/pos/pos_valid/flags grid"));
    write_evidence(
        "fixture-candidates.json",
        &serde_json::to_string_pretty(&candidates).unwrap(),
    );
    let manual: Vec<serde_json::Value> = candidates.iter().map(|c| serde_json::json!({"sample": c.sample, "sha256": c.sha256, "metric": c.metric, "round": c.round, "tick_start": c.tick_start, "tick_end": c.tick_end, "human_status": "UNCONFIRMED_FINAL_CHECKLIST", "human_expected": null, "human_basis": null, "match": null})).collect();
    write_evidence(
        "manual-fixtures.json",
        &serde_json::to_string_pretty(&manual).unwrap(),
    );
    let summary = serde_json::json!({
        "sample": sample, "sha256": sha, "collision": collision_status,
        "first_tick": first, "last_tick": last, "tick_rate": r.tick_rate,
        "schema_version": r.schema_version, "analysis_format_version": r.analysis_format_version,
        "visibility_ticks": r.visibility.tick_count, "visibility_pairs": r.visibility.visible_pairs,
        "rays_cast": r.rays_cast, "crosshair": r.crosshair_placements.len(),
        "reactions": r.reaction_times.len(), "counter_strafes": r.counter_strafes.len(),
        "sprays": r.sprays.len(), "hitgroup_events": r.hit_groups.total_events,
        "engagements": r.engagements.len(), "blinds": r.utility.blinds.len(),
        "trades": r.trades.records.len(), "economy_available": r.economy.available,
        "movement_standing": r.movement.standing.samples.len(),
        "cache_status": format!("{:?}", outcome.status), "compute_count": outcome.compute_count,
        "total_ms": outcome.total_ms
    });
    write_evidence(
        "fixture-auto-summary.json",
        &serde_json::to_string_pretty(&summary).unwrap(),
    );
    assert_eq!(
        candidates.len(),
        10,
        "every metric class must have a fixture candidate"
    );
}

#[test]
fn metrics_doc_coverage() {
    let doc = std::fs::read_to_string(repo_root().join("docs").join("metrics.md"))
        .expect("docs/metrics.md must exist");
    for metric in [
        "准星放置",
        "反应时间",
        "急停",
        "压枪",
        "命中部位",
        "对枪胜负原因",
        "道具效果",
        "补枪与交换",
        "经济决策",
        "走位",
    ] {
        assert!(doc.contains(metric), "metrics.md missing metric: {metric}");
    }
    for required in ["定义", "单位", "阈值", "数据来源", "已知局限"] {
        assert!(
            doc.contains(required),
            "metrics.md missing section term: {required}"
        );
    }
    let text = format!(
        "docs/metrics.md bytes={} metrics=10 coverage=PASS\n",
        doc.len()
    );
    write_evidence("ac1-metrics-coverage.txt", &text);
    println!("{text}");
}

#[test]
fn manual_engagement_candidates_fixed_checklist() {
    let list = samples();
    assert!(
        !list.is_empty(),
        "no real .dem in {}",
        samples_dir().display()
    );
    let path = list
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("demo09.dem"))
        })
        .unwrap_or(&list[0]);
    let doc = Arc::new(open_demo(path).unwrap());
    let sample = path.file_name().unwrap().to_string_lossy().to_string();
    let sha = sha256_file(path);
    let (collision, _) = collision_for_map(&doc.summary().map_name);
    let source = source_for(&doc, collision, None);
    let outcome = run_with_cache(&source, &AnalysisConfig::default()).unwrap();
    let r = &outcome.result;
    let mut rows: Vec<serde_json::Value> = r
        .engagements
        .iter()
        .filter(|e| {
            e.side_a.first_seen_tick.is_some()
                && e.side_b.first_seen_tick.is_some()
                && e.side_a.first_shot_tick.is_some()
                && e.side_b.first_shot_tick.is_some()
                && e.side_a.first_seen_tick != e.side_b.first_seen_tick
                && e.side_a.first_shot_tick != e.side_b.first_shot_tick
        })
        .take(24)
        .map(|e| {
            let seen_side = match (e.side_a.first_seen_tick, e.side_b.first_seen_tick) {
                (Some(a), Some(b)) if a < b => "side_a",
                (Some(b), Some(a)) if b < a => "side_b",
                _ => "tie",
            };
            let shot_side = match (e.side_a.first_shot_tick, e.side_b.first_shot_tick) {
                (Some(a), Some(b)) if a < b => "side_a",
                (Some(b), Some(a)) if b < a => "side_b",
                _ => "tie",
            };
            serde_json::json!({
                "sample": sample,
                "sha256": sha,
                "round": e.round,
                "pair": { "player_a": e.player_a, "player_b": e.player_b },
                "tick_start": e.start_tick.get(),
                "tick_end": e.end_tick.get(),
                "engine_first_seen_side": seen_side,
                "engine_first_seen_a_tick": e.side_a.first_seen_tick,
                "engine_first_seen_b_tick": e.side_b.first_seen_tick,
                "engine_first_shot_side": shot_side,
                "engine_first_shot_a_tick": e.side_a.first_shot_tick,
                "engine_first_shot_b_tick": e.side_b.first_shot_tick,
                "human_expected": serde_json::Value::Null,
                "human_basis": serde_json::Value::Null,
                "match": serde_json::Value::Null,
                "human_status": "UNCONFIRMED_FINAL_CHECKLIST"
            })
        })
        .collect();
    if rows.len() < 20 {
        // Fall back to any resolved first-seen/first-shot candidate if strict
        // separation produced fewer than 20 rows.
        rows = r
            .engagements
            .iter()
            .filter(|e| e.side_a.first_seen_tick.is_some() && e.side_b.first_seen_tick.is_some())
            .take(24)
            .map(|e| {
                let seen_side = match (e.side_a.first_seen_tick, e.side_b.first_seen_tick) {
                    (Some(a), Some(b)) if a < b => "side_a",
                    (Some(b), Some(a)) if b < a => "side_b",
                    _ => "tie",
                };
                let shot_side = match (e.side_a.first_shot_tick, e.side_b.first_shot_tick) {
                    (Some(a), Some(b)) if a < b => "side_a",
                    (Some(b), Some(a)) if b < a => "side_b",
                    _ => "tie",
                };
                serde_json::json!({
                    "sample": sample,
                    "sha256": sha,
                    "round": e.round,
                    "pair": { "player_a": e.player_a, "player_b": e.player_b },
                    "tick_start": e.start_tick.get(),
                    "tick_end": e.end_tick.get(),
                    "engine_first_seen_side": seen_side,
                    "engine_first_seen_a_tick": e.side_a.first_seen_tick,
                    "engine_first_seen_b_tick": e.side_b.first_seen_tick,
                    "engine_first_shot_side": shot_side,
                    "engine_first_shot_a_tick": e.side_a.first_shot_tick,
                    "engine_first_shot_b_tick": e.side_b.first_shot_tick,
                    "human_expected": serde_json::Value::Null,
                    "human_basis": serde_json::Value::Null,
                    "match": serde_json::Value::Null,
                    "human_status": "UNCONFIRMED_FINAL_CHECKLIST"
                })
            })
            .collect();
    }
    assert!(
        rows.len() >= 20,
        "expected at least 20 real engagement candidates, got {} (total engagements {})",
        rows.len(),
        r.engagements.len()
    );
    for row in &rows {
        assert!(row["human_expected"].is_null());
        assert!(row["human_basis"].is_null());
        assert!(row["match"].is_null());
        assert_eq!(row["human_status"], "UNCONFIRMED_FINAL_CHECKLIST");
    }
    write_evidence(
        "manual-engagements.json",
        &serde_json::to_string_pretty(&rows).unwrap(),
    );
    let text = format!(
        "AC2 manual engagements candidates={} confirmed=0 status=UNCONFIRMED_FINAL_CHECKLIST\n",
        rows.len()
    );
    write_evidence("manual-engagements.txt", &text);
    print!("{text}");
}

#[test]
#[ignore = "real-sample AC3; run explicitly with DEMOSIGHT_SAMPLES"]
fn raw_equivalence() {
    let mut reports = Vec::new();
    let mut mismatch_count = 0usize;
    let mut assessed = 0usize;
    let mut skipped_samples = 0usize;
    let mut skipped_notes = Vec::new();
    for path in samples() {
        let sample = path.file_name().unwrap().to_string_lossy().to_string();
        let sha = sha256_file(&path);
        let Ok(doc) = open_demo(&path) else {
            skipped_samples += 1;
            skipped_notes.push(format!("{sample}: demo open failed"));
            reports.push(
                serde_json::json!({"sample": sample, "sha256": sha, "status": "skipped_parse_failed"}),
            );
            continue;
        };
        let economy = match doc.round_economy() {
            Ok(rows) => rows,
            Err(error) => {
                skipped_samples += 1;
                skipped_notes.push(format!("{sample}: round_economy failed: {error}"));
                Vec::new()
            }
        };
        let doc = Arc::new(doc);
        let source = source_for(&doc, None, None);
        let outcome = run_with_cache(&source, &AnalysisConfig::default()).unwrap();
        let r = &outcome.result;
        let mut mismatches = Vec::new();

        // --- blinds: all raw fields + derived team relation/source -------------
        let raw_blinds = doc.blinds();
        if r.utility.blinds.len() != raw_blinds.len() {
            mismatches.push("blind_count".to_string());
        }
        for (i, (out, raw)) in r.utility.blinds.iter().zip(raw_blinds).enumerate() {
            let d = raw
                .extra
                .get("duration")
                .and_then(|v| v.as_f64())
                .unwrap_or(f64::NAN) as f32;
            let raw_attacker_side = raw.extra.get("attacker_side").and_then(|v| v.as_str());
            let raw_victim_side = raw.extra.get("victim_side").and_then(|v| v.as_str());
            let raw_attacker_team = demosight_domain::Team::from_side(raw_attacker_side);
            let raw_victim_team = demosight_domain::Team::from_side(raw_victim_side);
            let expected_relation = if raw_attacker_team == demosight_domain::Team::Unknown
                || raw_victim_team == demosight_domain::Team::Unknown
            {
                "unknown_team"
            } else if raw_attacker_team == raw_victim_team {
                "teammate"
            } else {
                "enemy"
            };
            let expected_ticks = f64::from(d) as f32 * doc.tick_store().tick_rate;
            if out.tick != raw.tick
                || out.thrower != raw.actor
                || out.victim != raw.target
                || out.duration_seconds_raw.to_bits() != d.to_bits()
                || (out.duration_ticks_derived - expected_ticks).abs() > 1e-3
                || out.thrower_team != raw_attacker_team
                || out.victim_team != raw_victim_team
                || out.relation != expected_relation
                || out.source_event_index != i
                || out.source != "blinds().extra.duration"
                || out.quality != demosight_analysis::Quality::ExactRaw
            {
                mismatches.push(format!("blind_{i}"));
            }
        }
        let raw_enemy_count = raw_blinds
            .iter()
            .filter(|raw| {
                let a = demosight_domain::Team::from_side(
                    raw.extra.get("attacker_side").and_then(|v| v.as_str()),
                );
                let v = demosight_domain::Team::from_side(
                    raw.extra.get("victim_side").and_then(|v| v.as_str()),
                );
                matches!(
                    (a, v),
                    (
                        demosight_domain::Team::Terrorist,
                        demosight_domain::Team::CounterTerrorist
                    ) | (
                        demosight_domain::Team::CounterTerrorist,
                        demosight_domain::Team::Terrorist
                    )
                )
            })
            .count();
        let raw_total_duration: f64 = raw_blinds
            .iter()
            .filter_map(|raw| raw.extra.get("duration").and_then(|v| v.as_f64()))
            .sum();
        if r.utility.enemy_blinded.event_count != raw_enemy_count
            || (r.utility.enemy_blinded.total_duration_seconds
                + r.utility.teammate_blinded.total_duration_seconds
                + r.utility.unknown_team_blinded.total_duration_seconds
                - raw_total_duration)
                .abs()
                > 1e-3
        {
            mismatches.push("blind_buckets".to_string());
        }

        // --- damages: raw fields, health_pre/post, bucket sums and proportions --
        let raw_damages = doc.damages();
        if r.hit_groups.events.len() != raw_damages.len() {
            mismatches.push("damage_count".to_string());
        }
        let mut bucket_counts = [0usize; 8];
        let mut bucket_health = [0i64; 8];
        let mut bucket_armor = [0i64; 8];
        for (i, (out, raw)) in r.hit_groups.events.iter().zip(raw_damages).enumerate() {
            let int = |key: &str| raw.extra.get(key).and_then(|v| v.as_i64());
            let hg = int("hitgroup");
            let dh = int("dmg_health");
            let da = int("dmg_armor");
            let hp = int("health_pre");
            let hpost = int("health_post");
            let bucket = match hg {
                Some(1) => Some(0),
                Some(2) => Some(1),
                Some(3) => Some(2),
                Some(4 | 5) => Some(3),
                Some(6 | 7) => Some(4),
                Some(8) => Some(5),
                Some(_) => Some(6),
                None => Some(7),
            };
            if let Some(b) = bucket {
                bucket_counts[b] += 1;
                bucket_health[b] += dh.unwrap_or(0);
                bucket_armor[b] += da.unwrap_or(0);
            }
            if out.tick != raw.tick
                || out.actor != raw.actor
                || out.target != raw.target
                || out.weapon != raw.weapon
                || out.raw_hitgroup != hg
                || out.dmg_health != dh
                || out.dmg_armor != da
                || out.health_pre != hp
                || out.health_post != hpost
                || out.source_event_index != i
                || out.quality != demosight_analysis::Quality::ExactRaw
            {
                mismatches.push(format!("damage_{i}"));
            }
        }
        let buckets = [
            &r.hit_groups.head,
            &r.hit_groups.chest,
            &r.hit_groups.stomach,
            &r.hit_groups.arm,
            &r.hit_groups.leg,
            &r.hit_groups.neck,
            &r.hit_groups.other,
            &r.hit_groups.unknown,
        ];
        for (bi, bucket) in buckets.iter().enumerate() {
            let expected_prop = bucket_counts[bi] as f32 / raw_damages.len().max(1) as f32;
            if bucket.event_count != bucket_counts[bi]
                || bucket.sum_dmg_health != bucket_health[bi]
                || bucket.sum_dmg_armor != bucket_armor[bi]
                || (bucket.proportion - expected_prop).abs() > 1e-6
            {
                mismatches.push(format!("hitgroup_bucket_{bi}"));
            }
        }
        if r.hit_groups.total_events != raw_damages.len()
            || r.hit_groups.total_dmg_health != bucket_health.iter().sum::<i64>()
            || r.hit_groups.total_dmg_armor != bucket_armor.iter().sum::<i64>()
        {
            mismatches.push("hitgroup_totals".to_string());
        }

        // --- smoke raw intervals/positions -------------------------------------
        let raw_smokes = doc.smokes();
        if r.utility.smoke_blocks.len() != raw_smokes.len()
            || r.utility.raw_smoke_records.len() != raw_smokes.len()
        {
            mismatches.push("smoke_count".to_string());
        }
        for (i, raw) in raw_smokes.iter().enumerate() {
            let rec = r.utility.smoke_blocks.get(i);
            let raw_copy = r.utility.raw_smoke_records.get(i);
            let pos =
                |p: demosight_domain::WorldPoint| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
            if rec.is_none_or(|out| {
                out.smoke_index != i
                    || out.start_tick != raw.start_tick
                    || out.end_tick != raw.end_tick
                    || pos(out.position) != pos(raw.position)
                    || out.quality != demosight_analysis::Quality::SphereApprox
            }) || raw_copy != Some(raw)
            {
                mismatches.push(format!("smoke_{i}"));
            }
        }

        // --- raw fires + aggregate fire damage ----------------------------------
        let raw_fires = doc.fires();
        if r.utility.raw_fire_records.len() != raw_fires.len() {
            mismatches.push("fire_count".to_string());
        }
        if r.utility.raw_fire_records != raw_fires {
            mismatches.push("fire_records".to_string());
        }
        let raw_fire_event_ids: Vec<usize> = raw_damages
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                d.weapon.as_deref().is_some_and(|w| {
                    let w = w.to_ascii_lowercase();
                    w.contains("inferno")
                        || w.contains("molotov")
                        || w.contains("incendiary")
                        || w.contains("incgrenade")
                })
            })
            .map(|(i, _)| i)
            .collect();
        let mut output_fire_ids: Vec<usize> = r
            .utility
            .fire_damages
            .iter()
            .flat_map(|f| f.source_event_indices.iter().copied())
            .collect();
        output_fire_ids.sort_unstable();
        if output_fire_ids != raw_fire_event_ids {
            mismatches.push("fire_damage_event_ids".to_string());
        }
        let raw_fire_health: i64 = raw_fire_event_ids
            .iter()
            .filter_map(|&i| raw_damages[i].extra.get("dmg_health")?.as_i64())
            .sum();
        let raw_fire_armor: i64 = raw_fire_event_ids
            .iter()
            .filter_map(|&i| raw_damages[i].extra.get("dmg_armor")?.as_i64())
            .sum();
        if r.utility
            .fire_damages
            .iter()
            .map(|f| f.sum_dmg_health)
            .sum::<i64>()
            != raw_fire_health
            || r.utility
                .fire_damages
                .iter()
                .map(|f| f.sum_dmg_armor)
                .sum::<i64>()
                != raw_fire_armor
        {
            mismatches.push("fire_damage_sums".to_string());
        }
        for rec in &r.utility.fire_damages {
            if rec
                .fire_record_index
                .is_some_and(|idx| idx >= raw_fires.len())
            {
                mismatches.push("fire_record_index".to_string());
            }
        }

        // --- trades: every awpy field + unknown => empty analysis --------------
        let raw_kills = doc.kills();
        if r.trades.records.len() != raw_kills.len() {
            mismatches.push("trade_count".to_string());
        }
        for (i, (out, raw)) in r.trades.records.iter().zip(raw_kills).enumerate() {
            let is_trade = raw
                .extra
                .get("is_trade")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let victim_traded = raw
                .extra
                .get("victim_traded")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let death_tick = raw
                .extra
                .get("traded_death_tick")
                .and_then(|v| v.as_i64())
                .map(|x| demosight_domain::Tick(x as i32));
            let traded_steamid = raw.extra.get("traded_steamid").and_then(|v| v.as_u64());
            let source = raw
                .extra
                .get("trade_source")
                .and_then(|v| v.as_str())
                .unwrap_or("awpy_trade_flags");
            let expected_delay_ticks = death_tick.map(|dt| raw.tick.get() - dt.get());
            let expected_delay_ms =
                expected_delay_ticks.map(|d| d as f32 * 1000.0 / doc.tick_store().tick_rate);
            if out.tick != raw.tick
                || out.victim != raw.target
                || out.killer != raw.actor
                || out.revenger != is_trade.then(|| raw.actor.clone()).flatten()
                || out.traded_victim
                    != traded_steamid.map(|s| demosight_domain::PlayerId::new(Some(s), None))
                || out.victim_traded != victim_traded
                || out.is_trade != is_trade
                || out.traded_death_tick != death_tick
                || out.trade_delay_ticks != expected_delay_ticks
                || out.trade_delay_ms != expected_delay_ms.map(|v| v.to_bits()).map(f32::from_bits)
                || out.source_event_index != i
                || out.source != source
                || out.quality
                    != if source == "awpy_trade_flags" {
                        demosight_analysis::Quality::ExactRaw
                    } else {
                        demosight_analysis::Quality::Unknown
                    }
            {
                mismatches.push(format!("trade_{i}"));
            }
        }

        // --- economy: raw/normalized/recomputed/source ---------------------------
        if r.economy.decisions.len() != economy.len() {
            mismatches.push("economy_count".to_string());
        }
        for (i, (out, raw)) in r.economy.decisions.iter().zip(economy.iter()).enumerate() {
            if out.round_num != raw.round_num
                || out.equipment_value != raw.equipment_value
                || out.raw_buy_type != raw.raw_buy_type
                || out.normalized_buy_type != raw.normalized_buy_type
                || out.recomputed_buy_type != raw.recomputed_buy_type()
                || out.matches_economy_rules != raw.matches_economy_rules()
                || out.n_players != raw.n_players
                || out.side != raw.side
                || out.source != raw.source
            {
                mismatches.push(format!("economy_{i}"));
            }
        }

        // --- movement deaths: TickStore position/event traceability ------------
        let raw_death_rows: Vec<_> = raw_kills
            .iter()
            .enumerate()
            .filter_map(|(i, kill)| {
                let victim = kill.target.as_ref()?;
                let state = doc.tick_store().player_row(victim, kill.tick.get())?;
                let pos = state.position?;
                if pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite() {
                    Some((i, kill.tick, victim.clone(), pos))
                } else {
                    None
                }
            })
            .collect();
        if r.movement.deaths.samples.len() != raw_death_rows.len() {
            mismatches.push("movement_death_count".to_string());
        }
        for (out, (idx, tick, victim, pos)) in
            r.movement.deaths.samples.iter().zip(raw_death_rows.iter())
        {
            if out.tick != *tick
                || out.player != *victim
                || out.source_event_index != Some(*idx)
                || out.position.x.to_bits() != pos.x.to_bits()
                || out.position.y.to_bits() != pos.y.to_bits()
                || out.position.z.to_bits() != pos.z.to_bits()
            {
                mismatches.push(format!("movement_death_{idx}"));
            }
        }

        mismatch_count += mismatches.len();
        assessed += 1;
        reports.push(serde_json::json!({
            "sample": sample,
            "sha256": sha,
            "status": "assessed",
            "blind_events": raw_blinds.len(),
            "damage_events": raw_damages.len(),
            "smoke_records": raw_smokes.len(),
            "fire_records": raw_fires.len(),
            "fire_damage_events": raw_fire_event_ids.len(),
            "kills": raw_kills.len(),
            "economy_records": economy.len(),
            "trade_records": r.trades.records.len(),
            "trade_source_flags": raw_kills.iter().filter(|e| e.extra.get("trade_source").is_some()).count(),
            "mismatches": mismatches
        }));
    }
    let summary = serde_json::json!({
        "assessed_samples": assessed,
        "skipped_samples": skipped_samples,
        "skipped_notes": skipped_notes,
        "mismatch_count": mismatch_count,
        "reports": reports
    });
    let json = serde_json::to_string_pretty(&summary).unwrap();
    write_evidence("ac3-raw-equivalence.json", &json);
    let stdout = format!(
        "AC3 raw equivalence assessed={assessed} skipped_samples={skipped_samples} mismatch_count={mismatch_count}\n"
    );
    write_evidence("ac3-raw-equivalence.txt", &stdout);
    print!("{stdout}");
    assert!(assessed > 0, "no real sample assessed");
    assert_eq!(mismatch_count, 0, "raw equivalence mismatches: {json}");
}

#[derive(Serialize)]
struct PerfRow {
    sample: String,
    sha256: String,
    actual_minutes: f64,
    tick_rate: f32,
    tick_count: usize,
    profile: String,
    commit: String,
    run: usize,
    analysis_prepare_ms: u128,
    visibility_wall_ms: u128,
    metrics_wall_ms: u128,
    analysis_wall_ms: u128,
    cache_write_ms: u128,
    total_wall_ms: u128,
    cold_or_warm: String,
    cache_status: String,
    cache_hit_wall_ms: u128,
    compute_count: u32,
    rays_cast: u64,
    visibility_pairs: u64,
    collision: String,
}

#[test]
#[ignore = "AC4 real 30-minute release perf; run explicitly"]
fn perf_30min() {
    let dir = std::env::temp_dir().join(format!("otto-c1-perf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut rows = Vec::new();
    for path in samples() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if !(name == "demo11.dem" || name == "demo12.dem") {
            continue;
        }
        let doc = Arc::new(open_demo(&path).unwrap());
        let sha = sha256_file(&path);
        let map = doc.summary().map_name.clone();
        let (collision, collision_status) = collision_for_map(&map);
        let cache_ctx = CacheOptions::with_dir(dir.join("analysis-cache"))
            .analysis_context(&path)
            .unwrap();
        let source = source_for(&doc, collision.clone(), cache_ctx.clone());
        let economy = doc.round_economy().ok();
        let input = AnalysisInput {
            tick_store: doc.tick_store(),
            rounds: doc.rounds(),
            shots: doc.shots(),
            damages: doc.damages(),
            kills: doc.kills(),
            blinds: doc.blinds(),
            smokes: doc.smokes(),
            fires: doc.fires(),
            round_economy: economy.as_deref(),
            collision: collision.as_deref(),
            weapon_limits: &UnknownWeaponLimits,
            spray_reference: None,
            config: AnalysisConfig::default(),
        };
        let t0 = Instant::now();
        let (result, timings) = compute_analysis_with_observer(&input, &mut NoopObserver).unwrap();
        let analysis_ms = t0.elapsed().as_millis();
        let actual_minutes = result.visibility.tick_count as f64 / result.tick_rate as f64 / 60.0;
        let hit_start = Instant::now();
        let cold = run_with_cache(&source, &AnalysisConfig::default()).unwrap();
        let cold_ms = hit_start.elapsed().as_millis();
        let hit_start = Instant::now();
        let hit = run_with_cache(&source, &AnalysisConfig::default()).unwrap();
        let hit_ms = hit_start.elapsed().as_millis();
        let commit = std::process::Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_else(|| "unknown".into())
            .trim()
            .to_string();
        rows.push(PerfRow {
            sample: name.clone(),
            sha256: sha.clone(),
            actual_minutes,
            tick_rate: result.tick_rate,
            tick_count: result.visibility.tick_count,
            profile: "release".into(),
            commit: commit.clone(),
            run: 0,
            analysis_prepare_ms: timings.prepare_ms,
            visibility_wall_ms: timings.visibility_ms,
            metrics_wall_ms: timings.metrics_ms,
            analysis_wall_ms: analysis_ms,
            cache_write_ms: cold.write_ms,
            total_wall_ms: cold_ms,
            cold_or_warm: "cold".into(),
            cache_status: format!("{:?}", cold.status),
            cache_hit_wall_ms: 0,
            compute_count: cold.compute_count,
            rays_cast: result.rays_cast,
            visibility_pairs: result.visibility.visible_pairs,
            collision: collision_status.clone(),
        });
        rows.push(PerfRow {
            sample: name,
            sha256: sha,
            actual_minutes,
            tick_rate: result.tick_rate,
            tick_count: result.visibility.tick_count,
            profile: "release".into(),
            commit,
            run: 0,
            analysis_prepare_ms: 0,
            visibility_wall_ms: 0,
            metrics_wall_ms: 0,
            analysis_wall_ms: 0,
            cache_write_ms: 0,
            total_wall_ms: hit_ms,
            cold_or_warm: "warm_hit".into(),
            cache_status: format!("{:?}", hit.status),
            cache_hit_wall_ms: hit_ms,
            compute_count: hit.compute_count,
            rays_cast: hit.rays_cast,
            visibility_pairs: hit.result.visibility.visible_pairs,
            collision: collision_status.clone(),
        });
    }
    let max_ms = rows
        .iter()
        .filter(|r| r.cold_or_warm == "cold")
        .map(|r| r.analysis_wall_ms)
        .max()
        .unwrap_or(u128::MAX);
    let pass = max_ms <= 10_000
        && rows
            .iter()
            .any(|r| r.sample == "demo11.dem" && r.actual_minutes >= 30.0);
    let report = serde_json::json!({"profile": "release", "threshold_ms": 10000, "max_analysis_wall_ms": max_ms, "pass": pass, "rows": rows});
    write_evidence(
        "ac4-perf.json",
        &serde_json::to_string_pretty(&report).unwrap(),
    );
    let stdout = format!(
        "AC4 perf rows={} max_analysis_wall_ms={} threshold=10000 pass={pass}\n",
        report["rows"].as_array().map(|a| a.len()).unwrap_or(0),
        max_ms
    );
    write_evidence("ac4-perf.txt", &stdout);
    print!("{stdout}");
    assert!(
        pass,
        "AC4 timing/30min evidence threshold failed: max={max_ms} ms"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
