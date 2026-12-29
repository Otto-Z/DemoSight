//! A-B interval loop state machine with an optional one-second pause before each repeat.
//!
//! The controller is pure except for an injected `now` instant on every tick, so all edge
//! cases can be unit-tested without sleeping. The UI feeds the playback clock's fractional
//! tick every frame and translates the returned action into clock seeks/play/pause calls.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AbLoopState {
    pub a_tick: Option<i32>,
    pub b_tick: Option<i32>,
    pub enabled: bool,
    pub pause_before_loop: bool,
    pub waiting_until: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbLoopInput {
    SetA(i32),
    SetB(i32),
    ToggleEnabled,
    Disable,
    SetPauseOneSecond(bool),
    Seek(i32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum AbLoopAction {
    None,
    SeekTo(i32),
    PauseUntil(Instant),
    Resume,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AbLoopController {
    state: AbLoopState,
    first_tick: i32,
    last_tick: i32,
}

impl AbLoopController {
    pub fn new(first_tick: i32, last_tick: i32) -> Self {
        let (first, last) = if first_tick <= last_tick {
            (first_tick, last_tick)
        } else {
            (last_tick, first_tick)
        };
        Self {
            state: AbLoopState::default(),
            first_tick: first,
            last_tick: last,
        }
    }

    pub fn reset_for_demo(&mut self, first_tick: i32, last_tick: i32) {
        *self = Self::new(first_tick, last_tick);
    }

    pub fn state(&self) -> &AbLoopState {
        &self.state
    }

    pub fn set_bounds(&mut self, first_tick: i32, last_tick: i32) {
        let (first, last) = if first_tick <= last_tick {
            (first_tick, last_tick)
        } else {
            (last_tick, first_tick)
        };
        self.first_tick = first;
        self.last_tick = last;
        self.state.a_tick = self.state.a_tick.map(|t| t.clamp(first, last));
        self.state.b_tick = self.state.b_tick.map(|t| t.clamp(first, last));
        self.normalize_order();
    }

    fn clamp(&self, tick: i32) -> i32 {
        tick.clamp(self.first_tick, self.last_tick)
    }

    fn normalize_order(&mut self) {
        if let (Some(a), Some(b)) = (self.state.a_tick, self.state.b_tick) {
            if a > b {
                self.state.a_tick = Some(b);
                self.state.b_tick = Some(a);
            } else if a == b {
                // Equal endpoints are ambiguous. Keep A, clear B so the UI can show "set B".
                self.state.b_tick = None;
                self.state.enabled = false;
                self.state.waiting_until = None;
            }
        }
        if self.state.a_tick.is_none() || self.state.b_tick.is_none() {
            self.state.enabled = false;
            self.state.waiting_until = None;
        }
    }

    pub fn can_enable(&self) -> bool {
        matches!(
            (self.state.a_tick, self.state.b_tick),
            (Some(a), Some(b)) if a < b
        )
    }

    pub fn apply(&mut self, input: AbLoopInput) -> AbLoopAction {
        match input {
            AbLoopInput::SetA(tick) => {
                let tick = self.clamp(tick);
                self.state.a_tick = Some(tick);
                self.normalize_order();
                AbLoopAction::None
            }
            AbLoopInput::SetB(tick) => {
                let tick = self.clamp(tick);
                self.state.b_tick = Some(tick);
                self.normalize_order();
                AbLoopAction::None
            }
            AbLoopInput::ToggleEnabled => {
                if self.state.enabled {
                    self.state.enabled = false;
                    self.state.waiting_until = None;
                    AbLoopAction::None
                } else if self.can_enable() {
                    self.state.enabled = true;
                    AbLoopAction::None
                } else {
                    AbLoopAction::None
                }
            }
            AbLoopInput::Disable => {
                self.state.enabled = false;
                self.state.waiting_until = None;
                AbLoopAction::None
            }
            AbLoopInput::SetPauseOneSecond(pause) => {
                self.state.pause_before_loop = pause;
                if !pause {
                    self.state.waiting_until = None;
                }
                AbLoopAction::None
            }
            AbLoopInput::Seek(tick) => {
                // A manual seek cancels a pending automatic resume; playback may continue
                // from wherever the user chose, but an active loop still wraps at B.
                self.state.waiting_until = None;
                let _ = tick;
                AbLoopAction::None
            }
        }
    }

    pub fn set_pause_one_second(&mut self, pause: bool) {
        let _ = self.apply(AbLoopInput::SetPauseOneSecond(pause));
    }

    pub fn set_a(&mut self, tick: i32) {
        let _ = self.apply(AbLoopInput::SetA(tick));
    }

    pub fn set_b(&mut self, tick: i32) {
        let _ = self.apply(AbLoopInput::SetB(tick));
    }

    pub fn toggle_enabled(&mut self) -> bool {
        let _ = self.apply(AbLoopInput::ToggleEnabled);
        self.state.enabled
    }

    pub fn disable(&mut self) {
        let _ = self.apply(AbLoopInput::Disable);
    }

    /// Advance the state machine with the current playback tick and monotonic time.
    ///
    /// `playing` is the real clock state. A paused clock does not resume automatically from a
    /// pause-before-loop wait; `manual_pause` is also tracked by the caller. When `now` reaches
    /// `waiting_until`, `Resume` is returned and the wait is cleared.
    pub fn tick(
        &mut self,
        current_tick: f64,
        playing: bool,
        manual_pause: bool,
        now: Instant,
    ) -> AbLoopAction {
        let _ = playing;
        if !self.state.enabled || !current_tick.is_finite() {
            return AbLoopAction::None;
        }
        let (Some(a), Some(b)) = (self.state.a_tick, self.state.b_tick) else {
            return AbLoopAction::None;
        };
        if let Some(deadline) = self.state.waiting_until {
            if !self.state.pause_before_loop {
                self.state.waiting_until = None;
                return AbLoopAction::Resume;
            }
            if manual_pause {
                // A manual pause while waiting must cancel auto-resume. The caller pauses the
                // clock immediately, so the wait is abandoned rather than fighting the user.
                self.state.waiting_until = None;
                return AbLoopAction::None;
            }
            if now >= deadline {
                self.state.waiting_until = None;
                return AbLoopAction::Resume;
            }
            return AbLoopAction::None;
        }
        if current_tick >= b as f64 {
            let a = a as f64;
            if self.state.pause_before_loop {
                let deadline = now + Duration::from_secs(1);
                self.state.waiting_until = Some(deadline);
                return AbLoopAction::PauseUntil(deadline);
            }
            return AbLoopAction::SeekTo(a as i32);
        }
        AbLoopAction::None
    }

    /// Clear transient waiting state after a demo switch or explicit seek.
    pub fn clear_wait(&mut self) {
        self.state.waiting_until = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn controller() -> AbLoopController {
        AbLoopController::new(0, 1000)
    }

    #[test]
    fn setting_endpoints_clamps_orders_and_rejects_incomplete_or_equal() {
        let mut c = controller();
        assert!(!c.toggle_enabled());
        c.set_a(500);
        c.set_b(200);
        assert_eq!(c.state().a_tick, Some(200));
        assert_eq!(c.state().b_tick, Some(500));
        c.set_b(-100);
        // B is clamped to the demo start, then the pair is ordered: A=0, B=200.
        assert_eq!(c.state().a_tick, Some(0));
        assert_eq!(c.state().b_tick, Some(200));
        c.set_a(200);
        assert_eq!(c.state().a_tick, Some(200));
        assert_eq!(c.state().b_tick, None, "equal endpoints clear B");
        assert!(!c.toggle_enabled());
        c.set_a(9999);
        assert_eq!(c.state().a_tick, Some(1000));
        c.set_b(9999);
        assert_eq!(c.state().b_tick, None);
    }

    #[test]
    fn reaching_b_seeks_to_a_without_pause_or_waits_one_second_when_enabled() {
        let mut c = controller();
        c.set_a(100);
        c.set_b(200);
        assert!(c.toggle_enabled());
        let now = Instant::now();
        assert_eq!(c.tick(199.0, true, false, now), AbLoopAction::None);
        assert_eq!(c.tick(200.0, true, false, now), AbLoopAction::SeekTo(100));

        c.set_pause_one_second(true);
        let action = c.tick(200.0, true, false, now);
        let deadline = now + Duration::from_secs(1);
        assert_eq!(action, AbLoopAction::PauseUntil(deadline));
        assert_eq!(c.tick(100.0, true, false, now), AbLoopAction::None);
        assert_eq!(
            c.tick(100.0, true, false, now + Duration::from_millis(999)),
            AbLoopAction::None
        );
        assert_eq!(
            c.tick(100.0, true, false, now + Duration::from_secs(1)),
            AbLoopAction::Resume
        );
        assert_eq!(c.state().waiting_until, None);
    }

    #[test]
    fn disabled_loop_does_not_wrap_and_manual_pause_cancels_auto_resume() {
        let mut c = controller();
        c.set_a(10);
        c.set_b(20);
        assert!(c.toggle_enabled());
        c.set_pause_one_second(true);
        let now = Instant::now();
        assert!(matches!(
            c.tick(25.0, true, false, now),
            AbLoopAction::PauseUntil(_)
        ));
        assert_eq!(c.tick(10.0, false, true, now), AbLoopAction::None);
        assert_eq!(c.state().waiting_until, None);
        assert!(c.state().enabled);
        // After the wait was cancelled, the next tick at A does nothing and does not resume.
        assert_eq!(
            c.tick(10.0, false, true, now + Duration::from_secs(5)),
            AbLoopAction::None
        );

        c.disable();
        assert_eq!(c.tick(999.0, true, false, now), AbLoopAction::None);
        c.set_pause_one_second(false);
        c.toggle_enabled();
        c.set_pause_one_second(true);
        assert!(matches!(
            c.tick(200.0, true, false, now),
            AbLoopAction::PauseUntil(_)
        ));
        c.set_pause_one_second(false);
        assert_eq!(c.state().waiting_until, None);
    }

    #[test]
    fn demo_switch_clears_all_loop_state() {
        let mut c = controller();
        c.set_a(10);
        c.set_b(20);
        c.toggle_enabled();
        c.reset_for_demo(500, 600);
        assert_eq!(c.state().a_tick, None);
        assert_eq!(c.state().b_tick, None);
        assert!(!c.state().enabled);
        assert_eq!(c.state().waiting_until, None);
    }

    #[test]
    fn pause_before_loop_resumes_when_clock_is_paused_without_manual_pause() {
        let mut c = controller();
        c.set_a(100);
        c.set_b(200);
        c.set_pause_one_second(true);
        assert!(c.toggle_enabled());
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        assert_eq!(
            c.tick(200.0, true, false, now),
            AbLoopAction::PauseUntil(deadline)
        );
        // Caller pauses the clock during the wait, so `playing` is false while `manual_pause` is false.
        assert_eq!(
            c.tick(100.0, false, false, now + Duration::from_millis(500)),
            AbLoopAction::None
        );
        assert_eq!(c.state().waiting_until, Some(deadline));
        assert_eq!(c.tick(100.0, false, false, deadline), AbLoopAction::Resume);
        assert_eq!(c.state().waiting_until, None);
    }
}
