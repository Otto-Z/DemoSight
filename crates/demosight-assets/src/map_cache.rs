//! Versioned binary zstd cache for `MapSceneSummary` (A4).
//!
//! File layout (little-endian):
//! - 8 bytes magic `DSMAP001`
//! - 4 bytes format version
//! - 4 bytes header length
//! - header JSON (`MapCacheKey` + the lengths and FNV checksums of the payload's parts)
//! - payload in parts of 16 MiB, each compressed with zstd on its own:
//!   - raw metadata JSON (only scalar/string metadata; no geometry/byte arrays)
//!   - geometry sections written as raw little-endian f32/u32 arrays
//!   - texture/floorplan/radar RGBA written as raw length-prefixed bytes

use crate::resource::{
    MapSceneSummary, MaterialTexture, PreviewTextureSize, RadarData, SceneMesh, WorldNodeSummary,
    on_all_cores,
};
use crate::{AssetError, Cs2Install, PARSER_VERSION, Result};
use serde::{Deserialize, Serialize};

pub const MAP_CACHE_MAGIC: &[u8; 8] = b"DSMAP001";
pub const MAP_CACHE_FORMAT_VERSION: u32 = 29;
pub const MAX_DECOMPRESSED_BYTES: usize = 2 * 1024 * 1024 * 1024;
pub const MAX_COMPRESSED_BYTES: usize = 1024 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
/// The payload is compressed in parts of this size, on as many cores as there are.
const PART_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapCacheKey {
    pub map: String,
    pub vpk_size: u64,
    pub vpk_mtime_unix: u64,
    pub cs2_version: String,
    pub parser_version: u32,
    pub format_version: u32,
    pub preview_size: PreviewTextureSize,
}

impl MapCacheKey {
    pub fn hash_fnv(&self) -> u64 {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        fnv1a64(&bytes)
    }

    /// Stable, filename-safe cache directory key containing map + VPK size/mtime +
    /// confirmed CS2 version + parser/format/preview versions. The full JSON header is
    /// additionally hashed and verified on every decode.
    pub fn cache_key_string(&self) -> String {
        let cs2_hash = fnv1a64(self.cs2_version.as_bytes());
        format!(
            "mapbin-{}-sz{}-mt{}-cs{:016x}-p{}-f{}-pv{}",
            self.map,
            self.vpk_size,
            self.vpk_mtime_unix,
            cs2_hash,
            self.parser_version,
            self.format_version,
            self.preview_size.pixels()
        )
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Read the confirmed CS2 version source: `game/csgo/steam.inf`.
/// Parses ClientVersion and keeps PatchVersion/SourceRevision for diagnostics.
pub fn cs2_version(install: &Cs2Install) -> Option<String> {
    let text = std::fs::read_to_string(install.csgo_dir().join("steam.inf")).ok()?;
    parse_steam_inf_version(&text)
}

pub fn parse_steam_inf_version(text: &str) -> Option<String> {
    let mut client = None;
    let mut patch = None;
    let mut source_revision = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k.eq_ignore_ascii_case("ClientVersion") && !v.is_empty() {
            client = Some(v.to_string());
        } else if k.eq_ignore_ascii_case("PatchVersion") && !v.is_empty() {
            patch = Some(v.to_string());
        } else if k.eq_ignore_ascii_case("SourceRevision") && !v.is_empty() {
            source_revision = Some(v.to_string());
        }
    }
    let client = client?;
    let mut out = format!("ClientVersion={client}");
    if let Some(p) = patch {
        out.push_str(&format!(";PatchVersion={p}"));
    }
    if let Some(s) = source_revision {
        out.push_str(&format!(";SourceRevision={s}"));
    }
    Some(out)
}

pub fn vpk_metadata(install: &Cs2Install, map: &str) -> Option<(u64, u64)> {
    let path = install.map_vpk(map);
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((meta.len(), mtime))
}

pub fn build_map_cache_key(
    install: &Cs2Install,
    map: &str,
    preview_size: PreviewTextureSize,
) -> Option<MapCacheKey> {
    let (vpk_size, vpk_mtime_unix) = vpk_metadata(install, map)?;
    let cs2_version = cs2_version(install)?;
    Some(MapCacheKey {
        map: map.to_ascii_lowercase(),
        vpk_size,
        vpk_mtime_unix,
        cs2_version,
        parser_version: PARSER_VERSION,
        format_version: MAP_CACHE_FORMAT_VERSION,
        preview_size,
    })
}

pub fn map_cache_key(
    install: &Cs2Install,
    map: &str,
    preview_size: PreviewTextureSize,
) -> Option<String> {
    build_map_cache_key(install, map, preview_size).map(|key| key.cache_key_string())
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheHeader {
    key: MapCacheKey,
    key_hash: u64,
    uncompressed_len: usize,
    parts: Vec<Part>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Part {
    compressed_len: usize,
    uncompressed_fnv: u64,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct SceneMetadata {
    map: String,
    world_resource_bytes: usize,
    blocks: Vec<String>,
    external_refs: Vec<String>,
    root_keys: Vec<String>,
    nodes: Vec<WorldNodeSummary>,
    diagnostics: Vec<demosight_domain::Diagnostic>,
    bounds: Option<(demosight_domain::WorldPoint, demosight_domain::WorldPoint)>,
    model_count: usize,
    material_count: usize,
    texture_count: usize,
    gltf_bytes: usize,
    bin_bytes: usize,
    material_names: Vec<String>,
    material_base_textures: Vec<Option<String>>,
    material_normal_textures: Vec<Option<String>>,
    material_orm_textures: Vec<Option<String>>,
    material_alpha: Vec<crate::resource::MaterialAlpha>,
    material_layers: Vec<Option<crate::surface::Layers>>,
    material_clamps: Vec<[bool; 2]>,
    floorplan_size: u32,
    mesh_count: usize,
    backdrop_count: usize,
    material_texture_count: usize,
    radar_meta: Option<RadarMetadata>,
    sun: Option<crate::resource::MapSun>,
    fog: Option<crate::resource::MapFog>,
    /// Its yaw and side; the pixels follow the radar.
    sky: Option<(f32, u32)>,
    /// Width, height and UV scale; raw BC6H bytes follow the sky.
    lightmap: Option<(u32, u32, [f32; 2])>,
    lightmap_directional: Option<(u32, u32, crate::resource::LightmapFormat)>,
    lightmap_direct_shadows: Option<(u32, u32, crate::resource::LightmapFormat)>,
    lightmap_direct_shadows_gamma20: bool,
    light_probes: Option<LightProbesMetadata>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct LightProbesMetadata {
    irrad_dims: (u32, u32, u32, crate::resource::LightmapFormat),
    dlshd_dims: Option<(u32, u32, u32, crate::resource::LightmapFormat)>,
    volumes: Vec<crate::resource::LightProbeVolumeDesc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct RadarMetadata {
    map: String,
    width: u32,
    height: u32,
    pos_x: f32,
    pos_y: f32,
    scale: f32,
    rotate: f32,
    zoom: f32,
    material: String,
}

fn write_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_u64(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn write_f32_array(out: &mut Vec<u8>, values: &[f32]) {
    write_u64(out, values.len() as u64);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn write_vec3_array(out: &mut Vec<u8>, values: &[[f32; 3]]) {
    write_u64(out, values.len() as u64);
    for v in values {
        for c in v {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
}

fn write_vec2_array(out: &mut Vec<u8>, values: &[[f32; 2]]) {
    write_u64(out, values.len() as u64);
    for v in values {
        for c in v {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
}

fn write_u32_array(out: &mut Vec<u8>, values: &[u32]) {
    write_u64(out, values.len() as u64);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn write_mat4(out: &mut Vec<u8>, m: &[[f32; 4]; 4]) {
    for col in m {
        for c in col {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .ok_or_else(|| AssetError::Cache("cache offset overflow".into()))?;
        if end > self.data.len() {
            return Err(AssetError::Cache("cache truncated".into()));
        }
        let out = &self.data[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.at)
    }
    fn count(&mut self, elem_bytes: usize) -> Result<usize> {
        let n = self.u64()?;
        let n = usize::try_from(n).map_err(|_| AssetError::Cache("cache count overflow".into()))?;
        let bytes = n
            .checked_mul(elem_bytes)
            .ok_or_else(|| AssetError::Cache("cache byte count overflow".into()))?;
        if bytes > MAX_DECOMPRESSED_BYTES {
            return Err(AssetError::Cache("cache array exceeds limit".into()));
        }
        if bytes > self.remaining() {
            return Err(AssetError::Cache(
                "cache array exceeds remaining bytes".into(),
            ));
        }
        Ok(n)
    }
    fn bytes(&mut self) -> Result<Vec<u8>> {
        let n = self.count(1)?;
        Ok(self.take(n)?.to_vec())
    }
    fn f32_array(&mut self) -> Result<Vec<f32>> {
        let n = self.count(4)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let b = self.take(4)?;
            out.push(f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        }
        Ok(out)
    }
    fn vec3_array(&mut self) -> Result<Vec<[f32; 3]>> {
        let n = self.count(12)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let b = self.take(12)?;
            out.push([
                f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                f32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            ]);
        }
        Ok(out)
    }
    fn vec2_array(&mut self) -> Result<Vec<[f32; 2]>> {
        let n = self.count(8)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let b = self.take(8)?;
            out.push([
                f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            ]);
        }
        Ok(out)
    }
    fn u32_array(&mut self) -> Result<Vec<u32>> {
        let n = self.count(4)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.u32()?);
        }
        Ok(out)
    }
    fn mat4(&mut self) -> Result<[[f32; 4]; 4]> {
        let mut m = [[0.0f32; 4]; 4];
        for col in &mut m {
            for c in col {
                let b = self.take(4)?;
                *c = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
        }
        Ok(m)
    }
    fn finish(&self) -> Result<()> {
        if self.at != self.data.len() {
            return Err(AssetError::Cache("trailing bytes in cache payload".into()));
        }
        Ok(())
    }
}

/// Encode a full `MapSceneSummary` into the versioned zstd binary cache payload using a
/// header key parsed from the canonical key string (or a synthetic key for tooling).
pub fn encode_map_cache(scene: &MapSceneSummary, expected_key: &str) -> Result<Vec<u8>> {
    let key = if let Some(key) = std::env::var("DEMOSIGHT_A4_CACHE_KEY_JSON")
        .or_else(|_| std::env::var("OTTO_A4_CACHE_KEY_JSON"))
        .ok()
        .and_then(|s| serde_json::from_str::<MapCacheKey>(&s).ok())
        .filter(|k| k.cache_key_string() == expected_key)
    {
        key
    } else {
        MapCacheKey {
            map: scene.map.to_ascii_lowercase(),
            vpk_size: 0,
            vpk_mtime_unix: 0,
            cs2_version: String::new(),
            parser_version: PARSER_VERSION,
            format_version: MAP_CACHE_FORMAT_VERSION,
            preview_size: PreviewTextureSize::default(),
        }
    };
    encode_map_cache_with_key(scene, &key)
}

pub fn encode_map_cache_with_key(scene: &MapSceneSummary, key: &MapCacheKey) -> Result<Vec<u8>> {
    let metadata = SceneMetadata {
        map: scene.map.clone(),
        world_resource_bytes: scene.world_resource_bytes,
        blocks: scene.blocks.clone(),
        external_refs: scene.external_refs.clone(),
        root_keys: scene.root_keys.clone(),
        nodes: scene.nodes.clone(),
        diagnostics: scene.diagnostics.clone(),
        bounds: scene.bounds,
        sun: scene.sun,
        fog: scene.fog,
        sky: scene.sky.as_ref().map(|sky| (sky.yaw_deg, sky.side)),
        lightmap: scene
            .lightmap
            .as_ref()
            .map(|lm| (lm.width, lm.height, lm.uv_scale)),
        lightmap_directional: scene
            .lightmap
            .as_ref()
            .and_then(|lm| lm.directional.as_ref())
            .map(|t| (t.width, t.height, t.format)),
        lightmap_direct_shadows: scene
            .lightmap
            .as_ref()
            .and_then(|lm| lm.direct_shadows.as_ref())
            .map(|t| (t.width, t.height, t.format)),
        lightmap_direct_shadows_gamma20: scene
            .lightmap
            .as_ref()
            .is_some_and(|lm| lm.direct_shadows_gamma20),
        light_probes: scene.light_probes.as_ref().map(|lp| LightProbesMetadata {
            irrad_dims: (
                lp.irradiance.width,
                lp.irradiance.height,
                lp.irradiance.depth,
                lp.irradiance.format,
            ),
            dlshd_dims: lp
                .direct_shadows
                .as_ref()
                .map(|v| (v.width, v.height, v.depth, v.format)),
            volumes: lp.volumes.clone(),
        }),
        model_count: scene.model_count,
        material_count: scene.material_count,
        texture_count: scene.texture_count,
        gltf_bytes: scene.gltf_bytes,
        bin_bytes: scene.bin_bytes,
        material_names: scene.material_names.clone(),
        material_base_textures: scene.material_base_textures.clone(),
        material_normal_textures: scene.material_normal_textures.clone(),
        material_orm_textures: scene.material_orm_textures.clone(),
        material_alpha: scene.material_alpha.clone(),
        material_layers: scene.material_layers.clone(),
        material_clamps: scene.material_clamps.clone(),
        floorplan_size: scene.floorplan_size,
        mesh_count: scene.static_meshes.len(),
        backdrop_count: scene.backdrop.len(),
        material_texture_count: scene.material_textures.len(),
        radar_meta: scene.radar.as_ref().map(|r| RadarMetadata {
            map: r.map.clone(),
            width: r.width,
            height: r.height,
            pos_x: r.pos_x,
            pos_y: r.pos_y,
            scale: r.scale,
            rotate: r.rotate,
            zoom: r.zoom,
            material: r.material.clone(),
        }),
    };
    let mut raw = Vec::new();
    let meta_json = serde_json::to_vec(&metadata)
        .map_err(|e| AssetError::Cache(format!("metadata encode: {e}")))?;
    write_bytes(&mut raw, &meta_json);
    write_bytes(&mut raw, &scene.floorplan);
    write_collision(&mut raw, &scene.collision);
    for mesh in scene.static_meshes.iter().chain(&scene.backdrop) {
        write_mesh(&mut raw, mesh);
    }
    for mt in &scene.material_textures {
        let name = serde_json::to_vec(&mt.name).unwrap_or_default();
        let role = serde_json::to_vec(&mt.role).unwrap_or_default();
        write_bytes(&mut raw, &name);
        write_u32(&mut raw, mt.width);
        write_u32(&mut raw, mt.height);
        write_bytes(&mut raw, &role);
        write_bytes(&mut raw, &mt.rgba);
    }
    if let Some(radar) = &scene.radar {
        write_bytes(&mut raw, &radar.rgba);
    }
    if let Some(sky) = &scene.sky {
        write_bytes(&mut raw, &sky.rgba);
    }
    if let Some(lightmap) = &scene.lightmap {
        write_bytes(&mut raw, &lightmap.bytes);
        if let Some(dir) = &lightmap.directional {
            write_bytes(&mut raw, &dir.bytes);
        }
        if let Some(ds) = &lightmap.direct_shadows {
            write_bytes(&mut raw, &ds.bytes);
        }
    }
    if let Some(lp) = &scene.light_probes {
        write_bytes(&mut raw, &lp.irradiance.bytes);
        if let Some(ds) = &lp.direct_shadows {
            write_bytes(&mut raw, &ds.bytes);
        }
    }
    if raw.len() > MAX_DECOMPRESSED_BYTES {
        return Err(AssetError::Cache(
            "scene payload exceeds 2 GiB limit".into(),
        ));
    }
    let raw_parts: Vec<&[u8]> = raw.chunks(PART_BYTES).collect();
    let compressed = on_all_cores(&raw_parts, |part| {
        let fnv = fnv1a64(part);
        zstd::bulk::compress(part, 3).map(|compressed| (compressed, fnv))
    })
    .into_iter()
    .collect::<std::io::Result<Vec<_>>>()
    .map_err(|e| AssetError::Cache(format!("zstd write: {e}")))?;
    let compressed_len: usize = compressed.iter().map(|(part, _)| part.len()).sum();
    if compressed.len() != raw_parts.len() || compressed_len > MAX_COMPRESSED_BYTES {
        return Err(AssetError::Cache(format!(
            "compressed payload of {compressed_len} bytes exceeds limit"
        )));
    }
    let header = CacheHeader {
        key: key.clone(),
        key_hash: key.hash_fnv(),
        uncompressed_len: raw.len(),
        parts: compressed
            .iter()
            .map(|(part, fnv)| Part {
                compressed_len: part.len(),
                uncompressed_fnv: *fnv,
            })
            .collect(),
    };
    let header_bytes = serde_json::to_vec(&header)
        .map_err(|e| AssetError::Cache(format!("header encode: {e}")))?;
    if header_bytes.len() > MAX_HEADER_BYTES {
        return Err(AssetError::Cache("header exceeds limit".into()));
    }
    let mut out = Vec::with_capacity(16 + header_bytes.len() + compressed_len);
    out.extend_from_slice(MAP_CACHE_MAGIC);
    write_u32(&mut out, MAP_CACHE_FORMAT_VERSION);
    write_u32(&mut out, header_bytes.len() as u32);
    out.extend_from_slice(&header_bytes);
    for (part, _) in &compressed {
        out.extend_from_slice(part);
    }
    Ok(out)
}

/// Decode a binary cache entry, validating magic/version/key/hash/limits/checksum.
pub fn decode_map_cache(bytes: &[u8], expected_key: &str) -> Result<MapSceneSummary> {
    if bytes.len() < 16 || &bytes[0..8] != MAP_CACHE_MAGIC {
        return Err(AssetError::Cache("bad map cache magic".into()));
    }
    let version = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if version != MAP_CACHE_FORMAT_VERSION {
        return Err(AssetError::Cache(format!(
            "unsupported cache version {version}"
        )));
    }
    let header_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    if header_len == 0 || header_len > MAX_HEADER_BYTES || 16 + header_len > bytes.len() {
        return Err(AssetError::Cache("bad cache header length".into()));
    }
    let header: CacheHeader = serde_json::from_slice(&bytes[16..16 + header_len])
        .map_err(|e| AssetError::Cache(format!("header decode: {e}")))?;
    if header.key.cache_key_string() != expected_key || header.key_hash != header.key.hash_fnv() {
        return Err(AssetError::Cache("cache key mismatch".into()));
    }
    if header.key.parser_version != PARSER_VERSION
        || header.key.format_version != MAP_CACHE_FORMAT_VERSION
    {
        return Err(AssetError::Cache("cache version mismatch".into()));
    }
    let compressed = &bytes[16 + header_len..];
    if compressed.len() > MAX_COMPRESSED_BYTES || header.uncompressed_len > MAX_DECOMPRESSED_BYTES {
        return Err(AssetError::Cache("cache length limit violation".into()));
    }
    let raw = decompress(compressed, &header)?;
    let mut reader = Reader::new(&raw);
    let meta_bytes = reader.bytes()?;
    let meta: SceneMetadata = serde_json::from_slice(&meta_bytes)
        .map_err(|e| AssetError::Cache(format!("metadata decode: {e}")))?;
    let floorplan = reader.bytes()?;
    let collision = read_collision(&mut reader)?.unwrap_or_default();
    collision
        .validate()
        .map_err(|e| AssetError::Cache(format!("collision cache invalid: {e}")))?;
    let floorplan_bytes = (meta.floorplan_size as usize)
        .checked_mul(meta.floorplan_size as usize)
        .and_then(|n| n.checked_mul(4));
    if floorplan_bytes != Some(floorplan.len()) && !floorplan.is_empty() {
        return Err(AssetError::Cache("floorplan length mismatch".into()));
    }
    let mut meshes = |count: usize| -> Result<Vec<SceneMesh>> {
        (0..count).map(|_| read_mesh(&mut reader)).collect()
    };
    let static_meshes = meshes(meta.mesh_count)?;
    let backdrop = meshes(meta.backdrop_count)?;
    let mut material_textures =
        Vec::with_capacity(meta.material_texture_count.min(reader.remaining() / 24));
    for _ in 0..meta.material_texture_count {
        let name_bytes = reader.bytes()?;
        let name: String = serde_json::from_slice(&name_bytes)
            .map_err(|e| AssetError::Cache(format!("texture name decode: {e}")))?;
        let width = reader.u32()?;
        let height = reader.u32()?;
        let role_bytes = reader.bytes()?;
        let role: String = serde_json::from_slice(&role_bytes)
            .map_err(|e| AssetError::Cache(format!("texture role decode: {e}")))?;
        let rgba = reader.bytes()?;
        let expected_rgba = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if expected_rgba != Some(rgba.len()) {
            return Err(AssetError::Cache("texture byte length mismatch".into()));
        }
        material_textures.push(MaterialTexture {
            name,
            width,
            height,
            rgba,
            role,
        });
    }
    let radar = match meta.radar_meta {
        Some(r) => {
            let rgba = reader.bytes()?;
            let expected_rgba = (r.width as usize)
                .checked_mul(r.height as usize)
                .and_then(|n| n.checked_mul(4));
            if expected_rgba != Some(rgba.len()) {
                return Err(AssetError::Cache("radar byte length mismatch".into()));
            }
            Some(RadarData {
                map: r.map,
                width: r.width,
                height: r.height,
                rgba,
                pos_x: r.pos_x,
                pos_y: r.pos_y,
                scale: r.scale,
                rotate: r.rotate,
                zoom: r.zoom,
                material: r.material,
            })
        }
        None => None,
    };
    let sky = match meta.sky {
        Some((yaw_deg, side)) => {
            let rgba = reader.bytes()?;
            if rgba.len() as u64 != u64::from(side).pow(2) * 6 * 4 {
                return Err(AssetError::Cache("sky byte length mismatch".into()));
            }
            Some(crate::sky::MapSky {
                yaw_deg,
                side,
                rgba,
            })
        }
        None => None,
    };
    let lightmap = match meta.lightmap {
        Some((width, height, uv_scale)) => {
            let bytes = reader.bytes()?;
            let expected = (u64::from(width.div_ceil(4)))
                .checked_mul(u64::from(height.div_ceil(4)))
                .and_then(|n| n.checked_mul(16))
                .ok_or_else(|| AssetError::Cache("lightmap size overflow".into()))?;
            if bytes.len() as u64 != expected {
                return Err(AssetError::Cache("lightmap byte length mismatch".into()));
            }
            let directional = match meta.lightmap_directional {
                Some((w, h, format)) => {
                    let bytes = reader.bytes()?;
                    let expected = format.checked_expected_level_bytes(w, h).ok_or_else(|| {
                        AssetError::Cache("directional lightmap size overflow".into())
                    })?;
                    if bytes.len() as u64 != expected {
                        return Err(AssetError::Cache(
                            "directional lightmap byte length mismatch".into(),
                        ));
                    }
                    Some(crate::resource::CompressedTexture2d {
                        width: w,
                        height: h,
                        format,
                        bytes,
                    })
                }
                None => None,
            };
            let direct_shadows = match meta.lightmap_direct_shadows {
                Some((w, h, format)) => {
                    let bytes = reader.bytes()?;
                    let expected = format.checked_expected_level_bytes(w, h).ok_or_else(|| {
                        AssetError::Cache("direct light shadows size overflow".into())
                    })?;
                    if bytes.len() as u64 != expected {
                        return Err(AssetError::Cache(
                            "direct light shadows byte length mismatch".into(),
                        ));
                    }
                    Some(crate::resource::CompressedTexture2d {
                        width: w,
                        height: h,
                        format,
                        bytes,
                    })
                }
                None => None,
            };
            Some(crate::resource::MapLightmap {
                width,
                height,
                bytes,
                uv_scale,
                directional,
                direct_shadows,
                direct_shadows_gamma20: meta.lightmap_direct_shadows_gamma20,
            })
        }
        None => None,
    };
    let light_probes = match meta.light_probes {
        Some(lp) => {
            let (w, h, d, fmt) = lp.irrad_dims;
            let bytes = reader.bytes()?;
            let expected = fmt
                .checked_expected_level_bytes(w, h)
                .and_then(|level| level.checked_mul(u64::from(d)))
                .ok_or_else(|| AssetError::Cache("light probe atlas size overflow".into()))?;
            if bytes.len() as u64 != expected {
                return Err(AssetError::Cache(
                    "light probe atlas byte length mismatch".into(),
                ));
            }
            let direct_shadows = match lp.dlshd_dims {
                Some((dw, dh, dd, dfmt)) => {
                    let bytes = reader.bytes()?;
                    let expected = dfmt
                        .checked_expected_level_bytes(dw, dh)
                        .and_then(|level| level.checked_mul(u64::from(dd)))
                        .ok_or_else(|| {
                            AssetError::Cache("light probe shadow atlas size overflow".into())
                        })?;
                    if bytes.len() as u64 != expected {
                        return Err(AssetError::Cache(
                            "light probe shadow atlas byte length mismatch".into(),
                        ));
                    }
                    Some(crate::resource::CompressedVolume {
                        width: dw,
                        height: dh,
                        depth: dd,
                        format: dfmt,
                        bytes,
                    })
                }
                None => None,
            };
            Some(crate::resource::MapLightProbes {
                irradiance: crate::resource::CompressedVolume {
                    width: w,
                    height: h,
                    depth: d,
                    format: fmt,
                    bytes,
                },
                direct_shadows,
                volumes: lp.volumes,
            })
        }
        None => None,
    };
    reader.finish()?;
    Ok(MapSceneSummary {
        map: meta.map,
        world_resource_bytes: meta.world_resource_bytes,
        blocks: meta.blocks,
        external_refs: meta.external_refs,
        root_keys: meta.root_keys,
        nodes: meta.nodes,
        diagnostics: meta.diagnostics,
        static_meshes,
        backdrop,
        bounds: meta.bounds,
        sun: meta.sun,
        fog: meta.fog,
        sky,
        lightmap,
        light_probes,
        model_count: meta.model_count,
        material_count: meta.material_count,
        texture_count: meta.texture_count,
        gltf_bytes: meta.gltf_bytes,
        bin_bytes: meta.bin_bytes,
        floorplan,
        floorplan_size: meta.floorplan_size,
        material_textures,
        material_names: meta.material_names,
        material_base_textures: meta.material_base_textures,
        material_normal_textures: meta.material_normal_textures,
        material_orm_textures: meta.material_orm_textures,
        material_alpha: meta.material_alpha,
        material_layers: meta.material_layers,
        material_clamps: meta.material_clamps,
        radar,
        radar_floors: Vec::new(),
        collision,
    })
}

/// The payload, its parts decompressed and checked on all cores.
fn decompress(compressed: &[u8], header: &CacheHeader) -> Result<Vec<u8>> {
    let mismatch = || AssetError::Cache("decompressed length mismatch".into());
    if header.parts.len() != header.uncompressed_len.div_ceil(PART_BYTES) {
        return Err(mismatch());
    }
    let mut raw = vec![0; header.uncompressed_len];
    let mut rest = compressed;
    let mut work = Vec::with_capacity(header.parts.len());
    for (out, part) in raw.chunks_mut(PART_BYTES).zip(&header.parts) {
        let (packed, after) = rest
            .split_at_checked(part.compressed_len)
            .ok_or_else(|| AssetError::Cache("cache truncated".into()))?;
        rest = after;
        work.push((packed, out, part.uncompressed_fnv));
    }
    if !rest.is_empty() {
        return Err(AssetError::Cache("cache length limit violation".into()));
    }
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let work = std::sync::Mutex::new(work);
    let unpack = || -> Result<()> {
        loop {
            // Taken in its own statement, so that the lock is not held while working.
            let next = work.lock().ok().and_then(|mut work| work.pop());
            let Some((packed, out, fnv)) = next else {
                return Ok(());
            };
            let expected = out.len();
            let len = zstd::bulk::decompress_to_buffer(packed, &mut *out)
                .map_err(|e| AssetError::Cache(format!("zstd decode: {e}")))?;
            if len != expected {
                return Err(mismatch());
            }
            if fnv1a64(out) != fnv {
                return Err(AssetError::Cache("payload checksum mismatch".into()));
            }
        }
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..workers).map(|_| scope.spawn(unpack)).collect();
        workers.into_iter().try_for_each(|worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err(AssetError::Cache("a reader panicked".into())))
        })
    })?;
    Ok(raw)
}

fn write_mesh(out: &mut Vec<u8>, mesh: &SceneMesh) {
    let name = serde_json::to_vec(&mesh.name).unwrap_or_default();
    let material = serde_json::to_vec(&mesh.material).unwrap_or_default();
    write_bytes(out, &name);
    write_bytes(out, &material);
    write_u64(
        out,
        mesh.material_index.map(|i| i as u64).unwrap_or(u64::MAX),
    );
    write_vec3_array(out, &mesh.positions);
    write_vec3_array(out, &mesh.normals);
    write_vec2_array(out, &mesh.uvs);
    write_u32_array(out, &mesh.indices);
    write_mat4(out, &mesh.transform);
    write_f32_array(out, &mesh.color);
    write_f32_array(out, &mesh.blend);
    write_f32_array(out, mesh.over.as_flattened());
    write_f32_array(out, mesh.tints.as_flattened());
    write_vec2_array(out, &mesh.lightmap_uvs);
}

fn read_mesh(reader: &mut Reader) -> Result<SceneMesh> {
    let name_bytes = reader.bytes()?;
    let material_bytes = reader.bytes()?;
    let name: String = serde_json::from_slice(&name_bytes)
        .map_err(|e| AssetError::Cache(format!("mesh name decode: {e}")))?;
    let material: Option<String> = serde_json::from_slice(&material_bytes)
        .map_err(|e| AssetError::Cache(format!("mesh material decode: {e}")))?;
    let mi = reader.u64()?;
    let material_index = if mi == u64::MAX {
        None
    } else {
        Some(usize::try_from(mi).map_err(|_| AssetError::Cache("material index overflow".into()))?)
    };
    let positions = reader.vec3_array()?;
    let normals = reader.vec3_array()?;
    let uvs = reader.vec2_array()?;
    let indices = reader.u32_array()?;
    let transform = reader.mat4()?;
    let color_vec = reader.f32_array()?;
    if color_vec.len() != 4 {
        return Err(AssetError::Cache("mesh color length mismatch".into()));
    }
    let color = [color_vec[0], color_vec[1], color_vec[2], color_vec[3]];
    let blend = reader.f32_array()?;
    let over = reader.f32_array()?.as_chunks().0.to_vec();
    let tints = reader.f32_array()?.as_chunks().0.to_vec();
    let lightmap_uvs = reader.vec2_array()?;
    if indices.iter().any(|&i| i as usize >= positions.len()) {
        return Err(AssetError::Cache("mesh index out of range".into()));
    }
    Ok(SceneMesh {
        name,
        material,
        material_index,
        positions,
        normals,
        uvs,
        indices,
        transform,
        color,
        blend,
        over,
        tints,
        lightmap_uvs,
    })
}

fn write_collision(out: &mut Vec<u8>, scene: &crate::collision::CollisionScene) {
    write_u64(out, scene.mesh_count as u64);
    write_u64(out, scene.hull_count as u64);
    write_u64(out, scene.triangulated_hull_count as u64);
    write_u64(out, scene.unread_hulls as u64);
    write_u64(out, scene.unread_shapes as u64);
    write_vec3_array(out, &scene.vertices);
    write_u64(out, scene.triangles.len() as u64);
    for t in &scene.triangles {
        write_u32(out, t[0]);
        write_u32(out, t[1]);
        write_u32(out, t[2]);
    }
    write_u32_array(out, &scene.triangle_attributes);
    write_u64(out, scene.attributes.len() as u64);
    for attr in &scene.attributes {
        let group = attr.group.as_bytes();
        write_bytes(out, group);
        write_u64(out, attr.interacts_as.len() as u64);
        for layer in &attr.interacts_as {
            write_bytes(out, layer.as_bytes());
        }
    }
    write_u64(out, scene.source.as_ref().map(|_| 1).unwrap_or(0));
    if let Some(source) = &scene.source {
        write_bytes(out, source.as_bytes());
    }
}

fn read_collision(reader: &mut Reader<'_>) -> Result<Option<crate::collision::CollisionScene>> {
    let mesh_count = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision mesh count overflow".into()))?;
    let hull_count = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision hull count overflow".into()))?;
    let triangulated_hull_count = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision hull triangulated count overflow".into()))?;
    let unread_hulls = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision unread hull count overflow".into()))?;
    let unread_shapes = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision unread shape count overflow".into()))?;
    let vertices = reader.vec3_array()?;
    let tri_count = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision triangle count overflow".into()))?;
    if tri_count > MAX_DECOMPRESSED_BYTES / 12 || tri_count > reader.remaining() / 12 {
        return Err(AssetError::Cache(
            "collision triangle count exceeds limit".into(),
        ));
    }
    let mut triangles = Vec::with_capacity(tri_count);
    for _ in 0..tri_count {
        triangles.push([reader.u32()?, reader.u32()?, reader.u32()?]);
    }
    let triangle_attributes = reader.u32_array()?;
    let attr_count = usize::try_from(reader.u64()?)
        .map_err(|_| AssetError::Cache("collision attribute count overflow".into()))?;
    if attr_count > MAX_DECOMPRESSED_BYTES / 16 || attr_count > reader.remaining() / 16 {
        return Err(AssetError::Cache(
            "collision attribute count exceeds limit".into(),
        ));
    }
    let mut attributes = Vec::with_capacity(attr_count);
    for _ in 0..attr_count {
        let group_bytes = reader.bytes()?;
        let group = String::from_utf8(group_bytes)
            .map_err(|e| AssetError::Cache(format!("collision group utf8: {e}")))?;
        let layer_count = usize::try_from(reader.u64()?)
            .map_err(|_| AssetError::Cache("collision layer count overflow".into()))?;
        if layer_count > MAX_DECOMPRESSED_BYTES / 8 || layer_count > reader.remaining() / 8 {
            return Err(AssetError::Cache(
                "collision layer count exceeds limit".into(),
            ));
        }
        let mut interacts_as = Vec::with_capacity(layer_count);
        for _ in 0..layer_count {
            let bytes = reader.bytes()?;
            interacts_as.push(
                String::from_utf8(bytes)
                    .map_err(|e| AssetError::Cache(format!("collision layer utf8: {e}")))?,
            );
        }
        let solid = crate::collision::attribute_is_solid(&group, &interacts_as);
        attributes.push(crate::collision::CollisionAttribute {
            group,
            interacts_as,
            solid,
        });
    }
    let has_source = reader.u64()? != 0;
    let source = if has_source {
        let bytes = reader.bytes()?;
        Some(
            String::from_utf8(bytes)
                .map_err(|e| AssetError::Cache(format!("collision source utf8: {e}")))?,
        )
    } else {
        None
    };
    Ok(Some(crate::collision::CollisionScene {
        vertices,
        triangles,
        triangle_attributes,
        attributes,
        mesh_count,
        hull_count,
        triangulated_hull_count,
        unread_hulls,
        unread_shapes,
        source,
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::WorldPoint;

    fn sample_scene() -> MapSceneSummary {
        MapSceneSummary {
            map: "de_test".into(),
            static_meshes: vec![SceneMesh {
                name: "m".into(),
                material: Some("mat".into()),
                material_index: Some(0),
                positions: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]],
                normals: vec![[0.0, 0.0, 1.0]; 3],
                uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
                indices: vec![0, 1, 2],
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ],
                color: [1.0; 4],
                blend: vec![0.0, 0.5, 1.0],
                over: vec![[2.0, -1.0, 0.25, 0.75]; 3],
                tints: vec![[0.5, 0.25, 1.0, 0.75]; 3],
                lightmap_uvs: vec![[0.1, 0.2], [0.3, 0.4], [0.5, 0.6]],
            }],
            bounds: Some((WorldPoint::ZERO, WorldPoint::new(10.0, 10.0, 10.0))),
            material_textures: vec![MaterialTexture {
                name: "tex".into(),
                width: 2,
                height: 2,
                rgba: vec![255; 16],
                role: "Albedo".into(),
            }],
            sky: Some(crate::sky::MapSky {
                yaw_deg: 47.5,
                side: 1,
                rgba: (0..24).collect(),
            }),
            fog: Some(crate::resource::MapFog {
                color: [136.0, 156.0, 178.0],
                start: 300.0,
                end: 3800.0,
                falloff_exponent: 1.0,
                max_opacity: 1.0,
                strength: 1.0,
                height_fog: true,
                start_height: -500.0,
                end_height: 200.0,
                vertical_exponent: 1.5,
            }),
            lightmap: Some(crate::resource::MapLightmap {
                width: 4,
                height: 4,
                bytes: (0..16).collect(),
                uv_scale: [1.1428397, 1.1428397],
                directional: Some(crate::resource::CompressedTexture2d {
                    width: 4,
                    height: 4,
                    format: crate::resource::LightmapFormat::Bc1,
                    bytes: (0..8).collect(),
                }),
                direct_shadows: Some(crate::resource::CompressedTexture2d {
                    width: 4,
                    height: 4,
                    format: crate::resource::LightmapFormat::Bc4,
                    bytes: (0..8).collect(),
                }),
                direct_shadows_gamma20: true,
            }),
            light_probes: Some(crate::resource::MapLightProbes {
                irradiance: crate::resource::CompressedVolume {
                    width: 4,
                    height: 4,
                    depth: 6,
                    format: crate::resource::LightmapFormat::Bc6h,
                    bytes: (0..96).collect(),
                },
                direct_shadows: Some(crate::resource::CompressedVolume {
                    width: 4,
                    height: 4,
                    depth: 1,
                    format: crate::resource::LightmapFormat::Bc7,
                    bytes: (0..16).collect(),
                }),
                volumes: vec![crate::resource::LightProbeVolumeDesc {
                    origin: [10.0, 20.0, 30.0],
                    angles: [0.0, 45.0, 0.0],
                    box_mins: [-100.0, -100.0, -64.0],
                    box_maxs: [100.0, 100.0, 128.0],
                    edge_fade_dists: [16.0, 16.0, 8.0],
                    indoor_outdoor_level: 1,
                    atlas_size: [4, 4, 1],
                    atlas_offset: [0, 0, 0],
                }],
            }),
            ..Default::default()
        }
    }

    fn sample_key() -> MapCacheKey {
        MapCacheKey {
            map: "de_test".into(),
            vpk_size: 123,
            vpk_mtime_unix: 456,
            cs2_version: "ClientVersion=2000955".into(),
            parser_version: PARSER_VERSION,
            format_version: MAP_CACHE_FORMAT_VERSION,
            preview_size: PreviewTextureSize::P512,
        }
    }

    #[test]
    fn steam_inf_version_reads_confirmed_file_format() {
        let text = "ClientVersion=2000955\nServerVersion=2000955\nPatchVersion=1.42.0.2\nSourceRevision=11349698\n";
        let v = parse_steam_inf_version(text).unwrap();
        assert!(v.contains("ClientVersion=2000955"));
        assert!(v.contains("PatchVersion=1.42.0.2"));
        assert!(parse_steam_inf_version("PatchVersion=1.0").is_none());
    }

    #[test]
    fn key_changes_for_every_required_field() {
        let base = sample_key();
        let mut variants = Vec::new();
        let mut k = base.clone();
        k.map = "de_other".into();
        variants.push(k);
        let mut k = base.clone();
        k.vpk_size += 1;
        variants.push(k);
        let mut k = base.clone();
        k.vpk_mtime_unix += 1;
        variants.push(k);
        let mut k = base.clone();
        k.cs2_version = "ClientVersion=1".into();
        variants.push(k);
        let mut k = base.clone();
        k.parser_version += 1;
        variants.push(k);
        let mut k = base.clone();
        k.format_version += 1;
        variants.push(k);
        let mut k = base.clone();
        k.preview_size = PreviewTextureSize::P1024;
        variants.push(k);
        for v in variants {
            assert_ne!(base.hash_fnv(), v.hash_fnv());
            assert_ne!(base.cache_key_string(), v.cache_key_string());
        }
    }

    #[test]
    fn roundtrip_preserves_geometry_arrays_and_textures() {
        let mut scene = sample_scene();
        scene.backdrop = vec![SceneMesh {
            name: "far".into(),
            ..scene.static_meshes[0].clone()
        }];
        let key = sample_key();
        let bytes = encode_map_cache_with_key(&scene, &key).unwrap();
        let decoded = decode_map_cache(&bytes, &key.cache_key_string()).unwrap();
        assert_eq!(decoded.map, scene.map);
        assert_eq!(decoded.static_meshes, scene.static_meshes);
        assert_eq!(decoded.backdrop, scene.backdrop);
        assert_eq!(decoded.material_textures, scene.material_textures);
        assert_eq!(decoded.bounds, scene.bounds);
        assert_eq!(decoded.fog, scene.fog);
        assert_eq!(decoded.lightmap, scene.lightmap);
        assert_eq!(decoded.light_probes, scene.light_probes);
    }
    #[test]
    fn roundtrip_preserves_collision_mesh_and_rejects_old_version() {
        let mut scene = sample_scene();
        scene.collision = crate::collision::CollisionScene {
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            triangle_attributes: vec![0],
            attributes: vec![crate::collision::CollisionAttribute {
                group: "default".into(),
                interacts_as: vec![],
                solid: true,
            }],
            mesh_count: 1,
            source: Some("maps/de_test/world_physics.vmdl_c".into()),
            ..Default::default()
        };
        let key = sample_key();
        let bytes = encode_map_cache_with_key(&scene, &key).unwrap();
        let decoded = decode_map_cache(&bytes, &key.cache_key_string()).unwrap();
        assert_eq!(decoded.collision, scene.collision);
        let mut old = bytes.clone();
        old[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert!(decode_map_cache(&old, &key.cache_key_string()).is_err());
        let mut bad = scene;
        bad.collision.triangles.push([0, 1, 99]);
        bad.collision.triangle_attributes.push(0);
        assert!(encode_map_cache_with_key(&bad, &key).is_ok());
    }

    #[test]
    fn collision_roundtrip_rejects_invalid_index_and_non_finite() {
        let mut scene = sample_scene();
        scene.collision = crate::collision::CollisionScene {
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            triangle_attributes: vec![0],
            attributes: vec![crate::collision::CollisionAttribute {
                group: "default".into(),
                interacts_as: vec![],
                solid: true,
            }],
            mesh_count: 1,
            source: Some("maps/de_test/world_physics.vmdl_c".into()),
            ..Default::default()
        };
        let key = sample_key();
        let mut bad = scene.clone();
        bad.collision.triangles[0] = [0, 1, 99];
        assert!(bad.collision.validate().is_err());
        let mut bad_raw = scene.clone();
        bad_raw.collision.vertices[0] = [f32::NAN, 0.0, 0.0];
        assert!(bad_raw.collision.validate().is_err());
        let bytes = encode_map_cache_with_key(&scene, &key).unwrap();
        let decoded = decode_map_cache(&bytes, &key.cache_key_string()).unwrap();
        assert_eq!(decoded.collision, scene.collision);
    }
    /// Larger than a part, and not a multiple of one.
    #[test]
    fn a_map_of_several_parts_comes_back_whole() {
        let mut scene = sample_scene();
        let side = 2100u32;
        scene.material_textures.push(MaterialTexture {
            name: "large".into(),
            width: side,
            height: side,
            rgba: (0..side * side)
                .flat_map(|i| (i.wrapping_mul(2_654_435_761) >> 12).to_le_bytes())
                .collect(),
            role: "Data".into(),
        });
        let key = sample_key();
        let bytes = encode_map_cache_with_key(&scene, &key).unwrap();
        let decoded = decode_map_cache(&bytes, &key.cache_key_string()).unwrap();
        assert!(decoded.material_textures == scene.material_textures);
        // In the first part and in the last one, and more than there should be.
        for at in [bytes.len() / 2, bytes.len() - 100] {
            let mut bad = bytes.clone();
            bad[at] ^= 0xFF;
            assert!(decode_map_cache(&bad, &key.cache_key_string()).is_err());
        }
        let longer = [&bytes[..], &[0]].concat();
        assert!(decode_map_cache(&longer, &key.cache_key_string()).is_err());
    }

    #[test]
    fn corrupt_truncated_and_wrong_key_are_rejected() {
        let scene = sample_scene();
        let key = sample_key();
        let bytes = encode_map_cache_with_key(&scene, &key).unwrap();
        assert!(decode_map_cache(&bytes, "wrong-key").is_err());
        assert!(decode_map_cache(&bytes[..bytes.len() / 2], &key.cache_key_string()).is_err());
        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        assert!(decode_map_cache(&bad, &key.cache_key_string()).is_err());
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(decode_map_cache(&bad_magic, &key.cache_key_string()).is_err());
    }

    #[test]
    fn malformed_headers_versions_truncations_and_corrupt_indices_return_err() {
        let mut scene = sample_scene();
        scene.collision = crate::collision::CollisionScene {
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            triangle_attributes: vec![0],
            attributes: vec![crate::collision::CollisionAttribute {
                group: "default".into(),
                interacts_as: vec![],
                solid: true,
            }],
            mesh_count: 1,
            source: Some("maps/de_test/world_physics.vmdl_c".into()),
            ..Default::default()
        };
        let key = sample_key();
        let expected = key.cache_key_string();
        let valid = encode_map_cache_with_key(&scene, &key).unwrap();
        let header_len = u32::from_le_bytes([valid[12], valid[13], valid[14], valid[15]]) as usize;
        let payload_start = 16 + header_len;

        // 1. Bad magic and short buffers.
        for cut in [0usize, 4, 8, 15, 16, payload_start - 1, payload_start] {
            assert!(
                decode_map_cache(&valid[..cut], &expected).is_err(),
                "expected Err for truncation at {cut}"
            );
        }
        let mut bad_magic = valid.clone();
        bad_magic[0..8].copy_from_slice(b"NOTAMAP!");
        assert!(decode_map_cache(&bad_magic, &expected).is_err());

        // 2. Mismatched format version in fixed header.
        for wrong in [
            0u32,
            MAP_CACHE_FORMAT_VERSION - 1,
            MAP_CACHE_FORMAT_VERSION + 1,
        ] {
            let mut bad_ver = valid.clone();
            bad_ver[8..12].copy_from_slice(&wrong.to_le_bytes());
            assert!(
                decode_map_cache(&bad_ver, &expected).is_err(),
                "expected Err for version {wrong}"
            );
        }

        // 3. Invalid header lengths (0, > MAX_HEADER_BYTES, past EOF).
        for bad_len in [0u32, (MAX_HEADER_BYTES + 1) as u32, u32::MAX] {
            let mut bad_hdr = valid.clone();
            bad_hdr[12..16].copy_from_slice(&bad_len.to_le_bytes());
            assert!(
                decode_map_cache(&bad_hdr, &expected).is_err(),
                "expected Err for header_len {bad_len}"
            );
        }

        // 4. Corrupt header JSON and mismatched key/format_version inside JSON header.
        let mut corrupt_json = valid.clone();
        corrupt_json[16] = b'{';
        corrupt_json[17] = b'!';
        assert!(decode_map_cache(&corrupt_json, &expected).is_err());

        // 5. Corrupt mesh vertex index encoded in a valid cache envelope.
        let mut bad_mesh_idx = scene.clone();
        bad_mesh_idx.static_meshes[0].indices[0] = 999;
        let bad_mesh_bytes = encode_map_cache_with_key(&bad_mesh_idx, &key).unwrap();
        assert!(decode_map_cache(&bad_mesh_bytes, &expected).is_err());

        // 6. Corrupt collision triangle index encoded in a valid cache envelope.
        let mut bad_col_idx = scene.clone();
        bad_col_idx.collision.triangles[0] = [0, 1, 999];
        let bad_col_bytes = encode_map_cache_with_key(&bad_col_idx, &key).unwrap();
        assert!(decode_map_cache(&bad_col_bytes, &expected).is_err());

        // 7. Corrupt collision attribute index encoded in a valid cache envelope.
        let mut bad_attr_idx = scene;
        bad_attr_idx.collision.triangle_attributes[0] = 999;
        let bad_attr_bytes = encode_map_cache_with_key(&bad_attr_idx, &key).unwrap();
        assert!(decode_map_cache(&bad_attr_bytes, &expected).is_err());

        // 8. Corrupt zstd payload bytes.
        let mut bad_payload = valid;
        bad_payload[payload_start] ^= 0xff;
        assert!(decode_map_cache(&bad_payload, &expected).is_err());
    }

    #[test]
    fn checked_level_bytes_and_reader_count_reject_overflow_and_overread() {
        let fmt = crate::resource::LightmapFormat::Bc7;
        assert_eq!(fmt.checked_expected_level_bytes(u32::MAX, u32::MAX), None);
        assert_eq!(fmt.expected_level_bytes(u32::MAX, u32::MAX), u64::MAX);

        let mut buf = Vec::new();
        buf.extend_from_slice(&(100u64).to_le_bytes());
        let mut reader = Reader::new(&buf);
        assert!(reader.count(4).is_err());
    }
}
