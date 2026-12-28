//! Native wgpu 3D renderer. Renders into an offscreen texture that the egui UI displays
//! through a registered native texture. All scene input comes from demosight-domain/demosight-assets.

pub(crate) use demosight_assets::resource::MaterialAlpha;
use demosight_domain::Team;
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub mod backdrop;
pub mod camera;
pub mod effects;
pub mod flames;
mod frame_render;
pub mod glb;
pub mod hud;
pub mod lighting;
pub mod materials;
pub mod passes;
mod pipelines;
pub mod raycast;
pub use raycast::{Aabb as RayAabb, Bvh, BvhNode, Ray, RayHit};
mod scene_upload;
pub mod scope;
pub mod skinning;
mod sky;
pub mod smoke;
mod textures;
mod types;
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
pub(crate) use pipelines::{PipelineSet, vertex_buffer_layout};
pub use skinning::{
    ACTOR_SLOT_PAYLOAD_BYTES, ACTOR_TINT_BYTES, ACTOR_TINT_OFFSET, GpuBoneMatrix, MAX_ACTORS,
    MAX_BONES, SKIN_MATRIX_BYTES, SKINNED_SHADER, STATIC_ACTOR_SHADER,
};
use textures::{
    CameraResources, create_albedo_sampler, create_layer_layout, create_material_bind_group,
    create_solid_texture, create_solid_texture_array, create_targets, create_tex_layout,
    create_viewport,
};
pub use textures::{PreparedAgentModel, upload_texture_with_mips};
pub use types::{
    ActorVisual, AgentModelResource, AgentSkinData, AgentSkinModel, EffectKind, EffectLevel,
    EffectVisual, FIVE_VIEW_COUNT, FrameTimeStats, GpuMesh, GpuStats, MaterialBatchGpu,
    PerfSnapshot, Render3dConfig, RenderStats, RenderViewport, SkinnedPartCpu, SkinnedPartGpu,
    SkinnedVertex, StaticPartGpu, Vertex, ViewModelVisual, ViewQuality, WeaponVisual,
    WorldItemKind, WorldItemVisual,
};
use types::{Hands, SkinnedDraw, StaticActorDraw, StaticModelDraw, arrow_mesh, capsule_mesh};
pub(crate) use types::{transform_dir, transform_point};
pub struct Render3d {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub size: [u32; 2],
    pub color_view: wgpu::TextureView,
    pub(crate) msaa_4x: bool,
    pub(crate) sample_count: u32,
    pub(crate) pipelines_1x: PipelineSet,
    pub(crate) pipelines_4x: PipelineSet,
    pub(crate) viewports: Vec<RenderViewport>,
    pub camera: Camera,
    pub(crate) meshes: Vec<GpuMesh>,
    pub(crate) tex_layout: wgpu::BindGroupLayout,
    pub(crate) layer_layout: wgpu::BindGroupLayout,
    pub(crate) skin_bind_group: wgpu::BindGroup,
    pub(crate) palette_buffer: wgpu::Buffer,
    pub(crate) palette_stride: u64,
    pub(crate) palette_scratch: Vec<u8>,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) default_bind_group: wgpu::BindGroup,
    pub(crate) white_view: wgpu::TextureView,
    pub(crate) flat_normal_view: wgpu::TextureView,
    pub(crate) default_orm_view: wgpu::TextureView,
    /// Tells the shader to look for roughness and metalness in the normal texture.
    pub(crate) relief_orm_view: wgpu::TextureView,
    pub(crate) sun: lighting::Sun,
    pub(crate) fog: lighting::Fog,
    pub(crate) camera_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) lightmap_view: wgpu::TextureView,
    pub(crate) dir_lightmap_view: wgpu::TextureView,
    pub(crate) direct_shadow_view: wgpu::TextureView,
    pub(crate) lpv_irrad_view: wgpu::TextureView,
    pub(crate) lpv_shadow_view: wgpu::TextureView,
    pub(crate) lpv_volume_buffer: wgpu::Buffer,
    pub(crate) lpv_grid_buffer: wgpu::Buffer,
    pub(crate) lpv_grid_min: [f32; 4],
    pub(crate) lpv_grid_inv_size: [f32; 4],
    pub(crate) lpv_volume_count: u32,
    pub(crate) lpv_irrad_depth: u32,
    pub(crate) lpv_dlshd_depth: u32,
    pub(crate) direct_shadows_gamma20: bool,
    pub(crate) lightmap_sampler: wgpu::Sampler,
    pub(crate) lightmap_enabled: bool,
    pub(crate) lightmap_scale: f32,
    pub(crate) lightmap_gpu_bytes: usize,
    pub(crate) dir_lightmap_gpu_bytes: usize,
    pub(crate) direct_shadow_gpu_bytes: usize,
    pub(crate) lpv_gpu_bytes: usize,
    pub(crate) lightmap_uv_gpu_bytes: usize,
    pub(crate) sky: wgpu::BindGroup,
    pub(crate) sky_layout: wgpu::BindGroupLayout,
    pub(crate) smoke: smoke::SmokeRenderer,
    pub(crate) sun_shadow: lighting::SunShadow,
    pub(crate) dynamic_shadow_hashes: [u64; 4],
    /// What the hashes are about stands here, in render space.
    pub(crate) dynamic_shadow_spots: [Vec<glam::Vec3>; 4],
    pub(crate) shadow_cells: [[u32; 4]; 8],
    pub(crate) agent_model_generation: u64,
    pub(crate) material_batches: Vec<MaterialBatchGpu>,
    pub(crate) backdrop_batches: Vec<MaterialBatchGpu>,
    pub(crate) effect_sphere_vb: wgpu::Buffer,
    pub(crate) effect_sphere_ib: wgpu::Buffer,
    pub(crate) effect_sphere_index_count: u32,
    pub(crate) effect_sphere_triangles: usize,
    pub(crate) effect_instance_buffer: wgpu::Buffer,
    pub(crate) effect_draws: Vec<EffectDraw>,
    pub(crate) effect_instances_scratch: Vec<EffectInstance>,
    pub(crate) outline_slots: Vec<(usize, Team)>,
    pub(crate) effect_line_buffer: wgpu::Buffer,
    pub(crate) flames: flames::FlameRenderer,
    pub(crate) effect_decal_buffer: wgpu::Buffer,
    pub(crate) effect_lines: Vec<EffectLine>,
    pub(crate) effect_decals: Vec<EffectDecal>,
    pub(crate) effect_opaque_count: usize,
    pub(crate) fallback_capsule_vb: wgpu::Buffer,
    pub(crate) fallback_capsule_ib: wgpu::Buffer,
    pub(crate) fallback_capsule_index_count: u32,
    pub(crate) fallback_capsule_triangles: usize,
    pub(crate) fallback_arrow_vb: wgpu::Buffer,
    pub(crate) fallback_arrow_ib: wgpu::Buffer,
    pub(crate) fallback_arrow_index_count: u32,
    pub(crate) fallback_arrow_triangles: usize,
    pub(crate) skinned_draws: Vec<SkinnedDraw>,
    pub(crate) static_actor_draws: Vec<StaticActorDraw>,
    pub(crate) weapon_draws: Vec<StaticModelDraw>,
    pub(crate) world_item_draws: Vec<StaticModelDraw>,
    /// What the player of each view holds.
    pub(crate) hands: [Hands; FIVE_VIEW_COUNT],
    pub(crate) weapon_instances: Vec<WeaponVisual>,
    pub(crate) world_item_instances: Vec<WorldItemVisual>,
    pub(crate) agent_models: std::collections::HashMap<String, AgentModelResource>,
    pub(crate) agent_model: Option<AgentModel>,
    pub(crate) agent_bind_group: Option<wgpu::BindGroup>,
    pub(crate) agent_bind_groups: std::collections::HashMap<String, wgpu::BindGroup>,
    pub(crate) agent_static_parts_gpu: Vec<StaticPartGpu>,
    pub stats: RenderStats,
    pub(crate) frame_buffer_creations: u32,
    pub scene_loaded: bool,
    pub map_name: String,
    pub clear_color: wgpu::Color,
    pub triangle_offset: usize,
    pub triangle_limit: usize,
    pub stretch_4_3: bool,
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
        let pipelines_1x = pipelines::create_pipelines(
            device,
            1,
            &camera_bind_group_layout,
            &tex_layout,
            &layer_layout,
            &skin_layout,
            &sky_layout,
        );
        let pipelines_4x = pipelines::create_pipelines(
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

    pub(crate) fn alloc_buffer_init(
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
}

#[cfg(test)]
mod tests;
