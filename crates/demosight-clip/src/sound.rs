//! Mixes the demo's sound cues for the moments a clip shows.

use crate::plan::{ClipCamera, ClipPlan};
use demosight_audio::mixer::{GroupVolumes, Limiter, stereo_gain};
use demosight_audio::spatial::ListenerPose;
use demosight_audio::timeline::{AudioCue, AudioTimeline, keep_cue};
use demosight_domain::{PlayerId, SoundGroup};
use std::collections::BTreeSet;

/// How often the listener's position is looked up. Between two lookups the volume of every
/// sound moves in a straight line.
const BLOCKS_PER_SECOND: u32 = 100;
/// Sounds still ringing where the picture jumps are faded instead of cut off with a click.
const CUT_FADE_SECONDS: f64 = 0.008;

#[derive(Debug, Clone)]
pub struct SoundSettings {
    pub master_volume: f32,
    pub group_volumes: GroupVolumes,
    pub muted_players: BTreeSet<String>,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            group_volumes: GroupVolumes::default(),
            muted_players: BTreeSet::new(),
        }
    }
}

/// Mix everything heard during `plan` into interleaved stereo samples, exactly as long as the
/// video. `listener` gives the ears for a segment at a tick.
pub fn mix(
    plan: &ClipPlan,
    timeline: &AudioTimeline,
    settings: &SoundSettings,
    sample_rate: u32,
    mut listener: impl FnMut(usize, f64) -> ListenerPose,
) -> Vec<f32> {
    let rate = f64::from(sample_rate.max(BLOCKS_PER_SECOND));
    let sample_at = |frame: usize| (frame as f64 / f64::from(plan.fps()) * rate).round() as usize;
    let mut mixed = vec![0.0f32; sample_at(plan.frame_count()) * 2];
    let block = (rate as usize / BLOCKS_PER_SECOND as usize).max(1);
    for (index, segment) in plan.segments().iter().enumerate() {
        let frames = plan.segment_frames(index);
        let (first, end) = (sample_at(frames.start), sample_at(frames.end));
        let out = &mut mixed[first * 2..end * 2];
        let samples = out.len() / 2;
        let poses: Vec<ListenerPose> = (0..=samples.div_ceil(block))
            .map(|step| {
                let seconds = (step * block) as f64 / rate;
                listener(index, plan.tick_in_segment(index, seconds))
            })
            .collect();
        let ears = Ears {
            poses,
            player: (segment.camera == ClipCamera::FirstPerson).then_some(&segment.player),
        };
        // Speech comes in pieces. At another speed they would overlap or leave holes.
        let is_normal_speed = (segment.speed - 1.0).abs() < 1e-3;
        for cue in &timeline.cues {
            if f64::from(cue.tick) >= segment.end_tick
                || !keep_cue(cue.priority, segment.speed as f32)
                || cue.group == SoundGroup::Voice && !is_normal_speed
                || cue
                    .actor
                    .as_ref()
                    .is_some_and(|actor| settings.muted_players.contains(&actor.display_key()))
            {
                continue;
            }
            // Negative when the sound began before the segment and is still heard in it.
            let start =
                (f64::from(cue.tick) - segment.start_tick) / plan.tick_rate() / segment.speed
                    * rate;
            let volume = settings.master_volume.clamp(0.0, 1.0)
                * settings.group_volumes.get(cue.group)
                * cue.base_gain.clamp(0.0, 4.0);
            add_cue(out, cue, start.round() as i64, volume, &ears, block, rate);
        }
        fade_ends(out, (CUT_FADE_SECONDS * rate) as usize);
    }
    let mut limiter = Limiter::default();
    let mix_rate = rate.max(1.0) as u32;
    for [left, right] in mixed.as_chunks_mut::<2>().0 {
        (*left, *right) = limiter.apply(*left, *right, mix_rate);
    }
    mixed
}

/// Where a sound is heard from, at the start of every block.
struct Ears<'a> {
    poses: Vec<ListenerPose>,
    /// The player whose head they are on.
    player: Option<&'a PlayerId>,
}

/// Add `cue` to `out`, beginning at sample `start` of it.
fn add_cue(
    out: &mut [f32],
    cue: &AudioCue,
    start: i64,
    volume: f32,
    ears: &Ears<'_>,
    block: usize,
    rate: f64,
) {
    let source = &cue.clip.samples;
    let step = f64::from(cue.clip.sample_rate.max(1)) / rate;
    let length = (source.len() as f64 / step).ceil() as i64;
    let samples = (out.len() / 2) as i64;
    let first = start.max(0);
    let last = (start + length).min(samples);
    if first >= last || volume <= 0.0 {
        return;
    }
    let (first, last) = (first as usize, last as usize);
    let mut from = first;
    while from < last {
        let index = from / block;
        let to = ((index + 1) * block).min(last);
        let near = stereo_gain(cue, &ears.poses[index], ears.player);
        let far = stereo_gain(cue, &ears.poses[index + 1], ears.player);
        for at in from..to {
            let blend = (at - index * block) as f32 / block as f32;
            let position = (at as i64 - start) as f64 * step;
            let whole = position as usize;
            let Some(&a) = source.get(whole) else {
                break;
            };
            let b = source.get(whole + 1).copied().unwrap_or(a);
            let value = (a + (b - a) * (position - whole as f64) as f32) * volume;
            out[at * 2] += value * (near.left + (far.left - near.left) * blend);
            out[at * 2 + 1] += value * (near.right + (far.right - near.right) * blend);
        }
        from = to;
    }
}

fn fade_ends(out: &mut [f32], fade: usize) {
    let samples = out.len() / 2;
    for step in 0..fade.min(samples / 2) {
        let gain = step as f32 / fade as f32;
        for side in 0..2 {
            out[step * 2 + side] *= gain;
            out[(samples - 1 - step) * 2 + side] *= gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{ClipCamera, ClipSegment};
    use demosight_audio::timeline::{Clip, CuePriority};
    use demosight_domain::{PlayerId, SoundGroup, ViewAngles, WorldPoint};
    use std::sync::Arc;

    const RATE: u32 = 48_000;

    fn cue(tick: i32, position: Option<WorldPoint>, value: f32, seconds: f64) -> AudioCue {
        AudioCue {
            tick,
            group: SoundGroup::Gunshots,
            priority: CuePriority::Critical,
            actor: Some(PlayerId::canonical(Some(9), None)),
            position,
            clip: Arc::new(Clip::new(
                vec![value; (seconds * 24_000.0) as usize],
                24_000,
            )),
            base_gain: 1.0,
            variant: 0,
        }
    }

    fn plan(segments: &[(f64, f64, f64)]) -> ClipPlan {
        let segments = segments
            .iter()
            .map(|(start, end, speed)| ClipSegment {
                player: PlayerId::canonical(Some(1), None),
                camera: ClipCamera::FirstPerson,
                start_tick: *start,
                end_tick: *end,
                speed: *speed,
            })
            .collect();
        ClipPlan::new(segments, 64.0, 60).expect("plan")
    }

    fn settings() -> SoundSettings {
        SoundSettings {
            group_volumes: GroupVolumes {
                gunshots: 1.0,
                ..GroupVolumes::default()
            },
            ..SoundSettings::default()
        }
    }

    fn still(_: usize, _: f64) -> ListenerPose {
        ListenerPose {
            position: WorldPoint::ZERO,
            view: ViewAngles::new(0.0, 0.0),
        }
    }

    fn heard(mixed: &[f32]) -> Option<(usize, usize)> {
        let loud = |frame: &[f32; 2]| frame[0].abs() + frame[1].abs() > 0.01;
        let frames: Vec<bool> = mixed.as_chunks::<2>().0.iter().map(loud).collect();
        let first = frames.iter().position(|on| *on)?;
        Some((first, frames.iter().rposition(|on| *on)? + 1))
    }

    #[test]
    fn a_sound_is_heard_when_its_tick_is_shown() {
        let timeline = AudioTimeline::new(vec![cue(96, None, 0.5, 0.1)], Vec::new());
        let normal = mix(
            &plan(&[(64.0, 192.0, 1.0)]),
            &timeline,
            &settings(),
            RATE,
            still,
        );
        assert_eq!(normal.len(), 2 * 2 * RATE as usize);
        assert_eq!(heard(&normal), Some((24_000, 28_800)));
        // At half speed it comes twice as late, and is not stretched.
        let slow = mix(
            &plan(&[(64.0, 192.0, 0.5)]),
            &timeline,
            &settings(),
            RATE,
            still,
        );
        assert_eq!(heard(&slow), Some((48_000, 52_800)));
    }

    #[test]
    fn a_sound_already_ringing_at_a_cut_continues_there() {
        let timeline = AudioTimeline::new(vec![cue(64, None, 0.5, 1.0)], Vec::new());
        let mixed = mix(
            &plan(&[(0.0, 32.0, 1.0), (96.0, 160.0, 1.0)]),
            &timeline,
            &settings(),
            RATE,
            still,
        );
        let (first, last) = heard(&mixed).expect("second segment has the tail");
        assert!((24_000..24_050).contains(&first), "{first}");
        assert!((47_950..=48_000).contains(&last), "{last}");
    }

    #[test]
    fn speech_is_left_out_of_slow_motion() {
        let mut speech = cue(64, None, 0.5, 0.5);
        speech.group = SoundGroup::Voice;
        let timeline = AudioTimeline::new(vec![speech], Vec::new());
        let heard_at = |speed| {
            let plan = plan(&[(64.0, 192.0, speed)]);
            heard(&mix(&plan, &timeline, &settings(), RATE, still))
        };
        assert!(heard_at(1.0).is_some());
        assert!(heard_at(0.5).is_none());
    }

    #[test]
    fn sounds_move_with_the_listener() {
        let ahead = Some(WorldPoint::new(500.0, 0.0, 0.0));
        let timeline = AudioTimeline::new(vec![cue(0, ahead, 0.5, 1.0)], Vec::new());
        let mixed = mix(
            &plan(&[(0.0, 64.0, 1.0)]),
            &timeline,
            &settings(),
            RATE,
            |_, tick| ListenerPose {
                position: WorldPoint::ZERO,
                // Turning left moves the sound to the right ear.
                view: ViewAngles::new(0.0, if tick < 32.0 { 0.0 } else { 90.0 }),
            },
        );
        let at = |sample: usize| (mixed[sample * 2], mixed[sample * 2 + 1]);
        let (left, right) = at(12_000);
        assert!((left - right).abs() < 1e-4 && left > 0.1);
        let (left, right) = at(36_000);
        assert!(right > 0.1 && left < 0.01, "{left} {right}");
    }

    #[test]
    fn muted_players_are_left_out_and_loud_scenes_do_not_overflow() {
        let timeline = AudioTimeline::new(vec![cue(0, None, 0.9, 1.0); 12], Vec::new());
        let mixed = mix(
            &plan(&[(0.0, 64.0, 1.0)]),
            &timeline,
            &settings(),
            RATE,
            still,
        );
        assert!(mixed.iter().all(|sample| sample.abs() <= 1.0));
        assert!(heard(&mixed).is_some());
        let mut muted = settings();
        muted
            .muted_players
            .insert(PlayerId::canonical(Some(9), None).display_key());
        let mixed = mix(&plan(&[(0.0, 64.0, 1.0)]), &timeline, &muted, RATE, still);
        assert_eq!(heard(&mixed), None);
    }
}
