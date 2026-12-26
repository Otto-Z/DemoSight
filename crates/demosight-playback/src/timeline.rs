//! Pure timeline projection, coordinate mapping, hit testing and drag preview.
//! Does not depend on UI or renderer types.

use demosight_domain::{DemoEvent, EventKind, RoundInfo, Tick};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimelineMarkerKind {
    Kill,
    BombPlant,
    BombDefuse,
    Grenade,
    Smoke,
    Fire,
    BombExplode,
}

impl TimelineMarkerKind {
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Kill => "✕",
            Self::BombPlant => "◈",
            Self::BombDefuse => "✚",
            Self::Grenade => "●",
            Self::Smoke => "☁",
            Self::Fire => "▲",
            Self::BombExplode => "✹",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Kill => "击杀",
            Self::BombPlant => "下包",
            Self::BombDefuse => "拆包",
            Self::Grenade => "投掷物",
            Self::Smoke => "烟雾",
            Self::Fire => "燃烧",
            Self::BombExplode => "炸弹爆炸",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineRound {
    pub number: i32,
    pub start_tick: i32,
    pub end_tick: i32,
    pub winner_team: demosight_domain::Team,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineMarker {
    pub event_index: usize,
    pub tick: i32,
    pub kind: TimelineMarkerKind,
    pub label: String,
    pub description: String,
    pub round: Option<i32>,
    /// Higher priority wins when two markers overlap at the same pixel.
    pub priority: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TimelineModel {
    pub first_tick: i32,
    pub last_tick: i32,
    pub rounds: Vec<TimelineRound>,
    /// Sorted by (tick, priority desc, event_index).
    pub markers: Vec<TimelineMarker>,
}

impl TimelineModel {
    pub fn span(&self) -> f32 {
        (self.last_tick - self.first_tick).max(1) as f32
    }

    /// Map a tick to normalized pixel x within [left, left + width], safely clamped.
    pub fn tick_to_x(&self, tick: f64, left: f32, width: f32) -> f32 {
        if !tick.is_finite() || !left.is_finite() || !width.is_finite() || width <= 0.0 {
            return left.max(0.0);
        }
        let t = (tick - self.first_tick as f64) / self.span() as f64;
        left + width * t.clamp(0.0, 1.0) as f32
    }

    /// Map a pixel x within [left, left + width] to a fractional tick in the demo range.
    pub fn x_to_tick(&self, x: f32, left: f32, width: f32) -> f64 {
        if !x.is_finite() || !left.is_finite() || !width.is_finite() || width <= 0.0 {
            return self.first_tick as f64;
        }
        let t = ((x - left) / width).clamp(0.0, 1.0) as f64;
        self.first_tick as f64 + t * self.span() as f64
    }

    /// Find the nearest marker within a small pixel hit radius. Higher priority wins ties.
    pub fn hit_test_marker(
        &self,
        x: f32,
        left: f32,
        width: f32,
        hit_radius_px: f32,
    ) -> Option<&TimelineMarker> {
        if !x.is_finite() || !left.is_finite() || !width.is_finite() || width <= 0.0 {
            return None;
        }
        let radius = hit_radius_px.abs().max(1.0);
        let mut best: Option<(&TimelineMarker, f32)> = None;
        for marker in &self.markers {
            let distance = (self.tick_to_x(marker.tick as f64, left, width) - x).abs();
            if distance > radius {
                continue;
            }
            match best {
                None => best = Some((marker, distance)),
                Some((current, current_distance)) => {
                    if distance + 0.001 < current_distance
                        || ((distance - current_distance).abs() <= 0.001
                            && marker.priority > current.priority)
                    {
                        best = Some((marker, distance));
                    }
                }
            }
        }
        best.map(|(marker, _)| marker)
    }

    /// A drag preview is deterministic and never mutates the model.
    pub fn drag_preview_tick(&self, x: f32, left: f32, width: f32) -> f64 {
        self.x_to_tick(x, left, width)
    }
}

pub fn marker_kind(kind: EventKind) -> Option<TimelineMarkerKind> {
    match kind {
        EventKind::Kill => Some(TimelineMarkerKind::Kill),
        EventKind::BombPlantStart | EventKind::BombPlanted => Some(TimelineMarkerKind::BombPlant),
        EventKind::BombDefuse => Some(TimelineMarkerKind::BombDefuse),
        EventKind::GrenadeThrow | EventKind::GrenadeDetonate => Some(TimelineMarkerKind::Grenade),
        EventKind::SmokeStart => Some(TimelineMarkerKind::Smoke),
        EventKind::FireStart => Some(TimelineMarkerKind::Fire),
        EventKind::BombExplode => Some(TimelineMarkerKind::BombExplode),
        _ => None,
    }
}

fn marker_priority(kind: TimelineMarkerKind) -> u8 {
    match kind {
        TimelineMarkerKind::Kill => 7,
        TimelineMarkerKind::BombDefuse => 6,
        TimelineMarkerKind::BombPlant => 5,
        TimelineMarkerKind::BombExplode => 4,
        TimelineMarkerKind::Grenade => 3,
        TimelineMarkerKind::Smoke => 2,
        TimelineMarkerKind::Fire => 1,
    }
}

/// Project A1 event/round projections into a pure timeline model. No event deduplication or
/// parsing logic is repeated here.
pub fn build_timeline(
    rounds: &[RoundInfo],
    events: &[DemoEvent],
    first: Tick,
    last: Tick,
) -> TimelineModel {
    let first_tick = first.0.min(last.0);
    let last_tick = last.0.max(first.0);
    let rounds = rounds
        .iter()
        .map(|round| TimelineRound {
            number: round.number,
            start_tick: round.first_tick().0.clamp(first_tick, last_tick),
            end_tick: round
                .official_end_tick
                .unwrap_or(round.end_tick)
                .0
                .clamp(first_tick, last_tick),
            winner_team: round.winner_team,
        })
        .collect();
    let mut markers: Vec<TimelineMarker> = events
        .iter()
        .enumerate()
        .filter_map(|(event_index, event)| {
            let kind = marker_kind(event.kind)?;
            Some(TimelineMarker {
                event_index,
                tick: event.tick.0.clamp(first_tick, last_tick),
                kind,
                label: kind.label().to_string(),
                description: event.description.clone(),
                round: event.round,
                priority: marker_priority(kind),
            })
        })
        .collect();
    markers.sort_by(|a, b| {
        a.tick
            .cmp(&b.tick)
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.event_index.cmp(&b.event_index))
    });
    TimelineModel {
        first_tick,
        last_tick,
        rounds,
        markers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{DemoEvent, EventKind, RoundInfo, Team, Tick};

    fn event(tick: i32, kind: EventKind, description: &str) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind,
            description: description.to_string(),
            ..DemoEvent::default()
        }
    }

    #[test]
    fn timeline_projects_rounds_and_all_required_marker_kinds() {
        let rounds = vec![RoundInfo {
            number: 1,
            start_tick: Some(Tick(100)),
            freeze_end_tick: Some(Tick(120)),
            end_tick: Tick(500),
            official_end_tick: Some(Tick(520)),
            winner_team: Team::CounterTerrorist,
            reason: "eliminated".into(),
            is_knife_round: false,
        }];
        let events = vec![
            event(150, EventKind::Kill, "kill"),
            event(160, EventKind::BombPlanted, "plant"),
            event(170, EventKind::BombDefuse, "defuse"),
            event(180, EventKind::GrenadeThrow, "grenade"),
            event(190, EventKind::SmokeStart, "smoke"),
            event(200, EventKind::FireStart, "fire"),
            event(210, EventKind::Shot, "ignored"),
        ];
        let model = build_timeline(&rounds, &events, Tick(0), Tick(1000));
        assert_eq!(model.rounds.len(), 1);
        assert_eq!(model.rounds[0].start_tick, 100);
        assert_eq!(model.rounds[0].end_tick, 520);
        assert_eq!(model.markers.len(), 6);
        assert_eq!(model.markers[0].kind, TimelineMarkerKind::Kill);
        assert_eq!(model.markers[1].kind, TimelineMarkerKind::BombPlant);
        assert_eq!(model.markers[2].kind, TimelineMarkerKind::BombDefuse);
        assert_eq!(model.markers[3].kind, TimelineMarkerKind::Grenade);
        assert_eq!(model.markers[4].kind, TimelineMarkerKind::Smoke);
        assert_eq!(model.markers[5].kind, TimelineMarkerKind::Fire);
        assert_eq!(model.markers[0].description, "kill");
    }

    #[test]
    fn coordinate_roundtrip_clamps_and_zero_width_is_safe() {
        let model = build_timeline(&[], &[], Tick(100), Tick(500));
        assert_eq!(model.tick_to_x(100.0, 10.0, 400.0), 10.0);
        assert_eq!(model.tick_to_x(500.0, 10.0, 400.0), 410.0);
        assert!((model.x_to_tick(210.0, 10.0, 400.0) - 300.0).abs() < 1e-5);
        assert_eq!(model.x_to_tick(-100.0, 10.0, 400.0), 100.0);
        assert_eq!(model.x_to_tick(9999.0, 10.0, 400.0), 500.0);
        assert_eq!(model.x_to_tick(42.0, 10.0, 0.0), 100.0);
        assert_eq!(model.tick_to_x(f64::NAN, 10.0, 400.0), 10.0);
    }

    #[test]
    fn drag_preview_returns_fractional_tick_without_mutating_model() {
        let model = build_timeline(&[], &[], Tick(0), Tick(1000));
        let preview = model.drag_preview_tick(123.5, 0.0, 1000.0);
        assert!((preview - 123.5).abs() < 1e-4);
        assert_eq!(model.first_tick, 0);
        assert_eq!(model.last_tick, 1000);
    }

    #[test]
    fn nearest_marker_and_priority_on_overlap() {
        let events = vec![
            event(500, EventKind::FireStart, "fire"),
            event(500, EventKind::Kill, "kill"),
        ];
        let model = build_timeline(&[], &events, Tick(0), Tick(1000));
        let hit = model.hit_test_marker(500.0, 0.0, 1000.0, 8.0).unwrap();
        assert_eq!(hit.kind, TimelineMarkerKind::Kill);
        assert_eq!(hit.description, "kill");
        assert!(model.hit_test_marker(100.0, 0.0, 1000.0, 2.0).is_none());
    }
}
