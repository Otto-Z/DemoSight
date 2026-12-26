//! What is seen where the map ends: its own sky, or plain daylight when it has none that can be
//! read.

use crate::lighting::uniform_entry;
use demosight_assets::sky::MapSky;
use wgpu::util::DeviceExt;

pub(crate) const SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32>, eye: vec4<f32>, light_dir: vec4<f32>, ambient: vec4<f32>, inv_view_proj: mat4x4<f32>, sun_view_proj: mat4x4<f32>, sun_color: vec4<f32> };
// Columns turn a direction of the view into one of the picture. The last one is 1 with a picture.
struct Sky { turn: mat4x4<f32> };
@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var picture: texture_cube<f32>;
@group(1) @binding(1) var picture_sampler: sampler;
@group(1) @binding(2) var<uniform> sky: Sky;
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) ndc: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
  let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - vec2<f32>(1.0);
  var out: VsOut;
  out.clip = vec4<f32>(corner, 1.0, 1.0);
  out.ndc = corner;
  return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let far = cam.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
  let view = normalize(far.xyz / far.w - cam.eye.xyz);
  let turned = (sky.turn * vec4<f32>(view, 0.0)).xyz;
  let seen = textureSampleLevel(picture, picture_sampler, turned, 0.0).rgb;
  // Clouds hide the sun of a map that has it turned off.
  let clear = any(cam.sun_color.rgb > vec3<f32>(0.0));
  let horizon = select(vec3<f32>(0.42, 0.45, 0.48), vec3<f32>(0.60, 0.72, 0.86), clear);
  let zenith = select(vec3<f32>(0.24, 0.26, 0.29), vec3<f32>(0.13, 0.32, 0.62), clear);
  let below = vec3<f32>(0.27, 0.28, 0.28);
  let above = mix(horizon, zenith, sqrt(clamp(view.y, 0.0, 1.0)));
  let plain = mix(above, below, smoothstep(0.0, 0.06, -view.y));
  return vec4<f32>(select(plain, seen, sky.turn[3].x > 0.5), 1.0);
}
"#;

const FACES: u32 = 6;

pub(crate) fn create_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sky layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::Cube,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            uniform_entry(2, wgpu::ShaderStages::FRAGMENT),
        ],
    })
}

/// The sky for the shader. One without a picture, or with a damaged one, is plain.
pub(crate) fn create_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sky: Option<&MapSky>,
) -> wgpu::BindGroup {
    let largest = device.limits().max_texture_dimension_2d;
    let sky = sky.filter(|sky| {
        let texels = u64::from(sky.side).pow(2) * u64::from(FACES);
        (1..=largest).contains(&sky.side) && sky.rgba.len() as u64 == texels * 4
    });
    let (side, pixels) = sky.map_or((1, &[0u8; FACES as usize * 4][..]), |sky| {
        (sky.side, &sky.rgba)
    });
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("sky"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: FACES,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        pixels,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("sky sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let turn = sky.map_or([[0.0; 4]; 4], |sky| turn_to_picture(sky.yaw_deg));
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("sky turn"),
        contents: bytemuck::bytes_of(&turn),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sky"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    })
}

/// Where in a picture turned by `yaw_deg` a direction of the view lies, as `Sky::turn`.
fn turn_to_picture(yaw_deg: f32) -> [[f32; 4]; 4] {
    let (sin, cos) = yaw_deg.to_radians().sin_cos();
    let mut turn = [[1.0; 4]; 4];
    for (axis, column) in turn.iter_mut().take(3).enumerate() {
        let mut view = [0.0; 3];
        view[axis] = 1.0;
        let [x, y, z] = demosight_domain::render_dir_to_world(view);
        *column = [x * cos + y * sin, y * cos - x * sin, z, 0.0];
    }
    turn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_sky_shows_its_east_where_the_yaw_points() {
        let turn = turn_to_picture(90.0);
        let seen = |world: [f32; 3]| -> [f32; 3] {
            let view = demosight_domain::world_dir_to_render(world);
            std::array::from_fn(|row| (0..3).map(|i| turn[i][row] * view[i]).sum())
        };
        for (looking, expected) in [
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
            ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]),
        ] {
            for (a, b) in seen(looking).into_iter().zip(expected) {
                assert!((a - b).abs() < 1e-6, "{looking:?}");
            }
        }
    }
}
