//! Playback clock, interpolation, and async worker scheduling. No UI or renderer dependency.

use demosight_domain::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
pub mod input_panel;
pub mod shortcuts;
pub mod timeline;
pub use input_panel::{
    ACCURATE_SPEED_FRACTION, AdStrip, BUTTON_SOURCE_LABEL, ButtonKind, ButtonState,
    CounterStrafeCandidate, IN_ATTACK, IN_ATTACK2, IN_BACK, IN_DUCK, IN_FORWARD, IN_JUMP,
    IN_LOOK_AT_WEAPON, IN_MOVELEFT, IN_MOVERIGHT, IN_RELOAD, IN_SPEED, IN_USE,
    MOUSE_TRAIL_COUNTS_LABEL, MOUSE_TRAIL_RAW_LABEL, MOUSE_TRAIL_RAW_UNAVAILABLE_HINT,
    MOUSE_TRAIL_VIEW_LABEL, MouseTrail, MouseTrailPoint, MouseTrailSource, ShotSpeedMarker,
    SpeedBand, SpeedSnapshot, TickInterval, UserCmdMouseFrame, WeaponSpeedSpec, WeaponSpeedTable,
    build_ad_strip, build_mouse_trail, build_shot_speed_marker, build_speed_snapshot,
    detect_counter_strafe_candidates,
};
pub use shortcuts::{ModifierMask, RebindResult, ShortcutAction, ShortcutBinding, ShortcutMap};
pub use timeline::{
    TimelineMarker, TimelineMarkerKind, TimelineModel, TimelineRound, build_timeline,
};

use std::time::Instant;

/// Fixed playback speed levels in ascending order.
pub const SPEED_LEVELS: [f32; 7] = [0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];

/// Maximum displacement between adjacent ticks that is still treated as continuous motion.
pub const TRANSFER_DISTANCE_HAMMER_UNITS: f32 = 64.0;

/// Fallback refresh rate when the platform does not report the monitor refresh rate.
pub const FALLBACK_DISPLAY_REFRESH_HZ: u32 = 60;
pub const MIN_DISPLAY_REFRESH_HZ: u32 = 15;
pub const MAX_DISPLAY_REFRESH_HZ: u32 = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct FrameState {
    pub tick: f64,
    pub exact_tick: Tick,
    pub playing: bool,
    pub speed: f32,
    pub players: Vec<PlayerSnapshot>,
    pub is_interpolated: bool,
}

#[derive(Debug, Clone)]
pub struct PlaybackClock {
    first_tick: Tick,
    last_tick: Tick,
    tick_rate: f32,
    tick: f64,
    playing: bool,
    speed: f32,
    /// Fractional tick at the moment the wall-clock anchor was established.
    anchor_tick: f64,
    /// Monotonic wall-clock anchor for realtime playback.
    anchor_time: Instant,
}

impl PlaybackClock {
    pub fn new(first_tick: Tick, last_tick: Tick, tick_rate: f32) -> Self {
        let first = first_tick;
        let last = last_tick.max(first_tick);
        let rate = if tick_rate.is_finite() && tick_rate > 0.0 {
            tick_rate
        } else {
            64.0
        };
        let tick = first.0 as f64;
        Self {
            first_tick: first,
            last_tick: last,
            tick_rate: rate,
            tick,
            playing: false,
            speed: 1.0,
            anchor_tick: tick,
            anchor_time: Instant::now(),
        }
    }

    /// Current fractional tick used by rendering.
    pub fn tick(&self) -> f64 {
        self.tick
    }

    /// Alias with an explicit name for callers that interpolate player tracks.
    pub fn fractional_tick(&self) -> f64 {
        self.tick
    }

    /// Exact integer tick shown while paused/stepping and used for discrete event lookups.
    pub fn exact_tick(&self) -> Tick {
        let raw = if self.tick.is_finite() {
            self.tick.floor()
        } else {
            self.first_tick.0 as f64
        };
        Tick(raw.clamp(self.first_tick.0 as f64, self.last_tick.0 as f64) as i32)
    }

    /// Exact integer tick for display; playback never displays rounded ticks as exact truth.
    pub fn display_tick(&self) -> Tick {
        self.exact_tick()
    }

    /// Human-readable tick label; fractional while moving, exact integer while paused.
    pub fn display_tick_label(&self) -> String {
        if self.playing {
            format!("Tick {:.2}", self.tick)
        } else {
            format!("Tick {}", self.exact_tick().0)
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn first_tick(&self) -> Tick {
        self.first_tick
    }

    pub fn last_tick(&self) -> Tick {
        self.last_tick
    }

    pub fn tick_rate(&self) -> f32 {
        self.tick_rate
    }

    /// Flush elapsed monotonic time into the fractional tick before changing state.
    fn flush_realtime(&mut self) {
        if !self.playing {
            return;
        }
        let elapsed = self.anchor_time.elapsed().as_secs_f64();
        if elapsed.is_finite() && elapsed > 0.0 {
            self.tick = self.anchor_tick + elapsed * self.tick_rate as f64 * self.speed as f64;
        }
        self.anchor_tick = self.tick;
        self.anchor_time = Instant::now();
        if self.tick >= self.last_tick.0 as f64 {
            self.tick = self.last_tick.0 as f64;
            self.playing = false;
        }
    }

    fn rebase_anchor(&mut self) {
        self.anchor_tick = self.tick;
        self.anchor_time = Instant::now();
    }

    pub fn play(&mut self) {
        if self.exact_tick() < self.last_tick {
            self.playing = true;
            self.rebase_anchor();
        }
    }

    /// Pause and snap the fractional clock to the exact integer tick shown by the UI.
    pub fn pause(&mut self) {
        self.flush_realtime();
        self.playing = false;
        self.tick = self.exact_tick().0 as f64;
        self.rebase_anchor();
    }

    /// Set a fractional preview tick for timeline dragging without entering playback.
    /// This is distinct from `pause()`: a drag preview keeps the fractional value until the
    /// next click/pause/step while the UI still labels the exact floor tick.
    pub fn preview(&mut self, tick: f64) {
        if !tick.is_finite() {
            return;
        }
        self.flush_realtime();
        self.playing = false;
        self.tick = tick.clamp(self.first_tick.0 as f64, self.last_tick.0 as f64);
        self.rebase_anchor();
    }

    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// Snap a requested speed to the nearest valid playback level.
    pub fn normalize_speed(speed: f32) -> f32 {
        if !speed.is_finite() {
            return 1.0;
        }
        let clamped = speed.clamp(SPEED_LEVELS[0], SPEED_LEVELS[SPEED_LEVELS.len() - 1]);
        let mut best = SPEED_LEVELS[0];
        let mut best_distance = f32::INFINITY;
        for level in SPEED_LEVELS {
            let distance = (level - clamped).abs();
            if distance < best_distance {
                best = level;
                best_distance = distance;
            }
        }
        best
    }

    /// Index of the current speed in `SPEED_LEVELS`.
    pub fn speed_index(&self) -> usize {
        SPEED_LEVELS
            .iter()
            .position(|level| (level - self.speed).abs() < 0.0001)
            .unwrap_or(3)
    }

    /// Change speed without advancing the current tick. Elapsed time at the old speed is flushed
    /// into the fractional tick first, so switching speed never jumps.
    pub fn set_speed(&mut self, speed: f32) {
        self.flush_realtime();
        self.speed = Self::normalize_speed(speed);
        self.rebase_anchor();
    }

    /// Move one or more steps on the fixed speed ladder, clamped at both ends.
    pub fn step_speed(&mut self, delta: i32) {
        let current = self.speed_index() as i32;
        let target = (current + delta).clamp(0, SPEED_LEVELS.len() as i32 - 1) as usize;
        self.set_speed(SPEED_LEVELS[target]);
    }

    /// Set the fractional tick directly, clamped to the playback range.
    pub fn seek(&mut self, tick: f64) {
        if !tick.is_finite() {
            return;
        }
        self.flush_realtime();
        self.tick = tick.clamp(self.first_tick.0 as f64, self.last_tick.0 as f64);
        self.rebase_anchor();
        if self.playing && self.exact_tick() >= self.last_tick {
            self.playing = false;
        }
    }

    /// Jump relative to the current fractional tick by a wall-clock duration at the demo tick rate.
    pub fn seek_relative_seconds(&mut self, seconds: f64) {
        if !seconds.is_finite() {
            return;
        }
        self.flush_realtime();
        let delta = seconds * self.tick_rate as f64;
        self.seek(self.tick + delta);
    }

    pub fn step_ticks(&mut self, delta: i32) {
        self.flush_realtime();
        self.playing = false;
        let t = self
            .exact_tick()
            .get()
            .saturating_add(delta)
            .clamp(self.first_tick.0, self.last_tick.0);
        self.tick = t as f64;
        self.rebase_anchor();
    }

    /// Advance by an explicit wall-clock duration. Kept deterministic for headless tests and
    /// callers that already measure frame time. Returns true if the displayed tick changed.
    pub fn advance(&mut self, seconds: f64) -> bool {
        if !self.playing || !seconds.is_finite() || seconds <= 0.0 {
            return false;
        }
        let before = self.exact_tick();
        let before_tick = self.tick;
        self.tick += seconds * self.tick_rate as f64 * self.speed as f64;
        if self.tick >= self.last_tick.0 as f64 {
            self.tick = self.last_tick.0 as f64;
            self.playing = false;
        }
        self.rebase_anchor();
        self.exact_tick() != before || (self.tick - before_tick).abs() > f64::EPSILON
    }

    /// Advance from the monotonic wall-clock anchor. Used by the live UI so frame drops cannot
    /// accumulate timing error; returns true if the rendered fractional tick changed.
    pub fn advance_realtime(&mut self) -> bool {
        if !self.playing {
            return false;
        }
        let before_tick = self.tick;
        let before_exact = self.exact_tick();
        let elapsed = self.anchor_time.elapsed().as_secs_f64();
        if elapsed.is_finite() && elapsed > 0.0 {
            self.tick = self.anchor_tick + elapsed * self.tick_rate as f64 * self.speed as f64;
        }
        if self.tick >= self.last_tick.0 as f64 {
            self.tick = self.last_tick.0 as f64;
            self.playing = false;
            self.rebase_anchor();
        }
        self.exact_tick() != before_exact || (self.tick - before_tick).abs() > f64::EPSILON
    }

    pub fn time_seconds(&self) -> f64 {
        (self.tick - self.first_tick.0 as f64) / self.tick_rate.max(0.001) as f64
    }

    pub fn progress(&self) -> f32 {
        let span = (self.last_tick.0 - self.first_tick.0).max(1) as f64;
        (((self.tick - self.first_tick.0 as f64) / span).clamp(0.0, 1.0)) as f32
    }
}

/// Linear interpolation between two adjacent track states for display only.
///
/// Position uses `WorldPoint::lerp`, view angles use shortest-arc `ViewAngles::lerp_degrees`.
/// The caller must pass adjacent ticks a and a+1. Death/respawn, missing positions and jumps
/// over `TRANSFER_DISTANCE_HAMMER_UNITS` snap to the nearest endpoint rather than interpolating.
/// Players present only in `b` are adopted as-is; players present only in `a` are not extended
/// into tick `b` (they are treated as no longer present, matching the old API's b-driven output).
pub fn interpolate_players(
    a: &[PlayerSnapshot],
    b: &[PlayerSnapshot],
    t: f32,
) -> Vec<PlayerSnapshot> {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut out = Vec::new();
    for pb in b {
        if let Some(pa) = a.iter().find(|p| p.id == pb.id) {
            let snap_to_a = t < 0.5;
            let mut p = if snap_to_a { pa.clone() } else { pb.clone() };
            // A dead->alive transition is a respawn: never interpolate across it. Death itself
            // keeps the old playback behavior (position may blend, alive/health snap to b).
            let respawn = !pa.alive && pb.alive;
            let death = pa.alive && !pb.alive;
            let continuous = !respawn
                && match (pa.position, pb.position) {
                    (Some(x), Some(y)) => x.distance(y) <= TRANSFER_DISTANCE_HAMMER_UNITS,
                    _ => false,
                };
            if continuous {
                if let (Some(x), Some(y)) = (pa.position, pb.position) {
                    p.position = Some(x.lerp(y, t));
                }
                p.view = pa.view.lerp_degrees(pb.view, t);
            } else if death {
                // Death is not a teleport; preserve legacy interpolation when both rows have
                // valid positions, while alive=true/false snaps to the later sample below.
                if let (Some(x), Some(y)) = (pa.position, pb.position) {
                    p.position = Some(x.lerp(y, t));
                }
                p.view = pa.view.lerp_degrees(pb.view, t);
            }
            if death && t < 0.5 {
                // Keep the pre-death sample visible until the later tick; health is controlled
                // by the endpoint chosen above.
                p.alive = true;
            }
            out.push(p);
        } else {
            out.push(pb.clone());
        }
    }
    out
}
/// Boxed task executed by the playback worker pool.
type BoxedTask<T> = Box<dyn FnOnce() -> T + Send + 'static>;

/// Generation-tagged task result: stale results from an old seek are discarded.
#[derive(Debug)]
pub struct Tagged<T> {
    pub generation: u64,
    pub value: T,
}

/// Fixed-size worker pool with generation cancellation. Results from older generations are dropped.
pub struct WorkerPool<T: Send + 'static> {
    sender: Option<Sender<(u64, BoxedTask<T>)>>,
    results: Receiver<Tagged<T>>,
    generation: Arc<AtomicU64>,
    handles: Vec<JoinHandle<()>>,
    max_threads: usize,
    submitted: Arc<AtomicU64>,
}

impl<T: Send + 'static> WorkerPool<T> {
    pub fn new(max_threads: usize) -> Self {
        let n = max_threads.clamp(1, 8);
        let (job_tx, job_rx) = mpsc::channel::<(u64, BoxedTask<T>)>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (result_tx, result_rx) = mpsc::channel::<Tagged<T>>();
        let generation = Arc::new(AtomicU64::new(0));
        let submitted = Arc::new(AtomicU64::new(0));
        let mut handles = Vec::new();
        for _ in 0..n {
            let rx = Arc::clone(&job_rx);
            let tx = result_tx.clone();
            let generation_state = Arc::clone(&generation);
            let sub = Arc::clone(&submitted);
            handles.push(std::thread::spawn(move || {
                loop {
                    let job = { rx.lock().unwrap().recv() };
                    let Ok((tag, task)) = job else {
                        break;
                    };
                    if tag < generation_state.load(Ordering::Acquire) {
                        sub.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    let value = task();
                    if tag == generation_state.load(Ordering::Acquire) {
                        let _ = tx.send(Tagged {
                            generation: tag,
                            value,
                        });
                    }
                    sub.fetch_sub(1, Ordering::Relaxed);
                }
            }));
        }
        Self {
            sender: Some(job_tx),
            results: result_rx,
            generation,
            handles,
            max_threads: n,
            submitted,
        }
    }
    pub fn max_threads(&self) -> usize {
        self.max_threads
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    pub fn cancel_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }
    pub fn submit(&self, task: impl FnOnce() -> T + Send + 'static) -> Option<u64> {
        let generation = self.generation();
        let sender = self.sender.as_ref()?;
        self.submitted.fetch_add(1, Ordering::Relaxed);
        if sender.send((generation, Box::new(task))).is_err() {
            self.submitted.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        Some(generation)
    }
    pub fn try_recv(&self) -> Option<Tagged<T>> {
        while let Ok(r) = self.results.try_recv() {
            if r.generation == self.generation() {
                return Some(r);
            }
        }
        None
    }
    pub fn pending(&self) -> u64 {
        self.submitted.load(Ordering::Relaxed)
    }
    pub fn shutdown(&mut self) {
        self.sender.take();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl<T: Send + 'static> Drop for WorkerPool<T> {
    fn drop(&mut self) {
        self.sender.take();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

/// Frame pacing helper honoring low-interference policy and display refresh rate.
#[derive(Debug, Clone, Copy)]
pub struct FramePolicy {
    pub minimized: bool,
    pub focused: bool,
    pub paused_when_minimized: bool,
    pub unfocused_fps: u32,
}
impl FramePolicy {
    pub fn should_pause_work(&self) -> bool {
        self.minimized && self.paused_when_minimized
    }

    /// Effective foreground refresh target: follow the current monitor refresh rate, optionally
    /// capped by a user frame limit. Unknown/invalid monitor rates use the documented fallback.
    pub fn effective_foreground_fps(
        monitor_refresh_rate: Option<f32>,
        foreground_fps_limit: Option<u32>,
    ) -> u32 {
        let display = monitor_refresh_rate
            .filter(|fps| fps.is_finite() && *fps > 0.0)
            .map(|fps| fps.round() as u32)
            .unwrap_or(FALLBACK_DISPLAY_REFRESH_HZ)
            .clamp(MIN_DISPLAY_REFRESH_HZ, MAX_DISPLAY_REFRESH_HZ);
        match foreground_fps_limit {
            Some(limit) => display.min(limit.clamp(MIN_DISPLAY_REFRESH_HZ, MAX_DISPLAY_REFRESH_HZ)),
            None => display,
        }
    }

    /// Minimum interval between repaint requests for the active monitor and user limit.
    pub fn min_frame_interval_for(
        &self,
        monitor_refresh_rate: Option<f32>,
        foreground_fps_limit: Option<u32>,
    ) -> Option<f64> {
        if self.minimized {
            return None;
        }
        if self.focused {
            let fps = Self::effective_foreground_fps(monitor_refresh_rate, foreground_fps_limit);
            Some(1.0 / fps as f64)
        } else {
            Some(1.0 / self.unfocused_fps.clamp(5, 60) as f64)
        }
    }

    /// Backwards-compatible interval when the display rate is unknown.
    pub fn min_frame_interval(&self) -> Option<f64> {
        self.min_frame_interval_for(None, None)
    }

    pub fn should_advance_clock(&self) -> bool {
        !(self.minimized && self.paused_when_minimized)
    }
}
pub fn elapsed_seconds(last: &mut Instant) -> f64 {
    let now = Instant::now();
    let dt = now.duration_since(*last).as_secs_f64();
    *last = now;
    dt
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn snapshot(x: f32, alive: bool, yaw: f32) -> PlayerSnapshot {
        PlayerSnapshot {
            id: PlayerId::new(Some(1), None),
            name: "A".into(),
            team: Team::Terrorist,
            position: Some(WorldPoint::new(x, 0.0, 0.0)),
            view: ViewAngles::new(0.0, yaw),
            health: if alive { 100 } else { 0 },
            alive,
            ..PlayerSnapshot::default()
        }
    }

    #[test]
    fn clock_speeds_and_pause() {
        let mut c = PlaybackClock::new(Tick(100), Tick(200), 64.0);
        assert_eq!(c.exact_tick(), Tick(100));
        c.play();
        assert!(c.advance(0.5));
        assert_eq!(c.exact_tick(), Tick(132));
        c.set_speed(2.0);
        assert!(c.advance(0.25));
        assert_eq!(c.exact_tick(), Tick(164));
        c.pause();
        assert_eq!(c.tick(), 164.0);
        assert!(!c.advance(1.0));
        assert_eq!(c.exact_tick(), Tick(164));
    }

    #[test]
    fn clock_clamps_and_stops_at_end() {
        let mut c = PlaybackClock::new(Tick(0), Tick(64), 64.0);
        c.set_speed(8.0);
        c.seek(-100.0);
        assert_eq!(c.exact_tick(), Tick(0));
        c.seek(99999.0);
        assert_eq!(c.exact_tick(), Tick(64));
        c.seek(0.0);
        c.play();
        c.advance(10.0);
        assert_eq!(c.exact_tick(), Tick(64));
        assert!(!c.playing());
    }

    #[test]
    fn step_is_exact_and_stops_playback() {
        let mut c = PlaybackClock::new(Tick(0), Tick(100), 64.0);
        c.seek(50.7);
        c.play();
        c.step_ticks(1);
        assert!(!c.playing());
        assert_eq!(c.exact_tick(), Tick(51));
        assert_eq!(c.tick(), 51.0);
        assert_eq!(c.display_tick_label(), "Tick 51");
        c.step_ticks(-5);
        assert_eq!(c.exact_tick(), Tick(46));
    }

    #[test]
    fn speed_levels_are_exact_and_step_without_jump() {
        assert_eq!(SPEED_LEVELS, [0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0]);
        let mut c = PlaybackClock::new(Tick(0), Tick(10_000), 64.0);
        c.seek(123.25);
        c.play();
        c.advance(0.5);
        let before = c.tick();
        c.set_speed(1.9);
        assert_eq!(c.speed(), 2.0);
        // Flushing real elapsed time may advance the fractional tick slightly, never a full tick.
        assert!((c.tick() - before).abs() < 1.0);
        for expected in [4.0, 8.0, 8.0] {
            c.step_speed(1);
            assert_eq!(c.speed(), expected);
        }
        for expected in [4.0, 2.0, 1.0, 0.5, 0.25, 0.1, 0.1] {
            c.step_speed(-1);
            assert_eq!(c.speed(), expected);
        }
        assert_eq!(PlaybackClock::normalize_speed(0.0), 0.1);
        assert_eq!(PlaybackClock::normalize_speed(99.0), 8.0);
        assert_eq!(PlaybackClock::normalize_speed(f32::NAN), 1.0);
    }

    #[test]
    fn ten_minutes_at_one_x_drift_is_within_one_tick() {
        let mut c = PlaybackClock::new(Tick(0), Tick(1_000_000), 64.0);
        c.set_speed(1.0);
        c.play();
        let frames = 600 * 144;
        let dt = 1.0 / 144.0;
        for _ in 0..frames {
            c.advance(dt);
        }
        let expected = 600.0 * 64.0;
        assert!(
            (c.tick() - expected).abs() <= 1.0,
            "tick={} expected={expected}",
            c.tick()
        );
        assert!(c.playing());
        // Pause keeps the fractional tick and resumes from it without a reset.
        c.pause();
        let paused = c.tick();
        c.play();
        c.advance(0.5);
        assert!((c.tick() - (paused + 32.0)).abs() < 1e-6);
    }

    #[test]
    fn relative_seek_uses_tick_rate_and_preserves_fraction() {
        let mut c = PlaybackClock::new(Tick(100), Tick(10_000), 64.0);
        c.seek(500.5);
        c.seek_relative_seconds(-5.0);
        assert!((c.tick() - 180.5).abs() < 1e-9);
        c.seek_relative_seconds(1.0);
        assert!((c.tick() - 244.5).abs() < 1e-9);
        c.play();
        // A relative seek while playing must stay near the target without resetting playback;
        // live wall time may add a tiny fraction between the seek and this assertion.
        c.seek_relative_seconds(-1.0);
        assert!(c.playing());
        assert!((c.tick() - 180.5).abs() < 0.5);
    }

    #[test]
    fn pause_snaps_exact_while_preview_keeps_fraction() {
        let mut c = PlaybackClock::new(Tick(0), Tick(10000), 64.0);
        c.seek(123.75);
        c.pause();
        assert_eq!(c.tick(), 123.0);
        c.preview(123.75);
        assert!(!c.playing());
        assert_eq!(c.tick(), 123.75);
        assert_eq!(c.display_tick(), Tick(123));
        c.step_ticks(1);
        assert_eq!(c.tick(), 124.0);
    }

    #[test]
    fn realtime_anchor_does_not_accumulate_when_frames_are_dropped() {
        let mut c = PlaybackClock::new(Tick(0), Tick(100_000), 64.0);
        c.play();
        std::thread::sleep(Duration::from_millis(5));
        assert!(c.advance_realtime());
        assert!(c.tick() >= 0.2);
        assert!(c.tick() < 64.0);
    }

    #[test]
    fn interpolation_midpoint_and_death_snap() {
        let a = [snapshot(0.0, true, 170.0)];
        let b = [snapshot(10.0, false, -170.0)];
        let mid = interpolate_players(&a, &b, 0.5);
        let p = mid.first().unwrap();
        assert!((p.position.unwrap().x - 5.0).abs() < 1e-4);
        assert!((p.view.yaw.abs() - 180.0).abs() < 1e-3);
        assert!(!p.alive);
        let early = interpolate_players(&a, &b, 0.2);
        assert!(early[0].alive);
        assert!((early[0].position.unwrap().x - 2.0).abs() < 1e-4);
    }

    #[test]
    fn interpolation_transfer_snap_and_missing_position() {
        let a = [snapshot(0.0, true, 0.0)];
        let b = [snapshot(100.0, true, 0.0)];
        let mid = interpolate_players(&a, &b, 0.4);
        assert!((mid[0].position.unwrap().x - 0.0).abs() < 1e-5);
        let late = interpolate_players(&a, &b, 0.6);
        assert!((late[0].position.unwrap().x - 100.0).abs() < 1e-5);
        let mut missing = snapshot(0.0, true, 0.0);
        missing.position = None;
        let out = interpolate_players(
            std::slice::from_ref(&missing),
            &[snapshot(10.0, true, 0.0)],
            0.2,
        );
        assert_eq!(out[0].position, None);
        let late = interpolate_players(
            std::slice::from_ref(&missing),
            &[snapshot(10.0, true, 0.0)],
            0.8,
        );
        assert_eq!(late[0].position, Some(WorldPoint::new(10.0, 0.0, 0.0)));
    }

    #[test]
    fn frame_policy_tracks_display_and_optional_limit() {
        let p = FramePolicy {
            minimized: false,
            focused: true,
            paused_when_minimized: true,
            unfocused_fps: 15,
        };
        assert!((p.min_frame_interval_for(Some(144.0), None).unwrap() - 1.0 / 144.0).abs() < 1e-12);
        assert!(
            (p.min_frame_interval_for(Some(144.0), Some(60)).unwrap() - 1.0 / 60.0).abs() < 1e-12
        );
        assert!(
            (p.min_frame_interval_for(Some(144.0), Some(240)).unwrap() - 1.0 / 144.0).abs() < 1e-12
        );
        assert!((p.min_frame_interval_for(None, None).unwrap() - 1.0 / 60.0).abs() < 1e-12);
        let unfocused = FramePolicy {
            focused: false,
            ..p
        };
        assert!(
            (unfocused.min_frame_interval_for(Some(144.0), None).unwrap() - 1.0 / 15.0).abs()
                < 1e-12
        );
        let minimized = FramePolicy {
            minimized: true,
            ..p
        };
        assert!(
            minimized
                .min_frame_interval_for(Some(144.0), None)
                .is_none()
        );
        assert!(minimized.should_pause_work());
        assert!(unfocused.should_advance_clock());
    }

    #[test]
    fn frame_policy_minimized_and_unfocused() {
        let p = FramePolicy {
            minimized: true,
            focused: true,
            paused_when_minimized: true,
            unfocused_fps: 15,
        };
        assert!(p.should_pause_work());
        assert!(p.min_frame_interval().is_none());
        let q = FramePolicy {
            minimized: false,
            focused: false,
            paused_when_minimized: true,
            unfocused_fps: 15,
        };
        assert!((q.min_frame_interval().unwrap() - 1.0 / 15.0).abs() < 1e-9);
        assert!(q.should_advance_clock());
    }

    #[test]
    fn pool_cancels_stale_generation_and_bounds_threads() {
        let mut pool = WorkerPool::new(2);
        assert_eq!(pool.max_threads(), 2);
        pool.submit(|| {
            std::thread::sleep(Duration::from_millis(80));
            1
        });
        let old_gen = pool.generation();
        let new_gen = pool.cancel_generation();
        assert!(new_gen > old_gen);
        pool.submit(|| 2);
        let mut got = Vec::new();
        for _ in 0..100 {
            if let Some(v) = pool.try_recv() {
                got.push(v.value);
            }
            if got.len() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(got, vec![2]);
        pool.shutdown();
    }
}
