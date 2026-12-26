//! Incremental audio cue cursor (A4): demo events are converted to tick-sorted cues once;
//! each frame advances a monotonic cursor instead of rebuilding the full event list.

use demosight_audio::CueKind;
use demosight_domain::{DemoEvent, EventKind};

pub fn cue_kind_for_event(kind: EventKind) -> Option<CueKind> {
    match kind {
        EventKind::Kill => Some(CueKind::Kill),
        EventKind::Shot => Some(CueKind::Shot),
        EventKind::BombPlanted
        | EventKind::BombPickup
        | EventKind::BombDefuse
        | EventKind::BombDrop => Some(CueKind::Bomb),
        EventKind::BombExplode => Some(CueKind::Explosion),
        EventKind::SmokeStart | EventKind::SmokeEnd => Some(CueKind::Smoke),
        EventKind::FireStart | EventKind::FireEnd => Some(CueKind::Fire),
        EventKind::GrenadeThrow | EventKind::GrenadeDetonate => Some(CueKind::Grenade),
        EventKind::RoundStart | EventKind::RoundEnd => Some(CueKind::Round),
        _ => None,
    }
}

#[derive(Clone, Debug, Default)]
pub struct AudioCueCursor {
    events: Vec<(i32, CueKind)>,
    next_index: usize,
    last_tick: Option<i32>,
}

impl AudioCueCursor {
    pub fn build(events: &[DemoEvent]) -> Self {
        let mut cues: Vec<(i32, CueKind)> = events
            .iter()
            .filter_map(|e| cue_kind_for_event(e.kind).map(|k| (e.tick.get(), k)))
            .collect();
        cues.sort_by_key(|(tick, _)| *tick);
        Self {
            events: cues,
            next_index: 0,
            last_tick: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn reset(&mut self) {
        self.next_index = 0;
        self.last_tick = None;
    }

    pub fn last_tick(&self) -> Option<i32> {
        self.last_tick
    }

    /// Advance to `tick`, appending cues in `(old, tick]` for a normal forward step (at
    /// most 256 ticks). First call, backward seek, and large jumps use the original
    /// `(tick - 8, tick]` window and reposition via `partition_point` (O(log N)).
    pub fn advance(&mut self, tick: i32, scratch: &mut Vec<(i32, CueKind)>) {
        scratch.clear();
        let Some(old) = self.last_tick else {
            self.reset_window(tick, scratch);
            self.last_tick = Some(tick);
            return;
        };
        if tick > old && tick - old <= 256 {
            while self.next_index < self.events.len() && self.events[self.next_index].0 <= tick {
                if self.events[self.next_index].0 > old {
                    scratch.push(self.events[self.next_index]);
                }
                self.next_index += 1;
            }
        } else if tick > old {
            // Large forward jump: reset to the 8-tick window without scanning every event.
            self.reset_window(tick, scratch);
        } else if tick < old {
            self.reset_window(tick, scratch);
        } else {
            // Same tick: nothing new to emit.
        }
        self.last_tick = Some(tick);
    }

    fn reset_window(&mut self, tick: i32, scratch: &mut Vec<(i32, CueKind)>) {
        let low = tick.saturating_sub(8);
        self.next_index = self.events.partition_point(|(et, _)| *et <= low);
        let start = self.next_index;
        while self.next_index < self.events.len() && self.events[self.next_index].0 <= tick {
            scratch.push(self.events[self.next_index]);
            self.next_index += 1;
        }
        if scratch.is_empty() && start < self.events.len() {
            // Keep the cursor anchored at the first event after the window.
            self.next_index = self.events.partition_point(|(et, _)| *et <= tick);
        }
    }

    pub fn events(&self) -> &[(i32, CueKind)] {
        &self.events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{DemoEvent, Tick};

    fn event(tick: i32, kind: EventKind) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind,
            ..DemoEvent::default()
        }
    }

    #[test]
    fn event_mapping_matches_audio_engine_semantics() {
        assert_eq!(cue_kind_for_event(EventKind::Kill), Some(CueKind::Kill));
        assert_eq!(cue_kind_for_event(EventKind::Shot), Some(CueKind::Shot));
        assert_eq!(
            cue_kind_for_event(EventKind::BombPlanted),
            Some(CueKind::Bomb)
        );
        assert_eq!(
            cue_kind_for_event(EventKind::BombExplode),
            Some(CueKind::Explosion)
        );
        assert_eq!(
            cue_kind_for_event(EventKind::SmokeEnd),
            Some(CueKind::Smoke)
        );
        assert_eq!(cue_kind_for_event(EventKind::Damage), None);
    }

    #[test]
    fn continuous_playback_emits_each_cue_once() {
        let events = vec![
            event(10, EventKind::Kill),
            event(12, EventKind::Shot),
            event(20, EventKind::SmokeStart),
        ];
        let mut cursor = AudioCueCursor::build(&events);
        let mut scratch = Vec::new();
        cursor.advance(9, &mut scratch);
        assert!(scratch.is_empty());
        cursor.advance(10, &mut scratch);
        assert_eq!(scratch.len(), 1);
        cursor.advance(12, &mut scratch);
        assert_eq!(scratch.len(), 1);
        cursor.advance(19, &mut scratch);
        assert!(scratch.is_empty());
        cursor.advance(25, &mut scratch);
        assert_eq!(scratch.len(), 1);
        assert_eq!(scratch[0].0, 20);
        cursor.advance(26, &mut scratch);
        assert!(scratch.is_empty());
    }

    #[test]
    fn fast_forward_crosses_multiple_ticks() {
        let events = vec![
            event(1, EventKind::Kill),
            event(4, EventKind::Shot),
            event(8, EventKind::Shot),
            event(12, EventKind::Kill),
        ];
        let mut cursor = AudioCueCursor::build(&events);
        let mut scratch = Vec::new();
        cursor.advance(0, &mut scratch);
        assert!(scratch.is_empty());
        cursor.advance(10, &mut scratch);
        assert_eq!(
            scratch.iter().map(|c| c.0).collect::<Vec<_>>(),
            vec![1, 4, 8]
        );
        cursor.advance(20, &mut scratch);
        assert_eq!(scratch.iter().map(|c| c.0).collect::<Vec<_>>(), vec![12]);
    }

    #[test]
    fn backward_and_large_jumps_use_eight_tick_window() {
        let events = vec![
            event(5, EventKind::Kill),
            event(8, EventKind::Shot),
            event(9, EventKind::Shot),
            event(10, EventKind::Shot),
            event(500, EventKind::Kill),
            event(505, EventKind::Kill),
            event(520, EventKind::Kill),
        ];
        let mut cursor = AudioCueCursor::build(&events);
        let mut scratch = Vec::new();
        cursor.advance(10, &mut scratch);
        // First frame: window (2, 10] = ticks 5, 8, 9, 10.
        assert_eq!(
            scratch.iter().map(|c| c.0).collect::<Vec<_>>(),
            vec![5, 8, 9, 10]
        );
        cursor.advance(5, &mut scratch);
        // Backward: window (-3, 5] = tick 5 only.
        assert_eq!(scratch.iter().map(|c| c.0).collect::<Vec<_>>(), vec![5]);
        cursor.advance(510, &mut scratch);
        // Large forward jump: window (502, 510] = ticks 505 only (not 500).
        assert_eq!(scratch.iter().map(|c| c.0).collect::<Vec<_>>(), vec![505]);
        cursor.advance(525, &mut scratch);
        assert_eq!(scratch.iter().map(|c| c.0).collect::<Vec<_>>(), vec![520]);
    }

    #[test]
    fn reset_restores_first_frame_semantics() {
        let events = vec![event(100, EventKind::Kill), event(102, EventKind::Shot)];
        let mut cursor = AudioCueCursor::build(&events);
        let mut scratch = Vec::new();
        cursor.advance(200, &mut scratch);
        assert!(scratch.is_empty());
        cursor.reset();
        assert_eq!(cursor.last_tick(), None);
        cursor.advance(102, &mut scratch);
        assert_eq!(
            scratch.iter().map(|c| c.0).collect::<Vec<_>>(),
            vec![100, 102]
        );
    }

    #[test]
    fn hundred_thousand_events_advance_without_full_rescan() {
        let mut events = Vec::with_capacity(100_000);
        for i in 0..100_000 {
            events.push(event(
                i,
                if i % 2 == 0 {
                    EventKind::Shot
                } else {
                    EventKind::Kill
                },
            ));
        }
        let mut cursor = AudioCueCursor::build(&events);
        assert_eq!(cursor.len(), 100_000);
        let mut scratch = Vec::with_capacity(512);
        cursor.advance(0, &mut scratch);
        let mut total = 0usize;
        for tick in 1..=10_000 {
            cursor.advance(tick, &mut scratch);
            total += scratch.len();
        }
        assert_eq!(total, 10_000);
        // The cursor's index must have advanced monotonically rather than resetting.
        assert!(cursor.next_index >= 10_000);
        assert!(scratch.capacity() >= 1);
    }
}
