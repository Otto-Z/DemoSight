//! Background loading for demos, maps, weapon models, audio, and library scans.

use super::*;

impl DemoSightApp {
    /// Open a demo under a fresh session id. If another demo or map is still loading,
    /// its cancellation token is triggered and the new session starts anyway (P1-1).
    pub fn open_demo(&mut self, path: PathBuf) {
        let (request, token) = self.loading.begin_demo(path.clone());
        let session_id = request.session_id;
        // begin_demo already cancelled every previous session token; the fresh token must
        // remain live so this request can actually publish its result. Drop UI payloads and
        // cached map data from the older session immediately so memory can be reclaimed
        // while the new parse runs.
        // Session switch is a hard boundary: a map payload or in-flight key from the
        // previous demo must never survive into this session even when both demos share
        // the same display map name. Clear both trackers before retaining the new session.
        self.map_cache.clear();
        self.in_flight_maps.clear();
        self.in_flight_maps.retain_current_session(session_id);
        self.map_cache.retain_current_session(session_id);
        self.demo = None;
        self.notes_hash = None;
        self.notes = crate::notes::NotesFile::default();
        self.notes_diag = None;
        self.bookmark_editor = crate::practice_ui::BookmarkEditorState::default();
        self.ab_loop.disable();
        self.ab_loop.clear_wait();
        self.map = None;
        self.animation = None;
        self.animation_cache.clear();
        self.clip_demand = demosight_assets::animation::ClipDemand::new();
        self.model_plan = demosight_assets::model::ModelPlan::default();
        self.world_item_timeline = crate::world_items::WorldItemTimeline::default();
        self.world_item_model_ids.clear();
        self.held_weapons.clear();
        self.pending_model_uploads.clear();
        self.arm_skeletons.clear();
        self.model_skeletons.clear();
        self.grenade_index = GrenadeIndex::default();
        self.audio_cursor.reset();
        self.audio_runtime = AudioRuntime::default();
        self.audio.reset_cursor();
        self.audio.set_playing(false);
        self.smoke_clouds = crate::smoke_clouds::SmokeClouds::default();
        self.fallen = crate::fallen::Fallen::default();
        self.loop_phases = std::collections::HashMap::new();
        self.watching_fallen = [false; 5];
        self.first_person_skeleton = None;
        self.current_players.clear();
        self.had_initial_seek = false;
        self.five_view = FiveViewState {
            layout: self.render_settings.five_view_layout,
            dead_behavior: self.render_settings.dead_view_behavior,
            small_view_fps: self.render_settings.small_view_fps,
            small_view_half_resolution: self.render_settings.small_view_half_resolution,
            ..FiveViewState::default()
        };
        self.five_view_snapshots_tick = f64::NAN;
        self.last_uploaded_map = None;
        self.map_upload_pending = false;
        self.error = None;
        self.error_detail = None;
        self.loading_progress = 0.0;
        self.loading_stage = "缓存查找".into();
        self.sync_loading_mirrors();
        if !path.exists() {
            let error = LoadError::file_missing(&path);
            if self
                .loading
                .demo_failed(session_id, error.clone(), error.retryable)
                == crate::loading::Reduction::Applied
            {
                self.sync_loading_mirrors();
                self.status = "回放文件不存在".into();
            }
            return;
        }
        self.status = format!("正在解析回放：{}", path.display());
        tracing::info!(session = session_id.0, file = %path.file_name().unwrap_or_default().to_string_lossy(), "demo load requested");
        let tx = self.tx.clone();
        let progress_token = token.clone();
        let manual_install = self.install.clone();
        std::thread::spawn(move || {
            if progress_token.is_cancelled() {
                return;
            }
            let progress_tx = tx.clone();
            let result = DemoDocument::open_with_progress(
                &path,
                demosight_demo::OpenOptions::default(),
                |p| {
                    if !progress_token.is_cancelled() {
                        let _ = progress_tx.send(BackgroundMsg::DemoProgress {
                            session_id,
                            progress: p,
                        });
                    }
                },
            )
            .map_err(|e| LoadError::from_parse_string(e.to_string()))
            .and_then(|doc| {
                if progress_token.is_cancelled() {
                    return Err(LoadError::cancelled());
                }
                let map_name = doc.summary().map_name.clone();
                let demo_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let map_identity = MapIdentity::for_demo(&map_name, demo_bytes, doc.path());
                let store = doc.tick_store();
                let mut pts: Vec<WorldPoint> = store
                    .players
                    .iter()
                    .flat_map(|column| {
                        column
                            .pos_valid
                            .iter()
                            .zip(column.pos.iter())
                            .filter(|(valid, _)| **valid)
                            .map(|(_, pos)| WorldPoint::new(pos[0], pos[1], pos[2]))
                    })
                    .collect();
                if pts.is_empty() {
                    pts.push(WorldPoint::new(-1500.0, -1500.0, 0.0));
                    pts.push(WorldPoint::new(1500.0, 1500.0, 100.0));
                }
                let bounds = MapBounds::from_points(pts.iter().copied());
                let bands = derive_floor_bands(&pts, 160.0);
                let diagnostics = doc.diagnostics().to_vec();
                // Compute the content hash in this existing background parse worker; never
                // read the whole demo on the UI thread.
                let demo_hash = crate::notes::hash_demo_file(&path).unwrap_or_default();
                Ok(LoadedDemo {
                    session_id,
                    map_identity,
                    doc: Arc::new(doc),
                    map_name,
                    bands,
                    bounds,
                    diagnostics,
                    demo_hash,
                })
            });
            let audio_doc = result.as_ref().ok().map(|loaded| Arc::clone(&loaded.doc));
            let _ = tx.send(BackgroundMsg::Demo { session_id, result });
            if let Some(doc) = audio_doc {
                let audio_tx = tx.clone();
                let audio_token = progress_token.clone();
                std::thread::spawn(move || {
                    if audio_token.is_cancelled() {
                        return;
                    }
                    let outcome = (|| -> Result<AudioRuntimeData, String> {
                        let install = manual_install.or_else(|| Cs2Install::discover(None).ok());
                        let cache = demosight_platform::cache_dir().join("audio");
                        let tick_rate = doc.summary().tick_rate;
                        let sounds = demosight_assets::game_sounds::extract_demo_sounds(doc.path());
                        if audio_token.is_cancelled() {
                            return Err("cancelled".into());
                        }
                        let events = crate::audio_scene::needed_sound_events(&doc, &sounds);
                        let (bank, bank_report) =
                            SoundBank::load_with_events(install.as_ref(), &cache, &events);
                        if audio_token.is_cancelled() {
                            return Err("cancelled".into());
                        }
                        let (mut timeline, mut report) =
                            crate::audio_scene::build_audio_timeline_with_sounds(
                                &doc, &bank, &sounds, tick_rate,
                            );
                        let voice = demosight_assets::voice::extract_voice_clips(doc.path());
                        let voice_available = voice.available();
                        report.diagnostics.extend(voice.diagnostics.clone());
                        timeline
                            .cues
                            .extend(crate::audio_scene::voice_cues(&voice.clips, tick_rate));
                        timeline.cues.sort_by_key(|c| c.tick);
                        if report.recorded > 0 {
                            tracing::info!(
                                recorded = report.recorded,
                                cues = timeline.cues.len(),
                                "sounds taken from the demo"
                            );
                        } else {
                            tracing::warn!(
                                in_demo = sounds.sounds.len(),
                                failures = ?bank_report.failures.iter().take(8).collect::<Vec<_>>(),
                                "demo sounds could not be used; playing estimated ones"
                            );
                        }
                        Ok(AudioRuntimeData {
                            timeline: Arc::new(timeline),
                            bank,
                            report,
                            bank_report,
                            voice_available,
                            diagnostics: voice.diagnostics,
                        })
                    })();
                    if !audio_token.is_cancelled() {
                        let _ = audio_tx.send(BackgroundMsg::Audio {
                            session_id,
                            result: outcome,
                        });
                    }
                });
            }
        });
    }

    /// Record score/tick-rate facts only after a demo has been fully opened and parsed.
    pub fn record_library_score_for_loaded_demo(&mut self, loaded: &LoadedDemo) {
        let summary = loaded.doc.summary();
        let score = crate::demo_library::score_from_rounds(loaded.doc.rounds());
        let metadata = std::fs::metadata(loaded.doc.path()).ok();
        let size_bytes = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = metadata
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        self.library_cache.record_full_open(
            loaded.doc.path(),
            crate::demo_library::CachedDemoMeta {
                size_bytes,
                modified_unix_secs: modified,
                map_name: Some(loaded.map_name.clone()),
                recorded_at: crate::demo_library::date_of_stamp(&summary.demo_stamp),
                duration_secs: Some(f64::from(summary.playback_time)),
                tick_rate: Some(summary.tick_rate),
                build_num: Some(summary.build_num),
                score: Some(score),
            },
        );
        if let Err(error) = self
            .library_cache
            .save_to(&demosight_platform::library_cache_path())
        {
            self.library_cache_diag = Some(format!("保存 Demo 库缓存失败：{error}"));
        }
    }

    pub fn start_library_scan(&mut self) {
        let generation = self.library_generation.advance();
        self.library_scanning = true;
        self.library_diagnostics.clear();
        let mut places = self.b1_settings.custom_demo_folders.clone();
        // Matches opened from somewhere else stay in the list.
        places.extend(self.settings.recent_demos.iter().cloned());
        let cache_path = demosight_platform::library_cache_path();
        let tx = self.tx.clone();
        crate::demo_library::spawn_library_scan(generation, places, cache_path, move |result| {
            let _ = tx.send(BackgroundMsg::LibraryScan(result));
        });
    }

    /// Start a new map load when the current session is Parsing/ready; old in-flight map
    /// loads are keyed separately and never block this request (P1-1).
    pub fn load_map(&mut self, map_name: &str) {
        if map_name.is_empty() {
            return;
        }
        let Some(session_id) = self.loading.current_session() else {
            return;
        };
        let map_identity = match self.loading.state() {
            LoadState::Parsing { .. } | LoadState::LoadingMap { .. } | LoadState::Ready { .. } => {
                self.demo
                    .as_ref()
                    .filter(|demo| demo.map_name == map_name)
                    .map(|demo| demo.map_identity.clone())
                    .unwrap_or_else(|| {
                        MapIdentity::new(map_name, format!("maps/{map_name}.vpk"), 0)
                    })
            }
            _ => return,
        };
        let key = MapCacheKey::new(session_id, map_identity.clone());
        if let Some(loaded) = self.map_cache.take(&key) {
            if self.loading.map_loaded(session_id, map_identity.clone())
                == crate::loading::Reduction::Applied
            {
                self.map = Some(loaded);
                self.map_upload_pending = true;
                self.sync_loading_mirrors();
            }
            return;
        }
        if !self.in_flight_maps.begin(key.clone()) {
            return;
        }
        let Some(install) = self.install.clone() else {
            self.in_flight_maps.finish(&key);
            let error = LoadError::steam_not_found("未找到 CS2 安装目录，可在设置中手动指定。");
            if self
                .loading
                .map_failed(session_id, error.clone(), error.retryable)
                == crate::loading::Reduction::Applied
            {
                self.sync_loading_mirrors();
                self.status = "未找到 CS2 安装目录".into();
            }
            return;
        };
        if !install.map_exists(map_name) {
            self.in_flight_maps.finish(&key);
            let error = LoadError::map_resources_missing(map_name);
            if self
                .loading
                .map_failed(session_id, error.clone(), error.retryable)
                == crate::loading::Reduction::Applied
            {
                self.sync_loading_mirrors();
                self.status = "地图资源包缺失".into();
            }
            return;
        }
        self.loading_map = true;
        self.status =
            format!("正在从本机 CS2 资源构建 3D 地图：{map_name}（首次可能需要 20–60 秒）");
        let tx = self.tx.clone();
        let map_name = map_name.to_string();
        let map_for_worker = map_name.clone();
        let preview_size = preview_size_to_assets(self.render_settings.preview_texture_size);
        let token = self.loading.token_for(session_id);
        std::thread::spawn(move || {
            let load_started = Instant::now();
            if token.as_ref().is_some_and(|t| t.is_cancelled()) {
                return;
            }
            let result = (|| -> Result<LoadedMap, LoadError> {
                let mut vfs = Vfs::new();
                vfs.mount_cs2(&install, &map_for_worker)
                    .map_err(|e| LoadError::from_asset_error(e.to_string()))?;
                if token.as_ref().is_some_and(|t| t.is_cancelled()) {
                    return Err(LoadError::cancelled());
                }
                let scene = MapSceneSummary::load_with_options(
                    &vfs,
                    &map_for_worker,
                    demosight_assets::resource::MapLoadOptions { preview_size },
                )
                .map_err(|e| LoadError::from_asset_error(e.to_string()))?;
                let diagnostics = scene.diagnostics.clone();
                let exported_models = std::cell::RefCell::new(std::collections::HashMap::<
                    String,
                    Option<Vec<u8>>,
                >::new());
                let is_loadable = |path: &str| {
                    let mut exported = exported_models.borrow_mut();
                    exported
                        .entry(path.to_string())
                        .or_insert_with(|| {
                            demosight_assets::resource::export_agent_glb_with_preview(
                                &install,
                                path,
                                preview_size,
                            )
                        })
                        .is_some()
                };
                let ct_model = demosight_assets::model::select_model(
                    demosight_assets::model::AgentTeam::CounterTerrorist,
                    None,
                    is_loadable,
                );
                let t_model = demosight_assets::model::select_model(
                    demosight_assets::model::AgentTeam::Terrorist,
                    None,
                    is_loadable,
                );
                let ct_glb = ct_model.selected.as_ref().and_then(|candidate| {
                    exported_models
                        .borrow()
                        .get(&candidate.path)
                        .cloned()
                        .flatten()
                });
                let t_glb = t_model.selected.as_ref().and_then(|candidate| {
                    exported_models
                        .borrow()
                        .get(&candidate.path)
                        .cloned()
                        .flatten()
                });
                let animation = Some(Arc::new(
                    demosight_assets::animation::AnimationLibrary::load(&vfs),
                ));
                let collision_bvh = (!scene.collision.is_empty())
                    .then(|| Arc::new(demosight_render3d::Bvh::from_scene(&scene.collision)));
                Ok(LoadedMap {
                    scene: Arc::new(scene),
                    collision_bvh,
                    diagnostics,
                    ct_glb,
                    t_glb,
                    animation,
                    load_ms: load_started.elapsed().as_millis() as u64,
                    ct_model,
                    t_model,
                    model_plan: demosight_assets::model::ModelPlan::default(),
                })
            })();
            let _ = tx.send(BackgroundMsg::Map {
                session_id,
                map_identity,
                result,
            });
        });
    }

    /// Retry the last failed demo under a new session id. Non-retryable errors keep their
    /// failure state and produce no background work.
    pub fn retry_last(&mut self) {
        if !matches!(
            self.loading.state(),
            LoadState::Failed {
                retryable: true,
                ..
            }
        ) {
            return;
        }
        let Some(path) = self
            .loading
            .last_request()
            .map(|request| request.demo_path.clone())
        else {
            return;
        };
        self.open_demo(path);
    }

    pub fn poll_background(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                BackgroundMsg::DemoProgress {
                    session_id,
                    progress,
                } => {
                    if self.loading.current_session() != Some(session_id) {
                        continue;
                    }
                    self.loading_progress = progress.percent.clamp(0.0, 100.0);
                    self.loading_stage = progress.stage.label().to_string();
                }
                BackgroundMsg::Demo { session_id, result } => {
                    if self.loading.current_session() != Some(session_id) {
                        tracing::debug!(session = session_id.0, "discarding stale demo result");
                        continue;
                    }
                    match result {
                        Ok(loaded) => {
                            let identity = loaded.map_identity.clone();
                            if self.loading.demo_parsed(session_id, identity.clone())
                                != crate::loading::Reduction::Applied
                            {
                                continue;
                            }
                            self.demo_load_ms = Some(loaded.doc.load_time_ms());
                            let summary = loaded.doc.summary().clone();
                            self.clock = PlaybackClock::new(
                                summary.first_tick,
                                summary.last_tick,
                                summary.tick_rate,
                            );
                            self.ab_loop
                                .reset_for_demo(summary.first_tick.get(), summary.last_tick.get());
                            self.ab_loop
                                .set_pause_one_second(self.b1_settings.ab_loop_pause_one_second);
                            self.notes_hash =
                                Some(loaded.demo_hash.clone()).filter(|h| !h.is_empty());
                            if let Some(hash) = self.notes_hash.clone() {
                                let loaded_notes = self.notes_store.load(&hash);
                                self.notes = loaded_notes.notes;
                                self.notes_diag = loaded_notes.diagnostic;
                                if let Some(demo) = loaded.doc.path().file_name() {
                                    self.notes.path_hint = demo.to_string_lossy().to_string();
                                }
                                self.notes.map_name = loaded.map_name.clone();
                            } else {
                                self.notes = crate::notes::NotesFile::default();
                                self.notes_diag =
                                    Some("无法计算 demo 内容哈希；笔记暂不可用".into());
                            }
                            self.bookmark_editor =
                                crate::practice_ui::BookmarkEditorState::default();
                            if !self.is_export {
                                self.record_library_score_for_loaded_demo(&loaded);
                            }
                            self.projection = MapProjection::new(
                                loaded.bounds,
                                self.projection.canvas_w,
                                self.projection.canvas_h,
                            );
                            self.bands = loaded.bands.clone();
                            self.floor = None;
                            self.selected_player =
                                loaded.doc.players().first().map(|p| p.id.clone());
                            self.five_view_snapshots_tick = f64::NAN;
                            self.five_view.preferred_main = self.selected_player.clone();
                            self.input_panel_cache = InputPanelCache::new();
                            self.invalidate_scene_cache();
                            self.audio.reset_cursor();
                            self.map = None;
                            self.last_uploaded_map = None;
                            self.map_upload_pending = false;
                            self.selected_event = None;
                            self.floorplan_uploaded = false;
                            self.radar_uploaded = false;
                            let map = loaded.map_name.clone();
                            let path = loaded.doc.path().to_path_buf();
                            self.fire_effects_cache_key = None;
                            self.fire_effects = crate::fire_effects::FireEffectsModel::default();
                            self.flash_overlay_alpha = 0.0;
                            self.grenade_index = GrenadeIndex::build(loaded.doc.grenades());
                            self.audio_cursor = AudioCueCursor::build(loaded.doc.events());
                            self.audio_cursor_scratch.clear();
                            self.clip_demand =
                                crate::actor_animation::clip_demand_for_document(&loaded.doc);
                            let requests: Vec<demosight_assets::model::PlayerModelRequest> = loaded
                                .doc
                                .players()
                                .iter()
                                .filter_map(|player| {
                                    demosight_assets::model::agent_team_from_team(player.last_team)
                                        .map(|team| demosight_assets::model::PlayerModelRequest {
                                            player_key: player.id.display_key(),
                                            team,
                                            personal_path:
                                                demosight_assets::model::personal_model_from_demo(
                                                    player,
                                                ),
                                        })
                                })
                                .collect();
                            self.model_plan =
                                demosight_assets::model::resolve_model_plan(&requests, |_| true);
                            let mut weapon_ids = std::collections::BTreeMap::new();
                            for name in loaded.doc.tick_store().weapon_names.iter() {
                                if !name.is_empty() {
                                    let key = crate::world_items::normalize_weapon_key(name);
                                    let model_id = format!("weapon:{key}");
                                    weapon_ids.entry(key).or_insert(model_id);
                                }
                            }
                            weapon_ids
                                .entry("c4".to_string())
                                .or_insert("weapon:c4".to_string());
                            self.world_item_model_ids = weapon_ids;
                            self.world_item_timeline =
                                crate::world_items::build_world_item_timeline(
                                    &loaded.doc,
                                    &self.world_item_model_ids,
                                );
                            self.demo = Some(loaded);
                            self.status = format!(
                                "已加载 {} · {} 个事件 · {} 个回合 · {:.1} 秒",
                                summary.map_name,
                                summary.event_count,
                                summary.round_count,
                                summary.playback_time
                            );
                            if !self.is_export {
                                self.settings.add_recent(&path);
                                let _ = demosight_platform::save_settings(&self.settings);
                            }
                            if let Some(t) = self.pending_seek_tick.take() {
                                self.clock.seek(t as f64);
                                self.clock.pause();
                                self.invalidate_scene_cache();
                                self.audio.reset_cursor();
                                self.had_initial_seek = true;
                            }
                            self.sync_loading_mirrors();
                            self.load_map(&map);
                        }
                        Err(error) => {
                            if self
                                .loading
                                .demo_failed(session_id, error.clone(), error.retryable)
                                == crate::loading::Reduction::Applied
                            {
                                self.status = "回放加载失败".into();
                                tracing::error!(session = session_id.0, error = %error.detail, "demo load failed");
                                self.sync_loading_mirrors();
                            }
                        }
                    }
                }
                BackgroundMsg::LibraryScan(result) => {
                    if let Some(accepted) = self
                        .library_generation
                        .accept(self.library_generation.current(), result)
                    {
                        self.library_entries = accepted.entries;
                        self.library_diagnostics = accepted.diagnostics;
                        self.library_scanning = false;
                    }
                }
                BackgroundMsg::Map {
                    session_id,
                    map_identity,
                    result,
                } => {
                    let key = MapCacheKey::new(session_id, map_identity.clone());
                    if self.loading.current_session() != Some(session_id) {
                        self.in_flight_maps.finish(&key);
                        tracing::debug!(session = session_id.0, "discarding stale map result");
                        continue;
                    }
                    self.in_flight_maps.finish(&key);
                    if self.loading.state().session_id() != Some(session_id) {
                        continue;
                    }
                    match result {
                        Ok(loaded) => {
                            if self.loading.map_loaded(session_id, map_identity.clone())
                                != crate::loading::Reduction::Applied
                            {
                                continue;
                            }
                            self.animation = loaded.animation.clone();
                            // D2: retain only the clips demanded by this demo in the
                            // on-demand cache; the legacy library stays for A5 compatibility.
                            self.animation_cache.clear();
                            if let Some(library) = self.animation.as_deref() {
                                self.animation_cache.skeleton = library.skeleton.clone();
                                for key in &self.clip_demand.keys {
                                    if let Some(clip) = library.clips.get(key.as_str()) {
                                        self.animation_cache
                                            .clips
                                            .insert(key.clone(), clip.clone());
                                    }
                                }
                                self.animation_cache.loaded_count =
                                    self.animation_cache.clips.len();
                                self.animation_cache.requested_count =
                                    self.animation_cache.clips.len();
                            }
                            self.model_skeletons.clear();
                            let ct_path = loaded
                                .ct_model
                                .selected
                                .as_ref()
                                .map(|candidate| candidate.path.clone());
                            let t_path = loaded
                                .t_model
                                .selected
                                .as_ref()
                                .map(|candidate| candidate.path.clone());
                            if let Some(glb) = loaded.ct_glb.as_deref() {
                                let model_id = model_id_for_team(
                                    Team::CounterTerrorist,
                                    ct_path.as_deref(),
                                    t_path.as_deref(),
                                );
                                if let Some(skeleton) =
                                    demosight_assets::animation::parse_model_skeleton_from_glb(glb)
                                {
                                    self.model_skeletons.insert(model_id, skeleton);
                                }
                            }
                            if let Some(glb) = loaded.t_glb.as_deref() {
                                let model_id = model_id_for_team(
                                    Team::Terrorist,
                                    ct_path.as_deref(),
                                    t_path.as_deref(),
                                );
                                if let Some(skeleton) =
                                    demosight_assets::animation::parse_model_skeleton_from_glb(glb)
                                {
                                    self.model_skeletons.insert(model_id, skeleton);
                                }
                            }
                            for diag in loaded
                                .ct_model
                                .diagnostics
                                .iter()
                                .chain(loaded.t_model.diagnostics.iter())
                            {
                                tracing::warn!(diagnostic = %diag, "agent model selection fallback");
                            }
                            self.map_load_ms = Some(loaded.load_ms);
                            let scene = loaded.scene.clone();
                            self.status = format!(
                                "3D 地图已就绪：{} 个网格，{} 个模型，{} 个材质，{} 个贴图",
                                scene.static_meshes.len(),
                                scene.model_count,
                                scene.material_count,
                                scene.texture_count
                            );
                            // Store the active map in the bounded runtime cache, replacing
                            // any older session payload so memory can fall back after switches.
                            self.map_cache.clear();
                            self.map_cache.insert(key, loaded);
                            self.map = self
                                .map_cache
                                .take(&MapCacheKey::new(session_id, map_identity));
                            self.map_upload_pending = true;
                            self.floorplan_uploaded = false;
                            self.radar_uploaded = false;
                            self.sync_loading_mirrors();
                        }
                        Err(error) => {
                            if self
                                .loading
                                .map_failed(session_id, error.clone(), error.retryable)
                                == crate::loading::Reduction::Applied
                            {
                                self.status = "3D 地图加载失败（2D 与检查器仍可用）".into();
                                tracing::error!(session = session_id.0, error = %error.detail, "3D map load failed");
                                self.sync_loading_mirrors();
                            }
                        }
                    }
                }
                BackgroundMsg::WeaponModel {
                    session_id,
                    model_id,
                    prepared,
                    held,
                } => {
                    if self.loading.current_session() == Some(session_id) {
                        self.pending_model_uploads
                            .push_back(PendingModelUpload::Weapon {
                                session_id,
                                model_id,
                                prepared,
                                held,
                            });
                    }
                }
                BackgroundMsg::FirstPersonArms {
                    session_id,
                    skeleton,
                    arms,
                } => {
                    if self.loading.current_session() == Some(session_id) {
                        self.first_person_skeleton = Some(skeleton);
                        for (model_id, prepared, arm_skeleton) in arms.into_iter().rev() {
                            self.pending_model_uploads.push_front(
                                PendingModelUpload::FirstPersonArm {
                                    session_id,
                                    model_id,
                                    prepared,
                                    skeleton: arm_skeleton,
                                },
                            );
                        }
                    }
                }
                BackgroundMsg::Audio {
                    session_id,
                    result: Ok(data),
                } => {
                    if self.demo.as_ref().map(|d| d.session_id) != Some(session_id) {
                        continue;
                    }
                    self.audio_runtime.timeline = Some(data.timeline.clone());
                    self.audio_runtime.bank = Some(data.bank.clone());
                    self.audio_runtime.report = Some(data.report);
                    self.audio_runtime.bank_report = Some(data.bank_report);
                    self.audio_runtime.diagnostics = data.diagnostics;
                    self.audio_runtime.voice_available = data.voice_available;
                    self.audio = GameAudioEngine::new(data.timeline);
                    self.audio.reset_cursor();
                }
                BackgroundMsg::Audio {
                    session_id,
                    result: Err(e),
                } => {
                    if self.demo.as_ref().map(|d| d.session_id) != Some(session_id) {
                        continue;
                    }
                    self.audio_runtime
                        .diagnostics
                        .push(format!("真实音频加载失败：{e}"));
                    self.audio_runtime.timeline = None;
                }
            }
        }
        self.upload_one_pending_model();
    }

    pub(crate) fn upload_one_pending_model(&mut self) -> bool {
        let Some(renderer) = self.render3d.as_mut() else {
            return false;
        };
        let Some(item) = take_next_pending_upload(
            &mut self.pending_model_uploads,
            self.loading.current_session(),
        ) else {
            return false;
        };
        match item {
            PendingModelUpload::Weapon {
                model_id,
                prepared,
                held,
                ..
            } => {
                renderer.set_prepared_agent_model_for(&model_id, *prepared);
                self.held_weapons.insert(model_id, *held);
            }
            PendingModelUpload::FirstPersonArm {
                model_id,
                prepared,
                skeleton,
                ..
            } => {
                renderer.set_prepared_agent_model_for(&model_id, *prepared);
                self.arm_skeletons.insert(model_id, skeleton);
            }
        }
        // Also a paused scene shows it.
        self.invalidate_scene_cache();
        if !self.pending_model_uploads.is_empty()
            && let Some(ctx) = &self.egui_ctx
        {
            ctx.request_repaint();
        }
        true
    }

    /// Read the models of the weapons in this demo, and the first-person arms, in the
    /// background. The map is shown at once and the weapons appear as they are ready.
    pub(super) fn load_weapon_models(&mut self) {
        self.held_weapons.clear();
        self.arm_skeletons.clear();
        self.pending_model_uploads.clear();
        let (Some(session_id), Some(install), Some(map)) = (
            self.loading.current_session(),
            self.install.clone(),
            self.map.as_ref(),
        ) else {
            return;
        };
        let mut names: Vec<String> = self.world_item_model_ids.keys().cloned().collect();
        if names.iter().any(|name| name == "knife") && !names.iter().any(|name| name == "knife_t") {
            names.push("knife_t".to_string());
        }
        let agents: Vec<(String, String)> = [
            (Team::CounterTerrorist, &map.ct_model),
            (Team::Terrorist, &map.t_model),
        ]
        .into_iter()
        .filter_map(|(team, model)| {
            Some((arms_model_id(team), model.selected.as_ref()?.path.clone()))
        })
        .collect();
        let preview_size = preview_size_to_assets(self.render_settings.preview_texture_size);
        let token = self.loading.token_for(session_id);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let Some(source) =
                demosight_assets::weapons::WeaponSource::open(&install, preview_size)
            else {
                tracing::warn!("weapon models not available");
                return;
            };
            if let Some(skeleton) = source.first_person_skeleton() {
                let arms = agents
                    .into_iter()
                    .filter_map(|(id, path)| {
                        let arm = source.first_person_arms(&path)?;
                        let prepared = Box::new(demosight_render3d::PreparedAgentModel::from_glb(
                            &arm.glb, &id,
                        ));
                        Some((id, prepared, arm.skeleton))
                    })
                    .collect();
                let _ = tx.send(BackgroundMsg::FirstPersonArms {
                    session_id,
                    skeleton,
                    arms,
                });
            }
            let mut missing = Vec::new();
            for name in names {
                if token.as_ref().is_some_and(|token| token.is_cancelled()) {
                    return;
                }
                match source.weapon(&name) {
                    Some(model) => {
                        let model_id = format!("weapon:{}", model.name);
                        let prepared = Box::new(demosight_render3d::PreparedAgentModel::from_glb(
                            &model.glb,
                            &model.path,
                        ));
                        let held = Box::new(HeldWeapon {
                            grip: model.grip,
                            skeleton: model.skeleton,
                            clips: model.clips,
                        });
                        let _ = tx.send(BackgroundMsg::WeaponModel {
                            session_id,
                            model_id,
                            prepared,
                            held,
                        });
                    }
                    None => missing.push(name),
                }
            }
            tracing::info!(
                ms = started.elapsed().as_millis() as u64,
                ?missing,
                "weapon models read"
            );
        });
    }
}
