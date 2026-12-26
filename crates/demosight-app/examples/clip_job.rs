//! Exports in the background the way the interface does, then cancels a second export.
//!
//! `cargo run --release -p demosight-app --example clip_job -- <demo> <player> <round> <out.mp4>`

use demosight_app::clip_export::{
    ClipExportError, ClipExportJob, ClipRequest, ClipSession, ClipSource, moments_of,
};
use demosight_clip::moments::Timing;
use demosight_clip::{ClipPlan, VideoQuality};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [demo, name, round, output] = arguments.as_slice() else {
        return Err("clip_job <demo> <player> <round> <out.mp4>".into());
    };
    let round: i32 = round.parse()?;
    // Settings and caches go next to the video, never into the user's folder.
    let beside = Path::new(output).parent().unwrap_or(Path::new("."));
    demosight_platform::use_app_data_dir(std::path::absolute(beside.join("data"))?);
    // Stands in for the player on screen.
    let session = ClipSession::open(Path::new(demo), true, &mut |_| true)?;
    let document = session.document().ok_or("no demo")?;
    let player = document
        .players()
        .iter()
        .find(|player| &player.name == name)
        .ok_or("no such player")?
        .id
        .clone();

    let game = moments_of(document);
    let mut kills = game.kills_by(&player);
    kills.retain(|kill| {
        let mut rounds = document.rounds().iter();
        rounds.any(|r| r.number == round && r.contains(kill.tick))
    });
    let segments = game.kill_segments(&player, &kills, Timing::KILL);
    let request = ClipRequest {
        plan: ClipPlan::new(segments, game.tick_rate, 60)?,
        size: [1280, 720],
        quality: VideoQuality::Good,
        max_bytes: None,
        overlay: true,
        sound: true,
        output: PathBuf::from(output),
    };

    let source = || ClipSource::from_player(session.player()).ok_or("map not loaded");
    let started = Instant::now();
    let job = ClipExportJob::start(source()?, request.clone())?;
    let mut last = None;
    let summary = loop {
        if last != Some(job.progress()) {
            last = Some(job.progress());
            if let Some(progress) = last {
                println!("{:>6.2} s  {progress:?}", started.elapsed().as_secs_f64());
            }
        }
        if let Some(outcome) = job.finished() {
            break outcome?;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    println!("{summary:?}");

    let never = PathBuf::from(output).with_extension("cancelled.mp4");
    let request = ClipRequest {
        output: never.clone(),
        ..request
    };
    let job = ClipExportJob::start(source()?, request)?;
    std::thread::sleep(Duration::from_secs(4));
    job.cancel();
    let asked = Instant::now();
    let outcome = loop {
        if let Some(outcome) = job.finished() {
            break outcome;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let is_cancelled = matches!(outcome, Err(ClipExportError::Cancelled));
    println!(
        "cancelled: {is_cancelled}, after {:.2} s, file left: {}",
        asked.elapsed().as_secs_f64(),
        never.exists()
    );
    Ok(())
}
