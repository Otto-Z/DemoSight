//! Renders small scenes on a headless device and looks at the pixels, for mistakes that
//! counters cannot show: which transform an object was drawn with, and what alpha did.

use demosight_assets::resource::{
    MapSceneSummary, MapSun, MaterialAlpha, MaterialTexture, SceneMesh,
};
use demosight_assets::sky::MapSky;
use demosight_assets::surface::{Blending, Facing, IN_RELIEF, Layer, Layers, Level, Seam, SeamWay};
use demosight_domain::WorldPoint;
use demosight_render3d::flames::FlameVisual;
use demosight_render3d::smoke::{SmokeShape, SmokeVisual};
use demosight_render3d::*;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, PoisonError};

const SIZE: u32 = 256;

/// One test at a time: with many devices at once some drivers wait for each other forever.
static DEVICE: Mutex<()> = Mutex::new(());

struct OnlyRenderer {
    renderer: Render3d,
    _turn: MutexGuard<'static, ()>,
}

impl Deref for OnlyRenderer {
    type Target = Render3d;
    fn deref(&self) -> &Render3d {
        &self.renderer
    }
}

impl DerefMut for OnlyRenderer {
    fn deref_mut(&mut self) -> &mut Render3d {
        &mut self.renderer
    }
}

fn renderer() -> Option<OnlyRenderer> {
    let turn = DEVICE.lock().unwrap_or_else(PoisonError::into_inner);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("scene pixel test"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    let mut renderer = Render3d::new(&device, &queue, [SIZE, SIZE]);
    // At the origin, looking along +X.
    renderer.camera.set_mode(CameraMode::Free);
    renderer.camera.transition = None;
    renderer.camera.free.position = WorldPoint::ZERO;
    renderer.camera.free.yaw_deg = 0.0;
    renderer.camera.free.pitch_deg = 0.0;
    Some(OnlyRenderer {
        renderer,
        _turn: turn,
    })
}

fn pixels(renderer: &mut Render3d) -> Vec<[u8; 4]> {
    renderer.render();
    let bytes_per_row = SIZE * 4;
    let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(bytes_per_row * SIZE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let texture = renderer.viewport_texture(0).unwrap();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(SIZE),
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

fn center(renderer: &mut Render3d) -> [u8; 4] {
    pixels(renderer)[(SIZE / 2 * SIZE + SIZE / 2) as usize]
}

/// A square facing the camera at distance `x`, using material `index`.
fn wall(x: f32, index: usize, color: [f32; 4]) -> SceneMesh {
    SceneMesh {
        name: format!("wall{index}"),
        material_index: Some(index),
        positions: vec![
            [x, -200.0, -200.0],
            [x, 200.0, -200.0],
            [x, 200.0, 200.0],
            [x, -200.0, 200.0],
        ],
        normals: vec![[-1.0, 0.0, 0.0]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        transform: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        color,
        ..SceneMesh::default()
    }
}

/// A red wall whose texture has the given alpha, in front of a green opaque wall.
fn red_over_green(alpha: MaterialAlpha, texture_alpha: u8, factor: f32) -> MapSceneSummary {
    let texture = |name: &str, rgba: [u8; 4]| MaterialTexture {
        name: name.into(),
        width: 4,
        height: 4,
        rgba: rgba.repeat(16),
        role: "Colour".into(),
    };
    MapSceneSummary {
        map: "pixels".into(),
        static_meshes: vec![
            wall(200.0, 0, [1.0, 1.0, 1.0, factor]),
            wall(300.0, 1, [1.0; 4]),
        ],
        material_textures: vec![
            texture("red", [255, 0, 0, texture_alpha]),
            texture("green", [0, 255, 0, 255]),
        ],
        material_base_textures: vec![Some("red".into()), Some("green".into())],
        material_normal_textures: vec![None; 2],
        material_orm_textures: vec![None; 2],
        material_alpha: vec![alpha, MaterialAlpha::Opaque],
        ..Default::default()
    }
}

fn center_of(renderer: &mut Render3d, scene: &MapSceneSummary) -> [u8; 4] {
    renderer.upload_scene(&scene.map, &scene.static_meshes);
    renderer.upload_materials(scene);
    center(renderer)
}

#[test]
fn material_alpha_decides_whether_the_wall_behind_shows() {
    let Some(mut renderer) = renderer() else {
        println!("PIXELS_SKIP: no headless wgpu adapter available in this session");
        return;
    };
    let mut look = |alpha, texture_alpha, factor| {
        let [r, g, _, a] = center_of(&mut renderer, &red_over_green(alpha, texture_alpha, factor));
        assert_eq!(a, 255, "the image itself must stay opaque");
        (r > 60, g > 60)
    };
    // Opaque materials often keep other data in the alpha channel; it must not matter.
    assert_eq!(look(MaterialAlpha::Opaque, 0, 1.0), (true, false));
    assert_eq!(look(MaterialAlpha::Mask, 0, 0.5), (false, true));
    assert_eq!(look(MaterialAlpha::Mask, 255, 0.5), (true, false));
    assert_eq!(look(MaterialAlpha::Mask, 100, 0.25), (true, false));
    assert_eq!(look(MaterialAlpha::Blend, 0, 1.0), (false, true));
    assert_eq!(look(MaterialAlpha::Blend, 128, 1.0), (true, true));
}

/// Cloth is often two sheets, one for each side, that lie closer together than the depth can tell.
#[test]
fn the_back_of_a_sheet_does_not_cover_the_front_of_the_next() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    let green = scene.static_meshes[1].positions[0][0];
    for corner in &mut scene.static_meshes[0].positions {
        corner[0] = green - 1.0;
    }
    let [r, g, ..] = center_of(&mut renderer, &scene);
    assert!(r > g, "the sheet in front, seen from its front: {r} {g}");
    scene.static_meshes[0].normals.fill([1.0, 0.0, 0.0]);
    let [r, g, ..] = center_of(&mut renderer, &scene);
    assert!(g > r, "seen from its back: {r} {g}");
    // Well in front of the other it still covers it.
    for corner in &mut scene.static_meshes[0].positions {
        corner[0] = green - 20.0;
    }
    let [r, g, ..] = center_of(&mut renderer, &scene);
    assert!(r > g, "far in front: {r} {g}");
}

#[test]
fn material_colour_tints_the_texture() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    scene.static_meshes[0].color = [0.0, 1.0, 1.0, 1.0];
    assert!(center_of(&mut renderer, &scene)[0] < 60);
}

#[test]
fn a_masked_tint_leaves_the_rest_of_the_texture() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    for (mask, stays_red) in [(0, true), (255, false)] {
        let mut scene = red_over_green(MaterialAlpha::Opaque, mask, 0.0);
        scene.static_meshes[0].color = [0.0, 1.0, 1.0, 0.0];
        assert_eq!(center_of(&mut renderer, &scene)[0] > 60, stays_red);
    }
}

/// Below zero the vertex alpha asks for the hue of the vertex and the brightness of the texture.
#[test]
fn a_recoloured_texture_keeps_only_its_brightness_where_the_mask_is() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |texel: [u8; 3], mask: u8, amount: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, mask, 1.0);
        scene.material_textures[0].rgba = [texel[0], texel[1], texel[2], mask].repeat(16);
        scene.static_meshes[0].color = [0.0, 0.0, 6.0, -amount];
        let [r, _, b, _] = center_of(&mut renderer, &scene);
        (r > 60, b > 60)
    };
    let red = [255, 0, 0];
    assert_eq!(look(red, 0, 1.0), (true, false));
    assert_eq!(look(red, 255, 1.0), (false, true));
    assert_eq!(look(red, 255, 0.5), (true, true));
    assert_eq!(look([0; 3], 255, 1.0), (false, false), "black stays black");
}

const LEVEL: Level = Level {
    scale: 1.0,
    zero: 0.5,
};

fn layer(texture: &str) -> Layer {
    Layer {
        texture: texture.into(),
        uv: [1.0, 1.0, 0.0, 0.0],
        apart: false,
        tinted: 1.0,
        level: LEVEL,
        softness: 0.2,
        weight_below: 1.0,
        thinned: 0.0,
        overlay: 0.0,
        covers: 1.0,
        facing: None,
        seam: None,
    }
}

#[test]
fn vertices_tint_each_layer_as_much_as_it_takes() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |paint: f32, tinted: [f32; 2]| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 128, 1.0);
        for texture in &mut scene.material_textures {
            texture.rgba = [255, 255, 255, 128].repeat(16);
        }
        scene.static_meshes[0].blend = vec![paint; 4];
        scene.static_meshes[0].tints = vec![[1.0, 0.0, 0.0, 1.0]; 4];
        scene.material_layers = vec![
            Some(Layers {
                tinted: tinted[0],
                level: LEVEL,
                blending: Blending::Heights,
                second: Layer {
                    tinted: tinted[1],
                    ..layer("green")
                },
                third: None,
            }),
            None,
        ];
        let [r, g, _, _] = center_of(&mut renderer, &scene);
        assert!(r > 60);
        g > 60
    };
    assert!(!look(0.0, [1.0, 0.0]) && look(1.0, [1.0, 0.0]));
    assert!(look(0.0, [0.0, 1.0]) && !look(1.0, [0.0, 1.0]));
    let mut scene = red_over_green(MaterialAlpha::Blend, 255, 1.0);
    scene.static_meshes[0].tints = vec![[1.0, 1.0, 1.0, 0.0]; 4];
    let [r, g, _, _] = center_of(&mut renderer, &scene);
    assert!(r < 60 && g > 60, "painted away");
}

#[test]
fn a_texture_that_does_not_repeat_ends_with_its_last_pixels() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // Red above and green below; the wall shows what comes after the bottom.
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    scene.material_textures[0].rgba =
        [[255, 0, 0, 255].repeat(8), [0, 255, 0, 255].repeat(8)].concat();
    scene.static_meshes[0].uvs = vec![[0.5, 1.2]; 4];
    let mut look = |clamps| {
        scene.material_clamps = vec![clamps, [false; 2]];
        let [r, g, _, _] = center_of(&mut renderer, &scene);
        (r > 60, g > 60)
    };
    assert_eq!(look([false, false]), (true, false));
    assert_eq!(look([true, false]), (true, false));
    assert_eq!(look([false, true]), (false, true));
}

#[test]
fn weapons_and_items_do_not_move_the_players() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let actor = ActorVisual {
        position: WorldPoint::new(200.0, 0.0, -40.0),
        yaw_deg: 0.0,
        color: [0.9, 0.2, 0.2, 1.0],
        alive: true,
        is_local: false,
        animation_id: "a".into(),
        model_id: "ct:test".into(),
    };
    let empty = pixels(&mut renderer);
    renderer.upload_actors(std::slice::from_ref(&actor));
    let alone = pixels(&mut renderer);
    assert_ne!(empty, alone, "the player must be visible");

    // All of these are behind the camera, so the image must not change.
    let behind = WorldPoint::new(-500.0, 0.0, 0.0);
    renderer.upload_weapon_instances(&[WeaponVisual {
        model_id: "weapon:none".into(),
        position: behind,
        yaw_deg: 90.0,
        attachment: [[0.0; 4]; 3],
        owner: "a".into(),
    }]);
    renderer.upload_world_items(&[WorldItemVisual {
        kind: WorldItemKind::Weapon,
        model_id: "weapon:none".into(),
        position: behind,
        yaw_deg: 90.0,
        angles: None,
        estimated: false,
    }]);
    assert!(alone == pixels(&mut renderer), "a weapon moved the player");
}

#[test]
fn looking_down_shows_the_floor_and_looking_up_does_not() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut floor = wall(0.0, 0, [1.0; 4]);
    floor.positions = vec![
        [-900.0, -900.0, -60.0],
        [900.0, -900.0, -60.0],
        [900.0, 900.0, -60.0],
        [-900.0, 900.0, -60.0],
    ];
    floor.normals = vec![[0.0, 0.0, 1.0]; 4];
    renderer.upload_scene("floor", &[floor]);
    // Pitch as demos record it: positive is down.
    renderer.camera.free.pitch_deg = -40.0;
    let sky = center(&mut renderer);
    renderer.camera.free.pitch_deg = 40.0;
    assert_ne!(center(&mut renderer), sky);
}

#[test]
fn a_loaded_map_has_a_daylight_sky_that_does_not_cover_it() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    let [r, g, b, _] = center_of(&mut renderer, &scene);
    assert!(r > 60 && g < 60 && b < 60, "wall: {r},{g},{b}");
    scene.static_meshes.truncate(1);
    renderer.upload_scene(&scene.map, &scene.static_meshes);
    renderer.camera.free.pitch_deg = -80.0;
    let [r, g, b, _] = center(&mut renderer);
    assert!(b > 150 && b > g && g > r, "sky overhead: {r},{g},{b}");
    renderer.camera.free.pitch_deg = 80.0;
    let [r, g, b, _] = center(&mut renderer);
    assert!(b < 150, "below the horizon: {r},{g},{b}");
}

#[test]
fn a_roof_keeps_the_sun_off_the_floor() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let level = |x: f32, y: f32, z: f32, half: f32| {
        let mut mesh = wall(0.0, 1, [0.5, 0.5, 0.5, 1.0]);
        mesh.positions = vec![
            [x - half, y - half, z],
            [x + half, y - half, z],
            [x + half, y + half, z],
            [x - half, y + half, z],
        ];
        mesh.normals = vec![[0.0, 0.0, 1.0]; 4];
        mesh
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    // The sun stands straight above. The camera looks down at the floor from under the roof.
    scene.sun = Some(MapSun {
        pitch_deg: 89.0,
        yaw_deg: 0.0,
        color: [255.0; 3],
        baked_shadow_index: -1,
    });
    renderer.camera.free.pitch_deg = 80.0;
    scene.static_meshes = vec![level(0.0, 0.0, -100.0, 500.0)];
    let [_, outside, ..] = center_of(&mut renderer, &scene);
    scene.static_meshes.push(level(0.0, 0.0, 100.0, 80.0));
    let [_, inside, ..] = center_of(&mut renderer, &scene);
    assert!(inside > 60 && inside + 50 < outside, "{inside} {outside}");
    // The roof is not over all of the floor.
    renderer.camera.free.position = WorldPoint::new(300.0, 0.0, 0.0);
    assert_eq!(center(&mut renderer)[1], outside);
}

#[test]
fn a_surface_without_a_material_is_drawn_in_its_colour() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    scene.static_meshes[0].material_index = None;
    scene.static_meshes[0].color = [0.0, 0.0, 1.0, 1.0];
    let [r, g, b, _] = center_of(&mut renderer, &scene);
    assert!(b > 60 && r < 60 && g < 60, "{r},{g},{b}");
}

#[test]
fn a_map_without_a_sun_has_a_grey_sky() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    scene.static_meshes[0].positions = vec![[200.0, -200.0, -90.0]; 4];
    scene.static_meshes.truncate(1);
    scene.sun = Some(MapSun {
        pitch_deg: 14.6,
        yaw_deg: 215.8,
        color: [0.0; 3],
        baked_shadow_index: -1,
    });
    renderer.camera.free.pitch_deg = -40.0;
    let [r, _, b, _] = center_of(&mut renderer, &scene);
    assert!(b > 60 && b - r < 30, "{r} {b}");
}

#[test]
fn a_line_past_the_eye_does_not_cover_the_picture() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    renderer.upload_scene(&scene.map, &scene.static_meshes);
    renderer.upload_materials(&scene);
    let mut covered = |start, end| {
        let line = effect_line_from_world(start, end, 2.2, [0.0, 0.0, 1.0, 1.0]);
        renderer.upload_effect_lines(&[line]);
        let blue = |pixel: &&[u8; 4]| pixel[2] > 128;
        pixels(&mut renderer).iter().filter(blue).count()
    };
    // From the eye, and from where the eye was a moment ago.
    for start in [[0.0; 3], [-1.0, 0.5, 0.0], [2.0, -0.5, 0.2]] {
        let count = covered(start, [190.0, 0.0, 0.0]);
        assert!(count < 1000, "{start:?} covers {count}");
    }
    let across = covered([100.0, -90.0, 0.0], [100.0, 90.0, 0.0]);
    assert!(across > 150, "a line in front of the eye is seen: {across}");
}

#[test]
fn the_second_layer_shows_where_it_is_painted() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |paint: f32, heights: [u8; 2], thinned: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, heights[0], 1.0);
        scene.static_meshes[0].blend = vec![paint; 4];
        scene.material_textures[1].rgba = [0, 255, 0, heights[1]].repeat(16);
        scene.material_layers = vec![
            Some(Layers {
                tinted: 1.0,
                level: LEVEL,
                blending: Blending::Heights,
                second: Layer {
                    uv: [2.0, 2.0, 0.0, 0.0],
                    thinned,
                    ..layer("green")
                },
                third: None,
            }),
            None,
        ];
        // Only the first wall may be what makes the picture green.
        scene.static_meshes.truncate(1);
        let [r, g, _, _] = center_of(&mut renderer, &scene);
        (r > 60, g > 60)
    };
    for heights in [[0, 255], [255, 0]] {
        assert_eq!(look(0.0, heights, 0.0), (true, false));
        assert_eq!(look(1.0, heights, 0.0), (false, true));
    }
    assert_eq!(look(0.5, [128; 2], 0.0), (true, true));
    assert_eq!(look(0.5, [0, 255], 0.0), (false, true));
    assert_eq!(look(0.5, [255, 0], 0.0), (true, false));
    // Some layers wear off where they are low, however much is painted.
    assert_eq!(look(1.0, [128, 0], 1.0), (true, false));
    assert_eq!(look(1.0, [128, 255], 1.0), (false, true));
}

#[test]
fn a_layer_keeps_to_what_faces_its_way() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // The wall faces west. `leaning` is the green of its relief: up above 128.
    let mut look = |direction: [f32; 3], leaning: u8, relief: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 128, 1.0);
        scene.static_meshes.truncate(1);
        scene.static_meshes[0].blend = vec![1.0; 4];
        let mut bumps = scene.material_textures[0].clone();
        bumps.name = "bumps".into();
        bumps.rgba = [128, leaning, 128, 0].repeat(16);
        scene.material_textures.push(bumps);
        scene.material_normal_textures = vec![Some("bumps".into()), None];
        scene.material_orm_textures = vec![Some(IN_RELIEF.into()), None];
        let facing = Facing {
            direction,
            spread: 0.33,
            softness: 0.1,
            relief,
        };
        scene.material_layers = vec![
            Some(Layers {
                tinted: 1.0,
                level: LEVEL,
                blending: Blending::Heights,
                second: Layer {
                    facing: Some(facing),
                    ..layer("green")
                },
                third: None,
            }),
            None,
        ];
        let [r, g, _, _] = center_of(&mut renderer, &scene);
        (r > 60, g > 60)
    };
    let (red, green) = ((true, false), (false, true));
    let up = [0.0, 0.0, 1.0];
    assert_eq!(look([-1.0, 0.0, 0.0], 128, 1.0), green);
    assert_eq!(look([1.0, 0.0, 0.0], 128, 1.0), red);
    assert_eq!(look(up, 128, 1.0), red);
    // The upper side of a stone in the wall has it, the lower side has not.
    assert_eq!(look(up, 228, 1.0), green);
    assert_eq!(look(up, 228, 0.0), red, "only the wall counts");
    assert_eq!(look(up, 28, 1.0), red);
}

#[test]
fn the_third_layer_comes_over_the_first_two() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // How red, green and blue the picture is with these layers over one another.
    let mut look = |painted: [f32; 2], heights: [u8; 3], third_tinted: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, heights[0], 1.0);
        let mut blue = scene.material_textures[1].clone();
        blue.name = "blue".into();
        blue.rgba = [0, 0, 255, heights[2]].repeat(16);
        scene.material_textures[1].rgba = [0, 255, 0, heights[1]].repeat(16);
        scene.material_textures.push(blue);
        // The wall behind has none of these layers, and comes first so that the numbers of the
        // vertices differ.
        scene.static_meshes.reverse();
        scene.static_meshes[1].blend = vec![painted[0]; 4];
        scene.static_meshes[1].over = vec![[0.0, 0.0, painted[1], 0.0]; 4];
        scene.static_meshes[1].tints = vec![[1.0, 1.0, 0.0, 1.0]; 4];
        scene.material_layers = vec![
            Some(Layers {
                tinted: 0.0,
                level: LEVEL,
                blending: Blending::Heights,
                second: Layer {
                    tinted: 0.0,
                    ..layer("green")
                },
                third: Some(Layer {
                    tinted: third_tinted,
                    ..layer("blue")
                }),
            }),
            None,
        ];
        let [r, g, b, _] = center_of(&mut renderer, &scene);
        [r > 60, g > 60, b > 60]
    };
    let even = [128; 3];
    assert_eq!(look([0.0, 0.0], even, 0.0), [true, false, false]);
    assert_eq!(look([1.0, 0.0], even, 0.0), [false, true, false]);
    assert_eq!(look([0.0, 1.0], even, 0.0), [false, false, true]);
    assert_eq!(look([1.0, 1.0], even, 0.0), [false, false, true]);
    assert_eq!(look([1.0, 0.5], even, 0.0), [false, true, true]);
    assert_eq!(look([1.0, 1.0], even, 1.0), [false; 3], "yellow vertices");
    // What stands higher wins where the paint is undecided. The first layer is low and the second
    // high, so that the one that shows decides.
    let steps = [0, 255, 128];
    assert_eq!(look([0.0, 0.4], steps, 0.0), [false, false, true]);
    assert_eq!(look([1.0, 0.4], steps, 0.0), [false, true, false]);
}

/// The older way, with heights of this scale and a softness of 0.1.
fn in_bands(scale: f32, second: &str, third: Option<&str>) -> Layers {
    let level = Level { scale, ..LEVEL };
    let above = |texture: &str| Layer {
        level,
        softness: 0.1,
        ..layer(texture)
    };
    Layers {
        tinted: 1.0,
        level,
        blending: Blending::Bands,
        second: above(second),
        third: third.map(above),
    }
}

#[test]
fn layers_in_bands_are_measured_against_one_another() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |scale: f32, painted: [f32; 2], heights: [u8; 3]| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, heights[0], 1.0);
        let mut blue = scene.material_textures[1].clone();
        blue.name = "blue".into();
        blue.rgba = [0, 0, 255, heights[2]].repeat(16);
        scene.material_textures[1].rgba = [0, 255, 0, heights[1]].repeat(16);
        scene.material_textures.push(blue);
        scene.static_meshes.truncate(1);
        scene.static_meshes[0].blend = vec![painted[0]; 4];
        scene.static_meshes[0].over = vec![[0.0, 0.0, painted[1], 0.0]; 4];
        scene.material_layers = vec![Some(in_bands(scale, "green", Some("blue"))), None];
        let [r, g, b, _] = center_of(&mut renderer, &scene);
        [r > 60, g > 60, b > 60]
    };
    let (red, green, blue) = (
        [true, false, false],
        [false, true, false],
        [false, false, true],
    );
    for heights in [[0, 255, 255], [255, 0, 0]] {
        assert_eq!(look(1.0, [0.0, 0.0], heights), red);
        assert_eq!(look(1.0, [1.0, 0.0], heights), green);
        assert_eq!(look(1.0, [0.0, 1.0], heights), blue);
    }
    assert_eq!(look(1.0, [0.5, 0.0], [0, 255, 0]), green);
    assert_eq!(look(1.0, [0.5, 0.0], [255, 0, 0]), red);
    // Where the upper two are painted alike, the higher one shows.
    assert_eq!(look(1.0, [1.0, 1.0], [128, 128, 255]), blue);
    assert_eq!(look(1.0, [1.0, 1.0], [128, 128, 128]), [false, true, true]);
    // Heights the other way round turn the paint round too.
    let turned = |scene: &mut MapSceneSummary, paint: f32| {
        scene.static_meshes.truncate(1);
        scene.static_meshes[0].blend = vec![paint; 4];
        scene.material_layers = vec![Some(in_bands(-1.0, "green", None)), None];
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 128, 1.0);
    scene.material_textures[1].rgba = [0, 255, 0, 128].repeat(16);
    for (paint, is_red) in [(0.0, false), (1.0, true)] {
        turned(&mut scene, paint);
        let [r, g, _, _] = center_of(&mut renderer, &scene);
        assert_eq!((r > 60, g > 60), (is_red, !is_red), "{paint}");
    }
}

/// The edge of a layer gets softer where its height changes much from pixel to pixel.
#[test]
fn a_softer_edge_leaves_nothing_of_a_layer_without_paint() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |paint: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 0, 1.0);
        // The low places of one are the high ones of the other.
        scene.material_textures[0].rgba =
            [[255, 0, 0, 0], [255, 0, 0, 255]].as_flattened().repeat(8);
        scene.material_textures[1].rgba =
            [[0, 255, 0, 255], [0, 255, 0, 0]].as_flattened().repeat(8);
        scene.static_meshes.truncate(1);
        scene.static_meshes[0].blend = vec![paint; 4];
        scene.static_meshes[0]
            .uvs
            .as_flattened_mut()
            .iter_mut()
            .for_each(|uv| *uv *= 25.0);
        scene.material_layers = vec![Some(in_bands(1.0, "green", None)), None];
        renderer.upload_scene(&scene.map, &scene.static_meshes);
        renderer.upload_materials(&scene);
        let all = pixels(&mut renderer);
        [0, 1].map(|i| all.iter().map(|px| px[i]).max().unwrap())
    };
    let [_, green] = look(0.0);
    let [red, _] = look(1.0);
    let both = look(0.5);
    assert!(green < 60 && red < 60, "{green} {red}");
    assert!(both.iter().all(|c| *c > 60), "{both:?}");
}

/// The stains on the walls of Cache shade what is below and do not hide it.
#[test]
fn a_layer_can_shade_and_light_without_covering() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |stain: u8, overlay: f32, covers: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 128, 1.0);
        scene.static_meshes.truncate(1);
        scene.static_meshes[0].blend = vec![1.0; 4];
        scene.material_textures[0].rgba = [120, 60, 120, 128].repeat(16);
        scene.material_textures[1].rgba = [stain, stain, stain, 128].repeat(16);
        scene.material_layers = vec![
            Some(Layers {
                tinted: 1.0,
                level: LEVEL,
                blending: Blending::Heights,
                second: Layer {
                    overlay,
                    covers,
                    ..layer("green")
                },
                third: None,
            }),
            None,
        ];
        center_of(&mut renderer, &scene).map(i32::from)
    };
    let bare = look(128, 0.0, 0.0);
    let same = look(128, 1.0, 0.0);
    assert!(
        (0..3).all(|i| (bare[i] - same[i]).abs() <= 2),
        "{bare:?} {same:?}"
    );
    let (dark, bright) = (look(50, 1.0, 0.0), look(230, 1.0, 0.0));
    for i in 0..3 {
        assert!(
            dark[i] < bare[i] - 15 && bright[i] > bare[i] + 10,
            "{dark:?} {bright:?}"
        );
    }
    assert!(dark[0] > dark[1] + 10, "the wall is still seen");
    let covered = look(50, 0.0, 1.0);
    assert!((covered[0] - covered[1]).abs() < 8, "{covered:?}");
}

#[test]
fn a_seam_colours_the_edge_between_two_layers() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |blending: Blending, paint: f32, sides: [f32; 2]| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 128, 1.0);
        scene.static_meshes.truncate(1);
        scene.static_meshes[0].blend = vec![paint; 4];
        scene.material_textures[1].rgba = [0, 255, 0, 128].repeat(16);
        let seam = Seam {
            color: [0.0, 0.0, 1.0],
            way: SeamWay::Cover,
            sides,
            width: 0.3,
            softness: 0.05,
            offset: 0.0,
        };
        let mut layers = in_bands(1.0, "green", None);
        layers.blending = blending;
        layers.second.seam = Some(seam);
        scene.material_layers = vec![Some(layers), None];
        let [r, g, b, _] = center_of(&mut renderer, &scene);
        [r > 60, g > 60, b > 60]
    };
    for blending in [Blending::Bands, Blending::Heights] {
        assert_eq!(look(blending, 0.5, [0.0; 2]), [true, true, false]);
        assert_eq!(look(blending, 0.5, [1.0; 2]), [false, false, true]);
        // Away from the edge there is none of it.
        assert_eq!(look(blending, 0.0, [1.0; 2]), [true, false, false]);
        assert_eq!(look(blending, 1.0, [1.0; 2]), [false, true, false]);
    }
    // The older way tells the sides apart: the first layer, a little below, keeps its colour.
    assert_eq!(look(Blending::Bands, 0.5, [0.0, 1.0]), [true, false, true]);
}

#[test]
fn a_layer_can_go_by_other_coordinates_and_have_a_softer_edge() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut look = |paint: f32, apart: Option<f32>, softness: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 128, 1.0);
        // Blue on the left and green on the right, and the wall shows one place of it.
        scene.material_textures[1].rgba = [
            [0, 0, 255, 128],
            [0, 0, 255, 128],
            [0, 255, 0, 128],
            [0, 255, 0, 128],
        ]
        .concat()
        .repeat(4);
        let mesh = &mut scene.static_meshes[0];
        mesh.blend = vec![paint; 4];
        mesh.uvs = vec![[0.25, 0.5]; 4];
        mesh.over = vec![[apart.unwrap_or(0.0), 0.5, 0.0, softness]; 4];
        let mut layers = in_bands(1.0, "green", None);
        layers.second.apart = apart.is_some();
        scene.material_layers = vec![Some(layers), None];
        scene.static_meshes.truncate(1);
        let [r, g, b, _] = center_of(&mut renderer, &scene);
        [r > 60, g > 60, b > 60]
    };
    assert_eq!(look(1.0, None, 0.0), [false, false, true]);
    assert_eq!(look(1.0, Some(0.75), 0.0), [false, true, false]);
    assert_eq!(look(0.45, None, 0.0), [true, false, false]);
    assert_eq!(look(0.45, None, 0.9), [true, false, true]);
}

#[test]
fn the_map_shows_its_own_sky_turned_as_it_says() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    // Out of the way: below the view.
    for mesh in &mut scene.static_meshes {
        mesh.transform[3] = [0.0, 0.0, -9000.0, 1.0];
    }
    let plain = center_of(&mut renderer, &scene);
    // The east of the picture is red and its south blue; the view looks east.
    let faces = [[255, 0, 0], [9; 3], [9; 3], [0, 0, 255], [9; 3], [9; 3]];
    let mut look = |yaw_deg: f32, faces: &[[u8; 3]]| {
        scene.sky = Some(MapSky {
            yaw_deg,
            side: 2,
            rgba: faces
                .iter()
                .flat_map(|[r, g, b]| [*r, *g, *b, 255].repeat(4))
                .collect(),
        });
        center_of(&mut renderer, &scene)
    };
    assert_eq!(look(0.0, &faces), [255, 0, 0, 255]);
    assert_eq!(look(90.0, &faces), [0, 0, 255, 255]);
    assert_eq!(
        look(0.0, &faces[..5]),
        plain,
        "a damaged picture is not used"
    );
}

#[test]
fn overlays_shade_and_light_what_is_behind_them() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // The middle of what a texture stores changes nothing, though half the light is more than it.
    let mut look = |alpha: MaterialAlpha, overlay: [u8; 4], opacity: f32| {
        let mut scene = red_over_green(alpha, 255, opacity);
        scene.static_meshes[0].color = [1.0, 1.0, 1.0, opacity];
        scene.material_textures[0].rgba = overlay.repeat(16);
        scene.material_textures[1].rgba = [90, 90, 90, 255].repeat(16);
        center_of(&mut renderer, &scene).map(i32::from)
    };
    let wall = look(MaterialAlpha::Blend, [0; 4], 0.0);
    let near = |a: [i32; 4], b: [i32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 2);
    let modulate = MaterialAlpha::Modulate;
    assert!(near(look(modulate, [128, 128, 128, 255], 1.0), wall));
    assert!(near(look(modulate, [0, 0, 0, 255], 0.0), wall));
    assert_eq!(look(modulate, [0, 0, 0, 255], 1.0), [0, 0, 0, 255]);
    let lighter = look(modulate, [255, 128, 128, 255], 1.0);
    assert!(lighter[0] > wall[0] + 20 && (lighter[1] - wall[1]).abs() <= 2);
    assert!(near(look(MaterialAlpha::Add, [0, 0, 0, 255], 1.0), wall));
    let lit = look(MaterialAlpha::Add, [0, 0, 128, 255], 1.0);
    assert!(lit[2] > wall[2] + 20 && (lit[0] - wall[0]).abs() <= 2);
}

#[test]
fn the_backdrop_is_seen_past_the_end_of_the_map() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Mask, 0, 0.5);
    // The first wall is a hole; the second becomes a tower far beyond the map.
    let mut tower = scene.static_meshes.pop().unwrap();
    for (i, row) in tower.transform.iter_mut().enumerate().take(3) {
        row[i] = 1000.0;
    }
    let green = |[r, g, _, a]: [u8; 4]| g > 60 && r < 60 && a == 255;
    assert!(!green(center_of(&mut renderer, &scene)));
    scene.backdrop = vec![tower];
    assert!(green(center_of(&mut renderer, &scene)));
    // The map hides it, however large the backdrop is.
    scene.material_alpha[0] = MaterialAlpha::Opaque;
    let [r, g, _, _] = center_of(&mut renderer, &scene);
    assert!(r > 60 && g < 60);
    // The next map does not keep it.
    scene.backdrop.clear();
    scene.material_alpha[0] = MaterialAlpha::Mask;
    assert!(!green(center_of(&mut renderer, &scene)));
}

/// A relief keeps in one texture what otherwise takes a normal and a metallic-roughness texture.
#[test]
fn a_relief_looks_like_the_two_textures_it_stands_for() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    let mut look = |normal: [u8; 4], orm: Option<[u8; 4]>| {
        scene.material_textures.truncate(2);
        for (name, texel) in [("n", Some(normal)), ("orm", orm)] {
            scene
                .material_textures
                .extend(texel.map(|texel| MaterialTexture {
                    name: name.into(),
                    width: 4,
                    height: 4,
                    rgba: texel.repeat(16),
                    role: "Normal".into(),
                }));
        }
        let orm = if orm.is_some() { "orm" } else { IN_RELIEF };
        scene.material_normal_textures[0] = Some("n".into());
        scene.material_orm_textures[0] = Some(orm.into());
        center_of(&mut renderer, &scene).map(i32::from)
    };
    // Sixty degrees to the side; rough stone, then half-polished metal.
    let mut seen = Vec::new();
    for (rough, metal) in [(230, 0), (90, 255)] {
        let one = look([238, 128, rough, metal], None);
        let two = look([238, 128, 192, 255], Some([255, rough, metal, 255]));
        assert!(
            one.iter().zip(two).all(|(a, b)| (a - b).abs() <= 2),
            "{one:?} {two:?}"
        );
        seen.push(one);
    }
    assert_ne!(seen[0], seen[1]);
}

#[test]
fn a_line_that_passes_close_by_does_not_cover_the_picture() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // Both ends are far away, so that only its middle is near the eye.
    let line = effect_line_from_world([400.0, -900.0, 6.0], [-380.0, 900.0, 6.0], 2.2, [1.0; 4]);
    renderer.upload_effect_lines(&[line]);
    let white = |pixel: &&[u8; 4]| pixel[0] > 128;
    renderer.camera.free.yaw_deg = 0.0;
    let count = pixels(&mut renderer).iter().filter(white).count();
    assert!((50..1500).contains(&count), "{count}");
}

#[test]
fn smoke_hides_what_is_behind_it_and_not_what_is_before_it() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = |x: f32| {
        let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
        scene.static_meshes = vec![wall(x, 0, [1.0; 4])];
        scene
    };
    let floor = -30.0;
    let shape = SmokeShape::new(WorldPoint::new(400.0, 0.0, floor), |_, to| to.z < floor);
    let mut smoke = SmokeVisual {
        shape: std::sync::Arc::new(shape),
        grown: 1.0,
        density: 1.0,
        age: 3.0,
        tint: [1.0, 1.0, 1.0],
        cut: [0.0; 4],
    };
    let is_red = |[r, g, _, _]: [u8; 4]| r > 100 && g < 60;
    for msaa in [false, true] {
        renderer.set_msaa_enabled(msaa);
        renderer.upload_smokes(std::slice::from_ref(&smoke));
        let behind = center_of(&mut renderer, &scene(700.0));
        let [r, g, b, _] = behind;
        assert!(
            r > 100 && r.abs_diff(g) < 12 && g.abs_diff(b) < 12,
            "{behind:?}"
        );
        assert!(is_red(center_of(&mut renderer, &scene(200.0))));
        // As much of what stands in it is hidden as there is smoke before it.
        let edge = center_of(&mut renderer, &scene(275.0));
        assert!(edge[0] > edge[1] + 20, "{edge:?}");
        // From within nothing is seen.
        renderer.camera.free.position = WorldPoint::new(400.0, 0.0, 30.0);
        let within = center_of(&mut renderer, &scene(700.0));
        assert!(within[0].abs_diff(within[1]) < 12, "{within:?}");
        renderer.camera.free.position = WorldPoint::ZERO;
        renderer.upload_smokes(&[]);
        assert!(is_red(center_of(&mut renderer, &scene(700.0))));
    }
    smoke.density = 0.0;
    renderer.upload_smokes(&[smoke]);
    assert!(is_red(center_of(&mut renderer, &scene(700.0))));
}

#[test]
fn flames_burn_before_the_wall_and_not_through_it() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = red_over_green(MaterialAlpha::Opaque, 255, 1.0);
    scene.static_meshes = vec![wall(400.0, 0, [0.2, 0.2, 0.2, 1.0])];
    let fire = |x: f32, strength| -> Vec<FlameVisual> {
        let flames = (0..9).map(|i| FlameVisual {
            position: WorldPoint::new(x, (i as f32 - 4.0) * 8.0, -20.0),
            strength,
            seed: i as f32,
            seconds: 5.0,
        });
        flames.collect()
    };
    for msaa in [false, true] {
        renderer.set_msaa_enabled(msaa);
        renderer.upload_flames(&[]);
        let bare = center_of(&mut renderer, &scene);
        renderer.upload_flames(&fire(300.0, 1.0));
        let [r, g, b, _] = center_of(&mut renderer, &scene);
        assert!(r > bare[0] + 60 && r > g && g > b, "{bare:?} {r} {g} {b}");
        renderer.upload_flames(&fire(500.0, 1.0));
        assert_eq!(center_of(&mut renderer, &scene), bare);
        renderer.upload_flames(&fire(300.0, 0.0));
        assert_eq!(center_of(&mut renderer, &scene), bare);
    }
}
