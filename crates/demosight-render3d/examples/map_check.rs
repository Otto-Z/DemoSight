//! Checks that maps load and can be watched, without a demo and without a window.
//!
//! Usage: `map_check <out folder> <map>...`, or for pictures from chosen places only
//! `map_check <out folder> --places <map> <name:x,y,z,yaw,pitch>...` (pitch grows downwards),
//! or for how long the parts of a first load take `map_check <out folder> --times <map>...`.
//!
//! For each map it writes `<out>/<map>.json` (what was read, what is missing, timings), pictures
//! from the players' start and deathmatch places, and the radar with the ground that can be
//! walked on drawn over it. The map cache goes to `<out>/cache`, never to the player's own.

use demosight_assets::resource::{MapSceneSummary, MaterialAlpha, load_map_scene_with_stats};
use demosight_assets::{Cs2Install, Vfs};
use demosight_domain::WorldPoint;
use demosight_domain::raycast::{Bvh as Tree, Ray, RaycastScratch, Triangle};
use demosight_render3d::{Bvh, CameraMode, Render3d};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Instant;

const W: u32 = 1280;
const H: u32 = 720;
const EYE: f32 = 64.0;
const VIEWS: usize = 14;

fn ms(since: Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 1e4).round() / 10.0
}

fn save_png(path: &Path, width: u32, height: u32, color: png::ColorType, data: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("picture file"));
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(data).expect("png data");
}

// --- Entities ---------------------------------------------------------------------------------

struct Entity {
    lump: String,
    class: String,
    name: String,
    model: Option<String>,
    origin: Option<[f32; 3]>,
    yaw: f32,
    enabled: bool,
}

fn numbers(entity: &heatel::kv3::Value, key: &str) -> Option<[f32; 3]> {
    let value = entity.get(key)?;
    let list: Vec<f32> = match value.as_str() {
        Some(text) => text
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect(),
        None => value
            .as_array()?
            .iter()
            .filter_map(|n| n.as_f64().map(|n| n as f32))
            .collect(),
    };
    list.get(..3)?.try_into().ok()
}

/// Every entity of the map, with the lump it is in, and which lumps the world itself names.
fn entities(vfs: &Vfs, map: &str) -> (Vec<Entity>, BTreeMap<String, Vec<String>>, Vec<String>) {
    let mut out = Vec::new();
    let mut lumps = BTreeMap::new();
    let folder = format!("maps/{map}/");
    for path in vfs.list_prefix(&folder) {
        if !path.ends_with(".vents_c") {
            continue;
        }
        let Ok(bytes) = vfs.read(&path) else { continue };
        let Ok(resource) = heatel::Resource::parse(&bytes) else {
            continue;
        };
        let lump = match heatel::world::EntityLump::read(&resource) {
            Ok(lump) => lump,
            Err(reason) => {
                lumps.insert(path.clone(), vec![format!("UNREADABLE {reason}")]);
                continue;
            }
        };
        lumps.insert(path.clone(), lump.children.clone());
        for e in &lump.entities {
            let text = |key: &str| {
                e.get(key)
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .unwrap_or_default()
            };
            out.push(Entity {
                lump: path.clone(),
                class: text("classname"),
                name: text("targetname"),
                model: Some(text("model")).filter(|m| !m.is_empty()),
                origin: numbers(e, "origin"),
                yaw: numbers(e, "angles").map_or(0.0, |a| a[1]),
                enabled: e
                    .get("enabled")
                    .is_none_or(|v| v.as_bool().unwrap_or(v.as_str() != Some("0"))),
            });
        }
    }
    let mut named = Vec::new();
    if let Ok(bytes) = vfs.read(&format!("maps/{map}/world.vwrld_c"))
        && let Ok(resource) = heatel::Resource::parse(&bytes)
        && let Some(Ok(data)) = resource.data()
    {
        for lump in data
            .get("m_entityLumps")
            .and_then(|v| v.as_array())
            .unwrap_or_default()
        {
            if let Some(name) = lump.as_str() {
                named.push(format!("{name}_c"));
            }
        }
    }
    (out, lumps, named)
}

// --- Geometry ---------------------------------------------------------------------------------

fn place(t: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| t[0][r] * p[0] + t[1][r] * p[1] + t[2][r] * p[2] + t[3][r])
}

/// The opaque and cut-out surfaces that are drawn. The attribute is the mesh index.
fn visible_tree(scene: &MapSceneSummary) -> Tree {
    let alpha = |i: Option<usize>| {
        i.and_then(|i| scene.material_alpha.get(i))
            .copied()
            .unwrap_or_default()
    };
    Tree::from_triangles(
        scene
            .static_meshes
            .iter()
            .enumerate()
            .filter(|(_, m)| !alpha(m.material_index).goes_over())
            .flat_map(|(i, m)| {
                m.indices.as_chunks::<3>().0.iter().map(move |t| Triangle {
                    vertices: [t[0], t[1], t[2]]
                        .map(|v| place(&m.transform, m.positions[v as usize])),
                    attribute_index: i as u32,
                    solid: true,
                })
            }),
    )
}

/// What stops a player: walls and the brushes that only players meet.
fn player_tree(scene: &MapSceneSummary) -> Tree {
    let c = &scene.collision;
    let stops: Vec<bool> = c
        .attributes
        .iter()
        .map(|a| {
            a.solid
                || a.interacts_as
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case("playerclip"))
        })
        .collect();
    Tree::from_triangles(
        c.triangles
            .iter()
            .zip(&c.triangle_attributes)
            .map(|(t, a)| Triangle {
                vertices: t.map(|v| c.vertices[v as usize]),
                attribute_index: *a,
                solid: stops.get(*a as usize).copied().unwrap_or(true),
            }),
    )
}

struct Probe<'a> {
    tree: &'a Tree,
    scratch: RaycastScratch,
}

impl<'a> Probe<'a> {
    fn new(tree: &'a Tree) -> Self {
        Self {
            tree,
            scratch: RaycastScratch::new(),
        }
    }
    fn hit(&mut self, from: [f32; 3], dir: [f32; 3], far: f32) -> Option<(f32, u32, [f32; 3])> {
        self.tree
            .raycast_with_scratch(&Ray::new(from, dir, far), &mut self.scratch)
            .map(|h| (h.distance, h.attribute_index, h.point))
    }
    fn floor(&mut self, at: [f32; 3], up: f32, down: f32) -> Option<f32> {
        self.hit([at[0], at[1], at[2] + up], [0.0, 0.0, -1.0], up + down)
            .map(|(d, _, _)| at[2] + up - d)
    }
}

/// Evenly spread directions.
fn directions(count: usize) -> Vec<[f32; 3]> {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    (0..count)
        .map(|i| {
            let z = 1.0 - 2.0 * (i as f32 + 0.5) / count as f32;
            let r = (1.0 - z * z).sqrt();
            let a = golden * i as f32;
            [r * a.cos(), r * a.sin(), z]
        })
        .collect()
}

/// By place: how many rays met it, from where, at which point, and the surface there.
type Unseen = HashMap<[i32; 3], (usize, [f32; 3], [f32; 3], u32)>;

/// Compares what is drawn with what stops bullets, seen from many places.
fn compare(scene: &MapSceneSummary, seen: &Tree, solid: &Tree, eyes: &[[f32; 3]]) -> Value {
    let (mut seen, mut solid) = (Probe::new(seen), Probe::new(solid));
    let rays = directions(1500);
    let far = 6000.0;
    let (mut agree, mut both, mut total) = (0usize, 0usize, 0usize);
    let (mut unseen, mut unsolid) = (0usize, 0usize);
    let (mut down, mut hole) = (0usize, 0usize);
    let mut unseen_at = Unseen::new();
    let mut unsolid_by: HashMap<String, usize> = HashMap::new();
    for eye in eyes {
        for dir in &rays {
            total += 1;
            let a = seen.hit(*eye, *dir, far);
            let b = solid.hit(*eye, *dir, far);
            if dir[2] < -0.15 {
                down += 1;
                hole += usize::from(a.is_none());
            }
            match (a, b) {
                (Some((da, mesh, _)), Some((db, _, at))) => {
                    both += 1;
                    if (da - db).abs() <= 12.0 {
                        agree += 1;
                    } else if da > db + 40.0 {
                        unseen += 1;
                        note(&mut unseen_at, at, *eye, b.map_or(0, |b| b.1));
                    } else if db > da + 40.0 {
                        unsolid += 1;
                        *unsolid_by.entry(material(scene, mesh)).or_default() += 1;
                    }
                }
                (None, Some((_, attribute, at))) => {
                    unseen += 1;
                    note(&mut unseen_at, at, *eye, attribute);
                }
                (Some((_, mesh, _)), None) => {
                    unsolid += 1;
                    *unsolid_by.entry(material(scene, mesh)).or_default() += 1;
                }
                (None, None) => {}
            }
        }
    }
    let percent =
        |part: usize, whole: usize| (part as f64 / whole.max(1) as f64 * 1000.0).round() / 10.0;
    let mut places: Vec<_> = unseen_at.into_values().collect();
    places.sort_by_key(|p| std::cmp::Reverse(p.0));
    let mut by: Vec<_> = unsolid_by.into_iter().collect();
    by.sort_by_key(|p| std::cmp::Reverse(p.1));
    json!({
        "eyes": eyes.len(),
        "rays": total,
        "same_surface_percent_of_both_hit": percent(agree, both),
        "solid_but_not_drawn_percent": percent(unseen, total),
        "drawn_but_not_solid_percent": percent(unsolid, total),
        "looking_down_sees_nothing_percent": percent(hole, down),
        "solid_but_not_drawn_places": places.iter().take(25).map(|(n, at, eye, attribute)| {
            let a = scene.collision.attributes.get(*attribute as usize);
            json!({
                "rays": n,
                "at": at.map(f32::round),
                "seen_from": eye.map(f32::round),
                "group": a.map(|a| a.group.clone()),
                "interacts_as": a.map(|a| a.interacts_as.clone()),
            })
        }).collect::<Vec<_>>(),
        "drawn_but_not_solid_materials": by.iter().take(20).map(|(m, n)| json!([m, n])).collect::<Vec<_>>(),
    })
}

fn note(places: &mut Unseen, at: [f32; 3], eye: [f32; 3], attribute: u32) {
    let key = at.map(|v| (v / 192.0).floor() as i32);
    places.entry(key).or_insert((0, at, eye, attribute)).0 += 1;
}

fn material(scene: &MapSceneSummary, mesh: u32) -> String {
    scene
        .static_meshes
        .get(mesh as usize)
        .and_then(|m| m.material.clone())
        .unwrap_or_else(|| "(none)".into())
}

// --- Ground that can be walked on -------------------------------------------------------------

const CELL: f32 = 16.0;

/// Spreads from the places where players start over all ground they can reach on foot.
fn walk(tree: &Tree, starts: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let mut probe = Probe::new(tree);
    let key = |p: [f32; 3]| {
        (
            (p[0] / CELL).floor() as i32,
            (p[1] / CELL).floor() as i32,
            (p[2] / 48.0).round() as i32,
        )
    };
    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    let mut out = Vec::new();
    for s in starts {
        if let Some(z) = probe.floor(*s, 40.0, 200.0) {
            let p = [s[0], s[1], z];
            if seen.insert(key(p)) {
                queue.push_back(p);
            }
        }
    }
    while let Some(p) = queue.pop_front() {
        out.push(p);
        if out.len() > 600_000 {
            break;
        }
        for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            // Knee and chest have to pass. The knee looks only one step ahead: looking further,
            // it meets the steps of a steep stair that can be walked up.
            if [(20.0, CELL + 2.0), (50.0, CELL + 14.0)]
                .iter()
                .any(|(h, far)| {
                    probe
                        .hit([p[0], p[1], p[2] + h], [dx, dy, 0.0], *far)
                        .is_some()
                })
            {
                continue;
            }
            let next = [p[0] + dx * CELL, p[1] + dy * CELL, p[2]];
            let Some(z) = probe.floor(next, 19.0, 260.0) else {
                continue;
            };
            let next = [next[0], next[1], z];
            // Room to stand.
            if probe
                .hit([next[0], next[1], z + 2.0], [0.0, 0.0, 1.0], 50.0)
                .is_some()
            {
                continue;
            }
            if seen.insert(key(next)) {
                queue.push_back(next);
            }
        }
    }
    out
}

struct RadarImage {
    name: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    min_z: f32,
    max_z: f32,
}

/// The overview file's floors (`verticalsections`) and their pictures.
fn radar_images(vfs: &Vfs, map: &str) -> (String, Vec<RadarImage>) {
    let text = vfs
        .read(&format!("resource/overviews/{map}.txt"))
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();
    let words: Vec<&str> = text
        .split('"')
        .enumerate()
        .filter_map(|(i, w)| (i % 2 == 1).then_some(w))
        .collect();
    let mut floors: Vec<(String, f32, f32)> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let number = || words.get(i + 1).and_then(|n| n.parse::<f32>().ok());
        if w.eq_ignore_ascii_case("AltitudeMax") {
            let first_of_two =
                i == 0 || !words[i.saturating_sub(2)].eq_ignore_ascii_case("AltitudeMin");
            if first_of_two {
                floors.push((words[i - 1].to_string(), f32::MIN, f32::MAX));
            }
            if let (Some(f), Some(n)) = (floors.last_mut(), number()) {
                f.2 = n;
            }
        } else if w.eq_ignore_ascii_case("AltitudeMin") {
            let first_of_two =
                i == 0 || !words[i.saturating_sub(2)].eq_ignore_ascii_case("AltitudeMax");
            if first_of_two {
                floors.push((words[i - 1].to_string(), f32::MIN, f32::MAX));
            }
            if let (Some(f), Some(n)) = (floors.last_mut(), number()) {
                f.1 = n;
            }
        }
    }
    if floors.is_empty() {
        floors.push(("default".into(), f32::MIN, f32::MAX));
    }
    let images = floors
        .into_iter()
        .filter_map(|(name, min_z, max_z)| {
            let suffix = if name == "default" {
                String::new()
            } else {
                format!("_{name}")
            };
            let path = format!("panorama/images/overheadmaps/{map}{suffix}_radar_psd.vtex_c");
            let texture = heatel::Texture::parse(&vfs.read(&path).ok()?).ok()?;
            Some(RadarImage {
                name,
                width: texture.width(),
                height: texture.height(),
                rgba: texture.to_rgba8().ok()?,
                min_z,
                max_z,
            })
        })
        .collect();
    (text, images)
}

/// Lays the walkable ground over the radar and looks for the shift and size that fit best.
fn radar_fit(
    radar: &demosight_assets::resource::RadarData,
    image: &RadarImage,
    ground: &[[f32; 3]],
    marks: &[([f32; 3], [u8; 3])],
    path: &Path,
) -> Value {
    let (w, h) = (image.width as i32, image.height as i32);
    let to_pixel = |p: [f32; 3], size: f32| {
        // Around the middle of the picture, so that a wrong scale is not seen as a shift.
        let x = (p[0] - radar.pos_x) / radar.scale - w as f32 / 2.0;
        let y = (radar.pos_y - p[1]) / radar.scale - h as f32 / 2.0;
        (
            (x * size + w as f32 / 2.0).floor() as i32,
            (y * size + h as f32 / 2.0).floor() as i32,
        )
    };
    let on: Vec<bool> = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[3] > 40)
        .collect();
    let drawn = on.iter().filter(|o| **o).count();
    let floor: Vec<[f32; 3]> = ground
        .iter()
        .copied()
        .filter(|p| p[2] >= image.min_z && p[2] < image.max_z)
        .collect();
    let mask = |size: f32| {
        let mut m = vec![false; (w * h) as usize];
        let half = (CELL / radar.scale / 2.0).ceil() as i32;
        for p in &floor {
            let (x, y) = to_pixel(*p, size);
            for dy in -half..=half {
                for dx in -half..=half {
                    let (x, y) = (x + dx, y + dy);
                    if (0..w).contains(&x) && (0..h).contains(&y) {
                        m[(y * w + x) as usize] = true;
                    }
                }
            }
        }
        m
    };
    // Share of the two areas that overlap.
    let score = |m: &[bool], dx: i32, dy: i32| {
        let (mut both, mut either) = (0usize, 0usize);
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let a = m[(y * w + x) as usize];
                let (u, v) = (x + dx, y + dy);
                let b = (0..w).contains(&u) && (0..h).contains(&v) && on[(v * w + u) as usize];
                both += usize::from(a && b);
                either += usize::from(a || b);
            }
        }
        both as f64 / either.max(1) as f64
    };
    let own = mask(1.0);
    let as_is = score(&own, 0, 0);
    let mut best = (as_is, 0, 0, 1.0f32);
    for size in [0.94f32, 0.96, 0.98, 0.99, 1.0, 1.01, 1.02, 1.04, 1.06] {
        let m = mask(size);
        for dy in (-24..=24).step_by(3) {
            for dx in (-24..=24).step_by(3) {
                let s = score(&m, dx, dy);
                if s > best.0 {
                    best = (s, dx, dy, size);
                }
            }
        }
    }
    let m = mask(best.3);
    let (cx, cy) = (best.1, best.2);
    for dy in cy - 3..=cy + 3 {
        for dx in cx - 3..=cx + 3 {
            let s = score(&m, dx, dy);
            if s > best.0 {
                best = (s, dx, dy, best.3);
            }
        }
    }
    let covered = own.iter().filter(|m| **m).count();
    let inside = own.iter().zip(&on).filter(|(m, o)| **m && **o).count();
    // Picture: the radar over dark grey, the edge of the walkable ground in green.
    let mut out: Vec<u8> = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = u32::from(p[3]);
            [p[0], p[1], p[2]].map(|c| ((u32::from(c) * a + 30 * (255 - a)) / 255) as u8)
        })
        .collect();
    let mut dot = |x: i32, y: i32, c: [u8; 3]| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            let i = (y * w + x) as usize * 3;
            out[i..i + 3].copy_from_slice(&c);
        }
    };
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let at = |x: i32, y: i32| own[(y * w + x) as usize];
            if at(x, y) && !(at(x - 1, y) && at(x + 1, y) && at(x, y - 1) && at(x, y + 1)) {
                dot(x, y, [60, 255, 90]);
            }
        }
    }
    for (p, color) in marks {
        if p[2] < image.min_z || p[2] >= image.max_z {
            continue;
        }
        let (x, y) = to_pixel(*p, 1.0);
        for dy in -3..=3 {
            for dx in -3..=3 {
                dot(x + dx, y + dy, *color);
            }
        }
    }
    save_png(path, image.width, image.height, png::ColorType::Rgb, &out);
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({
        "floor": image.name,
        "size": [image.width, image.height],
        "altitude": [image.min_z, image.max_z],
        "drawn_share_of_picture": round(drawn as f64 / on.len() as f64),
        "walkable_cells": floor.len(),
        "walkable_inside_radar": round(inside as f64 / covered.max(1) as f64),
        "overlap_as_is": round(as_is),
        "overlap_best": round(best.0),
        "best_shift_pixels": [best.1, best.2],
        "best_shift_units": [best.1 as f32 * radar.scale, best.2 as f32 * radar.scale],
        "best_size": best.3,
    })
}

// --- Pictures ---------------------------------------------------------------------------------

fn picture(renderer: &mut Render3d) -> Vec<u8> {
    let (device, queue) = (renderer.device.clone(), renderer.queue.clone());
    let row = W * 4;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * H),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let texture = renderer.viewport_texture(0).expect("viewport");
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(H),
            },
        },
        texture.size(),
    );
    queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let mapped = slice.get_mapped_range().expect("range");
    mapped
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

fn look(renderer: &mut Renderer<'_>, at: [f32; 3], yaw: f32, pitch: f32) {
    let r = &mut renderer.r;
    r.camera.free.position = WorldPoint::new(at[0], at[1], at[2]);
    r.camera.free.yaw_deg = yaw;
    r.camera.free.pitch_deg = pitch;
    let aspect = r.aspect();
    r.update_camera_uniform(aspect);
}

struct Renderer<'a> {
    r: Render3d,
    out: &'a Path,
    map: &'a str,
    sheet: Vec<Vec<u8>>,
}

impl Renderer<'_> {
    fn wait(&self) {
        self.r
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
    }
    fn shoot(&mut self, name: &str, at: [f32; 3], yaw: f32, pitch: f32) -> Value {
        look(self, at, yaw, pitch);
        let started = Instant::now();
        self.r.render();
        self.wait();
        let frame = ms(started);
        let rgb = picture(&mut self.r);
        let file = format!("{}-{name}.png", self.map);
        save_png(&self.out.join(&file), W, H, png::ColorType::Rgb, &rgb);
        // Half size for the sheet.
        let mut small = Vec::with_capacity((W * H / 4 * 3) as usize);
        for y in (0..H as usize).step_by(2) {
            for x in (0..W as usize).step_by(2) {
                for c in 0..3 {
                    let at = |x: usize, y: usize| u32::from(rgb[(y * W as usize + x) * 3 + c]);
                    let sum = at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1);
                    small.push((sum / 4) as u8);
                }
            }
        }
        let count = small.len() as f64;
        let light = small.iter().map(|v| f64::from(*v)).sum::<f64>() / count;
        self.sheet.push(small);
        json!({"file": file, "at": at.map(f32::round), "yaw": yaw.round(), "pitch": pitch,
            "first_frame_ms": frame, "mean_level": light.round(),
            "triangles_drawn": self.r.viewport_stats(0).map(|s| s.triangles),
            "chunks_drawn": self.r.viewport_stats(0).map(|s| [s.chunks_drawn, s.chunks_total])})
    }
    fn write_sheet(&mut self, name: &str) {
        let (w, h) = (W as usize / 2, H as usize / 2);
        let rows = self.sheet.len().div_ceil(3);
        let mut out = vec![0u8; w * 3 * h * rows * 3];
        for (i, small) in self.sheet.iter().enumerate() {
            let (cx, cy) = (i % 3 * w, i / 3 * h);
            for y in 0..h {
                let to = ((cy + y) * w * 3 + cx) * 3;
                out[to..to + w * 3].copy_from_slice(&small[y * w * 3..(y + 1) * w * 3]);
            }
        }
        if rows > 0 {
            save_png(
                &self.out.join(format!("{}-{name}.png", self.map)),
                (w * 3) as u32,
                (h * rows) as u32,
                png::ColorType::Rgb,
                &out,
            );
        }
        self.sheet.clear();
    }
}

/// Places far from each other, starting from the first.
fn spread(places: &[([f32; 3], f32)], count: usize) -> Vec<([f32; 3], f32)> {
    let mut out: Vec<([f32; 3], f32)> = places.first().copied().into_iter().collect();
    while out.len() < count.min(places.len()) {
        let distance = |p: &[f32; 3]| {
            out.iter()
                .map(|(q, _)| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>())
                .fold(f32::MAX, f32::min)
        };
        let Some(next) = places
            .iter()
            .max_by(|a, b| distance(&a.0).total_cmp(&distance(&b.0)))
        else {
            break;
        };
        if distance(&next.0) < 1.0 {
            break;
        }
        let next = *next;
        out.push(next);
    }
    out
}

/// The way with the most room, from `yaw` when it is open enough.
fn open_yaw(solid: &mut Probe<'_>, eye: [f32; 3], yaw: f32) -> f32 {
    let mut room = |yaw: f32| {
        let mean: f32 = [-20.0f32, 0.0, 20.0]
            .iter()
            .map(|d| {
                let a = (yaw + d).to_radians();
                solid
                    .hit(eye, [a.cos(), a.sin(), 0.0], 2500.0)
                    .map_or(2500.0, |h| h.0)
            })
            .sum::<f32>()
            / 3.0;
        mean
    };
    if room(yaw) > 500.0 {
        return yaw;
    }
    (0..24)
        .map(|i| i as f32 * 15.0)
        .max_by(|a, b| room(*a).total_cmp(&room(*b)))
        .unwrap_or(yaw)
}

fn check(out: &Path, map: &str, install: &Cs2Install, gpu: &(wgpu::Device, wgpu::Queue)) -> Value {
    let cache = out.join("cache");
    let started = Instant::now();
    let mut vfs = Vfs::new();
    vfs.mount_cs2(install, map).expect("mount");
    let mount_ms = ms(started);

    let (ents, lumps, named) = entities(&vfs, map);

    let started = Instant::now();
    let (first, stats) =
        load_map_scene_with_stats(&vfs, map, Default::default(), Some(&cache), true);
    let first_ms = ms(started);
    let first_status = stats.cache_status.clone();
    drop(first);
    let started = Instant::now();
    let (scene, stats) =
        load_map_scene_with_stats(&vfs, map, Default::default(), Some(&cache), true);
    let second_ms = ms(started);
    let scene = match scene {
        Ok(scene) => scene,
        Err(reason) => return json!({"map": map, "error": reason.to_string()}),
    };

    // Materials: what has no picture, by the area it covers.
    let have: HashSet<&str> = scene
        .material_textures
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    let mut area_all = 0.0f64;
    let mut plain: HashMap<(String, &str), f64> = HashMap::new();
    let mut meshes_far = Vec::new();
    for m in &scene.static_meshes {
        let mut area = 0.0f64;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for t in m.indices.as_chunks::<3>().0 {
            let [a, b, c] =
                [t[0], t[1], t[2]].map(|v| place(&m.transform, m.positions[v as usize]));
            for p in [a, b, c] {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            let (u, v): ([f32; 3], [f32; 3]) = (
                std::array::from_fn(|k| b[k] - a[k]),
                std::array::from_fn(|k| c[k] - a[k]),
            );
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            area += f64::from((n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()) / 2.0;
        }
        area_all += area;
        let size = (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f32::max);
        if size > 12000.0 || lo.iter().chain(&hi).any(|v| v.abs() > 16384.0) {
            meshes_far.push(json!([
                m.name,
                m.material,
                lo.map(f32::round),
                hi.map(f32::round)
            ]));
        }
        let base = m
            .material_index
            .and_then(|i| scene.material_base_textures.get(i).cloned().flatten());
        let why = match (&m.material, &base) {
            (None, _) => Some("no material"),
            (_, None) => Some("no base texture named"),
            (_, Some(name)) if !have.contains(name.as_str()) => Some("base texture not decoded"),
            _ => None,
        };
        if let Some(why) = why {
            let name = m.material.clone().unwrap_or_else(|| "(none)".into());
            *plain.entry((name, why)).or_default() += area;
        }
    }
    let mut plain: Vec<_> = plain.into_iter().collect();
    plain.sort_by(|a, b| b.1.total_cmp(&a.1));
    let plain_area: f64 = plain.iter().map(|p| p.1).sum();

    // Entities.
    let mut classes: BTreeMap<String, BTreeMap<String, [usize; 2]>> = BTreeMap::new();
    for e in &ents {
        let c = classes
            .entry(e.lump.rsplit('/').next().unwrap_or("").to_string())
            .or_default()
            .entry(e.class.clone())
            .or_default();
        c[0] += 1;
        c[1] += usize::from(e.model.is_some());
    }
    let left_out: Vec<Value> = ents
        .iter()
        .filter(|e| e.model.is_some() && !named.iter().any(|n| n.eq_ignore_ascii_case(&e.lump)))
        .take(60)
        .map(|e| {
            json!([
                e.lump,
                e.class,
                e.name,
                e.model,
                e.origin.map(|o| o.map(f32::round))
            ])
        })
        .collect();

    let started = Instant::now();
    let solid = Bvh::from_scene(&scene.collision);
    let bvh_ms = ms(started);
    let mut attributes: BTreeMap<String, usize> = BTreeMap::new();
    for a in &scene.collision.triangle_attributes {
        if let Some(a) = scene.collision.attributes.get(*a as usize) {
            *attributes
                .entry(format!(
                    "{} [{}] {}",
                    a.group,
                    a.interacts_as.join(","),
                    if a.solid { "solid" } else { "not solid" }
                ))
                .or_default() += 1;
        }
    }

    let of = |class: &str| -> Vec<([f32; 3], f32)> {
        ents.iter()
            .filter(|e| e.class == class && e.enabled)
            .filter_map(|e| Some((e.origin?, e.yaw)))
            .collect()
    };
    let (t, ct) = (
        of("info_player_terrorist"),
        of("info_player_counterterrorist"),
    );
    let mut dm = of("info_deathmatch_spawn");
    if dm.is_empty() {
        dm = of("info_player_deathmatch");
    }

    // The ground against the radar.
    let player = player_tree(&scene);
    let starts: Vec<[f32; 3]> = t.iter().chain(&ct).map(|p| p.0).collect();
    let ground = walk(&player, &starts);
    drop(player);
    let (overview, images) = radar_images(&vfs, map);
    let marks: Vec<([f32; 3], [u8; 3])> = t
        .iter()
        .map(|p| (p.0, [255, 170, 40]))
        .chain(ct.iter().map(|p| (p.0, [70, 150, 255])))
        .chain(dm.iter().map(|p| (p.0, [255, 60, 200])))
        .collect();
    let radar: Vec<Value> = scene.radar.as_ref().map_or_else(Vec::new, |radar| {
        images
            .iter()
            .map(|image| {
                let file = out.join(format!("{map}-radar-{}.png", image.name));
                radar_fit(radar, image, &ground, &marks, &file)
            })
            .collect()
    });

    // What is drawn against what is solid.
    let mut every: Vec<([f32; 3], f32)> = Vec::new();
    every.extend(ct.first());
    every.extend(t.first());
    every.extend(&dm);
    let from_ground = dm.is_empty();
    if from_ground {
        // Most match maps have no deathmatch places among their entities: look from the ground
        // that can be walked on instead, where there is some room around the eyes.
        let mut probe = Probe::new(solid.as_domain());
        let around: Vec<[f32; 3]> = (0..8)
            .map(|i| (i as f32 * 45.0).to_radians())
            .map(|a| [a.cos(), a.sin(), 0.0])
            .collect();
        let step = (ground.len() / 6000).max(1);
        every.extend(
            ground
                .iter()
                .step_by(step)
                .filter(|p| {
                    let eye = [p[0], p[1], p[2] + EYE];
                    around.iter().all(|d| probe.hit(eye, *d, 56.0).is_none())
                })
                .map(|p| (*p, 0.0)),
        );
    }
    let views = spread(&every, VIEWS);
    let eyes: Vec<[f32; 3]> = spread(&every, 60)
        .iter()
        .map(|(p, _)| [p[0], p[1], p[2] + EYE])
        .collect();
    let started = Instant::now();
    let seen = visible_tree(&scene);
    let seen_ms = ms(started);
    let compared = compare(&scene, &seen, solid.as_domain(), &eyes);
    drop(seen);

    // Pictures.
    let mut r = Render3d::new(&gpu.0, &gpu.1, [W, H]);
    let started = Instant::now();
    r.upload_scene(&scene.map, &scene.static_meshes);
    r.upload_materials(&scene);
    r.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let upload_ms = ms(started);
    r.camera.set_mode(CameraMode::Free);
    r.camera.transition = None;
    let mut renderer = Renderer {
        r,
        out,
        map,
        sheet: Vec::new(),
    };
    let mut solid_probe = Probe::new(solid.as_domain());
    let mut pictures = Vec::new();
    for (i, (p, yaw)) in views.iter().enumerate() {
        let eye = [p[0], p[1], p[2] + EYE];
        let yaw = open_yaw(&mut solid_probe, eye, *yaw);
        pictures.push(renderer.shoot(&format!("view{i:02}"), eye, yaw, 2.0));
    }
    // From above, over the middle of the ground that can be walked on.
    if !ground.is_empty() {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &ground {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let middle = [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0);
        let size = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let above = [middle[0] - size * 0.55, middle[1], hi[2] + size * 0.6];
        pictures.push(renderer.shoot("above", above, 0.0, 48.0));
    }
    renderer.write_sheet("sheet");
    // Frames with the camera turning, as when watching.
    let mut frames = Vec::new();
    if let Some((p, yaw)) = views.first() {
        for i in 0..60 {
            look(
                &mut renderer,
                [p[0], p[1], p[2] + EYE],
                yaw + i as f32 * 6.0,
                0.0,
            );
            let started = Instant::now();
            renderer.r.render();
            renderer.wait();
            frames.push(started.elapsed().as_secs_f64() * 1e3);
        }
    }
    frames.sort_by(f64::total_cmp);

    json!({
        "map": map,
        "timing_ms": {
            "mount": mount_ms, "first_load": first_ms, "first_status": first_status,
            "second_load": second_ms, "second_status": stats.cache_status,
            "cache_megabytes": stats.cache_entry_dir_bytes.map(|b| b / 1_000_000),
            "collision_tree": bvh_ms, "upload": upload_ms, "check_only_visible_tree": seen_ms,
            "frame_median": frames.get(frames.len() / 2), "frame_worst": frames.last(),
        },
        "scene": {
            "meshes": scene.static_meshes.len(), "triangles": scene.total_triangles(),
            "models": scene.model_count, "materials": scene.material_count,
            "textures": scene.material_textures.len(),
            "bounds": scene.bounds.map(|(a, b)| [[a.x, a.y, a.z], [b.x, b.y, b.z]]),
            "sun": scene.sun, "very_far_or_large_meshes": meshes_far,
        },
        "textures_made": textures_made(&scene),
        "backdrop": backdrop(&scene),
        "goes_over": goes_over(&scene),
        "diagnostics": scene.diagnostics,
        "without_picture": {
            "area_percent": (plain_area / area_all.max(1.0) * 1000.0).round() / 10.0,
            "materials": plain.iter().take(25)
                .map(|((m, why), a)| json!([m, why, (a / area_all.max(1.0) * 1e4).round() / 100.0]))
                .collect::<Vec<_>>(),
        },
        "collision": {
            "triangles": scene.collision.triangles.len(), "unread_shapes": scene.collision.unread_shapes,
            "by_attribute": attributes,
        },
        "views_from": if from_ground { "starts and walkable ground" } else { "starts and deathmatch places" },
        "drawn_against_solid": compared,
        "entities": {
            "lumps_named_by_world": named, "lumps": lumps, "classes": classes,
            "with_model_in_other_lumps": left_out,
            "starts": {"t": t.len(), "ct": ct.len(), "deathmatch": dm.len()},
        },
        "overview": overview,
        "radar": radar,
        "pictures": pictures,
    })
}

/// How many textures there are of each kind, and their megabytes.
fn textures_made(scene: &MapSceneSummary) -> Value {
    let mut kinds: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for texture in &scene.material_textures {
        let kind = match texture.name.split_once(" {") {
            Some((kind, _)) => kind,
            None => "of the game",
        };
        let (count, bytes) = kinds.entry(kind).or_default();
        *count += 1;
        *bytes += texture.rgba.len();
    }
    let megabytes = |bytes: usize| bytes / 1_000_000;
    json!(
        kinds
            .into_iter()
            .map(|(kind, (count, bytes))| (kind.to_owned(), json!([count, megabytes(bytes)])))
            .collect::<BTreeMap<_, _>>()
    )
}

/// How much there is around the map, and how far away.
fn backdrop(scene: &MapSceneSummary) -> Value {
    let mut reach = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for mesh in &scene.backdrop {
        for p in &mesh.positions {
            let at = place(&mesh.transform, *p);
            for i in 0..3 {
                reach[0][i] = reach[0][i].min(at[i]);
                reach[1][i] = reach[1][i].max(at[i]);
            }
        }
    }
    let triangles: usize = scene.backdrop.iter().map(|m| m.indices.len() / 3).sum();
    json!({"meshes": scene.backdrop.len(), "triangles": triangles, "reach": reach})
}

/// The materials drawn over others by multiplying or adding, with the colour that fills most of
/// their texture: where nothing is painted it is the one that changes nothing.
fn goes_over(scene: &MapSceneSummary) -> Value {
    let mut out = Vec::new();
    for (i, alpha) in scene.material_alpha.iter().enumerate() {
        if !matches!(alpha, MaterialAlpha::Modulate | MaterialAlpha::Add) {
            continue;
        }
        let name = scene.material_base_textures.get(i).cloned().flatten();
        let texture = scene
            .material_textures
            .iter()
            .find(|t| Some(&t.name) == name.as_ref());
        let common = texture.map(|t| {
            let mut counts: HashMap<[u8; 4], usize> = HashMap::new();
            for px in t.rgba.as_chunks::<4>().0 {
                *counts.entry(*px).or_default() += 1;
            }
            let mut counts: Vec<_> = counts.into_iter().collect();
            counts.sort_by_key(|(px, n)| (std::cmp::Reverse(*n), *px));
            let all = t.rgba.len() / 4;
            let top = counts.iter().take(3);
            top.map(|(px, n)| json!([px, (n * 1000 / all.max(1)) as f64 / 10.0]))
                .collect::<Vec<_>>()
        });
        out.push(json!([
            scene.material_names.get(i),
            alpha,
            common.unwrap_or_default()
        ]));
    }
    json!(out)
}

fn draw_places(
    out: &Path,
    map: &str,
    places: &[String],
    install: &Cs2Install,
    gpu: &(wgpu::Device, wgpu::Queue),
) {
    let mut vfs = Vfs::new();
    vfs.mount_cs2(install, map).expect("mount");
    let cache = out.join("cache");
    let (scene, _) = load_map_scene_with_stats(&vfs, map, Default::default(), Some(&cache), true);
    let scene = scene.expect("scene");
    let mut r = Render3d::new(&gpu.0, &gpu.1, [W, H]);
    r.upload_scene(&scene.map, &scene.static_meshes);
    r.upload_materials(&scene);
    r.camera.set_mode(CameraMode::Free);
    r.camera.transition = None;
    let mut renderer = Renderer {
        r,
        out,
        map,
        sheet: Vec::new(),
    };
    for place in places {
        let (name, numbers) = place.split_once(':').expect("name:x,y,z,yaw,pitch");
        let n: Vec<f32> = numbers
            .split(',')
            .map(|v| v.parse().expect("number"))
            .collect();
        println!("{}", renderer.shoot(name, [n[0], n[1], n[2]], n[3], n[4]));
    }
    renderer.write_sheet("places");
}

/// The parts of a first load, each on its own, with the files already read once.
fn times(out: &Path, map: &str, install: &Cs2Install) -> Value {
    let mut vfs = Vfs::new();
    vfs.mount_cs2(install, map).expect("mount");
    let nowhere = out.join("cache-times");
    let load = |persist: bool| {
        let started = Instant::now();
        let (scene, _) =
            load_map_scene_with_stats(&vfs, map, Default::default(), Some(&nowhere), persist);
        (ms(started), scene)
    };
    let (cold, scene) = load(false);
    drop(scene);
    let started = Instant::now();
    let collision = demosight_assets::CollisionScene::load_from_vfs(&vfs, map);
    let collision_ms = ms(started);
    drop(collision);
    let src = heatel::DirSource::new(install.csgo_dir());
    let opened: Vec<heatel::Vpk> = vfs
        .packages()
        .iter()
        .filter_map(|p| heatel::Vpk::open(&src, &p.relative_to_csgo).ok())
        .collect();
    let packages: Vec<&heatel::Vpk> = opened.iter().collect();
    let texture_uri = |vtex: &str| format!("{}.png", vtex.rsplit('/').next().unwrap_or(vtex));
    let options = heatel::world::WorldOptions {
        band: None,
        exclude: &[],
        scene: map,
        bin_uri: "world.bin",
        texture_uri: &texture_uri,
        generator: "map_check",
    };
    let started = Instant::now();
    let world = heatel::world::export_world(
        &src,
        &packages,
        &format!("maps/{map}/world.vwrld_c"),
        &options,
    );
    let export_ms = ms(started);
    let sizes = world.map(|w| [w.gltf.len(), w.bin.len()]).ok();
    let (warm, scene) = load(false);
    let started = Instant::now();
    let floors = scene.map(|s| s.radar_floors.len()).unwrap_or(0);
    let drop_ms = ms(started);
    let (with_cache, _) = load(true);
    let (from_cache, _) = load(true);
    std::fs::remove_dir_all(&nowhere).ok();
    json!({"map": map, "cold": cold, "warm": warm, "collision": collision_ms,
        "export_world": export_ms, "gltf_and_bin_bytes": sizes,
        "parse_floorplan_textures": warm - collision_ms - export_ms,
        "drop": drop_ms, "write_cache": with_cache - warm, "from_cache": from_cache,
        "radar_floors": floors})
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, maps @ ..] = args.as_slice() else {
        eprintln!("usage: map_check <out folder> <map>...");
        std::process::exit(2);
    };
    let out = Path::new(out);
    std::fs::create_dir_all(out).expect("out folder");
    let install = Cs2Install::discover(None).expect("CS2");
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .expect("adapter");
    let gpu = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("device");
    if let [flag, map, places @ ..] = maps
        && flag == "--places"
    {
        draw_places(out, map, places, &install, &gpu);
        return;
    }
    if let [flag, maps @ ..] = maps
        && flag == "--times"
    {
        for map in maps {
            println!("{}", times(out, map, &install));
        }
        return;
    }
    for map in maps {
        let started = Instant::now();
        let report = check(out, map, &install, &gpu);
        let text = serde_json::to_string_pretty(&report).expect("json");
        std::fs::write(out.join(format!("{map}.json")), text).expect("report");
        println!(
            "{map}: {} s | first {} second {} | plain {}% | radar {}",
            started.elapsed().as_secs(),
            report["timing_ms"]["first_load"],
            report["timing_ms"]["second_load"],
            report["without_picture"]["area_percent"],
            report["radar"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| format!(
                    "{} {}->{} shift {} size {}",
                    r["floor"],
                    r["overlap_as_is"],
                    r["overlap_best"],
                    r["best_shift_pixels"],
                    r["best_size"]
                ))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
}
