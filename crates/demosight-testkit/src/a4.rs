//! A4 acceptance tool: real CS2 map binary cache measurements (de_dust2 / de_anubis).

use demosight_assets::resource::{MapLoadOptions, PreviewTextureSize, load_map_scene_with_stats};
use demosight_assets::{Cs2Install, Vfs};
use serde::Serialize;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct CacheArgs {
    pub maps: Vec<String>,
    pub json: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub preview_px: u32,
}

impl Default for CacheArgs {
    fn default() -> Self {
        Self {
            maps: vec!["de_dust2".into(), "de_anubis".into()],
            json: None,
            cache_dir: None,
            preview_px: 512,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CacheMapReport {
    pub map: String,
    pub vfs_mount_ms: u64,
    pub cold_miss_ms: u64,
    pub cold_status: String,
    pub hit1_ms: u64,
    pub hit1_status: String,
    pub hit2_ms: u64,
    pub hit2_status: String,
    pub json_bytes: usize,
    pub binary_bytes: usize,
    pub ratio: f64,
    pub cache_payload_bytes: u64,
    pub cache_entry_dir_bytes: u64,
    pub cache_key_json: String,
    pub cache_key_string: String,
    pub meshes: usize,
    pub triangles: usize,
    pub textures: usize,
    pub preview_size: u32,
    pub cache_hit_le_5s: bool,
    pub ratio_ge_5x: bool,
    pub pass: bool,
}

#[derive(Debug, Serialize)]
pub struct CacheReport {
    pub tool: &'static str,
    pub parser_version: u32,
    pub cs2_version: String,
    pub steam_inf_path: String,
    pub cache_root: String,
    pub preview_size: u32,
    pub maps: Vec<CacheMapReport>,
    pub pass: bool,
}

pub fn run(args: &CacheArgs) -> Result<CacheReport, String> {
    let install = Cs2Install::discover(None).map_err(|e| e.to_string())?;
    let steam_inf = install.csgo_dir().join("steam.inf");
    let cs2_version = demosight_assets::cs2_version(&install)
        .ok_or_else(|| format!("cannot parse CS2 version from {}", steam_inf.display()))?;
    let preview_size = match args.preview_px {
        1024 => PreviewTextureSize::P1024,
        256 => PreviewTextureSize::P256,
        _ => PreviewTextureSize::P512,
    };
    // Acceptance always starts from an isolated cache directory so the cold/miss -> hit
    // trajectory is measured honestly even when the user cache is already warm.
    let cache_root = args.cache_dir.clone().unwrap_or_else(|| {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        demosight_assets::AssetCache::default_dir()
            .join("maps")
            .join(format!("a4-cache-run-{stamp}-{}", std::process::id()))
    });
    let mut reports = Vec::new();
    for map in &args.maps {
        if !install.map_exists(map) {
            return Err(format!("map VPK missing: {map}"));
        }
        let mut vfs = Vfs::new();
        let mount_started = Instant::now();
        vfs.mount_cs2(&install, map).map_err(|e| e.to_string())?;
        let mount_ms = mount_started.elapsed().as_millis() as u64;
        let options = MapLoadOptions { preview_size };
        // Cold (miss): build and persist binary cache.
        let cold_started = Instant::now();
        let (cold, cold_stats) =
            load_map_scene_with_stats(&vfs, map, options, Some(&cache_root), true);
        let cold = cold.map_err(|e| e.to_string())?;
        let cold_ms = cold_started.elapsed().as_millis() as u64;
        if cold.static_meshes.is_empty() {
            return Err(format!("map {map} produced no static meshes"));
        }
        let json_bytes = serde_json::to_vec(&cold).map_err(|e| e.to_string())?.len();
        // Binary payload size on disk (payload.bin inside the entry directory).
        let key_string = cold_stats
            .cache_key_string
            .clone()
            .ok_or_else(|| "cold load did not produce cache key".to_string())?;
        let entry_dir = cache_root.join(&key_string);
        let payload_path = entry_dir.join("payload.bin");
        let binary_bytes = std::fs::metadata(&payload_path)
            .map_err(|e| format!("cache payload missing {}: {e}", payload_path.display()))?
            .len() as usize;
        let entry_dir_bytes = cold_stats.cache_entry_dir_bytes.unwrap_or(0);
        // Warm hits: load fresh VFS each time to model the app's real load path.
        let mut hit_ms = Vec::new();
        let mut hit_status = Vec::new();
        for _ in 0..2 {
            let mut warm_vfs = Vfs::new();
            warm_vfs
                .mount_cs2(&install, map)
                .map_err(|e| e.to_string())?;
            let started = Instant::now();
            let (scene, stats) =
                load_map_scene_with_stats(&warm_vfs, map, options, Some(&cache_root), false);
            let scene = scene.map_err(|e| e.to_string())?;
            if scene.static_meshes.len() != cold.static_meshes.len() {
                return Err(format!("cache hit mesh count mismatch for {map}"));
            }
            hit_ms.push(started.elapsed().as_millis() as u64);
            hit_status.push(stats.cache_status);
        }
        let ratio = if binary_bytes > 0 {
            json_bytes as f64 / binary_bytes as f64
        } else {
            0.0
        };
        let cache_hit_le_5s = hit_ms.iter().all(|ms| *ms <= 5000);
        let ratio_ge_5x = ratio >= 5.0;
        let report = CacheMapReport {
            map: map.clone(),
            vfs_mount_ms: mount_ms,
            cold_miss_ms: cold_ms,
            cold_status: cold_stats.cache_status,
            hit1_ms: hit_ms[0],
            hit1_status: hit_status[0].clone(),
            hit2_ms: hit_ms[1],
            hit2_status: hit_status[1].clone(),
            json_bytes,
            binary_bytes,
            ratio,
            cache_payload_bytes: binary_bytes as u64,
            cache_entry_dir_bytes: entry_dir_bytes,
            cache_key_json: cold_stats.cache_key_json.unwrap_or_default(),
            cache_key_string: key_string,
            meshes: cold.static_meshes.len(),
            triangles: cold.total_triangles(),
            textures: cold.material_textures.len(),
            preview_size: preview_size.pixels(),
            cache_hit_le_5s,
            ratio_ge_5x,
            pass: cache_hit_le_5s && ratio_ge_5x,
        };
        println!(
            "A4_CACHE map={} mount_ms={} cold_ms={} hit1_ms={} hit2_ms={} json_bytes={} binary_bytes={} ratio={:.2} status={}->{}/{} payload={} dir={} key={}",
            report.map,
            report.vfs_mount_ms,
            report.cold_miss_ms,
            report.hit1_ms,
            report.hit2_ms,
            report.json_bytes,
            report.binary_bytes,
            report.ratio,
            report.cold_status,
            report.hit1_status,
            report.hit2_status,
            report.cache_payload_bytes,
            report.cache_entry_dir_bytes,
            report.cache_key_string,
        );
        reports.push(report);
    }
    let pass = reports.iter().all(|r| r.pass);
    let report = CacheReport {
        tool: "a4-cache",
        parser_version: demosight_assets::PARSER_VERSION,
        cs2_version,
        steam_inf_path: steam_inf.display().to_string(),
        cache_root: cache_root.display().to_string(),
        preview_size: preview_size.pixels(),
        maps: reports,
        pass,
    };
    if let Some(path) = &args.json {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_cover_dust2_and_anubis_at_512() {
        let d = CacheArgs::default();
        assert_eq!(
            d.maps,
            vec!["de_dust2".to_string(), "de_anubis".to_string()]
        );
        assert_eq!(d.preview_px, 512);
    }
}
