//! A3 probe: scan real demos via TickStore and record representative camera moments
//! (standing, crouched, jumping, scoped, firing/recoil) plus FOV/punch coverage.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct A3Moment {
    pub category: String,
    pub sample: String,
    pub tick: i32,
    pub player: String,
    pub position: Option<[f32; 3]>,
    pub view_pitch: f32,
    pub view_yaw: f32,
    pub eye_height: f32,
    pub is_crouched: bool,
    pub is_jumping: bool,
    pub is_scoped: bool,
    pub fov: u8,
    pub punch: [f32; 2],
    pub camera_eye_height: f32,
    pub camera_vertical_fov_deg: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct A3SampleStats {
    pub sample: String,
    pub map: String,
    pub first_tick: i32,
    pub last_tick: i32,
    pub player_states_scanned: usize,
    pub nonzero_eye_height: usize,
    pub nonzero_punch: usize,
    pub scoped_states: usize,
    pub nonzero_fov: usize,
    pub scoped_nonzero_fov: usize,
    pub fov_values: Vec<(u8, usize)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct A3ProbeReport {
    pub schema: u32,
    pub tool: String,
    pub samples: Vec<A3SampleStats>,
    pub moments: Vec<A3Moment>,
    pub notes: Vec<String>,
}

fn resolve_eye_height(eye_height: f32, crouched: bool) -> f32 {
    if eye_height.is_finite() && eye_height > 0.0 {
        eye_height
    } else if crouched {
        46.0
    } else {
        64.0
    }
}

fn vertical_fov_deg(scoped: bool, fov: u8) -> f32 {
    let h = if scoped && fov > 0 { fov as f32 } else { 90.0 };
    (2.0 * (h.to_radians() * 0.5).tan() * 0.75)
        .atan()
        .to_degrees()
}

pub fn run(
    samples_dir: &Path,
    output: Option<&Path>,
    max_ticks: i32,
) -> Result<A3ProbeReport, String> {
    let set = crate::samples::discover_samples(samples_dir)
        .map_err(|e| format!("sample discovery: {e}"))?;
    let mut reports = Vec::new();
    let mut moments: Vec<A3Moment> = Vec::new();
    let mut wanted = [
        ("standing", false),
        ("crouched", false),
        ("jumping", false),
        ("scoped", false),
        ("recoil", false),
    ];
    let notes = vec![
        "FOV: CS2 90° horizontal is interpreted at 4:3, so vertical FOV is 2*atan(0.75) ≈ 73.74° for every aspect.".into(),
        "Scoped FOV uses TickStore.fov only when is_scoped && fov > 0; 0 values fall back to default.".into(),
        "Recoil default apply_recoil=true; this probe only verifies nonzero punch coverage, not in-game visual equivalence.".into(),
    ];
    for sample in &set.samples {
        let path = set.dir.join(&sample.identity.file_name);
        let doc =
            demosight_demo::DemoDocument::open_with_options(
                &path,
                demosight_demo::OpenOptions::with_cache(
                    demosight_demo::cache::CacheOptions::disabled(),
                ),
            )
            .map_err(|e| format!("open {}: {e}", sample.identity.file_name))?;
        let summary = doc.summary().clone();
        let store = doc.tick_store();
        let first = summary.first_tick.get().max(1);
        let last = summary.last_tick.get();
        let step = ((last - first).max(1) / max_ticks.max(1)).max(1);
        let mut stats = A3SampleStats {
            sample: sample.identity.file_name.clone(),
            map: summary.map_name.clone(),
            first_tick: first,
            last_tick: last,
            player_states_scanned: 0,
            nonzero_eye_height: 0,
            nonzero_punch: 0,
            scoped_states: 0,
            nonzero_fov: 0,
            scoped_nonzero_fov: 0,
            fov_values: Vec::new(),
        };
        let mut fov_counts: std::collections::BTreeMap<u8, usize> =
            std::collections::BTreeMap::new();
        let mut tick = first;
        while tick <= last {
            let states = store.players_at_fractional(tick as f64);
            for state in &states {
                stats.player_states_scanned += 1;
                if state.eye_height.is_finite() && state.eye_height > 0.0 {
                    stats.nonzero_eye_height += 1;
                }
                if state.punch[0].abs() > 0.01 || state.punch[1].abs() > 0.01 {
                    stats.nonzero_punch += 1;
                }
                if state.is_scoped {
                    stats.scoped_states += 1;
                }
                if state.fov > 0 {
                    stats.nonzero_fov += 1;
                    *fov_counts.entry(state.fov).or_default() += 1;
                }
                if state.is_scoped && state.fov > 0 {
                    stats.scoped_nonzero_fov += 1;
                }
            }
            // Collect at most one candidate per category per sample, preferring meaningful states.
            for (category, _) in wanted.iter_mut() {
                if moments
                    .iter()
                    .any(|m| m.category == *category && m.sample == stats.sample)
                {
                    continue;
                }
                let candidate = states.iter().find(|s| {
                    // Real GOTV rows expose large raw predictable base angles (often ~89/266);
                    // classify recoil only when at least one component is in a plausible
                    // aiming-punch range, while still counting all nonzero rows in stats.
                    let plausible_punch = (s.punch[0].abs() > 0.01 && s.punch[0].abs() <= 45.0)
                        || (s.punch[1].abs() > 0.01 && s.punch[1].abs() <= 45.0);
                    let pos_ok = s.position.is_some();
                    match *category {
                        "standing" => {
                            pos_ok && s.alive && !s.is_crouched && !s.is_jumping && !s.is_scoped
                        }
                        "crouched" => pos_ok && s.alive && s.is_crouched,
                        "jumping" => pos_ok && s.alive && s.is_jumping,
                        "scoped" => pos_ok && s.alive && s.is_scoped,
                        "recoil" => pos_ok && s.alive && plausible_punch,
                        _ => false,
                    }
                });
                if let Some(s) = candidate {
                    let pos = s.position.map(|p| [p.x, p.y, p.z]);
                    let eye = resolve_eye_height(s.eye_height, s.is_crouched);
                    moments.push(A3Moment {
                        category: category.to_string(),
                        sample: stats.sample.clone(),
                        tick,
                        player: s.id.display_key(),
                        position: pos,
                        view_pitch: s.view.pitch,
                        view_yaw: s.view.yaw,
                        eye_height: s.eye_height,
                        is_crouched: s.is_crouched,
                        is_jumping: s.is_jumping,
                        is_scoped: s.is_scoped,
                        fov: s.fov,
                        punch: s.punch,
                        camera_eye_height: eye,
                        camera_vertical_fov_deg: vertical_fov_deg(s.is_scoped, s.fov),
                    });
                }
            }
            tick = tick.saturating_add(step);
            if tick < first {
                break;
            }
        }
        stats.fov_values = fov_counts.into_iter().collect();
        reports.push(stats);
    }
    let report = A3ProbeReport {
        schema: 1,
        tool: "demosight-testkit a3-probe".into(),
        samples: reports,
        moments,
        notes,
    };
    if let Some(path) = output {
        let bytes = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(path, bytes).map_err(|e| format!("write {}: {e}", path.display()))?;
    }
    Ok(report)
}
