//! Headless audit of official CS2 maps available in the local read-only CS2 installation.
//!
//! Usage:
//!   cargo run --release -p demosight-app --example maps_audit -- [--fresh] [--scan-demos <dir>] [map...]
//!
//! - Discovers CS2 via `Cs2Install::discover(None)` (read-only; never writes CS2 install dir).
//! - Isolates map cache to `.demosight-local/m4-map-cache` (never touches `%LOCALAPPDATA%\DemoSight`).
//! - Never prints local usernames, SteamIDs, or player names.

use demosight_assets::collision::CollisionScene;
use demosight_assets::resource::{
    CompressedVolume, LightProbeVolumeDesc, LightmapFormat, MapLightProbes, MapSun, RadarData,
    load_map_scene_with_stats,
};
use demosight_assets::{Cs2Install, Vfs};
use demosight_demo::places::PlaceMap;
use demosight_domain::DiagnosticSeverity;
use demosight_domain::ViewAngles;
use demosight_domain::raycast::{Bvh, Ray, RaycastScratch, Triangle};
use demosight_review::names::place_label;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Matches `crates/demosight-app/src/review/radar.rs`.
const RADAR_INSIDE: u8 = 40;
const RADAR_SOLID: u8 = 160;
/// Maximum distance for sun visibility raycast in Hammer units.
const SUN_RAY_DIST: f32 = 16_384.0;
/// Minimum hit distance so a probe sitting right on a surface doesn't self-occlude immediately.
const SUN_RAY_BIAS: f32 = 8.0;
/// Maximum number of voxels sampled per volume axis to keep audit runtime fast.
const MAX_SAMPLES_PER_AXIS: u32 = 4;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut fresh = false;
    let mut scan_demos: Option<PathBuf> = None;
    let mut requested_maps: Vec<String> = Vec::new();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fresh" => fresh = true,
            "--scan-demos" => {
                let dir = args.next().ok_or("缺少 --scan-demos 目录参数")?;
                scan_demos = Some(PathBuf::from(dir));
            }
            "--help" | "-h" => {
                println!("用法：maps_audit [--fresh] [--scan-demos <目录>] [地图名...]");
                return Ok(());
            }
            other => requested_maps.push(other.to_string()),
        }
    }

    let cache_root = PathBuf::from(".demosight-local").join("m4-map-cache");
    if fresh && cache_root.exists() {
        fs::remove_dir_all(&cache_root)?;
    }
    fs::create_dir_all(&cache_root)?;

    let install = Cs2Install::discover(None).map_err(|e| format!("找不到 CS2 安装目录：{e}"))?;
    let maps = if requested_maps.is_empty() {
        discover_competitive_maps(&install)
    } else {
        requested_maps
    };

    println!(
        "MAPS_AUDIT maps={} cache_isolated={} fresh={fresh}",
        maps.len(),
        cache_root.display()
    );
    println!();

    let mut results = Vec::with_capacity(maps.len());
    for map in &maps {
        let report = audit_map(&install, &cache_root, map);
        print_map_report(&report);
        results.push(report);
    }

    print_summary_table(&results);

    if let Some(dir) = scan_demos {
        println!();
        scan_demo_places(&dir)?;
    }

    Ok(())
}

fn discover_competitive_maps(install: &Cs2Install) -> Vec<String> {
    install
        .map_names()
        .into_iter()
        .filter(|name| name.starts_with("de_") || name.starts_with("cs_"))
        .collect()
}

struct RadarBox {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    width: u32,
    height: u32,
    pixel_count: u64,
}

impl RadarBox {
    fn area_pct(&self) -> f64 {
        let total = u64::from(self.width) * u64::from(self.height);
        if total == 0 {
            return 0.0;
        }
        let bw = u64::from(self.max_x.saturating_sub(self.min_x));
        let bh = u64::from(self.max_y.saturating_sub(self.min_y));
        (bw * bh) as f64 * 100.0 / total as f64
    }

    fn fmt_compact(&self) -> String {
        if self.pixel_count == 0 {
            "empty".to_string()
        } else {
            format!(
                "({},{})-({},{}) {:.1}%",
                self.min_x,
                self.min_y,
                self.max_x,
                self.max_y,
                self.area_pct()
            )
        }
    }
}

struct FloorReport {
    name: String,
    min_z: f32,
    max_z: f32,
    box_40: RadarBox,
    box_160: RadarBox,
}

struct SunConsistency {
    sampled: usize,
    consistent: usize,
    clear_sampled: usize,
    clear_consistent: usize,
    probe_lit: usize,
    ray_lit: usize,
    oob_volumes: usize,
    decode_errors: usize,
    mean_occ: f64,
    volumes_with_sun: usize,
}

impl SunConsistency {
    fn pct(num: usize, den: usize) -> f64 {
        if den == 0 {
            0.0
        } else {
            num as f64 * 100.0 / den as f64
        }
    }
}

struct MapAuditReport {
    map: String,
    error: Option<String>,
    cold_ms: u64,
    cold_status: String,
    cached_ms: u64,
    cached_status: String,
    cache_payload_bytes: u64,
    static_meshes: usize,
    total_triangles: usize,
    backdrop_meshes: usize,
    materials: usize,
    textures: usize,
    collision_total: usize,
    collision_solid: usize,
    lightmap_info: String,
    sun_info: String,
    probe_volumes: usize,
    probe_atlas: String,
    probe_dlshd: String,
    sun_consistency: Option<SunConsistency>,
    radar_info: String,
    radar_floors: Vec<FloorReport>,
    radar_main_40: Option<RadarBox>,
    radar_main_160: Option<RadarBox>,
    warn_count: usize,
    err_count: usize,
    diag_codes: BTreeSet<String>,
}

fn audit_map(install: &Cs2Install, cache_root: &Path, map: &str) -> MapAuditReport {
    let mut report = MapAuditReport {
        map: map.to_string(),
        error: None,
        cold_ms: 0,
        cold_status: "n/a".into(),
        cached_ms: 0,
        cached_status: "n/a".into(),
        cache_payload_bytes: 0,
        static_meshes: 0,
        total_triangles: 0,
        backdrop_meshes: 0,
        materials: 0,
        textures: 0,
        collision_total: 0,
        collision_solid: 0,
        lightmap_info: "none".into(),
        sun_info: "none".into(),
        probe_volumes: 0,
        probe_atlas: "none".into(),
        probe_dlshd: "none".into(),
        sun_consistency: None,
        radar_info: "none".into(),
        radar_floors: Vec::new(),
        radar_main_40: None,
        radar_main_160: None,
        warn_count: 0,
        err_count: 0,
        diag_codes: BTreeSet::new(),
    };

    if !install.map_exists(map) {
        report.error = Some("VPK 不存在".into());
        return report;
    }

    let mut vfs = Vfs::new();
    if let Err(e) = vfs.mount_cs2(install, map) {
        report.error = Some(format!("挂载 VPK 失败：{e}"));
        return report;
    }

    // Pass 1: cold (or initial) load into isolated cache.
    let (res1, stats1) =
        load_map_scene_with_stats(&vfs, map, Default::default(), Some(cache_root), true);
    report.cold_ms = stats1.scene_load_ms;
    report.cold_status = stats1.cache_status;
    report.cache_payload_bytes = stats1.cache_payload_bytes.unwrap_or(0);

    let scene = match res1 {
        Ok(s) => s,
        Err(e) => {
            report.error = Some(format!("加载失败：{e}"));
            return report;
        }
    };

    // Pass 2: cached load timing from isolated cache.
    let (res2, stats2) =
        load_map_scene_with_stats(&vfs, map, Default::default(), Some(cache_root), false);
    report.cached_ms = stats2.scene_load_ms;
    report.cached_status = stats2.cache_status;
    if report.cache_payload_bytes == 0 {
        report.cache_payload_bytes = stats2.cache_payload_bytes.unwrap_or(0);
    }
    if let Err(e) = res2 {
        report.diag_codes.insert(format!("CACHE_RELOAD_ERR:{e}"));
        report.err_count += 1;
    }

    report.static_meshes = scene.static_meshes.len();
    report.total_triangles = scene.total_triangles();
    report.backdrop_meshes = scene.backdrop.len();
    report.materials = scene.material_count;
    report.textures = scene.texture_count;
    report.collision_total = scene.collision.triangles.len();
    report.collision_solid = count_solid_triangles(&scene.collision);

    if let Some(lm) = &scene.lightmap {
        report.lightmap_info = format!(
            "{}x{} dir={} ds={}{}",
            lm.width,
            lm.height,
            if lm.directional.is_some() { "Y" } else { "N" },
            if lm.direct_shadows.is_some() {
                "Y"
            } else {
                "N"
            },
            if lm.direct_shadows.is_some() && lm.direct_shadows_gamma20 {
                "(g2)"
            } else {
                ""
            }
        );
    }

    if let Some(sun) = &scene.sun {
        let max_col = sun.color[0].max(sun.color[1]).max(sun.color[2]);
        report.sun_info = format!(
            "p={:.1} y={:.1} ch={} col={:.0}",
            sun.pitch_deg, sun.yaw_deg, sun.baked_shadow_index, max_col
        );
    }

    if let Some(lp) = &scene.light_probes {
        report.probe_volumes = lp.volumes.len();
        report.probe_atlas = format!(
            "{}x{}x{}",
            lp.irradiance.width, lp.irradiance.height, lp.irradiance.depth
        );
        if let Some(ds) = &lp.direct_shadows {
            report.probe_dlshd = format!("{}x{}x{}", ds.width, ds.height, ds.depth);
        }
        if let Some(sun) = &scene.sun {
            let has_sun = sun.color[0].max(sun.color[1]).max(sun.color[2]) > 0.01;
            if has_sun && (0..4).contains(&sun.baked_shadow_index) && report.collision_solid > 0 {
                report.sun_consistency = compute_sun_consistency(lp, sun, &scene.collision);
            }
        }
    }

    if let Some(radar) = &scene.radar {
        report.radar_info = format!(
            "{}x{} pos=({:.0},{:.0}) s={:.2}",
            radar.width, radar.height, radar.pos_x, radar.pos_y, radar.scale
        );
        report.radar_main_40 = Some(radar_solid_box(radar, RADAR_INSIDE));
        report.radar_main_160 = Some(radar_solid_box(radar, RADAR_SOLID));
        for floor in &scene.radar_floors {
            report.radar_floors.push(FloorReport {
                name: floor.name.clone(),
                min_z: floor.min_z,
                max_z: floor.max_z,
                box_40: radar_solid_box(&floor.image, RADAR_INSIDE),
                box_160: radar_solid_box(&floor.image, RADAR_SOLID),
            });
        }
    }

    for diag in &scene.diagnostics {
        match diag.severity {
            DiagnosticSeverity::Error => {
                report.err_count += 1;
                report.diag_codes.insert(format!("E:{}", diag.code));
            }
            DiagnosticSeverity::Warning => {
                report.warn_count += 1;
                report.diag_codes.insert(format!("W:{}", diag.code));
            }
            DiagnosticSeverity::Info => {}
        }
    }

    report
}

fn count_solid_triangles(collision: &CollisionScene) -> usize {
    collision
        .triangle_attributes
        .iter()
        .filter(|&&attr_idx| {
            collision
                .attributes
                .get(attr_idx as usize)
                .is_none_or(|a| a.solid)
        })
        .count()
}

fn build_solid_bvh(collision: &CollisionScene) -> Option<Bvh> {
    let solid_flags: Vec<bool> = collision.attributes.iter().map(|a| a.solid).collect();
    let tris = collision
        .triangles
        .iter()
        .zip(&collision.triangle_attributes)
        .filter_map(|(tri, attr)| {
            let is_solid = solid_flags.get(*attr as usize).copied().unwrap_or(true);
            if !is_solid {
                return None;
            }
            let [a, b, c] = tri.map(|idx| collision.vertices.get(idx as usize).copied());
            Some(Triangle {
                vertices: [a?, b?, c?],
                attribute_index: *attr,
                solid: true,
            })
        });
    let bvh = Bvh::from_triangles(tris);
    if bvh.is_empty() { None } else { Some(bvh) }
}

fn radar_solid_box(radar: &RadarData, threshold: u8) -> RadarBox {
    let (w, h) = (radar.width, radar.height);
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut count = 0u64;
    if w > 0 && h > 0 && radar.rgba.len() == (w as usize) * (h as usize) * 4 {
        for y in 0..h {
            for x in 0..w {
                let alpha = radar.rgba[((y as usize) * (w as usize) + (x as usize)) * 4 + 3];
                if alpha > threshold {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x + 1);
                    max_y = max_y.max(y + 1);
                    count += 1;
                }
            }
        }
    }
    if count == 0 {
        min_x = 0;
        min_y = 0;
    }
    RadarBox {
        min_x,
        min_y,
        max_x,
        max_y,
        width: w,
        height: h,
        pixel_count: count,
    }
}

/// Decodes one 2D slice of a BC7 `CompressedVolume` using `heatel`'s existing BC7 decoder.
fn decode_bc7_slice(vol: &CompressedVolume, z: u32) -> Option<Vec<u8>> {
    if vol.format != LightmapFormat::Bc7 || z >= vol.depth {
        return None;
    }
    let slice_bytes = vol.format.expected_level_bytes(vol.width, vol.height) as usize;
    let start = (z as usize).checked_mul(slice_bytes)?;
    let end = start.checked_add(slice_bytes)?;
    let slice = vol.bytes.get(start..end)?;
    let vtex = wrap_single_slice_bc7_vtex(vol.width as u16, vol.height as u16, slice);
    let tex = heatel::Texture::parse(&vtex).ok()?;
    tex.to_rgba8().ok()
}

/// Minimal `vtex_c` container around one raw BC7 mip-0 slice (format id 20).
fn wrap_single_slice_bc7_vtex(width: u16, height: u16, raw_bc7: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(40);
    data.extend_from_slice(&1u16.to_le_bytes()); // version
    data.extend_from_slice(&0u16.to_le_bytes()); // flags
    data.extend_from_slice(&[0u8; 16]); // reflectivity
    data.extend_from_slice(&width.to_le_bytes());
    data.extend_from_slice(&height.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes()); // depth
    data.push(20u8); // PixelFormat::Bc7
    data.push(1u8); // mips
    for v in [0u32, 8u32, 0u32] {
        data.extend_from_slice(&v.to_le_bytes());
    }

    let table_end = 16usize + 12usize;
    let file_size = table_end + data.len();
    let mut out = Vec::with_capacity(file_size + raw_bc7.len());
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&12u16.to_le_bytes()); // header version
    out.extend_from_slice(&0u16.to_le_bytes()); // resource version
    for v in [8u32, 1u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"DATA");
    out.extend_from_slice(&(12u32 - 4u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out.extend_from_slice(raw_bc7);
    out
}

/// Applies ZYX Euler rotation (yaw around Z, pitch around Y, roll around X), matching `glam::EulerRot::ZYX`.
fn rotate_zyx(v: [f32; 3], angles_deg: [f32; 3]) -> [f32; 3] {
    let [pitch, yaw, roll] = angles_deg.map(f32::to_radians);
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let (sr, cr) = roll.sin_cos();

    // Rx(roll)
    let x1 = v[0];
    let y1 = cr * v[1] - sr * v[2];
    let z1 = sr * v[1] + cr * v[2];
    // Ry(pitch)
    let x2 = cp * x1 + sp * z1;
    let y2 = y1;
    let z2 = -sp * x1 + cp * z1;
    // Rz(yaw)
    [cy * x2 - sy * y2, sy * x2 + cy * y2, z2]
}

fn sample_indices(size: u32, max_samples: u32) -> Vec<u32> {
    if size == 0 {
        return Vec::new();
    }
    if size <= max_samples {
        return (0..size).collect();
    }
    (0..max_samples)
        .map(|i| ((i as u64 * (size - 1) as u64) / (max_samples - 1) as u64) as u32)
        .collect()
}

fn probe_world_pos(vol: &LightProbeVolumeDesc, ix: u32, iy: u32, iz: u32) -> [f32; 3] {
    let u = (ix as f32 + 0.5) / vol.atlas_size[0].max(1) as f32;
    let v = (iy as f32 + 0.5) / vol.atlas_size[1].max(1) as f32;
    let w = (iz as f32 + 0.5) / vol.atlas_size[2].max(1) as f32;
    let local = [
        vol.box_mins[0] + (vol.box_maxs[0] - vol.box_mins[0]) * u,
        vol.box_mins[1] + (vol.box_maxs[1] - vol.box_mins[1]) * v,
        vol.box_mins[2] + (vol.box_maxs[2] - vol.box_mins[2]) * w,
    ];
    let rot = rotate_zyx(local, vol.angles);
    [
        vol.origin[0] + rot[0],
        vol.origin[1] + rot[1],
        vol.origin[2] + rot[2],
    ]
}

fn compute_sun_consistency(
    probes: &MapLightProbes,
    sun: &MapSun,
    collision: &CollisionScene,
) -> Option<SunConsistency> {
    let dlshd = probes.direct_shadows.as_ref()?;
    if dlshd.format != LightmapFormat::Bc7 {
        return None;
    }
    let bvh = build_solid_bvh(collision)?;
    let ch = sun.baked_shadow_index as usize;
    if ch >= 4 {
        return None;
    }
    // `ViewAngles::forward()` points where sunlight travels; negate to trace toward the sun.
    let shines = ViewAngles::new(sun.pitch_deg, sun.yaw_deg).forward();
    let to_sun = [-shines[0], -shines[1], -shines[2]];

    let mut slice_cache: BTreeMap<u32, Option<Vec<u8>>> = BTreeMap::new();
    let mut scratch = RaycastScratch::new();
    let mut stats = SunConsistency {
        sampled: 0,
        consistent: 0,
        clear_sampled: 0,
        clear_consistent: 0,
        probe_lit: 0,
        ray_lit: 0,
        oob_volumes: 0,
        decode_errors: 0,
        mean_occ: 0.0,
        volumes_with_sun: 0,
    };
    let mut occ_sum = 0.0f64;

    for vol in &probes.volumes {
        if vol.atlas_size[0] == 0 || vol.atlas_size[1] == 0 || vol.atlas_size[2] == 0 {
            continue;
        }
        let end_x = vol.atlas_offset[0].saturating_add(vol.atlas_size[0]);
        let end_y = vol.atlas_offset[1].saturating_add(vol.atlas_size[1]);
        let end_z = vol.atlas_offset[2].saturating_add(vol.atlas_size[2]);
        if end_x > dlshd.width || end_y > dlshd.height || end_z > dlshd.depth {
            stats.oob_volumes += 1;
            continue;
        }
        let xs = sample_indices(vol.atlas_size[0], MAX_SAMPLES_PER_AXIS);
        let ys = sample_indices(vol.atlas_size[1], MAX_SAMPLES_PER_AXIS);
        let zs = sample_indices(vol.atlas_size[2], MAX_SAMPLES_PER_AXIS);
        let mut vol_sampled = false;
        for iz in zs {
            let az = vol.atlas_offset[2] + iz;
            let decoded = slice_cache
                .entry(az)
                .or_insert_with(|| decode_bc7_slice(dlshd, az));
            let Some(rgba) = decoded.as_deref() else {
                stats.decode_errors += 1;
                continue;
            };
            for &iy in &ys {
                let ay = vol.atlas_offset[1] + iy;
                for &ix in &xs {
                    let ax = vol.atlas_offset[0] + ix;
                    let idx = ((ay as usize) * (dlshd.width as usize) + (ax as usize)) * 4 + ch;
                    let Some(&raw_occ) = rgba.get(idx) else {
                        continue;
                    };
                    let occ = f32::from(raw_occ) / 255.0;
                    let probe_sunlit = occ < 0.5;
                    let pos = probe_world_pos(vol, ix, iy, iz);
                    let origin = [
                        pos[0] + to_sun[0] * SUN_RAY_BIAS,
                        pos[1] + to_sun[1] * SUN_RAY_BIAS,
                        pos[2] + to_sun[2] * SUN_RAY_BIAS,
                    ];
                    let ray = Ray::new(origin, to_sun, SUN_RAY_DIST);
                    let ray_sunlit = bvh.raycast_with_scratch(&ray, &mut scratch).is_none();

                    vol_sampled = true;
                    stats.sampled += 1;
                    occ_sum += f64::from(occ);
                    if probe_sunlit {
                        stats.probe_lit += 1;
                    }
                    if ray_sunlit {
                        stats.ray_lit += 1;
                    }
                    let ok = probe_sunlit == ray_sunlit;
                    if ok {
                        stats.consistent += 1;
                    }
                    if !(0.2..=0.8).contains(&occ) {
                        stats.clear_sampled += 1;
                        if ok {
                            stats.clear_consistent += 1;
                        }
                    }
                }
            }
        }
        if vol_sampled {
            stats.volumes_with_sun += 1;
        }
    }

    if stats.sampled > 0 {
        stats.mean_occ = occ_sum / stats.sampled as f64;
    }
    Some(stats)
}

fn print_map_report(r: &MapAuditReport) {
    println!("=== {} ===", r.map);
    if let Some(err) = &r.error {
        println!("  错误：{err}");
        return;
    }
    println!(
        "  加载：冷 {} ms ({}) / 缓存 {} ms ({}) / 缓存体积 {:.2} MiB",
        r.cold_ms,
        r.cold_status,
        r.cached_ms,
        r.cached_status,
        r.cache_payload_bytes as f64 / (1024.0 * 1024.0)
    );
    println!(
        "  几何：static_meshes={} tris={} backdrop={} mats={} tex={} | collision={} (solid={})",
        r.static_meshes,
        r.total_triangles,
        r.backdrop_meshes,
        r.materials,
        r.textures,
        r.collision_total,
        r.collision_solid
    );
    println!(
        "  光照：lightmap=[{}] sun=[{}] lpv_vols={} atlas={} dlshd={}",
        r.lightmap_info, r.sun_info, r.probe_volumes, r.probe_atlas, r.probe_dlshd
    );
    if let Some(sc) = &r.sun_consistency {
        println!(
            "  LPV 太阳一致率：{:.1}% ({}/{}) | 明确样本(>0.2边带)：{:.1}% ({}/{}) | probe亮={} ray亮={} mean_occ={:.3} vols={} oob={} dec_err={}",
            SunConsistency::pct(sc.consistent, sc.sampled),
            sc.consistent,
            sc.sampled,
            SunConsistency::pct(sc.clear_consistent, sc.clear_sampled),
            sc.clear_consistent,
            sc.clear_sampled,
            sc.probe_lit,
            sc.ray_lit,
            sc.mean_occ,
            sc.volumes_with_sun,
            sc.oob_volumes,
            sc.decode_errors
        );
    }
    let floors_label = if r.radar_floors.is_empty() {
        "单层".to_string()
    } else {
        format!("多层({})", r.radar_floors.len())
    };
    println!("  雷达：{} [{}]", floors_label, r.radar_info);
    if let (Some(b40), Some(b160)) = (&r.radar_main_40, &r.radar_main_160) {
        println!(
            "    main: a>40 {} | a>160 {}",
            b40.fmt_compact(),
            b160.fmt_compact()
        );
    }
    for f in &r.radar_floors {
        println!(
            "    floor {}: z=[{:.0}, {:.0}] | a>40 {} | a>160 {}",
            f.name,
            f.min_z,
            f.max_z,
            f.box_40.fmt_compact(),
            f.box_160.fmt_compact()
        );
    }
    if r.warn_count > 0 || r.err_count > 0 {
        let codes: Vec<&str> = r.diag_codes.iter().map(String::as_str).collect();
        println!(
            "  诊断：errors={} warnings={} codes={}",
            r.err_count,
            r.warn_count,
            codes.join(", ")
        );
    } else {
        println!("  诊断：errors=0 warnings=0");
    }
}

fn print_summary_table(reports: &[MapAuditReport]) {
    println!();
    println!("--- 汇总表 ---");
    println!(
        "{:<14} {:>6} {:>6} {:>6} {:>9} {:>8} {:>4} {:>8} {:>7} {:>5} {:>4}",
        "map", "cold", "cache", "meshes", "tris", "col_s", "lpv", "sun_ok", "floors", "warn", "err"
    );
    for r in reports {
        let sun = r
            .sun_consistency
            .as_ref()
            .map(|sc| format!("{:.1}%", SunConsistency::pct(sc.consistent, sc.sampled)))
            .unwrap_or_else(|| "-".into());
        let floors = if r.radar_floors.is_empty() {
            "1".into()
        } else {
            r.radar_floors.len().to_string()
        };
        if r.error.is_some() {
            println!("{:<14} {:>6} {:>6} ERROR", r.map, r.cold_ms, r.cached_ms);
        } else {
            println!(
                "{:<14} {:>6} {:>6} {:>6} {:>9} {:>8} {:>4} {:>8} {:>7} {:>5} {:>4}",
                r.map,
                r.cold_ms,
                r.cached_ms,
                r.static_meshes,
                r.total_triangles,
                r.collision_solid,
                r.probe_volumes,
                sun,
                floors,
                r.warn_count,
                r.err_count
            );
        }
    }
}

/// Scans all `.dem` files in `dir` read-only and prints place names missing from `place_label`.
fn scan_demo_places(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut demos: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dem")))
        .collect();
    demos.sort();

    println!("=== DEMO_PLACES_SCAN demos={} ===", demos.len());
    let mut by_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut demo_count_by_map: BTreeMap<String, usize> = BTreeMap::new();

    for path in &demos {
        let parser = match awpy::Parser::from_file(path) {
            Ok(p) => p,
            Err(e) => {
                println!("  跳过 {:?}：{e}", path.file_name().unwrap_or_default());
                continue;
            }
        };
        let map = parser
            .file_header()
            .ok()
            .and_then(|h| h.map_name)
            .unwrap_or_else(|| "unknown".into());
        let places = match PlaceMap::read(&parser) {
            Ok(p) => p,
            Err(e) => {
                println!("  读取点位失败 ({map})：{e}");
                continue;
            }
        };
        *demo_count_by_map.entry(map.clone()).or_default() += 1;
        let entry = by_map.entry(map).or_default();
        for name in places.names() {
            if !name.is_empty() {
                entry.insert(name.clone());
            }
        }
    }

    let mut all_missing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (map, names) in &by_map {
        let count = demo_count_by_map.get(map).copied().unwrap_or(0);
        let missing: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| place_label(name).is_none())
            .collect();
        println!(
            "  {map} ({count} 场)：唯一点位 {}，已翻译 {}，缺失 {}",
            names.len(),
            names.len() - missing.len(),
            missing.len()
        );
        if !missing.is_empty() {
            println!("    缺失：{}", missing.join(", "));
        }
        for name in missing {
            all_missing
                .entry(name.to_string())
                .or_default()
                .insert(map.clone());
        }
    }
    println!("  汇总缺失点位（跨图去重）：{}", all_missing.len());
    for (name, maps) in &all_missing {
        let ms: Vec<&str> = maps.iter().map(String::as_str).collect();
        println!("    {name}: {}", ms.join(", "));
    }
    Ok(())
}
