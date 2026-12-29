use crate::config::AnalysisConfig;
use crate::engine::AnalysisObserver;
use crate::model::{AnalysisDiagnostic, VisibilityTimeline};
use demosight_demo::tickstore::{PlayerTickState, TickStore};
use demosight_domain::raycast::{
    Bvh, Ray, RayHit, RaycastScratch, dot, normalize, ray_sphere_entry,
};
use demosight_domain::{PlayerId, SmokeRecord, Team, Tick, WorldPoint};
use std::sync::atomic::Ordering;

pub const GEOMETRY_EPS: f32 = 1e-4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineBlock {
    Clear { distance: f32 },
    Wall { hit_distance: f32 },
    Smoke { entry_distance: f32 },
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub struct TickPairGeometry {
    pub visible: bool,
    pub head: LineBlock,
    pub chest: LineBlock,
    pub smoke_blocked: bool,
    pub unknown: bool,
    pub rays: u64,
    pub eye: Option<WorldPoint>,
    pub head_anchor: Option<WorldPoint>,
    pub chest_anchor: Option<WorldPoint>,
    pub target_dir_head: Option<[f32; 3]>,
    pub target_dir_chest: Option<[f32; 3]>,
    pub observer_view: Option<demosight_domain::ViewAngles>,
    pub observer_punch: Option<[f32; 2]>,
    /// True when either eye height fell back to `EYE_HEIGHT_FALLBACK`.
    pub fallback_eye: bool,
}

#[derive(Default)]
pub struct VisibilityScratch {
    pub ray_scratch: RaycastScratch,
}

pub fn valid_eye_height(raw: f32, config: &AnalysisConfig) -> (f32, bool) {
    if raw.is_finite() && raw > 0.0 && raw <= 200.0 {
        (raw, false)
    } else {
        (config.eye_height_fallback, true)
    }
}

fn finite_point(p: WorldPoint) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

pub fn anchor_points(
    observer: &PlayerTickState,
    target: &PlayerTickState,
    config: &AnalysisConfig,
) -> Option<(WorldPoint, WorldPoint, WorldPoint, WorldPoint, bool)> {
    let pos = observer.position?;
    let target_pos = target.position?;
    if !finite_point(pos) || !finite_point(target_pos) {
        return None;
    }
    let (eye_h, fallback_obs) = valid_eye_height(observer.eye_height, config);
    let (target_h, fallback_target) = valid_eye_height(target.eye_height, config);
    let eye = pos.offset(0.0, 0.0, eye_h);
    let head = target_pos.offset(0.0, 0.0, target_h * config.head_anchor_fraction);
    let chest = target_pos.offset(0.0, 0.0, target_h * config.chest_anchor_fraction);
    Some((eye, head, chest, eye, fallback_obs || fallback_target))
}

#[allow(clippy::too_many_arguments)]
pub fn trace_ray(
    bvh: &Bvh,
    ray: &Ray,
    origin: WorldPoint,
    target: WorldPoint,
    smokes: &[SmokeRecord],
    tick: Tick,
    radius: f32,
    scratch: &mut RaycastScratch,
) -> (LineBlock, bool) {
    if !finite_point(origin) || !finite_point(target) {
        return (LineBlock::Unknown, false);
    }
    let target_vec = [
        target.x - origin.x,
        target.y - origin.y,
        target.z - origin.z,
    ];
    let target_distance = (target_vec[0] * target_vec[0]
        + target_vec[1] * target_vec[1]
        + target_vec[2] * target_vec[2])
        .sqrt();
    if !target_distance.is_finite() || target_distance <= GEOMETRY_EPS {
        return (LineBlock::Clear { distance: 0.0 }, false);
    }
    // Fast reject before BVH traversal is not needed here; the domain BVH
    // already prunes through its root AABB. Smokes are evaluated only after
    // the nearest wall hit confirms the ray reaches the target distance.

    let mut r = *ray;
    r.max_distance = target_distance;
    let wall_hit: Option<RayHit> = bvh.raycast_with_scratch(&r, scratch);
    let wall_distance = wall_hit
        .filter(|h| h.distance < target_distance - GEOMETRY_EPS)
        .map(|h| h.distance);
    if let Some(d) = wall_distance {
        return (LineBlock::Wall { hit_distance: d }, false);
    }
    let mut smoke_entry: Option<f32> = None;
    for smoke in smokes {
        if tick < smoke.start_tick || tick > smoke.end_tick {
            continue;
        }
        let center = [smoke.position.x, smoke.position.y, smoke.position.z];
        if let Some(entry) = ray_sphere_entry(&r, center, radius)
            && entry < target_distance - GEOMETRY_EPS
        {
            smoke_entry = Some(smoke_entry.map_or(entry, |old| old.min(entry)));
        }
    }
    if let Some(entry) = smoke_entry {
        (
            LineBlock::Smoke {
                entry_distance: entry,
            },
            true,
        )
    } else {
        (
            LineBlock::Clear {
                distance: target_distance,
            },
            false,
        )
    }
}

pub fn line_clear(line: LineBlock) -> bool {
    matches!(line, LineBlock::Clear { .. })
}

pub fn line_smoke(line: LineBlock) -> bool {
    matches!(line, LineBlock::Smoke { .. })
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_pair_tick(
    bvh: &Bvh,
    observer: &PlayerTickState,
    target: &PlayerTickState,
    tick: Tick,
    smokes: &[SmokeRecord],
    config: &AnalysisConfig,
    scratch: &mut VisibilityScratch,
) -> TickPairGeometry {
    let unknown_geometry = TickPairGeometry {
        visible: false,
        head: LineBlock::Unknown,
        chest: LineBlock::Unknown,
        smoke_blocked: false,
        unknown: true,
        rays: 0,
        eye: observer
            .position
            .map(|p| p.offset(0.0, 0.0, config.eye_height_fallback)),
        head_anchor: None,
        chest_anchor: None,
        target_dir_head: None,
        target_dir_chest: None,
        observer_view: Some(observer.view),
        observer_punch: Some(observer.punch),
        fallback_eye: false,
    };
    let Some((eye, head, chest, _, fallback)) = anchor_points(observer, target, config) else {
        return unknown_geometry;
    };
    let head_dir = [head.x - eye.x, head.y - eye.y, head.z - eye.z];
    let chest_dir = [chest.x - eye.x, chest.y - eye.y, chest.z - eye.z];
    let Some(unit) = normalize(head_dir) else {
        return unknown_geometry;
    };
    let mut rays = 0;
    let head_ray = Ray::new([eye.x, eye.y, eye.z], unit, config.max_ray_distance);
    let (head_block, _) = trace_ray(
        bvh,
        &head_ray,
        eye,
        head,
        smokes,
        tick,
        config.smoke_radius_hammer_units,
        &mut scratch.ray_scratch,
    );
    rays += 1;
    let chest_block = if let Some(unit_chest) = normalize(chest_dir) {
        let ray = Ray::new([eye.x, eye.y, eye.z], unit_chest, config.max_ray_distance);
        rays += 1;
        trace_ray(
            bvh,
            &ray,
            eye,
            chest,
            smokes,
            tick,
            config.smoke_radius_hammer_units,
            &mut scratch.ray_scratch,
        )
        .0
    } else {
        LineBlock::Unknown
    };
    let head_clear = line_clear(head_block);
    let chest_clear = line_clear(chest_block);
    let visible = head_clear || chest_clear;
    // Contract: SmokeBlocked only when no wall blocks either target line and no
    // clear line exists, while at least one target line is stopped by smoke.
    let wall_blocked = matches!(head_block, LineBlock::Wall { .. })
        || matches!(chest_block, LineBlock::Wall { .. });
    let smoke_blocked =
        !visible && !wall_blocked && (line_smoke(head_block) || line_smoke(chest_block));
    let unknown = !visible && !smoke_blocked && !wall_blocked;
    TickPairGeometry {
        visible,
        head: head_block,
        chest: chest_block,
        smoke_blocked,
        unknown,
        rays,
        eye: Some(eye),
        head_anchor: Some(head),
        chest_anchor: Some(chest),
        target_dir_head: normalize(head_dir),
        target_dir_chest: normalize(chest_dir),
        observer_view: Some(observer.view),
        observer_punch: Some(observer.punch),
        fallback_eye: fallback,
    }
}

/// Choose how many background workers compute visibility without starving UI and GPU threads.
pub fn visibility_worker_count(available_parallelism: usize) -> usize {
    available_parallelism.saturating_sub(4).clamp(1, 4)
}

/// Multi-threaded visibility over contiguous tick chunks. Each worker has its
/// own scratch and returns an immutable packed bitmap; the caller merges by slice copy.
#[allow(clippy::too_many_arguments)]
pub fn compute_visibility_parallel(
    store: &TickStore,
    player_order: &[PlayerId],
    smokes: &[SmokeRecord],
    collision: Option<&Bvh>,
    config: &AnalysisConfig,
    observer: &mut dyn AnalysisObserver,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
    use_parallel: bool,
) -> Result<VisibilityTimeline, String> {
    let threads = visibility_worker_count(
        std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1),
    );
    let tick_count = store.tick_count();
    let Some(bvh) = collision.filter(|b| !b.is_empty()) else {
        return compute_visibility(
            store,
            player_order,
            smokes,
            collision,
            config,
            observer,
            diagnostics,
        );
    };
    if !use_parallel || threads <= 1 || tick_count < 4096 {
        return compute_visibility(
            store,
            player_order,
            smokes,
            collision,
            config,
            observer,
            diagnostics,
        );
    }
    let player_count = player_order.len();
    let pair_count = player_count * player_count;
    let words_per_tick = pair_count.div_ceil(64);
    let total_words = tick_count.saturating_mul(words_per_tick);
    let chunk = tick_count.div_ceil(threads);
    let cancel_flag = observer.cancellation_flag();
    let cancel_ref = cancel_flag.as_deref();
    let worker_results = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for worker in 0..threads {
            let start = worker * chunk;
            let end = ((worker + 1) * chunk).min(tick_count);
            if start >= end {
                break;
            }
            let local_words = (end - start).saturating_mul(words_per_tick);
            handles.push(scope.spawn(move || {
                crate::runner::lower_current_thread_priority();
                let mut visible = vec![0u64; local_words];
                let mut head = vec![0u64; local_words];
                let mut chest = vec![0u64; local_words];
                let mut smoke = vec![0u64; local_words];
                let mut unknown = vec![0u64; local_words];
                let mut rays = 0u64;
                let mut visible_pairs = 0u64;
                let mut scratch = VisibilityScratch::default();
                let mut fallback_eye = false;
                let mut cancelled = false;
                for tick_index in start..end {
                    if tick_index % 256 == 0
                        && cancel_ref.is_some_and(|flag| flag.load(Ordering::Relaxed))
                    {
                        cancelled = true;
                        break;
                    }
                    let tick_value = store.first_tick + tick_index as i32;
                    let tick = Tick(tick_value);
                    let mut states: Vec<Option<PlayerTickState>> = Vec::with_capacity(player_count);
                    for id in player_order {
                        states.push(store.player_row(id, tick_value));
                    }
                    for oi in 0..player_count {
                        let Some(o) = states[oi].as_ref() else {
                            continue;
                        };
                        if !o.alive || o.position.is_none() {
                            continue;
                        }
                        for (ti, target_state) in states.iter().enumerate() {
                            if ti == oi {
                                continue;
                            }
                            let Some(t) = target_state.as_ref() else {
                                continue;
                            };
                            if !t.alive || t.position.is_none() || !is_hostile(o.team, t.team) {
                                continue;
                            }
                            let g =
                                evaluate_pair_tick(bvh, o, t, tick, smokes, config, &mut scratch);
                            fallback_eye |= g.fallback_eye;
                            rays += g.rays;
                            let pair = oi * player_count + ti;
                            let word = (tick_index - start) * words_per_tick + pair / 64;
                            let bit = 1u64 << (pair % 64);
                            if g.visible {
                                visible_pairs += 1;
                                visible[word] |= bit;
                            }
                            if line_clear(g.head) {
                                head[word] |= bit;
                            }
                            if line_clear(g.chest) {
                                chest[word] |= bit;
                            }
                            if g.smoke_blocked {
                                smoke[word] |= bit;
                            }
                            if g.unknown {
                                unknown[word] |= bit;
                            }
                        }
                    }
                }
                (
                    start,
                    end,
                    visible,
                    head,
                    chest,
                    smoke,
                    unknown,
                    rays,
                    visible_pairs,
                    fallback_eye,
                    cancelled,
                )
            }));
        }
        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            results.push(
                handle
                    .join()
                    .map_err(|_| "VISIBILITY_WORKER_PANIC".to_string())?,
            );
        }
        Ok::<_, String>(results)
    })?;
    let mut result = VisibilityTimeline {
        first_tick: Tick(store.first_tick),
        player_count,
        tick_count,
        words_per_tick,
        visible_bits: vec![0; total_words],
        head_bits: vec![0; total_words],
        chest_bits: vec![0; total_words],
        smoke_blocked_bits: vec![0; total_words],
        unknown_bits: vec![0; total_words],
        ray_count: 0,
        visible_pairs: 0,
    };
    let mut fallback_eye_reported = false;
    for (
        start,
        end,
        visible,
        head,
        chest,
        smoke,
        unknown,
        rays,
        visible_pairs,
        fallback_eye,
        cancelled,
    ) in worker_results
    {
        if cancelled {
            return Err("CANCELLED".into());
        }
        if fallback_eye {
            fallback_eye_reported = true;
        }
        result.ray_count += rays;
        result.visible_pairs += visible_pairs;
        let word_start = start * words_per_tick;
        let word_end = end * words_per_tick;
        result.visible_bits[word_start..word_end].copy_from_slice(&visible);
        result.head_bits[word_start..word_end].copy_from_slice(&head);
        result.chest_bits[word_start..word_end].copy_from_slice(&chest);
        result.smoke_blocked_bits[word_start..word_end].copy_from_slice(&smoke);
        result.unknown_bits[word_start..word_end].copy_from_slice(&unknown);
    }
    if fallback_eye_reported {
        diagnostics.push(AnalysisDiagnostic::warning(
            "EYE_HEIGHT_FALLBACK",
            None,
            "one or more eye heights were invalid during parallel visibility; fallback 64 HU applied",
            "visibility",
        ));
    }
    if observer.cancelled() {
        return Err("CANCELLED".into());
    }
    Ok(result)
}

/// Whether `target` is inside what `observer` has on screen.
///
/// CS2's field of view is stated for a 4:3 picture and widened to the screen's shape; 16:9 is
/// assumed, since demos do not record the player's resolution. Either the head or the chest
/// anchor being on screen counts.
pub fn on_screen(
    observer: &PlayerTickState,
    target: &PlayerTickState,
    config: &AnalysisConfig,
) -> bool {
    const WIDESCREEN: f32 = (16.0 / 9.0) / (4.0 / 3.0);
    let Some((eye, head, chest, _, _)) = anchor_points(observer, target, config) else {
        return false;
    };
    let fov = match observer.fov {
        0 => 90.0,
        fov => f32::from(fov).min(90.0),
    };
    let half_width = (fov.to_radians() * 0.5).tan();
    let half_height = half_width * 0.75;
    let basis = observer.view.basis();
    [head, chest].iter().any(|point| {
        let to = [point.x - eye.x, point.y - eye.y, point.z - eye.z];
        let ahead = dot(to, basis.forward);
        ahead > 0.0
            && dot(to, basis.right).abs() <= ahead * half_width * WIDESCREEN
            && dot(to, basis.up).abs() <= ahead * half_height
    })
}

/// `visibility` reduced to the pairs the observer could actually see: an unobstructed line and the
/// target on screen. An enemy standing behind someone has a clear line to them but is not seen.
pub fn seen_timeline(
    store: &TickStore,
    player_order: &[PlayerId],
    visibility: &VisibilityTimeline,
    config: &AnalysisConfig,
) -> VisibilityTimeline {
    let mut seen = visibility.clone();
    for tick_index in 0..seen.tick_count {
        let tick = seen.first_tick.get() + tick_index as i32;
        for (observer_index, observer) in player_order.iter().enumerate() {
            let mut state = None;
            for (target_index, target) in player_order.iter().enumerate() {
                if !visibility.visible(tick_index, observer_index, target_index) {
                    continue;
                }
                if state.is_none() {
                    state = store.player_row(observer, tick);
                }
                let sees = state
                    .as_ref()
                    .zip(store.player_row(target, tick))
                    .is_some_and(|(state, target)| on_screen(state, &target, config));
                if !sees {
                    let pair = seen.pair_index(observer_index, target_index);
                    let word = tick_index * seen.words_per_tick + pair / 64;
                    let keep = !(1u64 << (pair % 64));
                    seen.visible_bits[word] &= keep;
                    seen.head_bits[word] &= keep;
                    seen.chest_bits[word] &= keep;
                }
            }
        }
    }
    seen
}

pub fn is_hostile(a: Team, b: Team) -> bool {
    matches!(
        (a, b),
        (Team::Terrorist, Team::CounterTerrorist) | (Team::CounterTerrorist, Team::Terrorist)
    )
}

pub fn set_bit(words: &mut [u64], words_per_tick: usize, tick_index: usize, pair: usize) {
    let idx = tick_index * words_per_tick + pair / 64;
    if let Some(word) = words.get_mut(idx) {
        *word |= 1u64 << (pair % 64);
    }
}

pub fn compute_visibility(
    store: &TickStore,
    player_order: &[PlayerId],
    smokes: &[SmokeRecord],
    collision: Option<&Bvh>,
    config: &AnalysisConfig,
    observer: &mut dyn AnalysisObserver,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> Result<VisibilityTimeline, String> {
    let tick_count = store.tick_count();
    let player_count = player_order.len();
    let pair_count = player_count * player_count;
    let words_per_tick = pair_count.div_ceil(64);
    let total_words = tick_count.saturating_mul(words_per_tick);
    let mut timeline = VisibilityTimeline {
        first_tick: Tick(store.first_tick),
        player_count,
        tick_count,
        words_per_tick,
        visible_bits: vec![0; total_words],
        head_bits: vec![0; total_words],
        chest_bits: vec![0; total_words],
        smoke_blocked_bits: vec![0; total_words],
        unknown_bits: vec![0; total_words],
        ray_count: 0,
        visible_pairs: 0,
    };
    let Some(bvh) = collision.filter(|b| !b.is_empty()) else {
        for tick_index in 0..tick_count {
            let tick = Tick(store.first_tick + tick_index as i32);
            for oi in 0..player_count {
                let Some(o) = store.player_row(&player_order[oi], tick.get()) else {
                    continue;
                };
                if !o.alive || o.position.is_none() {
                    continue;
                }
                for (ti, target_id) in player_order.iter().enumerate() {
                    if ti == oi {
                        continue;
                    }
                    let Some(t) = store.player_row(target_id, tick.get()) else {
                        continue;
                    };
                    if !t.alive || t.position.is_none() || !is_hostile(o.team, t.team) {
                        continue;
                    }
                    let pair = timeline.pair_index(oi, ti);
                    set_bit(&mut timeline.unknown_bits, words_per_tick, tick_index, pair);
                }
            }
            if tick_index % 4096 == 0 {
                if observer.cancelled() {
                    return Err("CANCELLED".into());
                }
                observer.on_stage("visibility", tick_index, tick_count);
            }
        }
        observer.on_stage("visibility", tick_count, tick_count);
        return Ok(timeline);
    };
    let mut scratch = VisibilityScratch::default();
    let mut fallback_reported = false;
    let mut unknown_reported = false;
    for tick_index in 0..tick_count {
        if observer.cancelled() {
            return Err("CANCELLED".into());
        }
        let tick_value = store.first_tick + tick_index as i32;
        let tick = Tick(tick_value);
        let mut states: Vec<Option<PlayerTickState>> = Vec::with_capacity(player_count);
        for id in player_order {
            states.push(store.player_row(id, tick_value));
        }
        for oi in 0..player_count {
            let Some(o) = states[oi].as_ref() else {
                continue;
            };
            if !o.alive || o.position.is_none() {
                continue;
            }
            for (ti, target_state) in states.iter().enumerate() {
                if ti == oi {
                    continue;
                }
                let Some(t) = target_state.as_ref() else {
                    continue;
                };
                if !t.alive || t.position.is_none() || !is_hostile(o.team, t.team) {
                    continue;
                }
                let geometry = evaluate_pair_tick(bvh, o, t, tick, smokes, config, &mut scratch);
                if geometry.fallback_eye && !fallback_reported {
                    fallback_reported = true;
                    diagnostics.push(AnalysisDiagnostic::warning(
                        "EYE_HEIGHT_FALLBACK",
                        Some(tick),
                        "invalid eye height encountered; fallback 64 HU applied",
                        "visibility",
                    ));
                }
                timeline.ray_count += geometry.rays;
                let pair = timeline.pair_index(oi, ti);
                if geometry.visible {
                    timeline.visible_pairs += 1;
                    set_bit(&mut timeline.visible_bits, words_per_tick, tick_index, pair);
                }
                if line_clear(geometry.head) {
                    set_bit(&mut timeline.head_bits, words_per_tick, tick_index, pair);
                }
                if line_clear(geometry.chest) {
                    set_bit(&mut timeline.chest_bits, words_per_tick, tick_index, pair);
                }
                if geometry.smoke_blocked {
                    set_bit(
                        &mut timeline.smoke_blocked_bits,
                        words_per_tick,
                        tick_index,
                        pair,
                    );
                }
                if geometry.unknown {
                    set_bit(&mut timeline.unknown_bits, words_per_tick, tick_index, pair);
                    if !unknown_reported {
                        unknown_reported = true;
                        diagnostics.push(AnalysisDiagnostic::warning(
                            "VISIBILITY_UNKNOWN_PAIR",
                            Some(tick),
                            "hostile live pair could not be classified from ray geometry",
                            "visibility",
                        ));
                    }
                }
            }
        }
        if tick_index % 4096 == 0 {
            observer.on_stage("visibility", tick_index, tick_count);
        }
    }
    observer.on_stage("visibility", tick_count, tick_count);
    Ok(timeline)
}
