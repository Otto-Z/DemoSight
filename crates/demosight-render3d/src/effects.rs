//! Instanced effect rendering shared by smoke, fire, projectiles and outline markers.

use crate::{EffectKind, Vertex};
use bytemuck::{Pod, Zeroable};

pub const MAX_EFFECT_INSTANCES: usize = 512;
pub const EFFECT_INSTANCE_BYTES: usize = std::mem::size_of::<EffectInstance>();

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct EffectInstance {
    pub center_render: [f32; 3],
    pub radius: f32,
    pub color: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectDraw {
    pub kind: EffectKind,
    pub stable_index: usize,
    pub instance: EffectInstance,
}

impl EffectDraw {
    pub fn from_visual(visual: &crate::EffectVisual, stable_index: usize) -> Self {
        let center_render = visual.position.to_render();
        Self {
            kind: visual.kind,
            stable_index,
            instance: EffectInstance {
                center_render,
                radius: visual.radius.max(0.0),
                color: visual.color,
            },
        }
    }
}

pub fn is_transparent_effect(kind: EffectKind, color: [f32; 4]) -> bool {
    matches!(
        kind,
        EffectKind::Smoke | EffectKind::Fire | EffectKind::Outline
    ) || color[3] < 1.0
}

pub fn kind_rank(kind: EffectKind) -> u8 {
    match kind {
        EffectKind::Smoke => 0,
        EffectKind::Fire => 1,
        EffectKind::Outline => 2,
        EffectKind::Grenade => 3,
        EffectKind::Bomb => 4,
        EffectKind::Event => 5,
    }
}

/// Unit sphere at the origin. The shared effect pipeline supplies the per-instance
/// centre/radius and tint, so this mesh is uploaded only once during initialization.
pub fn unit_sphere_mesh(segs: usize, rings: usize) -> (Vec<Vertex>, Vec<u32>) {
    let segs = segs.max(3);
    let rings = rings.max(2);
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for r in 0..=rings {
        let phi = r as f32 / rings as f32 * std::f32::consts::PI;
        for s in 0..=segs {
            let theta = s as f32 / segs as f32 * std::f32::consts::TAU;
            let n = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
            v.push(Vertex {
                position: n,
                normal: n,
                uv: [s as f32 / segs as f32, r as f32 / rings as f32],
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
    }
    let row = segs + 1;
    for r in 0..rings {
        for s in 0..segs {
            let a = (r * row + s) as u32;
            let b = a + 1;
            let d = a + row as u32;
            let e = d + 1;
            idx.extend_from_slice(&[a, d, b, b, d, e]);
        }
    }
    (v, idx)
}

pub fn effect_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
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
        ],
    }
}

pub fn effect_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<EffectInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 12,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 6,
            },
        ],
    }
}

pub const EFFECT_SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
struct VsIn {
  @location(0) pos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) color: vec4<f32>,
  @location(4) center: vec3<f32>,
  @location(5) radius: f32,
  @location(6) tint: vec4<f32>,
};
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) color: vec4<f32> };
@vertex fn vs_main(in: VsIn) -> VsOut {
  var out: VsOut;
  let world = in.center + in.pos * in.radius;
  out.world = world;
  out.normal = in.normal;
  out.color = in.color * in.tint;
  out.clip = cam.view_proj * vec4<f32>(world, 1.0);
  return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let n = normalize(in.normal);
  let l = normalize(cam.light_dir.xyz);
  let ndl = max(dot(n, l), 0.0);
  let hemi = mix(0.30, 0.72, clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
  let lit = clamp(hemi + ndl * 0.35, 0.0, 1.0);
  return vec4<f32>(in.color.rgb * lit + cam.ambient.rgb, in.color.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_sphere_is_at_origin_with_unit_radius_and_valid_indices() {
        let (v, idx) = unit_sphere_mesh(8, 6);
        assert!(!v.is_empty());
        assert!(idx.iter().all(|&i| (i as usize) < v.len()));
        assert_eq!(idx.len() % 3, 0);
        for vert in &v {
            let len = (vert.position[0] * vert.position[0]
                + vert.position[1] * vert.position[1]
                + vert.position[2] * vert.position[2])
                .sqrt();
            assert!((len - 1.0).abs() < 1e-4);
        }
        assert!(v.iter().all(|vert| vert.position != [0.0, 0.0, 0.0]));
    }

    #[test]
    fn transparent_classification_covers_smoke_fire_outline_and_alpha() {
        assert!(is_transparent_effect(EffectKind::Smoke, [1.0; 4]));
        assert!(is_transparent_effect(EffectKind::Fire, [1.0; 4]));
        assert!(is_transparent_effect(EffectKind::Outline, [1.0; 4]));
        assert!(is_transparent_effect(
            EffectKind::Bomb,
            [1.0, 1.0, 1.0, 0.8]
        ));
        assert!(!is_transparent_effect(EffectKind::Grenade, [1.0; 4]));
        assert!(!is_transparent_effect(EffectKind::Bomb, [1.0; 4]));
    }
}

/// Fixed-capacity world-space line/trail primitive (render-space endpoints).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct EffectLine {
    pub start: [f32; 3],
    pub width: f32,
    pub end: [f32; 3],
    pub _pad0: f32,
    pub color: [f32; 4],
}

pub const MAX_EFFECT_LINES: usize = 4096;
pub const EFFECT_LINE_BYTES: usize = std::mem::size_of::<EffectLine>();

/// Fixed-capacity oriented quad decal (center + two in-plane axes, half size).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct EffectDecal {
    pub center: [f32; 3],
    pub half_size: f32,
    pub axis_u: [f32; 3],
    pub _pad0: f32,
    pub axis_v: [f32; 3],
    pub alpha: f32,
    pub color: [f32; 3],
    pub _pad1: f32,
}

pub const MAX_EFFECT_DECALS: usize = 2048;
pub const EFFECT_DECAL_BYTES: usize = std::mem::size_of::<EffectDecal>();

pub fn line_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: EFFECT_LINE_BYTES as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 16,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 28,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 4,
            },
        ],
    }
}

pub fn decal_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: EFFECT_DECAL_BYTES as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 16,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 28,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 32,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 44,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 48,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 60,
                shader_location: 7,
            },
        ],
    }
}

/// Six-vertex unit quad as two triangles for line/decal pipeline.
pub fn unit_quad_vertices() -> Vec<Vertex> {
    vec![
        Vertex {
            position: [0.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [1.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [1.0, 0.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [1.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [1.0, 1.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [0.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [1.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [1.0, 1.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [0.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 1.0],
            color: [1.0; 4],
        },
    ]
}

pub const LINE_SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
struct VsIn {
  @location(0) start: vec3<f32>,
  @location(1) width: f32,
  @location(2) end: vec3<f32>,
  @location(3) pad0: f32,
  @location(4) color: vec4<f32>,
};
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) color: vec4<f32>, @location(1) on_line: vec3<f32>, @location(2) aside: f32, @location(3) @interpolate(flat) width: f32 };
@vertex fn vs_main(@builtin(vertex_index) vi: u32, in: VsIn) -> VsOut {
  // Two triangles: how far along the line, and on which side of it.
  let corners = array<vec2<f32>, 6>(vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0));
  let t = corners[vi].x;
  let side = corners[vi].y;
  let along = in.end - in.start;
  let from_start = cam.eye.xyz - in.start;
  let from_end = cam.eye.xyz - in.end;
  // One's own shots and throws start at the eye, where no direction to it can be told.
  let to_eye = select(from_end, from_start, dot(from_start, from_start) > dot(from_end, from_end));
  let across = cross(along, to_eye);
  let size = length(across);
  let side_vec = select(vec3<f32>(0.0), across / max(size, 1e-6), size > 1e-3 * length(along));
  let center = mix(in.start, in.end, t);
  let aside = (side - 0.5) * in.width;
  var out: VsOut;
  out.clip = cam.view_proj * vec4<f32>(center + side_vec * aside, 1.0);
  out.color = in.color;
  out.on_line = center;
  out.aside = aside;
  out.width = in.width;
  return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  // Where a line passes close by it stays a line instead of covering the picture. Only here is
  // it known how close: both of its ends can be far away.
  let widest = distance(cam.eye.xyz, in.on_line) * 0.004;
  let aside = abs(in.aside);
  let edge = max(fwidth(in.aside), 1e-5);
  let cover = clamp((widest * 0.5 - aside) / edge + 0.5, 0.0, 1.0);
  return vec4<f32>(in.color.rgb, in.color.a * select(1.0, cover, widest < in.width));
}
"#;

pub const DECAL_SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
struct VsIn {
  @location(0) center: vec3<f32>,
  @location(1) half_size: f32,
  @location(2) axis_u: vec3<f32>,
  @location(3) pad0: f32,
  @location(4) axis_v: vec3<f32>,
  @location(5) alpha: f32,
  @location(6) color: vec3<f32>,
  @location(7) pad1: f32,
};
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) color: vec4<f32> };
@vertex fn vs_main(@builtin(vertex_index) vi: u32, in: VsIn) -> VsOut {
  let corners = array<vec2<f32>, 6>(vec2<f32>(-1.0,-1.0), vec2<f32>(1.0,-1.0), vec2<f32>(1.0,1.0), vec2<f32>(-1.0,-1.0), vec2<f32>(1.0,1.0), vec2<f32>(-1.0,1.0));
  let c = corners[vi];
  let p = in.center + in.axis_u * c.x * in.half_size + in.axis_v * c.y * in.half_size;
  var out: VsOut;
  out.clip = cam.view_proj * vec4<f32>(p, 1.0);
  out.uv = c;
  out.color = vec4<f32>(in.color, in.alpha);
  return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let r = length(in.uv);
  // The hole, and around it what has come off the wall.
  let hole = 1.0 - smoothstep(0.3, 0.42, r);
  let chipped = 0.35 * (1.0 - smoothstep(0.45, 1.0, r));
  return vec4<f32>(in.color.rgb, in.color.a * max(hole, chipped));
}
"#;
/// Outline pass pipeline state (always-on-top silhouette; no depth write).
pub const OUTLINE_PIPELINE_STATE: crate::passes::PipelineState = crate::passes::PipelineState {
    label: "outline",
    alpha_blend: true,
    depth_write: false,
    depth_compare: "Always",
};

/// GPU-ready oriented quad for one bullet-hole decal, constructed by the caller
/// from a Hammer-space point/normal (axes must already be render-space unit vectors).
pub fn effect_decal_from_world(
    center_world: [f32; 3],
    normal_world: [f32; 3],
    half_size: f32,
    color: [f32; 3],
    alpha: f32,
) -> EffectDecal {
    use demosight_domain::world_dir_to_render;
    let center =
        demosight_domain::WorldPoint::new(center_world[0], center_world[1], center_world[2])
            .to_render();
    let n = world_dir_to_render(normal_world);
    let nlen = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    let n = [n[0] / nlen, n[1] / nlen, n[2] / nlen];
    let up = if n[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let mut u = [
        up[1] * n[2] - up[2] * n[1],
        up[2] * n[0] - up[0] * n[2],
        up[0] * n[1] - up[1] * n[0],
    ];
    let ulen = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt().max(1e-6);
    u = [u[0] / ulen, u[1] / ulen, u[2] / ulen];
    let v = [
        n[1] * u[2] - n[2] * u[1],
        n[2] * u[0] - n[0] * u[2],
        n[0] * u[1] - n[1] * u[0],
    ];
    EffectDecal {
        center: [
            center[0] + n[0] * 0.25,
            center[1] + n[1] * 0.25,
            center[2] + n[2] * 0.25,
        ],
        half_size: half_size.max(0.0),
        axis_u: u,
        _pad0: 0.0,
        axis_v: v,
        alpha: alpha.clamp(0.0, 1.0),
        color,
        _pad1: 0.0,
    }
}

/// Convert two Hammer-space endpoints into one render-space line instance.
pub fn effect_line_from_world(
    start: [f32; 3],
    end: [f32; 3],
    width: f32,
    color: [f32; 4],
) -> EffectLine {
    let a = demosight_domain::WorldPoint::new(start[0], start[1], start[2]).to_render();
    let b = demosight_domain::WorldPoint::new(end[0], end[1], end[2]).to_render();
    EffectLine {
        start: a,
        width: width.max(0.0),
        end: b,
        _pad0: 0.0,
        color,
    }
}

#[cfg(test)]
mod b4_tests {
    use super::*;

    #[test]
    fn line_and_decal_layouts_use_documented_strides() {
        assert_eq!(EFFECT_LINE_BYTES, 48);
        assert_eq!(EFFECT_DECAL_BYTES, 64);
        let ll = line_vertex_layout();
        assert_eq!(ll.array_stride, 48);
        assert_eq!(ll.attributes.len(), 5);
        let dl = decal_vertex_layout();
        assert_eq!(dl.array_stride, 64);
        assert_eq!(dl.attributes.len(), 8);
    }

    #[test]
    fn world_line_and_decal_helpers_use_domain_coordinates() {
        let line = effect_line_from_world([1.0, 2.0, 3.0], [4.0, 5.0, 6.0], 2.0, [1.0; 4]);
        assert_eq!(
            line.start,
            demosight_domain::WorldPoint::new(1.0, 2.0, 3.0).to_render()
        );
        assert_eq!(
            line.end,
            demosight_domain::WorldPoint::new(4.0, 5.0, 6.0).to_render()
        );
        let decal = effect_decal_from_world(
            [10.0, 20.0, 30.0],
            [0.0, 0.0, 1.0],
            3.0,
            [0.8, 0.7, 0.6],
            0.9,
        );
        assert!(decal.half_size == 3.0 && decal.alpha == 0.9);
        assert!(decal.axis_u.iter().all(|v| v.is_finite()));
        assert!(decal.axis_v.iter().all(|v| v.is_finite()));
        assert_eq!(OUTLINE_PIPELINE_STATE.depth_compare, "Always");
        let outline_state = OUTLINE_PIPELINE_STATE;
        assert!(!outline_state.depth_write);
        assert!(outline_state.alpha_blend);
    }
}
