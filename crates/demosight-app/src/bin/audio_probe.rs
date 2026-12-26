//! Local read-only audio probe for D1 evidence. Writes only stdout or the requested evidence path.

use demosight_assets::Cs2Install;
use demosight_assets::sound::SoundBank;
use demosight_assets::voice::extract_voice_clips;
use demosight_audio::mixer::{GroupVolumes, MixCapture};
use demosight_audio::spatial::ListenerPose;
use demosight_audio::timeline::{AudioCue, AudioDirector, AudioTimeline, Clip, CuePriority};
use demosight_demo::DemoDocument;
use demosight_domain::{SoundGroup, ViewAngles, WorldPoint};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut samples = std::env::var_os("DEMOSIGHT_SAMPLES")
        .or_else(|| std::env::var_os("OTTO_SAMPLES"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
            let preferred = home.join("DemoSightSamples");
            if preferred.is_dir() {
                preferred
            } else {
                home.join("OttoSamples")
            }
        });
    let mut footstep_stats = false;
    let mut json_out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--samples" if i + 1 < args.len() => {
                samples = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--footstep-stats" | "--stats" => {
                footstep_stats = true;
                i += 1;
            }
            "--json" if i + 1 < args.len() => {
                json_out = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            _ => i += 1,
        }
    }
    let mut report = String::new();
    report.push_str("# D1 audio probe\n");
    let install = Cs2Install::discover(None).ok();
    let cache = demosight_platform::cache_dir().join("audio");
    let (bank, _bank_report) = SoundBank::load(install.as_ref(), &cache);
    let stats = bank.stats();
    report.push_str(&format!(
        "SOUND_BANK total_keys={} available_keys={} total_clips={} cache_hits={} decoded={} missing={} failed={}\n",
        stats.total_keys, stats.available_keys, stats.total_clips, stats.cache_hits, stats.decoded, stats.missing, stats.failed
    ));
    for failure in bank.failures().iter().take(20) {
        report.push_str(&format!("SOUND_FAILURE {failure}\n"));
    }
    let mut demos: Vec<PathBuf> = std::fs::read_dir(&samples)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem")))
        .collect();
    demos.sort();
    report.push_str(&format!(
        "SAMPLES dir={} count={}\n",
        samples.display(),
        demos.len()
    ));
    let mut total_shots = 0usize;
    let mut total_shot_cues = 0usize;
    let mut max_tick_diff = 0i32;
    let mut total_footsteps = 0usize;
    let mut total_voice_packets = 0usize;
    let mut total_voice_decoded = 0usize;
    let mut total_voice_clips = 0usize;
    let mut total_voice_samples = 0usize;
    let mut total_voice_opus_decoded = 0usize;
    let mut total_voice_steam_decoded = 0usize;
    let mut total_voice_tick_fallback = 0usize;
    let mut total_voice_scheduled = 0usize;
    let mut max_voice_schedule_ticks = 0.0f64;
    let mut max_voice_onset_ticks = 0.0f64;
    let mut onset_max_ticks = 0.0f64;
    let listener = ListenerPose {
        position: WorldPoint::ZERO,
        view: ViewAngles::new(0.0, 0.0),
    };
    for path in &demos {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let doc = match DemoDocument::open(path) {
            Ok(d) => d,
            Err(e) => {
                report.push_str(&format!("DEMO {name} OPEN_FAILED {e}\n"));
                continue;
            }
        };
        let tick_rate = doc.summary().tick_rate;
        let (timeline, scene) =
            demosight_app::audio_scene::build_audio_timeline(&doc, &bank, tick_rate);
        let shots = doc.shots();
        let shot_cues: Vec<&AudioCue> = timeline
            .cues
            .iter()
            .filter(|c| c.group == SoundGroup::Gunshots)
            .collect();
        let mut local_diff = 0i32;
        for (idx, shot) in shots.iter().enumerate() {
            if let Some(cue) = shot_cues.get(idx) {
                local_diff = local_diff.max((cue.tick - shot.tick.get()).abs());
            }
        }
        max_tick_diff = max_tick_diff.max(local_diff);
        total_shots += shots.len();
        total_shot_cues += shot_cues.len();
        total_footsteps += scene.footsteps;
        let voice = extract_voice_clips(path);
        total_voice_packets += voice.voice_packets;
        total_voice_decoded += voice.decoded_packets;
        total_voice_clips += voice.clips.len();
        total_voice_samples += voice.voice_samples;
        total_voice_opus_decoded += voice.opus_decoded_packets;
        total_voice_steam_decoded += voice.steam_decoded_packets;
        total_voice_tick_fallback += voice.tick_fallback_packets;
        let (voice_scheduled, voice_schedule_ticks) = measure_voice_sync(&voice, tick_rate);
        total_voice_scheduled += voice_scheduled;
        max_voice_schedule_ticks = max_voice_schedule_ticks.max(voice_schedule_ticks);
        let voice_onset_ticks = measure_voice_onset(&voice, tick_rate);
        max_voice_onset_ticks = max_voice_onset_ticks.max(voice_onset_ticks);
        report.push_str(&format!(
            "DEMO {name} shots={} shot_cues={} max_tick_diff={} footsteps={} reloads={} bombs={} bomb_ticks={} grenades={} smokes={} fires={} ui={} missing_mappings={} voice_init={} voice_packets={} voice_decoded={} voice_failed={}\n",
            shots.len(), shot_cues.len(), local_diff, scene.footsteps, scene.reloads, scene.bomb_events, scene.bomb_ticks,
            scene.grenades, scene.smokes, scene.fires, scene.ui, scene.missing_mappings,
            voice.voice_init_seen, voice.voice_packets, voice.decoded_packets, voice.failed_packets
        ));
        if voice.voice_packets > 0 {
            report.push_str(&format!(
                "  VOICE_DIAG unsupported_format={} no_audio={} no_voice_data={} crc_failed={} decode_failed={} decoded={} clips={} samples={} opus_decoded={} steam_decoded={} tick_fallback={} tick_range={:?}..{:?} first_diag={}\n",
                voice.unsupported_format_packets,
                voice.no_audio_packets,
                voice.no_voice_data_packets,
                voice.crc_failed_packets,
                voice.decode_failed_packets,
                voice.decoded_packets,
                voice.clips.len(),
                voice.voice_samples,
                voice.opus_decoded_packets,
                voice.steam_decoded_packets,
                voice.tick_fallback_packets,
                voice.voice_tick_min,
                voice.voice_tick_max,
                voice.diagnostics.first().map(String::as_str).unwrap_or("-")
            ));
            report.push_str(&format!(
                "  VOICE_SYNC scheduled={} max_schedule_ticks={:.3} max_onset_ticks={:.3}\n",
                voice_scheduled, voice_schedule_ticks, voice_onset_ticks
            ));
        }
        if footstep_stats {
            let mut silent = 0usize;
            let mut running = 0usize;
            let mut walking = 0usize;
            let mut crouched = 0usize;
            let store = doc.tick_store();
            for col in &store.players {
                for row in 0..store.tick_count() {
                    if !col.alive[row] || !col.pos_valid[row] {
                        continue;
                    }
                    let speed = (col.vel[row][0] * col.vel[row][0]
                        + col.vel[row][1] * col.vel[row][1])
                        .sqrt();
                    let f = col.flags[row];
                    if f & (1 << 0) != 0 {
                        crouched += 1;
                    } else if f & (1 << 1) != 0 {
                        walking += 1;
                    } else if f & (1 << 2) != 0
                        || speed < demosight_app::audio_scene::FOOTSTEP_SPEED_THRESHOLD
                    {
                        silent += 1;
                    } else {
                        running += 1;
                    }
                }
            }
            report.push_str(&format!("  FOOTSTEP_STATS running={running} walking={walking} crouched={crouched} silent_or_air={silent} threshold={}\n", demosight_app::audio_scene::FOOTSTEP_SPEED_THRESHOLD));
        }
        // Offline onset check for first shot cue (if any).
        if let Some(first) = shot_cues.first() {
            let mut cap = MixCapture::new(48_000);
            cap.render_cues(
                std::slice::from_ref(*first),
                &listener,
                GroupVolumes::default(),
                1.0,
                &BTreeSet::new(),
            );
            if let Some(frame) = cap.first_nonzero_frame() {
                let seconds = frame as f64 / 48_000.0;
                let onset_ticks = seconds * tick_rate.max(1.0) as f64;
                onset_max_ticks = onset_max_ticks.max(onset_ticks);
                report.push_str(&format!(
                    "  ONSET first_shot_cue_tick={} first_nonzero_frame={} onset_ticks={:.3}\n",
                    first.tick, frame, onset_ticks
                ));
            }
        }
        // Stereo pan check using the first footstep cue if available.
        if let Some(first_step) = timeline
            .cues
            .iter()
            .find(|c| c.group == SoundGroup::Footsteps)
        {
            let left = AudioCue {
                position: Some(WorldPoint::new(0.0, 100.0, 0.0)),
                actor: Some(demosight_domain::PlayerId::canonical(Some(1), None)),
                ..first_step.clone()
            };
            let right = AudioCue {
                position: Some(WorldPoint::new(0.0, -100.0, 0.0)),
                ..first_step.clone()
            };
            let mut cap_l = MixCapture::new(48_000);
            cap_l.render_cues(
                std::slice::from_ref(&left),
                &listener,
                GroupVolumes::default(),
                1.0,
                &BTreeSet::new(),
            );
            let mut cap_r = MixCapture::new(48_000);
            cap_r.render_cues(
                std::slice::from_ref(&right),
                &listener,
                GroupVolumes::default(),
                1.0,
                &BTreeSet::new(),
            );
            let (ll, lr) = cap_l.rms_lr();
            let (rl, rr) = cap_r.rms_lr();
            report.push_str(&format!(
                "  STEREO_PAN left_source_lr=({ll:.6},{lr:.6}) right_source_lr=({rl:.6},{rr:.6})\n"
            ));
        }
    }
    report.push_str(&format!(
        "SUMMARY shots={} shot_cues={} max_tick_diff={} footsteps={} voice_packets={} voice_decoded={} voice_clips={} voice_samples={} voice_opus_decoded={} voice_steam_decoded={} voice_tick_fallback={} voice_scheduled={} voice_max_schedule_ticks={:.3} voice_max_onset_ticks={:.3} onset_max_ticks={:.3}\n",
        total_shots,
        total_shot_cues,
        max_tick_diff,
        total_footsteps,
        total_voice_packets,
        total_voice_decoded,
        total_voice_clips,
        total_voice_samples,
        total_voice_opus_decoded,
        total_voice_steam_decoded,
        total_voice_tick_fallback,
        total_voice_scheduled,
        max_voice_schedule_ticks,
        max_voice_onset_ticks,
        onset_max_ticks
    ));
    if let Some(path) = json_out {
        let json = format!(
            "{{\n  \"shots\": {},\n  \"shot_cues\": {},\n  \"max_tick_diff\": {},\n  \"footsteps\": {},\n  \"voice_packets\": {},\n  \"voice_decoded\": {},\n  \"voice_clips\": {},\n  \"voice_samples\": {},\n  \"voice_opus_decoded\": {},\n  \"voice_steam_decoded\": {},\n  \"voice_tick_fallback\": {},\n  \"voice_scheduled\": {},\n  \"voice_max_schedule_ticks\": {:.3},\n  \"voice_max_onset_ticks\": {:.3},\n  \"onset_max_ticks\": {:.3}\n}}\n",
            total_shots,
            total_shot_cues,
            max_tick_diff,
            total_footsteps,
            total_voice_packets,
            total_voice_decoded,
            total_voice_clips,
            total_voice_samples,
            total_voice_opus_decoded,
            total_voice_steam_decoded,
            total_voice_tick_fallback,
            total_voice_scheduled,
            max_voice_schedule_ticks,
            max_voice_onset_ticks,
            onset_max_ticks
        );
        let _ = std::fs::write(path, json);
    }
    print!("{report}");
}

fn measure_voice_sync(
    voice: &demosight_assets::voice::VoiceExtraction,
    tick_rate: f32,
) -> (usize, f64) {
    if voice.clips.is_empty() {
        return (0, 0.0);
    }
    let cues: Vec<AudioCue> = voice
        .clips
        .iter()
        .map(|voice_clip| AudioCue {
            tick: voice_clip.tick,
            group: SoundGroup::Voice,
            priority: CuePriority::Normal,
            actor: Some(voice_clip.player.clone()),
            position: None,
            clip: Arc::new(Clip::new(
                voice_clip.samples.clone(),
                voice_clip.sample_rate,
            )),
            base_gain: 1.0,
            variant: 0,
        })
        .collect();
    let max_tick = voice.voice_tick_max.unwrap_or(0) as f64;
    let timeline = Arc::new(AudioTimeline::new(cues, Vec::new()));
    let mut director = AudioDirector::new(timeline);
    let step = tick_rate.max(1.0) as f64 / 144.0;
    let mut t = -1.0f64;
    director.advance(t, 1.0);
    let mut scheduled = 0usize;
    let mut max_diff = 0.0f64;
    while t < max_tick + 2.0 {
        t += step;
        for cue in director.advance(t, 1.0) {
            scheduled += 1;
            max_diff = max_diff.max((t - cue.tick as f64).abs());
        }
    }
    (scheduled, max_diff)
}

fn measure_voice_onset(voice: &demosight_assets::voice::VoiceExtraction, tick_rate: f32) -> f64 {
    let Some(first) = voice
        .clips
        .iter()
        .find(|clip| clip.samples.iter().any(|s| s.abs() > 1e-7))
    else {
        return 0.0;
    };
    let cue = AudioCue {
        tick: first.tick,
        group: SoundGroup::Voice,
        priority: CuePriority::Normal,
        actor: Some(first.player.clone()),
        position: None,
        clip: Arc::new(Clip::new(first.samples.clone(), first.sample_rate)),
        base_gain: 1.0,
        variant: 0,
    };
    let listener = ListenerPose {
        position: WorldPoint::ZERO,
        view: ViewAngles::new(0.0, 0.0),
    };
    let mut cap = MixCapture::new(48_000);
    cap.render_cues(
        std::slice::from_ref(&cue),
        &listener,
        GroupVolumes::default(),
        1.0,
        &BTreeSet::new(),
    );
    let Some(frame) = cap.first_nonzero_frame() else {
        return 0.0;
    };
    let seconds = frame as f64 / 48_000.0;
    seconds * tick_rate.max(1.0) as f64
}
