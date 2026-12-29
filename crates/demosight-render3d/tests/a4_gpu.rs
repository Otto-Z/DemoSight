//! A4 GPU acceptance probe: uses a headless wgpu device (if available) to drive the real
//! Render3d renderer through warmup + stable frames and assert zero new GPU buffers while
//! palette/instance upload counters keep advancing.

use demosight_assets::resource::{MapSceneSummary, MaterialTexture, SceneMesh};
use demosight_domain::{Team, WorldPoint};
use demosight_render3d::*;

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue, String)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("a4 headless gpu test"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue, format!("{} ({:?})", info.name, info.backend)))
}

fn dummy_scene() -> MapSceneSummary {
    let tri = SceneMesh {
        name: "ground".into(),
        material: Some("mat".into()),
        material_index: Some(0),
        positions: vec![
            [-500.0, -500.0, 0.0],
            [500.0, -500.0, 0.0],
            [0.0, 500.0, 0.0],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        indices: vec![0, 1, 2],
        transform: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        color: [1.0; 4],
        ..SceneMesh::default()
    };
    let mut scene = MapSceneSummary {
        map: "a4_test".into(),
        static_meshes: vec![tri],
        material_textures: vec![MaterialTexture {
            name: "mat".into(),
            width: 4,
            height: 4,
            rgba: vec![128; 4 * 4 * 4],
            role: "Albedo".into(),
        }],
        material_base_textures: vec![Some("mat".into())],
        material_normal_textures: vec![None],
        material_orm_textures: vec![None],
        ..Default::default()
    };
    scene.bounds = Some((
        WorldPoint::new(-500.0, -500.0, 0.0),
        WorldPoint::new(500.0, 500.0, 100.0),
    ));
    scene
}

fn actors(tick: usize) -> Vec<ActorVisual> {
    (0..10)
        .map(|i| ActorVisual {
            position: WorldPoint::new(-300.0 + i as f32 * 60.0, 100.0, 0.0),
            yaw_deg: (tick as f32 * 3.0 + i as f32 * 17.0) % 360.0,
            color: [0.8, 0.3, 0.3, 1.0],
            alive: true,
            is_local: false,
            animation_id: format!("a{i}"),
            model_id: "ct:test".into(),
        })
        .collect()
}

fn palettes(tick: usize) -> Vec<Option<Vec<[[f32; 4]; 3]>>> {
    let mut base = [[0.0f32; 4]; 3];
    base[0][0] = 1.0;
    base[1][1] = 1.0;
    base[2][2] = 1.0;
    let mut shifted = base;
    shifted[0][3] = (tick % 7) as f32 * 0.01;
    vec![Some(vec![shifted; 94]); 10]
}

fn effects(tick: usize) -> Vec<EffectVisual> {
    let mut out = Vec::new();
    for i in 0..8 {
        out.push(EffectVisual {
            position: WorldPoint::new(-400.0 + i as f32 * 90.0, 250.0, 20.0),
            radius: 80.0 + (tick % 5) as f32,
            color: [0.7, 0.75, 0.8, 0.25],
            kind: EffectKind::Smoke,
        });
    }
    for i in 0..4 {
        out.push(EffectVisual {
            position: WorldPoint::new(-200.0 + i as f32 * 100.0, 350.0, 5.0),
            radius: 60.0,
            color: [1.0, 0.4, 0.1, 0.6],
            kind: EffectKind::Fire,
        });
    }
    for i in 0..3 {
        out.push(EffectVisual {
            position: WorldPoint::new(-100.0 + i as f32 * 80.0, 50.0, 30.0 + tick as f32),
            radius: 8.0,
            color: [0.9, 0.9, 0.9, 1.0],
            kind: EffectKind::Grenade,
        });
    }
    out
}

#[test]
fn gpu_stable_frames_create_zero_buffers_while_uploads_advance() {
    let Some((device, queue, adapter_name)) = headless_device() else {
        println!("A4_GPU_SKIP: no headless wgpu adapter available in this session");
        return;
    };
    println!("A4_GPU_ADAPTER={adapter_name}");
    let mut renderer = Render3d::new(&device, &queue, [1280, 720]);
    assert!(renderer.msaa_enabled());
    assert_eq!(renderer.sample_count(), 4);
    let scene = dummy_scene();
    renderer.upload_scene(&scene.map, &scene.static_meshes);
    renderer.upload_materials(&scene);
    renderer.set_agent_model_for("ct:test", &minimal_skinned_glb(), "ct_test");
    let mut prev_palette_bytes = 0u64;
    let mut prev_effect_bytes = 0u64;
    for tick in 0..8usize {
        let a = actors(tick);
        let p = palettes(tick);
        let e = effects(tick);
        renderer.upload_skinned_actors(&a, &p);
        renderer.upload_effects(&e);
        renderer.render();
        device.poll(wgpu::PollType::wait_indefinitely()).ok();
        let stats = renderer.stats.clone();
        println!(
            "A4_GPU_FRAME tick={tick} buffers_created={} palette_uploads={} palette_bytes={} effect_bytes={} draw_calls={} chunks={}/{}",
            renderer.gpu_stats().buffers_created,
            stats.palette_uploads,
            stats.palette_bytes_uploaded,
            stats.effect_instance_bytes_uploaded,
            stats.draw_calls,
            stats.chunks_drawn,
            stats.chunks_total
        );
        if tick >= 2 {
            assert_eq!(renderer.gpu_stats().buffers_created, 0);
        }
        if tick > 0 {
            assert!(stats.palette_bytes_uploaded > prev_palette_bytes);
            assert!(stats.effect_instance_bytes_uploaded > prev_effect_bytes);
        }
        prev_palette_bytes = stats.palette_bytes_uploaded;
        prev_effect_bytes = stats.effect_instance_bytes_uploaded;
    }
    renderer.set_msaa_enabled(false);
    assert_eq!(renderer.sample_count(), 1);
    renderer.upload_skinned_actors(&actors(9), &palettes(9));
    renderer.upload_effects(&effects(9));
    renderer.render();
    let toggle_off_buffers = renderer.gpu_stats().buffers_created;
    renderer.upload_skinned_actors(&actors(10), &palettes(10));
    renderer.upload_effects(&effects(10));
    renderer.render();
    assert_eq!(renderer.gpu_stats().buffers_created, 0);
    println!("A4_GPU_MSAA toggle_off_rebuild_buffers={toggle_off_buffers} stable_after_toggle=0");
    renderer.set_msaa_enabled(true);
    assert_eq!(renderer.sample_count(), 4);
    renderer.upload_skinned_actors(&actors(11), &palettes(11));
    renderer.upload_effects(&effects(11));
    renderer.render();
    let toggle_on_buffers = renderer.gpu_stats().buffers_created;
    renderer.upload_skinned_actors(&actors(12), &palettes(12));
    renderer.upload_effects(&effects(12));
    renderer.render();
    assert_eq!(renderer.gpu_stats().buffers_created, 0);
    println!("A4_GPU_MSAA toggle_on_rebuild_buffers={toggle_on_buffers} stable_after_toggle=0");
}

#[test]
fn gpu_models_upload_once_and_palette_only_updates() {
    let Some((device, queue, _)) = headless_device() else {
        return;
    };
    let mut renderer = Render3d::new(&device, &queue, [320, 200]);
    let mut scene = dummy_scene();
    scene.static_meshes.clear();
    renderer.upload_scene(&scene.map, &[]);
    renderer.clear_agent_models();
    let glb = minimal_skinned_glb();
    renderer.set_agent_model_for("ct:test", &glb, "ct_test");
    assert_eq!(renderer.registered_agent_model_count(), 1);
    assert!(renderer.agent_model_has_skinned_parts("ct:test"));
    let a = actors(0);
    let p = palettes(0);
    renderer.upload_skinned_actors(&a, &p);
    renderer.render();
    let setup_buffers = renderer.gpu_stats().buffers_created;
    println!("A4_GPU_SETUP model_registration_buffers={setup_buffers}");
    renderer.upload_skinned_actors(&actors(1), &palettes(1));
    renderer.render();
    for tick in 2..6 {
        renderer.upload_skinned_actors(&actors(tick), &palettes(tick));
        renderer.render();
        assert_eq!(renderer.gpu_stats().buffers_created, 0);
        assert_eq!(renderer.registered_agent_model_count(), 1);
    }
}

#[test]
fn gpu_multipage_world_renders_under_default_limits_without_new_buffers() {
    let Some((device, queue, adapter_name)) = headless_device() else {
        println!("T4_2_GPU_SKIP: no headless wgpu adapter available in this session");
        return;
    };
    println!("T4_2_GPU_ADAPTER={adapter_name}");
    let mut renderer = Render3d::new(&device, &queue, [640, 360]);
    let mut scene = dummy_scene();
    scene.static_meshes.clear();
    for i in 0..8 {
        let x = -400.0 + i as f32 * 1200.0;
        scene.static_meshes.push(SceneMesh {
            name: format!("tile-{i}"),
            material: Some("mat".into()),
            material_index: Some(0),
            positions: vec![[x, -200.0, 0.0], [x + 80.0, -200.0, 0.0], [x, 200.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            lightmap_uvs: vec![[0.2, 0.3]; 3],
            indices: vec![0, 1, 2],
            transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            color: [1.0; 4],
            ..SceneMesh::default()
        });
    }
    // 512 bytes forces multiple vertex/index pages while staying far below Limits::default().
    renderer.upload_scene_with_max_buffer_bytes("multipage_test", &scene.static_meshes, 512);
    assert!(renderer.world_mesh_page_count() > 1);
    assert_eq!(
        renderer.lightmap_uv_gpu_bytes(),
        8 * 3 * std::mem::size_of::<[f32; 2]>()
    );
    renderer.upload_materials(&scene);
    renderer.render();
    renderer.render();
    device.poll(wgpu::PollType::wait_indefinitely()).ok();
    assert_eq!(renderer.gpu_stats().buffers_created, 0);
    assert_eq!(renderer.stats.chunks_total, 8);
}

#[test]
fn gpu_five_viewports_render_shared_scene_without_new_buffers() {
    let Some((device, queue, adapter_name)) = headless_device() else {
        println!("B5_GPU_SKIP: no headless wgpu adapter available in this session");
        return;
    };
    println!("B5_GPU_ADAPTER={adapter_name}");
    let mut renderer = Render3d::new(&device, &queue, [1280, 720]);
    assert_eq!(renderer.viewport_count(), FIVE_VIEW_COUNT);
    renderer.configure_five_views([1280, 720], [320, 180]);
    let scene = dummy_scene();
    renderer.upload_scene(&scene.map, &scene.static_meshes);
    renderer.upload_materials(&scene);
    renderer.set_agent_model_for("ct:test", &minimal_skinned_glb(), "ct_test");
    for index in 0..FIVE_VIEW_COUNT {
        let mut camera = Camera::default();
        camera.free.position = WorldPoint::new(120.0 * index as f32, -200.0, 80.0);
        camera.free.yaw_deg = 20.0 * index as f32;
        camera.free.pitch_deg = -5.0;
        *renderer.viewport_camera_mut(index).unwrap() = camera;
    }
    let main_size = renderer.viewport_size(0).unwrap();
    let small_size = renderer.viewport_size(1).unwrap();
    assert_eq!(main_size, [1280, 720]);
    assert_eq!(small_size, [320, 180]);
    assert!(renderer.viewport_quality(0).unwrap().msaa);
    assert_eq!(
        renderer.viewport_quality(0).unwrap().effects,
        EffectLevel::Full
    );
    for index in 1..FIVE_VIEW_COUNT {
        let q = renderer.viewport_quality(index).unwrap();
        assert!(!q.msaa);
        assert_eq!(q.effects, EffectLevel::Reduced);
        assert_eq!(q.max_fps, Some(30));
    }
    renderer.upload_skinned_actors(&actors(0), &palettes(0));
    renderer.upload_effects(&effects(0));
    renderer.render_all();
    device.poll(wgpu::PollType::wait_indefinitely()).ok();
    assert_eq!(renderer.stats.viewports_rendered, FIVE_VIEW_COUNT);
    assert_eq!(renderer.viewport_stats(0).unwrap().viewport_index, 0);
    for index in 1..FIVE_VIEW_COUNT {
        assert_eq!(
            renderer.viewport_stats(index).unwrap().viewport_index,
            index
        );
        assert_eq!(
            renderer.viewport_stats(index).unwrap().viewports_rendered,
            0
        );
    }
    for _ in 0..4 {
        renderer.upload_skinned_actors(&actors(1), &palettes(1));
        renderer.upload_effects(&effects(1));
        renderer.render_all();
        assert_eq!(renderer.gpu_stats().buffers_created, 0);
    }
    println!(
        "B5_GPU_FRAME viewports={} main={}x{} small={}x{} small_msaa={} small_effects={:?} small_fps={:?} buffers_created=0",
        renderer.stats.viewports_rendered,
        main_size[0],
        main_size[1],
        small_size[0],
        small_size[1],
        renderer.viewport_quality(1).unwrap().msaa,
        renderer.viewport_quality(1).unwrap().effects,
        renderer.viewport_quality(1).unwrap().max_fps,
    );
}

fn minimal_skinned_glb() -> Vec<u8> {
    let mut bin = Vec::new();
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0]; 3];
    let uvs: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let joints: [[u16; 4]; 3] = [[0, 0, 0, 0]; 3];
    let weights: [[f32; 4]; 3] = [[1.0, 0.0, 0.0, 0.0]; 3];
    let indices: [u16; 3] = [0, 1, 2];
    fn add(bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
        let offset = bin.len();
        bin.extend_from_slice(bytes);
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        (offset, bytes.len())
    }
    let p_off = add(&mut bin, bytemuck::cast_slice(&positions));
    let n_off = add(&mut bin, bytemuck::cast_slice(&normals));
    let u_off = add(&mut bin, bytemuck::cast_slice(&uvs));
    let j_off = add(&mut bin, bytemuck::cast_slice(&joints));
    let w_off = add(&mut bin, bytemuck::cast_slice(&weights));
    let i_off = add(&mut bin, bytemuck::cast_slice(&indices));
    let doc = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer":0,"byteOffset":p_off.0,"byteLength":p_off.1},
            {"buffer":0,"byteOffset":n_off.0,"byteLength":n_off.1},
            {"buffer":0,"byteOffset":u_off.0,"byteLength":u_off.1},
            {"buffer":0,"byteOffset":j_off.0,"byteLength":j_off.1},
            {"buffer":0,"byteOffset":w_off.0,"byteLength":w_off.1},
            {"buffer":0,"byteOffset":i_off.0,"byteLength":i_off.1}
        ],
        "accessors": [
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"},
            {"bufferView":2,"componentType":5126,"count":3,"type":"VEC2"},
            {"bufferView":3,"componentType":5123,"count":3,"type":"VEC4"},
            {"bufferView":4,"componentType":5126,"count":3,"type":"VEC4"},
            {"bufferView":5,"componentType":5123,"count":3,"type":"SCALAR"}
        ],
        "materials": [{"name":"mat","pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "textures": [{"source":0}],
        "images": [{"uri":"mat.png"}],
        "meshes": [{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"JOINTS_0":3,"WEIGHTS_0":4},"indices":5,"material":0}]}],
        "nodes": [{"mesh":0}],
        "scenes": [{"nodes":[0]}],
        "scene": 0
    });
    let mut json = serde_json::to_vec(&doc).unwrap();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    let total = 12 + 8 + json.len() + 8 + bin.len();
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

fn pixels(renderer: &mut Render3d) -> Vec<[u8; 4]> {
    renderer.render();
    let texture = renderer.viewport_texture(0).unwrap();
    let [width, height] = [texture.width(), texture.height()];
    let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(width * 4 * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    renderer.queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
    renderer
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    bytemuck::cast_slice(&mapped).to_vec()
}

/// Choosing to see players through walls once ended the program.
#[test]
fn a_player_shows_through_a_wall_when_asked_to() {
    let Some((device, queue, _)) = headless_device() else {
        return;
    };
    let mut renderer = Render3d::new(&device, &queue, [256, 256]);
    renderer.camera.set_mode(CameraMode::Free);
    renderer.camera.transition = None;
    renderer.camera.free.position = WorldPoint::ZERO;
    renderer.camera.free.yaw_deg = 0.0;
    renderer.camera.free.pitch_deg = 0.0;
    renderer.clear_agent_models();
    renderer.set_agent_model_for("ct:test", &minimal_skinned_glb(), "ct_test");
    let mut actor = actors(0).remove(0);
    actor.position = WorldPoint::new(200.0, 0.0, -30.0);
    actor.yaw_deg = 45.0;
    let large = [
        [80.0, 0.0, 0.0, 0.0],
        [0.0, 80.0, 0.0, 0.0],
        [0.0, 0.0, 80.0, 0.0],
    ];
    let palette = [Some(vec![large; 94])];
    let actor = std::slice::from_ref(&actor);

    let wall = SceneMesh {
        positions: vec![
            [100.0, -400.0, -400.0],
            [100.0, 400.0, -400.0],
            [100.0, 400.0, 400.0],
            [100.0, -400.0, 400.0],
        ],
        normals: vec![[-1.0, 0.0, 0.0]; 4],
        uvs: vec![[0.0; 2]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..dummy_scene().static_meshes.remove(0)
    };
    for msaa in [true, false] {
        renderer.set_msaa_enabled(msaa);

        // In plain sight nothing changes.
        renderer.upload_scene("open", &[]);
        renderer.upload_skinned_actors(&[], &[]);
        let nobody = pixels(&mut renderer);
        renderer.upload_skinned_actors(actor, &palette);
        let seen = pixels(&mut renderer);
        assert!(nobody != seen, "the player must be visible");
        let slot = renderer.skinned_slot_of("a0").unwrap();
        renderer.upload_outline_actors(&[(slot, Team::CounterTerrorist)]);
        assert!(seen == pixels(&mut renderer), "a player in sight changed");

        renderer.upload_outline_actors(&[]);
        renderer.upload_scene("wall", std::slice::from_ref(&wall));
        let hidden = pixels(&mut renderer);
        renderer.upload_outline_actors(&[(slot, Team::CounterTerrorist)]);
        let counter = pixels(&mut renderer);
        assert_eq!(renderer.stats.outline_draws, 1);
        renderer.upload_outline_actors(&[(slot, Team::Terrorist)]);
        let terrorist = pixels(&mut renderer);
        let changed = |shown: &[[u8; 4]]| -> Vec<[u8; 4]> {
            shown
                .iter()
                .zip(&hidden)
                .filter(|(now, before)| now != before)
                .map(|(now, _)| *now)
                .collect()
        };
        let (counter, terrorist) = (changed(&counter), changed(&terrorist));
        assert!(counter.len() > 500, "only {} pixels", counter.len());
        let blue = counter.iter().filter(|p| p[2] > p[0]).count();
        let gold = terrorist.iter().filter(|p| p[0] > p[2]).count();
        assert!(blue * 10 > counter.len() * 9);
        assert!(gold * 10 > terrorist.len() * 9);

        // The camera inside a head does not show that head.
        renderer.set_hidden_actor(0, Some("a0".into()));
        assert!(hidden == pixels(&mut renderer));
        renderer.set_hidden_actor(0, None);
        renderer.upload_outline_actors(&[]);
    }
}
/// N9: flames, smoke and the backdrop keep the bind groups they made for a view. Drawing again at
/// the same size must not make new ones; changing the size, MSAA or the scene must still work and
/// must draw again, with fire and smoke in sight.
#[test]
fn gpu_flames_smoke_and_backdrop_survive_a_resize_and_an_msaa_change() {
    let Some((device, queue, adapter_name)) = headless_device() else {
        return;
    };
    println!("N9_GPU_ADAPTER={adapter_name}");
    let mut renderer = Render3d::new(&device, &queue, [640, 360]);
    let scene = dummy_scene();
    renderer.upload_scene(&scene.map, &scene.static_meshes);
    renderer.upload_materials(&scene);
    renderer.camera.free.position = WorldPoint::new(0.0, -200.0, 60.0);
    renderer.camera.free.yaw_deg = 90.0;
    renderer.camera.free.pitch_deg = 0.0;
    let fire: Vec<demosight_render3d::flames::FlameVisual> = (0..9)
        .map(|i| demosight_render3d::flames::FlameVisual {
            position: WorldPoint::new(-40.0 + i as f32 * 10.0, 80.0, 0.0),
            strength: 1.0,
            seed: i as f32,
            seconds: 3.0,
        })
        .collect();
    let shape =
        demosight_render3d::smoke::SmokeShape::new(WorldPoint::new(0.0, 120.0, 0.0), |_, to| {
            to.z < 0.0
        });
    let smoke = vec![demosight_render3d::smoke::SmokeVisual {
        shape: std::sync::Arc::new(shape),
        grown: 1.0,
        density: 1.0,
        age: 2.0,
        tint: [1.0, 1.0, 1.0],
        cut: [0.0; 4],
    }];
    let mut backdrop = Backdrop::new(&device, &queue);
    let mut backdrop_groups = 0usize;
    let mut draw =
        |renderer: &mut Render3d, size: [u32; 2], backdrop: &mut Backdrop| -> Vec<[u8; 4]> {
            let view = renderer
                .viewport_texture_view(0)
                .expect("main view")
                .clone();
            let renewed = backdrop.draw(
                size,
                &[BackdropPicture {
                    view: &view,
                    place: [0.0, 0.0, size[0] as f32, size[1] as f32],
                    white: 0.0,
                }],
                BackdropShade::default(),
                4.0,
            );
            if renewed {
                backdrop_groups += 1;
            }
            renderer.upload_flames(&fire);
            renderer.upload_smokes(&smoke);
            renderer.begin_frame_gpu_allocations();
            renderer.render();
            renderer
                .device
                .poll(wgpu::PollType::wait_indefinitely())
                .ok();
            pixels(renderer)
        };

    // First size: the first frames make the groups; later frames at the same size make none.
    let first = draw(&mut renderer, [640, 360], &mut backdrop);
    let second = draw(&mut renderer, [640, 360], &mut backdrop);
    assert_eq!(first, second, "the same view draws the same picture");
    assert_eq!(renderer.gpu_stats().buffers_created, 0);
    let _ = draw(&mut renderer, [640, 360], &mut backdrop);
    assert_eq!(renderer.gpu_stats().buffers_created, 0);

    // A new size: draw again without error and with fire or smoke visible.
    renderer.resize_viewport(0, [768, 432]);
    let bigger = draw(&mut renderer, [768, 432], &mut backdrop);
    assert_eq!(bigger.len(), 768 * 432);
    assert!(
        bigger.iter().any(|pixel| pixel != &[0, 0, 0, 0]),
        "not blank"
    );
    let _ = draw(&mut renderer, [768, 432], &mut backdrop);
    assert_eq!(
        renderer.gpu_stats().buffers_created,
        0,
        "groups kept after resize"
    );
    let _ = draw(&mut renderer, [768, 432], &mut backdrop);
    assert_eq!(renderer.gpu_stats().buffers_created, 0);

    // MSAA off and on again: still draws.
    for msaa in [false, true] {
        renderer.set_msaa_enabled(msaa);
        let shown = draw(&mut renderer, [768, 432], &mut backdrop);
        assert_eq!(shown.len(), 768 * 432);
        let _ = draw(&mut renderer, [768, 432], &mut backdrop);
        assert_eq!(
            renderer.gpu_stats().buffers_created,
            0,
            "groups kept after msaa"
        );
    }
    // A new scene: the old scene's groups are not used with the new scene's views.
    renderer.upload_scene("again", &scene.static_meshes);
    renderer.upload_materials(&scene);
    let _ = draw(&mut renderer, [768, 432], &mut backdrop);
    let _ = draw(&mut renderer, [768, 432], &mut backdrop);
    assert_eq!(renderer.gpu_stats().buffers_created, 0);
    // Fewer pictures: the groups of the ones that are gone are dropped.
    let _ = backdrop.draw([768, 432], &[], BackdropShade::default(), 4.0);
    assert!(backdrop.view().is_some());
    println!(
        "N9_GPU_OK first={}x{} backdrop_renewals={}",
        first.len(),
        bigger.len() / 768,
        backdrop_groups
    );
}
