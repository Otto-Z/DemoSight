//! Fire on the ground: each flame is a few tongues that face the camera, and the light it throws
//! on what is around it. They fade out towards whatever stands behind them, so that walls and
//! steps do not cut them off.

use demosight_domain::WorldPoint;

/// Of sixteen molotovs at once.
pub const MAX_FLAMES: usize = 256;
/// The light comes first, then four tongues, of two triangles each.
const LIGHT_VERTICES: std::ops::Range<u32> = 0..6;
const TONGUE_VERTICES: std::ops::Range<u32> = 6..30;
/// Lights what is there in its own colour, up to twice as bright, and the alpha darkens it.
const LIGHTING: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// One place that burns, at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlameVisual {
    pub position: WorldPoint,
    /// How far it has flared up, from 0 to 1.
    pub strength: f32,
    /// Keeps flames from moving alike.
    pub seed: f32,
    pub seconds: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FlameInstance {
    base: [f32; 3],
    strength: f32,
    seed: f32,
    seconds: f32,
}

impl From<&FlameVisual> for FlameInstance {
    fn from(flame: &FlameVisual) -> Self {
        Self {
            base: flame.position.to_render(),
            strength: flame.strength.clamp(0.0, 1.0),
            seed: flame.seed,
            seconds: flame.seconds,
        }
    }
}

const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2];

pub(crate) struct FlameRenderer {
    layouts: [wgpu::BindGroupLayout; 2],
    /// The one for the light and the one for the tongues, without and with multisampling.
    pipelines: [[wgpu::RenderPipeline; 2]; 2],
    instances: wgpu::Buffer,
    count: u32,
    /// The bind group of each viewport, made once for the depth view it reads and kept until
    /// that view is replaced (a resize, a change of multisampling or a new set of targets).
    bound: Vec<Option<BoundFlame>>,
}

struct BoundFlame {
    depth: wgpu::TextureView,
    msaa: bool,
    scene: wgpu::BindGroup,
}

impl FlameRenderer {
    pub(crate) fn new(device: &wgpu::Device, camera_layout: &wgpu::BindGroupLayout) -> Self {
        let layouts = [false, true].map(|multisampled| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("flame layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                }],
            })
        });
        let pipelines = [1, 4].map(|samples| {
            let layout = &layouts[usize::from(samples > 1)];
            create_pipelines(device, camera_layout, layout, samples)
        });
        Self {
            layouts,
            pipelines,
            instances: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("flame instances"),
                size: (MAX_FLAMES * std::mem::size_of::<FlameInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            count: 0,
            bound: Vec::new(),
        }
    }

    pub(crate) fn upload(&mut self, queue: &wgpu::Queue, burning: &[FlameVisual]) {
        let instances = burning.iter().take(MAX_FLAMES).map(FlameInstance::from);
        let instances: Vec<FlameInstance> = instances.collect();
        self.count = instances.len() as u32;
        if !instances.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// `depth` is what has been drawn so far, with 4 samples for each pixel if `msaa`.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        color: wgpu::RenderPassColorAttachment<'_>,
        depth: &wgpu::TextureView,
        msaa: bool,
        camera: (&wgpu::BindGroup, usize),
    ) {
        let (camera, viewport) = camera;
        let which = usize::from(msaa);
        if self.bound.len() <= viewport {
            self.bound.resize_with(viewport + 1, || None);
        }
        let slot = &mut self.bound[viewport];
        let still_the_same = slot
            .as_ref()
            .is_some_and(|bound| bound.msaa == msaa && bound.depth == *depth);
        if !still_the_same {
            let scene = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("flames"),
                layout: &self.layouts[which],
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                }],
            });
            *slot = Some(BoundFlame {
                depth: depth.clone(),
                msaa,
                scene,
            });
        }
        let Some(bound) = slot.as_ref() else {
            return;
        };
        let scene = &bound.scene;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("otto flame pass"),
            color_attachments: &[Some(color)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, scene, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        let [light, tongues] = &self.pipelines[which];
        pass.set_pipeline(light);
        pass.draw(LIGHT_VERTICES, 0..self.count);
        pass.set_pipeline(tongues);
        pass.draw(TONGUE_VERTICES, 0..self.count);
    }
}

fn create_pipelines(
    device: &wgpu::Device,
    camera_layout: &wgpu::BindGroupLayout,
    flame_layout: &wgpu::BindGroupLayout,
    samples: u32,
) -> [wgpu::RenderPipeline; 2] {
    let depth_texture = if samples > 1 {
        "texture_depth_multisampled_2d"
    } else {
        "texture_depth_2d"
    };
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("flame shader"),
        source: wgpu::ShaderSource::Wgsl(SHADER.replace("DEPTH_TEXTURE", depth_texture).into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("flame pipeline layout"),
        bind_group_layouts: &[Some(camera_layout), Some(flame_layout)],
        immediate_size: 0,
    });
    // The colour of a tongue is added, and its alpha hides some of what is behind.
    let blends = [LIGHTING, wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING];
    blends.map(|blend| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("flames"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<FlameInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRIBUTES,
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    })
}

const SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32>, inv_view_proj: mat4x4<f32>, sun_view_proj: mat4x4<f32>, sun_color: vec4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var scene_depth: DEPTH_TEXTURE;
struct VsIn { @builtin(vertex_index) vertex: u32, @location(0) base_strength: vec4<f32>, @location(1) seed_seconds: vec2<f32> };
// `at` is -1 to 1 across a tongue and 0 to 1 up it; `own` is its seed, the seconds and the strength.
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) at: vec2<f32>, @location(1) @interpolate(flat) own: vec3<f32>, @location(2) @interpolate(flat) base_is_light: vec4<f32>, @location(3) world: vec3<f32> };
// How far the light goes.
const LIT: f32 = 75.0;
fn hash(p: vec2<f32>) -> f32 {
  var q = fract(vec3<f32>(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}
// In whole numbers: next to each other, two cells must agree on their corners to the last bit,
// which `hash` does not promise so late in a match.
fn corner(p: vec2<i32>) -> f32 {
  let q = bitcast<vec2<u32>>(p) * vec2<u32>(1597334673u, 3812015801u);
  return f32(((q.x ^ q.y) * 1597334673u) >> 8u) / 16777215.0;
}
fn noise(p: vec2<f32>) -> f32 {
  let i = vec2<i32>(floor(p));
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  let e = vec2<i32>(0, 1);
  return mix(mix(corner(i), corner(i + e.yx), s.x), mix(corner(i + e.xy), corner(i + e.yy), s.x), s.y);
}
@vertex fn vs_main(in: VsIn) -> VsOut {
  let quad = in.vertex / 6u;
  let u = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0)[in.vertex % 6u];
  let v = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0)[in.vertex % 6u];
  let base = in.base_strength.xyz;
  let strength = in.base_strength.w;
  let own = vec3<f32>(in.seed_seconds.x + f32(quad) * 7.3, in.seed_seconds.y, strength);
  if (quad == 0u) {
    // All that the light may reach, or the whole picture for an eye within it.
    let at = vec2<f32>(u, v * 2.0 - 1.0);
    let sight = base - cam.eye.xyz;
    let far = length(sight);
    var clip = vec4<f32>(at, 0.0, 1.0);
    if (far > LIT * 1.3) {
      let right = normalize(cross(sight, vec3<f32>(0.013, 1.0, 0.007)));
      let up = normalize(cross(right, sight));
      let reach = LIT * far / sqrt(far * far - LIT * LIT);
      clip = cam.view_proj * vec4<f32>(base + (right * at.x + up * at.y) * reach, 1.0);
    }
    return VsOut(clip, at, own, vec4<f32>(base, 1.0), base);
  }
  let angle = hash(vec2<f32>(own.x, 3.0)) * 6.2832;
  let away = 5.0 + 20.0 * hash(vec2<f32>(own.x, 5.0));
  let foot = base + vec3<f32>(cos(angle) * away, -3.0, sin(angle) * away);
  let sight = normalize(foot + vec3<f32>(0.0, 20.0, 0.0) - cam.eye.xyz);
  // Upright, but leaning over for those who look down on it.
  let raw_up = vec3<f32>(0.013, 1.0, 0.007) - sight * sight.y * 0.8;
  let up = normalize(raw_up);
  let raw_right = cross(sight, up);
  let right_len = length(raw_right);
  let right = select(vec3<f32>(1.0, 0.0, 0.0), raw_right / right_len, right_len > 1e-5);
  let height = (42.0 + 32.0 * hash(vec2<f32>(own.x, 9.0))) * (0.25 + 0.75 * strength);
  let half_width = 20.0 + 9.0 * hash(vec2<f32>(own.x, 11.0));
  let world = foot + right * u * half_width + up * v * height;
  return VsOut(cam.view_proj * vec4<f32>(world, 1.0), vec2<f32>(u, v), own, vec4<f32>(base, 0.0), world);
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let own = in.own.x;
  let time = in.own.y;
  let strength = in.own.z;
  let depth = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
  let ndc = in.clip.xy / vec2<f32>(textureDimensions(scene_depth)) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
  let behind = cam.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
  let solid = behind.xyz / behind.w;
  if (in.base_is_light.w > 0.5) {
    let r = distance(solid, in.base_is_light.xyz + vec3<f32>(0.0, 6.0, 0.0)) / LIT;
    if (depth >= 1.0 || r >= 1.0) { discard; }
    let flicker = 0.8 + 0.2 * noise(vec2<f32>(time * 7.0, own));
    let light = pow(1.0 - r, 2.0) * strength * flicker;
    let soot = (1.0 - smoothstep(0.15, 0.45, r + 0.12 * noise(solid.xz * 0.21))) * strength;
    return vec4<f32>(vec3<f32>(1.0, 0.33, 0.06) * light, soot * 0.35);
  }
  let far = distance(in.world, cam.eye.xyz);
  let room = distance(solid, cam.eye.xyz) - far;
  // Softly where it meets something, and before the eye of someone who stands in it.
  let clear = clamp(room / 11.0, 0.0, 1.0) * smoothstep(8.0, 40.0, far);
  if (clear <= 0.0) { discard; }
  let y = clamp(in.at.y, 0.0, 1.0);
  // The whole of it streams upwards, the finer the faster.
  let coarse = noise(vec2<f32>(in.at.x * 1.4 + own * 5.1, y * 2.0 - time * 2.6 + own));
  let fine = noise(vec2<f32>(in.at.x * 3.7 - own * 2.3, y * 4.5 - time * 4.6));
  let x = in.at.x + (coarse - 0.5) * 1.3 * y;
  let width = 0.72 * pow(max(1.0 - y, 0.0), 0.75) * (0.55 + 0.45 * smoothstep(0.0, 0.25, y));
  let inside = width - abs(x) + (fine - 0.5) * 0.42 + (coarse - 0.5) * 0.25;
  let edges = smoothstep(0.0, 0.10, y) * (1.0 - smoothstep(0.75, 1.0, y)) * (1.0 - smoothstep(0.8, 1.0, abs(in.at.x)));
  let body = smoothstep(0.0, 0.4, inside) * edges * min(strength * 2.0, 1.0) * clear;
  if (!(body >= 0.004)) { discard; }
  let heat = clamp(body * (1.25 - y * 0.95), 0.0, 1.0);
  let red = mix(vec3<f32>(0.32, 0.02, 0.0), vec3<f32>(0.95, 0.22, 0.02), smoothstep(0.0, 0.5, heat));
  let color = mix(red, vec3<f32>(1.0, 0.72, 0.24), smoothstep(0.45, 1.0, heat));
  return vec4<f32>(color * body * 0.85, body * 0.6);
}
"#;
