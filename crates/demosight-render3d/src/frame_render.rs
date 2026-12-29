//! Per-frame dynamic uploads (actors, weapons, items, viewmodels, effects), shadow updates,
//! camera uniform sync, and multi-viewport render passes.

use crate::Render3d;
use crate::camera::{
    Camera, CameraUniform, FOLLOW_DEFAULT_PITCH_DEG, FOLLOW_DEFAULT_YAW_DEG,
    cs2_horizontal_fov_to_vertical_rad, projection_aspect_for,
};
use crate::effects::{self, EFFECT_INSTANCE_BYTES, EffectDecal, EffectLine, MAX_EFFECT_INSTANCES};
use crate::flames;
use crate::lighting;
use crate::materials::Frustum;
use crate::passes::plan_frame;
use crate::skinning::{self, MAX_ACTORS, SKIN_MATRIX_BYTES};
use crate::smoke;
use crate::textures::{color_attachment_for, depth_attachment_for};
use crate::types::{
    ActorVisual, EffectLevel, EffectVisual, FIVE_VIEW_COUNT, RenderStats, SkinnedDraw,
    StaticActorDraw, StaticModelDraw, StaticPartGpu, ViewModelVisual, WeaponVisual, WorldItemKind,
    WorldItemVisual,
};
use crate::world::{self, Stage, Tally};
use demosight_domain::{Team, ViewAngles, WorldPoint};

impl Render3d {
    fn actor_tint(color: [f32; 4], alive: bool) -> [f32; 4] {
        let tint = |ch: f32| (ch * 0.30 + 0.70).clamp(0.0, 1.0);
        if alive {
            [tint(color[0]), tint(color[1]), tint(color[2]), 1.0]
        } else {
            [
                tint(color[0]) * 0.45,
                tint(color[1]) * 0.45,
                tint(color[2]) * 0.45,
                0.8,
            ]
        }
    }

    /// The players to show through walls: their slots of the preceding actor upload, and their
    /// teams. Call it after `upload_skinned_actors`.
    pub fn upload_outline_actors(&mut self, outline_slots: &[(usize, Team)]) {
        self.outline_slots.clear();
        for &(slot, team) in outline_slots {
            let known = self.outline_slots.iter().any(|&(other, _)| other == slot);
            if slot < self.skinned_draws.len() && !known {
                self.outline_slots.push((slot, team));
            }
        }
    }

    fn hash_shadow_bytes(hash: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *hash ^= u64::from(b);
            *hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }

    /// Upload only the bone palette (94 x 3x4 matrices + tint) for each visible actor.
    pub fn upload_skinned_actors(
        &mut self,
        actors: &[ActorVisual],
        palettes: &[Option<Vec<[[f32; 4]; 3]>>],
    ) {
        self.skinned_draws.clear();
        // Placeholder actors from before the models were loaded must not stay on screen.
        self.static_actor_draws.clear();
        self.dynamic_shadow_hashes[1] = 0;
        self.dynamic_shadow_spots[0].clear();
        self.dynamic_shadow_spots[1].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        if self.agent_models.is_empty() {
            self.dynamic_shadow_hashes[0] = shadow_hash;
            self.stats.actors = 0;
            return;
        }
        let mut visible = 0usize;
        for (i, a) in actors.iter().enumerate() {
            if a.is_local || !a.alive {
                continue;
            }
            let Some(pal) = palettes.get(i).and_then(|p| p.as_ref()) else {
                continue;
            };
            let Some(resource) = self
                .agent_models
                .get(&a.model_id)
                .filter(|resource| !resource.skinned_parts_gpu.is_empty())
            else {
                continue;
            };
            let slot = self.skinned_draws.len();
            if slot >= MAX_ACTORS {
                break;
            }
            let tint = Self::actor_tint(a.color, true);
            let payload = skinning::pack_skin_slot(
                &mut self.palette_scratch,
                pal,
                a.position,
                a.yaw_deg,
                tint,
            );
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, a.model_id.as_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..SKIN_MATRIX_BYTES]);
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            self.dynamic_shadow_spots[0].push(shadow_spot(a.position));
            self.skinned_draws.push(SkinnedDraw {
                slot,
                player: a.animation_id.split('|').next().unwrap_or("").to_string(),
                model_id: a.model_id.clone(),
            });
            self.stats.palette_uploads += 1;
            self.stats.palette_bytes_uploaded += payload as u64;
            self.stats.skinned_draws += resource.skinned_parts_gpu.len();
            visible += 1;
        }
        self.dynamic_shadow_hashes[0] = shadow_hash;
        self.stats.actors = visible;
    }

    /// Fallback/static actor path: writes only per-actor transforms into the persistent
    /// palette buffer. No vertex/index buffer is created during playback.
    pub fn upload_actors(&mut self, actors: &[ActorVisual]) {
        self.skinned_draws.clear();
        self.outline_slots.clear();
        self.dynamic_shadow_hashes[0] = 0;
        self.dynamic_shadow_spots[0].clear();
        self.static_actor_draws.clear();
        self.dynamic_shadow_spots[1].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        let mut visible = 0usize;
        for a in actors {
            if a.is_local {
                continue;
            }
            let slot = self.static_actor_draws.len();
            if slot >= MAX_ACTORS {
                break;
            }
            let tint = Self::actor_tint(a.color, a.alive);
            let payload = skinning::pack_static_actor_slot(
                &mut self.palette_scratch,
                a.position,
                a.yaw_deg,
                tint,
            );
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            let dedicated = self
                .agent_models
                .get(&a.model_id)
                .filter(|resource| !resource.static_parts_gpu.is_empty())
                .map(|_| a.model_id.clone());
            let default =
                (!self.agent_static_parts_gpu.is_empty()).then(|| "__default__".to_string());
            let (model_id, fallback) = if let Some(id) = dedicated {
                (Some(id), false)
            } else if let Some(id) = default {
                (Some(id), false)
            } else {
                (None, true)
            };
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            if let Some(id) = &model_id {
                Self::hash_shadow_bytes(&mut shadow_hash, id.as_bytes());
            }
            Self::hash_shadow_bytes(&mut shadow_hash, &[u8::from(fallback)]);
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..48]);
            self.dynamic_shadow_spots[1].push(shadow_spot(a.position));
            self.static_actor_draws.push(StaticActorDraw {
                slot,
                model_id,
                fallback,
            });
            self.stats.palette_uploads += 1;
            self.stats.palette_bytes_uploaded += payload as u64;
            if a.alive {
                visible += 1;
            }
        }
        self.dynamic_shadow_hashes[1] = shadow_hash;
        self.stats.actors = visible;
    }

    /// Upload world-attached weapons. Reuses the persistent palette buffer and existing
    /// static model draw path, so steady-state uploads never allocate GPU buffers.
    pub fn upload_weapon_instances(&mut self, weapons: &[WeaponVisual]) {
        let count = weapons.len().min(MAX_ACTORS);
        self.weapon_instances.clear();
        self.weapon_instances.extend_from_slice(&weapons[..count]);
        self.weapon_draws.clear();
        self.dynamic_shadow_spots[2].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        for (index, weapon) in self.weapon_instances.iter().enumerate() {
            let slot = skinning::WEAPON_SLOT_BASE + index;
            let payload = skinning::pack_transform_slot(
                &mut self.palette_scratch,
                skinning::attached_transform(
                    skinning::gltf_actor_transform(weapon.position, weapon.yaw_deg),
                    weapon.attachment,
                ),
                [1.0, 1.0, 1.0, 1.0],
            );
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, weapon.model_id.as_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..48]);
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            self.dynamic_shadow_spots[2].push(shadow_spot(weapon.position));
            self.weapon_draws.push(StaticModelDraw {
                slot,
                model_id: weapon.model_id.clone(),
                owner: Some(weapon.owner.clone()),
            });
        }
        self.dynamic_shadow_hashes[2] = shadow_hash;
        self.stats.weapon_draws = self.weapon_draws.len();
        self.stats.weapon_instances_uploaded = self.weapon_draws.len();
    }

    /// Upload ground/dropped weapons and C4. `estimated` items still render with a team/
    /// diagnostic tint but are counted separately so callers do not mistake them as exact.
    pub fn upload_world_items(&mut self, items: &[WorldItemVisual]) {
        let count = items.len().min(MAX_ACTORS);
        self.world_item_instances.clear();
        self.world_item_instances.extend_from_slice(&items[..count]);
        self.world_item_draws.clear();
        self.dynamic_shadow_spots[3].clear();
        let mut shadow_hash = 0xcbf2_9ce4_8422_2325u64;
        for (index, item) in self.world_item_instances.iter().enumerate() {
            let slot = skinning::WORLD_ITEM_SLOT_BASE + index;
            let tint = if item.estimated {
                [0.9, 0.7, 0.25, 1.0]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            };
            let transform = match (item.kind, item.angles) {
                (_, Some(angles)) => skinning::loose_transform(item.position, angles),
                (WorldItemKind::Weapon, None) => {
                    skinning::dropped_weapon_transform(item.position, item.yaw_deg)
                }
                (WorldItemKind::C4, None) => {
                    skinning::actor_render_transform(item.position, item.yaw_deg)
                }
            };
            let payload = skinning::pack_transform_slot(&mut self.palette_scratch, transform, tint);
            Self::hash_shadow_bytes(&mut shadow_hash, &(slot as u64).to_le_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, item.model_id.as_bytes());
            Self::hash_shadow_bytes(&mut shadow_hash, &self.palette_scratch[..48]);
            let offset = slot as u64 * self.palette_stride;
            self.queue.write_buffer(
                &self.palette_buffer,
                offset,
                &self.palette_scratch[..payload],
            );
            self.dynamic_shadow_spots[3].push(shadow_spot(item.position));
            self.world_item_draws.push(StaticModelDraw {
                slot,
                model_id: item.model_id.clone(),
                owner: None,
            });
        }
        self.dynamic_shadow_hashes[3] = shadow_hash;
        self.stats.world_item_draws = self.world_item_draws.len();
        self.stats.world_item_instances_uploaded = self.world_item_draws.len();
    }

    /// Upload the gun and the arms seen in each view, by the index of the view. Views without any
    /// show none.
    pub fn upload_viewmodels(&mut self, held: &[Option<ViewModelVisual>]) {
        self.hands = Default::default();
        for (view, held) in held.iter().take(FIVE_VIEW_COUNT).enumerate() {
            let Some(held) = held else {
                continue;
            };
            let hands = &mut self.hands[view];
            let eye = skinning::first_person_transform(held.eye, held.view);
            let eye = skinning::hold_viewmodel(eye, held.offset, held.is_left_handed);
            hands.fov_rad = cs2_horizontal_fov_to_vertical_rad(held.fov_deg);
            let tint = [1.0, 1.0, 1.0, 1.0];
            let mut slot = skinning::VIEWMODEL_SLOT_BASE + 2 * view;
            let mut upload = |payload: usize, scratch: &[u8]| {
                let offset = slot as u64 * self.palette_stride;
                self.queue
                    .write_buffer(&self.palette_buffer, offset, &scratch[..payload]);
                slot += 1;
                slot - 1
            };
            let is_skinned = self
                .agent_models
                .get(&held.weapon_model_id)
                .is_some_and(|resource| !resource.skinned_parts_gpu.is_empty());
            let scratch = &mut self.palette_scratch;
            let weapon = (&held.weapon_model_id, held.weapon_palette.as_ref());
            let arms = held.arms.as_ref().map(|(id, palette)| (id, Some(palette)));
            for (model_id, palette) in std::iter::once(weapon).chain(arms) {
                let palette = palette.filter(|_| *model_id != held.weapon_model_id || is_skinned);
                let (payload, draws) = match palette {
                    Some(palette) => (
                        skinning::pack_palette_slot(scratch, palette, eye, tint),
                        &mut hands.skinned,
                    ),
                    None => {
                        let at = skinning::attached_transform(eye, held.attachment);
                        (
                            skinning::pack_transform_slot(scratch, at, tint),
                            &mut hands.rigid,
                        )
                    }
                };
                draws.push(StaticModelDraw {
                    slot: upload(payload, scratch),
                    model_id: model_id.clone(),
                    owner: None,
                });
            }
        }
        let weapons = held.iter().flatten().count();
        self.stats.viewmodel_draws = weapons;
        self.stats.viewmodel_instances_uploaded = weapons;
    }

    /// Upload fixed-capacity line/trail instances. The GPU buffer is allocated once
    /// in `new`; playback only writes within its existing capacity.
    /// All that burns at this moment, in place of what was given before.
    pub fn upload_flames(&mut self, burning: &[flames::FlameVisual]) {
        self.flames.upload(&self.queue, burning);
    }

    pub fn upload_effect_lines(&mut self, lines: &[EffectLine]) {
        let n = lines.len().min(effects::MAX_EFFECT_LINES);
        self.effect_lines.clear();
        self.effect_lines.extend_from_slice(&lines[..n]);
        if n > 0 {
            self.queue.write_buffer(
                &self.effect_line_buffer,
                0,
                bytemuck::cast_slice(&self.effect_lines),
            );
        }
        self.stats.effect_lines_uploaded = n;
    }

    /// The smoke clouds of this frame, `smoke::MAX_SMOKES` of them at most.
    pub fn upload_smokes(&mut self, smokes: &[smoke::SmokeVisual]) {
        self.smoke.upload(&self.queue, smokes);
    }

    /// Upload fixed-capacity oriented quad decals for bullet holes.
    pub fn upload_effect_decals(&mut self, decals: &[EffectDecal]) {
        let n = decals.len().min(effects::MAX_EFFECT_DECALS);
        self.effect_decals.clear();
        self.effect_decals.extend_from_slice(&decals[..n]);
        if n > 0 {
            self.queue.write_buffer(
                &self.effect_decal_buffer,
                0,
                bytemuck::cast_slice(&self.effect_decals),
            );
        }
        self.stats.effect_decals_uploaded = n;
    }
    pub fn upload_effects(&mut self, effects: &[EffectVisual]) {
        let eye = self.camera.current_pose().eye;
        let limit = effects.len().min(MAX_EFFECT_INSTANCES);
        let plan = plan_frame(&effects[..limit], eye);
        self.effect_draws.clear();
        self.effect_draws.extend(plan.opaque_effects);
        self.effect_opaque_count = self.effect_draws.len();
        self.effect_draws.extend(plan.transparent_effects);
        self.effect_instances_scratch.clear();
        self.effect_instances_scratch
            .extend(self.effect_draws.iter().map(|draw| draw.instance));
        let instance_count = self.effect_instances_scratch.len();
        if instance_count > 0 {
            self.queue.write_buffer(
                &self.effect_instance_buffer,
                0,
                bytemuck::cast_slice(&self.effect_instances_scratch),
            );
        }
        self.stats.effect_instances_uploaded = instance_count;
        self.stats.effect_instance_bytes_uploaded +=
            (instance_count * EFFECT_INSTANCE_BYTES) as u64;
        self.stats.effects = instance_count;
    }

    pub fn update_camera_uniform_for(&mut self, view_index: usize, aspect: f32) {
        let Some(viewport) = self.viewports.get_mut(view_index) else {
            return;
        };
        let mut camera = if view_index == 0 {
            self.camera.clone()
        } else {
            viewport.camera.clone()
        };
        let vp = camera.view_proj(aspect);
        let eye = camera.eye();
        let light = self.sun.direction;
        let sun = self.sun.color;
        let e = eye.to_render();
        let (fog_color, fog_distance, fog_height) = self.fog.uniforms();
        let uniform = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            eye: [e[0], e[1], e[2], 1.0],
            light_dir: [light.x, light.y, light.z, self.sun_shadow.texel],
            ambient: [0.0; 4],
            inv_view_proj: vp.inverse().to_cols_array_2d(),
            sun_view_proj: self.sun_shadow.matrix.to_cols_array_2d(),
            sun_color: [sun.x, sun.y, sun.z, 0.0],
            fog_color,
            fog_distance,
            fog_height,
            lightmap_params: [
                if self.lightmap_enabled && self.lightmap_gpu_bytes > 0 {
                    1.0
                } else {
                    0.0
                },
                self.lightmap_scale,
                if self.lightmap_enabled && self.dir_lightmap_gpu_bytes > 0 {
                    1.0
                } else {
                    0.0
                },
                if self.direct_shadows_gamma20 {
                    1.0
                } else {
                    0.0
                },
            ],
            sun_shadow_mask: if self.lightmap_enabled
                && (self.direct_shadow_gpu_bytes > 0 || self.lpv_dlshd_depth > 0)
            {
                self.sun.baked_shadow_mask
            } else {
                [0.0; 4]
            },
            lpv_params: if self.lightmap_enabled && self.lpv_volume_count > 0 {
                [
                    1.0,
                    self.lpv_volume_count as f32,
                    self.lpv_irrad_depth as f32,
                    self.lpv_dlshd_depth as f32,
                ]
            } else {
                [0.0; 4]
            },
            lpv_grid_min: self.lpv_grid_min,
            lpv_grid_inv_size: self.lpv_grid_inv_size,
            shadow_cells: self.shadow_cells,
        };
        self.queue
            .write_buffer(&viewport.camera_buffer, 0, bytemuck::bytes_of(&uniform));
        if let Some(held) = self.hands.get(view_index).filter(|h| h.is_seen()) {
            let vp = camera.view_proj_with(aspect, held.fov_rad);
            let hands = CameraUniform {
                view_proj: vp.to_cols_array_2d(),
                // First-person arms/gun are right in front of the eye and should not be fogged.
                fog_color: [fog_color[0], fog_color[1], fog_color[2], 0.0],
                // Keep lightmap_params.y (scale) so LPV sampling still scales irradiance properly.
                lightmap_params: [0.0, self.lightmap_scale, 0.0, 0.0],
                ..uniform
            };
            self.queue
                .write_buffer(&viewport.hands_buffer, 0, bytemuck::bytes_of(&hands));
        }
        if !self.backdrop_batches.is_empty() {
            let vp = world::backdrop_view(&camera, aspect);
            let uniform = world::backdrop_uniform(&uniform, vp);
            self.queue
                .write_buffer(&viewport.backdrop_buffer, 0, bytemuck::bytes_of(&uniform));
        }
    }

    fn render_view(&mut self, encoder: &mut wgpu::CommandEncoder, view_index: usize) {
        if view_index >= self.viewports.len() {
            return;
        }
        if view_index == 0 {
            self.viewports[0].camera = self.camera.clone();
        }
        let (size, aspect, quality) = {
            let viewport = &self.viewports[view_index];
            (
                viewport.size,
                projection_aspect_for(viewport.size, self.stretch_4_3),
                viewport.quality,
            )
        };
        self.update_camera_uniform_for(view_index, aspect);
        let camera = self.viewports[view_index].camera.clone();
        let vp = camera.view_proj(aspect);
        let frustum = Frustum::from_view_proj(vp);
        let camera_bind_group = &self.viewports[view_index].camera_bind_group;
        let targets = &self.viewports[view_index].targets;
        let sample_count = if quality.msaa { 4 } else { 1 };
        let pipelines = if sample_count == 4 {
            &self.pipelines_4x
        } else {
            &self.pipelines_1x
        };
        let effects = quality.effects;
        let mut stats = RenderStats::default();
        let mut tally = Tally::new(self.triangle_limit);
        let has_backdrop = !self.backdrop_batches.is_empty();
        if has_backdrop {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("otto backdrop pass"),
                color_attachments: &[Some(color_attachment_for(
                    targets,
                    wgpu::LoadOp::Clear(self.clear_color),
                ))],
                depth_stencil_attachment: Some(depth_attachment_for(
                    targets,
                    wgpu::LoadOp::Clear(1.0),
                )),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let frustum = Frustum::from_view_proj(world::backdrop_view(&camera, aspect));
            let batches = &self.backdrop_batches;
            pass.set_bind_group(0, &self.viewports[view_index].backdrop_bind_group, &[]);
            world::draw(
                &mut pass,
                pipelines,
                batches,
                Stage::Solid,
                &frustum,
                &mut tally,
            );
            pass.set_pipeline(&pipelines.sky);
            pass.set_bind_group(1, &self.sky, &[]);
            pass.draw(0..3, 0..1);
            world::draw(
                &mut pass,
                pipelines,
                batches,
                Stage::Over,
                &frustum,
                &mut tally,
            );
        }
        {
            // The map goes over its backdrop, however far away that is.
            let behind = if has_backdrop {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(self.clear_color)
            };
            let color = color_attachment_for(targets, behind);
            let depth = depth_attachment_for(targets, wgpu::LoadOp::Clear(1.0));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("otto opaque pass"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(depth),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, camera_bind_group, &[]);
            if !self.material_batches.is_empty() {
                let batches = &self.material_batches;
                world::draw(
                    &mut pass,
                    pipelines,
                    batches,
                    Stage::Solid,
                    &frustum,
                    &mut tally,
                );
            } else if !self.meshes.is_empty() {
                pass.set_pipeline(&pipelines.world_opaque);
                pass.set_bind_group(1, &self.default_bind_group, &[]);
                for mesh in &self.meshes {
                    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                    pass.set_vertex_buffer(1, mesh.lightmap_uv.slice(..));
                    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    if mesh.chunks.is_empty() {
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += mesh.triangle_count;
                    } else {
                        for chunk in &mesh.chunks {
                            tally.chunks_total += 1;
                            if tally.budget == 0 {
                                break;
                            }
                            if !frustum.intersects_aabb(&chunk.aabb) {
                                continue;
                            }
                            pass.draw_indexed(
                                chunk.index_start..(chunk.index_start + chunk.index_count),
                                0,
                                0..1,
                            );
                            tally.draws += 1;
                            tally.chunks_drawn += 1;
                            tally.triangles += chunk.triangle_count;
                            tally.budget = tally.budget.saturating_sub(chunk.triangle_count);
                        }
                    }
                }
            }
            if effects == EffectLevel::Full {
                // Over the map and before the players, so that these cover what of them is in
                // sight, and only what is behind a wall keeps the colour of the team.
                pass.set_pipeline(&pipelines.outline);
                for &(slot, team) in &self.outline_slots {
                    let Some(draw) = self.skinned_draws.get(slot) else {
                        continue;
                    };
                    if self.viewports[view_index].hidden_actor.as_ref() == Some(&draw.player) {
                        continue;
                    }
                    let Some(resource) = self.agent_models.get(&draw.model_id) else {
                        continue;
                    };
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(1, &self.default_bind_group, &[]);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    let color = u32::from(team == Team::CounterTerrorist);
                    for part in &resource.skinned_parts_gpu {
                        pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            part.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..part.index_count, 0, color..color + 1);
                        stats.outline_draws += 1;
                        stats.outline_triangles += part.triangle_count;
                    }
                }
            }
            if !self.skinned_draws.is_empty() {
                pass.set_pipeline(&pipelines.skinned_opaque);
                for draw in &self.skinned_draws {
                    if self.viewports[view_index].hidden_actor.as_ref() == Some(&draw.player) {
                        continue;
                    }
                    let Some(resource) = self.agent_models.get(&draw.model_id) else {
                        continue;
                    };
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    for part in &resource.skinned_parts_gpu {
                        let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            part.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..part.index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += part.triangle_count;
                    }
                }
            }
            if !self.static_actor_draws.is_empty() {
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &self.static_actor_draws {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(model_id) = &draw.model_id {
                        let parts: &[StaticPartGpu] = if model_id == "__default__" {
                            &self.agent_static_parts_gpu
                        } else {
                            match self.agent_models.get(model_id) {
                                Some(resource) => &resource.static_parts_gpu,
                                None => &[],
                            }
                        };
                        for part in parts {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    } else if draw.fallback {
                        pass.set_bind_group(1, &self.default_bind_group, &[]);
                        pass.set_vertex_buffer(0, self.fallback_capsule_vb.slice(..));
                        pass.set_index_buffer(
                            self.fallback_capsule_ib.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..self.fallback_capsule_index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += self.fallback_capsule_triangles;
                        pass.set_vertex_buffer(0, self.fallback_arrow_vb.slice(..));
                        pass.set_index_buffer(
                            self.fallback_arrow_ib.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..self.fallback_arrow_index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += self.fallback_arrow_triangles;
                    }
                }
            }
            // A weapon without a real model is left out: the stand-in is a flat triangle that
            // floats above the player's head.
            if !self.weapon_draws.is_empty() {
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &self.weapon_draws {
                    let hidden = &self.viewports[view_index].hidden_actor;
                    if hidden.is_some() && *hidden == draw.owner {
                        continue;
                    }
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(resource) = self.agent_models.get(&draw.model_id) {
                        for part in &resource.static_parts_gpu {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    }
                }
            }
            if !self.world_item_draws.is_empty() {
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &self.world_item_draws {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(resource) = self.agent_models.get(&draw.model_id) {
                        for part in &resource.static_parts_gpu {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    } else {
                        pass.set_bind_group(1, &self.default_bind_group, &[]);
                        pass.set_vertex_buffer(0, self.fallback_capsule_vb.slice(..));
                        pass.set_index_buffer(
                            self.fallback_capsule_ib.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..self.fallback_capsule_index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += self.fallback_capsule_triangles;
                    }
                }
            }
            if effects != EffectLevel::Minimal && self.effect_opaque_count > 0 {
                pass.set_pipeline(&pipelines.effect_opaque);
                pass.set_vertex_buffer(0, self.effect_sphere_vb.slice(..));
                pass.set_vertex_buffer(1, self.effect_instance_buffer.slice(..));
                pass.set_index_buffer(self.effect_sphere_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(
                    0..self.effect_sphere_index_count,
                    0,
                    0..self.effect_opaque_count as u32,
                );
                tally.draws += 1;
                tally.triangles += self.effect_sphere_triangles * self.effect_opaque_count;
            }
            // The gun and the arms. Nothing is drawn without a real model: a stand-in shape this
            // close to the eye would only hide the view.
            let hands = self.hands.get(view_index).filter(|hands| hands.is_seen());
            if let Some(hands) = hands {
                // The nearest part of the depth range, so that a gun held close to a wall does
                // not go through it.
                let (width, height) = (size[0] as f32, size[1] as f32);
                pass.set_viewport(0.0, 0.0, width, height, 0.0, 0.05);
                pass.set_bind_group(0, &self.viewports[view_index].hands_bind_group, &[]);
                pass.set_pipeline(&pipelines.skinned_opaque);
                for draw in &hands.skinned {
                    let Some(resource) = self.agent_models.get(&draw.model_id) else {
                        continue;
                    };
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    for part in &resource.skinned_parts_gpu {
                        let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            part.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..part.index_count, 0, 0..1);
                        tally.draws += 1;
                        tally.triangles += part.triangle_count;
                    }
                }
                pass.set_pipeline(&pipelines.static_actor_opaque);
                for draw in &hands.rigid {
                    let offsets = skinning::skin_dynamic_offsets(draw.slot, self.palette_stride);
                    pass.set_bind_group(2, &self.skin_bind_group, &offsets);
                    if let Some(resource) = self.agent_models.get(&draw.model_id) {
                        for part in &resource.static_parts_gpu {
                            let bg = part.bind_group.as_ref().unwrap_or(&self.default_bind_group);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, part.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                part.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..part.index_count, 0, 0..1);
                            tally.draws += 1;
                            tally.triangles += part.triangle_count;
                        }
                    }
                }
            }
            if self.scene_loaded && !has_backdrop {
                pass.set_viewport(0.0, 0.0, size[0] as f32, size[1] as f32, 0.0, 1.0);
                pass.set_bind_group(0, camera_bind_group, &[]);
                pass.set_pipeline(&pipelines.sky);
                pass.set_bind_group(1, &self.sky, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        {
            let color = color_attachment_for(targets, wgpu::LoadOp::Load);
            let depth = depth_attachment_for(targets, wgpu::LoadOp::Load);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("otto transparent pass"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(depth),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, camera_bind_group, &[]);
            let batches = &self.material_batches;
            world::draw(
                &mut pass,
                pipelines,
                batches,
                Stage::Over,
                &frustum,
                &mut tally,
            );
            let transparent_count = if effects == EffectLevel::Full {
                self.effect_draws
                    .len()
                    .saturating_sub(self.effect_opaque_count)
            } else {
                0
            };
            if transparent_count > 0 {
                pass.set_pipeline(&pipelines.effect_transparent);
                pass.set_vertex_buffer(0, self.effect_sphere_vb.slice(..));
                pass.set_vertex_buffer(1, self.effect_instance_buffer.slice(..));
                pass.set_index_buffer(self.effect_sphere_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(
                    0..self.effect_sphere_index_count,
                    0,
                    self.effect_opaque_count as u32
                        ..(self.effect_opaque_count + transparent_count) as u32,
                );
                tally.draws += 1;
                tally.triangles += self.effect_sphere_triangles * transparent_count;
            }
            if effects == EffectLevel::Full && !self.effect_lines.is_empty() {
                pass.set_pipeline(&pipelines.effect_line);
                pass.set_vertex_buffer(0, self.effect_line_buffer.slice(..));
                pass.draw(0..6, 0..self.effect_lines.len() as u32);
                tally.draws += 1;
            }
            if effects == EffectLevel::Full && !self.effect_decals.is_empty() {
                pass.set_pipeline(&pipelines.effect_decal);
                pass.set_vertex_buffer(0, self.effect_decal_buffer.slice(..));
                pass.draw(0..6, 0..self.effect_decals.len() as u32);
                tally.draws += 1;
            }
        }
        // Fire says where nobody can go, also in the small views.
        if effects != EffectLevel::Minimal && !self.flames.is_empty() {
            self.flames.draw(
                &self.device,
                encoder,
                color_attachment_for(targets, wgpu::LoadOp::Load),
                &targets.depth_view,
                sample_count == 4,
                (camera_bind_group, view_index),
            );
            tally.draws += 1;
        }
        // Smoke hides players, so that it matters in the small views as well.
        if effects != EffectLevel::Minimal && !self.smoke.is_empty() {
            tally.draws += self.smoke.draw(
                &self.device,
                encoder,
                smoke::SmokeTargets {
                    color: color_attachment_for(targets, wgpu::LoadOp::Load),
                    depth: &targets.depth_view,
                    msaa: sample_count == 4,
                    half: &targets.smoke_view,
                },
                (camera_bind_group, camera.current_pose().eye),
                view_index,
            );
        }
        stats.draw_calls = tally.draws;
        stats.triangles = tally.triangles;
        stats.chunks_total = tally.chunks_total;
        stats.chunks_drawn = tally.chunks_drawn;
        stats.viewport_index = view_index;
        stats.frame_buffers_created = self.frame_buffer_creations;
        self.viewports[view_index].stats = stats;
        let _ = size;
    }

    fn submit_view_range(&mut self, range: std::ops::Range<usize>) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("otto 3d encoder"),
            });
        let mut fingerprint = 0xcbf2_9ce4_8422_2325u64 ^ self.agent_model_generation;
        for h in self.dynamic_shadow_hashes {
            fingerprint ^= h;
            fingerprint = fingerprint.wrapping_mul(0x100_0000_01b3);
        }
        if self.sun_shadow.needs_update(fingerprint) {
            let mut skinned_casters = Vec::with_capacity(self.skinned_draws.len());
            for draw in &self.skinned_draws {
                if let Some(resource) = self.agent_models.get(&draw.model_id) {
                    for part in &resource.skinned_parts_gpu {
                        skinned_casters.push(lighting::DynamicShadowDraw {
                            slot: draw.slot,
                            vertex_buffer: &part.vertex_buffer,
                            index_buffer: &part.index_buffer,
                            index_count: part.index_count,
                        });
                    }
                }
            }
            let mut rigid_casters = Vec::with_capacity(
                self.static_actor_draws.len()
                    + self.weapon_draws.len()
                    + self.world_item_draws.len(),
            );
            for draw in &self.static_actor_draws {
                if let Some(model_id) = &draw.model_id {
                    let parts: &[StaticPartGpu] = if model_id == "__default__" {
                        &self.agent_static_parts_gpu
                    } else {
                        match self.agent_models.get(model_id) {
                            Some(resource) => &resource.static_parts_gpu,
                            None => &[],
                        }
                    };
                    for part in parts {
                        rigid_casters.push(lighting::DynamicShadowDraw {
                            slot: draw.slot,
                            vertex_buffer: &part.vertex_buffer,
                            index_buffer: &part.index_buffer,
                            index_count: part.index_count,
                        });
                    }
                } else if draw.fallback {
                    rigid_casters.push(lighting::DynamicShadowDraw {
                        slot: draw.slot,
                        vertex_buffer: &self.fallback_capsule_vb,
                        index_buffer: &self.fallback_capsule_ib,
                        index_count: self.fallback_capsule_index_count,
                    });
                    rigid_casters.push(lighting::DynamicShadowDraw {
                        slot: draw.slot,
                        vertex_buffer: &self.fallback_arrow_vb,
                        index_buffer: &self.fallback_arrow_ib,
                        index_count: self.fallback_arrow_index_count,
                    });
                }
            }
            for draw in self.weapon_draws.iter().chain(&self.world_item_draws) {
                if let Some(resource) = self.agent_models.get(&draw.model_id) {
                    for part in &resource.static_parts_gpu {
                        rigid_casters.push(lighting::DynamicShadowDraw {
                            slot: draw.slot,
                            vertex_buffer: &part.vertex_buffer,
                            index_buffer: &part.index_buffer,
                            index_count: part.index_count,
                        });
                    }
                }
            }
            let casters = lighting::DynamicShadowCasters {
                fingerprint,
                skin_bind_group: &self.skin_bind_group,
                palette_stride: self.palette_stride,
                skinned: &skinned_casters,
                rigid: &rigid_casters,
            };
            self.sun_shadow
                .update(&self.queue, &mut encoder, &self.material_batches, &casters);
        }
        self.shadow_cells = lighting::shadow_cells(
            self.sun_shadow.matrix,
            self.dynamic_shadow_spots.iter().flatten().copied(),
        );
        let mut rendered = 0usize;
        for index in range {
            if index < self.viewports.len() {
                self.render_view(&mut encoder, index);
                rendered += 1;
            }
        }
        self.queue.submit(Some(encoder.finish()));
        // Preserve cumulative upload counters (palette/effect/line/decal) while replacing
        // per-frame draw counters with the main viewport's latest render stats.
        let main = self
            .viewports
            .first()
            .map(|viewport| viewport.stats.clone())
            .unwrap_or_default();
        self.stats.draw_calls = main.draw_calls;
        self.stats.triangles = main.triangles;
        self.stats.chunks_total = main.chunks_total;
        self.stats.chunks_drawn = main.chunks_drawn;
        self.stats.outline_draws = main.outline_draws;
        self.stats.outline_triangles = main.outline_triangles;
        self.stats.viewport_index = 0;
        self.stats.viewports_rendered = rendered;
        self.stats.weapon_instances_uploaded += 0;
        self.stats.frame_buffers_created = self.frame_buffer_creations;
        self.begin_frame_gpu_allocations();
    }

    /// Render only the main viewport. Kept as the single-view compatibility entry point.
    pub fn render(&mut self) {
        self.submit_view_range(0..1);
    }

    /// Render the main viewport plus all four team viewports in one command encoder.
    pub fn render_all(&mut self) {
        let count = self.viewports.len();
        self.submit_view_range(0..count);
    }

    /// Render the main viewport and the next `count - 1` ones.
    pub fn render_first(&mut self, count: usize) {
        self.submit_view_range(0..count.min(self.viewports.len()));
    }

    pub fn frame_all(&mut self, bounds: Option<(WorldPoint, WorldPoint)>) {
        if let Some((lo, hi)) = bounds {
            let center = WorldPoint::new(
                (lo.x + hi.x) * 0.5,
                (lo.y + hi.y) * 0.5,
                (lo.z + hi.z) * 0.5,
            );
            let dx = hi.x - lo.x;
            let dy = hi.y - lo.y;
            let dz = hi.z - lo.z;
            let distance = (dx * dx + dy * dy + dz * dz).sqrt() * 1.15 + 100.0;
            // Only the free camera shows the whole map; the follow distance is about a player.
            let forward =
                ViewAngles::new(FOLLOW_DEFAULT_PITCH_DEG, FOLLOW_DEFAULT_YAW_DEG).forward();
            let apply = |camera: &mut Camera| {
                camera.free.yaw_deg = FOLLOW_DEFAULT_YAW_DEG;
                camera.free.pitch_deg = FOLLOW_DEFAULT_PITCH_DEG;
                camera.free.position = center.offset(
                    -forward[0] * distance,
                    -forward[1] * distance,
                    -forward[2] * distance,
                );
            };
            apply(&mut self.camera);
            for viewport in &mut self.viewports {
                apply(&mut viewport.camera);
            }
        }
    }
}
/// The middle of a player who stands at `position`; near enough for a gun on the ground.
fn shadow_spot(position: WorldPoint) -> glam::Vec3 {
    glam::Vec3::from_array(position.offset(0.0, 0.0, 36.0).to_render())
}
