//! Which moment of the demo, and whose view, every frame of a clip shows.

use crate::{ClipError, Result};
use demosight_domain::PlayerId;

/// Clips are for single moments; a whole half would take gigabytes of frames.
pub const MAX_CLIP_SECONDS: f64 = 600.0;
pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipCamera {
    FirstPerson,
    /// From behind the player.
    Follow,
}

/// One uninterrupted stretch of the demo seen by one player.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSegment {
    pub player: PlayerId,
    pub camera: ClipCamera,
    pub start_tick: f64,
    pub end_tick: f64,
    /// 0.5 plays at half speed.
    pub speed: f64,
}

impl ClipSegment {
    /// Length in the finished video.
    pub fn seconds(&self, tick_rate: f64) -> f64 {
        (self.end_tick - self.start_tick) / tick_rate / self.speed
    }
}

/// The segments of a clip, played one after another.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipPlan {
    segments: Vec<ClipSegment>,
    tick_rate: f64,
    fps: u32,
    /// The first video frame of every segment, and the frame count at the end.
    first_frames: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipFrame {
    pub segment: usize,
    pub tick: f64,
    /// The first frame of a segment: the picture jumps here.
    pub is_cut: bool,
}

impl ClipPlan {
    pub fn new(segments: Vec<ClipSegment>, tick_rate: f64, fps: u32) -> Result<Self> {
        let invalid = |reason: String| Err(ClipError::InvalidPlan(reason));
        if segments.is_empty() {
            return invalid("没有选择片段".into());
        }
        if !(tick_rate.is_finite() && tick_rate > 0.0) {
            return invalid(format!("tick 率 {tick_rate}"));
        }
        if !(1..=240).contains(&fps) {
            return invalid(format!("帧率 {fps}"));
        }
        let mut first_frames = vec![0usize];
        let mut seconds = 0.0;
        for segment in &segments {
            if !(segment.start_tick.is_finite()
                && segment.end_tick.is_finite()
                && segment.end_tick > segment.start_tick)
            {
                return invalid(format!(
                    "时间段 {} 到 {}",
                    segment.start_tick, segment.end_tick
                ));
            }
            if !(MIN_SPEED..=MAX_SPEED).contains(&segment.speed) {
                return invalid(format!("播放速度 {}", segment.speed));
            }
            let segment_seconds = segment.seconds(tick_rate);
            if !segment_seconds.is_finite() {
                return invalid(format!(
                    "时间段 {} 到 {}",
                    segment.start_tick, segment.end_tick
                ));
            }
            seconds += segment_seconds;
            if !seconds.is_finite() || seconds > MAX_CLIP_SECONDS {
                return invalid(format!(
                    "片段长 {seconds:.0} 秒，最长 {MAX_CLIP_SECONDS:.0} 秒"
                ));
            }
            // Rounding the running total keeps sound and picture together over many segments.
            let next = (seconds * f64::from(fps)).round() as usize;
            let previous = first_frames.last().copied().unwrap_or(0);
            first_frames.push(next.max(previous.saturating_add(1)));
        }
        Ok(Self {
            segments,
            tick_rate,
            fps,
            first_frames,
        })
    }

    pub fn segments(&self) -> &[ClipSegment] {
        &self.segments
    }

    pub fn tick_rate(&self) -> f64 {
        self.tick_rate
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn frame_count(&self) -> usize {
        self.first_frames.last().copied().unwrap_or(0)
    }

    pub fn seconds(&self) -> f64 {
        self.frame_count() as f64 / f64::from(self.fps)
    }

    /// The video frames showing `segment`.
    pub fn segment_frames(&self, segment: usize) -> std::ops::Range<usize> {
        self.first_frames[segment]..self.first_frames[segment + 1]
    }

    pub fn frame(&self, index: usize) -> Option<ClipFrame> {
        if index >= self.frame_count() {
            return None;
        }
        let segment = self.first_frames.partition_point(|first| *first <= index) - 1;
        let offset = index - self.first_frames[segment];
        Some(ClipFrame {
            segment,
            tick: self.tick_in_segment(segment, offset as f64 / f64::from(self.fps)),
            is_cut: offset == 0,
        })
    }

    /// The moment of the demo shown `seconds` of video after `segment` starts.
    pub fn tick_in_segment(&self, segment: usize, seconds: f64) -> f64 {
        let shown = &self.segments[segment];
        (shown.start_tick + seconds * self.tick_rate * shown.speed).min(shown.end_tick)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start: f64, end: f64, speed: f64) -> ClipSegment {
        ClipSegment {
            player: PlayerId::canonical(Some(1), None),
            camera: ClipCamera::FirstPerson,
            start_tick: start,
            end_tick: end,
            speed,
        }
    }

    #[test]
    fn frames_step_through_the_demo_at_the_segment_speed() {
        let plan = ClipPlan::new(
            vec![segment(640.0, 704.0, 1.0), segment(700.0, 732.0, 0.5)],
            64.0,
            32,
        )
        .expect("plan");
        assert_eq!(plan.frame_count(), 64);
        assert_eq!(plan.seconds(), 2.0);
        assert_eq!(plan.segment_frames(1), 32..64);
        let frame = |index| plan.frame(index).expect("frame");
        assert_eq!((frame(0).tick, frame(0).is_cut), (640.0, true));
        assert_eq!((frame(1).tick, frame(1).is_cut), (642.0, false));
        assert_eq!((frame(32).tick, frame(32).segment), (700.0, 1));
        assert!(frame(32).is_cut);
        assert_eq!(frame(33).tick, 701.0);
        assert_eq!(plan.frame(64), None);
    }

    #[test]
    fn many_short_segments_do_not_drift_from_their_total_length() {
        let segments = vec![segment(0.0, 10.0, 1.0); 30];
        let plan = ClipPlan::new(segments, 64.0, 60).expect("plan");
        let exact = 30.0 * 10.0 / 64.0 * 60.0;
        assert!((plan.frame_count() as f64 - exact).abs() <= 1.0);
    }

    #[test]
    fn impossible_plans_are_refused() {
        assert!(ClipPlan::new(vec![], 64.0, 60).is_err());
        assert!(ClipPlan::new(vec![segment(10.0, 10.0, 1.0)], 64.0, 60).is_err());
        assert!(ClipPlan::new(vec![segment(0.0, 64.0, 0.0)], 64.0, 60).is_err());
        assert!(ClipPlan::new(vec![segment(0.0, f64::NAN, 1.0)], 64.0, 60).is_err());
        assert!(ClipPlan::new(vec![segment(0.0, 64.0, 1.0)], 64.0, 0).is_err());
        assert!(ClipPlan::new(vec![segment(0.0, 64.0 * 601.0, 1.0)], 64.0, 60).is_err());
    }

    #[test]
    fn malformed_plan_inputs_return_invalid_plan_err() {
        let cases: &[(&str, Vec<ClipSegment>, f64, u32)] = &[
            ("empty segments", vec![], 64.0, 60),
            ("equal ticks", vec![segment(100.0, 100.0, 1.0)], 64.0, 60),
            ("inverted ticks", vec![segment(200.0, 100.0, 1.0)], 64.0, 60),
            (
                "nan start tick",
                vec![segment(f64::NAN, 64.0, 1.0)],
                64.0,
                60,
            ),
            (
                "inf end tick",
                vec![segment(0.0, f64::INFINITY, 1.0)],
                64.0,
                60,
            ),
            (
                "neg inf start",
                vec![segment(f64::NEG_INFINITY, 64.0, 1.0)],
                64.0,
                60,
            ),
            ("zero tick rate", vec![segment(0.0, 64.0, 1.0)], 0.0, 60),
            (
                "negative tick rate",
                vec![segment(0.0, 64.0, 1.0)],
                -64.0,
                60,
            ),
            ("nan tick rate", vec![segment(0.0, 64.0, 1.0)], f64::NAN, 60),
            (
                "inf tick rate",
                vec![segment(0.0, 64.0, 1.0)],
                f64::INFINITY,
                60,
            ),
            (
                "neg inf tick rate",
                vec![segment(0.0, 64.0, 1.0)],
                f64::NEG_INFINITY,
                60,
            ),
            ("zero fps", vec![segment(0.0, 64.0, 1.0)], 64.0, 0),
            ("fps above max", vec![segment(0.0, 64.0, 1.0)], 64.0, 241),
            ("fps u32 max", vec![segment(0.0, 64.0, 1.0)], 64.0, u32::MAX),
            ("zero speed", vec![segment(0.0, 64.0, 0.0)], 64.0, 60),
            ("negative speed", vec![segment(0.0, 64.0, -1.0)], 64.0, 60),
            (
                "speed below min",
                vec![segment(0.0, 64.0, MIN_SPEED - 0.01)],
                64.0,
                60,
            ),
            (
                "speed above max",
                vec![segment(0.0, 64.0, MAX_SPEED + 0.01)],
                64.0,
                60,
            ),
            ("nan speed", vec![segment(0.0, 64.0, f64::NAN)], 64.0, 60),
            (
                "inf speed",
                vec![segment(0.0, 64.0, f64::INFINITY)],
                64.0,
                60,
            ),
            (
                "span overflows finite seconds",
                vec![segment(-f64::MAX, f64::MAX, 1.0)],
                64.0,
                60,
            ),
        ];
        for (label, segments, tick_rate, fps) in cases {
            let err = ClipPlan::new(segments.clone(), *tick_rate, *fps)
                .expect_err(&format!("expected Err for {label}"));
            assert!(
                matches!(err, ClipError::InvalidPlan(_)),
                "{label}: unexpected {err:?}"
            );
        }
    }

    #[test]
    fn extreme_durations_return_err_without_overflow_panic() {
        let cases: &[(&str, Vec<ClipSegment>, f64, u32)] = &[
            (
                "multi-segment end_tick 1e20",
                vec![segment(0.0, 1e20, 1.0), segment(0.0, 1e20, 1.0)],
                64.0,
                60,
            ),
            (
                "single segment end_tick f64::MAX",
                vec![segment(0.0, f64::MAX, 1.0)],
                64.0,
                60,
            ),
            (
                "multi-segment end_tick f64::MAX",
                vec![segment(0.0, f64::MAX, 1.0), segment(0.0, f64::MAX, 1.0)],
                64.0,
                60,
            ),
            (
                "tiny valid speed pushes duration past MAX_CLIP_SECONDS",
                vec![segment(0.0, 64.0 * 61.0, MIN_SPEED)],
                64.0,
                60,
            ),
        ];
        for (label, segments, tick_rate, fps) in cases {
            let err = ClipPlan::new(segments.clone(), *tick_rate, *fps)
                .expect_err(&format!("expected Err for {label}"));
            assert!(
                matches!(err, ClipError::InvalidPlan(_)),
                "{label}: unexpected {err:?}"
            );
        }
    }
}
