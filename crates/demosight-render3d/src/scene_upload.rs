//! Static scene geometry, material batch, lightmap/LPV, and agent model GPU uploads.

use crate::Render3d;
use crate::lighting;
use crate::materials::{self, Aabb, MapChunk, SceneGeometry};
use crate::pipelines::layer_values;
use crate::sky;
use crate::textures::{
    PreparedAgentModel, bc_format, create_albedo_sampler, create_material_bind_group,
    create_solid_texture, create_solid_texture_array, part_key, upload_prepared_mip_chain,
    upload_texture_with_mips,
};
use crate::types::{
    AgentModelResource, AgentSkinModel, GeometryBuffers, GpuMesh, MaterialBatchGpu, MaterialKey,
    SkinnedPartGpu, StaticPartGpu,
};
use crate::world;
use demosight_assets::resource::{MapSceneSummary, SceneMesh};
use demosight_assets::surface::{Blending, IN_RELIEF, Layer, Layers, Level};
use wgpu::util::DeviceExt;

impl Render3d {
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
}
