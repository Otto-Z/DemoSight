//! World WGSL shader, layer uniform packing, vertex layouts, and render pipeline builders.

use crate::effects::{self, EFFECT_SHADER};
use crate::lighting;
use crate::skinning::{self, SKINNED_SHADER, STATIC_ACTOR_SHADER};
use crate::sky;
use crate::types::{SkinnedVertex, Vertex};
use demosight_assets::surface::{Layer, SeamWay};

/// A layer as `SHADER` has it.
pub(crate) fn layer_values(layer: &Layer) -> [[f32; 4]; 7] {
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

pub(crate) struct PipelineSet {
    pub(crate) world_opaque: wgpu::RenderPipeline,
    pub(crate) world_layers: wgpu::RenderPipeline,
    pub(crate) world_layers_over: wgpu::RenderPipeline,
    pub(crate) world_mask: wgpu::RenderPipeline,
    pub(crate) world_blend: wgpu::RenderPipeline,
    pub(crate) world_modulate: wgpu::RenderPipeline,
    pub(crate) world_add: wgpu::RenderPipeline,
    pub(crate) skinned_opaque: wgpu::RenderPipeline,
    pub(crate) static_actor_opaque: wgpu::RenderPipeline,
    pub(crate) effect_opaque: wgpu::RenderPipeline,
    pub(crate) effect_transparent: wgpu::RenderPipeline,
    pub(crate) effect_line: wgpu::RenderPipeline,
    pub(crate) effect_decal: wgpu::RenderPipeline,
    pub(crate) outline: wgpu::RenderPipeline,
    pub(crate) sky: wgpu::RenderPipeline,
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

pub(crate) fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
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

pub(crate) fn create_pipelines(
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
