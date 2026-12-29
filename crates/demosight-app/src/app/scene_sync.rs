//! Map GPU upload, render settings, viewmodels, and per-frame scene actor/effect assembly.

use super::*;

impl DemoSightApp {
    pub fn upload_map_to_gpu(&mut self) {
        if !self.map_upload_pending {
            return;
        }
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        let Some(map) = self.map.as_ref() else {
            return;
        };
        renderer.upload_scene(&map.scene.map, &map.scene.static_meshes);
        renderer.upload_materials(&map.scene);
        renderer.clear_agent_models();
        let ct_path = map.ct_model.selected.as_ref().map(|c| c.path.as_str());
        let t_path = map.t_model.selected.as_ref().map(|c| c.path.as_str());
        if let Some(glb) = &map.ct_glb {
            let model_id = model_id_for_team(Team::CounterTerrorist, ct_path, t_path);
            renderer.set_agent_model_for(&model_id, glb, "ctm_fbi");
        }
        if let Some(glb) = &map.t_glb {
            let model_id = model_id_for_team(Team::Terrorist, ct_path, t_path);
            renderer.set_agent_model_for(&model_id, glb, "tm_balkan");
        }
        renderer.stretch_4_3 = self.camera_settings.stretch_4_3;
        renderer.set_msaa_enabled(self.render_settings.msaa_4x);
        renderer.set_lightmap_enabled(self.render_settings.use_map_lightmap);
        renderer.frame_all(map.scene.bounds);
        renderer.set_camera_collision(map.collision_bvh.clone());
        renderer.update_camera_uniform(renderer.aspect());
        let uploaded_map = map.scene.map.clone();
        if let Some(scene) = self
            .map
            .as_mut()
            .and_then(|map| Arc::get_mut(&mut map.scene))
        {
            scene.release_uploaded();
        }
        self.invalidate_scene_cache();
        self.map_upload_pending = false;
        self.last_uploaded_map = Some(uploaded_map);
        self.load_weapon_models();
    }

    pub fn save_render_preferences(&mut self) {
        match save_render_settings(&self.render_settings) {
            Ok(()) => self.render_settings_diag = None,
            Err(error) => {
                self.render_settings_diag = Some(Diagnostic::warning(
                    "render-settings",
                    "RENDER_SETTINGS_SAVE_FAILED",
                    "保存渲染设置失败",
                    error.to_string(),
                ));
            }
        }
    }

    pub fn apply_render_settings_to_renderer(&mut self) {
        self.five_view.layout = self.render_settings.five_view_layout;
        self.five_view.dead_behavior = self.render_settings.dead_view_behavior;
        self.five_view.small_view_fps = self.render_settings.small_view_fps;
        self.five_view.small_view_half_resolution = self.render_settings.small_view_half_resolution;
        if let Some(renderer) = self.render3d.as_mut() {
            renderer.set_msaa_enabled(self.render_settings.msaa_4x);
            renderer.set_lightmap_enabled(self.render_settings.use_map_lightmap);
            for index in 1..demosight_render3d::FIVE_VIEW_COUNT {
                renderer.set_viewport_quality(index, self.render_settings.small_view_quality());
            }
        }
    }

    /// The first-person arms and weapon of the selected player, in the main view only. They follow
    /// the camera, so this comes after it on every frame, also while the demo is paused.
    /// Give the first-person pictures on the screen the gun and the arms of their player.
    pub fn place_viewmodels(&mut self) {
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        let pictures = self.review.picture_count();
        let mut poses = vec![renderer.camera.current_pose()];
        poses.extend(
            (1..pictures)
                .filter_map(|view| Some(renderer.viewport_camera_mut(view)?.current_pose())),
        );
        let others = self.five_view.plan.slots.iter().skip(1);
        let players = std::iter::once(self.selected_player.as_ref())
            .chain(others.map(|slot| slot.player.as_ref()));
        let held: Vec<_> = poses
            .iter()
            .zip(players)
            .map(|(camera, player)| self.viewmodel_of(camera, player?))
            .collect();
        if let Some(renderer) = self.render3d.as_mut() {
            renderer.upload_viewmodels(&held);
        }
    }

    fn viewmodel_of(&self, camera: &CameraPose, id: &PlayerId) -> Option<ViewModelVisual> {
        if self.camera_mode != CameraMode::FirstPerson {
            return None;
        }
        let player = self.current_players.iter().find(|p| &p.id == id)?;
        // In the game a scope fills the screen instead.
        if !player.alive || player.is_scoped {
            return None;
        }
        let fractional_tick = self.clock.fractional_tick();
        let tick_rate = self.clock.tick_rate().max(1.0);
        let demo = self.demo.as_ref()?;
        let name = player.active_weapon.as_deref()?;
        let weapon_model_id = crate::world_items::weapon_model_id(name, player.team);
        let held = self.held_weapons.get(&weapon_model_id)?;
        let actions = WeaponActions::at(
            demo.doc.tick_store(),
            demo.doc.shots(),
            &player.id,
            fractional_tick,
        );
        let posed = self.first_person_skeleton.as_ref().and_then(|nm| {
            let tick = fractional_tick as f32;
            let (clip, seconds) = first_person_clip(&held.clips, &actions, tick, tick_rate)?;
            let arms = demosight_assets::animation::sample_clip(&clip.arms, seconds);
            let parts = clip.weapon.as_ref().map(|(skeleton, clip)| {
                let pose = demosight_assets::animation::sample_clip(clip, seconds);
                (skeleton.as_ref(), pose)
            });
            Some((nm, arms, parts))
        });
        let hand = posed.as_ref().and_then(|(nm, pose, _)| {
            demosight_assets::animation::attachment_transform(nm, pose, &["wpn"])
        });
        let hand = hand.map_or_else(
            || {
                let kind = demosight_assets::model::WeaponKind::from_name(name);
                demosight_assets::animation::resting_first_person_weapon(
                    kind == demosight_assets::model::WeaponKind::Pistol,
                )
            },
            |hand| hand.matrix,
        );
        let arms_id = arms_model_id(player.team);
        let weapon_palette = posed.as_ref().and_then(|(_, _, parts)| {
            let (parts, pose) = parts.as_ref()?;
            let model = held.skeleton.as_ref()?;
            demosight_assets::animation::weapon_palette(hand, parts, pose, model)
        });
        let arms = posed.as_ref().and_then(|(nm, pose, _)| {
            let arms = self.arm_skeletons.get(&arms_id)?;
            let palette = demosight_assets::animation::skin_palette_by_name(nm, pose, arms);
            Some((arms_id.clone(), palette))
        });
        let hud = demo.doc.hud_store();
        let hands = hud.hands_at(&player.id, fractional_tick.floor() as i32);
        Some(ViewModelVisual {
            eye: camera.eye,
            view: camera.view,
            fov_deg: hands.fov,
            offset: hands.offset,
            is_left_handed: hands.is_left,
            weapon_model_id,
            attachment: demosight_assets::animation::Affine3::compose(hand, held.grip).m,
            weapon_palette,
            arms,
        })
    }

    pub fn update_scene_actors(&mut self) {
        let tick = self.clock.exact_tick();
        let fractional_tick = self.clock.fractional_tick();
        if !fractional_tick.is_finite() {
            return;
        }
        if self.last_tick == tick
            && self.last_scene_tick.is_finite()
            && (self.last_scene_tick - fractional_tick).abs() <= f64::EPSILON
            && !self.current_players.is_empty()
            && self.last_scene_low_effects == self.low_effects_active
        {
            return;
        }
        self.last_tick = tick;
        self.last_scene_tick = fractional_tick;
        self.last_scene_low_effects = self.low_effects_active;
        let Some(demo) = &self.demo else {
            return;
        };
        // Player state comes exclusively from TickStore's adjacent-tick projection. The
        // fractional tick is preserved so movement and view angles update every rendered frame.
        let players = project_players_fractional(&demo.doc, fractional_tick);
        self.current_players = players.clone();
        let animation_tick = fractional_tick as f32;
        // After a jump the players take up their steps where they were.
        let seconds_passed =
            Some((fractional_tick - self.loop_tick) / self.clock.tick_rate().max(1.0) as f64)
                .filter(|seconds| seconds.abs() < 1.0)
                .unwrap_or(0.0) as f32;
        self.loop_tick = fractional_tick;
        let tick_rate = self.clock.tick_rate().max(1.0);
        // B4 pure-data model: rebuild only when demo/map changes; per-frame
        // filtering and GPU uploads never re-parse or allocate GPU buffers.
        let model_key = format!(
            "{}|{}|{}",
            demo.map_name,
            self.map
                .as_ref()
                .map(|m| m.scene.collision.triangles.len())
                .unwrap_or(0),
            demo.doc.path().display()
        );
        if self.fire_effects_cache_key.as_deref() != Some(&model_key) {
            self.fire_effects =
                crate::fire_effects::build_fire_effects_model(&crate::fire_effects::ModelInputs {
                    shots: demo.doc.shots(),
                    damages: demo.doc.damages(),
                    blinds: demo.doc.blinds(),
                    smokes: demo.doc.smokes(),
                    fires: demo.doc.fires(),
                    grenades: demo.doc.grenades(),
                    rounds: demo.doc.rounds(),
                    tick_rate: self.clock.tick_rate(),
                    tick_store: demo.doc.tick_store(),
                    collision: self.map.as_ref().and_then(|m| m.collision_bvh.as_deref()),
                });
            self.smoke_clouds.clear();
            self.fallen.clear();
            self.fire_effects_cache_key = Some(model_key);
        }
        // First-person flash overlay alpha: pure FlashModel output for the current victim.
        self.flash_overlay_alpha = self
            .selected_player
            .as_ref()
            .filter(|_| self.camera_mode == CameraMode::FirstPerson)
            .map(|player| self.fire_effects.flashes.alpha_at(player, fractional_tick))
            .unwrap_or(0.0);
        if let Some(renderer) = self.render3d.as_mut() {
            let ct_model_path = self
                .map
                .as_ref()
                .and_then(|m| m.ct_model.selected.as_ref())
                .map(|c| c.path.clone());
            let t_model_path = self
                .map
                .as_ref()
                .and_then(|m| m.t_model.selected.as_ref())
                .map(|c| c.path.clone());
            let mut actors: Vec<ActorVisual> = players
                .iter()
                .filter_map(|p| {
                    p.position.map(|pos| {
                        let model_id = model_id_for_team(
                            p.team,
                            ct_model_path.as_deref(),
                            t_model_path.as_deref(),
                        );
                        ActorVisual {
                            position: pos,
                            yaw_deg: p.view.yaw,
                            color: team_color(
                                p.team,
                                self.selected_player.as_ref().is_some_and(|s| s == &p.id),
                            ),
                            alive: p.alive,
                            // Each viewport hides its own player; see `set_hidden_actor`.
                            is_local: false,
                            animation_id: p.id.display_key(),
                            model_id,
                        }
                    })
                })
                .collect();
            // Animate real skinned agents with CS2 NM clips. Each actor selects a clip from its
            // current weapon / stance / movement state and evaluates the 75-bone pose into the
            // 94-bone mesh skeleton palette.
            let mut palettes: Vec<Option<Vec<[[f32; 4]; 3]>>> = vec![None; actors.len()];
            let mut weapon_visuals: Vec<WeaponVisual> = Vec::new();
            let mut bodies: Vec<PlayerId> = Vec::new();
            let cache_nm = self.animation_cache.skeleton.as_ref();
            let library_nm = self.animation.as_deref().and_then(|a| a.skeleton.as_ref());
            if let Some(nm) = cache_nm.or(library_nm) {
                let mut ai = 0usize;
                for p in players.iter() {
                    if p.position.is_none() {
                        continue;
                    }
                    if ai >= palettes.len() {
                        break;
                    }
                    let actor_model_id = model_id_for_team(
                        p.team,
                        ct_model_path.as_deref(),
                        t_model_path.as_deref(),
                    );
                    let model = self.model_skeletons.get(&actor_model_id);
                    let store = demo.doc.tick_store();
                    let find_clip = |key: &str| {
                        self.animation_cache.clip(key).or_else(|| {
                            let library = self.animation.as_deref()?;
                            library.clips.get(key)
                        })
                    };
                    let player = p.id.display_key();
                    let phase =
                        self.loop_phases
                            .entry(player.clone())
                            .or_insert_with_key(|player| {
                                demosight_assets::animation::normalized_phase(player)
                            });
                    // Everyone breathes at their own time.
                    let own = 10.0 * demosight_assets::animation::normalized_phase(&player);
                    let breath = animation_tick / tick_rate + own;
                    if !p.alive
                        && let Some(model) = model
                        && let Some(fall) =
                            body_pose::fall_at(store, demo.doc.kills(), &p.id, fractional_tick)
                        && let Some(clip) = find_clip(fall.clip)
                    {
                        // How they stood a tick before: at the last one their speed is lost.
                        let last = f64::from(fall.alive_tick - 1);
                        let stood = || {
                            let motion = Motion::at(store, &p.id, last)?;
                            body_pose::pose_of(&find_clip, &motion, *phase, breath)
                        };
                        let map = self.map.as_ref();
                        let (pose, drop) = self.fallen.pose(
                            nm,
                            clip,
                            &p.id,
                            &fall,
                            stood,
                            map.and_then(|map| map.collision_bvh.as_deref()),
                        );
                        palettes[ai] =
                            Some(demosight_assets::animation::skin_palette(nm, &pose, model));
                        if let Some(actor) = actors.get_mut(ai) {
                            actor.position = fall.position.offset(0.0, 0.0, -drop);
                            actor.yaw_deg = fall.yaw_deg;
                            // Its body is there to be drawn.
                            actor.alive = true;
                        }
                        bodies.push(p.id.clone());
                    }
                    if p.alive
                        && let Some(model) = model
                        && let Some(motion) = Motion::at(store, &p.id, fractional_tick)
                    {
                        let w = p.active_weapon.as_deref().unwrap_or("");
                        let kind = if p.is_defusing {
                            "c4"
                        } else {
                            demosight_assets::model::WeaponKind::from_name(w).clip_prefix()
                        };
                        *phase = motion.step_on(&find_clip, *phase, seconds_passed);
                        if let Some(pose) = body_pose::pose_of(&find_clip, &motion, *phase, breath)
                        {
                            let actions = WeaponActions::at(
                                demo.doc.tick_store(),
                                demo.doc.shots(),
                                &p.id,
                                fractional_tick,
                            );
                            let action = body_action(
                                demosight_assets::model::WeaponKind::from_name(w),
                                |action| find_clip(&format!("{kind}_{action}")),
                                &actions,
                                animation_tick,
                                tick_rate,
                            );
                            let (mut pose, held_at) =
                                demosight_assets::animation::with_body_action(nm, pose, action);
                            let held_at = demosight_assets::animation::look_up_or_down(
                                nm,
                                &mut pose,
                                held_at,
                                p.view.pitch,
                            );
                            palettes[ai] =
                                Some(demosight_assets::animation::skin_palette(nm, &pose, model));
                            let held_at = held_at.or_else(|| {
                                let bones = ["wpn", "hand_r", "righthand", "hand_R"];
                                demosight_assets::animation::attachment_transform(nm, &pose, &bones)
                                    .map(|hand| hand.matrix)
                            });
                            if let Some(held_at) = held_at {
                                let model_id = crate::world_items::weapon_model_id(
                                    p.active_weapon.as_deref().unwrap_or(""),
                                    p.team,
                                );
                                if let (Some(held), Some(position)) =
                                    (self.held_weapons.get(&model_id), p.position)
                                {
                                    weapon_visuals.push(WeaponVisual {
                                        model_id,
                                        position,
                                        yaw_deg: p.view.yaw,
                                        attachment: demosight_assets::animation::Affine3::compose(
                                            held_at, held.grip,
                                        )
                                        .m,
                                        owner: p.id.display_key(),
                                    });
                                }
                            }
                        }
                    }
                    ai += 1;
                }
            }
            renderer.upload_skinned_actors(&actors, &palettes);
            if renderer.stats.actors == 0 && self.animation.is_none() {
                renderer.upload_actors(&actors);
            }
            renderer.upload_weapon_instances(&weapon_visuals);
            let active_grenades = self.grenade_index.sample_at(fractional_tick);
            let mut world_items = self.world_item_timeline.visuals_at(fractional_tick);
            // From above, the balls drawn below are easier to find.
            if self.camera_mode != CameraMode::Free {
                let flying = active_grenades
                    .iter()
                    .filter_map(crate::world_items::grenade);
                world_items
                    .extend(flying.filter(|item| self.held_weapons.contains_key(&item.model_id)));
            }
            renderer.upload_world_items(&world_items);
            let mut effects: Vec<EffectVisual> = Vec::new();
            let settings = self.render_settings.clone();
            let mut effect_lines: Vec<EffectLine> = Vec::new();
            let mut effect_decals: Vec<EffectDecal> = Vec::new();
            let mut smokes = Vec::new();
            let mut flames = Vec::new();
            if !self.low_effects_active {
                if settings.show_smoke_soft {
                    let min_he = (tick.get() - (tick_rate * 2.5) as i32).max(0);
                    let he_events: Vec<(i32, demosight_domain::WorldPoint)> = demo
                        .doc
                        .events_in_range(Tick(min_he), tick)
                        .filter(|e| e.raw_name == "hegrenade_detonate")
                        .filter_map(|e| Some((e.tick.get(), e.position?)))
                        .collect();
                    let team_of_thrower = |name: &str| {
                        demo.doc
                            .players()
                            .iter()
                            .find(|p| p.name == name)
                            .and_then(|info| {
                                players
                                    .iter()
                                    .find(|s| s.id == info.id)
                                    .map(|s| s.team)
                                    .or(Some(info.last_team))
                            })
                    };
                    smokes = self.smoke_clouds.at_with_context(
                        demo.doc.smokes(),
                        &he_events,
                        &team_of_thrower,
                        fractional_tick,
                        tick_rate,
                        self.map.as_ref().and_then(|map| map.collision_bvh.as_ref()),
                    );
                }
                if settings.show_fire {
                    let spreads = &demo.doc.hud_store().fires;
                    let zones = self.fire_effects.fires.iter();
                    flames.extend(
                        zones.flat_map(|zone| zone.flames_at(spreads, fractional_tick, tick_rate)),
                    );
                }
                // Paths and sprays stay for a second; all of a match at once hides the game.
                let linger = tick_rate as i32;
                // Grenades: complete path + travelled trail + current projectile marker.
                if settings.show_grenade_trails {
                    for path in &self.fire_effects.grenade_paths {
                        if !path.visible_at(tick, linger) {
                            continue;
                        }
                        for pair in path.samples.windows(2) {
                            let a = pair[0].position;
                            let b = pair[1].position;
                            let alive = pair[0].tick <= tick
                                && tick >= path.start_tick
                                && tick <= path.end_tick;
                            effect_lines.push(demosight_render3d::effect_line_from_world(
                                [a.x, a.y, a.z],
                                [b.x, b.y, b.z],
                                if alive { 2.6 } else { 0.9 },
                                if alive {
                                    [0.95, 0.78, 0.35, 0.85]
                                } else {
                                    [0.6, 0.65, 0.7, 0.28]
                                },
                            ));
                        }
                    }
                }
                for g in &active_grenades {
                    let model = crate::world_items::grenade(g);
                    if self.camera_mode != CameraMode::Free
                        && model
                            .is_some_and(|model| self.held_weapons.contains_key(&model.model_id))
                    {
                        continue;
                    }
                    let radius = if g.grenade_type.contains("smoke") {
                        10.0
                    } else {
                        7.0
                    };
                    let color = match g.grenade_type.as_str() {
                        "smoke" => [0.75, 0.78, 0.82, 1.0],
                        "molotov" | "incendiary" => [1.0, 0.42, 0.12, 1.0],
                        "he" | "flashbang" => [0.95, 0.86, 0.35, 1.0],
                        _ => [0.9, 0.9, 0.9, 1.0],
                    };
                    effects.push(EffectVisual {
                        position: g.position,
                        radius,
                        color,
                        kind: EffectKind::Grenade,
                    });
                }
                // Bullet tracers: shots within a short visible window; wall/body endpoint is the model's estimated endpoint.
                if settings.show_tracers {
                    // A line that shows the way of a bullet from above is far too thick when
                    // one stands among the players.
                    let is_among_players = self.camera_mode != CameraMode::Free;
                    let width = if is_among_players { 0.7 } else { 2.2 };
                    let max_age = (tick_rate * 0.10).max(4.0) as i32;
                    let min_tick = tick.get() - max_age;
                    let lo = self
                        .fire_effects
                        .shots
                        .partition_point(|s| s.tick.get() < min_tick);
                    let hi = self
                        .fire_effects
                        .shots
                        .partition_point(|s| s.tick.get() <= tick.get());
                    let seen_from = self
                        .selected_player
                        .as_ref()
                        .filter(|_| self.camera_mode == CameraMode::FirstPerson)
                        .and_then(|selected| players.iter().find(|p| &p.id == selected));
                    for shot in &self.fire_effects.shots[lo..hi] {
                        {
                            // One's own bullets leave the gun in the picture; from the eye they
                            // could not be seen at all.
                            let own = seen_from
                                .filter(|player| player.id == shot.shooter)
                                .filter(|_| shot.start.distance(shot.end) > 60.0);
                            let start = own.map_or(shot.start, |player| {
                                let view = player.view.basis();
                                let at = |i: usize| {
                                    view.forward[i] * 28.0 + view.right[i] * 5.0 - view.up[i] * 4.0
                                };
                                shot.start.offset(at(0), at(1), at(2))
                            });
                            let age = fractional_tick - f64::from(shot.tick.get());
                            let left = 1.0 - (age / f64::from(max_age)).clamp(0.0, 1.0) as f32;
                            let opacity = if is_among_players { 0.6 * left } else { 0.9 };
                            effect_lines.push(demosight_render3d::effect_line_from_world(
                                [start.x, start.y, start.z],
                                [shot.end.x, shot.end.y, shot.end.z],
                                if own.is_some() { 0.4 } else { width },
                                if shot.estimated {
                                    [1.0, 0.82, 0.35, opacity]
                                } else {
                                    [0.45, 0.85, 1.0, opacity]
                                },
                            ));
                        }
                    }
                }
                // Spray bursts: ordered hit points connected as a polyline, optionally with standard pattern.
                // From the eye of the shooter they are a fan over the whole picture.
                if settings.show_spray_paths && self.camera_mode != CameraMode::FirstPerson {
                    for burst in &self.fire_effects.spray_bursts {
                        for pair in burst.points_at(demo.doc.shots(), tick, linger).windows(2) {
                            effect_lines.push(demosight_render3d::effect_line_from_world(
                                [pair[0].x, pair[0].y, pair[0].z],
                                [pair[1].x, pair[1].y, pair[1].z],
                                3.2,
                                [1.0, 0.35, 0.25, 0.9],
                            ));
                        }
                    }
                }
                if settings.show_impacts {
                    let ttl = settings.decal_ttl_ticks.max(1);
                    let min_tick = tick.get() - ttl;
                    let lo = self
                        .fire_effects
                        .impact_marks
                        .partition_point(|m| m.created_tick.get() < min_tick);
                    let hi = self
                        .fire_effects
                        .impact_marks
                        .partition_point(|m| m.created_tick.get() <= tick.get());
                    for mark in self.fire_effects.impact_marks[lo..hi]
                        .iter()
                        .rev()
                        // Those of hits on players would hang in the air.
                        .filter(|m| m.source == crate::fire_effects::ImpactSource::RaycastWall)
                        .take(demosight_render3d::MAX_EFFECT_DECALS)
                    {
                        effect_decals.push(demosight_render3d::effect_decal_from_world(
                            [mark.position.x, mark.position.y, mark.position.z],
                            mark.normal,
                            1.6,
                            [0.03, 0.027, 0.025],
                            0.9,
                        ));
                    }
                }
                // Bomb/kill event markers remain opaque instanced spheres.
                for e in demo
                    .doc
                    .events_in_range(Tick(tick.get().saturating_sub(6)), tick)
                {
                    // A kill is marked where the player fell, not where the shot came from.
                    let marked = if e.kind == EventKind::Kill {
                        e.target_position.or(e.position)
                    } else {
                        e.position
                    };
                    if let Some(pos) = marked.filter(|_| !self.is_export) {
                        match e.kind {
                            EventKind::BombPlanted => effects.push(EffectVisual {
                                position: pos,
                                radius: 22.0,
                                color: [1.0, 0.82, 0.1, 1.0],
                                kind: EffectKind::Bomb,
                            }),
                            EventKind::BombExplode => effects.push(EffectVisual {
                                position: pos,
                                radius: 360.0,
                                color: [1.0, 0.45, 0.1, 0.85],
                                kind: EffectKind::Bomb,
                            }),
                            // The body shows where it was, if there is one.
                            EventKind::Kill
                                if e.target.as_ref().is_some_and(|id| bodies.contains(id)) => {}
                            EventKind::Kill => effects.push(EffectVisual {
                                position: pos,
                                radius: 16.0,
                                color: [1.0, 0.15, 0.15, 0.9],
                                kind: EffectKind::Event,
                            }),
                            _ => {}
                        }
                    }
                }
            }
            renderer.upload_effects(&effects);
            renderer.upload_smokes(&smokes);
            renderer.upload_flames(&flames);
            renderer.upload_effect_lines(&effect_lines);
            renderer.upload_effect_decals(&effect_decals);
            let mut outline_slots = Vec::new();
            if settings.xray_enabled {
                let local = self.selected_player.clone();
                if let Some(local) = local {
                    let states = demo.doc.tick_store().players_at_exact(tick.get());
                    let actors_outline = crate::fire_effects::builds_outline_actors(
                        &states,
                        &local,
                        settings.xray_only_enemies,
                    );
                    for o in actors_outline {
                        let slot = renderer.skinned_slot_of(&o.player.display_key());
                        outline_slots.extend(slot.map(|slot| (slot, o.team)));
                    }
                }
            }
            renderer.upload_outline_actors(&outline_slots);
        }
    }
}
