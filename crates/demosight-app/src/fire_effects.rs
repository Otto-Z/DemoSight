//! Pure B4 effects data model: shot traces, damage hit markers, impact marks, spray
//! bursts, grenade paths, smoke/fire volumes, flash events and ghost outlines.
//!
//! This module does not depend on egui and never parses a demo. Player data comes
//! exclusively from `TickStore`; all coordinate conversions use `demosight-domain`.

use demosight_demo::tickstore::PlayerTickState;
use demosight_domain::{
    DemoEvent, FireRecord, FireSpread, GrenadeSample, PlayerId, RoundInfo, SmokeRecord, Team, Tick,
    ViewAngles, WorldPoint, flames_of,
};
use demosight_render3d::flames::FlameVisual;
use demosight_render3d::{Bvh, Ray};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_TRACER_MAX_DISTANCE: f32 = 8192.0;
pub const DEFAULT_DAMAGE_MATCH_WINDOW_TICKS: i32 = 12;
pub const DEFAULT_SPRAY_BURST_GAP_TICKS: i32 = 16;
pub const DEFAULT_DECAL_TTL_TICKS: i32 = 640;
pub const SMOKE_VOLUME_RADIUS: f32 = 140.0;
pub const FIRE_APPROX_RADIUS: f32 = 110.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ShotInput {
    pub tick: Tick,
    pub shooter: PlayerId,
    pub weapon: String,
    pub view: ViewAngles,
    pub punch: [f32; 2],
    pub eye: WorldPoint,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShotTrace {
    pub tick: Tick,
    pub round: Option<i32>,
    pub shooter: PlayerId,
    pub start: WorldPoint,
    pub end: WorldPoint,
    pub direction: [f32; 3],
    pub estimated: bool,
    pub wall_hit: bool,
    pub no_collision: bool,
    pub matched_damage: Option<usize>,
    pub matched_shot: Option<usize>,
    pub weapon: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HitMarker {
    pub tick: Tick,
    pub round: Option<i32>,
    pub damage_event_index: usize,
    pub shooter: Option<PlayerId>,
    pub victim: PlayerId,
    pub hitgroup: i32,
    pub position: WorldPoint,
    pub matched_shot: Option<usize>,
    pub approximate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImpactSource {
    DamageAnchor,
    RaycastWall,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImpactMark {
    pub position: WorldPoint,
    pub normal: [f32; 3],
    pub created_tick: Tick,
    pub source: ImpactSource,
    pub estimated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SprayBurst {
    pub round: Option<i32>,
    pub shooter: PlayerId,
    pub weapon: String,
    pub shots: Vec<usize>,
    pub points: Vec<WorldPoint>,
    pub standard_pattern_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrenadePath {
    pub entity_id: i32,
    pub entity_serial: u32,
    pub kind: String,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub samples: Vec<GrenadeSample>,
    pub landing: Option<WorldPoint>,
}

impl SprayBurst {
    /// The hit points fired up to `tick`, while the spray is at most `linger` ticks old.
    /// `shots` is the event list that `self.shots` indexes.
    pub fn points_at(&self, shots: &[DemoEvent], tick: Tick, linger: i32) -> &[WorldPoint] {
        let fired = self
            .shots
            .partition_point(|&index| shots.get(index).is_some_and(|shot| shot.tick <= tick));
        let latest = fired
            .checked_sub(1)
            .and_then(|last| shots.get(self.shots[last]));
        match latest {
            Some(shot) if tick.get() - shot.tick.get() <= linger => {
                &self.points[..fired.min(self.points.len())]
            }
            _ => &[],
        }
    }
}

impl GrenadePath {
    /// Whether the path belongs on screen: in flight, or landed at most `linger` ticks ago.
    pub fn visible_at(&self, tick: Tick, linger: i32) -> bool {
        self.start_tick <= tick && tick.get() <= self.end_tick.get().saturating_add(linger)
    }

    pub fn current_position(&self, fractional_tick: f64) -> Option<WorldPoint> {
        if !fractional_tick.is_finite() || self.samples.is_empty() {
            return None;
        }
        if fractional_tick < self.start_tick.get() as f64
            || fractional_tick > self.end_tick.get() as f64
        {
            return None;
        }
        let pos = self
            .samples
            .partition_point(|s| (s.tick.get() as f64) < fractional_tick);
        if pos == 0 {
            return self.samples.first().map(|s| s.position);
        }
        if pos >= self.samples.len() {
            return self.samples.last().map(|s| s.position);
        }
        let prev = &self.samples[pos - 1];
        let next = &self.samples[pos];
        let dt = (next.tick.get() - prev.tick.get()) as f64;
        if dt.abs() <= f64::EPSILON {
            return Some(prev.position);
        }
        let alpha = ((fractional_tick - prev.tick.get() as f64) / dt).clamp(0.0, 1.0) as f32;
        Some(prev.position.lerp(next.position, alpha))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmokePhase {
    Grow,
    Hold,
    Fade,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmokeVolume {
    pub entity_id: i32,
    pub position: WorldPoint,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub phase: SmokePhase,
    pub phase_t: f32,
    pub radius: f32,
    pub alpha: f32,
    pub model_source: String,
}

impl SmokeVolume {
    pub fn from_record(r: &SmokeRecord, tick: Tick) -> Option<Self> {
        if tick < r.start_tick || tick > r.end_tick || r.end_tick <= r.start_tick {
            return None;
        }
        let span = (r.end_tick.get() - r.start_tick.get()) as f32;
        let elapsed = (tick.get() - r.start_tick.get()) as f32;
        let t = (elapsed / span).clamp(0.0, 1.0);
        let (phase, phase_t) = if elapsed < 10.0 {
            (SmokePhase::Grow, (elapsed / 10.0).clamp(0.0, 1.0))
        } else if t > 0.88 {
            (SmokePhase::Fade, ((t - 0.88) / 0.12).clamp(0.0, 1.0))
        } else {
            (SmokePhase::Hold, t)
        };
        let fade = if phase == SmokePhase::Fade {
            1.0 - phase_t
        } else {
            1.0
        };
        let grow = if phase == SmokePhase::Grow {
            0.45 + 0.55 * phase_t
        } else {
            1.0
        };
        Some(Self {
            entity_id: r.entity_id,
            position: r.position,
            start_tick: r.start_tick,
            end_tick: r.end_tick,
            phase,
            phase_t,
            radius: SMOKE_VOLUME_RADIUS * grow,
            alpha: 0.46 * fade,
            model_source: "SmokeRecord".into(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireApproximation {
    Circle,
    Points,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireZone {
    pub entity_id: i32,
    pub position: WorldPoint,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub points: Option<Vec<WorldPoint>>,
    pub approximation: FireApproximation,
}

impl FireZone {
    pub fn from_record(r: &FireRecord) -> Self {
        Self {
            entity_id: r.entity_id,
            position: r.position,
            start_tick: r.start_tick,
            end_tick: r.end_tick,
            points: None,
            approximation: FireApproximation::Circle,
        }
    }

    pub fn sample_positions(&self) -> Vec<WorldPoint> {
        if let Some(points) = &self.points {
            return points.clone();
        }
        const RINGS: [(f32, usize); 3] = [(0.0, 1), (0.48, 6), (0.82, 12)];
        let mut out = Vec::with_capacity(19);
        for (ring, count) in RINGS {
            for i in 0..count {
                let angle = i as f32 / count as f32 * std::f32::consts::TAU;
                out.push(self.position.offset(
                    angle.cos() * ring * FIRE_APPROX_RADIUS,
                    angle.sin() * ring * FIRE_APPROX_RADIUS,
                    0.0,
                ));
            }
        }
        out
    }

    /// What burns of it at `tick`: the flames that the demo tells of, or else some all over the
    /// ground that a molotov covers.
    pub fn flames_at(&self, spreads: &[FireSpread], tick: f64, tick_rate: f32) -> Vec<FlameVisual> {
        const FLARE_UP: f32 = 0.4;
        const DIE_DOWN: f32 = 0.6;
        let ticks = self.start_tick.get()..self.end_tick.get();
        if tick < f64::from(ticks.start) || tick > f64::from(ticks.end) {
            return Vec::new();
        }
        let told = flames_of(spreads, self.entity_id, ticks.clone());
        let places: Vec<_> = if told.is_empty() {
            let guessed = self.sample_positions().into_iter();
            guessed.map(|place| (place, ticks.clone())).collect()
        } else {
            let told = told.iter();
            told.map(|flame| (flame.position, flame.ticks.clone()))
                .collect()
        };
        let burning = places
            .into_iter()
            .enumerate()
            .filter_map(|(i, (position, ticks))| {
                let since = (tick - f64::from(ticks.start)) as f32 / tick_rate;
                let left = (f64::from(ticks.end) - tick) as f32 / tick_rate;
                let strength = (since / FLARE_UP).min(left / DIE_DOWN).min(1.0);
                (strength > 0.0).then_some(FlameVisual {
                    position,
                    strength,
                    seed: (self.entity_id % 61) as f32 + i as f32 * 1.37,
                    seconds: tick as f32 / tick_rate,
                })
            });
        burning.collect()
    }

    pub fn active_at(&self, tick: Tick) -> bool {
        tick >= self.start_tick && tick <= self.end_tick
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlashEvent {
    pub victim: PlayerId,
    pub start_tick: Tick,
    pub duration_ticks: f32,
    pub intensity: f32,
}

impl FlashEvent {
    pub fn end_tick(&self) -> f32 {
        self.start_tick.get() as f32 + self.duration_ticks
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlashModel {
    pub events: Vec<FlashEvent>,
    pub rejected: usize,
}

impl FlashModel {
    pub fn from_blinds(blinds: &[DemoEvent], tick_rate: f32) -> Self {
        let rate = if tick_rate.is_finite() && tick_rate > 0.0 {
            tick_rate
        } else {
            64.0
        };
        let mut events = Vec::new();
        let mut rejected = 0usize;
        for e in blinds {
            let Some(victim) = e.target.clone() else {
                rejected += 1;
                continue;
            };
            let Some(seconds) = e.extra.get("duration").and_then(|v| v.as_f64()) else {
                rejected += 1;
                continue;
            };
            if !seconds.is_finite() || seconds <= 0.0 {
                rejected += 1;
                continue;
            }
            let seconds = seconds as f32;
            events.push(FlashEvent {
                victim,
                start_tick: e.tick,
                duration_ticks: seconds * rate,
                intensity: seconds.clamp(0.0, 1.0),
            });
        }
        Self { events, rejected }
    }

    /// Alpha of the first-person white overlay for `victim` at a fractional tick.
    pub fn alpha_at(&self, victim: &PlayerId, tick: f64) -> f32 {
        if !tick.is_finite() {
            return 0.0;
        }
        let mut alpha = 0.0_f32;
        for e in &self.events {
            if &e.victim != victim || e.duration_ticks <= 0.0 {
                continue;
            }
            let start = e.start_tick.get() as f64;
            let end = start + e.duration_ticks as f64;
            if tick < start || tick >= end {
                continue;
            }
            let remaining = ((end - tick) / e.duration_ticks as f64).clamp(0.0, 1.0) as f32;
            alpha = alpha.max(remaining * e.intensity.clamp(0.0, 1.0));
        }
        alpha.clamp(0.0, 1.0)
    }

    pub fn end_tick(&self, event_index: usize) -> Option<f32> {
        self.events.get(event_index).map(FlashEvent::end_tick)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineActor {
    pub actor_slot: usize,
    pub player: PlayerId,
    pub team: Team,
    pub is_enemy: bool,
    pub alive: bool,
    pub visible_through_walls: bool,
}

pub fn builds_outline_actors(
    players: &[PlayerTickState],
    local_player: &PlayerId,
    xray_only_enemies: bool,
) -> Vec<OutlineActor> {
    let local_team = players
        .iter()
        .find(|p| &p.id == local_player)
        .map(|p| p.team)
        .unwrap_or(Team::Unknown);
    let mut out = Vec::new();
    for (slot, p) in players.iter().enumerate() {
        if &p.id == local_player || !p.alive {
            continue;
        }
        let is_enemy =
            local_team != Team::Unknown && p.team != Team::Unknown && p.team != local_team;
        if xray_only_enemies && !is_enemy {
            continue;
        }
        out.push(OutlineActor {
            actor_slot: slot,
            player: p.id.clone(),
            team: p.team,
            is_enemy,
            alive: p.alive,
            visible_through_walls: true,
        });
    }
    out
}

pub fn hitgroup_anchor(victim_foot: WorldPoint, eye_height: f32, hitgroup: i32) -> WorldPoint {
    let eye = if eye_height.is_finite() && eye_height > 0.0 {
        eye_height
    } else {
        64.0
    };
    let fraction = match hitgroup {
        1 => 0.94,
        2 => 0.72,
        3 => 0.56,
        4 | 5 => 0.64,
        6 | 7 => 0.28,
        _ => 0.64,
    };
    victim_foot.offset(0.0, 0.0, eye * fraction)
}

#[derive(Clone, Debug, Default)]
pub struct FireEffectsModel {
    pub shots: Vec<ShotTrace>,
    pub hit_markers: Vec<HitMarker>,
    pub impact_marks: Vec<ImpactMark>,
    pub spray_bursts: Vec<SprayBurst>,
    pub grenade_paths: Vec<GrenadePath>,
    pub smokes: Vec<SmokeVolume>,
    pub fires: Vec<FireZone>,
    pub flashes: FlashModel,
    pub diagnostics: Vec<String>,
}

pub struct ModelInputs<'a> {
    pub shots: &'a [DemoEvent],
    pub damages: &'a [DemoEvent],
    pub blinds: &'a [DemoEvent],
    pub smokes: &'a [SmokeRecord],
    pub fires: &'a [FireRecord],
    pub grenades: &'a [GrenadeSample],
    pub rounds: &'a [RoundInfo],
    pub tick_rate: f32,
    pub tick_store: &'a demosight_demo::tickstore::TickStore,
    pub collision: Option<&'a Bvh>,
}

/// Build all static per-demo B4 data from already-decoded events and TickStore.
pub fn build_fire_effects_model(input: &ModelInputs<'_>) -> FireEffectsModel {
    let shots = input.shots;
    let damages = input.damages;
    let rounds = input.rounds;
    let tick_store = input.tick_store;
    let collision = input.collision;
    let mut model = FireEffectsModel {
        flashes: FlashModel::from_blinds(input.blinds, input.tick_rate),
        ..Default::default()
    };

    let mut shot_index_by_event: Vec<Option<usize>> = vec![None; shots.len()];
    let mut used_shots = vec![false; shots.len()];
    for (di, d) in damages.iter().enumerate() {
        let round = d.round.or_else(|| round_for(rounds, d.tick));
        let victim = d
            .target
            .clone()
            .unwrap_or_else(|| PlayerId::new(None, None));
        let victim_state = tick_store
            .player_row(&victim, d.tick.get())
            .or_else(|| nearest_player_state(tick_store, &victim, d.tick));
        let (position, approx) = if let Some(st) = &victim_state {
            let foot = st.position.unwrap_or(WorldPoint::ZERO);
            (
                hitgroup_anchor(
                    foot,
                    st.eye_height,
                    d.extra
                        .get("hitgroup")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0) as i32,
                ),
                true,
            )
        } else if let Some(pos) = d.target_position {
            (pos, true)
        } else {
            (WorldPoint::ZERO, true)
        };
        let matched = match_damage_to_shot(d, di, shots, &used_shots, rounds);
        if let Some(si) = matched {
            used_shots[si] = true;
        }
        let out_pos = position;
        model.hit_markers.push(HitMarker {
            tick: d.tick,
            round,
            damage_event_index: di,
            shooter: d.actor.clone(),
            victim,
            hitgroup: d
                .extra
                .get("hitgroup")
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as i32,
            position: out_pos,
            matched_shot: matched,
            approximate: approx,
        });
    }

    let mut marker_for_shot: Vec<Option<usize>> = vec![None; shots.len()];
    for (mi, marker) in model.hit_markers.iter().enumerate() {
        if let Some(si) = marker.matched_shot
            && si < marker_for_shot.len()
            && marker_for_shot[si].is_none()
        {
            marker_for_shot[si] = Some(mi);
        }
    }

    for (si, s) in shots.iter().enumerate() {
        let Some(shooter) = s.actor.clone() else {
            model
                .diagnostics
                .push(format!("shot[{si}] missing actor; skipped"));
            continue;
        };
        let Some(st) = tick_store
            .player_row(&shooter, s.tick.get())
            .or_else(|| nearest_player_state(tick_store, &shooter, s.tick))
        else {
            model
                .diagnostics
                .push(format!("shot[{si}] missing TickStore state; skipped"));
            continue;
        };
        let Some(foot) = st.position else {
            model
                .diagnostics
                .push(format!("shot[{si}] missing TickStore position; skipped"));
            continue;
        };
        let base_view = if let (Some(pitch), Some(yaw)) = (
            s.extra.get("pitch").and_then(|v| v.as_f64()),
            s.extra.get("yaw").and_then(|v| v.as_f64()),
        ) {
            ViewAngles::new(pitch as f32, yaw as f32)
        } else {
            st.view
        };
        let input = ShotInput {
            tick: s.tick,
            shooter: shooter.clone(),
            weapon: s.weapon.clone().unwrap_or_default(),
            view: base_view,
            punch: st.punch,
            eye: foot.offset(
                0.0,
                0.0,
                if st.eye_height > 0.0 {
                    st.eye_height
                } else {
                    64.0
                },
            ),
        };
        let direction = input.view.with_punch(input.punch).forward();
        let matched_marker = marker_for_shot
            .get(si)
            .and_then(|opt| *opt)
            .map(|mi| model.hit_markers[mi].clone());
        let mut end = input.eye.offset(
            direction[0] * DEFAULT_TRACER_MAX_DISTANCE,
            direction[1] * DEFAULT_TRACER_MAX_DISTANCE,
            direction[2] * DEFAULT_TRACER_MAX_DISTANCE,
        );
        let mut wall_hit = false;
        let no_collision = collision.is_none();
        let mut estimated = true;
        let mut matched_damage = None;
        if let Some(marker) = matched_marker {
            end = marker.position;
            estimated = marker.approximate;
            matched_damage = Some(marker.damage_event_index);
        } else if let Some(bvh) = collision {
            let ray = Ray::new(
                [input.eye.x, input.eye.y, input.eye.z],
                direction,
                DEFAULT_TRACER_MAX_DISTANCE,
            );
            if let Some(hit) = bvh.raycast(&ray) {
                end = world_from_array(hit.point);
                wall_hit = true;
                // A mark lies on the side of the surface that was hit.
                let normal = hit.normal;
                let away = (0..3).map(|i| normal[i] * direction[i]).sum::<f32>() > 0.0;
                model.impact_marks.push(ImpactMark {
                    position: end,
                    normal: if away { normal.map(|n| -n) } else { normal },
                    created_tick: s.tick,
                    source: ImpactSource::RaycastWall,
                    estimated: true,
                });
            }
        }
        let trace_index = model.shots.len();
        shot_index_by_event[si] = Some(trace_index);
        model.shots.push(ShotTrace {
            tick: s.tick,
            round: s.round.or_else(|| round_for(rounds, s.tick)),
            shooter: input.shooter,
            start: input.eye,
            end,
            direction,
            estimated,
            wall_hit,
            no_collision,
            matched_damage,
            matched_shot: Some(trace_index),
            weapon: input.weapon,
        });
    }
    // Repair marker -> trace mapping to the dense `model.shots` index (a missing
    // TickStore row can make event index and trace index diverge).
    for marker in &mut model.hit_markers {
        if let Some(si) = marker.matched_shot {
            marker.matched_shot = shot_index_by_event.get(si).copied().flatten();
        }
    }
    // matched_damage currently points to the damage event index; keep it stable.

    for marker in &model.hit_markers {
        model.impact_marks.push(ImpactMark {
            position: marker.position,
            normal: [0.0, 0.0, 1.0],
            created_tick: marker.tick,
            source: ImpactSource::DamageAnchor,
            estimated: true,
        });
    }

    for s in input.smokes {
        if let Some(v) = SmokeVolume::from_record(s, s.start_tick) {
            model.smokes.push(v);
        }
    }
    for f in input.fires {
        model.fires.push(FireZone::from_record(f));
    }

    let mut grouped: BTreeMap<(i32, u32, i32, i32, String), Vec<GrenadeSample>> = BTreeMap::new();
    for g in input.grenades {
        grouped
            .entry((
                g.entity_id,
                g.entity_serial,
                g.start_tick.get(),
                g.end_tick.get(),
                g.grenade_type.clone(),
            ))
            .or_default()
            .push(g.clone());
    }
    for ((entity_id, entity_serial, start, end, kind), mut samples) in grouped {
        samples.sort_by(|a, b| {
            a.tick
                .cmp(&b.tick)
                .then_with(|| a.position.x.total_cmp(&b.position.x))
        });
        let landing = samples.last().map(|s| s.position);
        model.grenade_paths.push(GrenadePath {
            entity_id,
            entity_serial,
            kind,
            start_tick: Tick(start),
            end_tick: Tick(end),
            samples,
            landing,
        });
    }

    let mut by_key: BTreeMap<(Option<i32>, String, String), Vec<usize>> = BTreeMap::new();
    for (i, s) in shots.iter().enumerate() {
        if let Some(shooter) = &s.actor {
            by_key
                .entry((
                    s.round.or_else(|| round_for(rounds, s.tick)),
                    shooter.display_key(),
                    s.weapon.clone().unwrap_or_default(),
                ))
                .or_default()
                .push(i);
        }
    }
    for ((round, _, weapon), list) in by_key {
        let mut current: Vec<usize> = Vec::new();
        for idx in list {
            if let Some(&prev) = current.last()
                && shots[idx].tick.get() - shots[prev].tick.get() > DEFAULT_SPRAY_BURST_GAP_TICKS
            {
                flush_spray(
                    &mut model,
                    &current,
                    shots,
                    &shot_index_by_event,
                    round,
                    &weapon,
                );
                current.clear();
            }
            current.push(idx);
        }
        flush_spray(
            &mut model,
            &current,
            shots,
            &shot_index_by_event,
            round,
            &weapon,
        );
    }

    model.shots.sort_by_key(|s| s.tick);
    model.impact_marks.sort_by_key(|m| m.created_tick);
    model
}

fn flush_spray(
    model: &mut FireEffectsModel,
    indices: &[usize],
    shots: &[DemoEvent],
    shot_index_by_event: &[Option<usize>],
    round: Option<i32>,
    weapon: &str,
) {
    if indices.is_empty() {
        return;
    }
    let Some(first) = shots.get(indices[0]) else {
        return;
    };
    let Some(shooter) = first.actor.clone() else {
        return;
    };
    let mut points = Vec::new();
    for &i in indices {
        let point = shot_index_by_event
            .get(i)
            .copied()
            .flatten()
            .and_then(|ti| model.shots.get(ti))
            .map(|s| s.end)
            .or_else(|| shots[i].target_position)
            .or(shots[i].position)
            .unwrap_or(WorldPoint::ZERO);
        points.push(point);
    }
    model.spray_bursts.push(SprayBurst {
        round,
        shooter,
        weapon: weapon.to_string(),
        shots: indices.to_vec(),
        points,
        standard_pattern_name: standard_spray_pattern(weapon).map(|(name, _)| name.to_string()),
    });
}

fn round_for(rounds: &[RoundInfo], tick: Tick) -> Option<i32> {
    rounds
        .iter()
        .rev()
        .find(|r| tick >= r.first_tick() && tick <= r.official_end_tick.unwrap_or(r.end_tick))
        .map(|r| r.number)
}

fn nearest_player_state(
    store: &demosight_demo::tickstore::TickStore,
    player: &PlayerId,
    tick: Tick,
) -> Option<PlayerTickState> {
    for delta in 1..=4 {
        if let Some(s) = store.player_row(player, tick.saturating_add(delta).get()) {
            return Some(s);
        }
        if let Some(s) = store.player_row(player, tick.saturating_add(-delta).get()) {
            return Some(s);
        }
    }
    None
}

fn match_damage_to_shot(
    damage: &DemoEvent,
    _damage_index: usize,
    shots: &[DemoEvent],
    used: &[bool],
    rounds: &[RoundInfo],
) -> Option<usize> {
    let dround = damage.round.or_else(|| round_for(rounds, damage.tick));
    let actor = damage.actor.as_ref()?;
    let d_weapon = normalize_weapon(damage.weapon.as_deref().unwrap_or(""));
    let mut best: Option<(i32, usize)> = None;
    let min_tick = damage.tick.get() - DEFAULT_DAMAGE_MATCH_WINDOW_TICKS;
    let max_tick = damage.tick.get();
    let lo = shots.partition_point(|s| s.tick.get() < min_tick);
    let hi = shots.partition_point(|s| s.tick.get() <= max_tick);
    for (si, s) in shots.iter().enumerate().take(hi).skip(lo) {
        if used[si] || s.actor.as_ref() != Some(actor) {
            continue;
        }
        let delta = max_tick - s.tick.get();
        if !(0..=DEFAULT_DAMAGE_MATCH_WINDOW_TICKS).contains(&delta) {
            continue;
        }
        let s_weapon = normalize_weapon(s.weapon.as_deref().unwrap_or(""));
        if !weapons_compatible(&d_weapon, &s_weapon) {
            continue;
        }
        let sround = s.round.or_else(|| round_for(rounds, s.tick));
        if sround != dround && sround.is_some() && dround.is_some() {
            continue;
        }
        let key = (delta, si);
        if best.is_none_or(|(bd, bi)| key < (bd, bi)) {
            best = Some(key);
        }
    }
    best.map(|(_, si)| si)
}

/// Well-known public spray patterns (relative offsets in Hammer units, positive X =
/// right on screen, positive Y = up). Values are rounded teaching tables, not demo
/// ground truth; weapons without a traceable table return None.
pub fn standard_spray_pattern(weapon: &str) -> Option<(&'static str, &'static [[f32; 2]])> {
    let w = weapon.to_ascii_lowercase();
    if w == "ak47" {
        Some(("AK-47 public pattern (approx)", AK47_PATTERN))
    } else if w == "m4a1" || w == "m4a1_silencer" {
        Some(("M4A1 public pattern (approx)", M4A1_PATTERN))
    } else {
        None
    }
}

const AK47_PATTERN: &[[f32; 2]] = &[
    [0.0, 0.0],
    [0.2, 1.2],
    [0.5, 2.6],
    [-0.4, 3.4],
    [-1.1, 4.4],
    [-1.7, 5.4],
    [-1.8, 6.0],
    [0.3, 6.3],
    [1.8, 6.2],
    [2.9, 5.8],
    [3.2, 5.2],
    [2.8, 4.7],
];
const M4A1_PATTERN: &[[f32; 2]] = &[
    [0.0, 0.0],
    [0.1, 0.9],
    [0.2, 1.7],
    [0.2, 2.5],
    [0.1, 3.2],
    [-0.1, 3.9],
    [-0.2, 4.5],
    [-0.2, 5.0],
    [0.0, 5.3],
    [0.3, 5.5],
    [0.5, 5.6],
];

fn world_from_array(p: [f32; 3]) -> WorldPoint {
    WorldPoint::new(p[0], p[1], p[2])
}

impl FireEffectsModel {
    /// Filter impact decals by TTL and capacity (newest first), without deleting
    /// historical markers from the pure model. No GPU allocation happens here.
    pub fn visible_impact_marks(
        &self,
        tick: Tick,
        ttl_ticks: i32,
        capacity: usize,
    ) -> Vec<&ImpactMark> {
        let ttl = ttl_ticks.max(1);
        let mut visible: Vec<&ImpactMark> = self
            .impact_marks
            .iter()
            .filter(|m| m.created_tick <= tick && tick.get() - m.created_tick.get() <= ttl)
            .collect();
        visible.sort_by_key(|m| std::cmp::Reverse(m.created_tick));
        visible.truncate(capacity);
        visible
    }

    pub fn active_smokes(&self, tick: Tick) -> Vec<SmokeVolume> {
        self.smokes
            .iter()
            .filter_map(|s| {
                SmokeVolume::from_record(
                    &demosight_domain::SmokeRecord {
                        start_tick: s.start_tick,
                        end_tick: s.end_tick,
                        position: s.position,
                        thrower: None,
                        entity_id: s.entity_id,
                    },
                    tick,
                )
            })
            .collect()
    }

    pub fn active_fire_zones(&self, tick: Tick) -> Vec<&FireZone> {
        self.fires.iter().filter(|f| f.active_at(tick)).collect()
    }

    /// Hit markers generated by the model, grouped by round exactly as damages()
    /// groups them (None is its own bucket). This is the AC1 comparison contract.
    pub fn round_hit_counts(&self) -> std::collections::BTreeMap<Option<i32>, usize> {
        let mut out = std::collections::BTreeMap::new();
        for marker in &self.hit_markers {
            *out.entry(marker.round).or_insert(0) += 1;
        }
        out
    }
}
#[cfg(test)]
mod tests;

fn normalize_weapon(w: &str) -> String {
    w.trim().to_ascii_lowercase().replace(' ', "_")
}

fn weapons_compatible(damage: &str, shot: &str) -> bool {
    if damage == shot || damage.is_empty() || shot.is_empty() {
        return true;
    }
    // CS2 player_hurt reports the base weapon (e.g. `m4a1`) while weapon_fire
    // may carry the silenced variant (`m4a1_silencer`), and HE/decoy damage has
    // no direct bullet equivalent in weapon_fire. This is intentionally a
    // conservative one-way alias, never a cross-weapon guess.
    let aliases: &[(&str, &str)] = &[
        ("m4a1", "m4a1_silencer"),
        ("usp", "usp_silencer"),
        ("hegrenade", "he"),
        ("molotov", "incgrenade"),
        ("weapon_m4a1", "m4a1"),
        ("weapon_ak47", "ak47"),
    ];
    aliases
        .iter()
        .any(|(a, b)| (damage == *a && (shot == *b || shot == *a)) || (shot == *a && damage == *b))
}
