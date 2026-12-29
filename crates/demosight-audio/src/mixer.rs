//! Real stereo multi-voice mixer, offline capture, and cpal output adapter.

use crate::spatial::{ListenerPose, StereoGain, spatialize, spatialize_curve};
use crate::timeline::{AudioCue, AudioDirector, AudioTimeline, CuePriority, is_jump, keep_cue};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use demosight_domain::{PlayerId, SoundGroup};
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

pub const MAX_VOICES: usize = 64;
pub const MAX_PER_GROUP: usize = 32;
/// A voice that is taken out to make room fades over this long instead of stopping at once.
const FADE_SECONDS: f32 = 0.005;
/// Fading voices are outside the two limits, but at most this many are kept; a new one pushes
/// the oldest out.
const MAX_FADING: usize = 16;

type DeviceState = Arc<Mutex<MixState>>;
type OpenedDevice = (cpal::Stream, DeviceState, u32, usize);

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GroupVolumes {
    pub gunshots: f32,
    pub footsteps: f32,
    pub items: f32,
    pub voice: f32,
    pub ui: f32,
}

impl Default for GroupVolumes {
    fn default() -> Self {
        Self {
            gunshots: 1.0,
            footsteps: 1.0,
            items: 1.0,
            voice: 1.0,
            ui: 1.0,
        }
    }
}

impl GroupVolumes {
    pub fn clamped(self) -> Self {
        Self {
            gunshots: clamp_volume(self.gunshots),
            footsteps: clamp_volume(self.footsteps),
            items: clamp_volume(self.items),
            voice: clamp_volume(self.voice),
            ui: clamp_volume(self.ui),
        }
    }

    pub fn get(&self, group: SoundGroup) -> f32 {
        match group {
            SoundGroup::Gunshots => self.gunshots,
            SoundGroup::Footsteps => self.footsteps,
            SoundGroup::Items => self.items,
            SoundGroup::Voice => self.voice,
            SoundGroup::Ui => self.ui,
        }
    }

    pub fn set(&mut self, group: SoundGroup, value: f32) {
        let value = clamp_volume(value);
        match group {
            SoundGroup::Gunshots => self.gunshots = value,
            SoundGroup::Footsteps => self.footsteps = value,
            SoundGroup::Items => self.items = value,
            SoundGroup::Voice => self.voice = value,
            SoundGroup::Ui => self.ui = value,
        }
    }
}

fn clamp_volume(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

#[derive(Debug, Clone)]
pub struct PlayRequest {
    pub clip: Arc<crate::timeline::Clip>,
    pub left_gain: f32,
    pub right_gain: f32,
    pub group: SoundGroup,
    pub priority: CuePriority,
    pub actor: Option<PlayerId>,
    /// Where in the clip to start, for a sound that was already under way.
    pub start_seconds: f64,
}

#[derive(Debug, Clone)]
struct Voice {
    clip: Arc<crate::timeline::Clip>,
    position: f64,
    left_gain: f32,
    right_gain: f32,
    group: SoundGroup,
    priority: CuePriority,
    actor: Option<PlayerId>,
}

/// A voice that was taken out of `MixState::voices` and is fading away.
struct FadingVoice {
    voice: Voice,
    /// Frames left until it is silent, counted down at the output rate.
    frames_left: u32,
    /// Frames it started with, for the linear fade.
    frames_total: u32,
}

impl Voice {
    fn sample(&mut self, output_rate: u32) -> (f32, f32) {
        if self.clip.samples.is_empty() {
            return (0.0, 0.0);
        }
        let src_rate = self.clip.sample_rate.max(1);
        let ratio = src_rate as f64 / output_rate.max(1) as f64;
        let idx = self.position.floor() as usize;
        if idx >= self.clip.samples.len() {
            return (0.0, 0.0);
        }
        let frac = (self.position - idx as f64) as f32;
        let a = self.clip.samples[idx];
        let b = self.clip.samples.get(idx + 1).copied().unwrap_or(a);
        let s = a + (b - a) * frac;
        self.position += ratio;
        (s * self.left_gain, s * self.right_gain)
    }

    fn finished(&self, output_rate: u32) -> bool {
        if self.clip.samples.is_empty() {
            return true;
        }
        let ratio = self.clip.sample_rate.max(1) as f64 / output_rate.max(1) as f64;
        self.position >= self.clip.samples.len() as f64 || ratio <= 0.0
    }
}

#[derive(Default)]
struct MixState {
    queue: VecDeque<PlayRequest>,
    voices: Vec<Voice>,
    fading: Vec<FadingVoice>,
    output_rate: u32,
    output_channels: usize,
    master_volume: f32,
    group_volumes: GroupVolumes,
    muted_players: BTreeSet<String>,
    muted_ids: Vec<PlayerId>,
    dropped_voices: usize,
    mixed_frames: u64,
    paused: bool,
    limiter: Limiter,
}

/// Turns the whole mix down for a moment where many sounds together are too loud, since cutting
/// off the tops of the waves crackles.
#[derive(Debug, Default)]
pub struct Limiter {
    /// How loud it was just now, falling off slowly.
    loudness: f32,
}

impl Limiter {
    /// Up to here nothing changes.
    const QUIET: f32 = 0.7;
    const RELEASE_SECONDS: f32 = 0.15;

    pub fn apply(&mut self, left: f32, right: f32, rate: u32) -> (f32, f32) {
        let left = if left.is_finite() { left } else { 0.0 };
        let right = if right.is_finite() { right } else { 0.0 };
        let safe_rate = rate.max(1) as f32;
        let decay = (1.0 - 1.0 / (Self::RELEASE_SECONDS * safe_rate)).clamp(0.0, 1.0);
        let falling = self.loudness * decay;
        self.loudness = falling.max(left.abs()).max(right.abs());
        if self.loudness <= Self::QUIET {
            return (left, right);
        }
        let room = 1.0 - Self::QUIET;
        let level = Self::QUIET + room * ((self.loudness - Self::QUIET) / room).tanh();
        let gain = level / self.loudness;
        (left * gain, right * gain)
    }
}

impl MixState {
    fn new(rate: u32, channels: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            voices: Vec::new(),
            fading: Vec::new(),
            output_rate: rate.max(1),
            output_channels: channels.max(1),
            master_volume: 1.0,
            group_volumes: GroupVolumes::default(),
            muted_players: BTreeSet::new(),
            muted_ids: Vec::new(),
            dropped_voices: 0,
            mixed_frames: 0,
            paused: false,
            limiter: Limiter::default(),
        }
    }

    fn silence(&mut self) {
        self.voices.clear();
        self.fading.clear();
        self.queue.clear();
    }

    fn is_muted(&self, actor: &PlayerId) -> bool {
        if self.muted_ids.is_empty() && self.muted_players.is_empty() {
            return false;
        }
        let canon = PlayerId::canonical(actor.steam_id, actor.slot);
        self.muted_ids.contains(&canon)
    }

    fn set_muted(&mut self, muted: BTreeSet<String>) {
        self.muted_ids.clear();
        for key in &muted {
            if let Some(raw) = key.strip_prefix("steam:")
                && let Ok(steam_id) = raw.parse::<u64>()
            {
                self.muted_ids
                    .push(PlayerId::canonical(Some(steam_id), None));
            } else if let Some(raw) = key.strip_prefix("slot:")
                && let Ok(slot) = raw.parse::<i32>()
            {
                self.muted_ids.push(PlayerId::canonical(None, Some(slot)));
            }
        }
        self.muted_players = muted;
    }

    fn enqueue(&mut self, req: PlayRequest) {
        if let Some(actor) = &req.actor
            && self.is_muted(actor)
        {
            return;
        }
        if self.queue.len() >= 256 {
            self.queue.pop_front();
            self.dropped_voices += 1;
        }
        self.queue.push_back(req);
    }

    fn priority_rank(priority: CuePriority) -> u8 {
        match priority {
            CuePriority::Normal => 0,
            CuePriority::Critical => 1,
        }
    }

    fn effective_loudness(left_gain: f32, right_gain: f32, remaining_fraction: f32) -> f32 {
        left_gain.max(right_gain) * remaining_fraction.clamp(0.0, 1.0)
    }

    fn voice_remaining(voice: &Voice) -> f32 {
        let total = voice.clip.samples.len() as f64;
        if total <= 0.0 {
            return 0.0;
        }
        ((total - voice.position) / total).clamp(0.0, 1.0) as f32
    }

    /// Within one priority, how soon a sound of this kind may be given up: footsteps first,
    /// then landing and reloading sounds (the items a player makes), then everything else.
    /// `SoundGroup` is as fine as the mixer can tell them apart without changing other crates.
    fn drop_tier(group: SoundGroup) -> u8 {
        match group {
            SoundGroup::Footsteps => 0,
            SoundGroup::Items => 1,
            SoundGroup::Gunshots | SoundGroup::Voice | SoundGroup::Ui => 2,
        }
    }

    /// What a voice is worth keeping: its priority, its kind's tier, and how loud it still is.
    fn worth(&self, voice: &Voice) -> (u8, u8, f32) {
        (
            Self::priority_rank(voice.priority),
            Self::drop_tier(voice.group),
            Self::effective_loudness(
                voice.left_gain,
                voice.right_gain,
                Self::voice_remaining(voice),
            ),
        )
    }

    /// Whether `a` is worth keeping over `b`. A higher priority always wins. Within one
    /// priority the louder one wins when their loudness differs by 10% or more; when they are
    /// closer than that, the higher tier wins first and the louder one only breaks a tie.
    fn more_worthy(a: (u8, u8, f32), b: (u8, u8, f32)) -> bool {
        if a.0 != b.0 {
            return a.0 > b.0;
        }
        let louder = a.2.max(b.2);
        let close = louder > 0.0 && (a.2 - b.2).abs() < 0.1 * louder;
        if close && a.1 != b.1 {
            return a.1 > b.1;
        }
        if a.2 != b.2 {
            return a.2 > b.2;
        }
        a.1 > b.1
    }

    fn find_steal_candidate(&self, group_filter: Option<SoundGroup>) -> Option<usize> {
        let mut victim: Option<(usize, (u8, u8, f32))> = None;
        for (idx, voice) in self.voices.iter().enumerate() {
            if group_filter.is_some_and(|g| voice.group != g) {
                continue;
            }
            let worth = self.worth(voice);
            victim = match victim {
                // `next` is less worth keeping when the current victim outranks it.
                Some((_, best)) if Self::more_worthy(best, worth) => Some((idx, worth)),
                None => Some((idx, worth)),
                other => other,
            };
        }
        victim.map(|(idx, _)| idx)
    }

    /// Take a voice out of the active list and let it fade. A voice that cannot be kept fading
    /// any more is dropped outright: the oldest fading one goes first.
    fn fade_out(&mut self, idx: usize) {
        let voice = self.voices.remove(idx);
        let frames_total = ((FADE_SECONDS * self.output_rate.max(1) as f32).round() as u32).max(1);
        if self.fading.len() >= MAX_FADING {
            self.fading.remove(0);
        }
        self.fading.push(FadingVoice {
            voice,
            frames_left: frames_total,
            frames_total,
        });
    }

    fn start_pending(&mut self) {
        while let Some(req) = self.queue.pop_front() {
            if let Some(actor) = &req.actor
                && self.is_muted(actor)
            {
                continue;
            }
            if req.group == SoundGroup::Voice && req.actor.is_some() {
                // A person says one thing at a time: the next stretch of speech replaces the last.
                self.voices
                    .retain(|v| v.group != SoundGroup::Voice || v.actor != req.actor);
            }
            let incoming_rank = Self::priority_rank(req.priority);
            let incoming_loud = Self::effective_loudness(req.left_gain, req.right_gain, 1.0);
            let incoming_worth = (incoming_rank, Self::drop_tier(req.group), incoming_loud);
            let group_count = self.voices.iter().filter(|v| v.group == req.group).count();
            if group_count >= MAX_PER_GROUP {
                if let Some(idx) = self.find_steal_candidate(Some(req.group))
                    && Self::more_worthy(incoming_worth, self.worth(&self.voices[idx]))
                {
                    self.fade_out(idx);
                    self.dropped_voices += 1;
                } else {
                    self.dropped_voices += 1;
                    continue;
                }
            } else if self.voices.len() >= MAX_VOICES {
                if let Some(idx) = self.find_steal_candidate(None)
                    && Self::more_worthy(incoming_worth, self.worth(&self.voices[idx]))
                {
                    self.fade_out(idx);
                    self.dropped_voices += 1;
                } else {
                    self.dropped_voices += 1;
                    continue;
                }
            }
            let start = req.start_seconds.max(0.0) * f64::from(req.clip.sample_rate);
            self.voices.push(Voice {
                clip: req.clip,
                position: start,
                left_gain: req.left_gain,
                right_gain: req.right_gain,
                group: req.group,
                priority: req.priority,
                actor: req.actor,
            });
        }
    }

    fn render_sample_unlocked(&mut self) -> (f32, f32) {
        let rate = self.output_rate;
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for voice in &mut self.voices {
            let (l, r) = voice.sample(rate);
            let group = self.group_volumes.get(voice.group);
            let g = self.master_volume * group;
            left += l * g;
            right += r * g;
        }
        // Fading voices still sound, quieter with every frame, until they reach zero.
        for fading in &mut self.fading {
            if fading.frames_left == 0 {
                continue;
            }
            let (l, r) = fading.voice.sample(rate);
            let group = self.group_volumes.get(fading.voice.group);
            let fade = fading.frames_left as f32 / fading.frames_total as f32;
            let g = self.master_volume * group * fade;
            left += l * g;
            right += r * g;
            fading.frames_left -= 1;
        }
        self.fading
            .retain(|fading| fading.frames_left > 0 && !fading.voice.finished(rate));
        self.mixed_frames += 1;
        self.limiter.apply(left, right, rate)
    }

    fn render_frame(&mut self) -> (f32, f32) {
        if self.paused {
            return (0.0, 0.0);
        }
        self.start_pending();
        let sample = self.render_sample_unlocked();
        let rate = self.output_rate;
        self.voices.retain(|v| !v.finished(rate));
        sample
    }
}

#[derive(Debug, Clone)]
pub struct AudioStatus {
    pub available: bool,
    pub output_rate: u32,
    pub output_channels: usize,
    pub queued: usize,
    pub active_voices: usize,
    pub dropped_voices: usize,
    pub last_error: Option<String>,
}

pub struct GameAudioEngine {
    state: Option<Arc<Mutex<MixState>>>,
    stream: Option<cpal::Stream>,
    director: AudioDirector,
    listener: ListenerPose,
    listener_player: Option<PlayerId>,
    tick_rate: f64,
    playing: bool,
    speed: f32,
    available: bool,
    last_error: Option<String>,
}

impl GameAudioEngine {
    pub fn new(timeline: Arc<AudioTimeline>) -> Self {
        let mut engine = Self::without_device(timeline);
        match Self::open_device() {
            Ok((stream, state, rate, channels)) => {
                engine.stream = Some(stream);
                engine.state = Some(state);
                engine.available = true;
                let _ = (rate, channels);
            }
            Err(err) => {
                engine.last_error = Some(err);
            }
        }
        engine
    }

    fn without_device(timeline: Arc<AudioTimeline>) -> Self {
        Self {
            state: None,
            stream: None,
            director: AudioDirector::new(timeline),
            listener: ListenerPose {
                position: demosight_domain::WorldPoint::ZERO,
                view: demosight_domain::ViewAngles::default(),
            },
            listener_player: None,
            tick_rate: 64.0,
            playing: true,
            speed: 1.0,
            available: false,
            last_error: None,
        }
    }

    fn open_device() -> Result<OpenedDevice, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "no output device".to_string())?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let sample_rate = config.sample_rate();
        let channels = config.channels() as usize;
        let state = Arc::new(Mutex::new(MixState::new(sample_rate, channels)));
        let state_cb = Arc::clone(&state);
        let err_fn = |e| eprintln!("audio stream error: {e}");
        let stream_config: cpal::StreamConfig = config.into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device
                .build_output_stream(
                    stream_config,
                    move |data: &mut [f32], _| {
                        fill_output(data, &state_cb, |frame, l, r| {
                            if frame.len() >= 2 {
                                frame[0] = l;
                                frame[1] = r;
                                for ch in frame.iter_mut().skip(2) {
                                    *ch = 0.0;
                                }
                            } else if let Some(ch) = frame.first_mut() {
                                *ch = (l + r) * 0.5;
                            }
                        });
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| e.to_string())?,
            cpal::SampleFormat::I16 => device
                .build_output_stream(
                    stream_config,
                    move |data: &mut [i16], _| {
                        fill_output(data, &state_cb, |frame, l, r| {
                            if frame.len() >= 2 {
                                frame[0] = (l.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                                frame[1] = (r.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                                for ch in frame.iter_mut().skip(2) {
                                    *ch = 0;
                                }
                            } else if let Some(ch) = frame.first_mut() {
                                *ch = (((l + r) * 0.5).clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                            }
                        });
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| e.to_string())?,
            cpal::SampleFormat::U16 => device
                .build_output_stream(
                    stream_config,
                    move |data: &mut [u16], _| {
                        fill_output(data, &state_cb, |frame, l, r| {
                            let map = |v: f32| {
                                ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16
                            };
                            if frame.len() >= 2 {
                                frame[0] = map(l);
                                frame[1] = map(r);
                                for ch in frame.iter_mut().skip(2) {
                                    *ch = u16::MAX / 2;
                                }
                            } else if let Some(ch) = frame.first_mut() {
                                *ch = map((l + r) * 0.5);
                            }
                        });
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| e.to_string())?,
            other => return Err(format!("unsupported sample format {other:?}")),
        };
        stream.play().map_err(|e| e.to_string())?;
        Ok((stream, state, sample_rate, channels))
    }

    pub fn available(&self) -> bool {
        self.available && self.state.is_some()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn set_master_volume(&self, volume: f32) {
        if let Some(state) = &self.state
            && let Ok(mut s) = state.lock()
        {
            s.master_volume = clamp_volume(volume);
        }
    }

    pub fn set_group_volumes(&self, volumes: GroupVolumes) {
        if let Some(state) = &self.state
            && let Ok(mut s) = state.lock()
        {
            s.group_volumes = volumes.clamped();
        }
    }

    pub fn set_muted_players(&self, muted: BTreeSet<String>) {
        if let Some(state) = &self.state
            && let Ok(mut s) = state.lock()
        {
            s.set_muted(muted);
        }
    }

    pub fn set_listener(&mut self, listener: ListenerPose) {
        self.listener = listener;
    }

    /// The player whose eyes the listener is in; their own sounds stay centred.
    pub fn set_listener_player(&mut self, player: Option<PlayerId>) {
        self.listener_player = player;
    }

    pub fn set_tick_rate(&mut self, tick_rate: f32) {
        if tick_rate.is_finite() && tick_rate > 0.0 {
            self.tick_rate = f64::from(tick_rate);
        }
    }

    /// Hold every sound where it is while playback is paused.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        if let Some(state) = &self.state
            && let Ok(mut s) = state.lock()
        {
            s.paused = !playing;
        }
    }

    pub fn reset_cursor(&mut self) {
        self.director.reset();
        self.silence();
    }

    fn silence(&self) {
        if let Some(state) = &self.state
            && let Ok(mut s) = state.lock()
        {
            s.silence();
        }
    }

    pub fn status(&self) -> AudioStatus {
        let (output_rate, output_channels, queued, active_voices, dropped_voices) = self
            .state
            .as_ref()
            .and_then(|s| s.lock().ok())
            .map(|s| {
                (
                    s.output_rate,
                    s.output_channels,
                    s.queue.len(),
                    s.voices.len(),
                    s.dropped_voices,
                )
            })
            .unwrap_or((0, 0, 0, 0, 0));
        AudioStatus {
            available: self.available(),
            output_rate,
            output_channels,
            queued,
            active_voices,
            dropped_voices,
            last_error: self.last_error.clone(),
        }
    }

    pub fn advance_to(&mut self, fractional_tick: f64, speed: f32) -> usize {
        self.speed = if speed.is_finite() && speed > 0.0 {
            speed
        } else {
            1.0
        };
        if !self.playing {
            // Moving while paused is silent; playback picks up from wherever it ends.
            if self.director.cursor().is_some() && self.director.cursor() != Some(fractional_tick) {
                self.reset_cursor();
            }
            return 0;
        }
        let jumped = self
            .director
            .cursor()
            .is_none_or(|old| is_jump(old, fractional_tick, self.speed));
        let cues = self.director.advance(fractional_tick, self.speed);
        if jumped {
            // What was sounding belongs to the moment that was left.
            self.silence();
            let speaking = self.director.sounding_at(
                fractional_tick,
                self.tick_rate,
                SoundGroup::Voice,
                LONGEST_VOICE_SECONDS,
            );
            for (cue, elapsed) in speaking {
                if keep_cue(cue.priority, self.speed) {
                    self.play_cue(&cue, elapsed);
                }
            }
        }
        let count = cues.len();
        for cue in cues {
            self.play_cue(&cue, 0.0);
        }
        count
    }

    pub fn play_cues(&self, cues: &[AudioCue]) {
        for cue in cues {
            self.play_cue(cue, 0.0);
        }
    }

    fn play_cue(&self, cue: &AudioCue, start_seconds: f64) {
        let Some(state) = &self.state else {
            return;
        };
        let request = request(
            cue,
            &self.listener,
            self.listener_player.as_ref(),
            start_seconds,
        );
        if let Some(request) = request
            && let Ok(mut s) = state.lock()
        {
            s.enqueue(request);
        }
    }
}

/// Speech is cut into stretches no longer than this, so a jump finds the one it landed in.
pub const LONGEST_VOICE_SECONDS: f64 = 4.0;
/// Quieter than this at the listener is not worth one of the limited voices.
const INAUDIBLE_GAIN: f32 = 1e-3;

/// How loud `cue` is in each ear, before its own volume. `listener_player` is the player whose
/// eyes the listener is in.
pub fn stereo_gain(
    cue: &AudioCue,
    listener: &ListenerPose,
    listener_player: Option<&PlayerId>,
) -> StereoGain {
    let mut gain = match cue.position {
        Some(at) => match &cue.clip.falloff {
            Some(curve) => spatialize_curve(listener, at, curve),
            None => spatialize(listener, at, cue_distance_for_group(cue.group)),
        },
        None => StereoGain {
            left: 1.0,
            right: 1.0,
            attenuation: 1.0,
        },
    };
    if cue.position.is_some() && cue.actor.is_some() && cue.actor.as_ref() == listener_player {
        // Heard from inside the player who made it, a sound has no side to come from.
        let centre = gain.attenuation * std::f32::consts::FRAC_1_SQRT_2;
        gain.left = centre;
        gain.right = centre;
    }
    gain
}

/// Place a cue around the listener; `None` when it is too far away to hear.
fn request(
    cue: &AudioCue,
    listener: &ListenerPose,
    listener_player: Option<&PlayerId>,
    start_seconds: f64,
) -> Option<PlayRequest> {
    let gain = stereo_gain(cue, listener, listener_player);
    if !cue.base_gain.is_finite()
        || !gain.left.is_finite()
        || !gain.right.is_finite()
        || !gain.attenuation.is_finite()
    {
        return None;
    }
    let base = cue.base_gain.clamp(0.0, 4.0);
    if cue.position.is_some() && gain.attenuation * base < INAUDIBLE_GAIN {
        return None;
    }
    Some(PlayRequest {
        clip: cue.clip.clone(),
        left_gain: gain.left * base,
        right_gain: gain.right * base,
        group: cue.group,
        priority: cue.priority,
        actor: cue.actor.clone(),
        start_seconds,
    })
}

/// How far away the sounds of `group` can be heard, in Hammer units.
pub fn cue_distance_for_group(group: SoundGroup) -> f32 {
    match group {
        SoundGroup::Gunshots => 4096.0,
        SoundGroup::Footsteps => 2048.0,
        SoundGroup::Items => 4096.0,
        SoundGroup::Voice => 2048.0,
        SoundGroup::Ui => 0.0,
    }
}

fn fill_output<T: Copy>(
    data: &mut [T],
    state: &Arc<Mutex<MixState>>,
    mut write: impl FnMut(&mut [T], f32, f32),
) {
    let Ok(mut guard) = state.lock() else {
        for frame in data.chunks_mut(2) {
            write(frame, 0.0, 0.0);
        }
        return;
    };
    let channels = guard.output_channels.max(1);
    if guard.paused {
        for frame in data.chunks_mut(channels) {
            write(frame, 0.0, 0.0);
        }
        return;
    }
    guard.start_pending();
    for frame in data.chunks_mut(channels) {
        let (l, r) = guard.render_sample_unlocked();
        write(frame, l, r);
    }
    let rate = guard.output_rate;
    guard.voices.retain(|v| !v.finished(rate));
}

/// Offline stereo renderer for deterministic acceptance evidence and unit tests.
pub struct MixCapture {
    pub sample_rate: u32,
    pub listener_player: Option<PlayerId>,
    pub samples: Vec<[f32; 2]>,
}

impl MixCapture {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            listener_player: None,
            samples: Vec::new(),
        }
    }

    pub fn render_cues(
        &mut self,
        cues: &[AudioCue],
        listener: &ListenerPose,
        group_volumes: GroupVolumes,
        master_volume: f32,
        muted_players: &BTreeSet<String>,
    ) {
        let mut state = MixState::new(self.sample_rate, 2);
        state.master_volume = clamp_volume(master_volume);
        state.group_volumes = group_volumes.clamped();
        state.set_muted(muted_players.clone());
        for cue in cues {
            if let Some(request) = request(cue, listener, self.listener_player.as_ref(), 0.0) {
                state.enqueue(request);
            }
        }
        while !state.voices.is_empty() || !state.fading.is_empty() || !state.queue.is_empty() {
            let frame = state.render_frame();
            self.samples.push([frame.0, frame.1]);
        }
    }

    pub fn first_nonzero_frame(&self) -> Option<usize> {
        self.samples
            .iter()
            .position(|s| s[0].abs() > 1e-7 || s[1].abs() > 1e-7)
    }

    pub fn rms_lr(&self) -> (f32, f32) {
        if self.samples.is_empty() {
            return (0.0, 0.0);
        }
        let mut l = 0.0f64;
        let mut r = 0.0f64;
        for s in &self.samples {
            l += f64::from(s[0]) * f64::from(s[0]);
            r += f64::from(s[1]) * f64::from(s[1]);
        }
        let n = self.samples.len() as f64;
        ((l / n).sqrt() as f32, (r / n).sqrt() as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{AudioCue, Clip};
    use demosight_domain::{ViewAngles, WorldPoint};

    fn clip_const(value: f32, frames: usize, rate: u32) -> Arc<Clip> {
        Arc::new(Clip::new(vec![value; frames], rate))
    }

    fn cue(
        group: SoundGroup,
        actor: Option<PlayerId>,
        pos: Option<WorldPoint>,
        priority: CuePriority,
        value: f32,
    ) -> AudioCue {
        AudioCue {
            tick: 0,
            group,
            priority,
            actor,
            position: pos,
            clip: clip_const(value, 480, 48_000),
            base_gain: 1.0,
            variant: 0,
        }
    }

    fn listener() -> ListenerPose {
        ListenerPose {
            position: WorldPoint::ZERO,
            view: ViewAngles::new(0.0, 0.0),
        }
    }

    #[test]
    fn stereo_pan_separates_left_and_right_sources() {
        let actor = Some(PlayerId::canonical(Some(1), None));
        let left = cue(
            SoundGroup::Footsteps,
            actor.clone(),
            Some(WorldPoint::new(0.0, 100.0, 0.0)),
            CuePriority::Normal,
            0.5,
        );
        let right = cue(
            SoundGroup::Footsteps,
            actor,
            Some(WorldPoint::new(0.0, -100.0, 0.0)),
            CuePriority::Normal,
            0.5,
        );
        let mut cap = MixCapture::new(48_000);
        cap.render_cues(
            &[left],
            &listener(),
            GroupVolumes::default(),
            1.0,
            &BTreeSet::new(),
        );
        let (l, r) = cap.rms_lr();
        assert!(l > r, "left cue l={l} r={r}");
        let mut cap2 = MixCapture::new(48_000);
        cap2.render_cues(
            &[right],
            &listener(),
            GroupVolumes::default(),
            1.0,
            &BTreeSet::new(),
        );
        let (l2, r2) = cap2.rms_lr();
        assert!(r2 > l2, "right cue l={l2} r={r2}");
    }

    #[test]
    fn group_and_master_volumes_multiply_and_mute_players() {
        let actor_id = PlayerId::canonical(Some(7), None);
        let actor = Some(actor_id.clone());
        let c = cue(
            SoundGroup::Gunshots,
            actor.clone(),
            None,
            CuePriority::Critical,
            0.5,
        );
        let mut cap = MixCapture::new(48_000);
        let g = GroupVolumes {
            gunshots: 0.25,
            ..GroupVolumes::default()
        };
        cap.render_cues(
            std::slice::from_ref(&c),
            &listener(),
            g,
            0.5,
            &BTreeSet::new(),
        );
        let (l, r) = cap.rms_lr();
        assert!(l > 0.0 && r > 0.0);
        assert!(l < 0.5 && r < 0.5);
        let mut muted = BTreeSet::new();
        muted.insert(actor_id.display_key());
        let mut cap2 = MixCapture::new(48_000);
        cap2.render_cues(&[c], &listener(), GroupVolumes::default(), 1.0, &muted);
        assert!(cap2.samples.is_empty());
    }

    #[test]
    fn own_sounds_are_centred_and_others_keep_their_side() {
        let own = PlayerId::canonical(Some(1), None);
        let at = Some(WorldPoint::new(0.0, 20.0, -64.0));
        let gun = cue(
            SoundGroup::Gunshots,
            Some(own.clone()),
            at,
            CuePriority::Critical,
            0.5,
        );
        let rms = |player: Option<PlayerId>| {
            let mut cap = MixCapture::new(48_000);
            cap.listener_player = player;
            cap.render_cues(
                std::slice::from_ref(&gun),
                &listener(),
                GroupVolumes::default(),
                1.0,
                &BTreeSet::new(),
            );
            cap.rms_lr()
        };
        let (l, r) = rms(Some(own));
        assert!((l - r).abs() < 1e-6 && l > 0.2, "own l={l} r={r}");
        let (l, r) = rms(Some(PlayerId::canonical(Some(2), None)));
        assert!(l > r * 2.0, "other l={l} r={r}");
    }

    #[test]
    fn the_clip_falloff_decides_who_hears_it() {
        let mut far = cue(
            SoundGroup::Footsteps,
            Some(PlayerId::canonical(Some(1), None)),
            Some(WorldPoint::new(1_200.0, 0.0, 0.0)),
            CuePriority::Normal,
            0.5,
        );
        let heard = |cue: &AudioCue| request(cue, &listener(), None, 0.0).is_some();
        assert!(heard(&far));
        let curve: crate::timeline::Falloff = Arc::new([[0.0, 1.0], [1_100.0, 0.0]]);
        far.clip = Arc::new(Clip::new(vec![0.5f32; 48], 48_000).with_falloff(Some(curve)));
        assert!(!heard(&far));
        far.position = Some(WorldPoint::new(500.0, 0.0, 0.0));
        assert!(heard(&far));
    }

    #[test]
    fn speech_replaces_itself_and_pause_holds_it() {
        let speech = |who, value| {
            let actor = Some(PlayerId::canonical(Some(who), None));
            let cue = cue(SoundGroup::Voice, actor, None, CuePriority::Normal, value);
            request(&cue, &listener(), None, 0.0).unwrap()
        };
        let mut state = MixState::new(48_000, 2);
        state.enqueue(speech(1, 0.1));
        state.enqueue(speech(2, 0.2));
        assert!((state.render_frame().0 - 0.3).abs() < 1e-6);
        state.enqueue(speech(1, 0.4));
        assert!((state.render_frame().0 - 0.6).abs() < 1e-6);
        assert_eq!(state.voices.len(), 2);
        state.paused = true;
        assert_eq!(state.render_frame(), (0.0, 0.0));
        state.paused = false;
        assert!((state.render_frame().0 - 0.6).abs() < 1e-6);
    }

    #[test]
    fn stepping_while_paused_does_not_pile_up_sounds() {
        let cues = (0..100)
            .map(|tick| AudioCue {
                tick,
                ..cue(SoundGroup::Items, None, None, CuePriority::Critical, 0.1)
            })
            .collect();
        let timeline = Arc::new(AudioTimeline::new(cues, Vec::new()));
        let mut engine = GameAudioEngine::without_device(timeline);
        engine.advance_to(10.0, 1.0);
        assert_eq!(engine.advance_to(12.0, 1.0), 2);
        engine.set_playing(false);
        assert_eq!(engine.advance_to(12.0, 1.0), 0);
        for tick in 13..40 {
            assert_eq!(engine.advance_to(f64::from(tick), 1.0), 0);
        }
        engine.set_playing(true);
        assert_eq!(engine.advance_to(39.5, 1.0), 0);
        assert_eq!(engine.advance_to(41.0, 1.0), 2);
    }

    #[test]
    fn loud_mix_is_turned_down_and_keeps_its_shape() {
        const RATE: u32 = 48_000;
        let wave = |i: usize| (i as f32 * 440.0 / RATE as f32 * std::f32::consts::TAU).sin();
        let mut limiter = Limiter::default();
        for i in 0..2_000 {
            let quiet = wave(i) * 0.6;
            assert_eq!(limiter.apply(quiet, -quiet, RATE), (quiet, -quiet));
        }
        // Three times too loud: after the first wave the tops are round and none is flat.
        let loud: Vec<f32> = (0..4_800)
            .map(|i| limiter.apply(wave(i) * 3.0, 0.0, RATE).0)
            .collect();
        assert!(loud.iter().all(|sample| sample.abs() <= 1.0));
        for (i, sample) in loud.iter().enumerate().skip(200) {
            assert!((sample - wave(i)).abs() < 0.03, "{i}: {sample}");
        }
        // A second later nothing is turned down any more.
        for _ in 0..RATE {
            limiter.apply(0.0, 0.0, RATE);
        }
        assert_eq!(limiter.apply(0.5, 0.1, RATE), (0.5, 0.1));
    }

    #[test]
    fn mixer_clamps_and_handles_many_voices() {
        let mut cues = Vec::new();
        for _ in 0..80 {
            cues.push(cue(
                SoundGroup::Gunshots,
                None,
                None,
                CuePriority::Critical,
                0.8,
            ));
        }
        let mut cap = MixCapture::new(48_000);
        cap.render_cues(
            &cues,
            &listener(),
            GroupVolumes::default(),
            1.0,
            &BTreeSet::new(),
        );
        assert!(cap.samples.iter().all(|s| s[0].is_finite()
            && s[1].is_finite()
            && s[0].abs() <= 1.0
            && s[1].abs() <= 1.0));
        assert!(!cap.samples.is_empty());
    }

    #[test]
    fn resampling_changes_frame_count_not_pitch_bug() {
        let c = AudioCue {
            tick: 0,
            group: SoundGroup::Ui,
            priority: CuePriority::Normal,
            actor: None,
            position: None,
            clip: clip_const(0.5, 24, 24_000),
            base_gain: 1.0,
            variant: 0,
        };
        let mut cap = MixCapture::new(48_000);
        cap.render_cues(
            &[c],
            &listener(),
            GroupVolumes::default(),
            1.0,
            &BTreeSet::new(),
        );
        assert!(
            cap.samples.len() >= 46 && cap.samples.len() <= 49,
            "frames={}",
            cap.samples.len()
        );
    }

    #[test]
    fn louder_critical_voice_steals_quiet_tail_when_full() {
        let mut state = MixState::new(48_000, 2);
        let quiet_clip = clip_const(0.1, 48_000, 48_000);
        for i in 0..MAX_VOICES {
            state.voices.push(Voice {
                clip: quiet_clip.clone(),
                position: if i == 7 { 47_500.0 } else { 0.0 },
                left_gain: 0.2,
                right_gain: 0.2,
                group: SoundGroup::Gunshots,
                priority: CuePriority::Critical,
                actor: None,
            });
        }
        state.enqueue(PlayRequest {
            clip: clip_const(0.8, 48_000, 48_000),
            left_gain: 0.9,
            right_gain: 0.9,
            group: SoundGroup::Gunshots,
            priority: CuePriority::Critical,
            actor: None,
            start_seconds: 0.0,
        });
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        assert!(
            state.voices.iter().any(|v| v.left_gain > 0.8),
            "louder incoming shot must steal the quietest voice"
        );
        assert_eq!(state.dropped_voices, 1);
    }

    #[test]
    fn limiter_sanitizes_zero_rate_and_non_finite_samples() {
        let mut limiter = Limiter::default();
        let (l, r) = limiter.apply(f32::NAN, f32::INFINITY, 0);
        assert!(l.is_finite() && r.is_finite());
        assert_eq!((l, r), (0.0, 0.0));
    }

    #[test]
    fn offline_onset_is_deterministic() {
        let c = cue(SoundGroup::Gunshots, None, None, CuePriority::Critical, 0.2);
        let mut cap = MixCapture::new(48_000);
        cap.render_cues(
            &[c],
            &listener(),
            GroupVolumes::default(),
            1.0,
            &BTreeSet::new(),
        );
        assert_eq!(cap.first_nonzero_frame(), Some(0));
    }

    fn long_clip(value: f32) -> Arc<Clip> {
        clip_const(value, 48_000, 48_000)
    }

    fn normal_request(group: SoundGroup, gain: f32) -> PlayRequest {
        PlayRequest {
            clip: long_clip(0.2),
            left_gain: gain,
            right_gain: gain,
            group,
            priority: CuePriority::Normal,
            actor: None,
            start_seconds: 0.0,
        }
    }

    #[test]
    fn below_the_limits_not_one_sound_is_dropped() {
        let mut state = MixState::new(48_000, 2);
        for group in [
            SoundGroup::Footsteps,
            SoundGroup::Items,
            SoundGroup::Gunshots,
            SoundGroup::Voice,
        ] {
            for _ in 0..8 {
                state.enqueue(normal_request(group, 0.5));
            }
        }
        state.start_pending();
        assert_eq!(state.voices.len(), 32, "all 32 are sounding");
        assert_eq!(state.dropped_voices, 0);
        assert!(state.fading.is_empty());
        let _ = state.render_frame();
        assert_eq!(state.voices.len(), 32);
        assert!(state.fading.is_empty());
    }

    #[test]
    fn a_near_gunshot_pushes_out_a_distant_footstep_and_the_footstep_fades() {
        let mut state = MixState::new(48_000, 2);
        // Sixty-four voices of about the same loudness: 32 footsteps (the per-group limit),
        // 16 landing/reloading sounds and 16 gunshots. The footsteps are even a little louder
        // than the gunshot that is about to arrive, so that only their kind decides.
        for _ in 0..32 {
            state.enqueue(normal_request(SoundGroup::Footsteps, 0.52));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Items, 0.51));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Gunshots, 0.50));
        }
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        assert_eq!(state.dropped_voices, 0, "all 64 fit");
        let mut incoming = normal_request(SoundGroup::Gunshots, 0.5);
        incoming.clip = long_clip(0.4);
        state.enqueue(incoming);
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES, "the gunshot took a place");
        assert_eq!(state.dropped_voices, 1);
        assert_eq!(
            state.fading.len(),
            1,
            "the stolen footstep fades instead of vanishing"
        );
        let faded = &state.fading[0];
        assert_eq!(faded.voice.group, SoundGroup::Footsteps);
        assert_eq!(faded.frames_total, 240, "5 ms at 48 kHz");
        assert!(state.voices.iter().any(|v| v.group == SoundGroup::Gunshots));
        let _ = state.render_frame();
        assert_eq!(
            state.fading[0].frames_left, 239,
            "one frame of the fade is used up"
        );
        // A voice taken out alone goes from its full level down to silence in exactly 240 frames.
        let mut alone = MixState::new(48_000, 2);
        alone.enqueue(normal_request(SoundGroup::Footsteps, 0.5));
        alone.start_pending();
        alone.fade_out(0);
        assert!(alone.voices.is_empty());
        let mut previous = f32::INFINITY;
        for frame in 0..240 {
            let (left, right) = alone.render_frame();
            assert!(left.is_finite() && right.is_finite());
            assert!(
                left < previous,
                "the fade goes down at frame {frame}: {left} >= {previous}"
            );
            assert!(left > 0.0, "still heard at frame {frame}");
            previous = left;
        }
        assert!(alone.fading.is_empty(), "the fade is over after 5 ms");
        assert_eq!(
            alone.render_frame(),
            (0.0, 0.0),
            "and nothing is left after it"
        );
    }

    #[test]
    fn a_distant_footstep_cannot_push_out_a_near_gunshot() {
        let mut state = MixState::new(48_000, 2);
        for _ in 0..32 {
            state.enqueue(normal_request(SoundGroup::Gunshots, 0.8));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Items, 0.8));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Footsteps, 0.6));
        }
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        assert_eq!(state.dropped_voices, 0);
        // A quiet footstep: same priority, much less loud. It must not take a gunshot's place.
        state.enqueue(normal_request(SoundGroup::Footsteps, 0.2));
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        let count = |group: SoundGroup| state.voices.iter().filter(|v| v.group == group).count();
        assert_eq!(count(SoundGroup::Gunshots), 32, "no gunshot was touched");
        assert_eq!(
            count(SoundGroup::Items),
            16,
            "no landing or reloading sound was touched"
        );
        assert_eq!(
            count(SoundGroup::Footsteps),
            16,
            "the oldest footstep went, not a gunshot"
        );
        assert!(state.fading.is_empty(), "nothing was taken out");
        assert_eq!(state.dropped_voices, 1, "the footstep was dropped");

        // Even a footstep as loud as the gunshots may not push one out: the kinds only decide
        // when loudness is close, and then the gunshot is the more important one.
        let mut state = MixState::new(48_000, 2);
        for _ in 0..32 {
            state.enqueue(normal_request(SoundGroup::Gunshots, 0.8));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Items, 0.8));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Footsteps, 0.8));
        }
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        state.enqueue(normal_request(SoundGroup::Footsteps, 0.8));
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        let count = |group: SoundGroup| state.voices.iter().filter(|v| v.group == group).count();
        assert_eq!(count(SoundGroup::Gunshots), 32, "no gunshot was touched");
        assert_eq!(count(SoundGroup::Items), 16);
        assert_eq!(count(SoundGroup::Footsteps), 16);
        assert!(state.fading.is_empty());
        assert_eq!(state.dropped_voices, 1);
    }

    #[test]
    fn footsteps_go_before_landing_or_reloading_sounds_and_those_before_other_sounds() {
        // Within one priority, at the same loudness: Footsteps < Items < everything else.
        assert!(MixState::more_worthy(
            (0, MixState::drop_tier(SoundGroup::Items), 0.5),
            (0, MixState::drop_tier(SoundGroup::Footsteps), 0.5)
        ));
        assert!(MixState::more_worthy(
            (0, MixState::drop_tier(SoundGroup::Gunshots), 0.5),
            (0, MixState::drop_tier(SoundGroup::Items), 0.5)
        ));
        // A louder item still beats a quiet footstep by more than 10%.
        assert!(MixState::more_worthy(
            (0, MixState::drop_tier(SoundGroup::Items), 0.9),
            (0, MixState::drop_tier(SoundGroup::Footsteps), 0.5)
        ));
        // A much louder footstep wins by loudness over a quiet item.
        assert!(MixState::more_worthy(
            (0, MixState::drop_tier(SoundGroup::Footsteps), 0.9),
            (0, MixState::drop_tier(SoundGroup::Items), 0.5)
        ));
        // A critical sound of any kind beats a normal one.
        assert!(MixState::more_worthy(
            (1, MixState::drop_tier(SoundGroup::Items), 0.1),
            (0, MixState::drop_tier(SoundGroup::Gunshots), 0.9)
        ));
        // At most sixteen voices fade at once; the oldest goes when a seventeenth is taken out.
        let mut state = MixState::new(48_000, 2);
        for _ in 0..32 {
            state.enqueue(normal_request(SoundGroup::Footsteps, 0.4));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Items, 0.4));
        }
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Gunshots, 0.4));
        }
        state.start_pending();
        assert_eq!(state.voices.len(), MAX_VOICES);
        // Louder, still normal-priority speech takes the quiet footsteps out one by one.
        for person in 0..32u64 {
            let mut speech = normal_request(SoundGroup::Voice, 0.9);
            speech.actor = Some(PlayerId::canonical(Some(100 + person), None));
            state.enqueue(speech);
            state.start_pending();
        }
        assert_eq!(state.fading.len(), MAX_FADING);
        // And louder items take the quiet landing/reloading sounds out.
        for _ in 0..16 {
            state.enqueue(normal_request(SoundGroup::Items, 0.9));
            state.start_pending();
        }
        assert_eq!(state.fading.len(), MAX_FADING);
        assert_eq!(state.voices.len(), MAX_VOICES);
    }

    #[test]
    fn a_new_stretch_of_speech_replaces_the_old_one_of_the_same_person() {
        let mut state = MixState::new(48_000, 2);
        let speaker = Some(PlayerId::canonical(Some(7), None));
        let mut first = normal_request(SoundGroup::Voice, 0.6);
        first.actor = speaker.clone();
        first.priority = CuePriority::Critical;
        state.enqueue(first);
        state.start_pending();
        let mut second = normal_request(SoundGroup::Voice, 0.6);
        second.actor = speaker.clone();
        second.priority = CuePriority::Critical;
        state.enqueue(second);
        state.start_pending();
        assert_eq!(state.voices.len(), 1, "the next stretch replaces the last");
        assert_eq!(state.voices[0].actor, speaker);
    }

    #[test]
    fn non_finite_cue_gain_or_position_is_rejected_without_poisoning_mix() {
        let listener = ListenerPose {
            position: WorldPoint::ZERO,
            view: demosight_domain::ViewAngles::new(0.0, 0.0),
        };
        let clip = Arc::new(Clip::new(vec![0.5; 256], 48_000));
        let nan_gain_cue = AudioCue {
            tick: 1,
            group: SoundGroup::Gunshots,
            priority: CuePriority::Normal,
            actor: None,
            position: Some(WorldPoint::new(100.0, 0.0, 0.0)),
            clip: clip.clone(),
            base_gain: f32::NAN,
            variant: 0,
        };
        let nan_pos_cue = AudioCue {
            tick: 1,
            group: SoundGroup::Gunshots,
            priority: CuePriority::Normal,
            actor: None,
            position: Some(WorldPoint::new(f32::NAN, 0.0, 0.0)),
            clip,
            base_gain: 1.0,
            variant: 0,
        };
        assert!(request(&nan_gain_cue, &listener, None, 0.0).is_none());
        assert!(request(&nan_pos_cue, &listener, None, 0.0).is_none());
    }
}
