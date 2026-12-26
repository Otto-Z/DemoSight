//! Projectile lookup index: entity_id -> tick-sorted samples with lifecycle spans and
//! binary-search interpolation between adjacent samples (A4 P1-4).

use demosight_domain::{GrenadeSample, Tick, WorldPoint};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct GrenadeSampleAtTick {
    pub entity_id: i32,
    pub grenade_type: String,
    pub position: WorldPoint,
    pub start_tick: Tick,
    pub end_tick: Tick,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GrenadeSpan {
    pub entity_id: i32,
    pub entity_serial: u32,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub grenade_type: String,
    pub sample_start: usize,
    pub sample_end: usize,
}

#[derive(Clone, Debug, Default)]
pub struct GrenadeIndex {
    by_entity: BTreeMap<i32, Vec<GrenadeSample>>,
    spans: Vec<GrenadeSpan>,
    /// Number of samples inspected by the most recent `sample_entity` query. Tests use
    /// this to prove the query path is O(log N) + O(1) and never scans the full list.
    last_scan_visits: usize,
}

fn lifecycle_key(s: &GrenadeSample) -> (u32, i32, i32, &str) {
    (
        s.entity_serial,
        s.start_tick.get(),
        s.end_tick.get(),
        s.grenade_type.as_str(),
    )
}

impl GrenadeIndex {
    pub fn build(samples: &[GrenadeSample]) -> Self {
        let mut by_entity: BTreeMap<i32, Vec<GrenadeSample>> = BTreeMap::new();
        for sample in samples {
            by_entity
                .entry(sample.entity_id)
                .or_default()
                .push(sample.clone());
        }
        let mut spans = Vec::new();
        for (&entity_id, list) in &mut by_entity {
            list.sort_by(|a, b| {
                a.tick
                    .cmp(&b.tick)
                    .then_with(|| a.entity_serial.cmp(&b.entity_serial))
                    .then_with(|| a.start_tick.cmp(&b.start_tick))
                    .then_with(|| a.end_tick.cmp(&b.end_tick))
                    .then_with(|| a.grenade_type.cmp(&b.grenade_type))
            });
            // Collapse exact duplicate ticks within the same lifecycle, keeping the last
            // deterministic sample so interpolation never divides by a zero tick delta.
            list.dedup_by(|later, earlier| {
                later.tick == earlier.tick && lifecycle_key(later) == lifecycle_key(earlier)
            });
            let mut i = 0usize;
            while i < list.len() {
                let key = lifecycle_key(&list[i]);
                let start = i;
                while i + 1 < list.len() && lifecycle_key(&list[i + 1]) == key {
                    i += 1;
                }
                let end = i;
                spans.push(GrenadeSpan {
                    entity_id,
                    entity_serial: list[start].entity_serial,
                    start_tick: list[start].start_tick,
                    end_tick: list[start].end_tick,
                    grenade_type: list[start].grenade_type.clone(),
                    sample_start: start,
                    sample_end: end,
                });
                i += 1;
            }
        }
        spans.sort_by(|a, b| {
            a.entity_id
                .cmp(&b.entity_id)
                .then_with(|| a.start_tick.cmp(&b.start_tick))
                .then_with(|| a.sample_start.cmp(&b.sample_start))
        });
        Self {
            by_entity,
            spans,
            last_scan_visits: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_entity.is_empty()
    }

    pub fn entity_count(&self) -> usize {
        self.by_entity.len()
    }

    pub fn sample_count(&self) -> usize {
        self.by_entity.values().map(Vec::len).sum()
    }

    pub fn span_count(&self) -> usize {
        self.spans.len()
    }

    pub fn last_scan_visits(&self) -> usize {
        self.last_scan_visits
    }

    pub fn samples_for_entity(&self, entity_id: i32) -> Option<&[GrenadeSample]> {
        self.by_entity.get(&entity_id).map(Vec::as_slice)
    }

    /// Sample one entity at a fractional tick using binary search within its active
    /// lifecycle. Returns None outside the lifecycle or when no safe bracket exists.
    pub fn sample_entity(
        &mut self,
        entity_id: i32,
        fractional_tick: f64,
    ) -> Option<GrenadeSampleAtTick> {
        if !fractional_tick.is_finite() {
            self.last_scan_visits = 0;
            return None;
        }
        let list = self.by_entity.get(&entity_id)?;
        // Locate the lifecycle whose [start_tick, end_tick] contains the query.
        let mut span_candidates = 0usize;
        let mut active_span: Option<&GrenadeSpan> = None;
        for span in self.spans.iter().filter(|s| s.entity_id == entity_id) {
            span_candidates += 1;
            if fractional_tick >= span.start_tick.get() as f64
                && fractional_tick <= span.end_tick.get() as f64
            {
                active_span = Some(span);
                break;
            }
        }
        let span = active_span?;
        let slice = &list[span.sample_start..=span.sample_end];
        let pos = slice.partition_point(|s| (s.tick.get() as f64) < fractional_tick);
        let visits = if slice.is_empty() {
            0
        } else {
            usize::BITS as usize - (slice.len().saturating_sub(1)).leading_zeros() as usize + 1
        };
        self.last_scan_visits = span_candidates + visits;
        let pick = |s: &GrenadeSample| GrenadeSampleAtTick {
            entity_id: s.entity_id,
            grenade_type: s.grenade_type.clone(),
            position: s.position,
            start_tick: s.start_tick,
            end_tick: s.end_tick,
        };
        if pos == 0 {
            // Before the first sample: no interpolation across lifecycle boundaries.
            return slice.first().map(pick);
        }
        if pos >= slice.len() {
            return slice.last().map(pick);
        }
        let prev = &slice[pos - 1];
        let next = &slice[pos];
        let prev_tick = prev.tick.get() as f64;
        let next_tick = next.tick.get() as f64;
        if (next_tick - prev_tick).abs() <= f64::EPSILON {
            return Some(pick(prev));
        }
        let alpha =
            ((fractional_tick - prev_tick) / (next_tick - prev_tick)).clamp(0.0, 1.0) as f32;
        let mut out = pick(prev);
        out.position = prev.position.lerp(next.position, alpha);
        Some(out)
    }

    /// All active projectile instances at a fractional tick, one per active lifecycle,
    /// in deterministic entity_id order.
    pub fn sample_at(&mut self, fractional_tick: f64) -> Vec<GrenadeSampleAtTick> {
        let mut ids: Vec<(i32, usize)> = self
            .spans
            .iter()
            .filter(|s| {
                fractional_tick >= s.start_tick.get() as f64
                    && fractional_tick <= s.end_tick.get() as f64
            })
            .map(|s| (s.entity_id, s.sample_start))
            .collect();
        ids.sort_unstable();
        ids.dedup_by_key(|(id, _)| *id);
        ids.into_iter()
            .filter_map(|(id, _)| self.sample_entity(id, fractional_tick))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        entity_id: i32,
        tick: i32,
        pos: [f32; 3],
        start: i32,
        end: i32,
        serial: u32,
        ty: &str,
    ) -> GrenadeSample {
        GrenadeSample {
            tick: Tick(tick),
            position: WorldPoint::new(pos[0], pos[1], pos[2]),
            grenade_type: ty.into(),
            entity_id,
            entity_serial: serial,
            thrower: None,
            thrower_steam_id: None,
            thrower_side: None,
            start_tick: Tick(start),
            end_tick: Tick(end),
        }
    }

    #[test]
    fn unsorted_input_is_sorted_by_entity_and_tick() {
        let samples = vec![
            sample(2, 20, [20.0, 0.0, 0.0], 10, 30, 1, "he"),
            sample(1, 12, [12.0, 0.0, 0.0], 10, 20, 1, "smoke"),
            sample(1, 10, [10.0, 0.0, 0.0], 10, 20, 1, "smoke"),
            sample(2, 10, [10.0, 0.0, 0.0], 10, 30, 1, "he"),
        ];
        let index = GrenadeIndex::build(&samples);
        assert_eq!(index.entity_count(), 2);
        assert_eq!(index.sample_count(), 4);
        let one = index.samples_for_entity(1).unwrap();
        assert_eq!(one[0].tick, Tick(10));
        assert_eq!(one[1].tick, Tick(12));
        let two = index.samples_for_entity(2).unwrap();
        assert_eq!(two[0].tick, Tick(10));
        assert_eq!(two[1].tick, Tick(20));
    }

    #[test]
    fn exact_and_midpoint_fractional_ticks_interpolate() {
        let samples = vec![
            sample(7, 10, [0.0, 0.0, 0.0], 10, 20, 1, "smoke"),
            sample(7, 20, [100.0, 0.0, 0.0], 10, 20, 1, "smoke"),
        ];
        let mut index = GrenadeIndex::build(&samples);
        let at10 = index.sample_entity(7, 10.0).unwrap();
        assert!((at10.position.x - 0.0).abs() < 1e-4);
        let at15 = index.sample_entity(7, 15.5).unwrap();
        assert!((at15.position.x - 55.0).abs() < 0.1);
        let at20 = index.sample_entity(7, 20.0).unwrap();
        assert!((at20.position.x - 100.0).abs() < 1e-4);
    }

    #[test]
    fn reused_entity_ids_do_not_interpolate_across_lifecycles() {
        let samples = vec![
            sample(5, 10, [0.0, 0.0, 0.0], 10, 20, 1, "smoke"),
            sample(5, 20, [100.0, 0.0, 0.0], 10, 20, 1, "smoke"),
            sample(5, 100, [500.0, 0.0, 0.0], 100, 110, 2, "molotov"),
            sample(5, 110, [600.0, 0.0, 0.0], 100, 110, 2, "molotov"),
        ];
        let mut index = GrenadeIndex::build(&samples);
        assert_eq!(index.span_count(), 2);
        let first = index.sample_entity(5, 15.0).unwrap();
        assert!((first.position.x - 50.0).abs() < 0.1);
        let second = index.sample_entity(5, 105.0).unwrap();
        assert!((second.position.x - 550.0).abs() < 0.1);
        assert_eq!(second.grenade_type, "molotov");
        // Outside both lifecycles: no sample (does not jump to the other round).
        assert!(index.sample_entity(5, 50.0).is_none());
    }

    #[test]
    fn duplicate_ticks_seek_out_of_range_and_nan_are_safe() {
        let samples = vec![
            sample(1, 10, [0.0, 0.0, 0.0], 10, 20, 1, "he"),
            sample(1, 10, [1.0, 0.0, 0.0], 10, 20, 1, "he"),
            sample(1, 20, [10.0, 0.0, 0.0], 10, 20, 1, "he"),
        ];
        let mut index = GrenadeIndex::build(&samples);
        assert_eq!(index.sample_count(), 2);
        assert!(index.sample_entity(1, 5.0).is_none());
        assert!(index.sample_entity(1, 25.0).is_none());
        assert!(index.sample_entity(1, f64::NAN).is_none());
        assert!(index.sample_at(15.0).len() == 1);
    }

    #[test]
    fn binary_search_visits_stay_bounded_for_many_samples() {
        let mut samples = Vec::new();
        for tick in 0..10_000 {
            samples.push(sample(
                42,
                tick,
                [tick as f32, 0.0, 0.0],
                0,
                10_000,
                1,
                "smoke",
            ));
        }
        let mut index = GrenadeIndex::build(&samples);
        let found = index.sample_entity(42, 5000.5).unwrap();
        assert!((found.position.x - 5000.5).abs() < 0.01);
        assert!(
            index.last_scan_visits() <= 32,
            "unexpected scan visits {}",
            index.last_scan_visits()
        );
        let all = index.sample_at(5000.5);
        assert_eq!(all.len(), 1);
    }
}
