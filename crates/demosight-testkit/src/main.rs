use demosight_demo::DemoDocument;
use demosight_testkit::a1;
use demosight_testkit::a4;
use demosight_testkit::golden::{
    DocumentData, GOLDEN_MANIFEST_FILE, GoldenEntry, GoldenManifest, build_manifest,
    diff_manifests, golden_dir, manifest_json, read_manifest, summarize_document, write_manifest,
};
use demosight_testkit::perf::{
    PERF_LOG_FILE, TOOL_VERSION, WorkerResult, append_perf_rows, date_utc, read_perf_log,
    row_from_worker,
};
use demosight_testkit::samples::{discover_samples, resolve_samples_dir};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const HELP: &str = r#"demosight-testkit - regression and performance diagnostics for DemoSight

USAGE:
    demosight-testkit golden [--samples <DIR>] [--golden-dir <DIR>] [--update] [--inject-golden-fault]
    demosight-testkit perf   [--samples <DIR>] [--log <FILE>]
    demosight-testkit a5-memory [--samples <DIR>] [--repetitions <N>] [--json <FILE>]
    demosight-testkit a4-cache [--map <NAME>]... [--json <FILE>] [--cache-dir <DIR>] [--preview <PX>]
    demosight-testkit verify-tickstore --samples <DIR> --random <N> --seed <U64> --json <FILE>
    demosight-testkit verify-events --samples <DIR> --json <FILE>
    demosight-testkit verify-stats --samples <DIR> --json <FILE>
    demosight-testkit verify-hud --samples <DIR> [--random <N>] [--seed <U64>] [--crosshair-players <N>] [--json <FILE>]
    demosight-testkit b3-accept --samples <DIR> [--random <N>] [--seed <U64>] [--crosshair-players <N>] [--json <FILE>] [--log <FILE>]
    demosight-testkit verify-cache --samples <DIR> --cache-dir <DIR> --json <FILE>
    demosight-testkit a1-perf --samples <DIR> --cache-dir <DIR> --mode <cold|warm> --repetitions <N> --json <FILE> [--log <FILE>]
    demosight-testkit a2-accept --samples <DIR> [--cache-dir <DIR>] --json <FILE> [--seconds <N>] [--random <N>]
    demosight-testkit fields [--samples <DIR>] [--json <FILE>] [--max-ticks <N>]
    demosight-testkit schema-fields [--samples <DIR>]
    demosight-testkit b3-schema --samples <DIR>
    demosight-testkit b3-probe --samples <DIR> --json <FILE>
    demosight-testkit round-probe [--samples <DIR>] [--json <FILE>]
    demosight-testkit a3-probe [--samples <DIR>] [--json <FILE>] [--max-ticks <N>]
    demosight-testkit panic-probe [--log-dir <DIR>] [--lines <N>]
    demosight-testkit --help

GOLDEN:
    Reads top-level .dem files from --samples, DEMOSIGHT_SAMPLES (or OTTO_SAMPLES), or %USERPROFILE%\DemoSightSamples.
    The first run creates docs/batches/goldens/golden-manifest.json (or DEMOSIGHT_GOLDEN_DIR).
    Later runs compare every field and fail with exit code 1 on any difference.
    --update explicitly rewrites the baseline. --inject-golden-fault is a test-only switch
    that perturbs one summary count before comparison; it is never enabled by default.

A1 ACCEPTANCE:
    verify-tickstore: random (player,tick) exact truth comparison against snapshot_at.
    verify-events: final timeline uniqueness, typed ownership and round attribution.
    verify-stats: scoreboard() versus independent awpy player_stats.
    verify-cache: isolated miss -> hit -> corrupted rebuild -> hit trajectory.
    a1-perf: real release cold/warm cache measurements appended to docs/perf-log.md or --log.

PERF:
    Opens each sample without creating a window and appends measured parse rows.

A5 MEMORY:
    a5-memory opens N real samples sequentially in one process, drops the previous
    DemoDocument before each open, and reports Windows current working-set MiB.

PANIC PROBE:
    Explicitly triggers a controlled panic after initializing daily tracing. It writes a crash
    report with a backtrace and the last 200 log lines, then exits nonzero as a real panic.

EXIT CODES:
    0 success, 1 golden mismatch, 2 usage/IO/parse error.
"#;

#[derive(Debug, Default)]
struct Options {
    samples: Option<PathBuf>,
    golden_dir: Option<PathBuf>,
    log: Option<PathBuf>,
    update: bool,
    inject_golden_fault: bool,
    help: bool,
    worker: Option<PathBuf>,
    log_dir: Option<PathBuf>,
    lines: usize,
    json: Option<PathBuf>,
    max_ticks: usize,
    mode: Option<String>,
    repetitions: usize,
    cache_dir: Option<PathBuf>,
    seconds: u64,
    seed: u64,
    random: usize,
    maps: Vec<String>,
    preview_px: u32,
    crosshair_players: usize,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                let value = args.get(index + 1).ok_or("--json requires a file")?;
                options.json = Some(PathBuf::from(value));
                index += 2;
            }
            "--mode" => {
                let value = args.get(index + 1).ok_or("--mode requires cold or warm")?;
                if value != "cold" && value != "warm" {
                    return Err("--mode requires cold or warm".into());
                }
                options.mode = Some(value.clone());
                index += 2;
            }
            "--seconds" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--seconds requires a positive integer")?;
                options.seconds = value
                    .parse()
                    .map_err(|_| "--seconds requires a positive integer")?;
                index += 2;
            }
            "--repetitions" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--repetitions requires a positive integer")?;
                options.repetitions = value
                    .parse()
                    .map_err(|_| "--repetitions requires a positive integer")?;
                index += 2;
            }
            "--cache-dir" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--cache-dir requires a directory")?;
                options.cache_dir = Some(PathBuf::from(value));
                index += 2;
            }
            "--seed" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--seed requires an unsigned integer")?;
                options.seed = value
                    .parse()
                    .map_err(|_| "--seed requires an unsigned integer")?;
                index += 2;
            }
            "--random" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--random requires a positive integer")?;
                options.random = value
                    .parse()
                    .map_err(|_| "--random requires a positive integer")?;
                index += 2;
            }
            "--map" => {
                let value = args.get(index + 1).ok_or("--map requires a map name")?;
                options.maps.push(value.clone());
                index += 2;
            }
            "--preview" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--preview requires 512 or 1024")?;
                let px = value
                    .parse::<u32>()
                    .map_err(|_| "--preview requires 512 or 1024")?;
                if px != 512 && px != 1024 && px != 256 {
                    return Err("--preview requires 512 or 1024".into());
                }
                options.preview_px = px;
                index += 2;
            }
            "--crosshair-players" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--crosshair-players requires a positive integer")?;
                options.crosshair_players = value
                    .parse()
                    .map_err(|_| "--crosshair-players requires a positive integer")?;
                index += 2;
            }
            "--max-ticks" => {
                let value = args.get(index + 1).ok_or("--max-ticks requires a number")?;
                options.max_ticks = value
                    .parse()
                    .map_err(|_| "--max-ticks requires a positive integer")?;
                index += 2;
            }
            "--help" | "-h" => {
                options.help = true;
                index += 1;
            }
            "--samples" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--samples requires a directory")?;
                options.samples = Some(PathBuf::from(value));
                index += 2;
            }
            "--golden-dir" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--golden-dir requires a directory")?;
                options.golden_dir = Some(PathBuf::from(value));
                index += 2;
            }
            "--log" => {
                let value = args.get(index + 1).ok_or("--log requires a file")?;
                options.log = Some(PathBuf::from(value));
                index += 2;
            }
            "--update" => {
                options.update = true;
                index += 1;
            }
            "--inject-golden-fault" => {
                options.inject_golden_fault = true;
                index += 1;
            }
            "--worker" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--worker requires a sample path")?;
                options.worker = Some(PathBuf::from(value));
                index += 2;
            }
            "--log-dir" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--log-dir requires a directory")?;
                options.log_dir = Some(PathBuf::from(value));
                index += 2;
            }
            "--lines" => {
                let value = args.get(index + 1).ok_or("--lines requires a number")?;
                options.lines = value
                    .parse()
                    .map_err(|_| "--lines requires a positive integer")?;
                index += 2;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(options)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exit_code = run(&args);
    std::process::exit(exit_code);
}

fn run(args: &[String]) -> i32 {
    if args.is_empty() {
        eprintln!("missing command; run demosight-testkit --help");
        return 2;
    }
    if matches!(args[0].as_str(), "--help" | "-h" | "help") {
        println!("{HELP}");
        return 0;
    }
    let command = args[0].as_str();
    let options = match parse_options(&args[1..]) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("usage error: {error}");
            return 2;
        }
    };
    if options.help {
        println!("{HELP}");
        return 0;
    }
    match command {
        "golden" => run_golden(&options),
        "perf" => run_perf(&options),
        "fields" => run_fields(&options),
        "schema-fields" => run_schema_fields(&options),
        "b3-schema" => run_b3_schema(&options),
        "b3-probe" => run_b3_probe(&options),
        "round-probe" => run_round_probe(&options),
        "a3-probe" => run_a3_probe(&options),
        "verify-tickstore" => run_verify_tickstore(&options),
        "verify-events" => run_verify_events(&options),
        "verify-stats" => run_verify_stats(&options),
        "verify-hud" => run_verify_hud(&options),
        "b3-accept" => run_b3_accept_cli(&options),
        "verify-cache" => run_verify_cache(&options),
        "a1-perf" => run_a1_perf(&options),
        "a5-memory" => run_a5_memory(&options),
        "a4-cache" => run_a4_cache(&options),
        "a2-accept" => run_a2_accept(&options),
        "panic-probe" => run_panic_probe(&options),
        other => {
            eprintln!("unknown command: {other}; run demosight-testkit --help");
            2
        }
    }
}

fn run_a4_cache(options: &Options) -> i32 {
    let maps = if options.maps.is_empty() {
        vec!["de_dust2".to_string(), "de_anubis".to_string()]
    } else {
        options.maps.clone()
    };
    let args = a4::CacheArgs {
        maps,
        json: options.json.clone(),
        cache_dir: options.cache_dir.clone(),
        preview_px: if options.preview_px == 0 {
            512
        } else {
            options.preview_px
        },
    };
    match a4::run(&args) {
        Ok(report) => {
            println!(
                "A4_CACHE_PASS={} cs2_version={} parser_version={} cache_root={}",
                report.pass, report.cs2_version, report.parser_version, report.cache_root
            );
            if report.pass { 0 } else { 1 }
        }
        Err(error) => {
            eprintln!("a4-cache failed: {error}");
            2
        }
    }
}

fn run_golden(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mut entries = Vec::with_capacity(samples.samples.len());
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let document = match DemoDocument::open(&path) {
            Ok(document) => document,
            Err(error) => {
                eprintln!("cannot parse sample {}: {error}", sample.identity.file_name);
                return 2;
            }
        };
        let mut entry = summarize_document(
            sample.identity.clone(),
            &DocumentData::from_document(&document),
        );
        if options.inject_golden_fault {
            inject_test_fault(&mut entry);
        }
        entries.push(entry);
    }
    let actual = match build_manifest(entries) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("cannot build golden manifest: {error}");
            return 2;
        }
    };
    let dir = golden_dir(options.golden_dir.as_deref());
    let manifest_path = dir.join(GOLDEN_MANIFEST_FILE);
    if options.update {
        return match write_manifest(&manifest_path, &actual) {
            Ok(()) => {
                println!("UPDATED {}", manifest_path.display());
                print_entry_lines(&actual);
                0
            }
            Err(error) => {
                eprintln!("cannot update golden manifest: {error}");
                2
            }
        };
    }
    if !manifest_path.exists() {
        return match write_manifest(&manifest_path, &actual) {
            Ok(()) => {
                println!("CREATED {}", manifest_path.display());
                print_entry_lines(&actual);
                0
            }
            Err(error) => {
                eprintln!("cannot create golden manifest: {error}");
                2
            }
        };
    }
    let expected = match read_manifest(&manifest_path) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("cannot read golden manifest: {error}");
            return 2;
        }
    };
    let differences = diff_manifests(&expected, &actual);
    if differences.is_empty() {
        println!("GOLDEN PASS {}", manifest_path.display());
        print_entry_lines(&actual);
        0
    } else {
        eprintln!("GOLDEN MISMATCH against {}", manifest_path.display());
        for difference in differences {
            eprintln!("  {difference}");
        }
        1
    }
}

fn inject_test_fault(entry: &mut GoldenEntry) {
    if let Some(count) = entry
        .event_counts
        .iter_mut()
        .find(|count| count.kind == "Kill")
    {
        count.count = count.count.saturating_add(1);
        eprintln!("WARN: test-only golden fault injected: Kill count +1");
    }
}

fn print_entry_lines(manifest: &GoldenManifest) {
    for entry in &manifest.entries {
        println!(
            "  {} map={} ticks={}..{} rounds={} players={} events={}",
            entry.sample.file_name,
            entry.map_name,
            entry.tick_range.first,
            entry.tick_range.last,
            entry.round_count,
            entry.players.len(),
            entry.raw_event_total
        );
    }
    println!(
        "  schema={} tool={} entries={} v1_duplicate_baseline={}",
        manifest.schema_version,
        manifest.tool_version,
        manifest.entries.len(),
        manifest.v1_duplicate_baseline
    );
}

fn load_samples(cli: Option<&Path>) -> Result<demosight_testkit::samples::SampleSet, i32> {
    let dir = match resolve_samples_dir(cli) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("sample error: {error}");
            return Err(2);
        }
    };
    match discover_samples(&dir) {
        Ok(set) => {
            for warning in &set.warnings {
                eprintln!("WARN: {warning}");
            }
            for sample in &set.samples {
                println!(
                    "SAMPLE {} size={} mtime_unix={} sha256={}",
                    sample.identity.file_name,
                    sample.identity.size_bytes,
                    sample
                        .modified_unix_secs
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "unknown".to_string()),
                    sample.identity.sha256
                );
            }
            Ok(set)
        }
        Err(error) => {
            eprintln!("sample error: {error}");
            Err(2)
        }
    }
}

fn run_b3_probe(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mut rows = Vec::new();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        match demosight_demo::fields::probe_b3_fields(&path) {
            Ok(report) => {
                println!(
                    "B3_PROBE {} ticks={}..{} tick_count={} rows={} crosshair_values={} ammo_present={} ammo_nonzero={} inventory_present={} inventory_nonzero={} clock_present={} bomb_ticks={} mvp_events={} player_death_keys={:?}",
                    report.sample,
                    report.first_tick.unwrap_or(-1),
                    report.last_tick.unwrap_or(-1),
                    report.tick_count,
                    report.player_row_count,
                    report.crosshair_values,
                    report.ammo_present,
                    report.ammo_nonzero,
                    report.inventory_present,
                    report.inventory_nonzero,
                    report.clock_present,
                    report.bomb_ticks,
                    report.mvp_event_count,
                    report.player_death_keys
                );
                rows.push(report);
            }
            Err(error) => {
                eprintln!("cannot b3-probe {}: {error}", sample.identity.file_name);
                return 2;
            }
        }
    }
    if let Some(json) = &options.json {
        let bytes = match serde_json::to_vec_pretty(&rows) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("cannot serialize b3 probe: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::write(json, bytes) {
            eprintln!("cannot write {}: {error}", json.display());
            return 2;
        }
    }
    0
}
fn run_b3_schema(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let Some(first) = samples.samples.first() else {
        return 2;
    };
    let path = samples.dir.join(&first.identity.file_name);
    let needles = [
        "m_iClip",
        "m_iPrimaryReserveAmmo",
        "m_iSecondaryReserveAmmo",
        "m_iAmmo",
        "m_hMyWeapons",
        "m_hActiveWeapon",
        "m_iItemDefinitionIndex",
        "m_flC4Blow",
        "m_flTimerLength",
        "m_bBombTicking",
        "m_bBombPlanted",
        "m_iRoundTime",
        "m_flGameTime",
        "m_totalRoundsPlayed",
        "m_iRoundWinStatus",
        "m_eRoundWinReason",
        "m_fRoundStartTime",
        "m_flRoundStartTime",
        "m_bFreezePeriod",
        "m_iTeamScore",
        "m_iNumCT",
        "m_iNumT",
        "m_iRoundMVP",
        "mvp",
    ];
    let rows = match demosight_demo::fields::dump_b3_schema(&path, &needles) {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("cannot dump b3 schema: {error}");
            return 2;
        }
    };
    for (class, name, ty) in rows {
        println!("B3SCHEMA {class} :: {name} : {ty}");
    }
    0
}
fn run_schema_fields(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let Some(first) = samples.samples.first() else {
        return 2;
    };
    let path = samples.dir.join(&first.identity.file_name);
    for spec in [
        "CCSPlayerPawn:MOVEMENT",
        "CCSPlayerPawn:AIM",
        "CCSPlayerPawn:VIEW",
        "CCSPlayerPawn:FOV",
        "CCSPlayerPawn:FLASH",
        "CCSPlayerController:CROSSHAIR",
        "CCSPlayerPawn:CLIP",
        "CCSPlayerPawn:AMMO",
        "CCSPlayerPawn:WEAPON",
        "CCSPlayerPawn:RESERVE",
        "CCSPlayerPawn:INVENTORY",
        "CCSPlayer_WeaponServices:AMMO",
        "CCSPlayer_WeaponServices:WEAPON",
        "CCSWeaponBase:CLIP",
        "CCSWeaponBase:AMMO",
        "CCSWeaponBase:RESERVE",
        "CCSWeaponBaseGun:CLIP",
        "CCSWeaponBaseGun:AMMO",
        "CCSWeaponBaseGun:RESERVE",
        "CC4:C4",
        "CC4:BOMB",
        "CCSGameRulesProxy:RULE",
        "CCSGameRulesProxy:TIME",
        "CCSGameRulesProxy:ROUND",
        "CCSGameRulesProxy:BOMB",
        "CCSGameRules:RULE",
        "CCSGameRules:TIME",
        "CCSGameRules:ROUND",
        "CCSGameRules:BOMB",
    ] {
        let (class, needle) = spec.split_once(':').unwrap();
        let matches = match demosight_demo::fields::dump_schema_fields(&path, class, needle) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("schema dump failed: {e}");
                return 2;
            }
        };
        for (name, ty) in matches {
            println!("SCHEMA {class} :: {name} : {ty}");
        }
    }
    0
}

fn run_round_probe(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mut rows = Vec::new();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let document = match DemoDocument::open_with_options(
            &path,
            demosight_demo::OpenOptions::with_cache(demosight_demo::cache::CacheOptions::disabled()),
        ) {
            Ok(document) => document,
            Err(error) => {
                eprintln!(
                    "cannot open {} for round-probe: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        let rounds = document.rounds();
        let freeze_non_null = rounds
            .iter()
            .filter(|round| round.freeze_end_tick.is_some())
            .count();
        let official_non_null = rounds
            .iter()
            .filter(|round| round.official_end_tick.is_some())
            .count();
        let first = rounds.first().map(|round| {
            format!(
                "number={} start={:?} freeze_end={:?} end={} official_end={:?}",
                round.number,
                round.start_tick,
                round.freeze_end_tick,
                round.end_tick,
                round.official_end_tick
            )
        });
        let row = serde_json::json!({
            "sample": sample.identity.file_name,
            "tick_rate": document.tick_store().tick_rate,
            "tick_rate_source": format!("{:?}", document.build_diagnostics().tick_rate_source),
            "rounds": rounds.len(),
            "freeze_end_non_null": freeze_non_null,
            "official_end_non_null": official_non_null,
            "first_round": first,
        });
        println!(
            "ROUNDS {} tick_rate={:.3} source={:?} rounds={} freeze_end_non_null={} official_end_non_null={} first={}",
            sample.identity.file_name,
            document.tick_store().tick_rate,
            document.build_diagnostics().tick_rate_source,
            rounds.len(),
            freeze_non_null,
            official_non_null,
            first.as_deref().unwrap_or("-")
        );
        rows.push(row);
    }
    if let Some(json) = &options.json {
        let bytes = match serde_json::to_vec_pretty(&rows) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("cannot serialize round probe: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::write(json, bytes) {
            eprintln!("cannot write {}: {error}", json.display());
            return 2;
        }
    }
    0
}

fn run_a3_probe(options: &Options) -> i32 {
    let dir = match resolve_samples_dir(options.samples.as_deref()) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("sample error: {error}");
            return 2;
        }
    };
    let max_ticks = options.max_ticks.clamp(50, 5000) as i32;
    match demosight_testkit::a3::run(&dir, options.json.as_deref(), max_ticks) {
        Ok(report) => {
            for sample in &report.samples {
                println!(
                    "A3_SAMPLE {} map={} ticks={}..{} states={} eye_height={} punch={} scoped={} fov_nonzero={} scoped_fov={}",
                    sample.sample,
                    sample.map,
                    sample.first_tick,
                    sample.last_tick,
                    sample.player_states_scanned,
                    sample.nonzero_eye_height,
                    sample.nonzero_punch,
                    sample.scoped_states,
                    sample.nonzero_fov,
                    sample.scoped_nonzero_fov
                );
            }
            for moment in &report.moments {
                println!(
                    "A3_MOMENT {} sample={} tick={} player={} eye_height={} fov={} scoped={} punch={:?}",
                    moment.category,
                    moment.sample,
                    moment.tick,
                    moment.player,
                    moment.camera_eye_height,
                    moment.fov,
                    moment.is_scoped,
                    moment.punch
                );
            }
            0
        }
        Err(error) => {
            eprintln!("a3-probe failed: {error}");
            2
        }
    }
}
fn run_fields(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mut reports = Vec::with_capacity(samples.samples.len());
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        match demosight_demo::fields::probe_fields(&path) {
            Ok(report) => {
                println!(
                    "FIELD_PROBE {} ticks={}..{} tick_count={} rows={} rate={:.3} usercmd_frames={} usercmd_decoded={}",
                    report.sample,
                    report.first_tick.unwrap_or(-1),
                    report.last_tick.unwrap_or(-1),
                    report.tick_count,
                    report.player_row_count,
                    report.tick_rate,
                    report.usercmd_frames,
                    report.usercmd_decoded_mouse_frames
                );
                for entry in &report.availability {
                    println!(
                        "  FIELD {} owner={:?} source={:?} state={:?} path={} observed={} nonzero={} note={}",
                        entry.field,
                        entry.owner,
                        entry.source,
                        entry.state,
                        entry.resolved_path.as_deref().unwrap_or("-"),
                        entry.observed_values,
                        entry.nonzero_values,
                        entry.note
                    );
                }
                for row in report
                    .first_rows
                    .iter()
                    .take(options.max_ticks.clamp(1, 100))
                {
                    println!(
                        "  ROW tick={} id={} team={:?} alive={} pos={:?} eye={:?} eye_height={:?} punch={:?} buttons={:?} flags={} hp={:?} armor={:?} money={:?} flash={:?} fov={:?} crosshair={:?} weapon={:?}",
                        row.tick.get(),
                        row.id.display_key(),
                        row.team,
                        row.alive,
                        row.position,
                        row.eye,
                        row.eye_height,
                        row.punch,
                        row.buttons,
                        row.flags,
                        row.health,
                        row.armor,
                        row.money,
                        row.flash_remaining,
                        row.fov,
                        row.crosshair_code,
                        row.weapon_id
                    );
                }
                for diag in &report.diagnostics {
                    eprintln!("DIAG {}: {diag}", report.sample);
                }
                reports.push(report);
            }
            Err(error) => {
                eprintln!(
                    "cannot probe fields in {}: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        }
    }
    if let Some(json) = &options.json {
        let bytes = match serde_json::to_vec_pretty(&reports) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("cannot serialize field report: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::write(json, bytes) {
            eprintln!("cannot write {}: {error}", json.display());
            return 2;
        }
    }
    0
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> bool {
    let bytes = match serde_json::to_vec_pretty(value) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot serialize {}: {error}", path.display());
            return false;
        }
    };
    if let Err(error) = std::fs::write(path, bytes) {
        eprintln!("cannot write {}: {error}", path.display());
        return false;
    }
    true
}

fn run_verify_tickstore(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let requested = options.random.max(1);
    let mut report = a1::new_tickstore_verification(options.seed, requested);
    let base = requested / samples.samples.len().max(1);
    let remainder = requested % samples.samples.len().max(1);
    for (index, sample) in samples.samples.iter().enumerate() {
        let path = samples.dir.join(&sample.identity.file_name);
        let document = match DemoDocument::open_with_options(
            &path,
            demosight_demo::OpenOptions::with_cache(demosight_demo::cache::CacheOptions::disabled()),
        ) {
            Ok(document) => document,
            Err(error) => {
                eprintln!(
                    "cannot open {} for verify-tickstore: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        let count = base + usize::from(index < remainder);
        if count == 0 {
            continue;
        }
        match a1::verify_tickstore_sample(
            &document,
            &sample.identity.file_name,
            count,
            options.seed,
        ) {
            Ok(sample_report) => {
                for check in &sample_report.checks {
                    println!(
                        "TICKSTORE {} tick={} player={} position={} view={} health={}",
                        check.sample,
                        check.tick,
                        check.player,
                        check.position_match,
                        check.view_match,
                        check.health_match
                    );
                }
                for mismatch in &sample_report.mismatches {
                    eprintln!("MISMATCH {mismatch}");
                }
                println!(
                    "TICKSTORE_SAMPLE {} checked={} requested={} candidates={} mismatches={} bytes={} velocity={:?}",
                    sample_report.sample,
                    sample_report.checked,
                    sample_report.requested,
                    sample_report.candidate_count,
                    sample_report.mismatches.len(),
                    sample_report.tick_store_bytes,
                    sample_report.velocity_storage
                );
                a1::add_tickstore_sample(&mut report, sample_report);
            }
            Err(error) => {
                eprintln!("verify-tickstore failed: {error}");
                return 2;
            }
        }
    }
    println!(
        "TICKSTORE_TOTAL requested={} checked={} mismatches={} seed={}",
        report.requested_total, report.checked_total, report.mismatch_count, report.seed
    );
    if let Some(json) = &options.json
        && !write_json(json, &report)
    {
        return 2;
    }
    if report.mismatch_count == 0
        && report.checked_total == requested
        && report.requested_total == requested
    {
        0
    } else {
        1
    }
}

fn run_verify_events(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mut report = a1::EventVerification::default();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let document = match DemoDocument::open_with_options(
            &path,
            demosight_demo::OpenOptions::with_cache(demosight_demo::cache::CacheOptions::disabled()),
        ) {
            Ok(document) => document,
            Err(error) => {
                eprintln!(
                    "cannot open {} for verify-events: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        let sample_report = a1::verify_events_sample(&document, &sample.identity.file_name);
        println!(
            "EVENTS {} events={} kills={} timeline_kills={} duplicate_kill_keys={} sequence_mismatches={} typed={:?} dup_sources={:?}",
            sample_report.sample,
            sample_report.event_count,
            sample_report.kill_count,
            sample_report.kill_timeline_count,
            sample_report.duplicate_kill_keys,
            sample_report.sequence_mismatches.len(),
            sample_report.typed_counts,
            sample_report.duplicate_source_counts
        );
        for mismatch in &sample_report.sequence_mismatches {
            eprintln!("MISMATCH {}: {mismatch}", sample_report.sample);
        }
        a1::add_event_sample(&mut report, sample_report);
    }
    println!(
        "EVENTS_TOTAL samples={} mismatches={}",
        report.samples.len(),
        report.mismatch_count
    );
    if let Some(json) = &options.json
        && !write_json(json, &report)
    {
        return 2;
    }
    if report.mismatch_count == 0 { 0 } else { 1 }
}

fn run_verify_hud(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let random = options.random;
    let crosshair_players = options.crosshair_players;
    let seed = if options.seed == 0 {
        0xB3B3_B3B3
    } else {
        options.seed
    };

    if crosshair_players > 0 {
        let mut opened = Vec::new();
        for sample in &samples.samples {
            let path = samples.dir.join(&sample.identity.file_name);
            match demosight_testkit::b3::open_for_hud(&path) {
                Ok(doc) => opened.push((sample.identity.file_name.clone(), doc)),
                Err(error) => {
                    eprintln!(
                        "cannot open {} for verify-hud crosshair: {error}",
                        sample.identity.file_name
                    );
                    return 2;
                }
            }
            if opened.len() >= 3 {
                break;
            }
        }
        match demosight_testkit::b3::verify_crosshair_players(&opened, crosshair_players) {
            Ok(report) => {
                println!(
                    "CROSSHAIR requested={} players={}",
                    report.requested,
                    report.players.len()
                );
                for row in &report.players {
                    println!(
                        "CROSSHAIR_PLAYER sample={} player={} tick={} valid={} code={} spec={:?} geometry={:?}",
                        row.sample,
                        row.player,
                        row.tick,
                        row.valid,
                        row.raw_code,
                        row.spec,
                        row.geometry
                    );
                }
                if report.players.len() < crosshair_players {
                    eprintln!(
                        "verify-hud: only {} distinct players with crosshair codes found",
                        report.players.len()
                    );
                    return 2;
                }
                if let Some(json) = &options.json
                    && !write_json(json, &report)
                {
                    return 2;
                }
                return 0;
            }
            Err(error) => {
                eprintln!("verify-hud crosshair failed: {error}");
                return 2;
            }
        }
    }

    if random > 0 {
        let mut opened = Vec::new();
        for sample in &samples.samples {
            let path = samples.dir.join(&sample.identity.file_name);
            match demosight_testkit::b3::open_for_hud(&path) {
                Ok(doc) => opened.push((sample.identity.file_name.clone(), doc)),
                Err(error) => {
                    eprintln!(
                        "cannot open {} for verify-hud random: {error}",
                        sample.identity.file_name
                    );
                    return 2;
                }
            }
        }
        match demosight_testkit::b3::verify_random_ticks(&opened, random, seed) {
            Ok(report) => {
                println!(
                    "HUD_RANDOM seed={} requested={} snapshots={}",
                    report.seed,
                    report.requested,
                    report.snapshots.len()
                );
                for row in &report.snapshots {
                    println!(
                        "HUD_TICK sample={} tick={} player={} hp={} armor={} clip={:?} reserve={:?} money={} weapon={:?} round_time={:?} bomb={} bomb_countdown={:?} score={}:{} alive={}:{}",
                        row.sample,
                        row.tick,
                        row.selected_player,
                        row.bottom.health,
                        row.bottom.armor,
                        row.bottom.clip_ammo,
                        row.bottom.reserve_ammo,
                        row.bottom.money,
                        row.bottom.weapon,
                        row.round_time_remaining,
                        row.bomb_planted,
                        row.bomb_countdown,
                        row.score_t,
                        row.score_ct,
                        row.alive_t,
                        row.alive_ct
                    );
                }
                if let Some(json) = &options.json
                    && !write_json(json, &report)
                {
                    return 2;
                }
                return 0;
            }
            Err(error) => {
                eprintln!("verify-hud random failed: {error}");
                return 2;
            }
        }
    }

    let mut report = demosight_testkit::b3::HudVerification::default();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let document = match demosight_testkit::b3::open_for_hud(&path) {
            Ok(doc) => doc,
            Err(error) => {
                eprintln!(
                    "cannot open {} for verify-hud: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        match demosight_testkit::b3::verify_scoreboard_sample(&document, &sample.identity.file_name)
        {
            Ok(sample_report) => {
                for row in &sample_report.rows {
                    println!(
                        "HUD_STATS {} player={} hud={:?} demo={:?} awpy={:?} equal={} damage={} awpy_adr={:.4} awpy_rounds={} raw_damage={:.3} delta={:.3} mvps={:?} mvp_reason={}",
                        sample_report.sample,
                        row.player,
                        row.hud,
                        row.demo,
                        row.independent_awpy,
                        row.equal,
                        row.damage,
                        row.awpy_adr,
                        row.awpy_rounds_played,
                        row.awpy_raw_damage,
                        row.damage_delta_vs_raw,
                        row.mvps,
                        row.mvp_reason
                    );
                }
                println!(
                    "HUD_SAMPLE {} rows={} mismatches={} mvp_available={}",
                    sample_report.sample,
                    sample_report.rows.len(),
                    sample_report.mismatches,
                    sample_report.mvp_available
                );
                report.mismatches += sample_report.mismatches;
                report.mvp_available |= sample_report.mvp_available;
                report.samples.push(sample_report);
            }
            Err(error) => {
                eprintln!("verify-hud failed: {error}");
                return 2;
            }
        }
    }
    println!(
        "HUD_TOTAL samples={} mismatches={} mvp_available={}",
        report.samples.len(),
        report.mismatches,
        report.mvp_available
    );
    if let Some(json) = &options.json
        && !write_json(json, &report)
    {
        return 2;
    }
    if report.mismatches == 0 { 0 } else { 1 }
}

fn run_b3_accept_cli(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let random = if options.random == 0 {
        10
    } else {
        options.random
    };
    let crosshair_players = if options.crosshair_players == 0 {
        5
    } else {
        options.crosshair_players
    };
    let seed = if options.seed == 0 {
        0xB3B3_B3B3
    } else {
        options.seed
    };
    let mut opened = Vec::new();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        match demosight_testkit::b3::open_for_hud(&path) {
            Ok(doc) => opened.push((sample.identity.file_name.clone(), doc)),
            Err(error) => {
                eprintln!(
                    "cannot open {} for b3-accept: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        }
    }
    let report = match demosight_testkit::b3::run_b3_accept(
        &opened,
        "20261220-054504-implement",
        random,
        seed,
        crosshair_players,
    ) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("b3-accept failed: {error}");
            return 2;
        }
    };
    println!(
        "B3_ACCEPT samples={} random_ticks={} crosshair_players={} scoreboard_rows={} mismatches={} mvp_available={} passed={}",
        report.acceptance_checks.samples,
        report.acceptance_checks.random_ticks,
        report.acceptance_checks.crosshair_players,
        report.acceptance_checks.scoreboard_rows,
        report.acceptance_checks.scoreboard_mismatches,
        report
            .field_availability
            .as_ref()
            .is_some_and(|f| f.mvp_available),
        report.acceptance_checks.passed
    );
    if let Some(json) = &options.json
        && !write_json(json, &report)
    {
        return 2;
    }
    if let Some(log) = &options.log
        && let Err(error) = std::fs::write(log, &report.mvp_availability_markdown)
    {
        eprintln!("cannot write {}: {error}", log.display());
        return 2;
    }
    if report.acceptance_checks.passed {
        0
    } else {
        1
    }
}
fn run_verify_stats(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mut report = a1::StatsVerification::default();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let document = match DemoDocument::open_with_options(
            &path,
            demosight_demo::OpenOptions::with_cache(demosight_demo::cache::CacheOptions::disabled()),
        ) {
            Ok(document) => document,
            Err(error) => {
                eprintln!(
                    "cannot open {} for verify-stats: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        match a1::verify_stats_sample(&document, &sample.identity.file_name) {
            Ok(sample_report) => {
                for row in &sample_report.rows {
                    println!(
                        "STATS {} player={} ours={:?} awpy={:?} equal={}",
                        sample_report.sample, row.player, row.ours, row.awpy, row.equal
                    );
                }
                println!(
                    "STATS_SAMPLE {} rows={} mismatches={}",
                    sample_report.sample,
                    sample_report.rows.len(),
                    sample_report.mismatch_count
                );
                a1::add_stats_sample(&mut report, sample_report);
            }
            Err(error) => {
                eprintln!("verify-stats failed: {error}");
                return 2;
            }
        }
    }
    println!(
        "STATS_TOTAL samples={} mismatches={}",
        report.samples.len(),
        report.mismatch_count
    );
    if let Some(json) = &options.json
        && !write_json(json, &report)
    {
        return 2;
    }
    if report.mismatch_count == 0 { 0 } else { 1 }
}

fn run_verify_cache(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let root = match &options.cache_dir {
        Some(path) => path.clone(),
        None => {
            eprintln!("verify-cache requires --cache-dir <isolated dir>");
            return 2;
        }
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        eprintln!(
            "cannot create isolated cache dir {}: {error}",
            root.display()
        );
        return 2;
    }
    let mut reports = Vec::new();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let isolated = root.join(sample.identity.sha256.chars().take(16).collect::<String>());
        let _ = std::fs::remove_dir_all(&isolated);
        match a1::verify_cache_trajectory(&path, &sample.identity.file_name, &isolated) {
            Ok(report) => {
                for step in &report.steps {
                    println!(
                        "CACHE {} step={} wall_ms={} status={} tick_store_bytes={} stages={}",
                        report.sample,
                        step.step,
                        step.wall_ms,
                        step.status,
                        step.tick_store_bytes,
                        step.stages.join(" -> ")
                    );
                }
                println!(
                    "CACHE_SAMPLE {} steps={} rebuilt_cache_exists={} cache_dir={}",
                    report.sample,
                    report.steps.len(),
                    report.rebuilt_cache_exists,
                    report.cache_dir
                );
                reports.push(report);
            }
            Err(error) => {
                eprintln!("verify-cache failed: {error}");
                return 2;
            }
        }
    }
    println!("CACHE_TOTAL samples={}", reports.len());
    if let Some(json) = &options.json
        && !write_json(json, &reports)
    {
        return 2;
    }
    0
}

fn run_a1_perf(options: &Options) -> i32 {
    if let Some(path) = &options.worker {
        return run_perf_worker_impl(path, true);
    }
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let mode = match options.mode.as_deref() {
        Some("cold") => "cold",
        Some("warm") => "warm",
        _ => {
            eprintln!("a1-perf requires --mode cold or --mode warm");
            return 2;
        }
    };
    let repetitions = if options.repetitions == 0 {
        3
    } else {
        options.repetitions
    };
    let cache_root = options
        .cache_dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("otto-a1-perf"));
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };

    let commit = git_commit();
    let executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("cannot locate a1-perf worker executable: {error}");
            return 2;
        }
    };
    let mut all_reports = Vec::new();
    let mut failed = false;
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let sample_cache = cache_root.join(format!(
            "{}-{}",
            mode,
            sample.identity.sha256.chars().take(16).collect::<String>()
        ));
        let _ = std::fs::remove_dir_all(&sample_cache);
        let mut warmup = None;
        let mut rows = Vec::new();
        let runs = if mode == "warm" {
            repetitions + 1
        } else {
            repetitions
        };
        for run in 0..runs {
            let run_label = if mode == "warm" && run == 0 {
                "warmup".to_string()
            } else if mode == "warm" {
                format!("warm-{}", run)
            } else {
                format!("cold-{}", run + 1)
            };
            let dir = if mode == "warm" {
                sample_cache.join("warm")
            } else {
                sample_cache.join(&run_label)
            };
            if run == 0 {
                let _ = std::fs::remove_dir_all(&dir);
            }
            let output = match Command::new(&executable)
                .args(["a1-perf", "--worker"])
                .arg(&path)
                .env("DEMOSIGHT_A1_PERF_CACHE_DIR", &dir)
                .env("DEMOSIGHT_A1_PERF_MODE", mode)
                .output()
            {
                Ok(output) => output,
                Err(error) => {
                    eprintln!(
                        "cannot start a1-perf worker for {}: {error}",
                        sample.identity.file_name
                    );
                    return 2;
                }
            };
            if !output.status.success() {
                eprintln!(
                    "a1-perf worker failed for {} (exit {:?}): {}",
                    sample.identity.file_name,
                    output.status.code(),
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                return 2;
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let Some(line) = stdout
                .lines()
                .flat_map(|line| line.split_whitespace())
                .find(|token| token.starts_with("{\"date_utc\""))
            else {
                eprintln!(
                    "a1-perf worker produced no JSON for {}",
                    sample.identity.file_name
                );
                return 2;
            };
            let mut row: a1::A1PerfRow = match serde_json::from_str(line) {
                Ok(row) => row,
                Err(error) => {
                    eprintln!(
                        "cannot decode a1-perf worker row for {}: {error}",
                        sample.identity.file_name
                    );
                    return 2;
                }
            };
            let expected_status = if mode == "cold" || run == 0 {
                "Miss"
            } else {
                "Hit"
            };
            if row.cache_status != expected_status
                || row.profile != profile
                || row.git_commit != commit
            {
                eprintln!(
                    "a1-perf worker row mismatch for {} run={}: status={} expected={} profile={} commit={}",
                    sample.identity.file_name,
                    run,
                    row.cache_status,
                    expected_status,
                    row.profile,
                    row.git_commit
                );
                return 2;
            }
            if mode == "warm" && run == 0 {
                warmup = Some(row);
            } else {
                row.run = run + 1;
                rows.push(row);
            }
        }
        let worst = rows.iter().map(|row| row.parse_wall_ms).max().unwrap_or(0);
        let limit = if mode == "cold" {
            a1::COLD_LIMIT_MS
        } else {
            a1::WARM_LIMIT_MS
        };
        let report = a1::A1PerfReport {
            mode: mode.to_string(),
            sample: sample.identity.file_name.clone(),
            size_bytes: sample.identity.size_bytes,
            sha256: sample.identity.sha256.clone(),
            cache_dir: sample_cache.display().to_string(),
            warmup,
            rows,
            worst_parse_wall_ms: worst,
            limit_ms: limit,
            threshold_pass: worst <= limit,
            profile: profile.to_string(),
            commit: commit.clone(),
        };
        for row in &report.rows {
            println!("{}", serde_json::to_string(row).unwrap_or_default());
        }
        println!(
            "A1_PERF sample={} mode={} profile={} worst_ms={} limit_ms={} threshold_pass={}",
            report.sample,
            report.mode,
            report.profile,
            report.worst_parse_wall_ms,
            report.limit_ms,
            report.threshold_pass
        );
        if !report.threshold_pass {
            failed = true;
        }
        all_reports.push(report);
    }
    let log_path = options
        .log
        .clone()
        .unwrap_or_else(|| PathBuf::from("docs/perf-log.md"));
    for report in &all_reports {
        if let Err(error) = a1::append_a1_perf_rows(&log_path, report) {
            eprintln!("cannot append A1 perf rows: {error}");
            return 2;
        }
    }
    if let Some(json) = &options.json
        && !write_json(json, &all_reports)
    {
        return 2;
    }
    if failed { 1 } else { 0 }
}
fn run_a5_memory(options: &Options) -> i32 {
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let repetitions = if options.repetitions == 0 {
        20
    } else {
        options.repetitions
    };
    let mut paths = Vec::with_capacity(repetitions);
    for index in 0..repetitions {
        let sample = &samples.samples[index % samples.samples.len()];
        paths.push(samples.dir.join(&sample.identity.file_name));
    }
    let measurements = demosight_testkit::perf::measure_repeated_open_memory(&paths);
    if measurements.len() != repetitions {
        eprintln!(
            "a5-memory only measured {}/{} samples; a sample failed to open",
            measurements.len(),
            repetitions
        );
        return 2;
    }
    let baseline_after_first = measurements.first().map(|m| m.after_mib).unwrap_or(0);
    // A5-2 compares the post-open working set after the 20th open against the post-open
    // working set after the 1st open; the settled counter also exposes memory after drop.
    let fallback_after_last = measurements.last().map(|m| m.after_mib).unwrap_or(0);
    let settled_after_last = measurements.last().map(|m| m.settled_mib).unwrap_or(0);
    if cfg!(target_os = "windows")
        && (baseline_after_first == 0 || fallback_after_last == 0 || settled_after_last == 0)
    {
        eprintln!("a5-memory could not read Windows current working set");
        return 2;
    }
    let delta = fallback_after_last as i64 - baseline_after_first as i64;
    for row in &measurements {
        println!("{}", serde_json::to_string(row).unwrap_or_default());
    }
    println!(
        "A5_MEMORY repetitions={} baseline_after_first_mib={} fallback_after_last_mib={} settled_after_last_mib={} delta_mib={} pass={}",
        measurements.len(),
        baseline_after_first,
        fallback_after_last,
        settled_after_last,
        delta,
        delta.abs() <= 150
    );
    if let Some(json) = &options.json
        && !write_json(json, &measurements)
    {
        return 2;
    }
    if delta.abs() <= 150 { 0 } else { 1 }
}

fn run_perf(options: &Options) -> i32 {
    if let Some(path) = &options.worker {
        return run_perf_worker(path);
    }
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("cannot locate demosight-testkit executable for perf worker: {error}");
            return 2;
        }
    };
    let commit = git_commit();
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let date = date_utc();
    let mut rows = Vec::with_capacity(samples.samples.len());
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let started = Instant::now();
        let output = match Command::new(&executable)
            .args(["perf", "--worker"])
            .arg(&path)
            .output()
        {
            Ok(output) => output,
            Err(error) => {
                eprintln!(
                    "cannot start perf worker for {}: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            eprintln!(
                "perf worker failed for {} (exit {:?}): {}",
                sample.identity.file_name,
                output.status.code(),
                stderr.trim()
            );
            return 2;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let Some(line) = stdout
            .lines()
            .rev()
            .find(|line| line.trim_start().starts_with('{'))
        else {
            eprintln!(
                "perf worker produced no JSON result for {}",
                sample.identity.file_name
            );
            return 2;
        };
        let mut worker: WorkerResult = match serde_json::from_str(line) {
            Ok(result) => result,
            Err(error) => {
                eprintln!(
                    "cannot parse perf worker result for {}: {error}",
                    sample.identity.file_name
                );
                return 2;
            }
        };
        if let Some(error) = &worker.error {
            eprintln!("cannot parse sample {}: {error}", sample.identity.file_name);
            return 2;
        }
        if worker.sample != sample.identity.file_name
            || worker.size_bytes != sample.identity.size_bytes
            || worker.sha256 != sample.identity.sha256
        {
            eprintln!(
                "perf worker sample identity mismatch for {}",
                sample.identity.file_name
            );
            return 2;
        }
        if worker.peak_memory_mib == 0 {
            eprintln!(
                "perf worker returned no Windows peak working-set measurement for {}",
                sample.identity.file_name
            );
            return 2;
        }
        if worker.tool_version != TOOL_VERSION {
            eprintln!(
                "perf worker tool version mismatch for {}",
                sample.identity.file_name
            );
            return 2;
        }
        let row = row_from_worker(&worker, date.clone(), commit.clone(), profile.to_string());
        // The parent wall clock includes process startup and is intentionally reported
        // alongside the worker's isolated parse-only number.
        eprintln!(
            "PERF worker_total_wall_ms={} parse_wall_ms={} peak_memory_mib={}",
            started.elapsed().as_millis(),
            row.parse_wall_ms,
            row.peak_memory_mib
        );
        println!("{}", serde_json::to_string(&row).unwrap_or_default());
        rows.push(row);
        worker.error = None;
        let _ = worker;
    }
    let log_path = options
        .log
        .clone()
        .unwrap_or_else(|| PathBuf::from(PERF_LOG_FILE));
    if let Err(error) = append_perf_rows(&log_path, &rows) {
        eprintln!("cannot append perf baseline: {error}");
        return 2;
    }
    match read_perf_log(&log_path) {
        Ok(text) => println!(
            "PERF PASS {} ({} rows in log)",
            log_path.display(),
            text.lines()
                .filter(|line| line.starts_with("| "))
                .count()
                .saturating_sub(2)
        ),
        Err(error) => {
            eprintln!("perf baseline written but readback failed: {error}");
            return 2;
        }
    }
    0
}

fn run_a2_accept(options: &Options) -> i32 {
    use std::time::Instant;
    let samples = match load_samples(options.samples.as_deref()) {
        Ok(samples) => samples,
        Err(code) => return code,
    };
    let seconds = options.seconds.max(1);
    let jumps_per_sample = options.random.max(1);
    let cache = options
        .cache_dir
        .clone()
        .map(demosight_demo::cache::CacheOptions::with_dir)
        .unwrap_or_else(demosight_demo::cache::CacheOptions::disabled);
    let open_options = demosight_demo::OpenOptions::with_cache(cache);
    let mut reports = Vec::new();
    let mut all_jumps = Vec::new();
    let mut failures = Vec::new();
    for sample in &samples.samples {
        let path = samples.dir.join(&sample.identity.file_name);
        let document =
            match demosight_demo::DemoDocument::open_with_options(path, open_options.clone()) {
                Ok(document) => document,
                Err(error) => {
                    failures.push(format!(
                        "cannot open {}: {error}",
                        sample.identity.file_name
                    ));
                    continue;
                }
            };
        let summary = document.summary();
        if summary.last_tick.0 - summary.first_tick.0 < 64 {
            failures.push(format!("{} has too few ticks", sample.identity.file_name));
            continue;
        }
        // Deterministic frame-stepped clock simulation: 144 Hz frames, 1x, no integer
        // truncation in the clock itself. The elapsed time is injected so the check is
        // repeatable and independent of scheduler jitter.
        let mut clock = demosight_playback::PlaybackClock::new(
            summary.first_tick,
            demosight_domain::Tick(summary.first_tick.0 + seconds as i32 * 1000),
            summary.tick_rate,
        );
        clock.play();
        let frames = seconds as usize * 144;
        for _ in 0..frames {
            clock.advance(1.0 / 144.0);
        }
        let expected_tick = summary.first_tick.0 as f64 + seconds as f64 * summary.tick_rate as f64;
        let drift = (clock.fractional_tick() - expected_tick).abs();
        // Jump latency: in-memory TickStore projection (the path that feeds rendering).
        let first = summary.first_tick.0;
        let last = summary.last_tick.0;
        let span = (last - first).max(1);
        let mut jumps = Vec::new();
        for i in 0..jumps_per_sample {
            let target = first + ((i as i64 * 7919 + 13) % i64::from(span)) as i32;
            let started = Instant::now();
            let players = document.tick_store().players_at_fractional(target as f64);
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            jumps.push(serde_json::json!({
                "target_tick": target,
                "elapsed_ms": elapsed_ms,
                "player_count": players.len(),
            }));
            all_jumps.push(elapsed_ms);
            if elapsed_ms > 100.0 {
                failures.push(format!(
                    "{} jump target {target} took {elapsed_ms:.3}ms > 100ms",
                    sample.identity.file_name
                ));
            }
        }
        reports.push(serde_json::json!({
            "sample": sample.identity.file_name,
            "tick_rate": summary.tick_rate,
            "first_tick": summary.first_tick.0,
            "last_tick": summary.last_tick.0,
            "seconds": seconds,
            "frames": frames,
            "clock_tick": clock.fractional_tick(),
            "expected_tick": expected_tick,
            "drift_ticks": drift,
            "jump_measure": "in-memory TickStore::players_at_fractional projection (excludes GPU present)",
            "jumps": jumps,
        }));
        if drift > 1.0 {
            failures.push(format!(
                "{} 1x clock drift {drift:.6} ticks > 1",
                sample.identity.file_name
            ));
        }
    }
    all_jumps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let percentile = |p: f64| -> f64 {
        if all_jumps.is_empty() {
            0.0
        } else {
            all_jumps[((all_jumps.len() - 1) as f64 * p).round() as usize]
        }
    };
    let report = serde_json::json!({
        "tool": "a2-accept",
        "samples": reports,
        "clock_seconds": seconds,
        "jump_count": all_jumps.len(),
        "jump_max_ms": all_jumps.last().copied().unwrap_or(0.0),
        "jump_p95_ms": percentile(0.95),
        "jump_p99_ms": percentile(0.99),
        "failures": failures,
        "ok": failures.is_empty(),
    });
    if let Some(path) = &options.json
        && !write_json(path, &report)
    {
        return 2;
    }
    println!(
        "A2_ACCEPT ok={} samples={} jump_count={} jump_max_ms={:.3} jump_p95_ms={:.3} failures={}",
        failures.is_empty(),
        reports.len(),
        all_jumps.len(),
        all_jumps.last().copied().unwrap_or(0.0),
        percentile(0.95),
        failures.len()
    );
    for failure in &failures {
        eprintln!("FAIL: {failure}");
    }
    if failures.is_empty() { 0 } else { 1 }
}

fn run_perf_worker(path: &Path) -> i32 {
    run_perf_worker_impl(path, false)
}

fn run_perf_worker_impl(path: &Path, a1_mode: bool) -> i32 {
    let _logging = demosight_logging::init_logging();
    tracing::info!(sample = %path.file_name().unwrap_or_default().to_string_lossy(), "perf worker starting");
    let sample = match std::fs::metadata(path) {
        Ok(metadata) => {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "<unnamed>".into());
            match demosight_testkit::samples::sha256_file(path) {
                Ok(sha256) => demosight_testkit::samples::SampleIdentity {
                    file_name: name,
                    size_bytes: metadata.len(),
                    sha256,
                },
                Err(error) => {
                    eprintln!("cannot hash perf worker sample: {error}");
                    return 2;
                }
            }
        }
        Err(error) => {
            eprintln!("cannot read perf worker sample {}: {error}", path.display());
            return 2;
        }
    };
    if a1_mode {
        let dir = std::env::var_os("DEMOSIGHT_A1_PERF_CACHE_DIR")
            .or_else(|| std::env::var_os("OTTO_A1_PERF_CACHE_DIR"));
        let mode = std::env::var("DEMOSIGHT_A1_PERF_MODE")
            .or_else(|_| std::env::var("OTTO_A1_PERF_MODE"))
            .unwrap_or_else(|_| "cold".into());
        let cache_options = match dir {
            Some(dir) => demosight_demo::cache::CacheOptions::with_dir(PathBuf::from(dir)),
            None => {
                eprintln!("a1-perf worker requires internal DEMOSIGHT_A1_PERF_CACHE_DIR");
                return 2;
            }
        };
        let started = Instant::now();
        let result = demosight_demo::DemoDocument::open_with_options(
            path,
            demosight_demo::OpenOptions::with_cache(cache_options),
        );
        let parse_wall_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let date = date_utc();
        let commit = git_commit();
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let row = match result {
            Ok(document) => a1::A1PerfRow {
                date_utc: date,
                git_commit: commit,
                profile: profile.to_string(),
                mode,
                sample: sample.file_name.clone(),
                size_bytes: sample.size_bytes,
                sha256: sample.sha256.clone(),
                run: 0,
                parse_wall_ms,
                cache_status: format!("{:?}", document.cache_status()),
                tick_store_bytes: document.tick_store().memory_bytes(),
                first_tick: document.tick_store().first_tick,
                last_tick: document.tick_store().last_tick,
                tick_rate: document.tick_store().tick_rate,
                actual_minutes: if document.tick_store().tick_rate > 0.0 {
                    f64::from(document.tick_store().last_tick - document.tick_store().first_tick)
                        / f64::from(document.tick_store().tick_rate)
                        / 60.0
                } else {
                    0.0
                },
            },
            Err(error) => {
                eprintln!("a1-perf worker parse failed: {error}");
                return 2;
            }
        };
        return match serde_json::to_string(&row) {
            Ok(line) => {
                println!("{line}");
                0
            }
            Err(error) => {
                eprintln!("cannot serialize a1-perf row: {error}");
                2
            }
        };
    }
    let started = Instant::now();
    let parse = demosight_demo::DemoDocument::open(path);
    let parse_wall_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let result = match parse {
        Ok(document) => {
            let data = DocumentData::from_document(&document);
            tracing::info!(sample = %sample.file_name, parse_wall_ms, "perf worker parsed");
            WorkerResult {
                sample: sample.file_name,
                size_bytes: sample.size_bytes,
                sha256: sample.sha256,
                parse_wall_ms,
                peak_memory_mib: demosight_testkit::perf::current_peak_working_set_mib(),
                event_count: data.events.len(),
                track_samples: data.tracks.iter().map(|track| track.samples.len()).sum(),
                tool_version: TOOL_VERSION,
                error: None,
            }
        }
        Err(error) => {
            tracing::error!(sample = %sample.file_name, error = %error, "perf worker parse failed");
            WorkerResult {
                sample: sample.file_name,
                size_bytes: sample.size_bytes,
                sha256: sample.sha256,
                parse_wall_ms,
                peak_memory_mib: demosight_testkit::perf::current_peak_working_set_mib(),
                event_count: 0,
                track_samples: 0,
                tool_version: TOOL_VERSION,
                error: Some(error.to_string()),
            }
        }
    };
    match serde_json::to_string(&result) {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(error) => {
            eprintln!("cannot serialize perf worker result: {error}");
            2
        }
    }
}

fn run_panic_probe(options: &Options) -> i32 {
    let log_dir = options
        .log_dir
        .clone()
        .unwrap_or_else(demosight_logging::logs_dir);
    let _logging = demosight_logging::init_logging_with_dir(&log_dir);
    let lines = options.lines.max(1);
    for index in 0..lines {
        tracing::warn!(probe_line = index, "panic probe heartbeat");
    }
    tracing::warn!(lines, "panic probe is about to panic intentionally");
    // Give the synchronous rolling writer a chance to hand its flushed file back before the
    // crash hook reads the daily log in the same process.
    std::thread::sleep(std::time::Duration::from_millis(25));
    println!("PANIC_PROBE log_dir={}", log_dir.display());
    panic!("demosight-testkit intentional panic probe: controlled crash report acceptance");
}

fn git_commit() -> String {
    let output = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output();
    match output {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => "unknown".to_string(),
    }
}

#[allow(dead_code)]
fn _manifest_digest_hook(manifest: &GoldenManifest) -> String {
    manifest_json(manifest)
        .map(|bytes| demosight_testkit::samples::sha256_hex(&bytes))
        .unwrap_or_default()
}
