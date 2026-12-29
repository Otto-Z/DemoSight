//! Smoke clouds. A cloud fills the space it is thrown into: walls stop it, and what stands in it
//! or behind it is hidden as deep as the smoke in front of it is.

use demosight_domain::WorldPoint;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Cells along each side of the cube a cloud is kept in.
const SIDE: usize = 32;
const CELLS: usize = SIDE * SIDE * SIDE;
/// Edge of a cell, in units of the map.
const CELL: f32 = 16.0;
/// Half the width of a cloud on open ground. It is a little less high.
const RADIUS: f32 = 144.0;
const HEIGHT: f32 = 120.0;
/// Clouds that can be shown at the same time.
pub const MAX_SMOKES: usize = 16;
/// The farthest cell of a cloud, as kept in `SmokeShape::reach`; empty ones are 255.
const FARTHEST: f32 = 204.0;

/// Where the smoke of one grenade can go.
pub struct SmokeShape {
    /// The lowest corner of the cube.
    origin: WorldPoint,
    /// When the smoke gets to a cell, from 0 at the grenade to `FARTHEST` at the rim. X runs
    /// fastest, then Y, then Z.
    reach: Vec<u8>,
}

/// A cell the smoke gets to next, the nearest first.
struct Next {
    distance: f32,
    cell: usize,
}

impl PartialEq for Next {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Next {}
impl PartialOrd for Next {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Next {
    fn cmp(&self, other: &Self) -> Ordering {
        let nearer = other.distance.total_cmp(&self.distance);
        nearer.then(other.cell.cmp(&self.cell))
    }
}

/// The six ways out of a cell, two for each axis, as the step along that axis.
const WAYS: [(usize, isize); 6] = [(0, -1), (0, 1), (1, -1), (1, 1), (2, -1), (2, 1)];
const STRIDE: [usize; 3] = [1, SIDE, SIDE * SIDE];

fn step(cell: usize, (axis, by): (usize, isize)) -> Option<usize> {
    let at = cell / STRIDE[axis] % SIDE;
    at.checked_add_signed(by).filter(|next| *next < SIDE)?;
    cell.checked_add_signed(by * STRIDE[axis] as isize)
}

/// How far the smoke has come when it reaches a cell from its neighbours, the nearest of each
/// axis: the distance through the air, not along the edges of the cells.
fn arrival(neighbours: [f32; 3]) -> f32 {
    let mut known = [0, 1, 2].map(|axis| {
        let size = if axis == 2 {
            CELL * RADIUS / HEIGHT
        } else {
            CELL
        };
        (neighbours[axis], size)
    });
    known.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut distance = f32::INFINITY;
    // Solves the sum of ((distance - neighbour) / size)^2 = 1 for as many as were passed.
    let (mut a, mut b, mut c) = (0.0, 0.0, -1.0);
    for (from, size) in known {
        if from >= distance {
            break;
        }
        let weight = 1.0 / (size * size);
        a += weight;
        b += weight * from;
        c += weight * from * from;
        distance = (b + (b * b - a * c).max(0.0).sqrt()) / a;
    }
    distance
}

/// Gravity bias for downward (-Z) smoke propagation so clouds hug ledges and settle naturally
/// onto floors below without changing horizontal dome geometry.
const GRAVITY_DOWN_BIAS: f32 = 0.88;

impl SmokeShape {
    /// The cloud of a grenade that went off at `position`. `is_blocked` tells whether something
    /// solid lies between two points.
    pub fn new(
        position: WorldPoint,
        mut is_blocked: impl FnMut(WorldPoint, WorldPoint) -> bool,
    ) -> Self {
        // The grenade lies on the ground.
        let middle = position.offset(0.0, 0.0, CELL * 0.75);
        let shape = Self::spread(middle, &mut is_blocked);
        // One that seems shut in lies inside something the bullets of the map know, but which
        // is not there for smoke.
        shape.unwrap_or_else(|| {
            let floor = position.z;
            let below = |_, to: WorldPoint| to.z < floor;
            Self::spread(middle, &mut { below }).expect("open ground has room for a cloud")
        })
    }

    fn spread(
        middle: WorldPoint,
        is_blocked: &mut dyn FnMut(WorldPoint, WorldPoint) -> bool,
    ) -> Option<Self> {
        let half = SIDE / 2;
        let to_corner = -(half as f32 + 0.5) * CELL;
        let origin = middle.offset(to_corner, to_corner, to_corner);
        let center = |cell: usize| {
            let along = STRIDE.map(|stride| ((cell / stride % SIDE) as f32 + 0.5) * CELL);
            origin.offset(along[0], along[1], along[2])
        };
        // There is always the same amount of smoke. In a narrow place it goes farther.
        let dome = std::f32::consts::TAU / 3.0 * RADIUS * RADIUS * HEIGHT;
        let wanted = (dome / CELL.powi(3)) as usize;
        let start = half * (STRIDE[0] + STRIDE[1] + STRIDE[2]);
        let mut found = vec![f32::INFINITY; CELLS];
        let mut is_filled = vec![false; CELLS];
        // A bit for each way out of a cell that is known to be open.
        let mut open = vec![0u8; CELLS];
        let mut next = BinaryHeap::from([Next {
            distance: 0.0,
            cell: start,
        }]);
        found[start] = 0.0;
        let mut filled = Vec::with_capacity(wanted);
        while let Some(Next { cell, .. }) = next.pop() {
            if std::mem::replace(&mut is_filled[cell], true) {
                continue;
            }
            filled.push(cell);
            if filled.len() == wanted {
                break;
            }
            for (way, direction) in WAYS.into_iter().enumerate() {
                let Some(there) = step(cell, direction).filter(|there| !is_filled[*there]) else {
                    continue;
                };
                if is_blocked(center(cell), center(there)) {
                    continue;
                }
                // The way back is the other one of the same axis.
                open[there] |= 1 << (way ^ 1);
                let mut nearest = [f32::INFINITY; 3];
                for (back, direction) in WAYS.into_iter().enumerate() {
                    if open[there] & (1 << back) != 0
                        && let Some(from) = step(there, direction)
                    {
                        nearest[direction.0] = nearest[direction.0].min(found[from]);
                    }
                }
                let mut distance = arrival(nearest);
                // Moving straight down (-Z) from the cell above receives a slight gravity bias.
                if direction == (2, -1) {
                    distance *= GRAVITY_DOWN_BIAS;
                }
                if distance < found[there] {
                    found[there] = distance;
                    next.push(Next {
                        distance,
                        cell: there,
                    });
                }
            }
        }
        if filled.len() * 20 < wanted {
            return None;
        }
        let farthest = found[*filled.last()?].max(CELL);
        let mut reach = vec![u8::MAX; CELLS];
        for cell in filled {
            reach[cell] = (found[cell] / farthest * FARTHEST) as u8;
        }
        Some(Self { origin, reach })
    }

    /// Whether the full cloud covers `point`.
    pub fn contains(&self, point: WorldPoint) -> bool {
        let from = self.origin;
        let along = [point.x - from.x, point.y - from.y, point.z - from.z];
        let cells = along.map(|along| (along / CELL).floor());
        let is_inside = |cell: &f32| (0.0..SIDE as f32).contains(cell);
        cells.iter().all(is_inside)
            && self.reach[(0..3).map(|i| cells[i] as usize * STRIDE[i]).sum::<usize>()] != u8::MAX
    }
}

/// A cloud as it is at one moment.
#[derive(Clone)]
pub struct SmokeVisual {
    pub shape: Arc<SmokeShape>,
    /// How much of its room it has filled, from 0 to 1.
    pub grown: f32,
    /// How thick it is, from 0 to 1.
    pub density: f32,
    /// Its age in seconds, which moves the smoke in it.
    pub age: f32,
    /// Subtle side tint (T warm grey, CT cool blue-grey, neutral default).
    pub tint: [f32; 3],
    /// Optional HE grenade blast carve sphere in map space: `[x, y, z, radius]`.
    pub cut: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    origin: [f32; 3],
    grown: f32,
    density: f32,
    age: f32,
    slot: f32,
    _pad: f32,
    tint: [f32; 3],
    cut_radius: f32,
    cut_center: [f32; 3],
    _pad2: f32,
}

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];

const SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32>, inv_view_proj: mat4x4<f32>, sun_view_proj: mat4x4<f32>, sun_color: vec4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var scene_depth: DEPTH_TEXTURE;
@group(1) @binding(1) var clouds: texture_3d<f32>;
@group(1) @binding(2) var cloud_sampler: sampler;
const SIDE: f32 = 32.0;
const SIZE: f32 = 512.0;
const SLOTS: f32 = 16.0;
struct VsIn { @builtin(vertex_index) vertex: u32, @location(0) origin_grown: vec4<f32>, @location(1) density_age_slot: vec4<f32>, @location(2) tint_cut_r: vec4<f32>, @location(3) cut_pos: vec4<f32> };
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) @interpolate(flat) origin_grown: vec4<f32>, @location(2) @interpolate(flat) density_age_slot: vec4<f32>, @location(3) @interpolate(flat) tint_cut_r: vec4<f32>, @location(4) @interpolate(flat) cut_pos: vec4<f32> };
// The map has Z up, the picture Y.
fn to_map(p: vec3<f32>) -> vec3<f32> { return vec3<f32>(p.x, -p.z, p.y); }
fn to_view(p: vec3<f32>) -> vec3<f32> { return vec3<f32>(p.x, p.z, -p.y); }
// The smoke is worked out for one pixel of every four. Of each square it is now the one pixel, now
// the opposite one, so that neither side of an edge is left out.
fn seen_by(square: vec2<i32>, size: vec2<i32>) -> vec2<i32> {
  return min(square * 2 + ((square.x + square.y) & 1), size - 1);
}
@vertex fn vs_main(in: VsIn) -> VsOut {
  // Two triangles for each side of the cube.
  let side = in.vertex / 6u;
  let axis = side / 2u;
  let u = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0)[in.vertex % 6u];
  let v = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0)[in.vertex % 6u];
  let far = f32(side % 2u);
  var corner = vec3<f32>(far, select(1.0 - u, u, far > 0.5), v);
  if (axis == 1u) { corner = corner.zxy; }
  if (axis == 2u) { corner = corner.yzx; }
  let world = to_view(in.origin_grown.xyz + corner * SIZE);
  return VsOut(cam.view_proj * vec4<f32>(world, 1.0), world, in.origin_grown, in.density_age_slot, in.tint_cut_r, in.cut_pos);
}
fn hash(p: vec3<f32>) -> f32 {
  var q = fract(p * 0.1031);
  q += dot(q, q.zyx + 31.32);
  return fract((q.x + q.y) * q.z);
}
fn noise(p: vec3<f32>) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  let e = vec2<f32>(0.0, 1.0);
  let low = mix(mix(hash(i), hash(i + e.yxx), s.x), mix(hash(i + e.xyx), hash(i + e.yyx), s.x), s.y);
  let high = mix(mix(hash(i + e.xxy), hash(i + e.yxy), s.x), mix(hash(i + e.xyy), hash(i + e.yyy), s.x), s.y);
  return mix(low, high, s.z);
}
// Round lumps with creases between them, 0 to 1.
fn lumps(p: vec3<f32>) -> f32 { return 1.0 - abs(noise(p) * 2.0 - 1.0); }
// When the smoke gets to a point of the cube, 0 at the grenade and 1 outside the cloud.
fn reach(at: vec3<f32>, slot: f32) -> f32 {
  let rim = 0.5 / SIDE;
  let inside = clamp(at, vec3<f32>(rim), vec3<f32>(1.0 - rim));
  let where_in = vec3<f32>(inside.xy, (inside.z + slot) / SLOTS);
  return textureSampleLevel(clouds, cloud_sampler, where_in, 0.0).r;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let origin = in.origin_grown.xyz;
  let age = in.density_age_slot.y;
  let slot = in.density_age_slot.z;
  // The rim of the cloud is where `reach` is this much.
  let rim = in.origin_grown.w * 0.86;
  let size = vec2<i32>(textureDimensions(scene_depth));
  let pixel = seen_by(vec2<i32>(in.clip.xy), size);
  let depth = textureLoad(scene_depth, pixel, 0);
  let ndc = (vec2<f32>(pixel) + 0.5) / vec2<f32>(size) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
  let seen = cam.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
  let sight = seen.xyz / seen.w - cam.eye.xyz;
  let solid = length(sight);
  if (solid <= 1e-4) { discard; }
  let direction = to_map(sight / solid);
  let eye = to_map(cam.eye.xyz) - origin;
  let slope = 1.0 / select(direction, vec3<f32>(1e-6), abs(direction) < vec3<f32>(1e-6));
  let a = -eye * slope;
  let b = (vec3<f32>(SIZE) - eye) * slope;
  let nearest = min(a, b);
  let farthest = max(a, b);
  let enter = max(max(nearest.x, max(nearest.y, nearest.z)), 0.0);
  let leave = min(min(farthest.x, min(farthest.y, farthest.z)), solid);
  if (leave <= enter) { discard; }
  let steps = clamp(ceil((leave - enter) / 8.0), 1.0, 72.0);
  let length = (leave - enter) / steps;
  // Four neighbours start at a depth of their own, so that the steps do not show as rings and even
  // out when they are spread.
  let turn = vec2<i32>(in.clip.xy) & vec2<i32>(1);
  let shift = (f32((turn.x ^ turn.y) * 2 + turn.y) + 0.5) / 4.0;
  let to_sun = to_map(cam.light_dir.xyz) * 32.0 / SIZE;
  let sun_dir = to_map(cam.light_dir.xyz);
  let drift = vec3<f32>(0.28, 0.16, 0.42) * age;
  let tint = in.tint_cut_r.xyz;
  let cut_r = in.tint_cut_r.w;
  let cut_local = in.cut_pos.xyz - origin;
  var through = 1.0;
  var color = vec3<f32>(0.0);
  for (var i = 0.0; i < steps && through > 0.01; i += 1.0) {
    let p = eye + direction * (enter + (i + shift) * length);
    let at = p / SIZE;
    var here = reach(at, slot);
    let plain = here;
    var relief = 0.0;
    // Deep inside no detail is seen; carve billowing cauliflower puffs near the outer shell.
    if (here > rim - 0.46) {
      let large = lumps(p / 42.0 + drift * 0.45);
      let mid = lumps(p / 21.0 + drift * 0.85);
      let fine = noise(p / 10.5 + drift * 1.4);
      let detail = large * 0.52 + mid * 0.34 + fine * 0.14;
      // Where there is no smoke at all the detail must not make any.
      let room = clamp((1.0 - plain) * 12.0, 0.0, 1.0);
      here += (0.72 - detail) * 0.48 * room;
      // Two-tap self-shadow toward the sun for crisp CS2-like volumetric lobes.
      let shaded1 = lumps((p + sun_dir * 12.0) / 42.0 + drift * 0.45);
      let shaded2 = lumps((p + sun_dir * 26.0) / 42.0 + drift * 0.45);
      let shadow = (large - shaded1) * 0.65 + (large - shaded2) * 0.45;
      relief = (shadow + (detail - 0.56) * 0.85) * room;
    }
    var thick = (1.0 - smoothstep(rim - 0.09, rim + 0.015, here)) * in.density_age_slot.x;
    if (cut_r > 0.0) {
      let d_cut = distance(p, cut_local);
      thick *= smoothstep(cut_r * 0.72, cut_r, d_cut);
    }
    if (thick <= 0.0) { continue; }
    let stopped = through * (1.0 - exp(-thick * length * 0.068));
    // Lighter toward the sun with stronger crease AO for dense volumetric volume.
    let height_ao = clamp(0.68 + 0.38 * at.z, 0.60, 1.08);
    let light = clamp((reach(at + to_sun, slot) - plain) * 2.1 + relief + 0.46, 0.0, 1.0);
    let shade_col = vec3<f32>(0.15, 0.16, 0.18) * tint;
    let lit_col = vec3<f32>(0.68, 0.675, 0.66) * tint;
    color += stopped * mix(shade_col, lit_col, light) * height_ao;
    through -= stopped;
  }
  let cover = 1.0 - through;
  if (cover < 0.003) { discard; }
  // Nothing is seen through the last hundredth.
  let whole = min(cover * 1.011, 1.0);
  return vec4<f32>(color / cover * whole, whole);
}
"#;

/// Puts the smoke over the picture. Pixels take it from those near them that see as far.
const SPREAD_SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32>, inv_view_proj: mat4x4<f32>, sun_view_proj: mat4x4<f32>, sun_color: vec4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var scene_depth: DEPTH_TEXTURE;
@group(1) @binding(1) var smoke: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
  let at = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
  return vec4<f32>(at * 4.0 - 1.0, 0.0, 1.0);
}
fn seen_by(square: vec2<i32>, size: vec2<i32>) -> vec2<i32> {
  return min(square * 2 + ((square.x + square.y) & 1), size - 1);
}
fn far(pixel: vec2<i32>) -> f32 {
  let depth = textureLoad(scene_depth, pixel, 0);
  return 1.0 / max(cam.inv_view_proj[2].w * depth + cam.inv_view_proj[3].w, 1e-6);
}
@fragment fn fs_main(@builtin(position) clip: vec4<f32>) -> @location(0) vec4<f32> {
  let size = vec2<i32>(textureDimensions(scene_depth));
  let squares = vec2<i32>(textureDimensions(smoke));
  let pixel = vec2<i32>(clip.xy);
  var squares_near: array<vec2<i32>, 9>;
  var near: array<vec4<f32>, 9>;
  var any_smoke = 0.0;
  for (var i = 0; i < 9; i += 1) {
    let square = clamp(pixel / 2 + vec2<i32>(i % 3, i / 3) - 1, vec2<i32>(0), squares - 1);
    squares_near[i] = square;
    near[i] = textureLoad(smoke, square, 0);
    any_smoke += near[i].a;
  }
  if (any_smoke <= 0.0) { discard; }
  let here = far(pixel);
  var sum = vec4<f32>(0.0);
  var weights = 0.0;
  for (var i = 0; i < 9; i += 1) {
    let there = seen_by(squares_near[i], size);
    let off = vec2<f32>(there - pixel);
    let apart = abs(far(there) - here) / here;
    let weight = (exp(-0.65 * dot(off, off)) + 0.001) / (0.012 + apart);
    sum += near[i] * weight;
    weights += weight;
  }
  return sum / weights;
}
"#;

/// Half the size of a picture, for the smoke in it.
pub(crate) fn create_half(device: &wgpu::Device, size: [u32; 2]) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke at half size"),
        size: wgpu::Extent3d {
            width: size[0].div_ceil(2),
            height: size[1].div_ceil(2),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HALF_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

const HALF_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// What the smoke of a picture is drawn from and onto.
pub(crate) struct SmokeTargets<'a> {
    pub color: wgpu::RenderPassColorAttachment<'a>,
    /// What has been drawn so far, with 4 samples for each pixel if `msaa`.
    pub depth: &'a wgpu::TextureView,
    pub msaa: bool,
    /// From `create_half`.
    pub half: &'a wgpu::TextureView,
}

pub(crate) struct SmokeRenderer {
    layouts: [wgpu::BindGroupLayout; 2],
    pipelines: [wgpu::RenderPipeline; 2],
    spread_layouts: [wgpu::BindGroupLayout; 2],
    spread_pipelines: [wgpu::RenderPipeline; 2],
    clouds: wgpu::Texture,
    clouds_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    /// The clouds in the texture, each in its own slot.
    slots: [Option<Arc<SmokeShape>>; MAX_SMOKES],
    /// The middle of every cloud that is shown.
    shown: Vec<WorldPoint>,
    /// The two bind groups of each viewport: the one that draws the clouds into the half-size
    /// picture and the one that spreads them over the picture. Made once for the depth view and
    /// the half-size view they read, kept until either view is replaced.
    bound: Vec<Option<BoundSmoke>>,
}

struct BoundSmoke {
    depth: wgpu::TextureView,
    half: wgpu::TextureView,
    msaa: bool,
    scene: wgpu::BindGroup,
    spread: wgpu::BindGroup,
}

impl SmokeRenderer {
    pub(crate) fn new(device: &wgpu::Device, camera_layout: &wgpu::BindGroupLayout) -> Self {
        let layouts = [false, true].map(|multisampled| create_layout(device, multisampled));
        let vertices = [wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        }];
        // The far sides of the cubes are there also for an eye inside the cloud.
        let far_sides = Some(wgpu::Face::Front);
        let pipelines = [false, true].map(|multisampled| {
            let kind = Kind {
                shader: SHADER,
                vertices: &vertices,
                cull: far_sides,
                format: HALF_FORMAT,
                samples: 1,
            };
            let layout = &layouts[usize::from(multisampled)];
            create_pipeline(device, [camera_layout, layout], multisampled, kind)
        });
        let spread_layouts =
            [false, true].map(|multisampled| create_spread_layout(device, multisampled));
        let spread_pipelines = [false, true].map(|multisampled| {
            let kind = Kind {
                shader: SPREAD_SHADER,
                vertices: &[],
                cull: None,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                samples: if multisampled { 4 } else { 1 },
            };
            let layout = &spread_layouts[usize::from(multisampled)];
            create_pipeline(device, [camera_layout, layout], multisampled, kind)
        });
        let clouds = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke clouds"),
            size: wgpu::Extent3d {
                width: SIDE as u32,
                height: SIDE as u32,
                depth_or_array_layers: (SIDE * MAX_SMOKES) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        Self {
            layouts,
            pipelines,
            spread_layouts,
            spread_pipelines,
            clouds_view: clouds.create_view(&wgpu::TextureViewDescriptor::default()),
            clouds,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("smoke sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            instances: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke instances"),
                size: (MAX_SMOKES * std::mem::size_of::<Instance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            slots: Default::default(),
            shown: Vec::new(),
            bound: Vec::new(),
        }
    }

    pub(crate) fn upload(&mut self, queue: &wgpu::Queue, smokes: &[SmokeVisual]) {
        let smokes = &smokes[..smokes.len().min(MAX_SMOKES)];
        let is_same = |slot: &Option<Arc<SmokeShape>>, shape: &Arc<SmokeShape>| {
            slot.as_ref().is_some_and(|kept| Arc::ptr_eq(kept, shape))
        };
        for slot in &mut self.slots {
            if !smokes.iter().any(|smoke| is_same(slot, &smoke.shape)) {
                *slot = None;
            }
        }
        let mut instances = Vec::with_capacity(smokes.len());
        self.shown.clear();
        for smoke in smokes {
            let shape = &smoke.shape;
            let kept = self.slots.iter().position(|slot| is_same(slot, shape));
            let slot = kept.or_else(|| {
                let free = self.slots.iter().position(Option::is_none)?;
                self.slots[free] = Some(shape.clone());
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.clouds,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: (free * SIDE) as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &shape.reach,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(SIDE as u32),
                        rows_per_image: Some(SIDE as u32),
                    },
                    wgpu::Extent3d {
                        width: SIDE as u32,
                        height: SIDE as u32,
                        depth_or_array_layers: SIDE as u32,
                    },
                );
                Some(free)
            });
            let Some(slot) = slot else {
                continue;
            };
            instances.push(Instance {
                origin: [shape.origin.x, shape.origin.y, shape.origin.z],
                grown: smoke.grown.clamp(0.0, 1.0),
                density: smoke.density.clamp(0.0, 1.0),
                age: smoke.age,
                slot: slot as f32,
                _pad: 0.0,
                tint: smoke.tint,
                cut_radius: smoke.cut[3].max(0.0),
                cut_center: [smoke.cut[0], smoke.cut[1], smoke.cut[2]],
                _pad2: 0.0,
            });
            let half = SIDE as f32 * CELL / 2.0;
            self.shown.push(shape.origin.offset(half, half, half));
        }
        if !instances.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        targets: SmokeTargets<'_>,
        camera: (&wgpu::BindGroup, WorldPoint),
        viewport: usize,
    ) -> usize {
        let SmokeTargets {
            color,
            depth,
            msaa,
            half,
        } = targets;
        let which = usize::from(msaa);
        if self.bound.len() <= viewport {
            self.bound.resize_with(viewport + 1, || None);
        }
        let slot = &mut self.bound[viewport];
        let still_the_same = slot.as_ref().is_some_and(|bound| {
            bound.msaa == msaa && bound.depth == *depth && bound.half == *half
        });
        if !still_the_same {
            let scene = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("smoke"),
                layout: &self.layouts[which],
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&self.clouds_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            let spread = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("smoke over the picture"),
                layout: &self.spread_layouts[which],
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(half),
                    },
                ],
            });
            *slot = Some(BoundSmoke {
                depth: depth.clone(),
                half: half.clone(),
                msaa,
                scene,
                spread,
            });
        }
        let Some(bound) = slot.as_ref() else {
            return 0;
        };
        let (scene, spread) = (&bound.scene, &bound.spread);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("otto smoke pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: half,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let (camera, eye) = camera;
        pass.set_pipeline(&self.pipelines[which]);
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, scene, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        // The farthest first.
        let count = self.shown.len().min(MAX_SMOKES);
        let mut order = [0usize; MAX_SMOKES];
        for (i, slot) in order.iter_mut().take(count).enumerate() {
            *slot = i;
        }
        order[..count].sort_by(|a, b| {
            let distance = |index: usize| self.shown[index].distance(eye);
            distance(*b).total_cmp(&distance(*a))
        });
        for index in &order[..count] {
            let index = *index as u32;
            pass.draw(0..36, index..index + 1);
        }
        drop(pass);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("otto smoke over the picture"),
            color_attachments: &[Some(color)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.spread_pipelines[which]);
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, spread, &[]);
        pass.draw(0..3, 0..1);
        order.len() + 1
    }
}

fn create_layout(device: &wgpu::Device, multisampled: bool) -> wgpu::BindGroupLayout {
    let texture = |binding, sample_type, view_dimension, multisampled| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled,
        },
        count: None,
    };
    let filterable = wgpu::TextureSampleType::Float { filterable: true };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("smoke layout"),
        entries: &[
            texture(
                0,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2,
                multisampled,
            ),
            texture(1, filterable, wgpu::TextureViewDimension::D3, false),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_spread_layout(device: &wgpu::Device, multisampled: bool) -> wgpu::BindGroupLayout {
    let texture = |binding, sample_type, multisampled| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        },
        count: None,
    };
    let plain = wgpu::TextureSampleType::Float { filterable: false };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("smoke over the picture"),
        entries: &[
            texture(0, wgpu::TextureSampleType::Depth, multisampled),
            texture(1, plain, false),
        ],
    })
}

/// What the two pipelines differ in.
struct Kind<'a> {
    shader: &'a str,
    vertices: &'a [wgpu::VertexBufferLayout<'a>],
    cull: Option<wgpu::Face>,
    format: wgpu::TextureFormat,
    samples: u32,
}

/// `multisampled` is the depth that is read.
fn create_pipeline(
    device: &wgpu::Device,
    layouts: [&wgpu::BindGroupLayout; 2],
    multisampled: bool,
    kind: Kind<'_>,
) -> wgpu::RenderPipeline {
    let depth_texture = if multisampled {
        "texture_depth_multisampled_2d"
    } else {
        "texture_depth_2d"
    };
    let source = kind.shader.replace("DEPTH_TEXTURE", depth_texture);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("smoke shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("smoke pipeline layout"),
        bind_group_layouts: &layouts.map(Some),
        immediate_size: 0,
    });
    let buffers: Vec<_> = kind.vertices.iter().cloned().map(Some).collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("smoke"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &buffers,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: kind.format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: kind.cull,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: kind.samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: WorldPoint = WorldPoint::new(100.0, -50.0, 10.0);

    #[test]
    fn a_cloud_on_open_ground_is_a_dome() {
        let shape = SmokeShape::new(AT, |_, to| to.z < AT.z);
        for (x, y) in [(1.0, 0.0), (0.0, -1.0), (0.7, 0.7), (-0.7, 0.7)] {
            let at = |far: f32| AT.offset(x * far, y * far, 12.0);
            assert!(shape.contains(at(RADIUS - 24.0)), "{x} {y}");
            assert!(!shape.contains(at(RADIUS + 24.0)), "{x} {y}");
        }
        assert!(shape.contains(AT.offset(0.0, 0.0, HEIGHT - 20.0)));
        assert!(!shape.contains(AT.offset(0.0, 0.0, HEIGHT + 28.0)));
        assert!(!shape.contains(AT.offset(0.0, 0.0, -20.0)));
    }

    #[test]
    fn a_wall_stops_the_smoke_and_a_door_lets_it_through() {
        let wall = AT.x + 60.0;
        let crosses = |a: WorldPoint, b: WorldPoint| (a.x < wall) != (b.x < wall);
        let behind = AT.offset(90.0, 0.0, 12.0);
        let shut = SmokeShape::new(AT, |a, b| b.z < AT.z || crosses(a, b));
        assert!(!shut.contains(behind));
        assert!(shut.contains(AT.offset(40.0, 0.0, 12.0)));
        // What does not get past the wall goes elsewhere.
        assert!(shut.contains(AT.offset(-RADIUS - 8.0, 0.0, 12.0)));
        let has_door = SmokeShape::new(AT, |a, b| {
            b.z < AT.z || crosses(a, b) && (a.y - AT.y).abs() > 30.0
        });
        assert!(has_door.contains(behind));
        assert!(!has_door.contains(AT.offset(90.0, 110.0, 12.0)));
    }

    #[test]
    fn a_grenade_inside_something_still_makes_a_cloud() {
        let shape = SmokeShape::new(AT, |_, _| true);
        assert!(shape.contains(AT.offset(100.0, 0.0, 12.0)));
    }
}
