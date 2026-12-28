//! Texture, sampler, bind group, render target, viewport, and prepared agent model helpers.

use crate::camera::{Camera, CameraUniform};
use crate::glb::{AgentModel, parse_agent_glb, parse_agent_skin_glb};
use crate::lighting;
use crate::materials;
use crate::smoke;
use crate::types::{
    AgentSkinData, RenderStats, RenderTargets, RenderViewport, Vertex, ViewQuality,
};

pub(crate) struct PreparedTexture {
    pub(crate) uri: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) chain: Vec<(u32, u32, Vec<u8>)>,
}

pub(crate) struct PreparedStaticPart {
    pub(crate) material: String,
    pub(crate) normal: Option<String>,
    pub(crate) orm: Option<String>,
    pub(crate) vertices: Vec<Vertex>,
    pub(crate) indices: Vec<u32>,
}

/// CPU-decoded and mip-generated model data ready for quick GPU upload on the UI thread.
pub struct PreparedAgentModel {
    pub(crate) name: String,
    pub(crate) agent_model: Option<AgentModel>,
    pub(crate) textures: Vec<PreparedTexture>,
    pub(crate) static_parts: Vec<PreparedStaticPart>,
    pub(crate) skin: Option<AgentSkinData>,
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

pub(crate) fn part_key(material: &str, normal: &Option<String>, orm: &Option<String>) -> String {
    format!(
        "{}|{}|{}",
        material,
        normal.as_deref().unwrap_or(""),
        orm.as_deref().unwrap_or("")
    )
}

pub(crate) fn create_tex_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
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

pub(crate) fn create_layer_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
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
pub(crate) fn create_albedo_sampler(device: &wgpu::Device, clamps: [bool; 2]) -> wgpu::Sampler {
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

pub(crate) fn create_material_bind_group(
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

pub(crate) fn create_solid_texture(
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

pub(crate) fn color_attachment_for<'a>(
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

pub(crate) fn depth_attachment_for<'a>(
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

pub(crate) struct CameraResources<'a> {
    pub(crate) layout: &'a wgpu::BindGroupLayout,
    pub(crate) sun_shadow: &'a lighting::SunShadow,
    pub(crate) lightmap_view: &'a wgpu::TextureView,
    pub(crate) dir_lightmap_view: &'a wgpu::TextureView,
    pub(crate) direct_shadow_view: &'a wgpu::TextureView,
    pub(crate) lpv_irrad_view: &'a wgpu::TextureView,
    pub(crate) lpv_shadow_view: &'a wgpu::TextureView,
    pub(crate) lpv_volume_buffer: &'a wgpu::Buffer,
    pub(crate) lpv_grid_buffer: &'a wgpu::Buffer,
    pub(crate) lightmap_sampler: &'a wgpu::Sampler,
}

pub(crate) fn bc_format(format: demosight_assets::resource::LightmapFormat) -> wgpu::TextureFormat {
    use demosight_assets::resource::LightmapFormat as F;
    match format {
        F::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
        F::Bc4 => wgpu::TextureFormat::Bc4RUnorm,
        F::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
        F::Bc6h => wgpu::TextureFormat::Bc6hRgbUfloat,
        F::Bc7 => wgpu::TextureFormat::Bc7RgbaUnorm,
    }
}

pub(crate) fn create_solid_texture_array(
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

pub(crate) fn create_viewport(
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

pub(crate) fn create_targets(
    device: &wgpu::Device,
    size: [u32; 2],
    sample_count: u32,
) -> RenderTargets {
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

pub(crate) fn upload_prepared_mip_chain(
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
