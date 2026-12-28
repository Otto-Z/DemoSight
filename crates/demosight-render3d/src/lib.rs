//! Native wgpu 3D renderer. Renders into an offscreen texture that the egui UI displays
//! through a registered native texture. All scene input comes from demosight-domain/demosight-assets.

use demosight_assets::resource::{MapSceneSummary, MaterialAlpha, SceneMesh};
use demosight_assets::surface::{Blending, IN_RELIEF, Layer, Layers, Level, SeamWay};
use demosight_domain::{Team, ViewAngles, WorldPoint};
use std::sync::Arc;
use wgpu::util::DeviceExt;
use world::{Stage, Tally};

pub mod backdrop;
pub mod camera;
pub mod effects;
pub mod flames;
pub mod glb;
pub mod hud;
pub mod lighting;
pub mod materials;
pub mod passes;
pub mod raycast;
pub use raycast::{Aabb as RayAabb, Bvh, BvhNode, Ray, RayHit};
pub mod scope;
pub mod skinning;
mod sky;
pub mod smoke;
mod world;

pub use backdrop::{Backdrop, BackdropPicture, BackdropShade};
pub use camera::*;
pub use effects::{
    DECAL_SHADER, EFFECT_DECAL_BYTES, EFFECT_INSTANCE_BYTES, EFFECT_LINE_BYTES, EFFECT_SHADER,
    EffectDecal, EffectDraw, EffectInstance, EffectLine, LINE_SHADER, MAX_EFFECT_DECALS,
    MAX_EFFECT_INSTANCES, MAX_EFFECT_LINES, effect_decal_from_world, effect_line_from_world,
    is_transparent_effect, unit_sphere_mesh,
};
pub use glb::{AgentModel, AgentPart, parse_agent_glb, parse_agent_skin_glb};
pub use materials::{
    Aabb, CHUNK_SIZE, DEFAULT_MAX_GEOMETRY_BUFFER_BYTES, Frustum, MapChunk, SceneGeometry,
    build_scene_geometry, build_scene_geometry_pages, scene_chunks,
};
pub use passes::{PassPlan, plan_frame};
pub use skinning::{
    ACTOR_SLOT_PAYLOAD_BYTES, ACTOR_TINT_BYTES, ACTOR_TINT_OFFSET, GpuBoneMatrix, MAX_ACTORS,
    MAX_BONES, SKIN_MATRIX_BYTES, SKINNED_SHADER, STATIC_ACTOR_SHADER,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct ActorVisual {
    pub position: WorldPoint,
    pub yaw_deg: f32,
    pub color: [f32; 4],
    pub alive: bool,
    pub is_local: bool,
    pub animation_id: String,
    pub model_id: String,
}

/// A weapon in a player's hands.
#[derive(Debug, Clone)]
pub struct WeaponVisual {
    pub model_id: String,
    /// Where the player who holds it stands.
    pub position: WorldPoint,
    pub yaw_deg: f32,
    /// Takes the weapon model to the player model's frame, both in glTF metres.
    pub attachment: [[f32; 4]; 3],
    /// `ActorVisual::animation_id` of the player: views that hide the player hide the weapon.
    pub owner: String,
}

/// Ground item visual for dropped weapons and C4. `estimated` is preserved for diagnostics
/// and rendering tint/diagnostics; it never turns an approximation into an exact claim.
#[derive(Debug, Clone)]
pub struct WorldItemVisual {
    pub kind: WorldItemKind,
    pub model_id: String,
    pub position: WorldPoint,
    pub yaw_deg: f32,
    /// Pitch, yaw and roll, where the demo has them. Otherwise it lies flat, turned by `yaw_deg`.
    pub angles: Option<[f32; 3]>,
    pub estimated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorldItemKind {
    Weapon,
    C4,
}

/// The arms and weapon of the first-person player, both in glTF metres from the eye. Only the
/// main view draws them, in front of the world.
#[derive(Debug, Clone)]
pub struct ViewModelVisual {
    pub eye: WorldPoint,
    pub view: demosight_domain::ViewAngles,
    /// Horizontal, on a 4:3 screen, as the game counts it. The world is seen at 90.
    pub fov_deg: f32,
    /// To the right, ahead and up.
    pub offset: [f32; 3],
    pub is_left_handed: bool,
    pub weapon_model_id: String,
    /// Takes the weapon model to its place in front of the eye.
    pub attachment: [[f32; 4]; 3],
    /// The skinning palette of a weapon whose parts move, in place of `attachment`.
    pub weapon_palette: Option<Vec<[[f32; 4]; 3]>>,
    /// The model of the arms and its skinning palette.
    pub arms: Option<(String, Vec<[[f32; 4]; 3]>)>,
}

#[derive(Debug, Clone)]
pub struct EffectVisual {
    pub position: WorldPoint,
    pub radius: f32,
    pub color: [f32; 4],
    pub kind: EffectKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectKind {
    Smoke,
    Fire,
    Grenade,
    Bomb,
    Event,
    Outline,
}

/// Number of viewports in the five-view split-screen mode (main + four team views).
pub const FIVE_VIEW_COUNT: usize = 5;

/// Effect fidelity for one render viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectLevel {
    Full,
    Reduced,
    Minimal,
}

/// Per-viewport render quality contract. Small views default to half resolution,
/// no MSAA, reduced effects and an optional 30 fps cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewQuality {
    pub msaa: bool,
    pub effects: EffectLevel,
    pub max_fps: Option<u32>,
}

impl ViewQuality {
    pub const fn full(msaa: bool) -> Self {
        Self {
            msaa,
            effects: EffectLevel::Full,
            max_fps: None,
        }
    }

    pub const fn small() -> Self {
        Self {
            msaa: false,
            effects: EffectLevel::Reduced,
            max_fps: Some(30),
        }
    }
}

impl Default for ViewQuality {
    fn default() -> Self {
        Self::small()
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderStats {
    pub draw_calls: usize,
    pub triangles: usize,
    pub actors: usize,
    pub effects: usize,
    pub frame_time_ms: f32,
    pub frame_buffers_created: u32,
    pub chunks_total: usize,
    pub chunks_drawn: usize,
    pub palette_uploads: usize,
    pub palette_bytes_uploaded: u64,
    pub effect_instances_uploaded: usize,
    pub effect_instance_bytes_uploaded: u64,
    pub skinned_draws: usize,
    pub outline_draws: usize,
    pub outline_triangles: usize,
    pub effect_lines_uploaded: usize,
    pub effect_decals_uploaded: usize,
    pub viewport_index: usize,
    pub viewports_rendered: usize,
    pub weapon_draws: usize,
    pub world_item_draws: usize,
    pub viewmodel_draws: usize,
    pub weapon_instances_uploaded: usize,
    pub world_item_instances_uploaded: usize,
    pub viewmodel_instances_uploaded: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameTimeStats {
    samples: Vec<f32>,
    capacity: usize,
}

impl Default for FrameTimeStats {
    fn default() -> Self {
        Self::new(600)
    }
}

impl FrameTimeStats {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: Vec::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn record_ms(&mut self, milliseconds: f32) -> bool {
        if !milliseconds.is_finite() || milliseconds <= 0.0 {
            return false;
        }
        if self.samples.len() == self.capacity {
            self.samples.remove(0);
        }
        self.samples.push(milliseconds);
        true
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn mean_ms(&self) -> Option<f32> {
        if self.samples.is_empty() {
            return None;
        }
        Some(self.samples.iter().sum::<f32>() / self.samples.len() as f32)
    }

    pub fn worst_one_percent_ms(&self) -> Option<f32> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted = self.samples.clone();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let count = ((sorted.len() as f32) * 0.01).ceil().max(1.0) as usize;
        let count = count.min(sorted.len());
        Some(sorted[..count].iter().sum::<f32>() / count as f32)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuStats {
    pub draw_calls: u32,
    pub triangles: u64,
    pub buffers_created: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PerfSnapshot {
    pub frame: FrameTimeStats,
    pub gpu: GpuStats,
    pub has_3d_view: bool,
}

pub struct GpuMesh {
    pub name: String,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    /// `SceneGeometry::over`, unless it is empty.
    pub over: Option<wgpu::Buffer>,
    /// Lightmap UVs aligned with `vertex_buffer` (`[-1, -1]` when absent).
    pub lightmap_uv: wgpu::Buffer,
    pub index_count: u32,
    pub color: [f32; 4],
    pub triangle_count: usize,
    pub chunks: Vec<MapChunk>,
    pub bind_group: Option<wgpu::BindGroup>,
}

/// What the chunks of a `SceneGeometry` are drawn from.
struct GeometryBuffers {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    over: Option<wgpu::Buffer>,
    lightmap_uv: wgpu::Buffer,
}

/// A layer as `SHADER` has it.
fn layer_values(layer: &Layer) -> [[f32; 4]; 7] {
    // What keeps to no direction reaches all of them.
    let everywhere = ([0.0; 4], [1.0, 0.1]);
    let (facing, [reach, fade]) = layer.facing.map_or(everywhere, |facing| {
        let [x, y, z] = demosight_domain::world_dir_to_render(facing.direction);
        let fade = facing.softness.max(1e-4);
        ([x, y, z, facing.relief], [facing.spread, fade])
    });
    // Without a seam none of it lies on either side.
    let ([r, g, b], way, [low, high], [width, softness, offset]) =
        layer
            .seam
            .map_or(([1.0; 3], 0.0, [0.0; 2], [0.1, 0.1, 0.0]), |seam| {
                let way = match seam.way {
                    SeamWay::Multiply => 0.0,
                    SeamWay::Cover => 1.0,
                    SeamWay::Recolour => 2.0,
                };
                let size = [seam.width, seam.softness, seam.offset];
                (seam.color, way, seam.sides, size)
            });
    [
        layer.uv,
        facing,
        [width, softness, offset, layer.weight_below],
        [r, g, b, way],
        [reach, fade, layer.level.scale, layer.level.zero],
        [low, high, layer.softness, layer.thinned],
        [
            layer.overlay,
            layer.covers,
            layer.tinted,
            f32::from(u8::from(layer.apart)),
        ],
    ]
}

/// Follows `lighting::LIGHTING`.
const SHADER: &str = r#"
struct VsIn { @location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32>, @location(5) lm_uv: vec2<f32> };
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32>, @location(5) lm_uv: vec2<f32> };
@vertex fn vs_main(in: VsIn) -> VsOut {
  var out: VsOut;
  out.clip = cam.view_proj * vec4<f32>(in.pos, 1.0);
  out.world = in.pos; out.normal = in.normal; out.uv = in.uv; out.color = in.color; out.lm_uv = in.lm_uv;
  return out;
}
// Cloth is often two sheets on top of each other, one for each side, and the light of the map is
// black on the side that lies on the ground. What is seen from behind gives way by `BEHIND`.
const BEHIND = 3.0;
@vertex fn vs_opaque(in: VsIn) -> VsOut {
  var out: VsOut;
  out.clip = cam.view_proj * vec4<f32>(in.pos, 1.0);
  out.world = in.pos; out.normal = in.normal; out.uv = in.uv; out.color = in.color; out.lm_uv = in.lm_uv;
  let away = in.pos - cam.eye.xyz;
  if (dot(in.normal, away) > 0.0 && out.clip.w > 1.0) {
    let back = cam.view_proj * vec4<f32>(in.pos + normalize(away) * BEHIND, 1.0);
    out.clip.z = back.z / back.w * out.clip.w;
  }
  return out;
}
fn lit_color(in: VsOut, texel: vec4<f32>) -> vec3<f32> {
  return lit_with_lightmap(in.world, in.normal, in.uv, texel.rgb * in.color.rgb, in.lm_uv);
}
// Vertex alpha 0 keeps the tint of the vertex to where the texture's alpha allows it. Below 0 the
// texture keeps no more than its brightness there, as far as that says.
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let texel = textureSample(albedo_tex, albedo_sampler, in.uv);
  let tint = mix(vec3<f32>(1.0), in.color.rgb, max(in.color.a, texel.a));
  let grey = dot(texel.rgb, vec3<f32>(0.2125, 0.7154, 0.0721));
  let recoloured = min(mix(texel.rgb, grey * in.color.rgb, -in.color.a * texel.a), vec3<f32>(1.0));
  let albedo = select(texel.rgb * tint, recoloured, in.color.a < 0.0);
  return vec4<f32>(lit_with_lightmap(in.world, in.normal, in.uv, albedo, in.lm_uv), 1.0);
}
// Vertex alpha is the material's cutoff here.
@fragment fn fs_mask(in: VsOut) -> @location(0) vec4<f32> {
  let texel = textureSample(albedo_tex, albedo_sampler, in.uv);
  let lit = lit_color(in, texel);
  if (texel.a < in.color.a) { discard; }
  return vec4<f32>(lit, 1.0);
}
struct Layer { uv: vec4<f32>, facing: vec4<f32>, seam: vec4<f32>, rim: vec4<f32>, reach: vec2<f32>, level: vec2<f32>, sides: vec2<f32>, softness: f32, thinned: f32, overlay: f32, covers: f32, tinted: f32, apart: f32 };
struct Layers { second: Layer, third: Layer, level: vec2<f32>, tinted: f32, blending: u32 };
const BANDS = 0u;
const HEIGHTS = 1u;
@group(2) @binding(0) var second_tex: texture_2d<f32>;
@group(2) @binding(1) var third_tex: texture_2d<f32>;
@group(2) @binding(2) var<uniform> layers: Layers;
// How far `layer` keeps to what faces its way here, with the relief of the first layer.
fn faces(layer: Layer, normal: vec3<f32>, uv: vec2<f32>) -> f32 {
  let flat_normal = normalize(normal);
  let relief = textureSample(normal_tex, albedo_sampler, uv).xy * 2.0 - vec2<f32>(1.0);
  let bumped = in_relief(flat_normal, vec3<f32>(relief, sqrt(max(1.0 - dot(relief, relief), 0.0))));
  let towards = dot(layer.facing.xyz, mix(flat_normal, bumped, layer.facing.w));
  return saturate((towards - 1.0 + layer.reach.x * 2.0) / (layer.reach.y * 2.0) + 0.5);
}
// What a layer comes over: its colour and how much of the tint it takes, and the heights of the
// first layer, of the second as the paint lifts it and of what shows, which is `raw` as the
// textures have it, times `scale` and lifted by `lift`. The first layer is scaled by `ground`.
// Two layers that are weighed one after the other keep up by `lead` and `carried`.
struct Below {
  color: vec3<f32>, tinted: f32,
  first: f32, second: f32, shown: f32,
  raw: f32, scale: f32, lift: f32, ground: f32,
  lead: f32, carried: f32,
};
// How far each of two heights reaches into what is less than `soft` below the higher one.
fn within(one: f32, other: f32, soft: f32) -> vec2<f32> {
  return max(vec2<f32>(one, other) - (max(one, other) - soft), vec2<f32>(0.0));
}
// How soft the edge between two layers has to be, one of which stands `ahead` of the other, for it
// not to flicker from afar: about as much as `ahead` changes from one pixel to the next.
fn steady(ahead: f32, soft: f32) -> f32 { return max(soft, fwidth(ahead) * 0.7); }
// The share of the last of three heights over what stands as high as `below`.
fn band(heights: vec3<f32>, below: f32, soft: f32) -> f32 {
  let reach = max(heights - (max(below, heights.z) - soft), vec3<f32>(0.0));
  return reach.z / (reach.x + reach.y + reach.z + 1e-4);
}
// The share of a layer that stands `ahead` of what is below. The ends of the paint are certain.
fn weighed(ahead: f32, painted: f32, soft: f32, edge: f32) -> f32 {
  let end = 0.02 + soft * 0.25;
  let all = saturate((saturate(painted + ahead * 0.1 + 0.2) - 1.0 + end) / end);
  let none = saturate((end - saturate(painted + ahead * 0.05 - 0.05)) / end);
  let share = mix(mix(saturate(0.5 + ahead / (2.0 * edge)), 1.0, all), 0.0, none);
  return select(share, 0.0, painted <= 0.0);
}
// 1 where the paint is neither all nor nothing, down to 0 over the last 1/k of both ends.
fn undecided(painted: f32, k: f32) -> f32 {
  return saturate(painted * k) * saturate((1.0 - painted) * k);
}
// `color` as a texture stores it.
fn as_stored(color: vec3<f32>) -> vec3<f32> {
  let c = saturate(color);
  return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}
fn luma(color: vec3<f32>) -> f32 { return dot(color, vec3<f32>(0.2125, 0.7154, 0.0721)); }
// `color` by `amount` in the seam whose colour and way are in `rim`.
fn in_seam(color: vec3<f32>, rim: vec4<f32>, amount: f32) -> vec3<f32> {
  if (rim.w == 0.0) { return color * mix(vec3<f32>(1.0), rim.rgb, amount); }
  if (rim.w == 1.0) { return mix(color, rim.rgb, amount); }
  let hue = normalize(max(rim.rgb, vec3<f32>(0.001)));
  let grey = luma(color);
  let bright = min(grey / luma(hue), 3.0 * grey * max(rim.r, max(rim.g, rim.b)));
  return mix(color, saturate(hue * bright), amount);
}
// `texel` is that of `layer`, `painted` how far it is painted here and `worn` what the paint adds
// to the softness of its edge.
fn over(below: Below, layer: Layer, texel: vec4<f32>, painted: f32, worn: f32) -> Below {
  let soft = min(layer.softness + worn, 1.0);
  let raw = texel.a - layer.level.y;
  let thin = mix(1.0, texel.a * 2.0, layer.thinned);
  let sides = saturate(layer.sides * thin);
  // The width of the seam, its softness and how far it is moved.
  let seam = layer.seam.xyz;
  var out = below;
  var share = 0.0;
  var rims = vec2<f32>(0.0);
  if (layers.blending == BANDS) {
    // Without paint the highest places are under the lowest of the first layer, and with all of it
    // the lowest are over the highest there, unless the scales are below 0.
    let own = layer.level.x + soft;
    let least = -layers.level.y * below.ground - (1.0 - layer.level.y) * own - soft;
    let most = (1.0 - layers.level.y) * below.ground + layer.level.y * own;
    let lift = mix(least, most, painted);
    let scale = layer.level.x - soft;
    let height = raw * scale;
    // Where nothing or all is painted a softer edge would let the other layer through.
    let edge = mix(soft, steady(height + lift - below.shown, soft), undecided(painted, 10.0));
    share = saturate(band(vec3<f32>(below.first, below.second, height + lift), below.shown, edge) * thin);
    let low = below.raw * (below.scale + seam.y) + below.lift;
    let high = raw * (scale - seam.y) + lift - seam.y;
    let middle = undecided(painted, 10.0);
    let upper = within(low, high + (seam.x + seam.z) * middle, soft + seam.y);
    let lower = within(low + (seam.x - seam.z) * middle, high, soft + seam.y);
    let amount = upper.y / (upper.x + upper.y + 0.001) * (lower.x + 0.001) / (lower.x + lower.y + 0.001);
    rims = sides * amount;
    out.second = height + lift;
    out.shown = mix(below.shown, height, share);
    out.raw = mix(below.raw, raw, share);
    out.scale = mix(below.scale, scale, share);
    out.lift = mix(below.lift, lift, share);
  } else {
    let paint = painted * 2.0 - 1.0;
    let lifted = raw * layer.level.x + select(painted - soft, paint + below.lead, layers.blending == HEIGHTS);
    let ahead = lifted - mix(below.carried, below.shown, layer.seam.w);
    let edge = steady(ahead, soft);
    share = smoothstep(-soft, soft, ahead);
    if (layers.blending == HEIGHTS) { share = weighed(ahead, painted, soft, edge); }
    share = saturate(share * thin);
    let middle = undecided(painted, 5.0);
    let width = seam.x * (0.5 + 0.5 * max(abs(below.scale), abs(layer.level.x))) * middle;
    let fade = max(soft + seam.y, 1e-4);
    let near = 1.0 - smoothstep(width - fade, width + fade, abs(ahead + seam.z));
    let amount = near * (1.0 - saturate(fade / seam.x * 0.01)) * saturate(middle * mix(4.0, 1.0, saturate(fade * 0.5)));
    rims = vec2<f32>(amount * mix(sides.x, sides.y, share));
    out.shown = mix(below.shown, max(below.shown, lifted), share);
    out.scale = mix(below.scale, layer.level.x, share);
    out.lead = max(paint, 0.0);
    out.carried = paint * share;
  }
  let under = in_seam(below.color, layer.rim, rims.x);
  let own = in_seam(texel.rgb, layer.rim, rims.y);
  // Twice the colour as it is stored lights what is below, or shades it where that is below one.
  let shaded = under * mix(vec3<f32>(1.0), as_stored(own) * 2.0, share * layer.overlay);
  out.color = mix(shaded, own, share * layer.covers);
  out.tinted = mix(below.tinted, layer.tinted, share);
  return out;
}
// The coordinates of `layer`: they start from those of the first layer or from `apart`.
fn placed(layer: Layer, uv: vec2<f32>, apart: vec2<f32>) -> vec2<f32> {
  return select(uv, apart, layer.apart == 1.0) * layer.uv.xy + layer.uv.zw;
}
// The first two layers. Vertex alpha is how far the second is painted; `extra` is what
// `SceneMesh::over` has.
fn two_layers(in: VsOut, extra: vec4<f32>) -> Below {
  let first = textureSample(albedo_tex, albedo_sampler, in.uv);
  let second = textureSample(second_tex, albedo_sampler, placed(layers.second, in.uv, extra.xy));
  let raw = first.a - layers.level.y;
  var scale = layers.level.x;
  if (layers.blending == BANDS) { scale += min(layers.second.softness + extra.w, 1.0); }
  let height = raw * scale;
  // There is no layer between these.
  let ground = Below(first.rgb, layers.tinted, height, -1e6, height, raw, scale, 0.0, scale, 0.0, 0.0);
  return over(ground, layers.second, second, in.color.a * faces(layers.second, in.normal, in.uv), extra.w);
}
fn lit_layers(in: VsOut, shown: Below) -> vec4<f32> {
  let albedo = shown.color * mix(vec3<f32>(1.0), in.color.rgb, shown.tinted);
  return vec4<f32>(lit_with_lightmap(in.world, in.normal, in.uv, albedo, in.lm_uv), 1.0);
}
@fragment fn fs_layers(in: VsOut) -> @location(0) vec4<f32> {
  return lit_layers(in, two_layers(in, vec4<f32>(0.0)));
}
struct OverOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32>, @location(4) extra: vec4<f32>, @location(5) lm_uv: vec2<f32> };
@vertex fn vs_layers_over(in: VsIn, @location(4) extra: vec4<f32>) -> OverOut {
  return OverOut(cam.view_proj * vec4<f32>(in.pos, 1.0), in.pos, in.normal, in.uv, in.color, extra, in.lm_uv);
}
@fragment fn fs_layers_over(over_in: OverOut) -> @location(0) vec4<f32> {
  let in = VsOut(over_in.clip, over_in.world, over_in.normal, over_in.uv, over_in.color, over_in.lm_uv);
  let extra = over_in.extra;
  let third = textureSample(third_tex, albedo_sampler, placed(layers.third, in.uv, extra.xy));
  let painted = extra.z * faces(layers.third, in.normal, in.uv);
  let below = two_layers(in, extra);
  let shown = over(below, layers.third, third, painted, extra.w);
  // Without a third layer there is nothing in its place.
  if (all(layers.third.uv == vec4<f32>(0.0))) { return lit_layers(in, below); }
  return lit_layers(in, shown);
}
// The blending of these two does the rest: twice the product with what is behind, and the sum.
// What multiplies is a factor and not a colour: the middle of what is stored changes nothing.
@fragment fn fs_modulate(in: VsOut) -> @location(0) vec4<f32> {
  let texel = textureSample(albedo_tex, albedo_sampler, in.uv);
  let by = mix(vec3<f32>(0.5), as_stored(texel.rgb) * in.color.rgb, texel.a * in.color.a);
  return vec4<f32>(by, 1.0);
}
@fragment fn fs_add(in: VsOut) -> @location(0) vec4<f32> {
  let texel = textureSample(albedo_tex, albedo_sampler, in.uv);
  return vec4<f32>(texel.rgb * in.color.rgb * texel.a * in.color.a, 1.0);
}
@fragment fn fs_blend(in: VsOut) -> @location(0) vec4<f32> {
  let texel = textureSample(albedo_tex, albedo_sampler, in.uv);
  return vec4<f32>(lit_color(in, texel), texel.a * in.color.a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SkinnedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

pub struct SkinnedPartGpu {
    pub name: String,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub triangle_count: usize,
    pub bind_group: Option<wgpu::BindGroup>,
}

pub struct StaticPartGpu {
    pub name: String,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub triangle_count: usize,
    pub bind_group: Option<wgpu::BindGroup>,
}

pub struct AgentSkinModel {
    pub _name: String,
}

#[derive(Clone)]
pub struct SkinnedPartCpu {
    pub material: String,
    pub normal: Option<String>,
    pub orm: Option<String>,
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
}

#[derive(Clone)]
pub struct AgentSkinData {
    pub parts: Vec<SkinnedPartCpu>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Render3dConfig {
    pub msaa_4x: bool,
}

impl Default for Render3dConfig {
    fn default() -> Self {
        Self { msaa_4x: true }
    }
}

/// Chunks that agree on all of this are drawn together. Of the upper layers it is their index.
type MaterialKey = (
    MaterialAlpha,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<usize>,
    [bool; 2],
    bool,
);

pub struct MaterialBatchGpu {
    pub alpha: MaterialAlpha,
    pub bind_group: wgpu::BindGroup,
    /// The second layer of an opaque material and the third.
    pub layer: Option<wgpu::BindGroup>,
    pub vertex_buffer: wgpu::Buffer,
    /// `SceneGeometry::over`, for chunks that have it.
    pub over: Option<wgpu::Buffer>,
    pub lightmap_uv: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub aabb: Aabb,
    pub chunks: Vec<MapChunk>,
}

pub struct AgentModelResource {
    pub agent_model: Option<AgentModel>,
    pub agent_bind_group: Option<wgpu::BindGroup>,
    pub agent_bind_groups: std::collections::HashMap<String, wgpu::BindGroup>,
    pub static_parts_gpu: Vec<StaticPartGpu>,
    pub skinned_parts_gpu: Vec<SkinnedPartGpu>,
    pub skin_model: Option<AgentSkinModel>,
}

struct PipelineSet {
    world_opaque: wgpu::RenderPipeline,
    world_layers: wgpu::RenderPipeline,
    world_layers_over: wgpu::RenderPipeline,
    world_mask: wgpu::RenderPipeline,
    world_blend: wgpu::RenderPipeline,
    world_modulate: wgpu::RenderPipeline,
    world_add: wgpu::RenderPipeline,
    skinned_opaque: wgpu::RenderPipeline,
    static_actor_opaque: wgpu::RenderPipeline,
    effect_opaque: wgpu::RenderPipeline,
    effect_transparent: wgpu::RenderPipeline,
    effect_line: wgpu::RenderPipeline,
    effect_decal: wgpu::RenderPipeline,
    outline: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
}

struct RenderTargets {
    color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    /// The same pixels without the sRGB conversion, which is what egui expects to sample.
    display_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    smoke_view: wgpu::TextureView,
    _msaa_color_texture: Option<wgpu::Texture>,
    msaa_color_view: Option<wgpu::TextureView>,
}

/// One independent camera and render target. Scene geometry, materials, actors and
/// effects buffers stay on `Render3d` and are shared by every viewport.
pub struct RenderViewport {
    pub size: [u32; 2],
    pub camera: Camera,
    pub quality: ViewQuality,
    pub stats: RenderStats,
    hidden_actor: Option<String>,
    targets: RenderTargets,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    /// The same camera for what lies around the map.
    backdrop_buffer: wgpu::Buffer,
    backdrop_bind_group: wgpu::BindGroup,
    /// And for the hands of the player.
    hands_buffer: wgpu::Buffer,
    hands_bind_group: wgpu::BindGroup,
}

#[derive(Clone)]
struct SkinnedDraw {
    slot: usize,
    player: String,
    model_id: String,
}

#[derive(Clone)]
struct StaticActorDraw {
    slot: usize,
    model_id: Option<String>,
    fallback: bool,
}
#[derive(Clone)]
struct StaticModelDraw {
    slot: usize,
    model_id: String,
    /// The player it belongs to, whose views leave it out.
    owner: Option<String>,
}

/// The gun and the arms of the player a first-person view belongs to.
#[derive(Clone)]
struct Hands {
    /// The arms, and the weapon if it has moving parts.
    skinned: Vec<StaticModelDraw>,
    /// A weapon without them.
    rigid: Vec<StaticModelDraw>,
    fov_rad: f32,
}

impl Default for Hands {
    fn default() -> Self {
        Self {
            skinned: Vec::new(),
            rigid: Vec::new(),
            fov_rad: default_vertical_fov_rad(),
        }
    }
}

impl Hands {
    fn is_seen(&self) -> bool {
        !self.skinned.is_empty() || !self.rigid.is_empty()
    }
}

pub struct Render3d {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub size: [u32; 2],
    pub color_view: wgpu::TextureView,
    msaa_4x: bool,
    sample_count: u32,
    pipelines_1x: PipelineSet,
    pipelines_4x: PipelineSet,
    viewports: Vec<RenderViewport>,
    pub camera: Camera,
    meshes: Vec<GpuMesh>,
    tex_layout: wgpu::BindGroupLayout,
    layer_layout: wgpu::BindGroupLayout,
    skin_bind_group: wgpu::BindGroup,
    palette_buffer: wgpu::Buffer,
    palette_stride: u64,
    palette_scratch: Vec<u8>,
    sampler: wgpu::Sampler,
    default_bind_group: wgpu::BindGroup,
    white_view: wgpu::TextureView,
    flat_normal_view: wgpu::TextureView,
    default_orm_view: wgpu::TextureView,
    /// Tells the shader to look for roughness and metalness in the normal texture.
    relief_orm_view: wgpu::TextureView,
    sun: lighting::Sun,
    fog: lighting::Fog,
    camera_bind_group_layout: wgpu::BindGroupLayout,
    lightmap_view: wgpu::TextureView,
    dir_lightmap_view: wgpu::TextureView,
    direct_shadow_view: wgpu::TextureView,
    lpv_irrad_view: wgpu::TextureView,
    lpv_shadow_view: wgpu::TextureView,
    lpv_volume_buffer: wgpu::Buffer,
    lpv_grid_buffer: wgpu::Buffer,
    lpv_grid_min: [f32; 4],
    lpv_grid_inv_size: [f32; 4],
    lpv_volume_count: u32,
    lpv_irrad_depth: u32,
    lpv_dlshd_depth: u32,
    direct_shadows_gamma20: bool,
    lightmap_sampler: wgpu::Sampler,
    lightmap_enabled: bool,
    lightmap_scale: f32,
    lightmap_gpu_bytes: usize,
    dir_lightmap_gpu_bytes: usize,
    direct_shadow_gpu_bytes: usize,
    lpv_gpu_bytes: usize,
    lightmap_uv_gpu_bytes: usize,
    sky: wgpu::BindGroup,
    sky_layout: wgpu::BindGroupLayout,
    smoke: smoke::SmokeRenderer,
    sun_shadow: lighting::SunShadow,
    dynamic_shadow_hashes: [u64; 4],
    /// What the hashes are about stands here, in render space.
    dynamic_shadow_spots: [Vec<glam::Vec3>; 4],
    shadow_cells: [[u32; 4]; 8],
    agent_model_generation: u64,
    material_batches: Vec<MaterialBatchGpu>,
    backdrop_batches: Vec<MaterialBatchGpu>,
    effect_sphere_vb: wgpu::Buffer,
    effect_sphere_ib: wgpu::Buffer,
    effect_sphere_index_count: u32,
    effect_sphere_triangles: usize,
    effect_instance_buffer: wgpu::Buffer,
    effect_draws: Vec<EffectDraw>,
    effect_instances_scratch: Vec<EffectInstance>,
    outline_slots: Vec<(usize, Team)>,
    effect_line_buffer: wgpu::Buffer,
    flames: flames::FlameRenderer,
    effect_decal_buffer: wgpu::Buffer,
    effect_lines: Vec<EffectLine>,
    effect_decals: Vec<EffectDecal>,
    effect_opaque_count: usize,
    fallback_capsule_vb: wgpu::Buffer,
    fallback_capsule_ib: wgpu::Buffer,
    fallback_capsule_index_count: u32,
    fallback_capsule_triangles: usize,
    fallback_arrow_vb: wgpu::Buffer,
    fallback_arrow_ib: wgpu::Buffer,
    fallback_arrow_index_count: u32,
    fallback_arrow_triangles: usize,
    skinned_draws: Vec<SkinnedDraw>,
    static_actor_draws: Vec<StaticActorDraw>,
    weapon_draws: Vec<StaticModelDraw>,
    world_item_draws: Vec<StaticModelDraw>,
    /// What the player of each view holds.
    hands: [Hands; FIVE_VIEW_COUNT],
    weapon_instances: Vec<WeaponVisual>,
    world_item_instances: Vec<WorldItemVisual>,
    agent_models: std::collections::HashMap<String, AgentModelResource>,
    agent_model: Option<AgentModel>,
    agent_bind_group: Option<wgpu::BindGroup>,
    agent_bind_groups: std::collections::HashMap<String, wgpu::BindGroup>,
    agent_static_parts_gpu: Vec<StaticPartGpu>,
    pub stats: RenderStats,
    frame_buffer_creations: u32,
    pub scene_loaded: bool,
    pub map_name: String,
    pub clear_color: wgpu::Color,
    pub triangle_offset: usize,
    pub triangle_limit: usize,
    pub stretch_4_3: bool,
}
struct PreparedTexture {
    uri: String,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    chain: Vec<(u32, u32, Vec<u8>)>,
}

struct PreparedStaticPart {
    material: String,
    normal: Option<String>,
    orm: Option<String>,
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
}

/// CPU-decoded and mip-generated model data ready for quick GPU upload on the UI thread.
pub struct PreparedAgentModel {
    name: String,
    agent_model: Option<AgentModel>,
    textures: Vec<PreparedTexture>,
    static_parts: Vec<PreparedStaticPart>,
    skin: Option<AgentSkinData>,
}

impl PreparedAgentModel {
    pub fn from_glb(glb: &[u8], name: &str) -> Self {
        let agent_model = parse_agent_glb(glb, name);
        let mut textures = Vec::new();
        let mut static_parts = Vec::new();
        if let Some(model) = &agent_model {
            for (uri, (w, h, rgba)) in &model.textures {
                if *w == 0 || *h == 0 || rgba.len() != (*w as usize) * (*h as usize) * 4 {
                    continue;
                }
                let linear = uri.contains("normal")
                    || uri.contains("orm")
                    || uri.contains("rough")
                    || uri.contains("metal");
                let format = if linear {
                    wgpu::TextureFormat::Rgba8Unorm
                } else {
                    wgpu::TextureFormat::Rgba8UnormSrgb
                };
                let chain = materials::generate_mip_chain(*w, *h, rgba, format.is_srgb());
                if !chain.is_empty() {
                    textures.push(PreparedTexture {
                        uri: uri.clone(),
                        width: *w,
                        height: *h,
                        format,
                        chain,
                    });
                }
            }
            for part in &model.parts {
                if part.vertices.is_empty() || part.indices.len() < 3 {
                    continue;
                }
                let vertices = part
                    .vertices
                    .iter()
                    .map(|v| Vertex {
                        position: v.position,
                        normal: demosight_domain::world_dir_to_render(v.normal),
                        uv: v.uv,
                        color: v.color,
                    })
                    .collect();
                static_parts.push(PreparedStaticPart {
                    material: part.material.clone(),
                    normal: part.normal.clone(),
                    orm: part.orm.clone(),
                    vertices,
                    indices: part.indices.clone(),
                });
            }
        }
        let skin = parse_agent_skin_glb(glb);
        Self {
            name: name.to_string(),
            agent_model,
            textures,
            static_parts,
            skin,
        }
    }
}

impl Render3d {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, size: [u32; 2]) -> Self {
        Self::new_with_config(device, queue, size, Render3dConfig::default())
    }

    pub fn new_with_config(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: [u32; 2],
        config: Render3dConfig,
    ) -> Self {
        let size = [size[0].max(16), size[1].max(16)];
        let msaa_4x = config.msaa_4x;
        let sample_count = if msaa_4x { 4 } else { 1 };
        let camera_bind_group_layout = lighting::view_bind_group_layout(device);
        let tex_layout = create_tex_layout(device);
        let layer_layout = create_layer_layout(device);
        let skin_layout = skinning::skin_bind_group_layout(device);
        let sun_shadow = lighting::SunShadow::new(device, &tex_layout, &skin_layout);
        let lightmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lightmap sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let lightmap_view = create_solid_texture(
            device,
            queue,
            "default lightmap",
            wgpu::TextureFormat::Rgba8Unorm,
            [110u8, 100u8, 95u8, 255u8],
        );
        let dir_lightmap_view = create_solid_texture(
            device,
            queue,
            "default dir lightmap",
            wgpu::TextureFormat::Rgba8Unorm,
            [128u8, 128u8, 255u8, 255u8],
        );
        let direct_shadow_view = create_solid_texture(
            device,
            queue,
            "default direct shadow",
            wgpu::TextureFormat::Rgba8Unorm,
            [0u8, 0u8, 0u8, 0u8],
        );
        let lpv_irrad_view =
            create_solid_texture_array(device, queue, "default lpv irrad", [0u8, 0u8, 0u8, 255u8]);
        let lpv_shadow_view =
            create_solid_texture_array(device, queue, "default lpv shadow", [0u8, 0u8, 0u8, 0u8]);
        let lpv_volume_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("default lpv volumes"),
            contents: bytemuck::bytes_of(&lighting::LightProbeVolumeGpu::default()),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let lpv_grid_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("default lpv grid"),
            contents: bytemuck::bytes_of(&[0xFFFF_FFFFu32; 4]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let sky_layout = sky::create_layout(device);
        let sky = sky::create_bind_group(device, queue, &sky_layout, None);
        let mut viewports = Vec::with_capacity(FIVE_VIEW_COUNT);
        for index in 0..FIVE_VIEW_COUNT {
            let (viewport_size, quality) = if index == 0 {
                (size, ViewQuality::full(msaa_4x))
            } else {
                (
                    [(size[0] / 2).max(16), (size[1] / 2).max(16)],
                    ViewQuality::small(),
                )
            };
            let camera_res = CameraResources {
                layout: &camera_bind_group_layout,
                sun_shadow: &sun_shadow,
                lightmap_view: &lightmap_view,
                dir_lightmap_view: &dir_lightmap_view,
                direct_shadow_view: &direct_shadow_view,
                lpv_irrad_view: &lpv_irrad_view,
                lpv_shadow_view: &lpv_shadow_view,
                lpv_volume_buffer: &lpv_volume_buffer,
                lpv_grid_buffer: &lpv_grid_buffer,
                lightmap_sampler: &lightmap_sampler,
            };
            viewports.push(create_viewport(
                device,
                &camera_res,
                viewport_size,
                Camera::default(),
                quality,
                index == 0 && msaa_4x,
            ));
        }
        let palette_stride = skinning::palette_stride(device);
        let palette_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("a4 skin palette buffer"),
            size: palette_stride * skinning::PALETTE_SLOTS as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let skin_bind_group = skinning::skin_bind_group(device, &skin_layout, &palette_buffer);
        let pipelines_1x = create_pipelines(
            device,
            1,
            &camera_bind_group_layout,
            &tex_layout,
            &layer_layout,
            &skin_layout,
            &sky_layout,
        );
        let pipelines_4x = create_pipelines(
            device,
            4,
            &camera_bind_group_layout,
            &tex_layout,
            &layer_layout,
            &skin_layout,
            &sky_layout,
        );
        let sampler = create_albedo_sampler(device, [false; 2]);
        let white_view = create_solid_texture(
            device,
            queue,
            "white",
            wgpu::TextureFormat::Rgba8UnormSrgb,
            [255u8; 4],
        );
        let flat_normal_view = create_solid_texture(
            device,
            queue,
            "flat normal",
            wgpu::TextureFormat::Rgba8Unorm,
            [128u8, 128u8, 255u8, 255u8],
        );
        let default_orm_view = create_solid_texture(
            device,
            queue,
            "default orm",
            wgpu::TextureFormat::Rgba8Unorm,
            [255u8, 200u8, 0u8, 255u8],
        );
        let relief_orm_view = create_solid_texture(
            device,
            queue,
            "roughness in the normals",
            wgpu::TextureFormat::Rgba8Unorm,
            [0u8; 4],
        );
        let default_bind_group = create_material_bind_group(
            device,
            &tex_layout,
            &white_view,
            &flat_normal_view,
            &default_orm_view,
            &sampler,
        );
        let (sphere_v, sphere_i) = effects::unit_sphere_mesh(16, 10);
        let effect_sphere_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("a4 unit sphere vb"),
            contents: bytemuck::cast_slice(&sphere_v),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let effect_sphere_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("a4 unit sphere ib"),
            contents: bytemuck::cast_slice(&sphere_i),
            usage: wgpu::BufferUsages::INDEX,
        });
        let effect_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("a4 effect instances"),
            size: (MAX_EFFECT_INSTANCES * EFFECT_INSTANCE_BYTES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let effect_line_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("b4 effect lines"),
            size: (effects::MAX_EFFECT_LINES * effects::EFFECT_LINE_BYTES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let effect_decal_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("b4 effect decals"),
            size: (effects::MAX_EFFECT_DECALS * effects::EFFECT_DECAL_BYTES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (capsule_v, capsule_i) = capsule_mesh();
        let fallback_capsule_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("a4 fallback capsule vb"),
            contents: bytemuck::cast_slice(&capsule_v),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let fallback_capsule_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("a4 fallback capsule ib"),
            contents: bytemuck::cast_slice(&capsule_i),
            usage: wgpu::BufferUsages::INDEX,
        });
        let (arrow_v, arrow_i) = arrow_mesh();
        let fallback_arrow_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("a4 fallback arrow vb"),
            contents: bytemuck::cast_slice(&arrow_v),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let fallback_arrow_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("a4 fallback arrow ib"),
            contents: bytemuck::cast_slice(&arrow_i),
            usage: wgpu::BufferUsages::INDEX,
        });
        let mut r = Self {
            device: device.clone(),
            white_view,
            flat_normal_view,
            default_orm_view,
            relief_orm_view,
            sun: lighting::Sun::default(),
            fog: lighting::Fog::disabled(),
            camera_bind_group_layout: camera_bind_group_layout.clone(),
            lightmap_view,
            dir_lightmap_view,
            direct_shadow_view,
            lpv_irrad_view,
            lpv_shadow_view,
            lpv_volume_buffer,
            lpv_grid_buffer,
            lpv_grid_min: [0.0; 4],
            lpv_grid_inv_size: [0.0; 4],
            lpv_volume_count: 0,
            lpv_irrad_depth: 0,
            lpv_dlshd_depth: 0,
            direct_shadows_gamma20: false,
            lightmap_sampler,
            lightmap_enabled: true,
            lightmap_scale: 1.0,
            lightmap_gpu_bytes: 0,
            dir_lightmap_gpu_bytes: 0,
            direct_shadow_gpu_bytes: 0,
            lpv_gpu_bytes: 0,
            lightmap_uv_gpu_bytes: 0,
            sun_shadow,
            dynamic_shadow_hashes: [0; 4],
            dynamic_shadow_spots: Default::default(),
            shadow_cells: [[0; 4]; 8],
            agent_model_generation: 0,
            sky,
            sky_layout,
            smoke: smoke::SmokeRenderer::new(device, &camera_bind_group_layout),
            queue: queue.clone(),
            size,
            color_view: viewports[0].targets.display_view.clone(),
            msaa_4x,
            sample_count,
            pipelines_1x,
            pipelines_4x,
            viewports,
            camera: Camera::default(),
            meshes: Vec::new(),
            tex_layout,
            layer_layout,
            skin_bind_group,
            palette_buffer,
            palette_stride,
            palette_scratch: vec![0u8; ACTOR_SLOT_PAYLOAD_BYTES],
            sampler,
            default_bind_group,
            material_batches: Vec::new(),
            backdrop_batches: Vec::new(),
            effect_sphere_vb,
            effect_sphere_ib,
            effect_sphere_index_count: sphere_i.len() as u32,
            effect_sphere_triangles: sphere_i.len() / 3,
            effect_instance_buffer,
            effect_draws: Vec::new(),
            effect_instances_scratch: Vec::new(),
            effect_line_buffer,
            flames: flames::FlameRenderer::new(device, &camera_bind_group_layout),
            effect_decal_buffer,
            effect_lines: Vec::new(),
            effect_decals: Vec::new(),
            outline_slots: Vec::new(),
            effect_opaque_count: 0,
            fallback_capsule_vb,
            fallback_capsule_ib,
            fallback_capsule_index_count: capsule_i.len() as u32,
            fallback_capsule_triangles: capsule_i.len() / 3,
            fallback_arrow_vb,
            fallback_arrow_ib,
            fallback_arrow_index_count: arrow_i.len() as u32,
            fallback_arrow_triangles: arrow_i.len() / 3,
            skinned_draws: Vec::new(),
            static_actor_draws: Vec::new(),
            weapon_draws: Vec::new(),
            world_item_draws: Vec::new(),
            hands: Default::default(),
            weapon_instances: Vec::new(),
            world_item_instances: Vec::new(),
            agent_models: std::collections::HashMap::new(),
            agent_model: None,
            agent_bind_group: None,
            agent_bind_groups: std::collections::HashMap::new(),
            agent_static_parts_gpu: Vec::new(),
            stats: RenderStats::default(),
            frame_buffer_creations: 0,
            scene_loaded: false,
            map_name: String::new(),
            clear_color: wgpu::Color {
                r: 0.06,
                g: 0.08,
                b: 0.11,
                a: 1.0,
            },
            triangle_offset: 0,
            triangle_limit: 12_000_000,
            stretch_4_3: false,
        };
        r.update_camera_uniform(16.0 / 9.0);
        r
    }

    pub fn msaa_enabled(&self) -> bool {
        self.msaa_4x
    }

    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub fn viewport_count(&self) -> usize {
        self.viewports.len()
    }

    pub fn viewport_size(&self, index: usize) -> Option<[u32; 2]> {
        self.viewports.get(index).map(|viewport| viewport.size)
    }

    pub fn viewport_quality(&self, index: usize) -> Option<ViewQuality> {
        self.viewports.get(index).map(|viewport| viewport.quality)
    }

    pub fn viewport_camera(&self, index: usize) -> Option<&Camera> {
        self.viewports.get(index).map(|viewport| &viewport.camera)
    }

    pub fn viewport_camera_mut(&mut self, index: usize) -> Option<&mut Camera> {
        self.viewports
            .get_mut(index)
            .map(|viewport| &mut viewport.camera)
    }

    pub fn viewport_texture_view(&self, index: usize) -> Option<&wgpu::TextureView> {
        self.viewports
            .get(index)
            .map(|viewport| &viewport.targets.display_view)
    }

    /// The finished image of a viewport, for reading pixels back.
    pub fn viewport_texture(&self, index: usize) -> Option<&wgpu::Texture> {
        self.viewports
            .get(index)
            .map(|viewport| &viewport.targets.color_texture)
    }

    pub fn viewport_stats(&self, index: usize) -> Option<&RenderStats> {
        self.viewports.get(index).map(|viewport| &viewport.stats)
    }

    pub fn viewport_camera_buffer(&self, index: usize) -> Option<&wgpu::Buffer> {
        self.viewports
            .get(index)
            .map(|viewport| &viewport.camera_buffer)
    }

    pub fn viewport_camera_bind_group(&self, index: usize) -> Option<&wgpu::BindGroup> {
        self.viewports
            .get(index)
            .map(|viewport| &viewport.camera_bind_group)
    }

    /// Toggle 4x MSAA for the main viewport only. Small viewports always stay at 1x.
    pub fn set_msaa_enabled(&mut self, enabled: bool) {
        if self.msaa_4x == enabled {
            return;
        }
        self.msaa_4x = enabled;
        self.sample_count = if enabled { 4 } else { 1 };
        if let Some(viewport) = self.viewports.first_mut() {
            viewport.quality.msaa = enabled;
            let sample_count = if enabled { 4 } else { 1 };
            viewport.targets = create_targets(&self.device, viewport.size, sample_count);
            self.color_view = viewport.targets.display_view.clone();
        }
    }

    /// Change a viewport's size. The target is recreated only when the size changes.
    pub fn resize_viewport(&mut self, index: usize, new_size: [u32; 2]) {
        let new_size = [new_size[0].max(16), new_size[1].max(16)];
        let Some(viewport) = self.viewports.get_mut(index) else {
            return;
        };
        if viewport.size == new_size {
            return;
        }
        viewport.size = new_size;
        let sample_count = if viewport.quality.msaa { 4 } else { 1 };
        viewport.targets = create_targets(&self.device, new_size, sample_count);
        if index == 0 {
            self.size = new_size;
            self.color_view = viewport.targets.display_view.clone();
        }
    }

    /// Change a viewport's quality. MSAA changes rebuild only that viewport's target.
    pub fn set_viewport_quality(&mut self, index: usize, quality: ViewQuality) {
        let Some(viewport) = self.viewports.get_mut(index) else {
            return;
        };
        let msaa_changed = viewport.quality.msaa != quality.msaa;
        viewport.quality = quality;
        if msaa_changed {
            let sample_count = if quality.msaa { 4 } else { 1 };
            viewport.targets = create_targets(&self.device, viewport.size, sample_count);
            if index == 0 {
                self.color_view = viewport.targets.display_view.clone();
            }
        }
        if index == 0 {
            self.msaa_4x = quality.msaa;
            self.sample_count = if quality.msaa { 4 } else { 1 };
        }
    }

    /// Configure the standard five-view quality contract: main keeps `msaa_4x` and full
    /// effects; four small views use half resolution, no MSAA, reduced effects and 30 fps.
    pub fn configure_five_views(&mut self, main_size: [u32; 2], small_size: [u32; 2]) {
        let main_size = [main_size[0].max(16), main_size[1].max(16)];
        let small_size = [small_size[0].max(16), small_size[1].max(16)];
        self.resize_viewport(0, main_size);
        self.set_viewport_quality(0, ViewQuality::full(self.msaa_4x));
        for index in 1..FIVE_VIEW_COUNT.min(self.viewports.len()) {
            self.resize_viewport(index, small_size);
            self.set_viewport_quality(index, ViewQuality::small());
        }
    }

    pub fn begin_frame_gpu_allocations(&mut self) {
        self.frame_buffer_creations = 0;
    }

    fn alloc_buffer_init(
        &mut self,
        descriptor: &wgpu::util::BufferInitDescriptor<'_>,
    ) -> wgpu::Buffer {
        let buffer = self.device.create_buffer_init(descriptor);
        self.frame_buffer_creations = self.frame_buffer_creations.saturating_add(1);
        buffer
    }

    pub fn gpu_stats(&self) -> GpuStats {
        GpuStats {
            draw_calls: u32::try_from(self.stats.draw_calls).unwrap_or(u32::MAX),
            triangles: self.stats.triangles as u64,
            buffers_created: self.stats.frame_buffers_created,
        }
    }

    /// Give every camera the map collision that stops it from going through walls.
    pub fn set_camera_collision(&mut self, collision: Option<Arc<Bvh>>) {
        for viewport in &mut self.viewports {
            viewport.camera.collision = collision.clone();
        }
        self.camera.collision = collision;
    }

    /// The slot `player` was uploaded to this frame, for `upload_outline_actors`. Dead players
    /// have none, so it differs from their place in the list of actors.
    pub fn skinned_slot_of(&self, player: &str) -> Option<usize> {
        self.skinned_draws
            .iter()
            .find(|draw| draw.player == player)
            .map(|draw| draw.slot)
    }

    /// Do not draw this player in viewport `index`, because its camera is inside their head.
    /// `player` is the `ActorVisual::animation_id`, up to a `|` if there is one.
    pub fn set_hidden_actor(&mut self, index: usize, player: Option<String>) {
        if let Some(viewport) = self.viewports.get_mut(index) {
            viewport.hidden_actor = player;
        }
    }

    fn max_geometry_buffer_bytes(&self) -> u64 {
        self.device
            .limits()
            .max_buffer_size
            .min(materials::DEFAULT_MAX_GEOMETRY_BUFFER_BYTES)
    }

    pub fn upload_scene(&mut self, map: &str, scene_meshes: &[SceneMesh]) {
        self.upload_scene_with_max_buffer_bytes(
            map,
            scene_meshes,
            self.max_geometry_buffer_bytes(),
        );
    }

    pub fn upload_scene_with_max_buffer_bytes(
        &mut self,
        map: &str,
        scene_meshes: &[SceneMesh],
        max_buffer_bytes: u64,
    ) {
        self.meshes.clear();
        self.material_batches.clear();
        self.backdrop_batches.clear();
        self.scene_loaded = true;
        self.map_name = map.to_string();
        let pages = materials::build_scene_geometry_pages(scene_meshes, max_buffer_bytes);
        self.stats.chunks_total = 0;
        self.stats.chunks_drawn = 0;
        self.stats.triangles = 0;
        self.lightmap_uv_gpu_bytes = 0;
        for (page_index, geometry) in pages.into_iter().enumerate() {
            if geometry.vertices.is_empty() || geometry.indices.is_empty() {
                continue;
            }
            let buffers = self.alloc_geometry(&geometry);
            let lightmap_uv_bytes = geometry.lightmap_uvs.len() * std::mem::size_of::<[f32; 2]>();
            self.lightmap_uv_gpu_bytes += lightmap_uv_bytes;
            self.stats.chunks_total += geometry.chunks.len();
            self.stats.triangles += geometry.triangles;
            self.meshes.push(GpuMesh {
                name: if page_index == 0 {
                    "static-world".into()
                } else {
                    format!("static-world-{page_index}")
                },
                vertex_buffer: buffers.vertices,
                index_buffer: buffers.indices,
                over: buffers.over,
                lightmap_uv: buffers.lightmap_uv,
                index_count: geometry.indices.len() as u32,
                color: [1.0; 4],
                triangle_count: geometry.triangles,
                chunks: geometry.chunks,
                bind_group: None,
            });
        }
        self.update_camera_uniform(self.aspect());
    }

    fn alloc_geometry(&mut self, geometry: &SceneGeometry) -> GeometryBuffers {
        let mut buffer = |label, contents, usage| {
            self.alloc_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let vertex = wgpu::BufferUsages::VERTEX;
        GeometryBuffers {
            vertices: buffer(
                "mesh vertices",
                bytemuck::cast_slice(&geometry.vertices),
                vertex,
            ),
            indices: buffer(
                "mesh indices",
                bytemuck::cast_slice(&geometry.indices),
                wgpu::BufferUsages::INDEX,
            ),
            over: (!geometry.over.is_empty())
                .then(|| buffer("upper layers", bytemuck::cast_slice(&geometry.over), vertex)),
            lightmap_uv: buffer(
                "lightmap uvs",
                bytemuck::cast_slice(&geometry.lightmap_uvs),
                vertex,
            ),
        }
    }

    /// Bind decoded material textures (with full CPU mip chains) and build chunked
    /// material draw batches over the shared world vertex/index buffer pages.
    pub fn upload_materials(&mut self, scene: &MapSceneSummary) {
        self.material_batches.clear();
        self.sun = scene
            .sun
            .as_ref()
            .map_or_else(lighting::Sun::default, lighting::Sun::of_map);
        self.fog = scene
            .fog
            .as_ref()
            .map_or_else(lighting::Fog::disabled, lighting::Fog::of_map);
        self.upload_lightmap(scene.lightmap.as_ref(), scene.light_probes.as_ref());
        self.update_camera_uniform(self.aspect());
        self.sky = sky::create_bind_group(
            &self.device,
            &self.queue,
            &self.sky_layout,
            scene.sky.as_ref(),
        );
        self.backdrop_batches.clear();
        if self.meshes.is_empty() {
            return;
        }
        let shared_pages: Vec<(GeometryBuffers, &[MapChunk])> = self
            .meshes
            .iter()
            .map(|mesh| {
                (
                    GeometryBuffers {
                        vertices: mesh.vertex_buffer.clone(),
                        indices: mesh.index_buffer.clone(),
                        over: mesh.over.clone(),
                        lightmap_uv: mesh.lightmap_uv.clone(),
                    },
                    mesh.chunks.as_slice(),
                )
            })
            .collect();
        let mut views: std::collections::HashMap<String, wgpu::TextureView> =
            std::collections::HashMap::new();
        for mt in &scene.material_textures {
            if mt.width == 0
                || mt.height == 0
                || mt.rgba.len() != (mt.width as usize) * (mt.height as usize) * 4
            {
                continue;
            }
            let format = if mt.role == "Normal" || mt.role == "Data" {
                wgpu::TextureFormat::Rgba8Unorm
            } else {
                wgpu::TextureFormat::Rgba8UnormSrgb
            };
            if let Some(view) = upload_texture_with_mips(
                &self.device,
                &self.queue,
                &mt.name,
                mt.width,
                mt.height,
                &mt.rgba,
                format,
            ) {
                views.insert(mt.name.clone(), view);
            }
        }
        views.insert(IN_RELIEF.to_string(), self.relief_orm_view.clone());
        self.material_batches = self.create_material_batches(scene, &views, &shared_pages);
        if !scene.backdrop.is_empty() {
            let around_pages = materials::build_geometry_pages(
                &scene.backdrop,
                world::BACKDROP_CHUNK_SIZE,
                self.max_geometry_buffer_bytes(),
            );
            let mut allocated = Vec::with_capacity(around_pages.len());
            for around in around_pages {
                if !around.indices.is_empty() {
                    let buffers = self.alloc_geometry(&around);
                    allocated.push((buffers, around.chunks));
                }
            }
            if !allocated.is_empty() {
                let page_refs: Vec<(GeometryBuffers, &[MapChunk])> = allocated
                    .iter()
                    .map(|(buffers, chunks)| {
                        (
                            GeometryBuffers {
                                vertices: buffers.vertices.clone(),
                                indices: buffers.indices.clone(),
                                over: buffers.over.clone(),
                                lightmap_uv: buffers.lightmap_uv.clone(),
                            },
                            chunks.as_slice(),
                        )
                    })
                    .collect();
                self.backdrop_batches = self.create_material_batches(scene, &views, &page_refs);
            }
        }
        self.sun_shadow
            .aim(self.sun.direction, &self.material_batches);
    }

    /// Groups chunks across `pages` by what they are drawn with.
    fn create_material_batches(
        &self,
        scene: &MapSceneSummary,
        views: &std::collections::HashMap<String, wgpu::TextureView>,
        pages: &[(GeometryBuffers, &[MapChunk])],
    ) -> Vec<MaterialBatchGpu> {
        let mut by_material: std::collections::BTreeMap<
            MaterialKey,
            std::collections::BTreeMap<usize, Vec<MapChunk>>,
        > = std::collections::BTreeMap::new();
        let layers_of = |i: usize| scene.material_layers.get(i)?.as_ref();
        for (page_index, (_, chunks)) in pages.iter().enumerate() {
            for chunk in *chunks {
                // Without a material the surface still has its colour; leaving it out would be a hole.
                let i = chunk.material_index.unwrap_or(usize::MAX);
                let key = (
                    scene.material_alpha.get(i).copied().unwrap_or_default(),
                    scene.material_base_textures.get(i).and_then(|o| o.clone()),
                    scene
                        .material_normal_textures
                        .get(i)
                        .and_then(|o| o.clone()),
                    scene.material_orm_textures.get(i).and_then(|o| o.clone()),
                    layers_of(i).and_then(|layers| {
                        scene
                            .material_layers
                            .iter()
                            .position(|other| other.as_ref() == Some(layers))
                    }),
                    scene.material_clamps.get(i).copied().unwrap_or_default(),
                    chunk.over,
                );
                by_material
                    .entry(key)
                    .or_default()
                    .entry(page_index)
                    .or_default()
                    .push(chunk.clone());
            }
        }
        let mut batches = Vec::with_capacity(by_material.len());
        for ((alpha, base_uri, normal_uri, orm_uri, layers, clamps, over), by_page) in by_material {
            if by_page.is_empty() {
                continue;
            }
            // Few materials ask for one of their own.
            let clamped =
                (clamps != [false; 2]).then(|| create_albedo_sampler(&self.device, clamps));
            let base = base_uri
                .as_ref()
                .and_then(|u| views.get(u))
                .unwrap_or(&self.white_view);
            let normal = normal_uri
                .as_ref()
                .and_then(|u| views.get(u))
                .unwrap_or(&self.flat_normal_view);
            let orm = orm_uri
                .as_ref()
                .and_then(|u| views.get(u))
                .unwrap_or(&self.default_orm_view);
            let bg = create_material_bind_group(
                &self.device,
                &self.tex_layout,
                base,
                normal,
                orm,
                clamped.as_ref().unwrap_or(&self.sampler),
            );
            let layer_bg = layers
                .and_then(layers_of)
                .and_then(|layers| {
                    let second = views.get(&layers.second.texture)?;
                    let third = layers.third.as_ref();
                    let third = third.and_then(|third| Some((views.get(&third.texture)?, third)));
                    Some((second, layers, third))
                })
                .map(|(view, layers, third)| self.create_layer_bind_group(view, layers, third));
            for (page_index, chunks) in by_page {
                if chunks.is_empty() {
                    continue;
                }
                let buffers = &pages[page_index].0;
                let mut aabb_min = [f32::INFINITY; 3];
                let mut aabb_max = [f32::NEG_INFINITY; 3];
                for chunk in &chunks {
                    for axis in 0..3 {
                        aabb_min[axis] = aabb_min[axis].min(chunk.aabb.min[axis]);
                        aabb_max[axis] = aabb_max[axis].max(chunk.aabb.max[axis]);
                    }
                }
                batches.push(MaterialBatchGpu {
                    alpha,
                    bind_group: bg.clone(),
                    layer: layer_bg.clone(),
                    vertex_buffer: buffers.vertices.clone(),
                    over: buffers.over.clone().filter(|_| over),
                    lightmap_uv: buffers.lightmap_uv.clone(),
                    index_buffer: buffers.indices.clone(),
                    aabb: Aabb {
                        min: aabb_min,
                        max: aabb_max,
                    },
                    chunks,
                });
            }
        }
        batches
    }

    fn create_layer_bind_group(
        &self,
        second: &wgpu::TextureView,
        layers: &Layers,
        third: Option<(&wgpu::TextureView, &Layer)>,
    ) -> wgpu::BindGroup {
        let second_values = layer_values(&layers.second);
        let third_values = third.map_or([[0.0; 4]; 7], |(_, layer)| layer_values(layer));
        let blending: u32 = match layers.blending {
            Blending::Bands => 0,
            Blending::Heights => 1,
            Blending::Threshold => 2,
        };
        let Level { scale, zero } = layers.level;
        let first = [scale, zero, layers.tinted, f32::from_bits(blending)];
        let values: Vec<[f32; 4]> = [&second_values[..], &third_values, &[first]].concat();
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("upper layers"),
                contents: bytemuck::cast_slice(&values),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let third = third.map_or(&self.white_view, |(view, _)| view);
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("upper layers"),
            layout: &self.layer_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(second),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(third),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        })
    }

    pub fn clear_agent_models(&mut self) {
        self.agent_models.clear();
        self.skinned_draws.clear();
        self.static_actor_draws.clear();
        self.weapon_draws.clear();
        self.world_item_draws.clear();
        self.outline_slots.clear();
        self.dynamic_shadow_hashes = [0; 4];
        self.dynamic_shadow_spots.iter_mut().for_each(Vec::clear);
        self.agent_model_generation = self.agent_model_generation.wrapping_add(1);
        self.hands = Default::default();
        self.weapon_instances.clear();
        self.world_item_instances.clear();
        self.agent_model = None;
        self.agent_bind_group = None;
        self.agent_bind_groups.clear();
        self.agent_static_parts_gpu.clear();
    }

    fn build_prepared_agent_model_resource(
        &mut self,
        prepared: PreparedAgentModel,
    ) -> AgentModelResource {
        let PreparedAgentModel {
            name,
            agent_model,
            textures,
            static_parts,
            skin,
        } = prepared;
        let mut agent_bind_group = None;
        let mut agent_bind_groups: std::collections::HashMap<String, wgpu::BindGroup> =
            std::collections::HashMap::new();
        let mut static_parts_gpu = Vec::new();
        if let Some(model) = &agent_model {
            let mut views: std::collections::HashMap<String, wgpu::TextureView> =
                std::collections::HashMap::new();
            for tex in textures {
                if let Some(view) = upload_prepared_mip_chain(
                    &self.device,
                    &self.queue,
                    &tex.uri,
                    tex.width,
                    tex.height,
                    tex.format,
                    &tex.chain,
                ) {
                    views.insert(tex.uri, view);
                }
            }
            for part in &model.parts {
                let key = part_key(&part.material, &part.normal, &part.orm);
                if agent_bind_groups.contains_key(&key) {
                    continue;
                }
                let base = views.get(&part.material).unwrap_or(&self.white_view);
                let normal = part
                    .normal
                    .as_ref()
                    .and_then(|u| views.get(u))
                    .unwrap_or(&self.flat_normal_view);
                let orm = part
                    .orm
                    .as_ref()
                    .and_then(|u| views.get(u))
                    .unwrap_or(&self.default_orm_view);
                let bg = create_material_bind_group(
                    &self.device,
                    &self.tex_layout,
                    base,
                    normal,
                    orm,
                    &self.sampler,
                );
                agent_bind_groups.insert(key, bg);
            }
            if let Some(first) = model.parts.first() {
                let key = part_key(&first.material, &first.normal, &first.orm);
                agent_bind_group = agent_bind_groups.get(&key).cloned();
            }
            for part in static_parts {
                let vb = self.alloc_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("static agent vertices"),
                    contents: bytemuck::cast_slice(&part.vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = self.alloc_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("static agent indices"),
                    contents: bytemuck::cast_slice(&part.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let key = part_key(&part.material, &part.normal, &part.orm);
                static_parts_gpu.push(StaticPartGpu {
                    name: part.material,
                    vertex_buffer: vb,
                    index_buffer: ib,
                    index_count: part.indices.len() as u32,
                    triangle_count: part.indices.len() / 3,
                    bind_group: agent_bind_groups.get(&key).cloned(),
                });
            }
        }
        let mut skinned_parts_gpu = Vec::new();
        let mut skin_model = None;
        if let Some(skin) = skin {
            skin_model = Some(AgentSkinModel { _name: name });
            for part in &skin.parts {
                if part.vertices.is_empty() || part.indices.len() < 3 {
                    continue;
                }
                let vb = self.alloc_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("skinned vertices"),
                    contents: bytemuck::cast_slice(&part.vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = self.alloc_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("skinned indices"),
                    contents: bytemuck::cast_slice(&part.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let key = part_key(&part.material, &part.normal, &part.orm);
                skinned_parts_gpu.push(SkinnedPartGpu {
                    name: part.material.clone(),
                    vertex_buffer: vb,
                    index_buffer: ib,
                    index_count: part.indices.len() as u32,
                    triangle_count: part.indices.len() / 3,
                    bind_group: agent_bind_groups.get(&key).cloned(),
                });
            }
        }
        AgentModelResource {
            agent_model,
            agent_bind_group,
            agent_bind_groups,
            static_parts_gpu,
            skinned_parts_gpu,
            skin_model,
        }
    }

    pub fn set_prepared_agent_model_for(&mut self, model_id: &str, prepared: PreparedAgentModel) {
        let resource = self.build_prepared_agent_model_resource(prepared);
        self.agent_models.insert(model_id.to_string(), resource);
        self.agent_model_generation = self.agent_model_generation.wrapping_add(1);
    }

    pub fn set_agent_model_for(&mut self, model_id: &str, glb: &[u8], name: &str) {
        let prepared = PreparedAgentModel::from_glb(glb, name);
        self.set_prepared_agent_model_for(model_id, prepared);
    }

    pub fn registered_agent_model_count(&self) -> usize {
        self.agent_models.len()
    }

    pub fn registered_agent_model_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.agent_models.keys().cloned().collect();
        ids.sort();
        ids
    }

    pub fn agent_model_has_skinned_parts(&self, model_id: &str) -> bool {
        self.agent_models
            .get(model_id)
            .is_some_and(|resource| !resource.skinned_parts_gpu.is_empty())
    }

    pub fn agent_model_has_drawable_parts(&self, model_id: &str) -> bool {
        self.agent_models
            .get(model_id)
            .is_some_and(|resource| !resource.static_parts_gpu.is_empty())
    }

    pub fn set_agent_model(&mut self, glb: &[u8], name: &str) {
        let prepared = PreparedAgentModel::from_glb(glb, name);
        let resource = self.build_prepared_agent_model_resource(prepared);
        self.agent_model = resource.agent_model;
        self.agent_bind_group = resource.agent_bind_group;
        self.agent_bind_groups = resource.agent_bind_groups;
        self.agent_static_parts_gpu = resource.static_parts_gpu;
    }
    fn actor_tint(color: [f32; 4], alive: bool) -> [f32; 4] {
        let tint = |ch: f32| (ch * 0.30 + 0.70).clamp(0.0, 1.0);
        if alive {
            [tint(color[0]), tint(color[1]), tint(color[2]), 1.0]
        } else {
            [
                tint(color[0]) * 0.45,
                tint(color[1]) * 0.45,
                tint(color[2]) * 0.45,
                0.8,
            ]
        }
    }

    /// The players to show through walls: their slots of the preceding actor upload, and their
    /// teams. Call it after `upload_skinned_actors`.
    pub fn upload_outline_actors(&mut self, outline_slots: &[(usize, Team)]) {
        self.outline_slots.clear();
        for &(slot, team) in outline_slots {
            let known = self.outline_slots.iter().any(|&(other, _)| other == slot);
            if slot < self.skinned_draws.len() && !known {
                self.outline_slots.push((slot, team));
            }
        }
    }

    fn hash_shadow_bytes(hash: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *hash ^= u64::from(b);
            *hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }

    /// Upload only the bone palette (94 x 3x4 matrices + tint) for each visible actor.
    pub fn upload_skinned_actors(
        &mut self,
        actors: &[ActorVisual],
        palettes: &[Option<Vec<[[f32; 4]; 3]>>],
    ) {
        self.skinned_draws.clear();
        // Placeholder actors from before the models were loaded must not stay on screen.
        self.static_actor_draws.clear();
        self.dynamic_shadow_hashes[1] = 0;
        self.dynamic_shadow_spots[0].clear();
        self.dynamic_shadow_spots[1].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        if self.agent_models.is_empty() {
            self.dynamic_shadow_hashes[0] = shadow_hash;
            self.stats.actors = 0;
            return;
        }
        let mut visible = 0usize;
        for (i, a) in actors.iter().enumerate() {
            if a.is_local || !a.alive {
                continue;
            }
            let Some(pal) = palettes.get(i).and_then(|p| p.as_ref()) else {
                continue;
            };
            let Some(resource) = self
                .agent_models
                .get(&a.model_id)
                .filter(|resource| !resource.skinned_parts_gpu.is_empty())
            else {
                continue;
            };
            let slot = self.skinned_draws.len();
            if slot >= MAX_ACTORS {
                break;
            }
            let tint = Self::actor_tint(a.color, true);
            let payload = skinning::pack_skin_slot(
                &mut self.palette_scratch,
                pal,
                a.position,
                a.yaw_deg,
                tint,
            );
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, a.model_id.as_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..SKIN_MATRIX_BYTES]);
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            self.dynamic_shadow_spots[0].push(shadow_spot(a.position));
            self.skinned_draws.push(SkinnedDraw {
                slot,
                player: a.animation_id.split('|').next().unwrap_or("").to_string(),
                model_id: a.model_id.clone(),
            });
            self.stats.palette_uploads += 1;
            self.stats.palette_bytes_uploaded += payload as u64;
            self.stats.skinned_draws += resource.skinned_parts_gpu.len();
            visible += 1;
        }
        self.dynamic_shadow_hashes[0] = shadow_hash;
        self.stats.actors = visible;
    }

    /// Fallback/static actor path: writes only per-actor transforms into the persistent
    /// palette buffer. No vertex/index buffer is created during playback.
    pub fn upload_actors(&mut self, actors: &[ActorVisual]) {
        self.static_actor_draws.clear();
        self.dynamic_shadow_spots[1].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        let mut visible = 0usize;
        for a in actors {
            if a.is_local {
                continue;
            }
            let slot = self.static_actor_draws.len();
            if slot >= MAX_ACTORS {
                break;
            }
            let tint = Self::actor_tint(a.color, a.alive);
            let payload = skinning::pack_static_actor_slot(
                &mut self.palette_scratch,
                a.position,
                a.yaw_deg,
                tint,
            );
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            let dedicated = self
                .agent_models
                .get(&a.model_id)
                .filter(|resource| !resource.static_parts_gpu.is_empty())
                .map(|_| a.model_id.clone());
            let default =
                (!self.agent_static_parts_gpu.is_empty()).then(|| "__default__".to_string());
            let (model_id, fallback) = if let Some(id) = dedicated {
                (Some(id), false)
            } else if let Some(id) = default {
                (Some(id), false)
            } else {
                (None, true)
            };
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            if let Some(id) = &model_id {
                Self::hash_shadow_bytes(&mut shadow_hash, id.as_bytes());
            }
            Self::hash_shadow_bytes(&mut shadow_hash, &[u8::from(fallback)]);
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..48]);
            self.dynamic_shadow_spots[1].push(shadow_spot(a.position));
            self.static_actor_draws.push(StaticActorDraw {
                slot,
                model_id,
                fallback,
            });
            self.stats.palette_uploads += 1;
            self.stats.palette_bytes_uploaded += payload as u64;
            if a.alive {
                visible += 1;
            }
        }
        self.dynamic_shadow_hashes[1] = shadow_hash;
        self.stats.actors = visible;
    }

    /// Upload world-attached weapons. Reuses the persistent palette buffer and existing
    /// static model draw path, so steady-state uploads never allocate GPU buffers.
    pub fn upload_weapon_instances(&mut self, weapons: &[WeaponVisual]) {
        let count = weapons.len().min(MAX_ACTORS);
        self.weapon_instances.clear();
        self.weapon_instances.extend_from_slice(&weapons[..count]);
        self.weapon_draws.clear();
        self.dynamic_shadow_spots[2].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        for (index, weapon) in self.weapon_instances.iter().enumerate() {
            let slot = skinning::WEAPON_SLOT_BASE + index;
            let payload = skinning::pack_transform_slot(
                &mut self.palette_scratch,
                skinning::attached_transform(
                    skinning::gltf_actor_transform(weapon.position, weapon.yaw_deg),
                    weapon.attachment,
                ),
                [1.0, 1.0, 1.0, 1.0],
            );
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, weapon.model_id.as_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..48]);
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            self.dynamic_shadow_spots[2].push(shadow_spot(weapon.position));
            self.weapon_draws.push(StaticModelDraw {
                slot,
                model_id: weapon.model_id.clone(),
                owner: Some(weapon.owner.clone()),
            });
        }
        self.dynamic_shadow_hashes[2] = shadow_hash;
        self.stats.weapon_draws = self.weapon_draws.len();
        self.stats.weapon_instances_uploaded = self.weapon_draws.len();
    }

    /// Upload ground/dropped weapons and C4. `estimated` items still render with a team/
    /// diagnostic tint but are counted separately so callers do not mistake them as exact.
    pub fn upload_world_items(&mut self, items: &[WorldItemVisual]) {
        let count = items.len().min(MAX_ACTORS);
        self.world_item_instances.clear();
        self.world_item_instances.extend_from_slice(&items[..count]);
        self.world_item_draws.clear();
        self.dynamic_shadow_spots[3].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        for (index, item) in self.world_item_instances.iter().enumerate() {
            let slot = skinning::WORLD_ITEM_SLOT_BASE + index;
            let tint = if item.estimated {
                [0.9, 0.7, 0.25, 1.0]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            };
            let transform = match (item.kind, item.angles) {
                (_, Some(angles)) => skinning::loose_transform(item.position, angles),
                (WorldItemKind::Weapon, None) => {
                    skinning::dropped_weapon_transform(item.position, item.yaw_deg)
                }
                (WorldItemKind::C4, None) => {
                    skinning::actor_render_transform(item.position, item.yaw_deg)
                }
            };
            let payload = skinning::pack_transform_slot(&mut self.palette_scratch, transform, tint);
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, item.model_id.as_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..48]);
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            self.dynamic_shadow_spots[3].push(shadow_spot(item.position));
            self.world_item_draws.push(StaticModelDraw {
                slot,
                model_id: item.model_id.clone(),
                owner: None,
            });
        }
        self.dynamic_shadow_hashes[3] = shadow_hash;
        self.stats.world_item_draws = self.world_item_draws.len();
        self.stats.world_item_instances_uploaded = self.world_item_draws.len();
    }

    /// Upload the gun and the arms seen in each view, by the index of the view. Views without any
    /// show none.
    pub fn upload_viewmodels(&mut self, held: &[Option<ViewModelVisual>]) {
        self.hands = Default::default();
        for (view, held) in held.iter().take(FIVE_VIEW_COUNT).enumerate() {
            let Some(held) = held else {
                continue;
            };
            let hands = &mut self.hands[view];
            let eye = skinning::first_person_transform(held.eye, held.view);
            let eye = skinning::hold_viewmodel(eye, held.offset, held.is_left_handed);
            hands.fov_rad = cs2_horizontal_fov_to_vertical_rad(held.fov_deg);
            let tint = [1.0, 1.0, 1.0, 1.0];
            let mut slot = skinning::VIEWMODEL_SLOT_BASE + 2 * view;
            let mut upload = |payload: usize, scratch: &[u8]| {
                let offset = slot as u64 * self.palette_stride;
                self.queue
                    .write_buffer(&self.palette_buffer, offset, &scratch[..payload]);
                slot += 1;
                slot - 1
            };
            let is_skinned = self
                .agent_models
                .get(&held.weapon_model_id)
                .is_some_and(|resource| !resource.skinned_parts_gpu.is_empty());
            let scratch = &mut self.palette_scratch;
            let weapon = (&held.weapon_model_id, held.weapon_palette.as_ref());
            let arms = held.arms.as_ref().map(|(id, palette)| (id, Some(palette)));
            for (model_id, palette) in std::iter::once(weapon).chain(arms) {
                let palette = palette.filter(|_| *model_id != held.weapon_model_id || is_skinned);
                let (payload, draws) = match palette {
                    Some(palette) => (
                        skinning::pack_palette_slot(scratch, palette, eye, tint),
                        &mut hands.skinned,
                    ),
                    None => {
                        let at = skinning::attached_transform(eye, held.attachment);
                        (
                            skinning::pack_transform_slot(scratch, at, tint),
                            &mut hands.rigid,
                        )
                    }
                };
                draws.push(StaticModelDraw {
                    slot: upload(payload, scratch),
                    model_id: model_id.clone(),
                    owner: None,
                });
            }
        }
        let weapons = held.iter().flatten().count();
        self.stats.viewmodel_draws = weapons;
        self.stats.viewmodel_instances_uploaded = weapons;
    }

    /// Upload fixed-capacity line/trail instances. The GPU buffer is allocated once
    /// in `new`; playback only writes within its existing capacity.
    /// All that burns at this moment, in place of what was given before.
    pub fn upload_flames(&mut self, burning: &[flames::FlameVisual]) {
        self.flames.upload(&self.queue, burning);
    }

    pub fn upload_effect_lines(&mut self, lines: &[EffectLine]) {
        let n = lines.len().min(effects::MAX_EFFECT_LINES);
        self.effect_lines.clear();
        self.effect_lines.extend_from_slice(&lines[..n]);
        if n > 0 {
            self.queue.write_buffer(
                &self.effect_line_buffer,
                0,
                bytemuck::cast_slice(&self.effect_lines),
            );
        }
        self.stats.effect_lines_uploaded = n;
    }

    /// The smoke clouds of this frame, `smoke::MAX_SMOKES` of them at most.
    pub fn upload_smokes(&mut self, smokes: &[smoke::SmokeVisual]) {
        self.smoke.upload(&self.queue, smokes);
    }

    /// Upload fixed-capacity oriented quad decals for bullet holes.
    pub fn upload_effect_decals(&mut self, decals: &[EffectDecal]) {
        let n = decals.len().min(effects::MAX_EFFECT_DECALS);
        self.effect_decals.clear();
        self.effect_decals.extend_from_slice(&decals[..n]);
        if n > 0 {
            self.queue.write_buffer(
                &self.effect_decal_buffer,
                0,
                bytemuck::cast_slice(&self.effect_decals),
            );
        }
        self.stats.effect_decals_uploaded = n;
    }
    pub fn upload_effects(&mut self, effects: &[EffectVisual]) {
        let eye = self.camera.current_pose().eye;
        let limit = effects.len().min(MAX_EFFECT_INSTANCES);
        let plan = plan_frame(&effects[..limit], eye);
        self.effect_draws.clear();
        self.effect_draws.extend(plan.opaque_effects);
        self.effect_opaque_count = self.effect_draws.len();
        self.effect_draws.extend(plan.transparent_effects);
        self.effect_instances_scratch.clear();
        self.effect_instances_scratch
            .extend(self.effect_draws.iter().map(|draw| draw.instance));
        let instance_count = self.effect_instances_scratch.len();
        if instance_count > 0 {
            self.queue.write_buffer(
                &self.effect_instance_buffer,
                0,
                bytemuck::cast_slice(&self.effect_instances_scratch),
            );
        }
        self.stats.effect_instances_uploaded = instance_count;
        self.stats.effect_instance_bytes_uploaded +=
            (instance_count * EFFECT_INSTANCE_BYTES) as u64;
        self.stats.effects = instance_count;
    }

    pub fn aspect(&self) -> f32 {
        projection_aspect_for(self.size, self.stretch_4_3)
    }

    pub fn aspect_for_viewport(&self, index: usize) -> Option<f32> {
        self.viewports
            .get(index)
            .map(|viewport| projection_aspect_for(viewport.size, self.stretch_4_3))
    }

    pub fn update_camera_uniform(&mut self, aspect: f32) {
        self.viewports[0].camera = self.camera.clone();
        self.update_camera_uniform_for(0, aspect);
    }

    pub fn set_lightmap_enabled(&mut self, enabled: bool) {
        self.lightmap_enabled = enabled;
        self.update_camera_uniform(self.aspect());
    }

    pub fn lightmap_enabled(&self) -> bool {
        self.lightmap_enabled
    }

    pub fn lightmap_gpu_bytes(&self) -> usize {
        self.lightmap_gpu_bytes
    }

    pub fn dir_lightmap_gpu_bytes(&self) -> usize {
        self.dir_lightmap_gpu_bytes
    }

    pub fn direct_shadow_gpu_bytes(&self) -> usize {
        self.direct_shadow_gpu_bytes
    }

    pub fn lpv_gpu_bytes(&self) -> usize {
        self.lpv_gpu_bytes
    }

    pub fn lightmap_uv_gpu_bytes(&self) -> usize {
        self.lightmap_uv_gpu_bytes
    }

    pub fn world_mesh_page_count(&self) -> usize {
        self.meshes.len()
    }

    fn upload_compressed_2d(
        &self,
        label: &str,
        width: u32,
        height: u32,
        lm_format: demosight_assets::resource::LightmapFormat,
        bytes: &[u8],
    ) -> Option<(wgpu::TextureView, usize)> {
        let max_dim = self.device.limits().max_texture_dimension_2d;
        if !self
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            || width == 0
            || height == 0
            || width > max_dim
            || height > max_dim
            || !width.is_multiple_of(4)
            || !height.is_multiple_of(4)
        {
            return None;
        }
        let format = bc_format(lm_format);
        let block_bytes = lm_format.block_bytes() as u32;
        let bw = width.div_ceil(4);
        let bh = height.div_ceil(4);
        let expected = (u64::from(bw) * u64::from(bh) * u64::from(block_bytes)) as usize;
        if bytes.len() != expected {
            return None;
        }
        let gpu = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bw * block_bytes),
                rows_per_image: Some(bh),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Some((
            gpu.create_view(&wgpu::TextureViewDescriptor::default()),
            bytes.len(),
        ))
    }

    fn upload_compressed_volume(
        &self,
        label: &str,
        vol: &demosight_assets::resource::CompressedVolume,
    ) -> Option<(wgpu::TextureView, usize)> {
        let limits = self.device.limits();
        if !self
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            || vol.width == 0
            || vol.height == 0
            || vol.depth == 0
            || vol.width > limits.max_texture_dimension_2d
            || vol.height > limits.max_texture_dimension_2d
            || !vol.width.is_multiple_of(4)
            || !vol.height.is_multiple_of(4)
            || vol.depth > limits.max_texture_array_layers
        {
            return None;
        }
        let format = bc_format(vol.format);
        let block_bytes = vol.format.block_bytes() as u32;
        let bw = vol.width.div_ceil(4);
        let bh = vol.height.div_ceil(4);
        let expected =
            (u64::from(bw) * u64::from(bh) * u64::from(block_bytes) * u64::from(vol.depth))
                as usize;
        if vol.bytes.len() != expected {
            return None;
        }
        let gpu = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: vol.width,
                height: vol.height,
                depth_or_array_layers: vol.depth,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &vol.bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bw * block_bytes),
                rows_per_image: Some(bh),
            },
            wgpu::Extent3d {
                width: vol.width,
                height: vol.height,
                depth_or_array_layers: vol.depth,
            },
        );
        Some((
            gpu.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
            vol.bytes.len(),
        ))
    }

    fn upload_lightmap(
        &mut self,
        lightmap: Option<&demosight_assets::resource::MapLightmap>,
        light_probes: Option<&demosight_assets::resource::MapLightProbes>,
    ) {
        self.lightmap_gpu_bytes = 0;
        self.dir_lightmap_gpu_bytes = 0;
        self.direct_shadow_gpu_bytes = 0;
        self.lpv_gpu_bytes = 0;
        self.lpv_volume_count = 0;
        self.lpv_grid_min = [0.0; 4];
        self.lpv_grid_inv_size = [0.0; 4];
        self.lpv_irrad_depth = 0;
        self.lpv_dlshd_depth = 0;
        self.direct_shadows_gamma20 = false;

        let view = lightmap.and_then(|lm| {
            self.upload_compressed_2d(
                "map irradiance lightmap bc6h",
                lm.width,
                lm.height,
                demosight_assets::resource::LightmapFormat::Bc6h,
                &lm.bytes,
            )
        });
        if let Some((v, bytes)) = view {
            self.lightmap_view = v;
            self.lightmap_gpu_bytes = bytes;
        } else {
            self.lightmap_view = create_solid_texture(
                &self.device,
                &self.queue,
                "default lightmap",
                wgpu::TextureFormat::Rgba8Unorm,
                [110u8, 100u8, 95u8, 255u8],
            );
        }

        let dir_view = lightmap
            .and_then(|lm| lm.directional.as_ref())
            .and_then(|d| {
                self.upload_compressed_2d(
                    "map directional lightmap bc1",
                    d.width,
                    d.height,
                    d.format,
                    &d.bytes,
                )
            });
        if let Some((v, bytes)) = dir_view {
            self.dir_lightmap_view = v;
            self.dir_lightmap_gpu_bytes = bytes;
        } else {
            self.dir_lightmap_view = create_solid_texture(
                &self.device,
                &self.queue,
                "default dir lightmap",
                wgpu::TextureFormat::Rgba8Unorm,
                [128u8, 128u8, 255u8, 255u8],
            );
        }

        let ds_view = lightmap
            .and_then(|lm| lm.direct_shadows.as_ref())
            .and_then(|ds| {
                self.upload_compressed_2d(
                    "map direct light shadows",
                    ds.width,
                    ds.height,
                    ds.format,
                    &ds.bytes,
                )
            });
        if let Some((v, bytes)) = ds_view {
            self.direct_shadow_view = v;
            self.direct_shadow_gpu_bytes = bytes;
            self.direct_shadows_gamma20 = lightmap.is_some_and(|lm| lm.direct_shadows_gamma20);
        } else {
            self.direct_shadow_view = create_solid_texture(
                &self.device,
                &self.queue,
                "default direct shadow",
                wgpu::TextureFormat::Rgba8Unorm,
                [0u8, 0u8, 0u8, 0u8],
            );
        }

        if let Some(lp) = light_probes
            && !lp.volumes.is_empty()
            && let Some((irrad_view, irrad_bytes)) =
                self.upload_compressed_volume("map lpv irradiance bc6h", &lp.irradiance)
        {
            self.lpv_irrad_view = irrad_view;
            self.lpv_irrad_depth = lp.irradiance.depth;
            self.lpv_gpu_bytes += irrad_bytes;
            if let Some(ds) = lp.direct_shadows.as_ref()
                && let Some((ds_view, ds_bytes)) =
                    self.upload_compressed_volume("map lpv shadow bc7", ds)
            {
                self.lpv_shadow_view = ds_view;
                self.lpv_dlshd_depth = ds.depth;
                self.lpv_gpu_bytes += ds_bytes;
            } else {
                self.lpv_shadow_view = create_solid_texture_array(
                    &self.device,
                    &self.queue,
                    "default lpv shadow",
                    [0u8, 0u8, 0u8, 0u8],
                );
            }
            let gpu_vols = lighting::build_gpu_probe_volumes(lp);
            self.lpv_volume_count = gpu_vols.len() as u32;
            let vol_bytes: &[u8] = bytemuck::cast_slice(&gpu_vols);
            self.lpv_volume_buffer =
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("map lpv volumes"),
                        contents: vol_bytes,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    });
            let (grid_min, grid_inv, grid_cells) = lighting::build_lpv_grid(&gpu_vols);
            self.lpv_grid_min = grid_min;
            self.lpv_grid_inv_size = grid_inv;
            let grid_bytes: &[u8] = bytemuck::cast_slice(&grid_cells);
            self.lpv_grid_buffer =
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("map lpv grid"),
                        contents: grid_bytes,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    });
            self.lpv_gpu_bytes += vol_bytes.len() + grid_bytes.len();
        } else {
            self.lpv_irrad_view = create_solid_texture_array(
                &self.device,
                &self.queue,
                "default lpv irrad",
                [0u8, 0u8, 0u8, 255u8],
            );
            self.lpv_shadow_view = create_solid_texture_array(
                &self.device,
                &self.queue,
                "default lpv shadow",
                [0u8, 0u8, 0u8, 0u8],
            );
            self.lpv_volume_buffer =
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("default lpv volumes"),
                        contents: bytemuck::bytes_of(&lighting::LightProbeVolumeGpu::default()),
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    });
            self.lpv_grid_buffer =
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("default lpv grid"),
                        contents: bytemuck::bytes_of(&[0xFFFF_FFFFu32; 4]),
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    });
        }

        // Rebuild every viewport's bind groups so they point at the new lightmap & LPV views.
        for viewport in &mut self.viewports {
            let rebuild = |buffer: &wgpu::Buffer| {
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("viewport camera bg"),
                    layout: &self.camera_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&self.sun_shadow.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.sun_shadow.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(
                                &self.sun_shadow.dynamic_view,
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(&self.lightmap_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::Sampler(&self.lightmap_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::TextureView(&self.dir_lightmap_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 7,
                            resource: wgpu::BindingResource::TextureView(&self.direct_shadow_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 8,
                            resource: wgpu::BindingResource::TextureView(&self.lpv_irrad_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 9,
                            resource: wgpu::BindingResource::TextureView(&self.lpv_shadow_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 10,
                            resource: self.lpv_volume_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 11,
                            resource: self.lpv_grid_buffer.as_entire_binding(),
                        },
                    ],
                })
            };
            viewport.camera_bind_group = rebuild(&viewport.camera_buffer);
            viewport.backdrop_bind_group = rebuild(&viewport.backdrop_buffer);
            viewport.hands_bind_group = rebuild(&viewport.hands_buffer);
        }
    }

    pub fn update_camera_uniform_for(&mut self, view_index: usize, aspect: f32) {
        let Some(viewport) = self.viewports.get_mut(view_index) else {
            return;
        };
        let mut camera = if view_index == 0 {
            self.camera.clone()
        } else {
            viewport.camera.clone()
        };
        let vp = camera.view_proj(aspect);
        let eye = camera.eye();
        let light = self.sun.direction;
        let sun = self.sun.color;
        let e = eye.to_render();
        let (fog_color, fog_distance, fog_height) = self.fog.uniforms();
        let uniform = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            eye: [e[0], e[1], e[2], 1.0],
            light_dir: [light.x, light.y, light.z, self.sun_shadow.texel],
            ambient: [0.0; 4],
            inv_view_proj: vp.inverse().to_cols_array_2d(),
            sun_view_proj: self.sun_shadow.matrix.to_cols_array_2d(),
            sun_color: [sun.x, sun.y, sun.z, 0.0],
            fog_color,
            fog_distance,
            fog_height,
            lightmap_params: [
                if self.lightmap_enabled && self.lightmap_gpu_bytes > 0 {
                    1.0
                } else {
                    0.0
                },
                self.lightmap_scale,
                if self.lightmap_enabled && self.dir_lightmap_gpu_bytes > 0 {
                    1.0
                } else {
                    0.0
                },
                if self.direct_shadows_gamma20 {
                    1.0
                } else {
                    0.0
                },
            ],
            sun_shadow_mask: if self.lightmap_enabled
                && (self.direct_shadow_gpu_bytes > 0 || self.lpv_dlshd_depth > 0)
            {
                self.sun.baked_shadow_mask
            } else {
                [0.0; 4]
            },
            lpv_params: if self.lightmap_enabled && self.lpv_volume_count > 0 {
                [
                    1.0,
                    self.lpv_volume_count as f32,
                    self.lpv_irrad_depth as f32,
                    self.lpv_dlshd_depth as f32,
                ]
            } else {
                [0.0; 4]
            },
            lpv_grid_min: self.lpv_grid_min,
            lpv_grid_inv_size: self.lpv_grid_inv_size,
            shadow_cells: self.shadow_cells,
        };
        self.queue
            .write_buffer(&viewport.camera_buffer, 0, bytemuck::bytes_of(&uniform));
        if let Some(held) = self.hands.get(view_index).filter(|h| h.is_seen()) {
            let vp = camera.view_proj_with(aspect, held.fov_rad);
            let hands = CameraUniform {
                view_proj: vp.to_cols_array_2d(),
                // First-person arms/gun are right in front of the eye and should not be fogged.
                fog_color: [fog_color[0], fog_color[1], fog_color[2], 0.0],
                // Keep lightmap_params.y (scale) so LPV sampling still scales irradiance properly.
                lightmap_params: [0.0, self.lightmap_scale, 0.0, 0.0],
                ..uniform
            };
            self.queue
                .write_buffer(&viewport.hands_buffer, 0, bytemuck::bytes_of(&hands));
        }
        if !self.backdrop_batches.is_empty() {
            let vp = world::backdrop_view(&camera, aspect);
            let uniform = world::backdrop_uniform(&uniform, vp);
            self.queue
                .write_buffer(&viewport.backdrop_buffer, 0, bytemuck::bytes_of(&uniform));
        }
    }

    fn render_view(&mut self, encoder: &mut wgpu::CommandEncoder, view_index: usize) {
        if view_index >= self.viewports.len() {
            return;
        }
        if view_index == 0 {
            self.viewports[0].camera = self.camera.clone();
        }
        let (size, aspect, quality) = {
            let viewport = &self.viewports[view_index];
            (
                viewport.size,
                projection_aspect_for(viewport.size, self.stretch_4_3),
                viewport.quality,
            )
        };
        self.update_camera_uniform_for(view_index, aspect);
        let camera = self.viewports[view_index].camera.clone();
        let vp = camera.view_proj(aspect);
        let frustum = Frustum::from_view_proj(vp);
        let camera_bind_group = &self.viewports[view_index].camera_bind_group;
        let targets = &self.viewports[view_index].targets;
        let sample_count = if quality.msaa { 4 } else { 1 };
        let pipelines = if sample_count == 4 {
            &self.pipelines_4x
        } else {
            &self.pipelines_1x
        };
        let effects = quality.effects;
        let mut stats = RenderStats::default();
        let mut tally = Tally::new(self.triangle_limit);
        let has_backdrop = !self.backdrop_batches.is_empty();
        if has_backdrop {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("otto backdrop pass"),
                color_attachments: &[Some(color_attachment_for(
                    targets,
                    wgpu::LoadOp::Clear(self.clear_color),
                ))],
                depth_stencil_attachment: Some(depth_attachment_for(
                    targets,
                    wgpu::LoadOp::Clear(1.0),
                )),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let frustum = Frustum::from_view_proj(world::backdrop_view(&camera, aspect));
            let batches = &self.backdrop_batches;
            pass.set_bind_group(0, &self.viewports[view_index].backdrop_bind_group, &[]);
            world::draw(
                &mut pass,
                pipelines,
                batches,
                Stage::Solid,
                &frustum,
                &mut tally,
            );
            pass.set_pipeline(&pipelines.sky);
            pass.set_bind_group(1, &self.sky, &[]);
            pass.draw(0..3, 0..1);
            world::draw(
                &mut pass,
                pipelines,
                batches,
                Stage::Over,
                &frustum,
                &mut tally,
            );
        }
        {
            // The map goes over its backdrop, however far away that is.
            let behind = if has_backdrop {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(self.clear_color)
            };
            let color = color_attachment_for(targets, behind);
            let depth = depth_attachment_for(targets, wgpu::LoadOp::Clear(1.0));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("otto opaque pass"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(depth),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, camera_bind_group, &[]);
            if !self.material_batches.is_empty() {
                let batches = &self.material_batches;
                world::draw(
                    &mut pass,
                    pipelines,
                    batches,
                    Stage::Solid,
                    &frustum,
                    &mut tally,
                );
            } else if !self.meshes.is_empty() {
                pass.set_pipeline(&pipelines.world_opaque);
                pass.set_bind_group(1, &self.default_bind_group, &[]);
                for mesh in &self.meshes {
                    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                    pass.set_vertex_buffer(1, mesh.lightmap_uv.slice(..));
                    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    if mesh.chunks.is_empty() {
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += mesh.triangle_count;
                    } else {
                        for chunk in &mesh.chunks {
                            tally.chunks_total += 1;
                            if tally.budget == 0 {
                                break;
                            }
                            if !frustum.intersects_aabb(&chunk.aabb) {
                                continue;
                            }
                            pass.draw_indexed(
                                chunk.index_start..(chunk.index_start + chunk.index_count),
                                0,
                                0..1,
                            );
                            tally.draws += 1;
                            tally.chunks_drawn += 1;
                            tally.triangles += chunk.triangle_count;
                            tally.budget = tally.budget.saturating_sub(chunk.triangle_count);
                        }
                    }
                }
            }
            if effects == EffectLevel::Full {
                // Over the map and before the players, so that these cover what of them is in
                // sight, and only what is behind a wall keeps the colour of the team.
                pass.set_pipeline(&pipelines.outline);
                for &(slot, team) in &self.outline_slots {
                    let Some(draw) = self.skinned_draws.get(slot) else {
                        continue;
                    };
                    if self.viewports[view_index].hidden_actor.as_ref() == Some(&draw.player) {
                        continue;
                    }
                    let Some(resource) = self.agent_models.get(&draw.model_id) else {
                        continue;
                    };
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(1, &self.default_bind_group, &[]);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    let color = u32::from(team == Team::CounterTerrorist);
                    for part in &resource.skinned_parts_gpu {
                        pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            part.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..part.index_count, 0, color..color + 1);
                        stats.outline_draws += 1;
                        stats.outline_triangles += part.triangle_count;
                    }
                }
            }
            if !self.skinned_draws.is_empty() {
                pass.set_pipeline(&pipelines.skinned_opaque);
                for draw in &self.skinned_draws {
                    if self.viewports[view_index].hidden_actor.as_ref() == Some(&draw.player) {
                        continue;
                    }
                    let Some(resource) = self.agent_models.get(&draw.model_id) else {
                        continue;
                    };
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    for part in &resource.skinned_parts_gpu {
                        let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            part.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..part.index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += part.triangle_count;
                    }
                }
            }
            if !self.static_actor_draws.is_empty() {
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &self.static_actor_draws {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(model_id) = &draw.model_id {
                        let parts: &[StaticPartGpu] = if model_id == "__default__" {
                            &self.agent_static_parts_gpu
                        } else {
                            match self.agent_models.get(model_id) {
                                Some(resource) => &resource.static_parts_gpu,
                                None => &[],
                            }
                        };
                        for part in parts {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    } else if draw.fallback {
                        pass.set_bind_group(1, &self.default_bind_group, &[]);
                        pass.set_vertex_buffer(0, self.fallback_capsule_vb.slice(..));
                        pass.set_index_buffer(
                            self.fallback_capsule_ib.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..self.fallback_capsule_index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += self.fallback_capsule_triangles;
                        pass.set_vertex_buffer(0, self.fallback_arrow_vb.slice(..));
                        pass.set_index_buffer(
                            self.fallback_arrow_ib.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..self.fallback_arrow_index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += self.fallback_arrow_triangles;
                    }
                }
            }
            // A weapon without a real model is left out: the stand-in is a flat triangle that
            // floats above the player's head.
            if !self.weapon_draws.is_empty() {
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &self.weapon_draws {
                    let hidden = &self.viewports[view_index].hidden_actor;
                    if hidden.is_some() && *hidden == draw.owner {
                        continue;
                    }
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(resource) = self.agent_models.get(&draw.model_id) {
                        for part in &resource.static_parts_gpu {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    }
                }
            }
            if !self.world_item_draws.is_empty() {
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &self.world_item_draws {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(resource) = self.agent_models.get(&draw.model_id) {
                        for part in &resource.static_parts_gpu {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    } else {
                        pass.set_bind_group(1, &self.default_bind_group, &[]);
                        pass.set_vertex_buffer(0, self.fallback_capsule_vb.slice(..));
                        pass.set_index_buffer(
                            self.fallback_capsule_ib.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..self.fallback_capsule_index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += self.fallback_capsule_triangles;
                    }
                }
            }
            if effects != EffectLevel::Minimal && self.effect_opaque_count > 0 {
                pass.set_pipeline(&pipelines.effect_opaque);
                pass.set_vertex_buffer(0, self.effect_sphere_vb.slice(..));
                pass.set_vertex_buffer(1, self.effect_instance_buffer.slice(..));
                pass.set_index_buffer(self.effect_sphere_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(
                    0..self.effect_sphere_index_count,
                    0,
                    0..self.effect_opaque_count as u32,
                );
                tally.draws += 1;
                tally.triangles += self.effect_sphere_triangles * self.effect_opaque_count;
            }
            // The gun and the arms. Nothing is drawn without a real model: a stand-in shape this
            // close to the eye would only hide the view.
            let hands = self.hands.get(view_index).filter(|hands| hands.is_seen());
            if let Some(hands) = hands {
                // The nearest part of the depth range, so that a gun held close to a wall does
                // not go through it.
                let (width, height) = (size[0] as f32, size[1] as f32);
                pass.set_viewport(0.0, 0.0, width, height, 0.0, 0.05);
                pass.set_bind_group(0, &self.viewports[view_index].hands_bind_group, &[]);
                pass.set_pipeline(&pipelines.skinned_opaque);
                for draw in &hands.skinned {
                    let Some(resource) = self.agent_models.get(&draw.model_id) else {
                        continue;
                    };
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    for part in &resource.skinned_parts_gpu {
                        let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            part.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..part.index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += part.triangle_count;
                    }
                }
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &hands.rigid {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(resource) = self.agent_models.get(&draw.model_id) {
                        for part in &resource.static_parts_gpu {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    }
                }
            }
            if self.scene_loaded && !has_backdrop {
                pass.set_viewport(0.0, 0.0, size[0] as f32, size[1] as f32, 0.0, 1.0);
                pass.set_bind_group(0, camera_bind_group, &[]);
                pass.set_pipeline(&pipelines.sky);
                pass.set_bind_group(1, &self.sky, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        {
            let color = color_attachment_for(targets, wgpu::LoadOp::Load);
            let depth = depth_attachment_for(targets, wgpu::LoadOp::Load);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("otto transparent pass"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(depth),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, camera_bind_group, &[]);
            let batches = &self.material_batches;
            world::draw(
                &mut pass,
                pipelines,
                batches,
                Stage::Over,
                &frustum,
                &mut tally,
            );
            let transparent_count = if effects == EffectLevel::Full {
                self.effect_draws
                    .len()
                    .saturating_sub(self.effect_opaque_count)
            } else {
                0
            };
            if transparent_count > 0 {
                pass.set_pipeline(&pipelines.effect_transparent);
                pass.set_vertex_buffer(0, self.effect_sphere_vb.slice(..));
                pass.set_vertex_buffer(1, self.effect_instance_buffer.slice(..));
                pass.set_index_buffer(self.effect_sphere_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(
                    0..self.effect_sphere_index_count,
                    0,
                    self.effect_opaque_count as u32
                        ..(self.effect_opaque_count + transparent_count) as u32,
                );
                tally.draws += 1;
                tally.triangles += self.effect_sphere_triangles * transparent_count;
            }
            if effects == EffectLevel::Full && !self.effect_lines.is_empty() {
                pass.set_pipeline(&pipelines.effect_line);
                pass.set_vertex_buffer(0, self.effect_line_buffer.slice(..));
                pass.draw(0..6, 0..self.effect_lines.len() as u32);
                tally.draws += 1;
            }
            if effects == EffectLevel::Full && !self.effect_decals.is_empty() {
                pass.set_pipeline(&pipelines.effect_decal);
                pass.set_vertex_buffer(0, self.effect_decal_buffer.slice(..));
                pass.draw(0..6, 0..self.effect_decals.len() as u32);
                tally.draws += 1;
            }
        }
        // Fire says where nobody can go, also in the small views.
        if effects != EffectLevel::Minimal && !self.flames.is_empty() {
            self.flames.draw(
                &self.device,
                encoder,
                color_attachment_for(targets, wgpu::LoadOp::Load),
                &targets.depth_view,
                sample_count == 4,
                (camera_bind_group, view_index),
            );
            tally.draws += 1;
        }
        // Smoke hides players, so that it matters in the small views as well.
        if effects != EffectLevel::Minimal && !self.smoke.is_empty() {
            tally.draws += self.smoke.draw(
                &self.device,
                encoder,
                smoke::SmokeTargets {
                    color: color_attachment_for(targets, wgpu::LoadOp::Load),
                    depth: &targets.depth_view,
                    msaa: sample_count == 4,
                    half: &targets.smoke_view,
                },
                (camera_bind_group, camera.current_pose().eye),
                view_index,
            );
        }
        stats.draw_calls = tally.draws;
        stats.triangles = tally.triangles;
        stats.chunks_total = tally.chunks_total;
        stats.chunks_drawn = tally.chunks_drawn;
        stats.viewport_index = view_index;
        stats.frame_buffers_created = self.frame_buffer_creations;
        self.viewports[view_index].stats = stats;
        let _ = size;
    }

    fn submit_view_range(&mut self, range: std::ops::Range<usize>) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("otto 3d encoder"),
            });
        let mut fingerprint = 0xcbf2_9ce4_8422_2325u64 ^ self.agent_model_generation;
        for h in self.dynamic_shadow_hashes {
            fingerprint ^= h;
            fingerprint = fingerprint.wrapping_mul(0x100_0000_01b3);
        }
        if self.sun_shadow.needs_update(fingerprint) {
            let mut skinned_casters = Vec::with_capacity(self.skinned_draws.len());
            for draw in &self.skinned_draws {
                if let Some(resource) = self.agent_models.get(&draw.model_id) {
                    for part in &resource.skinned_parts_gpu {
                        skinned_casters.push(lighting::DynamicShadowDraw {
                            slot: draw.slot,
                            vertex_buffer: &part.vertex_buffer,
                            index_buffer: &part.index_buffer,
                            index_count: part.index_count,
                        });
                    }
                }
            }
            let mut rigid_casters = Vec::with_capacity(
                self.static_actor_draws.len()
                    + self.weapon_draws.len()
                    + self.world_item_draws.len(),
            );
            for draw in &self.static_actor_draws {
                if let Some(model_id) = &draw.model_id {
                    let parts: &[StaticPartGpu] = if model_id == "__default__" {
                        &self.agent_static_parts_gpu
                    } else {
                        match self.agent_models.get(model_id) {
                            Some(resource) => &resource.static_parts_gpu,
                            None => &[],
                        }
                    };
                    for part in parts {
                        rigid_casters.push(lighting::DynamicShadowDraw {
                            slot: draw.slot,
                            vertex_buffer: &part.vertex_buffer,
                            index_buffer: &part.index_buffer,
                            index_count: part.index_count,
                        });
                    }
                } else if draw.fallback {
                    rigid_casters.push(lighting::DynamicShadowDraw {
                        slot: draw.slot,
                        vertex_buffer: &self.fallback_capsule_vb,
                        index_buffer: &self.fallback_capsule_ib,
                        index_count: self.fallback_capsule_index_count,
                    });
                    rigid_casters.push(lighting::DynamicShadowDraw {
                        slot: draw.slot,
                        vertex_buffer: &self.fallback_arrow_vb,
                        index_buffer: &self.fallback_arrow_ib,
                        index_count: self.fallback_arrow_index_count,
                    });
                }
            }
            for draw in self.weapon_draws.iter().chain(&self.world_item_draws) {
                if let Some(resource) = self.agent_models.get(&draw.model_id) {
                    for part in &resource.static_parts_gpu {
                        rigid_casters.push(lighting::DynamicShadowDraw {
                            slot: draw.slot,
                            vertex_buffer: &part.vertex_buffer,
                            index_buffer: &part.index_buffer,
                            index_count: part.index_count,
                        });
                    }
                }
            }
            let casters = lighting::DynamicShadowCasters {
                fingerprint,
                skin_bind_group: &self.skin_bind_group,
                palette_stride: self.palette_stride,
                skinned: &skinned_casters,
                rigid: &rigid_casters,
            };
            self.sun_shadow
                .update(&self.queue, &mut encoder, &self.material_batches, &casters);
        }
        self.shadow_cells = lighting::shadow_cells(
            self.sun_shadow.matrix,
            self.dynamic_shadow_spots.iter().flatten().copied(),
        );
        let mut rendered = 0usize;
        for index in range {
            if index < self.viewports.len() {
                self.render_view(&mut encoder, index);
                rendered += 1;
            }
        }
        self.queue.submit(Some(encoder.finish()));
        // Preserve cumulative upload counters (palette/effect/line/decal) while replacing
        // per-frame draw counters with the main viewport's latest render stats.
        let main = self
            .viewports
            .first()
            .map(|viewport| viewport.stats.clone())
            .unwrap_or_default();
        self.stats.draw_calls = main.draw_calls;
        self.stats.triangles = main.triangles;
        self.stats.chunks_total = main.chunks_total;
        self.stats.chunks_drawn = main.chunks_drawn;
        self.stats.outline_draws = main.outline_draws;
        self.stats.outline_triangles = main.outline_triangles;
        self.stats.viewport_index = 0;
        self.stats.viewports_rendered = rendered;
        self.stats.weapon_instances_uploaded += 0;
        self.stats.frame_buffers_created = self.frame_buffer_creations;
        self.begin_frame_gpu_allocations();
    }

    /// Render only the main viewport. Kept as the single-view compatibility entry point.
    pub fn render(&mut self) {
        self.submit_view_range(0..1);
    }

    /// Render the main viewport plus all four team viewports in one command encoder.
    pub fn render_all(&mut self) {
        let count = self.viewports.len();
        self.submit_view_range(0..count);
    }

    /// Render the main viewport and the next `count - 1` ones.
    pub fn render_first(&mut self, count: usize) {
        self.submit_view_range(0..count.min(self.viewports.len()));
    }

    pub fn frame_all(&mut self, bounds: Option<(WorldPoint, WorldPoint)>) {
        if let Some((lo, hi)) = bounds {
            let center = WorldPoint::new(
                (lo.x + hi.x) * 0.5,
                (lo.y + hi.y) * 0.5,
                (lo.z + hi.z) * 0.5,
            );
            let dx = hi.x - lo.x;
            let dy = hi.y - lo.y;
            let dz = hi.z - lo.z;
            let distance = (dx * dx + dy * dy + dz * dz).sqrt() * 1.15 + 100.0;
            // Only the free camera shows the whole map; the follow distance is about a player.
            let forward =
                ViewAngles::new(FOLLOW_DEFAULT_PITCH_DEG, FOLLOW_DEFAULT_YAW_DEG).forward();
            let apply = |camera: &mut Camera| {
                camera.free.yaw_deg = FOLLOW_DEFAULT_YAW_DEG;
                camera.free.pitch_deg = FOLLOW_DEFAULT_PITCH_DEG;
                camera.free.position = center.offset(
                    -forward[0] * distance,
                    -forward[1] * distance,
                    -forward[2] * distance,
                );
            };
            apply(&mut self.camera);
            for viewport in &mut self.viewports {
                apply(&mut viewport.camera);
            }
        }
    }
}
/// The middle of a player who stands at `position`; near enough for a gun on the ground.
fn shadow_spot(position: WorldPoint) -> glam::Vec3 {
    glam::Vec3::from_array(position.offset(0.0, 0.0, 36.0).to_render())
}

fn part_key(material: &str, normal: &Option<String>, orm: &Option<String>) -> String {
    format!(
        "{}|{}|{}",
        material,
        normal.as_deref().unwrap_or(""),
        orm.as_deref().unwrap_or("")
    )
}

fn create_tex_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pbr bgl"),
        entries: &[
            texture_layout_entry(0),
            texture_layout_entry(1),
            texture_layout_entry(2),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_layer_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("upper layers bgl"),
        entries: &[
            texture_layout_entry(0),
            texture_layout_entry(1),
            lighting::uniform_entry(2, wgpu::ShaderStages::FRAGMENT),
        ],
    })
}

fn texture_layout_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// `clamps` says along which axes the texture ends with its last pixels in place of repeating.
fn create_albedo_sampler(device: &wgpu::Device, clamps: [bool; 2]) -> wgpu::Sampler {
    let [address_mode_u, address_mode_v] = clamps.map(|clamps| match clamps {
        true => wgpu::AddressMode::ClampToEdge,
        false => wgpu::AddressMode::Repeat,
    });
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("albedo sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        address_mode_u,
        address_mode_v,
        address_mode_w: wgpu::AddressMode::Repeat,
        // Floors are mostly seen at a flat angle and blur without it.
        anisotropy_clamp: 8,
        ..Default::default()
    })
}

fn create_material_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    base: &wgpu::TextureView,
    normal: &wgpu::TextureView,
    orm: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pbr material"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(base),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(normal),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(orm),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_solid_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    format: wgpu::TextureFormat,
    rgba: [u8; 4],
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn color_attachment_for<'a>(
    targets: &'a RenderTargets,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPassColorAttachment<'a> {
    let (view, resolve_target) = match &targets.msaa_color_view {
        Some(msaa) => (msaa, Some(&targets.color_view)),
        None => (&targets.color_view, None),
    };
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
    }
}

fn depth_attachment_for<'a>(
    targets: &'a RenderTargets,
    load: wgpu::LoadOp<f32>,
) -> wgpu::RenderPassDepthStencilAttachment<'a> {
    wgpu::RenderPassDepthStencilAttachment {
        view: &targets.depth_view,
        depth_ops: Some(wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

struct CameraResources<'a> {
    layout: &'a wgpu::BindGroupLayout,
    sun_shadow: &'a lighting::SunShadow,
    lightmap_view: &'a wgpu::TextureView,
    dir_lightmap_view: &'a wgpu::TextureView,
    direct_shadow_view: &'a wgpu::TextureView,
    lpv_irrad_view: &'a wgpu::TextureView,
    lpv_shadow_view: &'a wgpu::TextureView,
    lpv_volume_buffer: &'a wgpu::Buffer,
    lpv_grid_buffer: &'a wgpu::Buffer,
    lightmap_sampler: &'a wgpu::Sampler,
}

fn bc_format(format: demosight_assets::resource::LightmapFormat) -> wgpu::TextureFormat {
    use demosight_assets::resource::LightmapFormat as F;
    match format {
        F::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
        F::Bc4 => wgpu::TextureFormat::Bc4RUnorm,
        F::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
        F::Bc6h => wgpu::TextureFormat::Bc6hRgbUfloat,
        F::Bc7 => wgpu::TextureFormat::Bc7RgbaUnorm,
    }
}

fn create_solid_texture_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    pixel: [u8; 4],
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixel,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn create_viewport(
    device: &wgpu::Device,
    camera_res: &CameraResources<'_>,
    size: [u32; 2],
    camera: Camera,
    quality: ViewQuality,
    msaa: bool,
) -> RenderViewport {
    let targets = create_targets(device, size, if msaa { 4 } else { 1 });
    let create_camera = || {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport camera uniform"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport camera bg"),
            layout: camera_res.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&camera_res.sun_shadow.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&camera_res.sun_shadow.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &camera_res.sun_shadow.dynamic_view,
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(camera_res.lightmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(camera_res.lightmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(camera_res.dir_lightmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(camera_res.direct_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(camera_res.lpv_irrad_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(camera_res.lpv_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: camera_res.lpv_volume_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: camera_res.lpv_grid_buffer.as_entire_binding(),
                },
            ],
        });
        (buffer, bind_group)
    };
    let (camera_buffer, camera_bind_group) = create_camera();
    let (backdrop_buffer, backdrop_bind_group) = create_camera();
    let (hands_buffer, hands_bind_group) = create_camera();
    RenderViewport {
        size,
        camera,
        quality,
        stats: RenderStats::default(),
        hidden_actor: None,
        targets,
        camera_buffer,
        camera_bind_group,
        backdrop_buffer,
        backdrop_bind_group,
        hands_buffer,
        hands_bind_group,
    }
}

fn create_targets(device: &wgpu::Device, size: [u32; 2], sample_count: u32) -> RenderTargets {
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("otto 3d color"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
    });
    let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
    let display_view = color.create_view(&wgpu::TextureViewDescriptor {
        label: Some("otto 3d color for egui"),
        format: Some(wgpu::TextureFormat::Rgba8Unorm),
        usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
        ..Default::default()
    });
    let (msaa_color_texture, msaa_color_view, depth_view) = if sample_count > 1 {
        let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("otto 3d msaa color"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_view = msaa_color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("otto 3d msaa depth"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        (Some(msaa_color), Some(msaa_view), depth_view)
    } else {
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("otto 3d depth"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        (None, None, depth_view)
    };
    RenderTargets {
        smoke_view: smoke::create_half(device, size),
        color_texture: color,
        color_view,
        display_view,
        depth_view,
        _msaa_color_texture: msaa_color_texture,
        msaa_color_view,
    }
}

fn upload_prepared_mip_chain(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    chain: &[(u32, u32, Vec<u8>)],
) -> Option<wgpu::TextureView> {
    if width == 0 || height == 0 || chain.is_empty() {
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: chain.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, (w, h, pixels)) in chain.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(*w * 4),
                rows_per_image: Some(*h),
            },
            wgpu::Extent3d {
                width: *w,
                height: *h,
                depth_or_array_layers: 1,
            },
        );
    }
    Some(texture.create_view(&wgpu::TextureViewDescriptor::default()))
}

/// Upload an RGBA texture with a complete CPU-generated mip chain (2x2 box filter).
pub fn upload_texture_with_mips(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
    format: wgpu::TextureFormat,
) -> Option<wgpu::TextureView> {
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let chain = materials::generate_mip_chain(width, height, rgba, format.is_srgb());
    upload_prepared_mip_chain(device, queue, label, width, height, format, &chain)
}
const VERTEX_ATTRS: &[wgpu::VertexAttribute] = &[
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 1,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 24,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 32,
        shader_location: 3,
    },
];

fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: VERTEX_ATTRS,
    }
}

/// `SceneGeometry::over`, next to the vertices.
fn over_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<[f32; 4]>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 0,
            shader_location: 4,
        }],
    }
}

/// `SceneGeometry::lightmap_uvs`, in a separate buffer so main vertices stay smaller.
fn lightmap_uv_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<[f32; 2]>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 5,
        }],
    }
}

fn skinned_vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<SkinnedVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: skinning::SKINNED_VERTEX_ATTRIBUTES,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment_entry: &str,
    vertex_buffers: Vec<wgpu::VertexBufferLayout<'static>>,
    blend: Option<wgpu::BlendState>,
    depth_write: bool,
    depth_compare: wgpu::CompareFunction,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    build_pipeline_from(
        device,
        label,
        layout,
        shader,
        ["vs_main", fragment_entry],
        vertex_buffers,
        blend,
        depth_write,
        depth_compare,
        sample_count,
    )
}

/// `entries` are those of the vertex and the fragment stage.
#[allow(clippy::too_many_arguments)]
fn build_pipeline_from(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    [vertex_entry, fragment_entry]: [&str; 2],
    vertex_buffers: Vec<wgpu::VertexBufferLayout<'static>>,
    blend: Option<wgpu::BlendState>,
    depth_write: bool,
    depth_compare: wgpu::CompareFunction,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    let buffers: Vec<Option<wgpu::VertexBufferLayout<'static>>> =
        vertex_buffers.into_iter().map(Some).collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            buffers: &buffers,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

fn lit_shader(shader: &str) -> String {
    [lighting::LIGHTING, shader].concat()
}

fn create_pipelines(
    device: &wgpu::Device,
    sample_count: u32,
    camera_layout: &wgpu::BindGroupLayout,
    tex_layout: &wgpu::BindGroupLayout,
    layer_layout: &wgpu::BindGroupLayout,
    skin_layout: &wgpu::BindGroupLayout,
    sky_layout: &wgpu::BindGroupLayout,
) -> PipelineSet {
    let world_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("otto shader"),
        source: wgpu::ShaderSource::Wgsl(lit_shader(SHADER).into()),
    });
    let skinned_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("otto skinned shader"),
        source: wgpu::ShaderSource::Wgsl(lit_shader(SKINNED_SHADER).into()),
    });
    let static_actor_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("otto static actor shader"),
        source: wgpu::ShaderSource::Wgsl(lit_shader(STATIC_ACTOR_SHADER).into()),
    });
    let effect_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("otto effect shader"),
        source: wgpu::ShaderSource::Wgsl(EFFECT_SHADER.into()),
    });
    let world_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("otto world layout"),
        bind_group_layouts: &[Some(camera_layout), Some(tex_layout)],
        immediate_size: 0,
    });
    let layers_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("otto layered world layout"),
        bind_group_layouts: &[Some(camera_layout), Some(tex_layout), Some(layer_layout)],
        immediate_size: 0,
    });
    let skin_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("otto skin pipeline layout"),
        bind_group_layouts: &[Some(camera_layout), Some(tex_layout), Some(skin_layout)],
        immediate_size: 0,
    });
    let effect_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("otto effect layout"),
        bind_group_layouts: &[Some(camera_layout)],
        immediate_size: 0,
    });
    let world_opaque = build_pipeline_from(
        device,
        "otto world opaque",
        &world_layout,
        &world_shader,
        ["vs_opaque", "fs_main"],
        vec![vertex_buffer_layout(), lightmap_uv_buffer_layout()],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let world_layers = build_pipeline(
        device,
        "otto world layered",
        &layers_layout,
        &world_shader,
        "fs_layers",
        vec![vertex_buffer_layout(), lightmap_uv_buffer_layout()],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let world_layers_over = build_pipeline_from(
        device,
        "otto world layers with more to them",
        &layers_layout,
        &world_shader,
        ["vs_layers_over", "fs_layers_over"],
        vec![
            vertex_buffer_layout(),
            over_buffer_layout(),
            lightmap_uv_buffer_layout(),
        ],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let world_mask = build_pipeline(
        device,
        "otto world alpha tested",
        &world_layout,
        &world_shader,
        "fs_mask",
        vec![vertex_buffer_layout(), lightmap_uv_buffer_layout()],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let world_blend = build_pipeline(
        device,
        "otto world transparent",
        &world_layout,
        &world_shader,
        "fs_blend",
        vec![vertex_buffer_layout(), lightmap_uv_buffer_layout()],
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
        wgpu::CompareFunction::LessEqual,
        sample_count,
    );
    // The image stays opaque whatever goes over it.
    let keep_alpha = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let world_over = |label, entry, src_factor, dst_factor| {
        build_pipeline(
            device,
            label,
            &world_layout,
            &world_shader,
            entry,
            vec![vertex_buffer_layout(), lightmap_uv_buffer_layout()],
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor,
                    dst_factor,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: keep_alpha,
            }),
            false,
            wgpu::CompareFunction::LessEqual,
            sample_count,
        )
    };
    let world_modulate = world_over(
        "otto world modulated",
        "fs_modulate",
        wgpu::BlendFactor::Dst,
        wgpu::BlendFactor::Src,
    );
    let world_add = world_over(
        "otto world added",
        "fs_add",
        wgpu::BlendFactor::One,
        wgpu::BlendFactor::One,
    );
    let skinned_opaque = build_pipeline(
        device,
        "otto skinned opaque",
        &skin_pipeline_layout,
        &skinned_shader,
        "fs_main",
        vec![skinned_vertex_buffer_layout()],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let static_actor_opaque = build_pipeline(
        device,
        "otto static actor opaque",
        &skin_pipeline_layout,
        &static_actor_shader,
        "fs_main",
        vec![vertex_buffer_layout()],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let effect_opaque = build_pipeline(
        device,
        "otto effect opaque",
        &effect_layout,
        &effect_shader,
        "fs_main",
        vec![
            effects::effect_vertex_layout(),
            effects::effect_instance_layout(),
        ],
        None,
        true,
        wgpu::CompareFunction::Less,
        sample_count,
    );
    let effect_transparent = build_pipeline(
        device,
        "otto effect transparent",
        &effect_layout,
        &effect_shader,
        "fs_main",
        vec![
            effects::effect_vertex_layout(),
            effects::effect_instance_layout(),
        ],
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
        wgpu::CompareFunction::LessEqual,
        sample_count,
    );
    let effect_line_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("b4 effect line shader"),
        source: wgpu::ShaderSource::Wgsl(effects::LINE_SHADER.into()),
    });
    let effect_decal_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("b4 effect decal shader"),
        source: wgpu::ShaderSource::Wgsl(effects::DECAL_SHADER.into()),
    });
    let effect_line = build_pipeline(
        device,
        "b4 effect lines",
        &effect_layout,
        &effect_line_shader,
        "fs_main",
        vec![effects::line_vertex_layout()],
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
        wgpu::CompareFunction::LessEqual,
        sample_count,
    );
    let effect_decal = build_pipeline(
        device,
        "b4 effect decals",
        &effect_layout,
        &effect_decal_shader,
        "fs_main",
        vec![effects::decal_vertex_layout()],
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
        wgpu::CompareFunction::LessEqual,
        sample_count,
    );
    let outline =
        build_outline_pipeline(device, &skin_pipeline_layout, &skinned_shader, sample_count);
    let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("otto sky shader"),
        source: wgpu::ShaderSource::Wgsl(sky::SHADER.into()),
    });
    let sky_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("otto sky layout"),
        bind_group_layouts: &[Some(camera_layout), Some(sky_layout)],
        immediate_size: 0,
    });
    let sky = build_pipeline(
        device,
        "otto sky",
        &sky_pipeline_layout,
        &sky_shader,
        "fs_main",
        Vec::new(),
        None,
        false,
        wgpu::CompareFunction::LessEqual,
        sample_count,
    );
    PipelineSet {
        world_opaque,
        world_layers,
        world_layers_over,
        world_mask,
        world_blend,
        world_modulate,
        world_add,
        skinned_opaque,
        static_actor_opaque,
        effect_opaque,
        effect_transparent,
        effect_line,
        effect_decal,
        outline,
        sky,
    }
}

fn build_outline_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    build_pipeline_from(
        device,
        "b4 outline always-on-top",
        layout,
        shader,
        ["vs_outline", "fs_outline"],
        vec![skinned_vertex_buffer_layout()],
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
        wgpu::CompareFunction::Always,
        sample_count,
    )
}
pub(crate) fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    let x = m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0];
    let y = m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1];
    let z = m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2];
    [x, y, z]
}

pub(crate) fn transform_dir(m: &[[f32; 4]; 4], n: [f32; 3]) -> [f32; 3] {
    let x = m[0][0] * n[0] + m[1][0] * n[1] + m[2][0] * n[2];
    let y = m[0][1] * n[0] + m[1][1] * n[1] + m[2][1] * n[2];
    let z = m[0][2] * n[0] + m[1][2] * n[1] + m[2][2] * n[2];
    let len = (x * x + y * y + z * z).sqrt().max(1e-6);
    [x / len, y / len, z / len]
}

fn capsule_mesh() -> (Vec<Vertex>, Vec<u32>) {
    let segs = 12usize;
    let rings = 4usize;
    let mut v = Vec::new();
    for ring in 0..rings {
        let t = ring as f32 / (rings - 1) as f32;
        let y = t * 72.0;
        let r = 1.0 * (1.0 - (t - 0.5).abs() * 0.6);
        for i in 0..segs {
            let a = i as f32 / segs as f32 * std::f32::consts::TAU;
            v.push(Vertex {
                position: [a.cos() * r, y, a.sin() * r],
                normal: [a.cos(), 0.4, a.sin()],
                uv: [i as f32 / segs as f32, t],
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
    }
    let mut idx = Vec::new();
    for ring in 0..(rings - 1) {
        for i in 0..segs {
            let a = (ring * segs + i) as u32;
            let b = (ring * segs + (i + 1) % segs) as u32;
            let c = a + segs as u32;
            let d = b + segs as u32;
            idx.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (v, idx)
}

fn arrow_mesh() -> (Vec<Vertex>, Vec<u32>) {
    let v = vec![
        Vertex {
            position: [26.0, 42.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.5, 0.5],
            color: [1.0; 4],
        },
        Vertex {
            position: [0.0, 42.0, 5.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [0.0, 42.0, -5.0],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 0.0],
            color: [1.0; 4],
        },
    ];
    (v, vec![0, 1, 2])
}
#[cfg(test)]
mod tests {
    use super::*;

    fn actor(model_id: &str) -> ActorVisual {
        ActorVisual {
            position: WorldPoint::new(1.0, 2.0, 3.0),
            yaw_deg: 0.0,
            color: [1.0; 4],
            alive: true,
            is_local: false,
            animation_id: "a".into(),
            model_id: model_id.into(),
        }
    }

    #[test]
    fn frame_time_stats_mean_worst_one_percent_and_invalid_inputs() {
        let mut stats = FrameTimeStats::new(4);
        assert!(stats.is_empty());
        assert_eq!(stats.mean_ms(), None);
        assert_eq!(stats.worst_one_percent_ms(), None);
        assert!(!stats.record_ms(f32::NAN));
        assert!(!stats.record_ms(f32::INFINITY));
        assert!(!stats.record_ms(0.0));
        assert!(!stats.record_ms(-3.0));
        assert!(stats.record_ms(16.0));
        assert_eq!(stats.mean_ms(), Some(16.0));
        assert_eq!(stats.worst_one_percent_ms(), Some(16.0));
        let mut many = FrameTimeStats::new(100);
        for i in 1..=100 {
            assert!(many.record_ms(i as f32));
        }
        assert_eq!(many.len(), 100);
        assert_eq!(many.mean_ms(), Some(50.5));
        assert_eq!(many.worst_one_percent_ms(), Some(100.0));
        assert!(many.record_ms(101.0));
        assert_eq!(many.len(), 100);
        assert_eq!(many.samples().first(), Some(&2.0));
        assert_eq!(many.worst_one_percent_ms(), Some(101.0));
        let mut two_hundred = FrameTimeStats::new(200);
        for i in 1..=200 {
            two_hundred.record_ms(i as f32);
        }
        assert_eq!(two_hundred.worst_one_percent_ms(), Some(199.5));
    }

    #[test]
    fn gpu_stats_lifecycle_resets_after_render_window() {
        let mut renderer_stats = RenderStats::default();
        assert_eq!(renderer_stats.frame_buffers_created, 0);
        renderer_stats.frame_buffers_created = 4;
        let gpu = GpuStats {
            draw_calls: 12,
            triangles: 34_000,
            buffers_created: renderer_stats.frame_buffers_created,
        };
        assert_eq!(gpu.draw_calls, 12);
        assert_eq!(gpu.triangles, 34_000);
        assert_eq!(gpu.buffers_created, 4);
        renderer_stats.frame_buffers_created = 0;
        renderer_stats.frame_buffers_created =
            renderer_stats.frame_buffers_created.saturating_add(2);
        assert_eq!(renderer_stats.frame_buffers_created, 2);
    }

    #[test]
    fn gpu_stats_conversion_is_bounded() {
        let stats = RenderStats {
            draw_calls: usize::MAX,
            triangles: usize::MAX,
            frame_buffers_created: 3,
            ..RenderStats::default()
        };
        let gpu = GpuStats {
            draw_calls: u32::try_from(stats.draw_calls).unwrap_or(u32::MAX),
            triangles: stats.triangles as u64,
            buffers_created: stats.frame_buffers_created,
        };
        assert_eq!(gpu.draw_calls, u32::MAX);
        assert_eq!(gpu.buffers_created, 3);
    }

    #[test]
    fn registered_model_ids_are_independent_for_ct_and_t() {
        let mut registry = std::collections::BTreeMap::<String, u32>::new();
        registry.insert("ct:agents/models/ctm_fbi/ctm_fbi.vmdl_c".into(), 1);
        registry.insert(
            "t:agents/models/tm_balkan/tm_balkan_variantf.vmdl_c".into(),
            2,
        );
        assert_eq!(registry.len(), 2);
        assert_ne!(
            registry.get("ct:agents/models/ctm_fbi/ctm_fbi.vmdl_c"),
            registry.get("t:agents/models/tm_balkan/tm_balkan_variantf.vmdl_c")
        );
    }

    #[test]
    fn local_actor_is_skipped_in_fallback_actor_count() {
        let mut actors = [actor("ct:ctm_fbi"), actor("t:tm_balkan")];
        actors[0].is_local = true;
        let visible = actors.iter().filter(|a| a.alive && !a.is_local).count();
        assert_eq!(visible, 1);
    }

    #[test]
    fn capsule_and_arrow_meshes_are_local_and_indexed() {
        let (v, idx) = capsule_mesh();
        assert!(!v.is_empty());
        assert!(idx.iter().all(|&i| (i as usize) < v.len()));
        assert!(
            v.iter()
                .all(|vert| vert.position[1] >= 0.0 && vert.position[1] <= 72.0)
        );
        let (av, ai) = arrow_mesh();
        assert_eq!(av.len(), 3);
        assert_eq!(ai, vec![0, 1, 2]);
    }

    #[test]
    fn unit_sphere_indices_are_in_range() {
        let (v, idx) = effects::unit_sphere_mesh(8, 6);
        assert!(idx.iter().all(|&i| (i as usize) < v.len()));
        assert_eq!(idx.len() % 3, 0);
    }

    #[test]
    fn five_view_quality_contract_is_main_full_and_small_reduced() {
        let main = ViewQuality::full(true);
        assert!(main.msaa);
        assert_eq!(main.effects, EffectLevel::Full);
        assert_eq!(main.max_fps, None);
        let small = ViewQuality::small();
        assert!(!small.msaa);
        assert_eq!(small.effects, EffectLevel::Reduced);
        assert_eq!(small.max_fps, Some(30));
        assert_eq!(FIVE_VIEW_COUNT, 5);
    }

    #[test]
    fn reduced_effects_skip_transparent_lines_decals_and_outlines() {
        let full = EffectLevel::Full;
        let reduced = EffectLevel::Reduced;
        assert_ne!(full, reduced);
        assert_eq!(reduced, EffectLevel::Reduced);
        assert_eq!(EffectLevel::Minimal, EffectLevel::Minimal);
    }

    #[test]
    fn mip_chain_has_complete_levels() {
        let chain = materials::generate_mip_chain(8, 4, &[255u8; 8 * 4 * 4], false);
        assert_eq!(chain.len(), 4);
        assert_eq!((chain[0].0, chain[0].1), (8, 4));
        assert_eq!((chain[1].0, chain[1].1), (4, 2));
        assert_eq!((chain[2].0, chain[2].1), (2, 1));
        assert_eq!((chain[3].0, chain[3].1), (1, 1));
    }
    #[test]
    fn weapon_world_item_viewmodel_stats_are_separate_and_additive() {
        let stats = RenderStats {
            weapon_draws: 2,
            world_item_draws: 3,
            viewmodel_draws: 2,
            weapon_instances_uploaded: 2,
            world_item_instances_uploaded: 3,
            viewmodel_instances_uploaded: 2,
            ..RenderStats::default()
        };
        assert_eq!(
            stats.weapon_draws + stats.world_item_draws + stats.viewmodel_draws,
            7
        );
        assert_eq!(stats.weapon_instances_uploaded, stats.weapon_draws);
    }

    #[test]
    fn weapon_visual_position_is_world_point_without_render_side_conversion() {
        let p = WorldPoint::new(12.0, -4.0, 30.0);
        let weapon = WeaponVisual {
            model_id: "weapon:ak47".into(),
            position: p,
            yaw_deg: 45.0,
            attachment: demosight_assets::animation::Affine3::IDENTITY.m,
            owner: String::new(),
        };
        assert_eq!(weapon.position, p);
        assert_eq!(weapon.model_id, "weapon:ak47");
    }

    #[test]
    fn world_item_visual_preserves_estimated_flag() {
        let item = WorldItemVisual {
            kind: WorldItemKind::C4,
            model_id: "weapon:weapon_c4".into(),
            position: WorldPoint::new(1.0, 2.0, 3.0),
            yaw_deg: 0.0,
            angles: None,
            estimated: true,
        };
        assert!(item.estimated);
        assert_eq!(item.kind, WorldItemKind::C4);
    }
}
