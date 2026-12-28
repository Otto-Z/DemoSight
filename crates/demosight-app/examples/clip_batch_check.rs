//! Headless verification for multi-file kill-segment export (`ClipBatchExportJob`).
//!
//! `cargo run --release -p demosight-app --example clip_batch_check -- <demo> <out_dir>`
//!
//! Isolates app data next to `<out_dir>` so the user's real `%LOCALAPPDATA%\DemoSight` folder is
//! never touched. Checks:
//! 1. Exports all kill segments of the player with the fewest kills into `<out_dir>`.
//! 2. Verifies every file exists, is non-empty, and starts with an MP4 `ftyp` box.
//! 3. Re-runs into the same directory and verifies `-2.mp4` overwrite protection.
//! 4. Runs a mid-batch cancel test (cancels during segment 2) and verifies segment 1 is kept and
//!    segment 2 leaves no partial file.
//! 5. Verifies `filter_multikill_orders` keeps only 2K+ segments renumbered from `01` and exports
//!    the multi-kill subset into `<out_dir>\multikill`.

use demosight_app::clip_export::{
    ClipBatchExportJob, ClipExportError, ClipRequest, ClipSession, ClipSource, moments_of,
};
use demosight_app::review::export::{
    filter_multikill_orders, kill_segment_orders, segment_file_name, unique_output_path,
};
use demosight_clip::VideoQuality;
use demosight_clip::moments::Timing;
use demosight_review::data::{Metric, ReviewMatch};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [demo, out_dir] = args.as_slice() else {
        return Err("usage: clip_batch_check <demo> <out_dir>".into());
    };
    let out_dir = PathBuf::from(out_dir);
    std::fs::create_dir_all(&out_dir)?;
    let data_dir = std::path::absolute(out_dir.join("data"))?;
    demosight_platform::use_app_data_dir(data_dir);

    let session = ClipSession::open(Path::new(demo), true, &mut |_| true)?;
    let document = session.document().ok_or("no demo loaded")?;
    let game = ReviewMatch::build(document);
    let stats = game.stats(None);
    let (player_idx, kill_count) = stats
        .iter()
        .enumerate()
        .filter(|(_, s)| s.value(Metric::Kills) >= 2)
        .min_by_key(|(_, s)| s.value(Metric::Kills))
        .map(|(i, s)| (i, s.value(Metric::Kills)))
        .ok_or("no player with >= 2 kills")?;
    let player_id = &game.players[player_idx].id;
    let moments = moments_of(document);
    let kills = moments.kills_by(player_id);
    let segments = moments.kill_segments(player_id, &kills, Timing::KILL);
    let orders = kill_segment_orders(&game, document, player_idx, &segments);
    println!(
        "selected player index {player_idx} ({kill_count} kills, {} segments)",
        orders.len()
    );
    if orders.len() < 2 {
        return Err("need at least 2 segments to test batch export & cancel".into());
    }

    let make_requests = |dir: &Path, limit: Option<usize>| -> Vec<ClipRequest> {
        orders
            .iter()
            .take(limit.unwrap_or(orders.len()))
            .map(|order| ClipRequest {
                plan: order.plan.clone(),
                size: [1280, 720],
                quality: VideoQuality::Good,
                max_bytes: None,
                overlay: true,
                sound: true,
                output: unique_output_path(dir, &order.file_name),
            })
            .collect()
    };

    let source = || ClipSource::from_player(session.player()).ok_or("map not loaded");

    // 1. Export all segments of this player.
    let run1_dir = out_dir.join("run1");
    let _ = std::fs::remove_dir_all(&run1_dir);
    let reqs1 = make_requests(&run1_dir, None);
    let started = Instant::now();
    let job = ClipBatchExportJob::start(source()?, run1_dir.clone(), reqs1)?;
    let summary1 = loop {
        if let Some(outcome) = job.finished() {
            break outcome?;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    println!(
        "run1 done in {:.1}s: {} files, {:.1}s total, {} bytes",
        started.elapsed().as_secs_f64(),
        summary1.files.len(),
        summary1.total_seconds(),
        summary1.total_bytes()
    );
    for file in &summary1.files {
        verify_mp4(&file.path)?;
        println!(
            "  OK {}  {} bytes  {:.2}s",
            file.path.file_name().unwrap_or_default().to_string_lossy(),
            file.bytes,
            file.seconds
        );
    }

    // 2. Re-export first segment into run1_dir to verify overwrite protection (-2.mp4).
    let reqs2 = make_requests(&run1_dir, Some(1));
    let expected_dup = reqs2[0].output.clone();
    assert!(
        expected_dup.to_string_lossy().ends_with("-2.mp4"),
        "expected -2.mp4, got {}",
        expected_dup.display()
    );
    let job2 = ClipBatchExportJob::start(source()?, run1_dir.clone(), reqs2)?;
    let summary2 = loop {
        if let Some(outcome) = job2.finished() {
            break outcome?;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    verify_mp4(&summary2.files[0].path)?;
    println!(
        "run2 overwrite-safe OK: {}",
        summary2.files[0]
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );

    // 3. Cancel during segment 2: segment 1 must be kept, segment 2 must leave no partial file.
    let cancel_dir = out_dir.join("cancel");
    let _ = std::fs::remove_dir_all(&cancel_dir);
    let reqs3 = make_requests(&cancel_dir, Some(2));
    let seg2_path = reqs3[1].output.clone();
    let job3 = ClipBatchExportJob::start(source()?, cancel_dir.clone(), reqs3)?;
    loop {
        let p = job3.progress();
        if p.current >= 2 {
            job3.cancel();
            break;
        }
        if job3.finished().is_some() {
            return Err("batch finished before segment 2 started".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let outcome3 = loop {
        if let Some(outcome) = job3.finished() {
            break outcome;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    match outcome3 {
        Ok(summary) => {
            assert!(summary.cancelled, "expected cancelled=true");
            assert_eq!(summary.files.len(), 1, "expected exactly 1 kept file");
            verify_mp4(&summary.files[0].path)?;
            assert!(!seg2_path.exists(), "segment 2 left a partial file behind");
            println!(
                "cancel OK: kept {} ({} bytes), segment 2 exists={}",
                summary.files[0]
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                summary.files[0].bytes,
                seg2_path.exists()
            );
        }
        Err(ClipExportError::Cancelled) => {
            return Err("cancelled before segment 1 finished".into());
        }
        Err(other) => return Err(other.into()),
    }

    // 4. Verify `filter_multikill_orders` and export multi-kill subset into <out_dir>\multikill.
    let mut mk_candidate: Option<(usize, usize, Vec<_>)> = None;
    let mut all_checked = 0usize;
    let mut total_1k_dropped = 0usize;
    for idx in 0..game.players.len() {
        let pid = &game.players[idx].id;
        let pkills = moments.kills_by(pid);
        if pkills.is_empty() {
            continue;
        }
        let psegs = moments.kill_segments(pid, &pkills, Timing::KILL);
        let all_orders = kill_segment_orders(&game, document, idx, &psegs);
        let total_orders = all_orders.len();
        let expected_mk = all_orders.iter().filter(|o| o.kill_count >= 2).count();
        let filtered = filter_multikill_orders(all_orders);
        assert_eq!(
            filtered.len(),
            expected_mk,
            "filter_multikill_orders count mismatch for player {idx}"
        );
        for (i, order) in filtered.iter().enumerate() {
            assert!(order.kill_count >= 2, "expected kill_count >= 2");
            assert_eq!(
                order.file_name,
                segment_file_name(i + 1, order.round_number, order.kill_count),
                "expected sequential numbering from 01"
            );
        }
        all_checked += 1;
        total_1k_dropped += total_orders - filtered.len();
        if !filtered.is_empty() {
            let replace = match &mk_candidate {
                None => true,
                Some((_, best_len, _)) => filtered.len() < *best_len,
            };
            if replace {
                let len = filtered.len();
                mk_candidate = Some((idx, len, filtered));
            }
        }
    }
    println!(
        "filter_multikill_orders verified across {all_checked} players ({total_1k_dropped} 1K segments dropped)"
    );
    let (mk_player_idx, mk_count, mk_orders) =
        mk_candidate.ok_or("no player with any 2K+ segment found in demo")?;
    println!("multikill export player index {mk_player_idx} ({mk_count} segments)");
    let mk_dir = out_dir.join("multikill");
    let _ = std::fs::remove_dir_all(&mk_dir);
    let mk_reqs: Vec<ClipRequest> = mk_orders
        .iter()
        .map(|order| ClipRequest {
            plan: order.plan.clone(),
            size: [1280, 720],
            quality: VideoQuality::Good,
            max_bytes: None,
            overlay: true,
            sound: true,
            output: unique_output_path(&mk_dir, &order.file_name),
        })
        .collect();
    let mk_started = Instant::now();
    let mk_job = ClipBatchExportJob::start(source()?, mk_dir.clone(), mk_reqs)?;
    let mk_summary = loop {
        if let Some(outcome) = mk_job.finished() {
            break outcome?;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    assert_eq!(mk_summary.files.len(), mk_count);
    println!(
        "multikill done in {:.1}s: {} files, {:.1}s total, {} bytes",
        mk_started.elapsed().as_secs_f64(),
        mk_summary.files.len(),
        mk_summary.total_seconds(),
        mk_summary.total_bytes()
    );
    for file in &mk_summary.files {
        verify_mp4(&file.path)?;
        println!(
            "  OK {}  {} bytes  {:.2}s",
            file.path.file_name().unwrap_or_default().to_string_lossy(),
            file.bytes,
            file.seconds
        );
    }
    Ok(())
}

fn verify_mp4(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 12 {
        return Err(format!("file too small: {}", path.display()).into());
    }
    if &bytes[4..8] != b"ftyp" {
        return Err(format!("missing ftyp box in {}", path.display()).into());
    }
    Ok(())
}
