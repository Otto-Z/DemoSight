//! How surfaces are lit: the light of the sky, and the map's own sun with the shadow of the map.
//!
//! The map does not move and neither does its sun, so its shadow is drawn once per map.

use crate::materials::Aabb;
use crate::{MaterialAlpha, MaterialBatchGpu, SkinnedVertex, skinning, vertex_buffer_layout};
use demosight_assets::resource::{MapFog, MapLightProbes, MapSun};
use glam::{Mat4, Vec3, Vec4};

const SHADOW_SIZE: u32 = 4096;
const DYNAMIC_SHADOW_SIZE: u32 = 2048;
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Shared by everything that is lit. Group 0 is the view, group 1 the material.
///
/// The brightness of the sun and the sky was set by comparing Mirage with the game's own
/// pictures of it.
pub const LIGHTING: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32>, inv_view_proj: mat4x4<f32>, sun_view_proj: mat4x4<f32>, sun_color: vec4<f32>, fog_color: vec4<f32>, fog_distance: vec4<f32>, fog_height: vec4<f32>, lightmap_params: vec4<f32>, sun_shadow_mask: vec4<f32>, lpv_params: vec4<f32>, lpv_grid_min: vec4<f32>, lpv_grid_inv_size: vec4<f32>, shadow_cells: array<vec4<u32>, 8> };
struct LightProbeVolume {
  render_to_local: mat4x4<f32>,
  aabb_min: vec4<f32>,
  aabb_max: vec4<f32>,
  border_min: vec4<f32>,
  border_max: vec4<f32>,
  atlas_scale: vec4<f32>,
  atlas_offset: vec4<f32>,
  inv_edge_width: vec4<f32>,
  bounds_extend: vec4<f32>,
};
@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var sun_depth: texture_depth_2d;
@group(0) @binding(2) var sun_sampler: sampler_comparison;
@group(0) @binding(3) var dynamic_sun_depth: texture_depth_2d;
@group(0) @binding(4) var lightmap_tex: texture_2d<f32>;
@group(0) @binding(5) var lightmap_sampler: sampler;
@group(0) @binding(6) var dir_lightmap_tex: texture_2d<f32>;
@group(0) @binding(7) var direct_shadow_tex: texture_2d<f32>;
@group(0) @binding(8) var lpv_irrad_tex: texture_2d_array<f32>;
@group(0) @binding(9) var lpv_shadow_tex: texture_2d_array<f32>;
@group(0) @binding(10) var<storage, read> lpv_volumes: array<LightProbeVolume>;
@group(0) @binding(11) var<storage, read> lpv_grid: array<vec4<u32>>;
@group(1) @binding(0) var albedo_tex: texture_2d<f32>;
@group(1) @binding(1) var normal_tex: texture_2d<f32>;
@group(1) @binding(2) var orm_tex: texture_2d<f32>;
@group(1) @binding(3) var albedo_sampler: sampler;
// How much of the sun reaches a point: 0 in the shadow of the map or dynamic casters, 1 outside it.
fn sunlit(world: vec3<f32>, normal: vec3<f32>) -> f32 {
  // cam.light_dir.w is the size of a static shadow texel; a surface must not shade itself.
  let p = cam.sun_view_proj * vec4<f32>(world + normal * cam.light_dir.w * 1.5, 1.0);
  let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || p.z > 1.0) { return 1.0; }
  // The mean of 3x3 filtered comparisons. They share their 4x4 texels, so four gathers do.
  let size = vec2<f32>(textureDimensions(sun_depth));
  let at = uv * size - 0.5;
  let base = floor(at);
  let f = at - base;
  let near = base / size;
  let far = (base + 2.0) / size;
  let nn = textureGatherCompare(sun_depth, sun_sampler, near, p.z);
  let fn_ = textureGatherCompare(sun_depth, sun_sampler, vec2<f32>(far.x, near.y), p.z);
  let nf = textureGatherCompare(sun_depth, sun_sampler, vec2<f32>(near.x, far.y), p.z);
  let ff = textureGatherCompare(sun_depth, sun_sampler, far, p.z);
  // A gather returns the texels at (0,1), (1,1), (1,0) and (0,0).
  let g = vec2<f32>(1.0) - f;
  let static_lit = (
    dot(nn, vec4<f32>(g.x, 1.0, g.y, g.x * g.y)) +
    dot(fn_, vec4<f32>(1.0, f.x, f.x * g.y, g.y)) +
    dot(nf, vec4<f32>(g.x * f.y, f.y, 1.0, g.x)) +
    dot(ff, vec4<f32>(f.y, f.x * f.y, f.x, 1.0))) / 9.0;
  if (static_lit <= 0.0) { return 0.0; }
  // Most of the map has nobody near who could cast a shadow on it.
  let cell = min(vec2<u32>(uv * 32.0), vec2<u32>(31u));
  if (((cam.shadow_cells[cell.y >> 2u][cell.y & 3u] >> cell.x) & 1u) == 0u) { return static_lit; }
  // Dynamic casters live on a separate 2048 depth map to avoid copying the 4096 static map each frame.
  let dp = cam.sun_view_proj * vec4<f32>(world + normal * cam.light_dir.w * 2.5, 1.0);
  let duv = vec2<f32>(dp.x * 0.5 + 0.5, 0.5 - dp.y * 0.5);
  if (any(duv < vec2<f32>(0.0)) || any(duv > vec2<f32>(1.0)) || dp.z > 1.0) { return static_lit; }
  let dyn_texel = 1.0 / vec2<f32>(textureDimensions(dynamic_sun_depth));
  let dyn_lit =
    textureSampleCompareLevel(dynamic_sun_depth, sun_sampler, duv + vec2<f32>(-0.5, -0.5) * dyn_texel, dp.z) +
    textureSampleCompareLevel(dynamic_sun_depth, sun_sampler, duv + vec2<f32>( 0.5, -0.5) * dyn_texel, dp.z) +
    textureSampleCompareLevel(dynamic_sun_depth, sun_sampler, duv + vec2<f32>(-0.5,  0.5) * dyn_texel, dp.z) +
    textureSampleCompareLevel(dynamic_sun_depth, sun_sampler, duv + vec2<f32>( 0.5,  0.5) * dyn_texel, dp.z);
  return min(static_lit, dyn_lit * 0.25);
}
// The normal of a surface that faces `n0` where its normal texture has `nmap`.
fn in_relief(n0: vec3<f32>, nmap: vec3<f32>) -> vec3<f32> {
  let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(n0.y) > 0.95);
  let t = normalize(cross(up, n0));
  let b = cross(n0, t);
  return normalize(t * nmap.x + b * nmap.y + n0 * max(nmap.z, 0.05));
}
fn sample_2d_array_trilinear(
  tex: texture_2d_array<f32>,
  uvw: vec3<f32>,
  depth_f: f32,
  slice_lo: i32,
  slice_hi: i32,
) -> vec4<f32> {
  let z = uvw.z * depth_f - 0.5;
  let z_base = floor(z);
  let t = clamp(z - z_base, 0.0, 1.0);
  let z0 = clamp(i32(z_base), slice_lo, slice_hi);
  let z1 = clamp(z0 + 1, slice_lo, slice_hi);
  let s0 = textureSampleLevel(tex, lightmap_sampler, uvw.xy, z0, 0.0);
  let s1 = textureSampleLevel(tex, lightmap_sampler, uvw.xy, z1, 0.0);
  return mix(s0, s1, t);
}
struct LpvResult { irrad: vec3<f32>, shadow: vec4<f32>, coverage: f32 };
fn sample_lpv(world: vec3<f32>, n_render: vec3<f32>, want_shadow: bool) -> LpvResult {
  var res = LpvResult(vec3<f32>(0.0), vec4<f32>(0.0), 0.0);
  let gc = (world - cam.lpv_grid_min.xyz) * cam.lpv_grid_inv_size.xyz;
  if (any(gc < vec3<f32>(0.0)) || any(gc >= vec3<f32>(32.0, 8.0, 32.0))) { return res; }
  let ci = u32(gc.x) + u32(gc.z) * 32u + u32(gc.y) * 1024u;
  let packed = lpv_grid[ci];
  let irrad_depth = cam.lpv_params.z;
  let face_depth_f = irrad_depth / 6.0;
  let face_depth_i = i32(max(face_depth_f, 1.0));
  let dlshd_depth = cam.lpv_params.w;
  let dlshd_hi = max(i32(dlshd_depth) - 1, 0);
  let nw = vec3<f32>(n_render.x, -n_render.z, n_render.y);
  let nw2 = nw * nw;
  for (var slot = 0u; slot < 8u; slot++) {
    let vi = (packed[slot >> 1u] >> ((slot & 1u) * 16u)) & 0xFFFFu;
    if (vi == 0xFFFFu) { break; }
    let vol = lpv_volumes[vi];
    if (any(world < vol.aabb_min.xyz) || any(world > vol.aabb_max.xyz)) { continue; }
    let local = (vol.render_to_local * vec4<f32>(world, 1.0)).xyz;
    let fade_min = clamp((local + vol.bounds_extend.xyz) * vol.inv_edge_width.xyz, vec3<f32>(0.0), vec3<f32>(1.0));
    let fade_max = clamp((vec3<f32>(1.0) - local + vol.bounds_extend.xyz) * vol.inv_edge_width.xyz, vec3<f32>(0.0), vec3<f32>(1.0));
    let m = min(min(fade_min.x, fade_min.y), min(fade_min.z, min(fade_max.x, min(fade_max.y, fade_max.z))));
    let w = smoothstep(0.0, 1.0, m) * (1.0 - res.coverage);
    if (w <= 0.0) { continue; }
    var c = vec3<f32>(local.xy, local.z / 6.0);
    c = clamp(c, vol.border_min.xyz, vol.border_max.xyz);
    c.z *= 6.0;
    c = c * vol.atlas_scale.xyz + vol.atlas_offset.xyz;
    let base_uv = c.xy;
    let local_z = clamp(c.z / 6.0, 0.0, 1.0);
    var cube = vec3<f32>(0.0);
    // +X/-X (0/3), +Y/-Y (1/4), +Z/-Z (2/5) in Hammer world space.
    let f0 = select(3, 0, nw.x >= 0.0);
    let f1 = select(4, 1, nw.y >= 0.0);
    let f2 = select(5, 2, nw.z >= 0.0);
    let faces = vec3<i32>(f0, f1, f2);
    for (var axis = 0; axis < 3; axis++) {
      let weight = nw2[axis];
      if (weight <= 0.005) { continue; }
      let fi = faces[axis];
      let lo = fi * face_depth_i;
      let hi = max(lo + face_depth_i - 1, lo);
      let uvw = vec3<f32>(base_uv, local_z + f32(fi) / 6.0);
      cube += sample_2d_array_trilinear(lpv_irrad_tex, uvw, irrad_depth, lo, hi).rgb * weight;
    }
    res.irrad += cube * w;
    if (want_shadow) {
      let shd_local = clamp(local, vol.border_min.xyz * vec3<f32>(1.0, 1.0, 6.0), vol.border_max.xyz * vec3<f32>(1.0, 1.0, 6.0));
      let shd_uvw = shd_local * vol.atlas_scale.xyz + vol.atlas_offset.xyz;
      res.shadow += sample_2d_array_trilinear(lpv_shadow_tex, shd_uvw, dlshd_depth, 0, dlshd_hi) * w;
    }
    res.coverage += w;
    if (res.coverage >= 0.99) { break; }
  }
  return res;
}
fn lit(world: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, albedo: vec3<f32>) -> vec3<f32> {
  return lit_with_lightmap(world, normal, uv, albedo, vec2<f32>(-1.0, -1.0));
}
fn lit_with_lightmap(world: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, albedo: vec3<f32>, lm_uv: vec2<f32>) -> vec3<f32> {
  let n0 = normalize(normal);
  let relief = textureSample(normal_tex, albedo_sampler, uv);
  var orm = textureSample(orm_tex, albedo_sampler, uv);
  var nmap = relief.xyz * 2.0 - vec3<f32>(1.0);
  // Empty where the normal texture keeps the roughness and the metalness itself.
  if (orm.r + orm.a < 0.1) {
    orm = vec4<f32>(1.0, relief.b, relief.a, 1.0);
    nmap.z = sqrt(max(1.0 - dot(nmap.xy, nmap.xy), 0.0));
  }
  let n = in_relief(n0, nmap);
  let roughness = clamp(orm.g, 0.15, 1.0);
  let metallic = clamp(orm.b, 0.0, 1.0);
  let l = cam.light_dir.xyz;
  let ndl = max(dot(n, l), 0.0);
  let has_sun = max(cam.sun_color.r, max(cam.sun_color.g, cam.sun_color.b)) > 0.0001;
  let needs_sun = has_sun && ndl > 0.0;
  let has_sun_mask = any(cam.sun_shadow_mask > vec4<f32>(0.0));
  let fallback_sky = mix(vec3<f32>(0.40, 0.33, 0.26), vec3<f32>(0.50, 0.45, 0.46), n.y * 0.5 + 0.5);
  let has_lm = cam.lightmap_params.x > 0.5 && lm_uv.x >= 0.0 && lm_uv.y >= 0.0;
  var sky = fallback_sky;
  var baked_sun_vis = 1.0;
  if (has_lm) {
    let lm_uv_c = clamp(lm_uv, vec2<f32>(0.0), vec2<f32>(1.0));
    let baked = textureSampleLevel(lightmap_tex, lightmap_sampler, lm_uv_c, 0.0).rgb * cam.lightmap_params.y;
    sky = baked;
    if (cam.lightmap_params.z > 0.5) {
      let dir_s = textureSampleLevel(dir_lightmap_tex, lightmap_sampler, lm_uv_c, 0.0).rgb;
      var dir_xy = dir_s.xy * 2.0 - vec2<f32>(1.0);
      let dlen = length(dir_xy);
      if (dlen > 0.99619) { dir_xy *= 0.99619 / dlen; }
      let dir_z = sqrt(max(1.0 - dot(dir_xy, dir_xy), 0.0));
      let light_ts = vec3<f32>(dir_xy, dir_z);
      let non_dir = baked * clamp(dir_s.z, 0.0, 1.0);
      let normal_ts = normalize(vec3<f32>(nmap.xy, max(nmap.z, 0.05)));
      let dir_nol = max(dot(light_ts, normal_ts), 0.0);
      let dir_factor = min(dir_nol / max(dir_z, 0.12), 2.5);
      sky = dir_factor * (baked - non_dir) + non_dir;
    }
    if (needs_sun && has_sun_mask) {
      let ds = textureSampleLevel(direct_shadow_tex, lightmap_sampler, lm_uv_c, 0.0);
      var occ = dot(ds, cam.sun_shadow_mask);
      if (cam.lightmap_params.w > 0.5) { occ = occ * occ; }
      baked_sun_vis = clamp(1.0 - occ, 0.0, 1.0);
    }
  } else if (cam.lpv_params.x > 0.5 && cam.lpv_params.y > 0.5) {
    let want_shadow = needs_sun && cam.lpv_params.w > 0.5 && has_sun_mask;
    let lpv = sample_lpv(world, n, want_shadow);
    if (lpv.coverage > 0.0) {
      sky = lpv.irrad * cam.lightmap_params.y + fallback_sky * (1.0 - lpv.coverage);
      if (want_shadow) {
        let probe_vis = clamp(1.0 - dot(lpv.shadow, cam.sun_shadow_mask), 0.0, 1.0);
        baked_sun_vis = mix(1.0, probe_vis, lpv.coverage);
      }
    }
  }
  var sun = vec3<f32>(0.0);
  if (needs_sun && baked_sun_vis > 0.001) {
    let sun_vis = min(baked_sun_vis, sunlit(world, n0));
    sun = cam.sun_color.rgb * ndl * sun_vis;
  }
  // A metal has no light of its own colour from within; it reflects its surroundings.
  let diffuse = albedo * (1.0 - metallic * 0.75);
  let reflected = mix(vec3<f32>(0.04), albedo, metallic);
  let view_dir = cam.eye.xyz - world;
  let view_len2 = dot(view_dir, view_dir);
  let v = select(n, normalize(view_dir), view_len2 > 1e-8);
  let hv = l + v;
  let h_len2 = dot(hv, hv);
  let h = select(n, normalize(hv), h_len2 > 1e-8);
  let a2 = pow(roughness, 4.0);
  let ndh = max(dot(n, h), 0.0);
  let d = ndh * ndh * (a2 - 1.0) + 1.0;
  let shine = min(a2 / (4.0 * d * d), 4.0);
  let raw = (sky + sun) * diffuse + reflected * (sun * shine + sky * metallic * 0.5);
  // Bright surfaces keep their colour instead of being cut off at white.
  let soft = vec3<f32>(0.6) + 0.4 * (vec3<f32>(1.0) - exp((vec3<f32>(0.6) - raw) / 0.4));
  let shaded = select(raw, soft, raw > vec3<f32>(0.6));
  return apply_fog(shaded, world);
}
fn fog_amount(world: vec3<f32>) -> f32 {
  let max_op = cam.fog_color.a;
  if (max_op <= 0.0) { return 0.0; }
  let dist = distance(world, cam.eye.xyz);
  let span = max(cam.fog_distance.y - cam.fog_distance.x, 1.0);
  let d = clamp((dist - cam.fog_distance.x) / span, 0.0, 1.0);
  var w = pow(d, max(cam.fog_distance.z, 0.01));
  if (cam.fog_distance.w > 0.5) {
    let h_span = cam.fog_height.y - cam.fog_height.x;
    var h = 1.0;
    if (abs(h_span) > 1e-3) {
      let t = clamp((world.y - cam.fog_height.x) / h_span, 0.0, 1.0);
      h = pow(1.0 - t, max(cam.fog_height.z, 0.01));
    }
    w *= h;
  }
  return clamp(w * max_op, 0.0, 1.0);
}
fn apply_fog(color: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
  return mix(color, cam.fog_color.rgb, fog_amount(world));
}
"#;

const SHADOW_SHADER: &str = r#"
@group(0) @binding(0) var<uniform> sun_view_proj: mat4x4<f32>;
@group(1) @binding(0) var albedo_tex: texture_2d<f32>;
@group(1) @binding(3) var albedo_sampler: sampler;
struct VsIn { @location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32> };
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) cutoff: f32 };
@vertex fn vs_main(in: VsIn) -> VsOut {
  return VsOut(sun_view_proj * vec4<f32>(in.pos, 1.0), in.uv, in.color.a);
}
@fragment fn fs_opaque(in: VsOut) {}
@fragment fn fs_mask(in: VsOut) {
  if (textureSample(albedo_tex, albedo_sampler, in.uv).a < in.cutoff) { discard; }
}
"#;

const DYNAMIC_SHADOW_SKINNED_SHADER: &str = r#"
@group(0) @binding(0) var<uniform> sun_view_proj: mat4x4<f32>;
struct BoneMatrix { rows: array<vec4<f32>, 3> };
@group(1) @binding(0) var<storage, read> bones: array<BoneMatrix>;
struct VsIn {
  @location(0) pos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) color: vec4<f32>,
  @location(4) joints: vec4<u32>,
  @location(5) weights: vec4<f32>,
};
fn mul_bone(m: BoneMatrix, v: vec4<f32>) -> vec4<f32> {
  return vec4<f32>(dot(m.rows[0], v), dot(m.rows[1], v), dot(m.rows[2], v), v.w);
}
@vertex fn vs_main(in: VsIn) -> @builtin(position) vec4<f32> {
  let p = vec4<f32>(in.pos, 1.0);
  let sp = mul_bone(bones[in.joints.x], p) * in.weights.x
    + mul_bone(bones[in.joints.y], p) * in.weights.y
    + mul_bone(bones[in.joints.z], p) * in.weights.z
    + mul_bone(bones[in.joints.w], p) * in.weights.w;
  return sun_view_proj * vec4<f32>(sp.xyz, 1.0);
}
"#;

const DYNAMIC_SHADOW_STATIC_SHADER: &str = r#"
@group(0) @binding(0) var<uniform> sun_view_proj: mat4x4<f32>;
struct BoneMatrix { rows: array<vec4<f32>, 3> };
@group(1) @binding(0) var<storage, read> actor_mats: array<BoneMatrix>;
struct VsIn {
  @location(0) pos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) color: vec4<f32>,
};
fn mul_bone(m: BoneMatrix, v: vec4<f32>) -> vec4<f32> {
  return vec4<f32>(dot(m.rows[0], v), dot(m.rows[1], v), dot(m.rows[2], v), v.w);
}
@vertex fn vs_main(in: VsIn) -> @builtin(position) vec4<f32> {
  let sp = mul_bone(actor_mats[0], vec4<f32>(in.pos, 1.0));
  return sun_view_proj * vec4<f32>(sp.xyz, 1.0);
}
"#;

/// Distance and height gradient fog as the shaders use it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// Linear RGB color.
    pub color: Vec3,
    pub start: f32,
    pub end: f32,
    pub falloff_exponent: f32,
    /// Effective maximum opacity (`max_opacity * strength`), 0 disables fog.
    pub max_opacity: f32,
    pub height_fog: bool,
    /// Render-space Y where height fog is strongest.
    pub start_height: f32,
    /// Render-space Y where height fog fades out.
    pub end_height: f32,
    pub vertical_exponent: f32,
}

impl Default for Fog {
    fn default() -> Self {
        Self::disabled()
    }
}

impl Fog {
    pub const fn disabled() -> Self {
        Self {
            color: Vec3::ZERO,
            start: 0.0,
            end: 1.0,
            falloff_exponent: 1.0,
            max_opacity: 0.0,
            height_fog: false,
            start_height: 0.0,
            end_height: 1.0,
            vertical_exponent: 1.0,
        }
    }

    pub fn of_map(fog: &MapFog) -> Self {
        let color = Vec3::from_array(fog.color.map(|c| (c.clamp(0.0, 255.0) / 255.0).powf(2.2)));
        let start_height =
            demosight_domain::WorldPoint::new(0.0, 0.0, fog.start_height).to_render()[1];
        let end_height = demosight_domain::WorldPoint::new(0.0, 0.0, fog.end_height).to_render()[1];
        Self {
            color,
            start: fog.start,
            end: fog.end.max(fog.start + 1.0),
            falloff_exponent: fog.falloff_exponent.max(0.01),
            max_opacity: (fog.max_opacity * fog.strength).clamp(0.0, 1.0),
            height_fog: fog.height_fog,
            start_height,
            end_height,
            vertical_exponent: fog.vertical_exponent.max(0.01),
        }
    }

    /// CPU mirror of WGSL `fog_amount(world)` for unit tests and diagnostics.
    pub fn amount_at(&self, eye: Vec3, world: Vec3) -> f32 {
        if self.max_opacity <= 0.0 {
            return 0.0;
        }
        let dist = eye.distance(world);
        let span = (self.end - self.start).max(1.0);
        let d = ((dist - self.start) / span).clamp(0.0, 1.0);
        let mut w = d.powf(self.falloff_exponent.max(0.01));
        if self.height_fog {
            let h_span = self.end_height - self.start_height;
            let h = if h_span.abs() > 1e-3 {
                let t = ((world.y - self.start_height) / h_span).clamp(0.0, 1.0);
                (1.0 - t).powf(self.vertical_exponent.max(0.01))
            } else {
                1.0
            };
            w *= h;
        }
        (w * self.max_opacity).clamp(0.0, 1.0)
    }

    pub fn uniforms(&self) -> ([f32; 4], [f32; 4], [f32; 4]) {
        (
            [self.color.x, self.color.y, self.color.z, self.max_opacity],
            [
                self.start,
                self.end,
                self.falloff_exponent,
                f32::from(u8::from(self.height_fog)),
            ],
            [
                self.start_height,
                self.end_height,
                self.vertical_exponent,
                0.0,
            ],
        )
    }
}

/// The sun of a map as the shaders use it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sun {
    /// Towards the sun, in render space.
    pub direction: Vec3,
    pub color: Vec3,
    /// One-hot channel mask (`0..=3`) into `direct_light_shadows` / LPV shadow atlas.
    pub baked_shadow_mask: [f32; 4],
}

impl Default for Sun {
    fn default() -> Self {
        Self {
            direction: Vec3::new(0.4, 0.8, 0.45).normalize(),
            color: sun_color([255.0, 240.0, 215.0]),
            baked_shadow_mask: [0.0; 4],
        }
    }
}

impl Sun {
    pub fn of_map(sun: &MapSun) -> Self {
        let shines = demosight_domain::ViewAngles::new(sun.pitch_deg, sun.yaw_deg).forward();
        let direction = -Vec3::from_array(demosight_domain::world_dir_to_render(shines));
        // A sun below the horizon lights nothing one could stand on.
        if direction.y < 0.05 {
            return Self::default();
        }
        let baked_shadow_mask = match sun.baked_shadow_index {
            0 => [1.0, 0.0, 0.0, 0.0],
            1 => [0.0, 1.0, 0.0, 0.0],
            2 => [0.0, 0.0, 1.0, 0.0],
            3 => [0.0, 0.0, 0.0, 1.0],
            _ => [0.0; 4],
        };
        Self {
            direction,
            color: sun_color(sun.color),
            baked_shadow_mask,
        }
    }
}

/// Maps give their sun a brightness for the exposure they are shown with. There is one exposure
/// here, so only the colour counts.
fn sun_color(srgb: [f32; 3]) -> Vec3 {
    let brightest = srgb.into_iter().fold(1.0, f32::max);
    Vec3::from_array(srgb.map(|c| (c.max(0.0) / brightest).powf(2.2))) * 2.08
}

/// How far around the middle of a player, or of a gun on the ground, its shadow can start. Players
/// are 72 units high and the longest guns reach about as far from their middle.
const CASTER_REACH: f32 = 100.0;

/// The cells of a 32x32 grid over the shadow of the map that something moving can cast on, a row
/// of bits each. `spots` are in render space.
pub(crate) fn shadow_cells(
    sun_view_proj: Mat4,
    spots: impl Iterator<Item = Vec3>,
) -> [[u32; 4]; 8] {
    let mut rows = [[0u32; 4]; 8];
    let reach_x = sun_view_proj.row(0).truncate().length() * CASTER_REACH * 0.5;
    let reach_y = sun_view_proj.row(1).truncate().length() * CASTER_REACH * 0.5;
    let cell = |uv: f32| (uv * 32.0).floor().clamp(0.0, 31.0) as usize;
    for spot in spots {
        let p = sun_view_proj.transform_point3(spot);
        let (u, v) = (p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
        if !(u.is_finite() && v.is_finite()) {
            continue;
        }
        for y in cell(v - reach_y)..=cell(v + reach_y) {
            for x in cell(u - reach_x)..=cell(u + reach_x) {
                rows[y / 4][y % 4] |= 1 << x;
            }
        }
    }
    rows
}

/// The view of the sun over all of `bounds`, and the size of a shadow texel in units.
fn sun_view(sun: Vec3, bounds: Aabb) -> (Mat4, f32) {
    let forward = -sun;
    let right = forward.any_orthonormal_vector();
    let up = right.cross(forward);
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for corner in 0..8 {
        let pick = |axis: usize| {
            if corner >> axis & 1 == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            }
        };
        let p = Vec3::new(pick(0), pick(1), pick(2));
        let seen = Vec3::new(right.dot(p), up.dot(p), forward.dot(p));
        min = min.min(seen);
        max = max.max(seen);
    }
    let size = (max - min).max(Vec3::ONE);
    let center = (max + min) * 0.5;
    let row = |axis: Vec3, scale: f32, offset: f32| axis.extend(0.0) * scale + Vec4::W * offset;
    let matrix = Mat4::from_cols(
        row(right, 2.0 / size.x, -2.0 * center.x / size.x),
        row(up, 2.0 / size.y, -2.0 * center.y / size.y),
        row(forward, 1.0 / size.z, -min.z / size.z),
        Vec4::W,
    )
    .transpose();
    (matrix, size.x.max(size.y) / SHADOW_SIZE as f32)
}

#[derive(Debug, Default)]
struct ShadowDirtyTracker {
    static_stale: bool,
    last_dynamic_fingerprint: Option<u64>,
}

impl ShadowDirtyTracker {
    fn new() -> Self {
        Self {
            static_stale: true,
            last_dynamic_fingerprint: None,
        }
    }

    fn mark_map_changed(&mut self) {
        self.static_stale = true;
        self.last_dynamic_fingerprint = None;
    }

    fn needs_update(&self, dynamic_fingerprint: u64) -> bool {
        self.static_stale || self.last_dynamic_fingerprint != Some(dynamic_fingerprint)
    }

    /// Returns `(redraw_static, redraw_dynamic)`.
    fn begin_frame(&mut self, dynamic_fingerprint: u64) -> (bool, bool) {
        let redraw_static = std::mem::take(&mut self.static_stale);
        let redraw_dynamic =
            redraw_static || self.last_dynamic_fingerprint != Some(dynamic_fingerprint);
        if redraw_dynamic {
            self.last_dynamic_fingerprint = Some(dynamic_fingerprint);
        }
        (redraw_static, redraw_dynamic)
    }
}

pub(crate) struct DynamicShadowDraw<'a> {
    pub slot: usize,
    pub vertex_buffer: &'a wgpu::Buffer,
    pub index_buffer: &'a wgpu::Buffer,
    pub index_count: u32,
}

pub(crate) struct DynamicShadowCasters<'a> {
    pub fingerprint: u64,
    pub skin_bind_group: &'a wgpu::BindGroup,
    pub palette_stride: u64,
    pub skinned: &'a [DynamicShadowDraw<'a>],
    pub rigid: &'a [DynamicShadowDraw<'a>],
}

pub(crate) struct SunShadow {
    pub view: wgpu::TextureView,
    pub dynamic_view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pub matrix: Mat4,
    pub texel: f32,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    opaque: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    dynamic_skinned: wgpu::RenderPipeline,
    dynamic_static: wgpu::RenderPipeline,
    dirty: ShadowDirtyTracker,
}

impl SunShadow {
    pub fn new(
        device: &wgpu::Device,
        tex_layout: &wgpu::BindGroupLayout,
        skin_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let static_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sun shadow static"),
            size: wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let dynamic_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sun shadow dynamic"),
            size: wgpu::Extent3d {
                width: DYNAMIC_SHADOW_SIZE,
                height: DYNAMIC_SHADOW_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sun shadow sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sun view layout"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sun view"),
            size: std::mem::size_of::<[[f32; 4]; 4]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sun view"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sun shadow shader"),
            source: wgpu::ShaderSource::Wgsl(SHADOW_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sun shadow layout"),
            bind_group_layouts: &[Some(&layout), Some(tex_layout)],
            immediate_size: 0,
        });
        let depth_state = || {
            Some(wgpu::DepthStencilState {
                format: SHADOW_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    // The offset along the normal in `sunlit` is enough. More of it here lets
                    // light through at the foot of walls.
                    constant: 0,
                    slope_scale: 0.0,
                    clamp: 0.0,
                },
            })
        };
        let pipeline = |label: &str, entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(vertex_buffer_layout())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth_state(),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let dynamic_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sun shadow dynamic layout"),
            bind_group_layouts: &[Some(&layout), Some(skin_layout)],
            immediate_size: 0,
        });
        let dynamic_pipeline =
            |label: &str, source: &str, buffer_layout: wgpu::VertexBufferLayout<'_>| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(source.into()),
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&dynamic_layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs_main"),
                        buffers: &[Some(buffer_layout)],
                        compilation_options: Default::default(),
                    },
                    fragment: None,
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: depth_state(),
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let skinned_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkinnedVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: skinning::SKINNED_VERTEX_ATTRIBUTES,
        };
        Self {
            view: static_texture.create_view(&Default::default()),
            dynamic_view: dynamic_texture.create_view(&Default::default()),
            sampler,
            matrix: Mat4::IDENTITY,
            texel: 0.0,
            uniform,
            bind_group,
            opaque: pipeline("sun shadow opaque", "fs_opaque"),
            mask: pipeline("sun shadow alpha tested", "fs_mask"),
            dynamic_skinned: dynamic_pipeline(
                "sun shadow dynamic skinned",
                DYNAMIC_SHADOW_SKINNED_SHADER,
                skinned_layout,
            ),
            dynamic_static: dynamic_pipeline(
                "sun shadow dynamic static",
                DYNAMIC_SHADOW_STATIC_SHADER,
                vertex_buffer_layout(),
            ),
            dirty: ShadowDirtyTracker::new(),
        }
    }

    /// Look at a new map from its sun; the shadow is drawn with the next frame.
    pub fn aim(&mut self, sun: Vec3, batches: &[MaterialBatchGpu]) {
        let mut bounds: Option<Aabb> = None;
        for chunk in batches.iter().flat_map(|batch| &batch.chunks) {
            let all = bounds.get_or_insert(chunk.aabb);
            let (low, high) = (chunk.aabb.min, chunk.aabb.max);
            all.min = std::array::from_fn(|axis| all.min[axis].min(low[axis]));
            all.max = std::array::from_fn(|axis| all.max[axis].max(high[axis]));
        }
        (self.matrix, self.texel) = bounds.map_or((Mat4::IDENTITY, 0.0), |b| sun_view(sun, b));
        self.dirty.mark_map_changed();
    }

    pub fn needs_update(&self, dynamic_fingerprint: u64) -> bool {
        self.dirty.needs_update(dynamic_fingerprint)
    }

    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        batches: &[MaterialBatchGpu],
        casters: &DynamicShadowCasters<'_>,
    ) {
        let (redraw_static, redraw_dynamic) = self.dirty.begin_frame(casters.fingerprint);
        if !redraw_static && !redraw_dynamic {
            return;
        }
        if redraw_static {
            let matrix = self.matrix.to_cols_array_2d();
            queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&matrix));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow static pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            for batch in batches {
                pass.set_pipeline(match batch.alpha {
                    MaterialAlpha::Opaque => &self.opaque,
                    MaterialAlpha::Mask => &self.mask,
                    MaterialAlpha::Blend | MaterialAlpha::Modulate | MaterialAlpha::Add => continue,
                });
                pass.set_bind_group(1, &batch.bind_group, &[]);
                pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
                pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                for chunk in &batch.chunks {
                    let end = chunk.index_start + chunk.index_count;
                    pass.draw_indexed(chunk.index_start..end, 0, 0..1);
                }
            }
        }
        if redraw_dynamic {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow dynamic pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.dynamic_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            if !casters.skinned.is_empty() {
                pass.set_pipeline(&self.dynamic_skinned);
                for draw in casters.skinned {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, casters.palette_stride);
                    pass.set_bind_group(1, casters.skin_bind_group, &offsets);
                    pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                    pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..draw.index_count, 0, 0..1);
                }
            }
            if !casters.rigid.is_empty() {
                pass.set_pipeline(&self.dynamic_static);
                for draw in casters.rigid {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, casters.palette_stride);
                    pass.set_bind_group(1, casters.skin_bind_group, &offsets);
                    pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                    pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..draw.index_count, 0, 0..1);
                }
            }
        }
    }
}

pub(crate) fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// GPU-packed light probe volume descriptor matching WGSL `LightProbeVolume`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct LightProbeVolumeGpu {
    pub render_to_local: [[f32; 4]; 4],
    pub aabb_min: [f32; 4],
    pub aabb_max: [f32; 4],
    pub border_min: [f32; 4],
    pub border_max: [f32; 4],
    pub atlas_scale: [f32; 4],
    pub atlas_offset: [f32; 4],
    pub inv_edge_width: [f32; 4],
    pub bounds_extend: [f32; 4],
}

/// Converts map light probe volume descriptors into GPU render-space structs.
pub(crate) fn build_gpu_probe_volumes(probes: &MapLightProbes) -> Vec<LightProbeVolumeGpu> {
    let tex_dims = Vec3::new(
        probes.irradiance.width.max(1) as f32,
        probes.irradiance.height.max(1) as f32,
        (probes.irradiance.depth as f32 / 6.0).max(1.0),
    );
    // Maps render space (rx, ry, rz) to Hammer world space (rx, -rz, ry).
    let render_to_world = Mat4::from_cols(
        Vec4::new(1.0, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 0.0, 1.0, 0.0),
        Vec4::new(0.0, -1.0, 0.0, 0.0),
        Vec4::new(0.0, 0.0, 0.0, 1.0),
    );
    let depth_divide = Vec3::new(1.0, 1.0, 1.0 / 6.0);
    let inv_fade = |dist: f32, size: f32| -> f32 {
        let frac = dist / size.max(1e-3);
        if frac > 0.0 { 1.0 / frac } else { 1.0e6 }
    };
    probes
        .volumes
        .iter()
        .map(|vol| {
            let [pitch_deg, yaw_deg, roll_deg] = vol.angles;
            let rot = glam::Quat::from_euler(
                glam::EulerRot::ZYX,
                yaw_deg.to_radians(),
                pitch_deg.to_radians(),
                roll_deg.to_radians(),
            );
            let origin = Vec3::from_array(vol.origin);
            let local_to_world = Mat4::from_rotation_translation(rot, origin);
            let world_to_local = local_to_world.inverse();
            let bmin = Vec3::from_array(vol.box_mins);
            let bmax = Vec3::from_array(vol.box_maxs);
            let bsize = (bmax - bmin).max(Vec3::splat(1e-3));
            let world_to_local_norm = Mat4::from_scale(Vec3::ONE / bsize)
                * Mat4::from_translation(-bmin)
                * world_to_local;
            let render_to_local = world_to_local_norm * render_to_world;
            // Conservative render-space AABB covering all 8 rotated corners (extended by 0.1).
            let mut rmin = Vec3::splat(f32::INFINITY);
            let mut rmax = Vec3::splat(f32::NEG_INFINITY);
            for ix in 0..2 {
                for iy in 0..2 {
                    for iz in 0..2 {
                        let corner = Vec3::new(
                            if ix == 0 { bmin.x - 0.1 } else { bmax.x + 0.1 },
                            if iy == 0 { bmin.y - 0.1 } else { bmax.y + 0.1 },
                            if iz == 0 { bmin.z - 0.1 } else { bmax.z + 0.1 },
                        );
                        let hw = local_to_world.transform_point3(corner);
                        let rr = Vec3::from_array(
                            demosight_domain::WorldPoint::new(hw.x, hw.y, hw.z).to_render(),
                        );
                        rmin = rmin.min(rr);
                        rmax = rmax.max(rr);
                    }
                }
            }
            let atlas_size = Vec3::new(
                vol.atlas_size[0].max(1) as f32,
                vol.atlas_size[1].max(1) as f32,
                vol.atlas_size[2].max(1) as f32,
            );
            let atlas_off = Vec3::new(
                vol.atlas_offset[0] as f32,
                vol.atlas_offset[1] as f32,
                vol.atlas_offset[2] as f32,
            );
            let border_min = (Vec3::splat(0.5) * depth_divide) / atlas_size;
            let border_max = ((atlas_size - Vec3::splat(0.5)) * depth_divide) / atlas_size;
            let atlas_scale = atlas_size / tex_dims;
            let atlas_offset = atlas_off / tex_dims;
            LightProbeVolumeGpu {
                render_to_local: render_to_local.to_cols_array_2d(),
                aabb_min: [rmin.x, rmin.y, rmin.z, 0.0],
                aabb_max: [rmax.x, rmax.y, rmax.z, 0.0],
                border_min: [border_min.x, border_min.y, border_min.z, 0.0],
                border_max: [border_max.x, border_max.y, border_max.z, 0.0],
                atlas_scale: [atlas_scale.x, atlas_scale.y, atlas_scale.z, 0.0],
                atlas_offset: [atlas_offset.x, atlas_offset.y, atlas_offset.z, 0.0],
                inv_edge_width: [
                    inv_fade(vol.edge_fade_dists[0], bsize.x),
                    inv_fade(vol.edge_fade_dists[1], bsize.y),
                    inv_fade(vol.edge_fade_dists[2], bsize.z),
                    0.0,
                ],
                bounds_extend: [0.1 / bsize.x, 0.1 / bsize.y, 0.1 / bsize.z, 0.0],
            }
        })
        .collect()
}

pub(crate) const LPV_GRID_DIMS: [u32; 3] = [32, 8, 32];

/// Builds a 32x8x32 spatial acceleration grid storing up to 8 packed `u16` volume indices per cell.
pub(crate) fn build_lpv_grid(
    gpu_vols: &[LightProbeVolumeGpu],
) -> ([f32; 4], [f32; 4], Vec<[u32; 4]>) {
    let [gx, gy, gz] = LPV_GRID_DIMS;
    let total = (gx * gy * gz) as usize;
    if gpu_vols.is_empty() {
        return ([0.0; 4], [0.0; 4], vec![[0xFFFF_FFFF; 4]]);
    }
    let mut g_min = Vec3::splat(f32::INFINITY);
    let mut g_max = Vec3::splat(f32::NEG_INFINITY);
    for vol in gpu_vols {
        g_min = g_min.min(Vec3::new(vol.aabb_min[0], vol.aabb_min[1], vol.aabb_min[2]));
        g_max = g_max.max(Vec3::new(vol.aabb_max[0], vol.aabb_max[1], vol.aabb_max[2]));
    }
    g_min -= Vec3::splat(1.0);
    g_max += Vec3::splat(1.0);
    let span = (g_max - g_min).max(Vec3::splat(1.0));
    let cell_size = Vec3::new(span.x / gx as f32, span.y / gy as f32, span.z / gz as f32);
    let inv_size = Vec3::new(gx as f32 / span.x, gy as f32 / span.y, gz as f32 / span.z);
    let mut cells = vec![[0xFFFF_FFFFu32; 4]; total];
    let mut counts = vec![0u8; total];
    for (vi, vol) in gpu_vols.iter().enumerate() {
        let vi = vi as u32;
        if vi >= 0xFFFF {
            break;
        }
        let vmin = Vec3::new(vol.aabb_min[0], vol.aabb_min[1], vol.aabb_min[2]);
        let vmax = Vec3::new(vol.aabb_max[0], vol.aabb_max[1], vol.aabb_max[2]);
        let lo = ((vmin - g_min) / cell_size).floor();
        let hi = ((vmax - g_min) / cell_size).floor();
        let x0 = lo.x.clamp(0.0, (gx - 1) as f32) as u32;
        let y0 = lo.y.clamp(0.0, (gy - 1) as f32) as u32;
        let z0 = lo.z.clamp(0.0, (gz - 1) as f32) as u32;
        let x1 = hi.x.clamp(0.0, (gx - 1) as f32) as u32;
        let y1 = hi.y.clamp(0.0, (gy - 1) as f32) as u32;
        let z1 = hi.z.clamp(0.0, (gz - 1) as f32) as u32;
        for cy in y0..=y1 {
            for cz in z0..=z1 {
                for cx in x0..=x1 {
                    let ci = (cx + cz * gx + cy * gx * gz) as usize;
                    let slot = counts[ci] as usize;
                    if slot < 8 {
                        let word = slot >> 1;
                        let shift = (slot & 1) * 16;
                        cells[ci][word] &= !(0xFFFFu32 << shift);
                        cells[ci][word] |= vi << shift;
                        counts[ci] += 1;
                    }
                }
            }
        }
    }
    (
        [g_min.x, g_min.y, g_min.z, 0.0],
        [inv_size.x, inv_size.y, inv_size.z, 0.0],
        cells,
    )
}

/// The layout of group 0 in every shader: the camera, and the static/dynamic sun shadows.
pub(crate) fn view_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("camera bgl"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 9,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 11,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_of_mirage_stands_where_its_entity_says() {
        let sun = Sun::of_map(&MapSun {
            pitch_deg: 60.0,
            yaw_deg: 318.0,
            color: [255.0, 223.0, 179.0],
            baked_shadow_index: -1,
        });
        let expected = Vec3::new(-0.3716, 0.8660, -0.3346);
        assert!((sun.direction - expected).length() < 1e-3, "{sun:?}");
        assert!(sun.color.x > sun.color.y && sun.color.y > sun.color.z);
    }

    #[test]
    fn a_sun_that_is_turned_off_gives_no_light() {
        let sun = Sun::of_map(&MapSun {
            pitch_deg: 14.6,
            yaw_deg: 215.8,
            color: [0.0; 3],
            baked_shadow_index: -1,
        });
        assert_eq!(sun.color, Vec3::ZERO);
    }

    #[test]
    fn gpu_probe_volumes_map_box_corners_and_cover_rotated_bounds() {
        use demosight_assets::resource::{
            CompressedVolume, LightProbeVolumeDesc, LightmapFormat, MapLightProbes,
        };
        let make_lp = |angles: [f32; 3]| MapLightProbes {
            irradiance: CompressedVolume {
                width: 16,
                height: 16,
                depth: 24,
                format: LightmapFormat::Bc6h,
                bytes: Vec::new(),
            },
            direct_shadows: None,
            volumes: vec![LightProbeVolumeDesc {
                origin: [100.0, 200.0, 300.0],
                angles,
                box_mins: [-50.0, -40.0, -30.0],
                box_maxs: [70.0, 80.0, 90.0],
                edge_fade_dists: [10.0, 10.0, 10.0],
                indoor_outdoor_level: 1,
                atlas_size: [4, 4, 2],
                atlas_offset: [2, 2, 1],
            }],
        };
        for angles in [[0.0, 0.0, 0.0], [0.0, 90.0, 0.0], [15.0, 45.0, 0.0]] {
            let lp = make_lp(angles);
            let gpu = build_gpu_probe_volumes(&lp);
            assert_eq!(gpu.len(), 1);
            let g = &gpu[0];
            let m = Mat4::from_cols_array_2d(&g.render_to_local);
            let vol = &lp.volumes[0];
            let rot = glam::Quat::from_euler(
                glam::EulerRot::ZYX,
                angles[1].to_radians(),
                angles[0].to_radians(),
                angles[2].to_radians(),
            );
            let l2w = Mat4::from_rotation_translation(rot, Vec3::from_array(vol.origin));
            let to_render = |local: [f32; 3]| {
                let hw = l2w.transform_point3(Vec3::from_array(local));
                Vec3::from_array(demosight_domain::WorldPoint::new(hw.x, hw.y, hw.z).to_render())
            };
            let lo = m.transform_point3(to_render(vol.box_mins));
            let hi = m.transform_point3(to_render(vol.box_maxs));
            assert!(
                (lo - Vec3::ZERO).length() < 1e-3,
                "angles={angles:?} lo={lo:?}"
            );
            assert!(
                (hi - Vec3::ONE).length() < 1e-3,
                "angles={angles:?} hi={hi:?}"
            );
            let aabb_min = Vec3::new(g.aabb_min[0], g.aabb_min[1], g.aabb_min[2]);
            let aabb_max = Vec3::new(g.aabb_max[0], g.aabb_max[1], g.aabb_max[2]);
            for ix in 0..2 {
                for iy in 0..2 {
                    for iz in 0..2 {
                        let c = [
                            if ix == 0 {
                                vol.box_mins[0]
                            } else {
                                vol.box_maxs[0]
                            },
                            if iy == 0 {
                                vol.box_mins[1]
                            } else {
                                vol.box_maxs[1]
                            },
                            if iz == 0 {
                                vol.box_mins[2]
                            } else {
                                vol.box_maxs[2]
                            },
                        ];
                        let rc = to_render(c);
                        assert!(
                            rc.x >= aabb_min.x
                                && rc.y >= aabb_min.y
                                && rc.z >= aabb_min.z
                                && rc.x <= aabb_max.x
                                && rc.y <= aabb_max.y
                                && rc.z <= aabb_max.z,
                            "corner {rc:?} outside [{aabb_min:?}, {aabb_max:?}]"
                        );
                    }
                }
            }
            let (g_min, g_inv, cells) = build_lpv_grid(&gpu);
            let test_pt = to_render([0.0, 0.0, 0.0]);
            let cx = ((test_pt.x - g_min[0]) * g_inv[0]) as u32;
            let cy = ((test_pt.y - g_min[1]) * g_inv[1]) as u32;
            let cz = ((test_pt.z - g_min[2]) * g_inv[2]) as u32;
            let ci =
                (cx + cz * LPV_GRID_DIMS[0] + cy * LPV_GRID_DIMS[0] * LPV_GRID_DIMS[2]) as usize;
            assert_eq!(cells[ci][0] & 0xFFFF, 0);
        }
    }

    #[test]
    fn the_whole_map_is_in_the_view_of_the_sun() {
        let bounds = Aabb {
            min: [-3000.0, -200.0, -1000.0],
            max: [1500.0, 900.0, 2500.0],
        };
        let sun = Vec3::new(-0.37, 0.87, -0.33).normalize();
        let (matrix, texel) = sun_view(sun, bounds);
        for corner in [bounds.min, bounds.max, [1500.0, -200.0, -1000.0]] {
            let seen = matrix.project_point3(Vec3::from_array(corner));
            assert!(seen.x.abs() <= 1.001 && seen.y.abs() <= 1.001, "{seen:?}");
            assert!((-0.001..=1.001).contains(&seen.z), "{seen:?}");
        }
        assert!(texel > 0.5 && texel < 2.5, "{texel}");
        // Nearer to the sun is less deep.
        let at = |p: Vec3| matrix.project_point3(p).z;
        assert!(at(sun * 100.0) < at(Vec3::ZERO));
    }

    #[test]
    fn fog_weight_respects_opacity_distance_and_height() {
        let off = Fog::disabled();
        assert_eq!(off.amount_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 9999.0)), 0.0);

        let fog = Fog::of_map(&MapFog {
            color: [136.0, 156.0, 178.0],
            start: 300.0,
            end: 3800.0,
            falloff_exponent: 1.0,
            max_opacity: 0.8,
            strength: 1.0,
            height_fog: true,
            start_height: -500.0,
            end_height: 200.0,
            vertical_exponent: 1.0,
        });
        let eye = Vec3::ZERO;
        // Close to eye (e.g. viewmodel / near surface): zero fog.
        assert_eq!(fog.amount_at(eye, Vec3::new(100.0, 0.0, 0.0)), 0.0);
        // Far away at or below start_height (-500 render Y): full effective opacity.
        let low_far = fog.amount_at(eye, Vec3::new(4000.0, -500.0, 0.0));
        assert!((low_far - 0.8).abs() < 1e-4, "{low_far}");
        // Far away at midpoint height (-150): half opacity.
        let mid_far = fog.amount_at(eye, Vec3::new(4000.0, -150.0, 0.0));
        assert!((mid_far - 0.4).abs() < 1e-4, "{mid_far}");
        // Far away above end_height (200): zero fog.
        assert_eq!(fog.amount_at(eye, Vec3::new(4000.0, 500.0, 0.0)), 0.0);
    }

    #[test]
    fn moving_shadows_are_looked_for_around_their_casters_only() {
        let bounds = Aabb {
            min: [-3000.0, 0.0, -2000.0],
            max: [3000.0, 500.0, 2000.0],
        };
        let sun = Vec3::new(0.4, 0.8, 0.3).normalize();
        let (matrix, _) = sun_view(sun, bounds);
        let has = |cells: &[[u32; 4]; 8], at: Vec3| {
            let p = matrix.transform_point3(at);
            let cell = |uv: f32| (uv * 32.0) as usize;
            let (x, y) = (cell(p.x * 0.5 + 0.5), cell(0.5 - p.y * 0.5));
            cells[y / 4][y % 4] >> x & 1 == 1
        };
        let player = Vec3::new(500.0, 100.0, -300.0);
        let cells = shadow_cells(matrix, [player].into_iter());
        // Anywhere the shadow of a player falls: along the sun from every part of the body.
        for part in [Vec3::ZERO, Vec3::Y * 40.0, Vec3::X * 60.0, Vec3::Z * -60.0] {
            assert!(has(&cells, player + part - sun * 90.0));
        }
        assert!(!has(&cells, player + Vec3::X * 1500.0));
        let marked: u32 = cells.iter().flatten().map(|row| row.count_ones()).sum();
        assert!((1..=9).contains(&marked), "{marked}");
        assert_eq!(shadow_cells(matrix, std::iter::empty()), [[0; 4]; 8]);
    }

    #[test]
    fn shadow_dirty_tracker_skips_unchanged_frames() {
        let mut tracker = ShadowDirtyTracker::new();
        assert!(tracker.needs_update(11));
        assert_eq!(tracker.begin_frame(11), (true, true));
        // Unchanged map and dynamic casters: skip both static and dynamic passes.
        assert!(!tracker.needs_update(11));
        assert_eq!(tracker.begin_frame(11), (false, false));
        // Dynamic caster moved: skip static, redraw dynamic only.
        assert!(tracker.needs_update(22));
        assert_eq!(tracker.begin_frame(22), (false, true));
        assert!(!tracker.needs_update(22));
        assert_eq!(tracker.begin_frame(22), (false, false));
        // New map loaded: redraw static and dynamic.
        tracker.mark_map_changed();
        assert!(tracker.needs_update(22));
        assert_eq!(tracker.begin_frame(22), (true, true));
        assert!(!tracker.needs_update(22));
        assert_eq!(tracker.begin_frame(22), (false, false));
    }
}
