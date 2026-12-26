//! Pure policy deciding repaint cadence and visual effect level based on foreground state.
//!
//! The app passes only a boolean derived from a read-only window-title query. This module
//! contains no OS calls and is fully unit-tested.

use crate::practice_settings::{B1Settings, Cs2FpsLimit};
use demosight_playback::FramePolicy;
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct PracticePerformanceInput {
    pub app_focused: bool,
    pub cs2_foreground: bool,
    pub cs2_fps_limit: Cs2FpsLimit,
    pub reduce_effects_when_cs2: bool,
    pub base_policy: FramePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PracticePerformanceDecision {
    pub repaint_interval: Option<Duration>,
    pub low_effects: bool,
    pub pause_work: bool,
}

/// Compute the effective frame interval, low-effects mode and pause state.
///
/// Priority:
/// 1. Minimized + `paused_when_minimized` always pauses work and requests no repaint.
/// 2. CS2 foreground while the replay app is not focused uses the CS2 foreground cap
///    (60/30 FPS) and enables low effects when requested.
/// 3. All other cases fall back to the existing A2 `FramePolicy` (focused refresh or
///    unfocused cap) with full effects.
pub fn decide_performance(input: PracticePerformanceInput) -> PracticePerformanceDecision {
    let pause_work = input.base_policy.should_pause_work();
    if pause_work {
        return PracticePerformanceDecision {
            repaint_interval: None,
            low_effects: false,
            pause_work,
        };
    }
    if input.cs2_foreground && !input.app_focused {
        let fps = input.cs2_fps_limit.fps().max(1);
        return PracticePerformanceDecision {
            repaint_interval: Some(Duration::from_secs_f64(1.0 / fps as f64)),
            low_effects: input.reduce_effects_when_cs2,
            pause_work,
        };
    }
    let base_interval = input
        .base_policy
        .min_frame_interval_for(None, None)
        .map(Duration::from_secs_f64);
    PracticePerformanceDecision {
        repaint_interval: base_interval,
        low_effects: false,
        pause_work,
    }
}

/// Convenience wrapper for the app, using the live B1 settings and A2 base policy.
pub fn decide_with_settings(
    app_focused: bool,
    cs2_foreground: bool,
    settings: &B1Settings,
    base_policy: FramePolicy,
) -> PracticePerformanceDecision {
    decide_performance(PracticePerformanceInput {
        app_focused,
        cs2_foreground,
        cs2_fps_limit: settings.cs2_foreground_fps_limit,
        reduce_effects_when_cs2: settings.reduce_effects_when_cs2,
        base_policy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(focused: bool, minimized: bool) -> FramePolicy {
        FramePolicy {
            minimized,
            focused,
            paused_when_minimized: true,
            unfocused_fps: 15,
        }
    }

    #[test]
    fn cs2_foreground_uses_sixty_or_thirty_fps_and_low_effects() {
        let sixty = decide_performance(PracticePerformanceInput {
            app_focused: false,
            cs2_foreground: true,
            cs2_fps_limit: Cs2FpsLimit::Sixty,
            reduce_effects_when_cs2: true,
            base_policy: base(false, false),
        });
        assert_eq!(
            sixty.repaint_interval,
            Some(Duration::from_secs_f64(1.0 / 60.0))
        );
        assert!(sixty.low_effects);
        assert!(!sixty.pause_work);

        let thirty = decide_performance(PracticePerformanceInput {
            app_focused: false,
            cs2_foreground: true,
            cs2_fps_limit: Cs2FpsLimit::Thirty,
            reduce_effects_when_cs2: true,
            base_policy: base(false, false),
        });
        assert_eq!(
            thirty.repaint_interval,
            Some(Duration::from_secs_f64(1.0 / 30.0))
        );
        assert!(thirty.low_effects);
    }

    #[test]
    fn returning_to_replay_app_restores_full_effects_and_base_policy() {
        let settings = B1Settings::default();
        let cs2 = decide_with_settings(false, true, &settings, base(false, false));
        assert!(cs2.low_effects);
        let focused = decide_with_settings(true, false, &settings, base(true, false));
        assert!(!focused.low_effects);
        assert_eq!(
            focused.repaint_interval,
            Some(Duration::from_secs_f64(1.0 / 60.0))
        );
        assert!(!focused.pause_work);
        let other_app = decide_with_settings(false, false, &settings, base(false, false));
        assert!(!other_app.low_effects);
        assert_eq!(
            other_app.repaint_interval,
            Some(Duration::from_secs_f64(1.0 / 15.0))
        );
    }

    #[test]
    fn reduce_effects_toggle_is_respected() {
        let settings = B1Settings {
            reduce_effects_when_cs2: false,
            ..B1Settings::default()
        };
        let decision = decide_with_settings(false, true, &settings, base(false, false));
        assert!(!decision.low_effects);
        assert_eq!(
            decision.repaint_interval,
            Some(Duration::from_secs_f64(1.0 / 60.0))
        );
    }

    #[test]
    fn minimized_pause_has_priority_over_cs2_foreground() {
        let decision = decide_performance(PracticePerformanceInput {
            app_focused: false,
            cs2_foreground: true,
            cs2_fps_limit: Cs2FpsLimit::Sixty,
            reduce_effects_when_cs2: true,
            base_policy: base(false, true),
        });
        assert!(decision.pause_work);
        assert_eq!(decision.repaint_interval, None);
        assert!(!decision.low_effects);
    }
}
