//! CS2 world export through heatel (pure Rust), then parsing the exported glTF geometry
//! into our own wgpu-friendly mesh structures. Heatel is tested on Dota; CS2 compatibility
//! is reported through diagnostics and partial results are preserved.

use crate::backdrop::Skybox;
use crate::surface::{
    Bake, Blending, GLASS, GLASS_COLOR, Greens, IN_RELIEF, Layers, Paint, Pixels, Placed, Recolour,
    Surface, Tint, alpha_of, clamps, surface_of, water_color,
};
use crate::{AssetError, Result, Vfs};
use demosight_domain::{Diagnostic, DiagnosticSeverity, WorldPoint};

#[derive(Debug, Clone, PartialEq)]
pub struct ResourceSummary {
    pub header_version: u16,
    pub resource_version: u16,
    pub file_size: u32,
    pub blocks: Vec<String>,
    pub external_refs: Vec<String>,
    pub data_is_kv3: bool,
    pub root_keys: Vec<String>,
    pub data_summary: String,
}

pub fn inspect_resource(bytes: &[u8]) -> Result<ResourceSummary> {
    let resource = heatel::resource::Resource::parse(bytes)
        .map_err(|e| AssetError::Vpk(format!("resource: {e}")))?;
    let blocks: Vec<String> = resource
        .blocks()
        .iter()
        .map(|b| {
            format!(
                "{}:{}@{}",
                String::from_utf8_lossy(&b.kind),
                b.size,
                b.offset
            )
        })
        .collect();
    let external_refs = resource
        .external_refs()
        .map(|v| v.into_iter().map(|r| r.name).collect())
        .unwrap_or_default();
    let mut data_is_kv3 = false;
    let mut root_keys = Vec::new();
    let mut data_summary = String::new();
    if let Some(data) = resource.block(b"DATA") {
        if heatel::kv3::is_kv3(data) {
            data_is_kv3 = true;
            match heatel::kv3::decode(data) {
                Ok(doc) => {
                    if let Some(obj) = doc.root.as_object() {
                        root_keys = obj.iter().map(|(k, _)| k.to_string()).take(40).collect();
                        data_summary = format!("object members={}", obj.len());
                    } else if let Some(a) = doc.root.as_array() {
                        data_summary = format!("array len={}", a.len());
                    }
                }
                Err(e) => data_summary = format!("kv3 decode error: {e}"),
            }
        } else {
            data_summary = format!("non-kv3 DATA len={}", data.len());
        }
    }
    Ok(ResourceSummary {
        header_version: 12,
        resource_version: resource.version(),
        file_size: resource.file_size(),
        blocks,
        external_refs,
        data_is_kv3,
        root_keys,
        data_summary,
    })
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct WorldNodeSummary {
    pub name: String,
    pub class: String,
    pub position: Option<WorldPoint>,
    pub references: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneMesh {
    pub name: String,
    pub material: Option<String>,
    pub material_index: Option<usize>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Column-major world transform in Hammer space (Z-up). Identity when absent.
    pub transform: [[f32; 4]; 4],
    pub color: [f32; 4],
    /// How far each vertex is painted with the second layer of the material, 0 to 1. Empty when
    /// the material has one layer.
    pub blend: Vec<f32>,
    /// The texture coordinates of the layers that do not go by `uvs`, how far each vertex is
    /// painted with the third layer and what it adds to the softness of the edges. Empty when none
    /// of this matters.
    pub over: Vec<[f32; 4]>,
    /// What each vertex multiplies `color` by, linear, with 1 for the alpha where that is no
    /// opacity. Empty where they are all white.
    pub tints: Vec<[f32; 4]>,
    /// Lightmap texture coordinates (`_LIGHTMAP_UV` scaled by `m_vLightmapUvScale`). Empty when
    /// the mesh has no baked lightmap UVs.
    pub lightmap_uvs: Vec<[f32; 2]>,
}
impl Default for SceneMesh {
    fn default() -> Self {
        Self {
            name: String::new(),
            material: None,
            material_index: None,
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
            transform: identity(),
            color: [1.0; 4],
            blend: Vec::new(),
            over: Vec::new(),
            tints: Vec::new(),
            lightmap_uvs: Vec::new(),
        }
    }
}
fn identity() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RadarData {
    pub map: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub pos_x: f32,
    pub pos_y: f32,
    pub scale: f32,
    pub rotate: f32,
    pub zoom: f32,
    pub material: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaterialTexture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub role: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MapSceneSummary {
    pub map: String,
    pub world_resource_bytes: usize,
    pub blocks: Vec<String>,
    pub external_refs: Vec<String>,
    pub root_keys: Vec<String>,
    pub nodes: Vec<WorldNodeSummary>,
    pub diagnostics: Vec<Diagnostic>,
    pub static_meshes: Vec<SceneMesh>,
    /// What is seen around the map and never reached, placed as it looks from inside it and up
    /// to some hundred thousand units away. Not part of `bounds`.
    pub backdrop: Vec<SceneMesh>,
    pub bounds: Option<(WorldPoint, WorldPoint)>,
    pub model_count: usize,
    pub material_count: usize,
    pub texture_count: usize,
    pub gltf_bytes: usize,
    pub bin_bytes: usize,
    pub floorplan: Vec<u8>,
    pub floorplan_size: u32,
    pub material_textures: Vec<MaterialTexture>,
    pub material_names: Vec<String>,
    pub material_base_textures: Vec<Option<String>>,
    pub material_normal_textures: Vec<Option<String>>,
    pub material_orm_textures: Vec<Option<String>>,
    /// How each material uses alpha. Empty means every material is opaque.
    pub material_alpha: Vec<MaterialAlpha>,
    /// The layers painted over each material's own textures, for the few that have any.
    pub material_layers: Vec<Option<Layers>>,
    /// Along which axes the textures of each material do not repeat. Empty when all of them do.
    pub material_clamps: Vec<[bool; 2]>,
    pub radar: Option<RadarData>,
    /// The radar pictures of a map with rooms above each other, from the highest floor down.
    /// Empty when `radar` is the only one. Not kept in the map cache.
    #[serde(skip)]
    pub radar_floors: Vec<crate::radar::RadarFloor>,
    pub collision: crate::collision::CollisionScene,
    pub sun: Option<MapSun>,
    pub fog: Option<MapFog>,
    pub sky: Option<crate::sky::MapSky>,
    pub lightmap: Option<MapLightmap>,
    pub light_probes: Option<MapLightProbes>,
}

impl MapSceneSummary {
    /// Let go of what only the graphics card needs, once it has it: with uncompressed textures
    /// that is most of a map. Freeing it takes a while, so another thread does that.
    pub fn release_uploaded(&mut self) {
        let done = (
            std::mem::take(&mut self.static_meshes),
            std::mem::take(&mut self.backdrop),
            std::mem::take(&mut self.material_textures),
            self.sky.take(),
            self.lightmap.take(),
            self.light_probes.take(),
        );
        std::thread::spawn(move || drop(done));
    }
}

/// GPU block-compressed format stored in lightmap and light probe textures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LightmapFormat {
    Bc1,
    Bc4,
    Bc5,
    Bc6h,
    Bc7,
}

impl LightmapFormat {
    pub fn from_heatel(format: heatel::texture::PixelFormat) -> Option<Self> {
        use heatel::texture::PixelFormat as P;
        match format {
            P::Bc1 => Some(Self::Bc1),
            P::Bc4 => Some(Self::Bc4),
            P::Bc5 => Some(Self::Bc5),
            P::Bc6h => Some(Self::Bc6h),
            P::Bc7 => Some(Self::Bc7),
            _ => None,
        }
    }

    pub fn block_bytes(self) -> u64 {
        match self {
            Self::Bc1 | Self::Bc4 => 8,
            Self::Bc5 | Self::Bc6h | Self::Bc7 => 16,
        }
    }

    pub fn checked_expected_level_bytes(self, width: u32, height: u32) -> Option<u64> {
        u64::from(width.div_ceil(4))
            .checked_mul(u64::from(height.div_ceil(4)))?
            .checked_mul(self.block_bytes())
    }

    pub fn expected_level_bytes(self, width: u32, height: u32) -> u64 {
        u64::from(width.div_ceil(4))
            .saturating_mul(u64::from(height.div_ceil(4)))
            .saturating_mul(self.block_bytes())
    }
}

/// Block-compressed 2D lightmap texture (single slice, mip 0 or capped mip).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompressedTexture2d {
    pub width: u32,
    pub height: u32,
    pub format: LightmapFormat,
    pub bytes: Vec<u8>,
}

/// Block-compressed 3D volume texture (`depth` stacked 2D slices, mip 0).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompressedVolume {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: LightmapFormat,
    pub bytes: Vec<u8>,
}

/// One `env_light_probe_volume` / `env_combined_light_probe_volume` region inside the atlas.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LightProbeVolumeDesc {
    pub origin: [f32; 3],
    pub angles: [f32; 3],
    pub box_mins: [f32; 3],
    pub box_maxs: [f32; 3],
    pub edge_fade_dists: [f32; 3],
    pub indoor_outdoor_level: i32,
    pub atlas_size: [u32; 3],
    pub atlas_offset: [u32; 3],
}

/// 3D light probe volume atlas and volume descriptors for dynamic objects / players / viewmodels.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapLightProbes {
    pub irradiance: CompressedVolume,
    pub direct_shadows: Option<CompressedVolume>,
    pub volumes: Vec<LightProbeVolumeDesc>,
}

/// Baked irradiance lightmap of a map (`maps/<map>/lightmaps/irradiance.vtex_c`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapLightmap {
    pub width: u32,
    pub height: u32,
    /// Raw BC6H compressed texels for slice 0 (`TextureFormat::Bc6hRgbUfloat` on GPU).
    pub bytes: Vec<u8>,
    pub uv_scale: [f32; 2],
    /// Optional directional irradiance lightmap (`directional_irradiance.vtex_c`, BC1).
    pub directional: Option<CompressedTexture2d>,
    /// Optional direct light shadow mask (`direct_light_shadows.vtex_c`, BC4/BC5/BC7, capped 4096).
    pub direct_shadows: Option<CompressedTexture2d>,
    /// Whether `direct_light_shadows` is stored in gamma 2.0 space (`m_bDirectLightShadowsGamma20`).
    pub direct_shadows_gamma20: bool,
}

fn default_baked_shadow_index() -> i32 {
    -1
}

/// The sun of a map, from its `light_environment`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapSun {
    /// Where its light goes, as view angles.
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    /// 0 to 255. Black where the map has its sun turned off.
    pub color: [f32; 3],
    /// Channel index (`0..=3`) in `direct_light_shadows` / LPV shadow atlas, or `-1` if none.
    #[serde(default = "default_baked_shadow_index")]
    pub baked_shadow_index: i32,
}

/// The gradient fog of a map, from its `env_gradient_fog`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapFog {
    /// 0 to 255 sRGB (`fogcolor`).
    pub color: [f32; 3],
    /// Distance in Hammer units where fog starts (`fogstart`).
    pub start: f32,
    /// Distance in Hammer units where fog reaches `max_opacity` (`fogend`).
    pub end: f32,
    /// Distance curve exponent (`fogfalloffexponent`).
    pub falloff_exponent: f32,
    /// Maximum opacity, 0 to 1 (`fogmaxopacity`).
    pub max_opacity: f32,
    /// Overall strength multiplier, 0 to 1 (`fogstrength`).
    pub strength: f32,
    /// Whether height gradient attenuation is enabled (`heightfog`).
    pub height_fog: bool,
    /// Hammer Z where height fog is strongest (`fogstartheight`).
    pub start_height: f32,
    /// Hammer Z where height fog fades out (`fogendheight`).
    pub end_height: f32,
    /// Height curve exponent (`fogverticalexponent`).
    pub vertical_exponent: f32,
}

/// glTF `alphaMode`. The matching factor travels in `SceneMesh::color[3]`: the cutoff for
/// `Mask`, the opacity for `Blend`, and 1 for `Opaque`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum MaterialAlpha {
    #[default]
    Opaque,
    /// Texels below the cutoff are not drawn at all (foliage, fences).
    Mask,
    /// Drawn over the opaque world with the texture's opacity (glass, decals).
    Blend,
    /// Doubles what is behind it times its own colour: the middle grey of the texture changes
    /// nothing, and an opacity of 0 neither (stains, light that water throws on walls).
    Modulate,
    /// Adds its colour times its opacity to what is behind it (flames, falling water).
    Add,
}

impl MaterialAlpha {
    /// Whether it is drawn over the opaque world, which it does not hide.
    pub fn goes_over(self) -> bool {
        matches!(self, Self::Blend | Self::Modulate | Self::Add)
    }
}

/// Preview texture maximum side (A4). 512 is the default; 1024 is selectable.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PreviewTextureSize {
    P256,
    #[default]
    P512,
    P1024,
}

impl PreviewTextureSize {
    pub fn pixels(self) -> u32 {
        match self {
            Self::P256 => 256,
            Self::P512 => 512,
            Self::P1024 => 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MapLoadOptions {
    pub preview_size: PreviewTextureSize,
}

impl MapSceneSummary {
    /// Load a map scene with the default preview tier (512 px) and binary zstd cache.
    pub fn load(vfs: &Vfs, map: &str) -> Result<Self> {
        Self::load_with_options(vfs, map, MapLoadOptions::default())
    }

    pub fn load_with_options(vfs: &Vfs, map: &str, load_options: MapLoadOptions) -> Result<Self> {
        let (result, _) = load_map_scene_with_stats(vfs, map, load_options, None, true);
        result
    }
    pub fn total_vertices(&self) -> usize {
        self.static_meshes.iter().map(|m| m.positions.len()).sum()
    }
    pub fn total_triangles(&self) -> usize {
        self.static_meshes.iter().map(|m| m.indices.len() / 3).sum()
    }
}

/// Timing/diagnostic result for cache-aware map loading (used by A4 cache acceptance).
#[derive(Debug, Clone, Default)]
pub struct MapLoadStats {
    pub cache_status: String,
    pub scene_load_ms: u64,
    pub cache_key_json: Option<String>,
    pub cache_key_string: Option<String>,
    pub cache_entry_dir_bytes: Option<u64>,
    pub cache_payload_bytes: Option<u64>,
    pub preview_size: u32,
}

/// Load a map scene and report cache hit/miss timing and key metadata. `cache_root` overrides
/// the normal user cache directory only for isolated acceptance measurements.
pub fn load_map_scene_with_stats(
    vfs: &Vfs,
    map: &str,
    load_options: MapLoadOptions,
    cache_root: Option<&std::path::Path>,
    persist_cache: bool,
) -> (Result<MapSceneSummary>, MapLoadStats) {
    let started = std::time::Instant::now();
    let root = cache_root
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| crate::AssetCache::default_dir().join("maps"));
    let cache = crate::AssetCache::new(&root);
    let mut stats = MapLoadStats {
        cache_status: "uncached".into(),
        preview_size: load_options.preview_size.pixels(),
        ..Default::default()
    };
    let mut out = MapSceneSummary {
        map: map.to_string(),
        ..MapSceneSummary::default()
    };
    out.radar = load_official_radar(vfs, map);
    if let Some(radar) = &out.radar {
        out.radar_floors = crate::radar::load_radar_floors(vfs, map, radar);
    }
    let mut cache_key: Option<crate::map_cache::MapCacheKey> = None;
    if let Some(install) = vfs.install() {
        if let Some(key) =
            crate::map_cache::build_map_cache_key(install, map, load_options.preview_size)
        {
            let key_string = key.cache_key_string();
            stats.cache_key_string = Some(key_string.clone());
            stats.cache_key_json = serde_json::to_string(&key).ok();
            if let Some(bytes) = cache.get(&key_string) {
                stats.cache_payload_bytes = Some(bytes.len() as u64);
                stats.cache_entry_dir_bytes = dir_bytes(&root.join(&key_string));
                match crate::map_cache::decode_map_cache(&bytes, &key_string) {
                    Ok(mut cached) => {
                        cached.radar_floors = std::mem::take(&mut out.radar_floors);
                        cached.diagnostics.push(Diagnostic::info(
                            "assets",
                            "MAP_CACHE_HIT",
                            "3D 地图缓存命中",
                            format!(
                                "已从本地二进制缓存加载 {}（{} 个网格，{} 张材质贴图）",
                                map,
                                cached.static_meshes.len(),
                                cached.material_textures.len()
                            ),
                        ));
                        stats.cache_status = "hit".into();
                        stats.scene_load_ms = started.elapsed().as_millis() as u64;
                        return (Ok(cached), stats);
                    }
                    Err(reason) => {
                        out.diagnostics.push(Diagnostic::warning(
                            "assets",
                            "MAP_CACHE_CORRUPT_REBUILT",
                            "地图缓存损坏，已重建",
                            reason.to_string(),
                        ));
                        stats.cache_status = "corrupt_rebuilt".into();
                    }
                }
            } else {
                stats.cache_status = "miss".into();
            }
            cache_key = Some(key);
        } else {
            out.diagnostics.push(Diagnostic::warning(
                "assets",
                "CS2_VERSION_UNAVAILABLE",
                "无法读取 CS2 版本号，本次不读写地图缓存",
                "game/csgo/steam.inf 缺失或无法解析 ClientVersion",
            ));
        }
    }
    // Uncached parse path (same algorithm as the original MapSceneSummary::load).
    let parsed = load_scene_uncached(vfs, map, load_options.preview_size, &mut out);
    if parsed.is_ok()
        && persist_cache
        && !out.static_meshes.is_empty()
        && let Some(key) = cache_key.as_ref()
    {
        let key_string = key.cache_key_string();
        let written = crate::map_cache::encode_map_cache_with_key(&out, key)
            .and_then(|bytes| cache.put(&key_string, &bytes).map(|_| bytes.len()));
        match written {
            Ok(len) => {
                stats.cache_payload_bytes = Some(len as u64);
                stats.cache_entry_dir_bytes = dir_bytes(&root.join(&key_string));
                // Every update of the game or the player makes a new entry of 100 to 400 MB.
                cache.remove_others(&format!("mapbin-{}-", key.map), &key_string);
            }
            Err(reason) => out.diagnostics.push(Diagnostic::warning(
                "assets",
                "MAP_CACHE_NOT_WRITTEN",
                "地图缓存没有写入，下次打开这张图仍会较慢",
                reason.to_string(),
            )),
        }
    }
    stats.scene_load_ms = started.elapsed().as_millis() as u64;
    (parsed.map(|()| out), stats)
}

fn dir_bytes(dir: &std::path::Path) -> Option<u64> {
    let mut total = 0u64;
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    Some(total)
}

fn load_scene_uncached(
    vfs: &Vfs,
    map: &str,
    preview_size: PreviewTextureSize,
    out: &mut MapSceneSummary,
) -> Result<()> {
    // The walls to collide with and those to look at are read from different files.
    let ((collision, collision_diag), drawn) = std::thread::scope(|scope| {
        let collision = scope.spawn(|| crate::collision::CollisionScene::load_from_vfs(vfs, map));
        let drawn = load_drawn_scene(vfs, map, preview_size, out);
        let collision = collision.join().unwrap_or_else(|_| {
            let failed = format!("PHYSICS_READ_FAILED {map}: panicked");
            (Default::default(), vec![failed])
        });
        (collision, drawn)
    });
    out.collision = collision;
    for detail in collision_diag {
        if detail.starts_with("PHYSICS_UNREAD_SHAPES") || detail.starts_with("PHYSICS_NO_TRIANGLES")
        {
            out.diagnostics.push(Diagnostic::warning(
                "assets",
                "MAP_PHYSICS_PARTIAL",
                "地图物理资源不完整",
                detail,
            ));
        } else {
            out.diagnostics.push(Diagnostic::warning(
                "assets",
                "MAP_PHYSICS_UNAVAILABLE",
                "无法读取地图物理碰撞资源，弹道将标注为估算",
                detail,
            ));
        }
    }
    drawn
}

/// All of the map that is seen.
fn load_drawn_scene(
    vfs: &Vfs,
    map: &str,
    preview_size: PreviewTextureSize,
    out: &mut MapSceneSummary,
) -> Result<()> {
    let map_path = format!("maps/{map}.vmap_c");
    let bytes = match vfs.read(&map_path) {
        Ok(b) => b,
        Err(e) => {
            out.diagnostics.push(Diagnostic::error(
                "assets",
                "MAP_RESOURCE_MISSING",
                "地图主资源不存在",
                e.to_string(),
            ));
            return Ok(());
        }
    };
    out.world_resource_bytes = bytes.len();
    let resource = match heatel::resource::Resource::parse(&bytes) {
        Ok(r) => r,
        Err(e) => {
            out.diagnostics.push(Diagnostic::error(
                "assets",
                "MAP_RESOURCE_INVALID",
                "地图主资源解析失败",
                e.to_string(),
            ));
            return Ok(());
        }
    };
    out.blocks = resource
        .blocks()
        .iter()
        .map(|b| {
            format!(
                "{}:{}@{}",
                String::from_utf8_lossy(&b.kind),
                b.size,
                b.offset
            )
        })
        .collect();
    out.external_refs = resource
        .external_refs()
        .map(|v| v.into_iter().map(|r| r.name).collect())
        .unwrap_or_default();
    if let Some(data) = resource.block(b"DATA")
        && heatel::kv3::is_kv3(data)
        && let Ok(doc) = heatel::kv3::decode(data)
        && let Some(obj) = doc.root.as_object()
    {
        out.root_keys = obj.iter().map(|(k, _)| k.to_string()).take(60).collect();
    }
    let Some(install) = vfs.install().cloned() else {
        out.diagnostics.push(Diagnostic::warning(
            "assets",
            "NO_INSTALL_CONTEXT",
            "未提供 CS2 安装上下文，跳过 3D 世界导出",
            "只有资源统计可用",
        ));
        return Ok(());
    };
    let src = heatel::DirSource::new(install.csgo_dir());
    let mut opened = Vec::new();
    for pkg in vfs.packages() {
        if let Ok(v) = heatel::Vpk::open(&src, &pkg.relative_to_csgo) {
            opened.push(v);
        }
    }
    if opened.is_empty() {
        out.diagnostics.push(Diagnostic::warning(
            "assets",
            "HEATEL_VPK_OPEN_FAILED",
            "世界导出器无法打开资源包",
            "跳过 3D 世界导出",
        ));
        return Ok(());
    }
    let packages: Vec<&heatel::Vpk> = opened.iter().collect();
    let world_path = format!("maps/{map}/world.vwrld_c");
    let world_exists = opened
        .iter()
        .any(|v| v.entries().any(|e| e.path() == world_path));
    if !world_exists {
        out.diagnostics.push(Diagnostic::warning(
            "assets",
            "WORLD_RESOURCE_NOT_FOUND",
            "未找到 vwrld_c 世界资源",
            format!("已挂载包中不存在 {world_path}，可能是该地图采用不同的世界资源布局"),
        ));
        return Ok(());
    }
    let env = map_environment(&src, &packages, map);
    out.sun = env.sun;
    out.fog = env.fog;
    out.lightmap = load_map_lightmap(&src, &packages, map, &world_path);
    out.light_probes = load_map_light_probes(
        &src,
        &packages,
        map,
        env.probe_volumes,
        env.probe_atlas_paths,
    );
    out.sky = crate::sky::load(&src, &packages, map);
    if out.sky.is_none() {
        out.diagnostics.push(Diagnostic::warning(
            "assets",
            "MAP_SKY_UNREAD",
            "没有读到地图的天空图",
            "用普通的天空颜色代替",
        ));
    }
    let load = TextureLoad {
        src: &src,
        packages: &packages,
        preview_size,
    };
    read_world(&load, &world_path, out);
    build_floorplan(out);
    add_backdrop(&load, out);
    Ok(())
}

/// Reads the meshes and materials of the world at `path` into `out`.
fn read_world(load: &TextureLoad, path: &str, out: &mut MapSceneSummary) {
    let texture_uri = |vtex: &str| format!("{}.png", vtex.rsplit('/').next().unwrap_or(vtex));
    let world_options = heatel::world::WorldOptions {
        band: None,
        exclude: &[],
        scene: "world",
        bin_uri: "world.bin",
        texture_uri: &texture_uri,
        generator: "DemoSight",
    };
    match heatel::world::export_world(load.src, load.packages, path, &world_options) {
        Ok(exported) => {
            out.gltf_bytes = exported.gltf.len();
            out.bin_bytes = exported.bin.len();
            out.texture_count = exported.textures.len();
            for skipped in &exported.skipped_models {
                out.diagnostics.push(Diagnostic::warning(
                    "assets",
                    "MODEL_SKIPPED",
                    "部分模型未导出",
                    format!("{}: {}", skipped.path, skipped.reason),
                ));
            }
            let exported_textures = exported.textures;
            match parse_gltf(&exported.gltf, &exported.bin, out, &exported_textures, load) {
                Ok(()) => {
                    out.diagnostics.push(Diagnostic::info(
                        "assets",
                        "WORLD_EXPORTED",
                        "3D 世界已导出",
                        format!(
                            "glTF {} 字节，bin {} 字节，{} 个网格，{} 个模型，{} 个材质，{} 个贴图，跳过模型 {} 个",
                            exported.gltf.len(),
                            exported.bin.len(),
                            out.static_meshes.len(),
                            out.model_count,
                            out.material_count,
                            out.texture_count,
                            exported.skipped_models.len()
                        ),
                    ));
                }
                Err(e) => out.diagnostics.push(Diagnostic::error(
                    "assets",
                    "GLTF_PARSE_FAILED",
                    "世界几何解析失败",
                    e.to_string(),
                )),
            }
        }
        Err(e) => out.diagnostics.push(Diagnostic::warning(
            "assets",
            "WORLD_EXPORT_FAILED",
            "CS2 世界资源导出失败",
            format!("heatel 主要针对 Dota 2 验证，CS2 格式可能不同：{e}"),
        )),
    }
}

/// Adds the 3D skybox of the map, if it has one, as the backdrop of `out`.
fn add_backdrop(load: &TextureLoad, out: &mut MapSceneSummary) {
    let mut fail = |reason: String| {
        out.diagnostics.push(Diagnostic::warning(
            "assets",
            "MAP_BACKDROP_UNREAD",
            "没有读到地图四周的远景",
            reason,
        ));
    };
    let skybox = match Skybox::find(load.src, load.packages, &out.map) {
        None => return,
        Some(Err(reason)) => return fail(reason),
        Some(Ok(skybox)) => skybox,
    };
    let mut packages = vec![&skybox.vpk];
    packages.extend(load.packages);
    let load = TextureLoad {
        packages: &packages,
        ..*load
    };
    let mut around = MapSceneSummary::default();
    read_world(&load, &skybox.world_path(), &mut around);
    let problems = std::mem::take(&mut around.diagnostics);
    let problems = problems.into_iter();
    out.diagnostics
        .extend(problems.filter(|d| d.severity != DiagnosticSeverity::Info));
    skybox.place(around, out);
}

/// The `light_environment` and `env_gradient_fog` among the map's entities, read in one pass.
/// Baked irradiance lightmap (`maps/<map>/lightmaps/irradiance.vtex_c`) as raw BC6H slice 0.
fn load_map_lightmap(
    src: &heatel::DirSource,
    packages: &[&heatel::Vpk],
    map: &str,
    world_path: &str,
) -> Option<MapLightmap> {
    let world_bytes = heatel::read_from(src, packages, world_path).ok()?;
    let world_resource = heatel::Resource::parse(&world_bytes).ok()?;
    let data = world_resource.block(b"DATA")?;
    if !heatel::kv3::is_kv3(data) {
        return None;
    }
    let doc = heatel::kv3::decode(data).ok()?;
    let info = doc.root.get("m_worldLightingInfo")?.as_object()?;
    if info.get("m_bHasLightmaps").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    let uv_scale = info
        .get("m_vLightmapUvScale")
        .and_then(|v| v.as_array())
        .and_then(|a| {
            let x = a.first()?.as_f64()? as f32;
            let y = a.get(1)?.as_f64()? as f32;
            if x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 {
                Some([x, y])
            } else {
                None
            }
        })
        .unwrap_or([1.0, 1.0]);
    let find_map_path = |suffix: &str, fallback: String| -> String {
        info.get("m_lightMaps")
            .and_then(|v| v.as_array())
            .and_then(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .find(|p| p.ends_with(&format!("/{suffix}")) || *p == suffix)
            })
            .map(|p| format!("{p}_c"))
            .unwrap_or(fallback)
    };
    let irradiance_path = find_map_path(
        "irradiance.vtex",
        format!("maps/{map}/lightmaps/irradiance.vtex_c"),
    );
    let bytes = heatel::read_from(src, packages, &irradiance_path).ok()?;
    let tex = heatel::Texture::parse_array_slice(&bytes, 0, 8192).ok()?;
    if tex.format() != heatel::texture::PixelFormat::Bc6h {
        return None;
    }
    let level0 = tex.mips().first()?.clone();

    let directional_path = find_map_path(
        "directional_irradiance.vtex",
        format!("maps/{map}/lightmaps/directional_irradiance.vtex_c"),
    );
    let directional = heatel::read_from(src, packages, &directional_path)
        .ok()
        .and_then(|b| heatel::Texture::parse_array_slice(&b, 0, 4096).ok())
        .and_then(|t| {
            if t.format() != heatel::texture::PixelFormat::Bc1 {
                return None;
            }
            let bytes = t.mips().first()?.clone();
            Some(CompressedTexture2d {
                width: t.width(),
                height: t.height(),
                format: LightmapFormat::Bc1,
                bytes,
            })
        });

    let direct_shadows_path = find_map_path(
        "direct_light_shadows.vtex",
        format!("maps/{map}/lightmaps/direct_light_shadows.vtex_c"),
    );
    let direct_shadows = heatel::read_from(src, packages, &direct_shadows_path)
        .ok()
        .and_then(|b| heatel::Texture::parse_array_slice(&b, 0, 4096).ok())
        .and_then(|t| {
            let format = LightmapFormat::from_heatel(t.format())?;
            if !matches!(
                format,
                LightmapFormat::Bc4 | LightmapFormat::Bc5 | LightmapFormat::Bc7
            ) {
                return None;
            }
            let bytes = t.mips().first()?.clone();
            Some(CompressedTexture2d {
                width: t.width(),
                height: t.height(),
                format,
                bytes,
            })
        });

    let direct_shadows_gamma20 = info
        .get("m_bDirectLightShadowsGamma20")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    Some(MapLightmap {
        width: tex.width(),
        height: tex.height(),
        bytes: level0,
        uv_scale,
        directional,
        direct_shadows,
        direct_shadows_gamma20,
    })
}

fn load_map_light_probes(
    src: &heatel::DirSource,
    packages: &[&heatel::Vpk],
    map: &str,
    mut volumes: Vec<LightProbeVolumeDesc>,
    atlas_paths: (Option<String>, Option<String>),
) -> Option<MapLightProbes> {
    if volumes.is_empty() {
        return None;
    }
    let irrad_path = atlas_paths
        .0
        .map(|p| {
            if p.ends_with("_c") {
                p
            } else {
                format!("{p}_c")
            }
        })
        .unwrap_or_else(|| format!("maps/{map}/lightmaps/env_light_probe_volume_atlas.vtex_c"));
    let irrad_bytes = heatel::read_from(src, packages, &irrad_path).ok()?;
    let irrad_vol = heatel::Texture::parse_volume(&irrad_bytes).ok()?;
    let irrad_fmt = LightmapFormat::from_heatel(irrad_vol.format)?;
    if irrad_fmt != LightmapFormat::Bc6h || irrad_vol.depth < 6 {
        return None;
    }
    let dlshd_path = atlas_paths
        .1
        .map(|p| {
            if p.ends_with("_c") {
                p
            } else {
                format!("{p}_c")
            }
        })
        .unwrap_or_else(|| {
            format!("maps/{map}/lightmaps/env_light_probe_volume_atlas_dlshd.vtex_c")
        });
    let direct_shadows = heatel::read_from(src, packages, &dlshd_path)
        .ok()
        .and_then(|b| heatel::Texture::parse_volume(&b).ok())
        .and_then(|v| {
            let format = LightmapFormat::from_heatel(v.format)?;
            if format != LightmapFormat::Bc7 {
                return None;
            }
            Some(CompressedVolume {
                width: v.width,
                height: v.height,
                depth: v.depth,
                format,
                bytes: v.bytes,
            })
        });
    // Sort: higher indoor_outdoor_level first, then smaller box volume first.
    volumes.sort_by(|a, b| {
        let vol_of = |d: &LightProbeVolumeDesc| -> f32 {
            let sx = (d.box_maxs[0] - d.box_mins[0]).max(0.0);
            let sy = (d.box_maxs[1] - d.box_mins[1]).max(0.0);
            let sz = (d.box_maxs[2] - d.box_mins[2]).max(0.0);
            sx * sy * sz
        };
        b.indoor_outdoor_level
            .cmp(&a.indoor_outdoor_level)
            .then_with(|| vol_of(a).total_cmp(&vol_of(b)))
    });
    volumes.truncate(320);
    Some(MapLightProbes {
        irradiance: CompressedVolume {
            width: irrad_vol.width,
            height: irrad_vol.height,
            depth: irrad_vol.depth,
            format: irrad_fmt,
            bytes: irrad_vol.bytes,
        },
        direct_shadows,
        volumes,
    })
}

struct MapEnvironment {
    sun: Option<MapSun>,
    fog: Option<MapFog>,
    probe_volumes: Vec<LightProbeVolumeDesc>,
    probe_atlas_paths: (Option<String>, Option<String>),
}

fn map_environment(
    src: &heatel::DirSource,
    packages: &[&heatel::Vpk],
    map: &str,
) -> MapEnvironment {
    let folder = format!("maps/{map}/");
    let mut sun = None;
    let mut global_fog = None;
    let mut fallback_enabled_fog = None;
    let mut disabled_fog = None;
    let mut probe_volumes = Vec::new();
    let mut probe_irrad_path = None;
    let mut probe_dlshd_path = None;
    for (vpk, entry) in packages
        .iter()
        .flat_map(|vpk| vpk.entries().map(move |entry| (*vpk, entry)))
        .filter(|(_, entry)| entry.ext() == "vents_c" && entry.path().starts_with(&folder))
    {
        let Ok(bytes) = vpk.read(src, entry) else {
            continue;
        };
        let Ok(resource) = heatel::Resource::parse(&bytes) else {
            continue;
        };
        let Ok(lump) = heatel::world::EntityLump::read(&resource) else {
            continue;
        };
        for entity in &lump.entities {
            if sun.is_none() {
                sun = sun_of_entity(entity);
            }
            if let Some((fog, enabled, is_global)) = fog_of_entity(entity) {
                if enabled && is_global && global_fog.is_none() {
                    global_fog = Some(fog);
                } else if enabled && fallback_enabled_fog.is_none() {
                    fallback_enabled_fog = Some(fog);
                } else if disabled_fog.is_none() {
                    disabled_fog = Some(fog);
                }
            }
            if let Some((desc, irrad, dlshd)) = light_probe_of_entity(entity) {
                if probe_irrad_path.is_none() {
                    probe_irrad_path = irrad;
                }
                if probe_dlshd_path.is_none() {
                    probe_dlshd_path = dlshd;
                }
                probe_volumes.push(desc);
            }
        }
    }
    let fog = global_fog.or(fallback_enabled_fog).or(disabled_fog);
    MapEnvironment {
        sun,
        fog,
        probe_volumes,
        probe_atlas_paths: (probe_irrad_path, probe_dlshd_path),
    }
}

fn kv3_i32(entity: &heatel::kv3::Value, key: &str) -> Option<i32> {
    let value = entity.get(key)?;
    match value.as_str() {
        Some(text) => text.trim().parse().ok(),
        None => value.as_i64().map(|n| n as i32),
    }
}

fn light_probe_of_entity(
    entity: &heatel::kv3::Value,
) -> Option<(LightProbeVolumeDesc, Option<String>, Option<String>)> {
    let classname = entity.get("classname")?.as_str()?;
    let fades_at_edges = match classname {
        "env_light_probe_volume" => false,
        "env_combined_light_probe_volume" => true,
        _ => return None,
    };
    let sx = kv3_i32(entity, "light_probe_size_x")?;
    let sy = kv3_i32(entity, "light_probe_size_y")?;
    let sz = kv3_i32(entity, "light_probe_size_z")?;
    if sx <= 0 || sy <= 0 || sz <= 0 {
        return None;
    }
    let box_mins = kv3_vec3(entity, "box_mins")?;
    let box_maxs = kv3_vec3(entity, "box_maxs")?;
    if box_maxs[0] <= box_mins[0] || box_maxs[1] <= box_mins[1] || box_maxs[2] <= box_mins[2] {
        return None;
    }
    let origin = kv3_vec3(entity, "origin").unwrap_or([0.0; 3]);
    let angles = kv3_vec3(entity, "angles").unwrap_or([0.0; 3]);
    let edge_fade_dists = if fades_at_edges {
        kv3_vec3(entity, "edge_fade_dists").unwrap_or([0.0; 3])
    } else {
        [0.0; 3]
    };
    let indoor_outdoor_level = kv3_i32(entity, "indoor_outdoor_level").unwrap_or(0);
    // Written like this in the maps: a small x, but a capital Y and Z.
    let ax = kv3_i32(entity, "light_probe_atlas_x")?;
    let ay = kv3_i32(entity, "light_probe_atlas_Y")?;
    let az = kv3_i32(entity, "light_probe_atlas_Z")?;
    if ax < 0 || ay < 0 || az < 0 {
        return None;
    }
    let irrad = entity
        .get("lightprobetexture")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let dlshd = entity
        .get("lightprobetexture_dlshd")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((
        LightProbeVolumeDesc {
            origin,
            angles,
            box_mins,
            box_maxs,
            edge_fade_dists,
            indoor_outdoor_level,
            atlas_size: [sx as u32, sy as u32, sz as u32],
            atlas_offset: [ax as u32, ay as u32, az as u32],
        },
        irrad,
        dlshd,
    ))
}

fn kv3_f32(entity: &heatel::kv3::Value, key: &str) -> Option<f32> {
    let value = entity.get(key)?;
    match value.as_str() {
        Some(text) => text.trim().parse().ok(),
        None => value.as_f64().map(|n| n as f32),
    }
}

fn kv3_bool(entity: &heatel::kv3::Value, key: &str) -> Option<bool> {
    let value = entity.get(key)?;
    if let Some(b) = value.as_bool() {
        return Some(b);
    }
    match value.as_str() {
        Some("1") | Some("true") | Some("True") => Some(true),
        Some("0") | Some("false") | Some("False") => Some(false),
        _ => value.as_i64().map(|n| n != 0),
    }
}

fn kv3_vec3(entity: &heatel::kv3::Value, key: &str) -> Option<[f32; 3]> {
    let value = entity.get(key)?;
    let list: Vec<f32> = match value.as_str() {
        Some(text) => text
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect(),
        None => value
            .as_array()?
            .iter()
            .filter_map(|n| n.as_f64().map(|n| n as f32))
            .collect(),
    };
    list.get(..3)?.try_into().ok()
}

/// Parses an `env_gradient_fog` entity into `(fog, enabled, is_global)`.
fn fog_of_entity(entity: &heatel::kv3::Value) -> Option<(MapFog, bool, bool)> {
    if entity.get("classname")?.as_str()? != "env_gradient_fog" {
        return None;
    }
    let start_disabled = kv3_bool(entity, "StartDisabled").unwrap_or(false);
    let targetname = entity
        .get("targetname")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let is_global = targetname.trim().is_empty();
    let fog = MapFog {
        color: kv3_vec3(entity, "fogcolor").unwrap_or([128.0, 128.0, 128.0]),
        start: kv3_f32(entity, "fogstart").unwrap_or(0.0),
        end: kv3_f32(entity, "fogend").unwrap_or(10000.0),
        falloff_exponent: kv3_f32(entity, "fogfalloffexponent").unwrap_or(1.0),
        max_opacity: kv3_f32(entity, "fogmaxopacity").unwrap_or(1.0),
        strength: kv3_f32(entity, "fogstrength").unwrap_or(1.0),
        height_fog: kv3_bool(entity, "heightfog").unwrap_or(false),
        start_height: kv3_f32(entity, "fogstartheight").unwrap_or(0.0),
        end_height: kv3_f32(entity, "fogendheight").unwrap_or(1000.0),
        vertical_exponent: kv3_f32(entity, "fogverticalexponent").unwrap_or(1.0),
    };
    Some((fog, !start_disabled, is_global))
}

fn sun_of_entity(entity: &heatel::kv3::Value) -> Option<MapSun> {
    if entity.get("classname")?.as_str()? != "light_environment" {
        return None;
    }
    let [pitch_deg, yaw_deg, _] = kv3_vec3(entity, "angles")?;
    let brightness = kv3_f32(entity, "brightness");
    let color = if brightness == Some(0.0) {
        [0.0; 3]
    } else {
        kv3_vec3(entity, "color").unwrap_or([255.0; 3])
    };
    let mut baked_shadow_index = kv3_i32(entity, "bakedshadowindex")
        .or_else(|| kv3_i32(entity, "bakelightindex"))
        .unwrap_or(-1);
    if kv3_bool(entity, "baked_light_indexing") == Some(false) {
        baked_shadow_index = -1;
    }
    Some(MapSun {
        pitch_deg,
        yaw_deg,
        color,
        baked_shadow_index,
    })
}

fn load_official_radar(vfs: &Vfs, map: &str) -> Option<RadarData> {
    let overview_path = format!("resource/overviews/{map}.txt");
    let text = String::from_utf8_lossy(&vfs.read(&overview_path).ok()?).to_string();
    let get = |key: &str| -> Option<String> {
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with(&format!("\"{key}\"")) {
                let rest = t[key.len() + 2..].trim();
                if let Some(start) = rest.find('\"') {
                    let tail = &rest[start + 1..];
                    if let Some(end) = tail.find('\"') {
                        return Some(tail[..end].to_string());
                    }
                }
            }
        }
        None
    };
    let material = get("material").unwrap_or_else(|| format!("overviews/{map}"));
    let pos_x = get("pos_x").and_then(|v| v.parse::<f32>().ok())?;
    let pos_y = get("pos_y").and_then(|v| v.parse::<f32>().ok())?;
    let scale = get("scale").and_then(|v| v.parse::<f32>().ok())?;
    let rotate = get("rotate")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(0.0);
    let zoom = get("zoom")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0);
    let mut candidates: Vec<String> = Vec::new();
    let mat_name = material.rsplit('/').next().unwrap_or(map);
    candidates.push(format!(
        "panorama/images/overheadmaps/{map}_radar_psd.vtex_c"
    ));
    candidates.push(format!(
        "panorama/images/overheadmaps/{mat_name}_radar_psd.vtex_c"
    ));
    candidates.push(format!("materials/{material}_vtex_c"));
    candidates.push(format!("materials/{material}.vtex_c"));
    for path in candidates {
        if let Ok(bytes) = vfs.read(&path)
            && let Ok(tex) = heatel::Texture::parse(&bytes)
            && let Ok(rgba) = tex.to_rgba8()
            && rgba.len() == (tex.width() as usize) * (tex.height() as usize) * 4
        {
            return Some(RadarData {
                map: map.to_string(),
                width: tex.width(),
                height: tex.height(),
                rgba,
                pos_x,
                pos_y,
                scale,
                rotate,
                zoom,
                material,
            });
        }
    }
    None
}

/// Export a real CS2 agent model (agents/models/...vmdl_c) to GLB using the patched pure-Rust
/// heatel decoder. Returns None on any format/IO failure so callers can keep the placeholder.
pub fn export_agent_glb(install: &crate::Cs2Install, model_path: &str) -> Option<Vec<u8>> {
    export_agent_glb_with_preview(install, model_path, PreviewTextureSize::default())
}

pub fn export_agent_glb_with_preview(
    install: &crate::Cs2Install,
    model_path: &str,
    preview_size: PreviewTextureSize,
) -> Option<Vec<u8>> {
    export_model_with_options(install, model_path, true, &[], preview_size).map(|(glb, _)| glb)
}

/// Export any real CS2 VMDL (agent, weapon, world item or first-person arms) with an explicit
/// skeleton flag and clip request list. `anims` is passed straight through to heatel, so an
/// empty slice writes no animation data at all. Returns GLB bytes and the clip names actually
/// embedded; None on any read/decode failure so callers can keep a procedural placeholder.
pub fn export_model_with_options(
    install: &crate::Cs2Install,
    model_path: &str,
    skeleton: bool,
    anims: &[&str],
    preview_size: PreviewTextureSize,
) -> Option<(Vec<u8>, Vec<String>)> {
    let src = heatel::DirSource::new(install.csgo_dir());
    let vpk = heatel::Vpk::open(&src, "pak01_dir.vpk").ok()?;
    export_model_from(&src, &vpk, model_path, skeleton, anims, None, preview_size)
}

pub(crate) fn export_model_from(
    src: &heatel::DirSource,
    vpk: &heatel::Vpk,
    model_path: &str,
    skeleton: bool,
    anims: &[&str],
    meshes: Option<&[&str]>,
    preview_size: PreviewTextureSize,
) -> Option<(Vec<u8>, Vec<String>)> {
    let texture_uri = |v: &str| format!("{}.png", v.rsplit('/').next().unwrap_or(v));
    let options = heatel::export::ModelOptions {
        meshes,
        skeleton,
        anims,
        ..heatel::export::ModelOptions::new(&texture_uri)
    };
    let mut exported = heatel::export::export_model(src, &[vpk], model_path, &options).ok()?;
    // Decode referenced textures into the GLB so draw paths never touch CS2 VPKs again.
    embed_agent_textures(
        &mut exported.glb,
        &exported.textures,
        src,
        &[vpk],
        preview_size,
    );
    let clips = exported.clips.into_iter().map(|c| c.name).collect();
    Some((exported.glb, clips))
}

/// Compatibility wrapper used by A4/A5 tests and callers that expect only GLB bytes.
pub fn export_agent_glb_with_anims(
    install: &crate::Cs2Install,
    model_path: &str,
    anims: &[&str],
    preview_size: PreviewTextureSize,
) -> Option<Vec<u8>> {
    export_model_with_options(install, model_path, true, anims, preview_size).map(|(glb, _)| glb)
}

/// Export a static worldmodel/weapon/viewmodel mesh without skeleton or animation data.
pub fn export_static_model_glb(
    install: &crate::Cs2Install,
    model_path: &str,
    preview_size: PreviewTextureSize,
) -> Option<Vec<u8>> {
    export_model_with_options(install, model_path, false, &[], preview_size).map(|(glb, _)| glb)
}

/// Append decoded agent textures into a GLB as PNG-free raw RGBA images (name -> width,height,rgba)
/// by extending the JSON with a custom `extras.ottoTextures` map and appending a binary chunk.
fn embed_agent_textures(
    glb: &mut Vec<u8>,
    exported: &[heatel::export::ExportedTexture],
    src: &heatel::DirSource,
    packages: &[&heatel::Vpk],
    preview_size: PreviewTextureSize,
) {
    if glb.len() < 20 {
        return;
    }
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json_end = 20 + json_len;
    if json_end > glb.len() {
        return;
    }
    let mut doc: serde_json::Value = match serde_json::from_slice(&glb[20..json_end]) {
        Ok(v) => v,
        Err(_) => return,
    };
    let load = TextureLoad {
        src,
        packages,
        preview_size,
    };
    let mut bin = Vec::new();
    let mut at = json_end;
    while at + 8 <= glb.len() {
        let len = u32::from_le_bytes(glb[at..at + 4].try_into().unwrap()) as usize;
        let kind = &glb[at + 4..at + 8];
        let start = at + 8;
        let end = start.saturating_add(len);
        if end > glb.len() {
            break;
        }
        if kind == b"BIN\0" {
            bin.extend_from_slice(&glb[start..end]);
            break;
        }
        at = end;
    }
    let mut textures = serde_json::Map::new();
    for tex in exported {
        let Some(texture) = load.exported(tex) else {
            continue;
        };
        let (w, h, preview) = (texture.width, texture.height, texture.rgba);
        let offset = bin.len();
        bin.extend_from_slice(&preview);
        textures.insert(
            tex.uri.clone(),
            serde_json::json!({"width": w, "height": h, "offset": offset, "length": preview.len()}),
        );
    }
    doc["extras"] = serde_json::json!({"ottoTextures": textures, "ottoBinLength": bin.len()});
    let mut json = serde_json::to_vec(&doc).unwrap_or_default();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut out = Vec::with_capacity(20 + json.len() + 8 + bin.len());
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((20 + json.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    *glb = out;
}

fn parse_gltf(
    gltf_bytes: &[u8],
    bin: &[u8],
    out: &mut MapSceneSummary,
    exported_textures: &[heatel::export::ExportedTexture],
    load: &TextureLoad,
) -> Result<()> {
    let doc: serde_json::Value = serde_json::from_slice(gltf_bytes)
        .map_err(|e| AssetError::Vpk(format!("glTF JSON: {e}")))?;
    let accessors = doc
        .get("accessors")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let views = doc
        .get("bufferViews")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let materials = doc
        .get("materials")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    out.material_count = materials.len();
    let nodes = doc
        .get("nodes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    out.model_count = nodes.len();
    let meshes = doc
        .get("meshes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut painted = vec![false; materials.len()];
    let primitives = meshes
        .iter()
        .filter_map(|mesh| mesh.get("primitives")?.as_array())
        .flatten();
    for prim in primitives {
        let index = |value: Option<&serde_json::Value>| Some(value?.as_u64()? as usize);
        let Some(painted) = index(prim.get("material")).and_then(|i| painted.get_mut(i)) else {
            continue;
        };
        if let Some(at) = index(prim.pointer("/attributes/COLOR_0")).filter(|_| !*painted) {
            *painted = read_floats::<4>(&accessors, &views, bin, at, 1.0)?
                .iter()
                .any(|c| Paint::Mixed.tint(*c) != [1.0; 4]);
        }
    }
    let surfaces: Vec<Surface> = materials
        .iter()
        .zip(&painted)
        .map(|(m, painted)| surface_of(m, alpha_of(m).0, *painted))
        .collect();
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for node in &nodes {
        let Some(mesh_idx) = node
            .get("mesh")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize)
        else {
            continue;
        };
        let Some(mesh) = meshes.get(mesh_idx) else {
            continue;
        };
        let node_name = node
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("node")
            .to_string();
        // glTF matrix is column-major; heatel outputs glTF Y-up. Convert to Hammer Z-up at the end.
        let gltf_mat: [f32; 16] = node
            .get("matrix")
            .and_then(|v| v.as_array())
            .map(|a| {
                std::array::from_fn(|i| a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32)
            })
            .unwrap_or([
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]);
        let mat = gltf_node_to_world(&gltf_mat);
        let Some(prims) = mesh.get("primitives").and_then(|v| v.as_array()) else {
            continue;
        };
        for (pi, prim) in prims.iter().enumerate() {
            let Some(attrs) = prim.get("attributes") else {
                continue;
            };
            let Some(pos_idx) = attrs
                .get("POSITION")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
            else {
                continue;
            };
            let material_idx = prim
                .get("material")
                .and_then(|v| v.as_u64())
                .map(|i| i as usize);
            let shader = material_idx
                .and_then(|i| materials.get(i))
                .map_or("", material_shader);
            // Drifting dust and haze: only a faint veil in the game, whose moving masks are not
            // drawn here. Without them these sheets are solid white walls.
            if shader == "csgo_effects.vfx" {
                continue;
            }
            let positions_gltf = read_vec3(&accessors, &views, bin, pos_idx)?;
            let normals_gltf = attrs
                .get("NORMAL")
                .and_then(|v| v.as_u64())
                .map(|v| read_vec3(&accessors, &views, bin, v as usize))
                .transpose()?
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; positions_gltf.len()]);
            let indices = prim
                .get("indices")
                .and_then(|v| v.as_u64())
                .map(|v| read_indices(&accessors, &views, bin, v as usize))
                .transpose()?
                .unwrap_or_else(|| (0..positions_gltf.len() as u32).collect());
            if positions_gltf.is_empty() || indices.len() < 3 {
                continue;
            }
            let surface = material_idx.and_then(|i| surfaces.get(i));
            let paint = surface.map(|s| s.paint).unwrap_or_default();
            let mut tints = Vec::new();
            if let Some(at) = attrs.get("COLOR_0").and_then(|v| v.as_u64())
                && paint != Paint::None
            {
                let alpha = material_idx
                    .and_then(|i| materials.get(i))
                    .map_or(MaterialAlpha::Opaque, |m| alpha_of(m).0);
                tints = read_floats(&accessors, &views, bin, at as usize, 1.0)?
                    .into_iter()
                    .map(|c| paint.tint(c))
                    .collect();
                // For the others the alpha of the colour is not how much of them shows.
                if matches!(alpha, MaterialAlpha::Opaque | MaterialAlpha::Mask) {
                    tints.iter_mut().for_each(|tint| tint[3] = 1.0);
                }
                if tints.iter().all(|tint| *tint == [1.0; 4]) {
                    tints.clear();
                }
            }
            // glTF axes: glTF x=Source y, y=Source z, z=Source x. Convert via demosight-domain.
            let positions: Vec<[f32; 3]> = positions_gltf
                .iter()
                .map(|p| {
                    let w = demosight_domain::gltf_to_world(*p);
                    [w.x, w.y, w.z]
                })
                .collect();
            let normals: Vec<[f32; 3]> = normals_gltf
                .iter()
                .map(|n| demosight_domain::gltf_dir_to_world(*n))
                .collect();
            let coordinates = |placed: Placed| -> Result<Vec<[f32; 2]>> {
                let set = match placed {
                    Placed::First => "TEXCOORD_0",
                    Placed::Second => "TEXCOORD_1",
                    Placed::World => {
                        let placed = positions.iter().zip(&normals);
                        return Ok(placed.map(|(p, n)| seen_along(&mat, *p, *n)).collect());
                    }
                };
                match attrs.get(set).and_then(|v| v.as_u64()) {
                    Some(at) => read_vec2(&accessors, &views, bin, at as usize),
                    None => Ok(Vec::new()),
                }
            };
            let mut uvs = coordinates(surface.map(|s| s.placed).unwrap_or_default())?;
            if let Some([u, v, x, y]) = surface.and_then(|s| s.uv) {
                for uv in &mut uvs {
                    *uv = [uv[0] * u + x, uv[1] * v + y];
                }
            }
            let (mut blend, mut over) = (Vec::new(), Vec::new());
            if let Some(surface) = surface.filter(|s| s.second.is_some()) {
                let mut paint = match attrs.get(BLEND_WEIGHTS).and_then(|v| v.as_u64()) {
                    Some(at) => read_floats::<4>(&accessors, &views, bin, at as usize, 0.0)?,
                    None => Vec::new(),
                };
                paint.resize(positions.len(), NOT_PAINTED);
                let apart = match surface.apart {
                    Some(placed) => coordinates(placed)?,
                    None => Vec::new(),
                };
                blend = paint.iter().map(|p| surface.covered(p[0])).collect();
                let softens = surface.blending != Blending::Threshold;
                let third = |painted| match surface.third {
                    Some(_) => surface.covered(painted),
                    None => 0.0,
                };
                over = paint
                    .iter()
                    .enumerate()
                    .map(|(i, [_, painted, _, softness])| {
                        let [u, v] = apart.get(i).copied().unwrap_or_default();
                        let softness = if softens { *softness } else { 0.0 };
                        [u, v, third(*painted), softness.clamp(0.0, 1.0)]
                    })
                    .collect();
                let softened = over.iter().any(|[.., softness]| *softness > 0.004);
                if surface.third.is_none() && surface.apart.is_none() && !softened {
                    over = Vec::new();
                }
            }
            for p in &positions {
                let wp = transform_point(&mat, *p);
                for k in 0..3 {
                    lo[k] = lo[k].min(wp[k]);
                    hi[k] = hi[k].max(wp[k]);
                }
            }
            let material = material_idx
                .and_then(|i| materials.get(i))
                .and_then(|m| m.get("name"))
                .and_then(|n| n.as_str())
                .map(|s| s.to_string());
            let mut color: [f32; 4] = material_idx
                .and_then(|i| materials.get(i))
                .and_then(|m| m.get("pbrMetallicRoughness"))
                .and_then(|p| p.get("baseColorFactor"))
                .and_then(|v| v.as_array())
                .map(|a| {
                    std::array::from_fn(|i| a.get(i).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32)
                })
                .unwrap_or(if material_idx.is_some() {
                    [1.0; 4]
                } else {
                    MISSING_MATERIAL_COLOR
                });
            if let Some(alpha) = material_idx.and_then(|i| materials.get(i)).map(alpha_of) {
                match alpha {
                    (MaterialAlpha::Opaque, _) => color[3] = 1.0,
                    (MaterialAlpha::Mask, cutoff) => color[3] = cutoff,
                    _ => {
                        color[3] *= material_idx
                            .and_then(|i| materials.get(i)?.pointer(OPACITY_SCALE)?.as_f64())
                            .map_or(1.0, |scale| scale.clamp(0.0, 1.0) as f32)
                    }
                }
            }
            match shader {
                "csgo_black_unlit.vfx" => color = [0.0, 0.0, 0.0, 1.0],
                GLASS if surface.is_none_or(|s| s.base.is_none()) => color = GLASS_COLOR,
                GLASS => color = [1.0; 4],
                _ => {}
            }
            if let Some(water) = material_idx
                .and_then(|i| materials.get(i))
                .and_then(water_color)
            {
                color = water;
            }
            match surface.map(|s| s.tint).unwrap_or_default() {
                Tint::Whole => {}
                // Alpha 0 is how an opaque surface asks for the mask, and less than that how it
                // asks for the hue as well.
                Tint::Masked([r, g, b]) => color = [r, g, b, 0.0],
                Tint::Recoloured(Recolour {
                    by: [r, g, b],
                    amount,
                }) => color = [r, g, b, -amount],
                Tint::Baked if shader == GLASS => {}
                Tint::Baked => color[..3].fill(1.0),
            }
            let lightmap_uvs = match attrs.get("_LIGHTMAP_UV").and_then(|v| v.as_u64()) {
                Some(at) => {
                    let scale = out.lightmap.as_ref().map_or([1.0, 1.0], |lm| lm.uv_scale);
                    read_vec2(&accessors, &views, bin, at as usize)?
                        .into_iter()
                        .map(|[u, v]| [u * scale[0], v * scale[1]])
                        .collect()
                }
                None => Vec::new(),
            };
            out.static_meshes.push(SceneMesh {
                name: format!("{node_name}#{pi}"),
                material,
                material_index: material_idx,
                positions,
                normals,
                uvs,
                indices,
                transform: mat,
                color,
                blend,
                over,
                tints,
                lightmap_uvs,
            });
        }
    }
    if lo[0].is_finite() {
        out.bounds = Some((
            WorldPoint::new(lo[0], lo[1], lo[2]),
            WorldPoint::new(hi[0], hi[1], hi[2]),
        ));
    }
    decode_material_textures(&doc, out, exported_textures, &surfaces, &painted, load);
    Ok(())
}

const OPACITY_SCALE: &str = "/extras/vmat/FloatParams/g_flOpacityScale";

/// The paint of `VertexPaintBlendParams`: how much of the second and third layer shows, wetness.
const BLEND_WEIGHTS: &str = "_TEXCOORD_4";
/// What the game takes for these where a mesh has none.
const NOT_PAINTED: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// A glTF node matrix (column-major, Y-up, metres) as a transform between Hammer positions.
/// Vertices are converted to Hammer axes before they are placed, so the rotation and scale have
/// to be expressed in those axes too, not only the translation.
fn gltf_node_to_world(m: &[f32; 16]) -> [[f32; 4]; 4] {
    let mut out = identity();
    for (axis, column) in out.iter_mut().take(3).enumerate() {
        let mut unit = [0.0; 3];
        unit[axis] = 1.0;
        let d = demosight_domain::world_dir_to_gltf(unit);
        let turned =
            std::array::from_fn(|row| m[row] * d[0] + m[4 + row] * d[1] + m[8 + row] * d[2]);
        column[..3].copy_from_slice(&demosight_domain::gltf_dir_to_world(turned));
    }
    let t = demosight_domain::gltf_to_world([m[12], m[13], m[14]]);
    out[3] = [t.x, t.y, t.z, 1.0];
    out
}

/// Surfaces whose material the game does not ship (`dev/reflectivity_*`): a neutral grey.
const MISSING_MATERIAL_COLOR: [f32; 4] = [0.35, 0.35, 0.35, 1.0];

/// The name of the game shader a map material was made for, empty when it is not recorded.
fn material_shader(material: &serde_json::Value) -> &str {
    material
        .pointer("/extras/vmat/ShaderName")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
}

type AccessorInfo<'a> = (
    &'a [serde_json::Value],
    usize,
    usize,
    &'a [u8],
    usize,
    usize,
);

fn accessor_info<'a>(
    accessors: &'a [serde_json::Value],
    views: &'a [serde_json::Value],
    bin: &'a [u8],
    idx: usize,
) -> Result<AccessorInfo<'a>> {
    let acc = accessors
        .get(idx)
        .ok_or_else(|| AssetError::Vpk(format!("accessor {idx} missing")))?;
    let view_idx = acc.get("bufferView").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let view = views
        .get(view_idx)
        .ok_or_else(|| AssetError::Vpk(format!("bufferView {view_idx} missing")))?;
    let view_offset = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let acc_offset = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = view.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let start = view_offset + acc_offset;
    if start > bin.len() {
        return Err(AssetError::Vpk("accessor out of range".into()));
    }
    Ok((accessors, idx, count, &bin[start..], stride, view_idx))
}

fn read_vec3(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Result<Vec<[f32; 3]>> {
    let (_, _, count, data, stride, _) = accessor_info(accessors, views, bin, idx)?;
    let step = if stride > 0 { stride } else { 12 };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + 12 > data.len() {
            break;
        }
        out.push([
            f32::from_le_bytes(data[o..o + 4].try_into().unwrap()),
            f32::from_le_bytes(data[o + 4..o + 8].try_into().unwrap()),
            f32::from_le_bytes(data[o + 8..o + 12].try_into().unwrap()),
        ]);
    }
    Ok(out)
}
fn read_vec2(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Result<Vec<[f32; 2]>> {
    let (_, _, count, data, stride, _) = accessor_info(accessors, views, bin, idx)?;
    let step = if stride > 0 { stride } else { 8 };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + 8 > data.len() {
            break;
        }
        out.push([
            f32::from_le_bytes(data[o..o + 4].try_into().unwrap()),
            f32::from_le_bytes(data[o + 4..o + 8].try_into().unwrap()),
        ]);
    }
    Ok(out)
}
/// The first `N` components of every vertex of an attribute of floats, and `missing` for those that
/// it does not have.
fn read_floats<const N: usize>(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
    missing: f32,
) -> Result<Vec<[f32; N]>> {
    let (_, _, count, data, stride, _) = accessor_info(accessors, views, bin, idx)?;
    let kind = accessors[idx].get("type").and_then(|kind| kind.as_str());
    let width = match kind {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        _ => 4,
    };
    let step = if stride > 0 { stride } else { width * 4 };
    Ok(data
        .chunks(step)
        .take(count)
        .filter(|vertex| vertex.len() >= width * 4)
        .map(|vertex| {
            let values = vertex[..width * 4].as_chunks().0;
            std::array::from_fn(|i| values.get(i).map_or(missing, |v| f32::from_le_bytes(*v)))
        })
        .collect())
}

fn read_indices(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Result<Vec<u32>> {
    let acc = accessors
        .get(idx)
        .ok_or_else(|| AssetError::Vpk("index accessor missing".into()))?;
    let comp = acc
        .get("componentType")
        .and_then(|v| v.as_u64())
        .unwrap_or(5125);
    let (_, _, count, data, stride, _) = accessor_info(accessors, views, bin, idx)?;
    let elem = match comp {
        5121 => 1,
        5123 => 2,
        _ => 4,
    };
    let step = if stride > 0 { stride } else { elem };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + elem > data.len() {
            break;
        }
        let v = match elem {
            1 => data[o] as u32,
            2 => u16::from_le_bytes([data[o], data[o + 1]]) as u32,
            _ => u32::from_le_bytes(data[o..o + 4].try_into().unwrap()),
        };
        out.push(v);
    }
    Ok(out)
}

/// Nearest-neighbour downsample to at most `max_side` texels for the material preview tier.
fn downsample_rgba(width: u32, height: u32, rgba: &[u8], max_side: u32) -> (u32, u32, Vec<u8>) {
    if width <= max_side && height <= max_side {
        return (width, height, rgba.to_vec());
    }
    let (nw, nh) = if width >= height {
        (max_side, (height * max_side / width.max(1)).max(1))
    } else {
        ((width * max_side / height.max(1)).max(1), max_side)
    };
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            let sx = ((x as u64 * width as u64) / nw as u64).min(width as u64 - 1) as usize;
            let sy = ((y as u64 * height as u64) / nh as u64).min(height as u64 - 1) as usize;
            let src = (sy * width as usize + sx) * 4;
            let dst = (y as usize * nw as usize + x as usize) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    (nw, nh, out)
}

/// Where textures are read from, and how large they are kept.
struct TextureLoad<'a> {
    src: &'a heatel::DirSource,
    packages: &'a [&'a heatel::Vpk],
    preview_size: PreviewTextureSize,
}

impl TextureLoad<'_> {
    /// A game texture (`materials/.../x.vtex`), shrunk to `enlargement` times the preview size.
    fn pixels(
        &self,
        vtex: &str,
        pack: Option<heatel::material::Pack>,
        enlargement: u32,
    ) -> Option<Pixels> {
        let bytes = heatel::read_from(self.src, self.packages, &format!("{vtex}_c")).ok()?;
        let texture = heatel::Texture::parse(&bytes).ok()?;
        let max_side = self.preview_size.pixels() * enlargement;
        let (width, height, mut rgba) = texture.rgba8_within(max_side).ok()?;
        if let Some(pack) = pack {
            pack.apply(&mut rgba);
        }
        // Only a texture without smaller levels is still too large here.
        let (width, height, rgba) = downsample_rgba(width, height, &rgba, max_side);
        Some(Pixels {
            width,
            height,
            rgba,
        })
    }

    fn exported(&self, tex: &heatel::export::ExportedTexture) -> Option<MaterialTexture> {
        let pixels = self.pixels(&tex.vtex, tex.pack, 1)?;
        Some(MaterialTexture {
            name: tex.uri.clone(),
            width: pixels.width,
            height: pixels.height,
            rgba: pixels.rgba,
            role: format!("{:?}", tex.role),
        })
    }
}

/// `make` of every item, in the order given. A map has hundreds of textures, so the work is
/// spread over the CPU cores.
pub(crate) fn on_all_cores<T: Sync, R: Send>(items: &[T], make: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(items.len())
        .max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            return mine;
                        };
                        mine.push((index, make(item)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, made)| made).collect()
}

fn decode_material_textures(
    doc: &serde_json::Value,
    out: &mut MapSceneSummary,
    exported: &[heatel::export::ExportedTexture],
    surfaces: &[Surface],
    painted: &[bool],
    load: &TextureLoad,
) {
    let materials = doc
        .get("materials")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let textures = doc
        .get("textures")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let images = doc
        .get("images")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    // Map glTF material texture slots to image URIs (albedo, normal, metallic-roughness).
    let uri_for_texture = |tex_index: u64| -> Option<String> {
        let img_idx = textures.get(tex_index as usize)?.get("source")?.as_u64()?;
        images
            .get(img_idx as usize)?
            .get("uri")?
            .as_str()
            .map(|s| s.to_string())
    };
    let mut used_uris: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    out.material_names = materials
        .iter()
        .filter_map(|m| {
            m.get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect();
    out.material_alpha = materials.iter().map(|m| alpha_of(m).0).collect();
    out.material_clamps = materials.iter().map(clamps).collect();
    let mut material_base_textures: Vec<Option<String>> = vec![None; materials.len()];
    let mut material_normal_textures: Vec<Option<String>> = vec![None; materials.len()];
    let mut material_orm_textures: Vec<Option<String>> = vec![None; materials.len()];
    let mut bakes: std::collections::BTreeMap<String, &Bake> = std::collections::BTreeMap::new();
    let mut layers = vec![None; materials.len()];
    for (mi, m) in materials.iter().enumerate() {
        let mut base = m
            .get("pbrMetallicRoughness")
            .and_then(|p| p.get("baseColorTexture"))
            .and_then(|b| b.get("index"))
            .and_then(|v| v.as_u64())
            .and_then(uri_for_texture);
        let mut normal = m
            .get("normalTexture")
            .and_then(|b| b.get("index"))
            .and_then(|v| v.as_u64())
            .and_then(uri_for_texture);
        let mut orm = m
            .get("pbrMetallicRoughness")
            .and_then(|p| p.get("metallicRoughnessTexture"))
            .and_then(|b| b.get("index"))
            .and_then(|v| v.as_u64())
            .and_then(uri_for_texture);
        let mut bake = |bake| {
            let name = Bake::name(bake);
            bakes.insert(name.clone(), bake);
            Some(name)
        };
        if let Some(surface) = surfaces.get(mi) {
            if let Some(made) = &surface.base {
                base = bake(made);
            }
            if let Some(made) = &surface.relief {
                normal = bake(made);
                orm = Some(IN_RELIEF.to_string());
            }
            if let Some((made, second)) = &surface.second {
                bake(made);
                let third = surface.third.as_ref().map(|(made, third)| {
                    bake(made);
                    third.clone()
                });
                layers[mi] = Some(Layers {
                    tinted: 1.0,
                    level: surface.level,
                    blending: surface.blending,
                    second: second.clone(),
                    third,
                });
            }
        }
        for uri in [&base, &normal, &orm].into_iter().flatten() {
            used_uris.insert(uri.clone());
        }
        material_base_textures[mi] = base;
        material_normal_textures[mi] = normal;
        material_orm_textures[mi] = orm;
    }
    out.material_base_textures = material_base_textures;
    out.material_normal_textures = material_normal_textures;
    out.material_orm_textures = material_orm_textures;
    // The colours of the vertices and of the seams are for all of a layer alike, as much as its
    // mask is on average.
    let layered: Vec<(&Surface, &mut Layers)> = surfaces
        .iter()
        .zip(&mut layers)
        .zip(painted)
        .filter(|((surface, _), painted)| **painted || surface.masked_seams.contains(&true))
        .filter_map(|((surface, layers), _)| Some((surface, layers.as_mut()?)))
        .collect();
    let mask_texture = |surface: &Surface, bake: &'_ Bake| {
        let wanted = bake.colors_by_mask() || surface.masked_seams.contains(&true);
        bake.mask_texture().filter(|_| wanted).map(str::to_owned)
    };
    // Hundreds of materials have the same few textures.
    let textures: Vec<String> = layered
        .iter()
        .flat_map(|(surface, _)| {
            let bakes = surface.bakes().into_iter().flatten();
            bakes.filter_map(|bake| mask_texture(surface, bake))
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let greens = on_all_cores(&textures, |vtex| Some(load.pixels(vtex, None, 1)?.greens()));
    let greens: std::collections::HashMap<String, Option<Greens>> =
        textures.into_iter().zip(greens).collect();
    for (surface, layers) in layered {
        let [first, second, third] = surface.bakes().map(|bake| {
            bake.map_or([1.0; 2], |bake| {
                let greens = mask_texture(surface, bake).and_then(|vtex| greens[&vtex].as_ref());
                let mask = greens.map_or(1.0, |greens| bake.mask(greens));
                [mask, bake.colored(mask)]
            })
        });
        layers.tinted = first[1];
        let below = [first[0], (first[0] + second[0]) * 0.5];
        let above = [Some(&mut layers.second), layers.third.as_mut()];
        for (i, (layer, own)) in above.into_iter().zip([second, third]).enumerate() {
            let Some(layer) = layer else {
                continue;
            };
            layer.tinted = own[1];
            if let Some(seam) = layer.seam.as_mut().filter(|_| surface.masked_seams[i]) {
                seam.sides[0] *= below[i];
                seam.sides[1] *= own[0];
            }
        }
    }
    out.material_layers = layers;
    let wanted: Vec<&heatel::export::ExportedTexture> = exported
        .iter()
        .filter(|tex| used_uris.contains(&tex.uri))
        .collect();
    let bakes: Vec<&Bake> = bakes.into_values().collect();
    let baked = on_all_cores(&bakes, |bake| {
        bake.run(|vtex| load.pixels(vtex, None, bake.enlargement()))
    });
    let decoded = on_all_cores(&wanted, |tex| load.exported(tex));
    let failed = decoded.iter().filter(|texture| texture.is_none()).count()
        + baked.iter().filter(|made| made.is_empty()).count();
    out.material_textures = decoded.into_iter().flatten().collect();
    out.material_textures.extend(baked.into_iter().flatten());
    // Without the relief there is no roughness in it either.
    let have: std::collections::BTreeSet<&str> = out
        .material_textures
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    for (normal, orm) in out
        .material_normal_textures
        .iter_mut()
        .zip(&mut out.material_orm_textures)
    {
        if orm.as_deref() == Some(IN_RELIEF) && !normal.as_deref().is_some_and(|n| have.contains(n))
        {
            (*normal, *orm) = (None, None);
        }
    }
    let decoded = out.material_textures.len();
    out.diagnostics.push(Diagnostic::info(
        "assets",
        "MATERIAL_TEXTURES_DECODED",
        "材质贴图已解码",
        format!(
            "成功 {} 张，失败 {} 张，材质名 {} 个（albedo/normal/ORM 预览级）",
            decoded,
            failed,
            out.material_names.len()
        ),
    ));
}

fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    let x = m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0];
    let y = m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1];
    let z = m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2];
    [x, y, z]
}

/// The texture coordinates of a point seen along the axis of the world that its surface faces most,
/// 64 units to a texture. `m` places the point and the normal `n` in the world.
fn seen_along(m: &[[f32; 4]; 4], p: [f32; 3], n: [f32; 3]) -> [f32; 2] {
    let [x, y, z] = transform_point(m, p).map(|v| v / 64.0);
    let faces: [f32; 3] =
        std::array::from_fn(|i| (0..3).map(|axis| m[axis][i] * n[axis]).sum::<f32>().abs());
    if faces[0] > faces[1] && faces[0] > faces[2] {
        [y, -z]
    } else if faces[1] > faces[2] {
        [-x, -z]
    } else {
        [-x, y]
    }
}

/// Build a 512x512 RGBA top-down floorplan from transformed world-space triangle edges.
/// This is derived from the same real CS2 map geometry as the 3D view, not a fake placeholder.
fn build_floorplan(out: &mut MapSceneSummary) {
    const N: usize = 512;
    let Some((lo, hi)) = out.bounds else {
        return;
    };
    let (min_x, max_x, min_y, max_y) = (lo.x, hi.x, lo.y, hi.y);
    let w = (max_x - min_x).max(1.0);
    let h = (max_y - min_y).max(1.0);
    let mut px = vec![0u8; N * N * 4];
    for p in px.as_chunks_mut::<4>().0 {
        p[0] = 12;
        p[1] = 17;
        p[2] = 25;
        p[3] = 255;
    }
    let project = |x: f32, y: f32| -> (f32, f32) {
        (
            ((x - min_x) / w) * (N as f32 - 1.0),
            ((max_y - y) / h) * (N as f32 - 1.0),
        )
    };
    let total_tris: usize = out.static_meshes.iter().map(|m| m.indices.len() / 3).sum();
    let stride = (total_tris / 700_000).max(1);
    let mut counter = 0usize;
    for (mi, m) in out.static_meshes.iter().enumerate() {
        let world: Vec<[f32; 3]> = m
            .positions
            .iter()
            .map(|p| transform_point(&m.transform, *p))
            .collect();
        for tri in m.indices.as_chunks::<3>().0 {
            counter += 1;
            if !counter.is_multiple_of(stride) {
                continue;
            }
            let (Some(a), Some(b), Some(c)) = (
                world.get(tri[0] as usize).copied(),
                world.get(tri[1] as usize).copied(),
                world.get(tri[2] as usize).copied(),
            ) else {
                continue;
            };
            let avg_z = (a[2] + b[2] + c[2]) / 3.0;
            let t = ((avg_z - lo.z) / (hi.z - lo.z).max(1.0)).clamp(0.0, 1.0);
            let shade = 0.82 + ((mi * 37 + counter / 97) % 19) as f32 * 0.012;
            let r = ((120.0 + 70.0 * t) * shade).min(245.0) as u8;
            let g = ((146.0 + 78.0 * t) * shade).min(248.0) as u8;
            let bl = ((186.0 + 62.0 * t) * shade).min(252.0) as u8;
            let (ax, ay) = project(a[0], a[1]);
            let (bx, by) = project(b[0], b[1]);
            let (cx, cy) = project(c[0], c[1]);
            let minx = ax.min(bx).min(cx).floor().max(0.0) as i32;
            let maxx = ax.max(bx).max(cx).ceil().min((N - 1) as f32) as i32;
            let miny = ay.min(by).min(cy).floor().max(0.0) as i32;
            let maxy = ay.max(by).max(cy).ceil().min((N - 1) as f32) as i32;
            let area = (bx - ax) * (cy - ay) - (cx - ax) * (by - ay);
            if area.abs() < 1e-5 {
                continue;
            }
            if (maxx - minx) > 360 || (maxy - miny) > 360 {
                continue;
            }
            for y in miny..=maxy {
                for x in minx..=maxx {
                    let px_f = x as f32 + 0.5;
                    let py_f = y as f32 + 0.5;
                    let w0 = ((bx - px_f) * (cy - py_f) - (cx - px_f) * (by - py_f)) / area;
                    let w1 = ((cx - px_f) * (ay - py_f) - (ax - px_f) * (cy - py_f)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                        for dy in -1..=1 {
                            for dx in -1..=1 {
                                let nx = x + dx;
                                let ny = y + dy;
                                if nx >= 0 && nx < N as i32 && ny >= 0 && ny < N as i32 {
                                    let i = ((ny as usize) * N + nx as usize) * 4;
                                    px[i] = r;
                                    px[i + 1] = g;
                                    px[i + 2] = bl;
                                    px[i + 3] = 255;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out.floorplan = px;
    out.floorplan_size = N as u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_transform_places_converted_vertices_where_gltf_does() {
        // Rotated 90 degrees about glTF's up axis, stretched along x, moved in all directions.
        let m = [
            0.0, 0.0, -2.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 3.0, 4.0, 5.0, 1.0,
        ];
        let world = gltf_node_to_world(&m);
        for p in [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.25, -2.0, 7.0]] {
            let placed: [f32; 3] = std::array::from_fn(|r| {
                m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]
            });
            let expected = demosight_domain::gltf_to_world(placed);
            let local = demosight_domain::gltf_to_world(p);
            let got = transform_point(&world, [local.x, local.y, local.z]);
            for (g, e) in got.iter().zip([expected.x, expected.y, expected.z]) {
                assert!((g - e).abs() < 0.01, "{got:?} != {expected:?}");
            }
        }
    }

    fn parsed(doc: &serde_json::Value, floats: &[f32]) -> MapSceneSummary {
        let bin: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut out = MapSceneSummary::default();
        parse_gltf(
            &serde_json::to_vec(doc).unwrap(),
            &bin,
            &mut out,
            &[],
            &TextureLoad {
                src: &heatel::DirSource::new("."),
                packages: &[],
                preview_size: PreviewTextureSize::P512,
            },
        )
        .unwrap();
        out
    }

    #[test]
    fn dust_sheets_are_left_out_and_black_and_glass_get_their_colours() {
        let material = |shader: &str| serde_json::json!({"name": shader, "extras": {"vmat": {"ShaderName": shader}}});
        let primitive =
            |i: usize| serde_json::json!({"attributes": {"POSITION": 0}, "material": i});
        let doc = serde_json::json!({
            "accessors": [{"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": 3}],
            "bufferViews": [{"buffer": 0, "byteLength": 36}],
            "materials": [
                material("csgo_effects.vfx"),
                material("csgo_black_unlit.vfx"),
                material("csgo_glass.vfx"),
                material("csgo_complex.vfx"),
            ],
            "meshes": [{"primitives": (0..4).map(primitive).collect::<Vec<_>>()}],
            "nodes": [{"mesh": 0}],
        });
        let out = parsed(&doc, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let drawn: Vec<_> = out
            .static_meshes
            .iter()
            .map(|m| (m.material_index, m.color))
            .collect();
        assert_eq!(
            drawn,
            [
                (Some(1), [0.0, 0.0, 0.0, 1.0]),
                (Some(2), GLASS_COLOR),
                (Some(3), [1.0; 4]),
            ]
        );
    }

    #[test]
    fn vertices_say_how_far_each_layer_is_painted() {
        let material = |three: i32, set: i32| {
            serde_json::json!({"name": "wall", "extras": {"vmat": {
                "ShaderName": "csgo_environment_blend.vfx",
                "IntParams": {"F_ENABLE_LAYER_3": three, "g_nUVSet2": set},
                "TextureParams": {"g_tColor1": "a", "g_tColor2": "b", "g_tColor3": "c"},
            }}})
        };
        let primitive = |material: usize, paint: serde_json::Value| {
            let mut attributes = serde_json::json!({"POSITION": 0, "NORMAL": 0, "TEXCOORD_1": 3});
            attributes[BLEND_WEIGHTS] = paint;
            serde_json::json!({"attributes": attributes, "material": material})
        };
        let floats = |offset: usize, kind: &str| serde_json::json!({"bufferView": 0, "byteOffset": offset, "componentType": 5126, "type": kind, "count": 3});
        let doc = serde_json::json!({
            "accessors": [
                floats(0, "VEC3"), floats(36, "VEC4"), floats(36, "SCALAR"), floats(84, "VEC2"),
            ],
            "bufferViews": [{"buffer": 0, "byteLength": 108}],
            "materials": [material(0, 1), material(1, 1), material(0, 2)],
            "meshes": [{"primitives": [
                primitive(0, 1.into()),
                primitive(1, 1.into()),
                primitive(1, 2.into()),
                primitive(1, serde_json::Value::Null),
                primitive(2, 2.into()),
            ]}],
            "nodes": [{"mesh": 0}],
        });
        let positions = [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let paint = [1.0, 0.0, 0.0, 0.0, 0.5, 1.0, 0.0, 0.0, 0.0, 0.5, 1.0, 0.25];
        let apart = [2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        let out = parsed(&doc, &[&positions[..], &paint[..], &apart[..]].concat());
        let painted: Vec<_> = out
            .static_meshes
            .iter()
            .map(|m| (&m.blend[..], &m.over[..]))
            .collect();
        let [none, some, all] = [0.0, 0.5, 1.0];
        let over = |apart: [f32; 6], third: [f32; 3], softness: [f32; 3]| {
            [0, 1, 2].map(|i| [apart[i * 2], apart[i * 2 + 1], third[i], softness[i]])
        };
        assert_eq!(
            painted,
            [
                // The paint of the last vertex softens the edge.
                (
                    &[all, some, none][..],
                    &over([0.0; 6], [none; 3], [0.0, 0.0, 0.25])[..]
                ),
                (
                    &[all, some, none],
                    &over([0.0; 6], [none, all, some], [0.0, 0.0, 0.25])
                ),
                (&[all, none, none], &over([0.0; 6], [none; 3], [0.0; 3])),
                // Nobody painted it.
                (&[none; 3], &over([0.0; 6], [none; 3], [1.0; 3])),
                (&[all, none, none], &over(apart, [none; 3], [0.0; 3])),
            ]
        );
        let thirds: Vec<_> = out
            .material_layers
            .iter()
            .map(|layers| layers.as_ref().unwrap().third.is_some())
            .collect();
        assert_eq!(thirds, [false, true, false]);
    }

    #[test]
    fn what_goes_by_the_world_is_seen_along_an_axis() {
        // Turned a quarter around the vertical and moved: what faces east looks north.
        let turned = [
            [0.0, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [64.0, 0.0, 128.0, 1.0],
        ];
        let point = [64.0, 32.0, 0.0];
        assert_eq!(seen_along(&identity(), point, [1.0, 0.0, 0.0]), [0.5, 0.0]);
        assert_eq!(
            seen_along(&identity(), point, [0.0, 0.1, -1.0]),
            [-1.0, 0.5]
        );
        // The point is at 32, 64, 128.
        assert_eq!(seen_along(&turned, point, [1.0, 0.0, 0.0]), [-0.5, -2.0]);
    }

    #[test]
    fn invalid_resource_is_rejected() {
        assert!(inspect_resource(b"not a resource").is_err());
    }
    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_world_export_smoke() {
        let Ok(install) = crate::Cs2Install::discover(None) else {
            println!("no install");
            return;
        };
        let mut vfs = Vfs::new();
        vfs.mount_cs2(&install, "de_dust2").unwrap();
        let scene = MapSceneSummary::load(&vfs, "de_dust2").unwrap();
        println!(
            "scene: world_bytes={} gltf={} bin={} meshes={} verts={} tris={} bounds={:?} models={} mats={} tex={}",
            scene.world_resource_bytes,
            scene.gltf_bytes,
            scene.bin_bytes,
            scene.static_meshes.len(),
            scene.total_vertices(),
            scene.total_triangles(),
            scene.bounds,
            scene.model_count,
            scene.material_count,
            scene.texture_count
        );
        for d in &scene.diagnostics {
            println!(
                "diag: {:?} {} {} - {}",
                d.severity, d.code, d.title, d.detail
            );
        }
        let non_bg = scene
            .floorplan
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| !(p[0] == 14 && p[1] == 19 && p[2] == 28))
            .count();
        println!(
            "floorplan len={} size={} non_bg={} bounds={:?}",
            scene.floorplan.len(),
            scene.floorplan_size,
            non_bg,
            scene.bounds
        );
        if let Some(m) = scene.static_meshes.first() {
            println!(
                "first mesh name={} mat={:?} verts={} idx={} color={:?}",
                m.name,
                m.material,
                m.positions.len(),
                m.indices.len(),
                m.color
            );
        }
    }
    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_character_model_export_smoke() {
        let Ok(install) = crate::Cs2Install::discover(None) else {
            println!("no install");
            return;
        };
        let src = heatel::DirSource::new(install.csgo_dir());
        let vpk = match heatel::Vpk::open(&src, "pak01_dir.vpk") {
            Ok(v) => v,
            Err(e) => {
                println!("vpk open failed: {e}");
                return;
            }
        };
        for path in [
            "characters/models/ctm_fbi/ctm_fbi.vmdl_c",
            "characters/models/tm_balkan/tm_balkan_variantf.vmdl_c",
        ] {
            let texture_uri = |v: &str| format!("{}.png", v.rsplit('/').next().unwrap_or(v));
            let opts = heatel::export::ModelOptions {
                skeleton: true,
                ..heatel::export::ModelOptions::new(&texture_uri)
            };
            match heatel::export::export_model(&src, &[&vpk], path, &opts) {
                Ok(m) => {
                    let out = std::env::temp_dir()
                        .join(path.rsplit('/').next().unwrap().replace(".vmdl_c", ".glb"));
                    let _ = std::fs::write(&out, &m.glb);
                    println!(
                        "MODEL {path}: glb={} textures={} clips={:?} saved={}",
                        m.glb.len(),
                        m.textures.len(),
                        m.clips
                            .iter()
                            .map(|c| (&c.name, c.duration))
                            .collect::<Vec<_>>(),
                        out.display()
                    );
                }
                Err(e) => println!("MODEL {path} FAILED: {e}"),
            }
        }
    }

    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_texture_decode_smoke() {
        let Ok(install) = crate::Cs2Install::discover(None) else {
            return;
        };
        let mut vfs = crate::Vfs::new();
        vfs.mount_cs2(&install, "de_dust2").unwrap();
        let texs: Vec<String> = vfs
            .list_extension(".vtex_c")
            .into_iter()
            .filter(|p| {
                p.contains("de_dust2") && !p.contains("lightmaps") && !p.contains("cubemaps")
            })
            .collect();
        println!("dust2 textures: {}", texs.len());
        let mut ok = 0;
        let mut fail = 0;
        for path in texs.iter().take(12) {
            let bytes = vfs.read(path).unwrap();
            match heatel::Texture::parse(&bytes) {
                Ok(t) => {
                    if ok < 4 {
                        println!(
                            "OK {path}: {}x{} {:?} mips={} rgba_len={:?}",
                            t.width(),
                            t.height(),
                            t.format(),
                            t.mips().len(),
                            t.to_rgba8().map(|v| v.len())
                        );
                    }
                    ok += 1;
                }
                Err(e) => {
                    if fail < 4 {
                        println!("FAIL {path}: {e}");
                    }
                    fail += 1;
                }
            }
        }
        println!("decoded ok={ok} fail={fail}");
    }

    /// The names are those of the entities in the maps of the game, capitals included.
    #[test]
    fn a_probe_volume_knows_its_place_in_the_atlas() {
        let volume = r#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
        {
            classname = "env_combined_light_probe_volume"
            origin = "10 20 30"
            box_mins = "-1 -2 -3"
            box_maxs = "4 5 6"
            light_probe_size_x = 7
            light_probe_size_y = 8
            light_probe_size_z = 9
            light_probe_atlas_x = 11
            light_probe_atlas_Y = 12
            light_probe_atlas_Z = 13
        }"#;
        let read = |text: &str| {
            light_probe_of_entity(&heatel::kv3::parse_text(text.as_bytes()).unwrap().root)
        };
        let (volume_read, _, _) = read(volume).expect("a volume");
        assert_eq!(volume_read.atlas_size, [7, 8, 9]);
        assert_eq!(volume_read.atlas_offset, [11, 12, 13]);
        // Better no light from a volume than the light of another place.
        assert!(read(&volume.replace("light_probe_atlas_Z = 13", "")).is_none());
    }

    #[test]
    fn fog_of_entity_parses_env_gradient_fog_kv3() {
        let train_kv3 = br#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
{
    classname = "env_gradient_fog"
    StartDisabled = false
    fogcolor = [ 136, 156, 178 ]
    fogstart = 300.0
    fogend = 3800.0
    fogfalloffexponent = 1.0
    fogmaxopacity = 1.0
    fogstrength = 1.0
    heightfog = true
    fogstartheight = -500.0
    fogendheight = 200.0
    fogverticalexponent = 1.5
    targetname = ""
}"#;
        let doc = heatel::kv3::parse_text(train_kv3).unwrap();
        let (fog, enabled, is_global) = fog_of_entity(&doc.root).unwrap();
        assert!(enabled);
        assert!(is_global);
        assert_eq!(fog.color, [136.0, 156.0, 178.0]);
        assert_eq!(fog.start, 300.0);
        assert_eq!(fog.end, 3800.0);
        assert_eq!(fog.falloff_exponent, 1.0);
        assert_eq!(fog.max_opacity, 1.0);
        assert_eq!(fog.strength, 1.0);
        assert!(fog.height_fog);
        assert_eq!(fog.start_height, -500.0);
        assert_eq!(fog.end_height, 200.0);
        assert_eq!(fog.vertical_exponent, 1.5);

        let disabled_kv3 = br#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
{
    classname = "env_gradient_fog"
    StartDisabled = true
    targetname = "zone_fog"
    fogcolor = "58 151 209"
    fogstart = 384.0
    fogend = 35000.0
    fogmaxopacity = 0.9
    heightfog = false
}"#;
        let doc = heatel::kv3::parse_text(disabled_kv3).unwrap();
        let (fog, enabled, is_global) = fog_of_entity(&doc.root).unwrap();
        assert!(!enabled);
        assert!(!is_global);
        assert_eq!(fog.color, [58.0, 151.0, 209.0]);
        assert!(!fog.height_fog);
        assert!((fog.max_opacity - 0.9).abs() < 1e-5);

        let sun_kv3 = br#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
{
    classname = "light_environment"
}"#;
        let doc = heatel::kv3::parse_text(sun_kv3).unwrap();
        assert!(fog_of_entity(&doc.root).is_none());
    }
}
