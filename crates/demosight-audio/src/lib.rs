//! Event-synchronized cue audio. Legacy synthesized cues remain for compatibility; the D1
//! real-audio path uses spatial stereo mixing and an offline-capable director.

pub mod mixer;
pub mod spatial;
pub mod timeline;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueKind {
    Shot,
    Kill,
    Bomb,
    Explosion,
    Smoke,
    Fire,
    Grenade,
    Round,
}

#[derive(Debug, Clone, Copy)]
pub struct Cue {
    pub kind: CueKind,
    pub volume: f32,
}

#[derive(Default)]
struct Mixer {
    pending: VecDeque<Cue>,
    sample_rate: u32,
}

/// Synthesized short cue, mono, at `sample_rate`. Deterministic and dependency-free.
pub fn synth(kind: CueKind, sample_rate: u32) -> Vec<f32> {
    let sr = sample_rate.max(8000) as f32;
    let (dur, freq, decay, noise_amt, second) = match kind {
        CueKind::Shot => (0.09, 620.0, 26.0, 0.55, None),
        CueKind::Kill => (0.22, 440.0, 10.0, 0.05, Some(660.0)),
        CueKind::Bomb => (0.45, 220.0, 5.0, 0.05, Some(330.0)),
        CueKind::Explosion => (0.8, 70.0, 4.0, 0.75, None),
        CueKind::Smoke => (0.35, 160.0, 6.0, 0.25, None),
        CueKind::Fire => (0.3, 110.0, 8.0, 0.4, None),
        CueKind::Grenade => (0.12, 520.0, 18.0, 0.15, None),
        CueKind::Round => (0.4, 330.0, 5.0, 0.0, Some(495.0)),
    };
    let n = (dur * sr) as usize;
    let mut out = Vec::with_capacity(n);
    let mut noise_state: u32 = 0x1234_5678;
    for i in 0..n {
        let t = i as f32 / sr;
        let env = (-t * decay).exp() * (1.0 - (t / dur).min(1.0)).max(0.0);
        let mut s = (std::f32::consts::TAU * freq * t).sin();
        if let Some(f2) = second {
            s = s * 0.55 + (std::f32::consts::TAU * f2 * t).sin() * 0.45;
        }
        if noise_amt > 0.0 {
            noise_state = noise_state.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((noise_state >> 8) as f32 / 8388608.0) - 1.0;
            s = s * (1.0 - noise_amt) + noise * noise_amt;
        }
        out.push((s * env * 0.6).clamp(-1.0, 1.0));
    }
    out
}

/// Shared in-flight cue playback state: the synthesized samples and the next sample index.
type ActiveCue = Option<(Vec<f32>, usize)>;
type SharedActiveCue = Arc<Mutex<ActiveCue>>;

/// Cue scheduler used by the app. `trigger` queues a cue; `drain_events` yields ticks crossed
/// since the last frame so cues fire once per event tick even at high playback speed.
pub struct AudioEngine {
    mixer: Option<Arc<Mutex<Mixer>>>,
    stream: Option<cpal::Stream>,
    enabled: bool,
    volume: f32,
    last_tick: Option<i32>,
    pub last_error: Option<String>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        let mut engine = Self {
            mixer: None,
            stream: None,
            enabled: false,
            volume: 0.6,
            last_tick: None,
            last_error: None,
        };
        match Self::open_device() {
            Ok((stream, mixer, sr)) => {
                engine.stream = Some(stream);
                engine.mixer = Some(mixer);
                engine.enabled = true;
                let _ = sr;
            }
            Err(e) => {
                engine.last_error = Some(e);
            }
        }
        engine
    }

    fn open_device() -> Result<(cpal::Stream, Arc<Mutex<Mixer>>, u32), String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "no output device".to_string())?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let sample_rate = config.sample_rate();
        let channels = config.channels() as usize;
        let mixer = Arc::new(Mutex::new(Mixer {
            pending: VecDeque::new(),
            sample_rate,
        }));
        let active: SharedActiveCue = Arc::new(Mutex::new(None));
        let mixer_cb = Arc::clone(&mixer);
        let active_cb = Arc::clone(&active);
        let err_fn = |e| eprintln!("audio stream error: {e}");
        let stream_config: cpal::StreamConfig = config.into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(
                stream_config,
                move |data: &mut [f32], _| {
                    fill_output(data, channels, &mixer_cb, &active_cb);
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                stream_config,
                move |data: &mut [i16], _| {
                    let mut tmp = vec![0f32; data.len()];
                    fill_output(&mut tmp, channels, &mixer_cb, &active_cb);
                    for (d, s) in data.iter_mut().zip(tmp) {
                        *d = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                    }
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                stream_config,
                move |data: &mut [u16], _| {
                    let mut tmp = vec![0f32; data.len()];
                    fill_output(&mut tmp, channels, &mixer_cb, &active_cb);
                    for (d, s) in data.iter_mut().zip(tmp) {
                        *d = ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16;
                    }
                },
                err_fn,
                None,
            ),
            other => return Err(format!("unsupported sample format {other:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((stream, mixer, sample_rate))
    }

    pub fn available(&self) -> bool {
        self.enabled && self.mixer.is_some()
    }
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
    }
    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn trigger(&self, kind: CueKind) {
        if !self.enabled {
            return;
        }
        if let Some(m) = &self.mixer
            && let Ok(mut m) = m.lock()
            && m.pending.len() < 24
        {
            m.pending.push_back(Cue {
                kind,
                volume: self.volume,
            });
        }
    }

    /// Call once per frame with the new playback tick. Fires cues for event kinds crossed in
    /// `(old_tick, new_tick]`. On seek/backward jumps, resets the cursor without firing a burst.
    pub fn on_tick(&mut self, tick: i32, events: &[(i32, CueKind)]) {
        if let Some(old) = self.last_tick {
            if tick > old && tick - old <= 256 {
                for (et, kind) in events {
                    if *et > old && *et <= tick {
                        self.trigger(*kind);
                    }
                }
            } else if tick < old {
                for (et, kind) in events {
                    if *et > tick - 8 && *et <= tick {
                        self.trigger(*kind);
                    }
                }
            }
        } else {
            for (et, kind) in events {
                if *et > tick - 8 && *et <= tick {
                    self.trigger(*kind);
                }
            }
        }
        self.last_tick = Some(tick);
    }
    pub fn reset_cursor(&mut self) {
        self.last_tick = None;
    }
}

fn fill_output(
    data: &mut [f32],
    channels: usize,
    mixer: &Arc<Mutex<Mixer>>,
    active: &SharedActiveCue,
) {
    for frame in data.chunks_mut(channels.max(1)) {
        let sample = {
            let mut active = active.lock().unwrap();
            let mut cur = active.take();
            if cur.as_ref().is_none_or(|(b, i)| *i >= b.len()) {
                let (cue, sample_rate) = {
                    let mut mixer = mixer.lock().unwrap();
                    (mixer.pending.pop_front(), mixer.sample_rate)
                };
                cur = cue.map(|c| (synth(c.kind, sample_rate), 0));
            }
            let value = if let Some((buf, idx)) = cur.as_mut() {
                let value = buf[*idx];
                *idx += 1;
                if *idx >= buf.len() {
                    cur = None;
                }
                value
            } else {
                0.0
            };
            *active = cur;
            value
        };
        for ch in frame.iter_mut() {
            *ch = sample;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synth_is_bounded_and_nonempty() {
        for k in [
            CueKind::Shot,
            CueKind::Kill,
            CueKind::Bomb,
            CueKind::Explosion,
            CueKind::Smoke,
            CueKind::Fire,
            CueKind::Grenade,
            CueKind::Round,
        ] {
            let s = synth(k, 48000);
            assert!(!s.is_empty());
            assert!(s.iter().all(|v| v.abs() <= 1.0));
        }
    }
    #[test]
    fn tick_cursor_fires_only_crossed_events() {
        let mut engine = AudioEngine {
            mixer: None,
            stream: None,
            enabled: true,
            volume: 0.5,
            last_tick: None,
            last_error: None,
        };
        let pending = Arc::new(Mutex::new(Mixer {
            pending: VecDeque::new(),
            sample_rate: 48000,
        }));
        engine.mixer = Some(Arc::clone(&pending));
        let ev = vec![
            (10, CueKind::Shot),
            (15, CueKind::Kill),
            (25, CueKind::Bomb),
        ];
        engine.on_tick(12, &ev);
        assert_eq!(pending.lock().unwrap().pending.len(), 1); // events <= first cursor fire once (10)
        engine.on_tick(16, &ev);
        assert_eq!(pending.lock().unwrap().pending.len(), 2);
        engine.on_tick(16, &ev);
        assert_eq!(pending.lock().unwrap().pending.len(), 2); // no duplicate
        engine.on_tick(5, &ev);
        assert_eq!(pending.lock().unwrap().pending.len(), 2); // backward jump resets, no burst
    }
}
