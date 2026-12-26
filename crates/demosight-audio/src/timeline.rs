//! Pure cue timeline and fractional-tick director.

use demosight_domain::{PlayerId, SoundGroup, WorldPoint};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuePriority {
    Critical,
    Normal,
}

/// Gain by distance: `[distance in Hammer units, gain]`, nearest first.
pub type Falloff = Arc<[[f32; 2]]>;

#[derive(Debug, Clone)]
pub struct Clip {
    pub samples: Arc<[f32]>,
    pub sample_rate: u32,
    /// The sound's own falloff; `None` uses the default range of its group.
    pub falloff: Option<Falloff>,
}

impl Clip {
    pub fn new(samples: impl Into<Arc<[f32]>>, sample_rate: u32) -> Self {
        Self {
            samples: samples.into(),
            sample_rate: sample_rate.max(1),
            falloff: None,
        }
    }

    pub fn with_falloff(mut self, falloff: Option<Falloff>) -> Self {
        self.falloff = falloff;
        self
    }

    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.sample_rate.max(1))
    }
}

#[derive(Debug, Clone)]
pub struct AudioCue {
    pub tick: i32,
    pub group: SoundGroup,
    pub priority: CuePriority,
    pub actor: Option<PlayerId>,
    pub position: Option<WorldPoint>,
    pub clip: Arc<Clip>,
    pub base_gain: f32,
    pub variant: u32,
}

#[derive(Debug, Clone, Default)]
pub struct AudioTimeline {
    pub cues: Vec<AudioCue>,
    pub diagnostics: Vec<String>,
}

impl AudioTimeline {
    pub fn new(mut cues: Vec<AudioCue>, diagnostics: Vec<String>) -> Self {
        cues.sort_by_key(|c| c.tick);
        Self { cues, diagnostics }
    }
}

/// Speed filter: outside [0.5, 2.0] only critical cues remain. Invalid speed falls back to 1.0.
pub fn keep_cue(priority: CuePriority, speed: f32) -> bool {
    let speed = if speed.is_finite() && speed > 0.0 {
        speed
    } else {
        1.0
    };
    if !(0.5..=2.0).contains(&speed) {
        priority == CuePriority::Critical
    } else {
        true
    }
}

/// Longest step, in ticks at 1x, that still counts as playback: half a second at 64 ticks/s.
/// Anything longer is the viewer jumping, even over a few seconds, and must not play every sound
/// that was skipped at once.
const MAX_PLAYBACK_STEP_TICKS: f64 = 32.0;

/// Whether moving from `old` to `new` is a jump rather than playback at `speed`.
pub fn is_jump(old: f64, new: f64, speed: f32) -> bool {
    let speed = if speed.is_finite() {
        f64::from(speed).max(1.0)
    } else {
        1.0
    };
    new < old || new - old > MAX_PLAYBACK_STEP_TICKS * speed
}

/// Fractional-tick cursor with reset/no-burst semantics.
#[derive(Debug, Clone)]
pub struct AudioDirector {
    timeline: Arc<AudioTimeline>,
    cursor: Option<f64>,
    last_index: usize,
}

impl AudioDirector {
    pub fn new(timeline: Arc<AudioTimeline>) -> Self {
        Self {
            timeline,
            cursor: None,
            last_index: 0,
        }
    }

    pub fn reset(&mut self) {
        self.cursor = None;
        self.last_index = 0;
    }

    pub fn cursor(&self) -> Option<f64> {
        self.cursor
    }

    pub fn timeline(&self) -> &AudioTimeline {
        &self.timeline
    }

    /// Cues of `group` that started before `tick` and are still sounding, with the seconds already
    /// elapsed. Used after a jump into the middle of a long sound.
    pub fn sounding_at(
        &self,
        tick: f64,
        tick_rate: f64,
        group: SoundGroup,
        longest_seconds: f64,
    ) -> Vec<(AudioCue, f64)> {
        if !tick.is_finite() || !tick_rate.is_finite() || tick_rate <= 0.0 {
            return Vec::new();
        }
        let cues = &self.timeline.cues;
        let earliest = tick - longest_seconds * tick_rate;
        let from = cues.partition_point(|c| f64::from(c.tick) < earliest);
        let to = cues.partition_point(|c| f64::from(c.tick) <= tick);
        cues[from.min(to)..to]
            .iter()
            .filter(|cue| cue.group == group)
            .filter_map(|cue| {
                let elapsed = (tick - f64::from(cue.tick)) / tick_rate;
                (elapsed < cue.clip.seconds()).then(|| (cue.clone(), elapsed))
            })
            .collect()
    }

    /// Return cues crossed in (old_tick, new_tick] in timeline order. Backward/large jumps
    /// reposition without emitting a burst. Paused same-tick calls emit nothing.
    pub fn advance(&mut self, new_tick: f64, speed: f32) -> Vec<AudioCue> {
        if !new_tick.is_finite() {
            return Vec::new();
        }
        let Some(old) = self.cursor else {
            self.cursor = Some(new_tick);
            self.last_index = self
                .timeline
                .cues
                .partition_point(|c| (c.tick as f64) <= new_tick);
            return Vec::new();
        };
        if is_jump(old, new_tick, speed) {
            self.cursor = Some(new_tick);
            self.last_index = self
                .timeline
                .cues
                .partition_point(|c| (c.tick as f64) <= new_tick);
            return Vec::new();
        }
        if (new_tick - old).abs() <= f64::EPSILON {
            return Vec::new();
        }
        let mut out = Vec::new();
        while self.last_index < self.timeline.cues.len() {
            let cue = &self.timeline.cues[self.last_index];
            let tick = cue.tick as f64;
            if tick > new_tick {
                break;
            }
            if tick > old && keep_cue(cue.priority, speed) {
                out.push(cue.clone());
            }
            self.last_index += 1;
        }
        self.cursor = Some(new_tick);
        out
    }
}

/// Build a timeline with stable ordering and duplicate diagnostics.
pub fn build_timeline(mut cues: Vec<AudioCue>, diagnostics: Vec<String>) -> AudioTimeline {
    cues.sort_by_key(|c| c.tick);
    AudioTimeline { cues, diagnostics }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::SoundGroup;

    fn clip() -> Arc<Clip> {
        Arc::new(Clip::new([0.0f32, 0.5, -0.5, 0.25], 24_000))
    }

    fn cue(tick: i32, priority: CuePriority) -> AudioCue {
        AudioCue {
            tick,
            group: SoundGroup::Gunshots,
            priority,
            actor: None,
            position: None,
            clip: clip(),
            base_gain: 1.0,
            variant: 0,
        }
    }

    #[test]
    fn speed_filter_boundaries_are_exact() {
        for (speed, critical, normal) in [
            (0.1, true, false),
            (0.25, true, false),
            (0.5, true, true),
            (1.0, true, true),
            (2.0, true, true),
            (4.0, true, false),
            (8.0, true, false),
        ] {
            assert_eq!(
                keep_cue(CuePriority::Critical, speed),
                critical,
                "speed={speed}"
            );
            assert_eq!(
                keep_cue(CuePriority::Normal, speed),
                normal,
                "speed={speed}"
            );
        }
        assert!(keep_cue(CuePriority::Normal, f32::NAN));
    }

    #[test]
    fn cursor_crosses_once_and_handles_pause_and_seek() {
        let tl = Arc::new(build_timeline(
            vec![
                cue(20, CuePriority::Normal),
                cue(10, CuePriority::Critical),
                cue(15, CuePriority::Normal),
            ],
            vec![],
        ));
        let mut d = AudioDirector::new(tl);
        assert!(d.advance(5.0, 1.0).is_empty());
        let got = d.advance(16.0, 1.0);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].tick, 10);
        assert_eq!(got[1].tick, 15);
        assert!(d.advance(16.0, 1.0).is_empty());
        let got = d.advance(22.0, 1.0);
        assert_eq!(got.len(), 1);
        assert!(d.advance(2.0, 1.0).is_empty());
        let got = d.advance(30.0, 1.0);
        assert_eq!(got.len(), 3);
        assert!(d.advance(31.0, 1.0).is_empty());
    }

    #[test]
    fn high_speed_filters_normal_and_large_jump_no_burst() {
        let tl = Arc::new(build_timeline(
            vec![cue(10, CuePriority::Critical), cue(11, CuePriority::Normal)],
            vec![],
        ));
        let mut d = AudioDirector::new(tl);
        d.advance(5.0, 1.0);
        let got = d.advance(12.0, 4.0);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].tick, 10);
        assert!(d.advance(1000.0, 1.0).is_empty());
    }

    #[test]
    fn short_seek_is_silent_but_a_slow_frame_is_not() {
        let cues = (0..200).map(|t| cue(t, CuePriority::Critical)).collect();
        let tl = Arc::new(build_timeline(cues, vec![]));
        let mut d = AudioDirector::new(tl);
        d.advance(10.0, 1.0);
        assert_eq!(d.advance(20.0, 1.0).len(), 10);
        // One second forward with the arrow key.
        assert!(d.advance(84.0, 1.0).is_empty());
        assert_eq!(d.advance(85.0, 1.0).len(), 1);
        // The same distance is an ordinary slow frame at 8x.
        assert_eq!(d.advance(149.0, 8.0).len(), 64);
    }

    #[test]
    fn a_jump_into_a_long_sound_resumes_it() {
        let mut speech = cue(64, CuePriority::Normal);
        speech.group = SoundGroup::Voice;
        speech.clip = Arc::new(Clip::new(vec![0.1f32; 2_000], 1_000));
        let gun = cue(100, CuePriority::Critical);
        let d = AudioDirector::new(Arc::new(build_timeline(vec![speech, gun], vec![])));
        let at = |tick| d.sounding_at(tick, 64.0, SoundGroup::Voice, 4.0);
        assert!(at(63.0).is_empty());
        let got = at(128.0);
        assert_eq!(got.len(), 1);
        assert!((got[0].1 - 1.0).abs() < 1e-9);
        assert!(at(200.0).is_empty());
    }

    #[test]
    fn sixty_and_144_hz_frames_cross_event_within_one_tick() {
        for rate in [60.0f64, 144.0f64] {
            let tl = Arc::new(build_timeline(
                vec![cue(100, CuePriority::Critical)],
                vec![],
            ));
            let mut d = AudioDirector::new(tl);
            d.advance(0.0, 1.0);
            let step = 64.0 / rate;
            let mut fired_at = None;
            let mut t = 0.0;
            while t < 105.0 {
                t += step;
                for c in d.advance(t, 1.0) {
                    fired_at = Some((t, c.tick));
                }
            }
            let (when, tick) = fired_at.expect("cue fired");
            assert!((when - tick as f64).abs() <= 1.0, "rate={rate} when={when}");
        }
    }
}
