//! Audits dead-body wall clipping across representative demos without opening a window.
//!
//! `cargo run --release -p demosight-app --example fallen_audit -- [demo...]`
//!
//! Demos are read with `CacheOptions::disabled()` and map cache is isolated to
//! `.demosight-local/m1-cache`. Never writes `%LOCALAPPDATA%\DemoSight`.
//! Never prints player names or SteamIDs.

use demosight_app::body_pose::{self, Motion};
use demosight_app::fallen::Fallen;
use demosight_assets::animation::{AnimationLibrary, NmSkeleton, placed_bones};
use demosight_assets::resource::load_map_scene_with_stats;
use demosight_assets::{Cs2Install, Vfs};
use demosight_demo::DemoDocument;
use demosight_demo::cache::CacheOptions;
use demosight_domain::raycast::RaycastScratch;
use demosight_render3d::{Bvh, Ray};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

const KEY_BONES: [&str; 11] = [
    "pelvis",
    "spine_3",
    "head_0",
    "arm_lower_L",
    "arm_lower_R",
    "hand_L",
    "hand_R",
    "leg_lower_L",
    "leg_lower_R",
    "ankle_L",
    "ankle_R",
];

const CORE_BONES: [&str; 7] = [
    "pelvis",
    "spine_3",
    "head_0",
    "leg_lower_L",
    "leg_lower_R",
    "ankle_L",
    "ankle_R",
];

const LIMB_BONES: [&str; 4] = ["arm_lower_L", "arm_lower_R", "hand_L", "hand_R"];

/// Matches `fallen.rs` clearance height above feet so low curbs/steps are not miscounted as walls.
const MIN_RAY_Z: f32 = 20.0;
const WALL_NORMAL_XY_MIN: f32 = 0.3;
const CLIP_EPS: f32 = 0.25;
const SETTLED_SECONDS: f32 = 2.0;

#[derive(Default, Clone, Debug)]
struct Stats {
    corpses: usize,
    clipped_corpses_any: usize,
    clipped_corpses_core: usize,
    clipped_corpses_limb: usize,
    bone_clips_total: usize,
    bone_clips_core: usize,
    bone_clips_limb: usize,
    worst_penetration: f32,
    worst_core_penetration: f32,
    worst_limb_penetration: f32,
    worst_bone: String,
    bone_counts: BTreeMap<String, usize>,
    max_shift_from_origin: f32,
}

impl Stats {
    fn merge(&mut self, other: &Stats) {
        self.corpses += other.corpses;
        self.clipped_corpses_any += other.clipped_corpses_any;
        self.clipped_corpses_core += other.clipped_corpses_core;
        self.clipped_corpses_limb += other.clipped_corpses_limb;
        self.bone_clips_total += other.bone_clips_total;
        self.bone_clips_core += other.bone_clips_core;
        self.bone_clips_limb += other.bone_clips_limb;
        if other.worst_penetration > self.worst_penetration {
            self.worst_penetration = other.worst_penetration;
            self.worst_bone = other.worst_bone.clone();
        }
        self.worst_core_penetration = self
            .worst_core_penetration
            .max(other.worst_core_penetration);
        self.worst_limb_penetration = self
            .worst_limb_penetration
            .max(other.worst_limb_penetration);
        self.max_shift_from_origin = self.max_shift_from_origin.max(other.max_shift_from_origin);
        for (k, v) in &other.bone_counts {
            *self.bone_counts.entry(k.clone()).or_insert(0) += v;
        }
    }
}

struct MapData {
    bvh: Bvh,
    animation: AnimationLibrary,
}

fn bone_index(nm: &NmSkeleton, name: &str) -> Option<usize> {
    nm.names.iter().position(|b| b.eq_ignore_ascii_case(name))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut details = false;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| {
            if a == "--details" {
                details = true;
                false
            } else {
                true
            }
        })
        .collect();
    let cache = PathBuf::from(".demosight-local/m1-cache");
    std::fs::create_dir_all(&cache)?;

    let demos = if args.is_empty() {
        default_demos()?
    } else {
        args.into_iter().map(PathBuf::from).collect()
    };

    if demos.is_empty() {
        eprintln!("no demos found");
        std::process::exit(2);
    }

    let install = Cs2Install::discover(None).map_err(|e| format!("CS2 install not found: {e}"))?;
    let mut maps: BTreeMap<String, MapData> = BTreeMap::new();
    let mut total = Stats::default();
    let mut seen_maps = BTreeMap::<String, usize>::new();

    for path in &demos {
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown.dem");
        let t0 = Instant::now();
        let doc = DemoDocument::open_with_options(
            path,
            demosight_demo::OpenOptions::with_cache(CacheOptions::disabled()),
        )
        .map_err(|e| format!("failed to load {label}: {e}"))?;
        let map_name = doc.summary().map_name.clone();
        *seen_maps.entry(map_name.clone()).or_insert(0) += 1;

        if !maps.contains_key(&map_name) {
            let mut vfs = Vfs::new();
            vfs.mount_cs2(&install, &map_name)
                .map_err(|e| format!("mount {map_name} failed: {e}"))?;
            let (scene_res, _) =
                load_map_scene_with_stats(&vfs, &map_name, Default::default(), Some(&cache), true);
            let scene = scene_res.map_err(|e| format!("load scene {map_name} failed: {e}"))?;
            let bvh = Bvh::from_scene(&scene.collision);
            let animation = AnimationLibrary::load(&vfs);
            maps.insert(map_name.clone(), MapData { bvh, animation });
        }

        let data = maps.get(&map_name).unwrap();
        let Some(nm) = data.animation.skeleton.as_ref() else {
            eprintln!("skip {label} ({map_name}): missing NmSkeleton");
            continue;
        };

        let stats = audit_demo(&doc, nm, &data.animation, &data.bvh, details, label);
        let pct_any = pct(stats.clipped_corpses_any, stats.corpses);
        let pct_core = pct(stats.clipped_corpses_core, stats.corpses);
        let pct_limb = pct(stats.clipped_corpses_limb, stats.corpses);
        println!(
            "{label} [{map_name}] ({:.1}s): corpses={} any={}/{} ({pct_any:.1}%) core={}/{} ({pct_core:.1}%) limb={}/{} ({pct_limb:.1}%) clips={} (core={} limb={}) worst={:.2}u ({}) max_shift={:.1}u",
            t0.elapsed().as_secs_f32(),
            stats.corpses,
            stats.clipped_corpses_any,
            stats.corpses,
            stats.clipped_corpses_core,
            stats.corpses,
            stats.clipped_corpses_limb,
            stats.corpses,
            stats.bone_clips_total,
            stats.bone_clips_core,
            stats.bone_clips_limb,
            stats.worst_penetration,
            if stats.worst_bone.is_empty() {
                "-"
            } else {
                &stats.worst_bone
            },
            stats.max_shift_from_origin,
        );
        total.merge(&stats);
    }

    println!();
    println!(
        "TOTAL ({} demos, {} maps): corpses={} any={}/{} ({:.1}%) core={}/{} ({:.1}%) limb={}/{} ({:.1}%) clips={} (core={} limb={}) worst={:.2}u ({}) worst_core={:.2}u worst_limb={:.2}u max_shift={:.1}u",
        demos.len(),
        seen_maps.len(),
        total.corpses,
        total.clipped_corpses_any,
        total.corpses,
        pct(total.clipped_corpses_any, total.corpses),
        total.clipped_corpses_core,
        total.corpses,
        pct(total.clipped_corpses_core, total.corpses),
        total.clipped_corpses_limb,
        total.corpses,
        pct(total.clipped_corpses_limb, total.corpses),
        total.bone_clips_total,
        total.bone_clips_core,
        total.bone_clips_limb,
        total.worst_penetration,
        if total.worst_bone.is_empty() {
            "-"
        } else {
            &total.worst_bone
        },
        total.worst_core_penetration,
        total.worst_limb_penetration,
        total.max_shift_from_origin,
    );
    if !total.bone_counts.is_empty() {
        print!("PER_BONE:");
        for name in KEY_BONES {
            let count = total.bone_counts.get(name).copied().unwrap_or(0);
            print!(" {name}={count}");
        }
        println!();
    }
    Ok(())
}

fn default_demos() -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let base = std::env::var("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("OttoSamples");
    if !base.is_dir() {
        return Ok(Vec::new());
    }
    // Check known representative demos first; deduplicate by map name via header-only probe?
    // Loading `demo21.dem` (Mirage), `demo09/11/12/13/15/17/18.dem`, and `vitality-vs-red-canids-m1-nuke.dem`.
    let preferred = [
        "demo21.dem",
        "demo09.dem",
        "demo11.dem",
        "demo12.dem",
        "demo13.dem",
        "demo15.dem",
        "demo17.dem",
        "demo18.dem",
        "vitality-vs-red-canids-m1-nuke.dem",
    ];
    let mut out = Vec::new();
    for name in preferred {
        let p = base.join(name);
        if p.is_file() {
            out.push(p);
        }
    }
    Ok(out)
}

fn pct(part: usize, whole: usize) -> f32 {
    if whole == 0 {
        0.0
    } else {
        (part as f32) * 100.0 / (whole as f32)
    }
}

fn audit_demo(
    doc: &DemoDocument,
    nm: &NmSkeleton,
    animation: &AnimationLibrary,
    bvh: &Bvh,
    details: bool,
    label: &str,
) -> Stats {
    let store = doc.tick_store();
    let kills = doc.kills();
    let find_clip = |key: &str| animation.clips.get(key);
    let mut fallen = Fallen::default();
    let mut scratch = RaycastScratch::new();
    let mut stats = Stats::default();

    let key_indices: Vec<(&'static str, usize)> = KEY_BONES
        .iter()
        .filter_map(|&name| bone_index(nm, name).map(|idx| (name, idx)))
        .collect();
    let pelvis_idx = bone_index(nm, "pelvis");

    for kill in kills {
        let Some(target) = kill.target.as_ref() else {
            continue;
        };
        let eval_tick = f64::from(kill.tick.get()) + f64::from(SETTLED_SECONDS * store.tick_rate);
        let Some(fall) = body_pose::fall_at(store, kills, target, eval_tick) else {
            continue;
        };
        let Some(clip) = find_clip(fall.clip) else {
            continue;
        };
        let last = f64::from(fall.alive_tick - 1);
        let stood = || {
            let motion = Motion::at(store, target, last)?;
            body_pose::pose_of(&find_clip, &motion, 0.0, 0.0)
        };
        let (pose, drop) = fallen.pose(nm, clip, target, &fall, stood, Some(bvh));
        let bones = placed_bones(nm, &pose);

        let (sin, cos) = fall.yaw_deg.to_radians().sin_cos();
        let origin = [fall.position.x, fall.position.y, fall.position.z - drop];
        if let Some(pidx) = pelvis_idx {
            let p = bones[pidx].at;
            let shift = p[0].hypot(p[1]);
            stats.max_shift_from_origin = stats.max_shift_from_origin.max(shift);
        }

        stats.corpses += 1;
        let mut any_clip = false;
        let mut core_clip = false;
        let mut limb_clip = false;
        let mut detail_hits = Vec::new();

        for &(name, idx) in &key_indices {
            let local = bones[idx].at;
            let wx = origin[0] + local[0] * cos - local[1] * sin;
            let wy = origin[1] + local[0] * sin + local[1] * cos;
            let rz = origin[2] + local[2].max(MIN_RAY_Z);
            let dx = wx - origin[0];
            let dy = wy - origin[1];
            let dist = dx.hypot(dy);
            if dist < 0.01 {
                continue;
            }
            let ray = Ray::new(
                [origin[0], origin[1], rz],
                [dx / dist, dy / dist, 0.0],
                dist,
            );
            let Some(hit) = bvh.raycast_with_scratch(&ray, &mut scratch) else {
                continue;
            };
            let steep = hit.normal[0].hypot(hit.normal[1]);
            if steep < WALL_NORMAL_XY_MIN {
                continue;
            }
            let pen = dist - hit.distance;
            if pen <= CLIP_EPS {
                continue;
            }
            any_clip = true;
            if details {
                detail_hits.push(format!(
                    "{name}(dist={dist:.1},hit={:.1},pen={pen:.1},z={:.1},nz={:.2})",
                    hit.distance, local[2], hit.normal[2]
                ));
            }
            stats.bone_clips_total += 1;
            *stats.bone_counts.entry(name.to_string()).or_insert(0) += 1;
            if pen > stats.worst_penetration {
                stats.worst_penetration = pen;
                stats.worst_bone = name.to_string();
            }
            if CORE_BONES.contains(&name) {
                core_clip = true;
                stats.bone_clips_core += 1;
                stats.worst_core_penetration = stats.worst_core_penetration.max(pen);
            } else if LIMB_BONES.contains(&name) {
                limb_clip = true;
                stats.bone_clips_limb += 1;
                stats.worst_limb_penetration = stats.worst_limb_penetration.max(pen);
            }
        }
        if any_clip {
            stats.clipped_corpses_any += 1;
            if details {
                let pdist = pelvis_idx.map_or(0.0, |i| bones[i].at[0].hypot(bones[i].at[1]));
                let dz = fall.position.z - fall.way[0].z;
                println!(
                    "  DETAIL {label} tick={} clip={} drop={drop:.1} dz={dz:.1} pelvis_dist={pdist:.1} hits={}",
                    kill.tick.get(),
                    fall.clip,
                    detail_hits.join(",")
                );
            }
        }
        if core_clip {
            stats.clipped_corpses_core += 1;
        }
        if limb_clip {
            stats.clipped_corpses_limb += 1;
        }
    }

    stats
}
