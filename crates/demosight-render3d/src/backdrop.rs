//! A small, blurred copy of what the window shows behind its panels.
//!
//! The pictures on screen are drawn at an eighth of their size into one small image of the
//! window, darkened the way the window darkens them, and blurred. A panel shows the part of
//! that image it lies over. It only reads finished pictures, so the 3D passes do not know
//! about it.

/// The small image is this many times smaller than the window.
const SHRINK: u32 = 8;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SATURATION: f32 = 1.25;

const SHADER: &str = r#"
struct Settings {
  // Window size in small pixels, blur radius in small pixels, saturation.
  window: vec4<f32>,
  // Height of the dark band at the top and at the bottom as a part of the window, whiteness.
  shade: vec4<f32>,
  // Blur direction in small pixels.
  step: vec4<f32>,
};
@group(0) @binding(0) var<uniform> settings: Settings;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
struct VsOut { @builtin(position) at: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
  let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
  var out: VsOut;
  out.at = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
  out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
  return out;
}

fn ramp(from_x: f32, from_a: f32, to_x: f32, to_a: f32, x: f32) -> f32 {
  return mix(from_a, to_a, clamp((x - from_x) / (to_x - from_x), 0.0, 1.0));
}

@fragment fn fs_shrink(in: VsOut) -> @location(0) vec4<f32> {
  let texel = 1.0 / vec2<f32>(textureDimensions(picture));
  let reach = fwidth(in.uv) / texel;
  var sum = vec3<f32>(0.0);
  for (var y = 0; y < 4; y++) {
    for (var x = 0; x < 4; x++) {
      let part = (vec2<f32>(f32(x), f32(y)) + 0.5) / 4.0 - 0.5;
      sum += textureSampleLevel(picture, smooth_sampler, in.uv + part * reach * texel, 0.0).rgb;
    }
  }
  var color = mix(sum / 16.0, vec3<f32>(1.0), settings.shade.z);
  let y = in.at.y / settings.window.y;
  if (settings.shade.x > 0.0) {
    let t = y / settings.shade.x;
    let dark = select(ramp(0.45, 0.44, 1.0, 0.0, t), ramp(0.0, 0.74, 0.45, 0.44, t), t < 0.45);
    color = mix(color, vec3<f32>(0.036), dark);
  }
  if (settings.shade.y > 0.0) {
    let t = 1.0 - (1.0 - y) / settings.shade.y;
    var dark = ramp(0.62, 0.66, 1.0, 0.82, t);
    if (t < 0.62) { dark = ramp(0.38, 0.40, 0.62, 0.66, t); }
    if (t < 0.38) { dark = ramp(0.0, 0.0, 0.38, 0.40, t); }
    color = mix(color, vec3<f32>(0.036), dark);
  }
  return vec4<f32>(color, 1.0);
}

@fragment fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
  let sigma = max(settings.window.z, 0.5);
  let reach = i32(ceil(sigma * 2.5));
  var sum = vec3<f32>(0.0);
  var weights = 0.0;
  for (var i = -reach; i <= reach; i++) {
    let weight = exp(-0.5 * f32(i * i) / (sigma * sigma));
    let uv = in.uv + settings.step.xy * f32(i) / settings.window.xy;
    sum += textureSampleLevel(picture, smooth_sampler, uv, 0.0).rgb * weight;
    weights += weight;
  }
  let color = sum / weights;
  let grey = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
  return vec4<f32>(mix(vec3<f32>(grey), color, settings.step.z), 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Settings {
    window: [f32; 4],
    shade: [f32; 4],
    step: [f32; 4],
}

/// One finished picture and where it is in the window, in physical pixels.
pub struct BackdropPicture<'a> {
    pub view: &'a wgpu::TextureView,
    /// Left, top, width, height.
    pub place: [f32; 4],
    /// 1 when the player is fully blinded.
    pub white: f32,
}

/// How the window darkens the pictures behind its panels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BackdropShade {
    /// Height of the dark bands in physical pixels; 0 for none.
    pub top: f32,
    pub bottom: f32,
}

struct Image {
    view: wgpu::TextureView,
    _texture: wgpu::Texture,
}

/// One small buffer holding `Settings` and the bind group that reads it. The buffer stays alive
/// as long as the bind group is kept, so both live in one place.
struct SettingsGroup {
    _buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// A picture's bind group, kept for as long as the same picture view is drawn again.
struct BoundPicture {
    picture: wgpu::TextureView,
    settings: SettingsGroup,
}

/// The bind groups the blur passes use. They only change when the small images are made anew.
struct BlurGroups {
    horizontal: SettingsGroup,
    vertical: SettingsGroup,
}

pub struct Backdrop {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    shrink: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    size: [u32; 2],
    images: Option<[Image; 2]>,
    /// One per picture last drawn, in the order the pictures come.
    bound: Vec<BoundPicture>,
    blur_groups: Option<BlurGroups>,
}

impl Backdrop {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[Some(FORMAT.into())],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("backdrop"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            shrink: pipeline("fs_shrink"),
            blur: pipeline("fs_blur"),
            device: device.clone(),
            queue: queue.clone(),
            layout,
            size: [0, 0],
            images: None,
            bound: Vec::new(),
            blur_groups: None,
        }
    }

    /// The blurred image, once something has been drawn.
    pub fn view(&self) -> Option<&wgpu::TextureView> {
        self.images.as_ref().map(|images| &images[0].view)
    }

    /// Draw the window's pictures and blur them by `blur` physical pixels. Returns true when the
    /// image was made anew, for example after the window changed size.
    pub fn draw(
        &mut self,
        window: [u32; 2],
        pictures: &[BackdropPicture],
        shade: BackdropShade,
        blur: f32,
    ) -> bool {
        let size = window.map(|side| side.div_ceil(SHRINK).max(4));
        let renewed = self.size != size || self.images.is_none();
        if renewed {
            self.images = Some([self.image(size), self.image(size)]);
            self.size = size;
            self.blur_groups = None;
        }
        let Some(images) = &self.images else {
            return false;
        };
        let small = 1.0 / SHRINK as f32;
        let height = window[1].max(1) as f32;
        let base = Settings {
            window: [size[0] as f32, size[1] as f32, blur * small, 0.0],
            shade: [shade.top / height, shade.bottom / height, 0.0, 0.0],
            step: [0.0; 4],
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("backdrop"),
            });
        // Each picture has its own settings because its whiteness differs; keep the buffer and
        // bind group of a picture whose view has not changed, and write only the new settings.
        self.bound.truncate(pictures.len());
        for (index, picture) in pictures.iter().enumerate() {
            let mut settings = base;
            settings.shade[2] = picture.white.clamp(0.0, 1.0);
            match self.bound.get_mut(index) {
                Some(bound) if bound.picture == *picture.view => {
                    self.queue.write_buffer(
                        &bound.settings._buffer,
                        0,
                        bytemuck::bytes_of(&settings),
                    );
                }
                _ => {
                    let group = self.settings_group(picture.view, settings);
                    if let Some(bound) = self.bound.get_mut(index) {
                        *bound = BoundPicture {
                            picture: picture.view.clone(),
                            settings: group,
                        };
                    } else {
                        self.bound.push(BoundPicture {
                            picture: picture.view.clone(),
                            settings: group,
                        });
                    }
                }
            }
        }
        {
            let mut pass = begin(&mut encoder, &images[0].view);
            pass.set_pipeline(&self.shrink);
            for (index, picture) in pictures.iter().enumerate() {
                let place = picture.place;
                let left = (place[0] * small).clamp(0.0, size[0] as f32);
                let top = (place[1] * small).clamp(0.0, size[1] as f32);
                let right = ((place[0] + place[2]) * small).clamp(left, size[0] as f32);
                let bottom = ((place[1] + place[3]) * small).clamp(top, size[1] as f32);
                if right - left < 1.0 || bottom - top < 1.0 {
                    continue;
                }
                pass.set_viewport(left, top, right - left, bottom - top, 0.0, 1.0);
                if let Some(bound) = self.bound.get(index) {
                    pass.set_bind_group(0, &bound.settings.group, &[]);
                }
                pass.draw(0..3, 0..1);
            }
        }
        if self.blur_groups.is_none() {
            let horizontal = self.settings_group(
                &images[0].view,
                Settings {
                    step: [1.0, 0.0, 1.0, 0.0],
                    ..base
                },
            );
            let vertical = self.settings_group(
                &images[1].view,
                Settings {
                    step: [0.0, 1.0, SATURATION, 0.0],
                    ..base
                },
            );
            self.blur_groups = Some(BlurGroups {
                horizontal,
                vertical,
            });
        }
        if let Some(groups) = &mut self.blur_groups {
            // The settings of the blur change with the window, blur and shading, while the
            // buffers and bind groups stay the same.
            for (group, step) in [
                (&mut groups.horizontal, [1.0, 0.0, 1.0, 0.0]),
                (&mut groups.vertical, [0.0, 1.0, SATURATION, 0.0]),
            ] {
                self.queue.write_buffer(
                    &group._buffer,
                    0,
                    bytemuck::bytes_of(&Settings { step, ..base }),
                );
            }
        }
        if let Some(groups) = &self.blur_groups {
            for (to, group) in [
                (1usize, &groups.horizontal.group),
                (0usize, &groups.vertical.group),
            ] {
                let mut pass = begin(&mut encoder, &images[to].view);
                pass.set_pipeline(&self.blur);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit(Some(encoder.finish()));
        renewed
    }

    fn image(&self, size: [u32; 2]) -> Image {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("backdrop"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Image {
            view: texture.create_view(&Default::default()),
            _texture: texture,
        }
    }

    fn settings_group(&self, picture: &wgpu::TextureView, settings: Settings) -> SettingsGroup {
        use wgpu::util::DeviceExt;
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("backdrop settings"),
                contents: bytemuck::bytes_of(&settings),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("backdrop"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(picture),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        SettingsGroup {
            _buffer: uniform,
            group,
        }
    }
}

fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("backdrop"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.043,
                    g: 0.043,
                    b: 0.047,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shader_is_valid() {
        let module = wgpu::naga::front::wgsl::parse_str(super::SHADER).expect("parses");
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("valid");
    }
}
