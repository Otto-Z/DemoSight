//! Round-relative route sampling and two-demo alignment.
//!
//! All player positions/views come from `TickStore::players_at_fractional` after
//! `demosight_domain` time conversions; this module does not interpolate by hand.

use demosight_domain::{
    PlayerId, RoundInfo, Tick, ViewAngles, WorldPoint, seconds_to_tick, tick_to_seconds,
};

pub const DEFAULT_ROUTE_STEP_SECONDS: f64 = 0.05;
pub const MAX_ALIGNED_FRAMES: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteRole {
    Primary,
    Secondary,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteSample {
    pub tick: Tick,
    pub seconds_from_round_start: f64,
    pub position: Option<WorldPoint>,
    pub view: ViewAngles,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteTrack {
    pub role: RouteRole,
    pub map_name: String,
    pub player: PlayerId,
    pub player_name: String,
    pub round: i32,
    pub round_start_tick: Tick,
    pub tick_rate: f32,
    pub duration_seconds: f64,
    pub samples: Vec<RouteSample>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlignedRouteFrame {
    pub time_seconds: f64,
    pub primary: Option<RoutePose>,
    pub secondary: Option<RoutePose>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutePose {
    pub tick: f64,
    pub position: Option<WorldPoint>,
    pub view: ViewAngles,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteComparison {
    pub primary: RouteTrack,
    pub secondary: RouteTrack,
    pub step_seconds: f64,
    pub duration_seconds: f64,
    pub aligned: Vec<AlignedRouteFrame>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RouteCompareError {
    MapMismatch { primary: String, secondary: String },
    RoundMissing { role: RouteRole, round: i32 },
    PlayerMissing { role: RouteRole, player: PlayerId },
    InvalidStep,
}

#[derive(Clone, Copy)]
pub struct RouteSource<'a> {
    pub role: RouteRole,
    pub map_name: &'a str,
    pub tick_store: &'a demosight_demo::tickstore::TickStore,
    pub round: &'a RoundInfo,
    pub player: &'a PlayerId,
    pub player_name: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteOverlayRole {
    Primary,
    Secondary,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteOverlaySegment {
    pub role: RouteOverlayRole,
    pub from: WorldPoint,
    pub to: WorldPoint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteOverlayMarker {
    pub role: RouteOverlayRole,
    pub position: WorldPoint,
    pub view: ViewAngles,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RouteOverlay {
    pub segments: Vec<RouteOverlaySegment>,
    pub markers: Vec<RouteOverlayMarker>,
    pub source_time_seconds: f64,
    pub truncated: bool,
}

pub fn compare_routes(
    primary: RouteSource<'_>,
    secondary: RouteSource<'_>,
    step_seconds: f64,
) -> Result<RouteComparison, RouteCompareError> {
    if !step_seconds.is_finite() || step_seconds <= 0.0 {
        return Err(RouteCompareError::InvalidStep);
    }
    if primary.map_name != secondary.map_name {
        return Err(RouteCompareError::MapMismatch {
            primary: primary.map_name.to_string(),
            secondary: secondary.map_name.to_string(),
        });
    }
    if primary.round.number != secondary.round.number {
        return Err(RouteCompareError::RoundMissing {
            role: RouteRole::Secondary,
            round: primary.round.number,
        });
    }
    let primary_track = build_track(&primary)?;
    let secondary_track = build_track(&secondary)?;
    let duration_seconds = primary_track
        .duration_seconds
        .min(secondary_track.duration_seconds);
    let mut aligned = Vec::new();
    let mut index = 0usize;
    loop {
        let time_seconds = index as f64 * step_seconds;
        if time_seconds > duration_seconds + 1e-9 {
            break;
        }
        let primary_pose = pose_at(&primary, time_seconds, primary.round.first_tick());
        let secondary_pose = pose_at(&secondary, time_seconds, secondary.round.first_tick());
        aligned.push(AlignedRouteFrame {
            time_seconds,
            primary: Some(primary_pose),
            secondary: Some(secondary_pose),
        });
        index += 1;
        if aligned.len() >= MAX_ALIGNED_FRAMES {
            break;
        }
    }
    Ok(RouteComparison {
        primary: primary_track,
        secondary: secondary_track,
        step_seconds,
        duration_seconds,
        aligned,
    })
}

fn build_track(source: &RouteSource<'_>) -> Result<RouteTrack, RouteCompareError> {
    let store = source.tick_store;
    if store.player_index(source.player).is_none() {
        return Err(RouteCompareError::PlayerMissing {
            role: source.role,
            player: source.player.clone(),
        });
    }
    let start = source.round.first_tick();
    let end = source
        .round
        .official_end_tick
        .unwrap_or(source.round.end_tick);
    let start_tick = start.get().max(store.first_tick);
    let end_tick = end.get().min(store.last_tick);
    let tick_rate = store.tick_rate;
    let mut samples = Vec::new();
    if start_tick <= end_tick {
        for tick in start_tick..=end_tick {
            let state = store
                .players_at_exact(tick)
                .into_iter()
                .find(|s| &s.id == source.player);
            let (position, view, alive) = match state {
                Some(state) => (
                    state.alive.then_some(state.position).flatten(),
                    state.view,
                    state.alive,
                ),
                None => (None, ViewAngles::default(), false),
            };
            samples.push(RouteSample {
                tick: Tick(tick),
                seconds_from_round_start: tick_to_seconds(Tick(tick), start, tick_rate),
                position,
                view,
                alive,
            });
        }
    }
    let duration_seconds = samples
        .last()
        .map(|s| s.seconds_from_round_start)
        .unwrap_or(0.0);
    Ok(RouteTrack {
        role: source.role,
        map_name: source.map_name.to_string(),
        player: source.player.clone(),
        player_name: source.player_name.to_string(),
        round: source.round.number,
        round_start_tick: start,
        tick_rate,
        duration_seconds,
        samples,
    })
}

fn pose_at(source: &RouteSource<'_>, time_seconds: f64, round_start: Tick) -> RoutePose {
    let tick_f = seconds_to_tick(time_seconds, round_start, source.tick_store.tick_rate).clamp(
        source.tick_store.first_tick as f64,
        source.tick_store.last_tick as f64,
    );
    let state = source
        .tick_store
        .players_at_fractional(tick_f)
        .into_iter()
        .find(|s| &s.id == source.player);
    match state {
        Some(state) => RoutePose {
            tick: tick_f,
            position: state.alive.then_some(state.position).flatten(),
            view: state.view,
            alive: state.alive,
        },
        None => RoutePose {
            tick: tick_f,
            position: None,
            view: ViewAngles::default(),
            alive: false,
        },
    }
}

pub fn overlay_from_comparison(comparison: &RouteComparison, time_seconds: f64) -> RouteOverlay {
    let mut overlay = RouteOverlay {
        source_time_seconds: time_seconds,
        ..RouteOverlay::default()
    };
    append_track_overlay(
        &mut overlay,
        &comparison.primary.samples,
        RouteOverlayRole::Primary,
    );
    append_track_overlay(
        &mut overlay,
        &comparison.secondary.samples,
        RouteOverlayRole::Secondary,
    );
    if let Some(frame) = comparison.aligned.iter().min_by(|a, b| {
        (a.time_seconds - time_seconds)
            .abs()
            .partial_cmp(&(b.time_seconds - time_seconds).abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        if let Some(pose) = &frame.primary
            && let Some(position) = pose.position
        {
            overlay.markers.push(RouteOverlayMarker {
                role: RouteOverlayRole::Primary,
                position,
                view: pose.view,
                alive: pose.alive,
            });
        }
        if let Some(pose) = &frame.secondary
            && let Some(position) = pose.position
        {
            overlay.markers.push(RouteOverlayMarker {
                role: RouteOverlayRole::Secondary,
                position,
                view: pose.view,
                alive: pose.alive,
            });
        }
    }
    overlay
}

fn append_track_overlay(
    overlay: &mut RouteOverlay,
    samples: &[RouteSample],
    role: RouteOverlayRole,
) {
    let mut previous: Option<WorldPoint> = None;
    for sample in samples {
        match sample.position {
            Some(position) => {
                if let Some(from) = previous {
                    if overlay.segments.len() < 4096 {
                        overlay.segments.push(RouteOverlaySegment {
                            role,
                            from,
                            to: position,
                        });
                    } else {
                        overlay.truncated = true;
                    }
                }
                previous = Some(position);
            }
            None => {
                previous = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_demo::tickstore::{PlayerColumns, TickStore, VelocityStorage};
    use demosight_domain::Team;

    fn make_store(
        tick_rate: f32,
        first_tick: i32,
        round_start: i32,
        player: &PlayerId,
    ) -> TickStore {
        let mut pos = Vec::new();
        let mut vel = Vec::new();
        let mut eye = Vec::new();
        let mut eye_height = Vec::new();
        let mut punch = Vec::new();
        let mut buttons = Vec::new();
        let mut flags = Vec::new();
        let mut weapon = Vec::new();
        let mut hp_armor = Vec::new();
        let mut money = Vec::new();
        let mut flash = Vec::new();
        let mut fov = Vec::new();
        let mut team = Vec::new();
        let mut alive = Vec::new();
        let mut pos_valid = Vec::new();
        let tick_count = ((tick_rate as i32 * 3 + 1) as usize).max(round_start as usize + 1);
        for i in 0..tick_count {
            let t = (first_tick + i as i32 - round_start) as f32 / tick_rate;
            pos.push([t * 100.0, 0.0, 0.0]);
            vel.push([100.0, 0.0, 0.0]);
            eye.push([0.0, 0.0]);
            eye_height.push(64.0);
            punch.push([0.0, 0.0]);
            buttons.push(0);
            flags.push(0);
            weapon.push(u16::MAX);
            hp_armor.push([100, 0]);
            money.push(0);
            flash.push(0.0);
            fov.push(90);
            team.push(1);
            alive.push(true);
            pos_valid.push(true);
        }
        let _ = (first_tick, round_start);
        TickStore {
            first_tick,
            last_tick: first_tick + tick_count as i32 - 1,
            tick_rate,
            players: vec![PlayerColumns {
                id: player.clone(),
                alive,
                pos,
                vel,
                eye,
                eye_height,
                duck: Vec::new(),
                punch,
                buttons,
                flags,
                weapon,
                hp_armor,
                money,
                equipment_value: vec![0; tick_count],
                flash,
                fov,
                team,
                pos_valid,
            }],
            player_info: vec![],
            weapon_names: vec![],
            velocity_storage: VelocityStorage::Stored,
        }
    }

    fn round(role_start: i32) -> RoundInfo {
        RoundInfo {
            number: 1,
            start_tick: Some(Tick(role_start)),
            freeze_end_tick: None,
            end_tick: Tick(role_start + 64),
            official_end_tick: None,
            winner_team: Team::Terrorist,
            reason: String::new(),
            is_knife_round: false,
        }
    }

    #[test]
    fn aligns_different_tick_rates_and_round_offsets() {
        let p1 = PlayerId::new(Some(1), None);
        let p2 = PlayerId::new(Some(2), None);
        let store_a = make_store(64.0, 0, 100, &p1);
        let store_b = make_store(128.0, 500, 600, &p2);
        let round_a = round(100);
        let round_b = round(600);
        let cmp = compare_routes(
            RouteSource {
                role: RouteRole::Primary,
                map_name: "de_test",
                tick_store: &store_a,
                round: &round_a,
                player: &p1,
                player_name: "a",
            },
            RouteSource {
                role: RouteRole::Secondary,
                map_name: "de_test",
                tick_store: &store_b,
                round: &round_b,
                player: &p2,
                player_name: "b",
            },
            0.05,
        )
        .unwrap();
        assert!(!cmp.aligned.is_empty());
        for frame in &cmp.aligned {
            let a = frame.primary.as_ref().unwrap();
            let b = frame.secondary.as_ref().unwrap();
            eprintln!(
                "time={} a={:?} b={:?}",
                frame.time_seconds, a.position, b.position
            );
            assert!((a.position.unwrap().x - b.position.unwrap().x).abs() < 1.0);
        }
        let overlay = overlay_from_comparison(&cmp, 0.1);
        assert_eq!(overlay.markers.len(), 2);
        assert!(!overlay.segments.is_empty());
        assert!(
            overlay
                .segments
                .iter()
                .all(|s| s.role == RouteOverlayRole::Primary
                    || s.role == RouteOverlayRole::Secondary)
        );
    }

    #[test]
    fn rejects_mismatched_map_round_and_bad_step() {
        let p1 = PlayerId::new(Some(1), None);
        let store = make_store(64.0, 0, 100, &p1);
        let round = round(100);
        let primary = RouteSource {
            role: RouteRole::Primary,
            map_name: "de_a",
            tick_store: &store,
            round: &round,
            player: &p1,
            player_name: "a",
        };
        let secondary = RouteSource {
            role: RouteRole::Secondary,
            map_name: "de_b",
            tick_store: &store,
            round: &round,
            player: &p1,
            player_name: "b",
        };
        assert!(matches!(
            compare_routes(primary, secondary, 0.05),
            Err(RouteCompareError::MapMismatch { .. })
        ));
        assert!(matches!(
            compare_routes(
                primary,
                RouteSource {
                    role: RouteRole::Secondary,
                    map_name: "de_a",
                    tick_store: &store,
                    round: &round,
                    player: &p1,
                    player_name: "b",
                },
                0.0
            ),
            Err(RouteCompareError::InvalidStep)
        ));
    }
}
