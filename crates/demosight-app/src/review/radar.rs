//! The map from above, redrawn in the greys of the interface so that players and grenades
//! are the only colours on it.

use demosight_assets::resource::RadarData;
use demosight_assets::{RadarFloor, radar_floor_at};
use demosight_domain::WorldPoint;
use demosight_map2d::{MapBounds, MapProjection};
use eframe::egui;
use egui::{
    Color32, ColorImage, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};

/// Pixels with less cover than this are outside the playable map.
const INSIDE: u8 = 40;
/// On a map with floors above each other, each floor's picture also holds a faint ghost of the
/// other floors (Nuke's lower picture reaches a cover of 141 around its edges). Only pixels at
/// least this opaque belong to the floor itself and may decide where the map is drawn.
const SOLID: u8 = 160;
/// The projection keeps this much room around the map by itself.
const PROJECTION_MARGIN: f32 = 24.0;
const EDGE: [f32; 3] = [176.0, 175.0, 172.0];
/// How much of something is left to see when it is on another floor than the one shown.
const ELSEWHERE: f32 = 0.3;

/// The floor on screen, of those that lie above each other on some maps.
#[derive(Debug, Clone, Copy, Default)]
pub struct Level<'a> {
    /// From the highest down; empty when the map has only one.
    pub floors: &'a [RadarFloor],
    pub shown: usize,
}

impl Level<'_> {
    pub fn has(&self, place: WorldPoint) -> bool {
        self.floors.is_empty() || radar_floor_at(self.floors, place.z) == self.shown
    }

    /// `painter` for something at `place`: faint when that is on another floor.
    pub fn painter(&self, painter: &Painter, place: WorldPoint) -> Painter {
        let mut painter = painter.clone();
        if !self.has(place) {
            painter.multiply_opacity(ELSEWHERE);
        }
        painter
    }
}

/// What to call a floor, counted from the highest down.
pub fn floor_name(floor: usize, count: usize) -> &'static str {
    match floor {
        0 => "上层",
        last if last + 1 == count => "下层",
        _ => "中层",
    }
}

pub struct RadarArt {
    /// One picture for each floor, or the only one.
    pictures: Vec<TextureHandle>,
    /// What the whole image covers.
    image: MapBounds,
    /// The part of it that has something on it.
    pub ground: MapBounds,
}

impl RadarArt {
    pub fn new(ctx: &egui::Context, radar: &RadarData, floors: &[RadarFloor]) -> Option<Self> {
        let size = [radar.width as usize, radar.height as usize];
        let options = TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        let mut images: Vec<&RadarData> = floors.iter().map(|floor| &floor.image).collect();
        if images.is_empty() {
            images.push(radar);
        }
        let mut used = Rect::NOTHING;
        let mut pictures = Vec::new();
        // A single-floor picture has no ghost to tell apart from the map.
        let inside = if floors.len() > 1 { SOLID } else { INSIDE };
        for image in images {
            // Every floor is drawn at the place and scale of the main picture.
            let own = [image.width as usize, image.height as usize];
            if own[0] * own[1] == 0 || image.rgba.len() != own[0] * own[1] * 4 {
                return None;
            }
            let (pixels, ground) = recolor(&image.rgba, own, inside);
            let to_main = vec2(
                size[0] as f32 / own[0] as f32,
                size[1] as f32 / own[1] as f32,
            );
            used = used.union(Rect::from_min_max(
                (ground.min.to_vec2() * to_main).to_pos2(),
                (ground.max.to_vec2() * to_main).to_pos2(),
            ));
            pictures.push(ctx.load_texture("review radar", ColorImage::new(own, pixels), options));
        }
        let world = |x: f32, y: f32| (radar.pos_x + x * radar.scale, radar.pos_y - y * radar.scale);
        let area = |from: Pos2, to: Pos2| {
            let (min_x, max_y) = world(from.x, from.y);
            let (max_x, min_y) = world(to.x, to.y);
            MapBounds {
                min_x,
                max_x,
                min_y,
                max_y,
            }
        };
        Some(Self {
            pictures,
            image: area(Pos2::ZERO, pos2(size[0] as f32, size[1] as f32)),
            ground: area(used.min, used.max),
        })
    }

    pub fn paint(&self, painter: &Painter, view: &MapView, floor: usize) {
        let Some(picture) = self.pictures.get(floor).or(self.pictures.first()) else {
            return;
        };
        let corner = |x, y| view.at(WorldPoint::new(x, y, 0.0));
        let rect = Rect::from_min_max(
            corner(self.image.min_x, self.image.max_y),
            corner(self.image.max_x, self.image.min_y),
        );
        let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        painter.image(picture.id(), rect, whole, Color32::WHITE);
    }
}

/// Grey pixels with a light outline, and the part of the image that is not empty.
/// Pixels covered by more than `inside` decide that part; lighter ones are only a ghost.
fn recolor(rgba: &[u8], [width, height]: [usize; 2], inside: u8) -> (Vec<Color32>, Rect) {
    let alpha = |x: usize, y: usize| rgba[(y * width + x) * 4 + 3];
    let mut used = Rect::NOTHING;
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let pixel = &rgba[(y * width + x) * 4..][..4];
            let cover = pixel[3];
            if cover == 0 {
                out.push(Color32::TRANSPARENT);
                continue;
            }
            if cover > inside {
                used.extend_with(pos2(x as f32, y as f32));
                used.extend_with(pos2(x as f32 + 1.0, y as f32 + 1.0));
            }
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(f32::from);
            let light = ((0.3 * r + 0.59 * g + 0.11 * b - 35.0) / 115.0).clamp(0.0, 1.0);
            let grey = [
                42.0 + 66.0 * light,
                42.0 + 65.0 * light,
                45.0 + 65.0 * light,
            ];
            let neighbours = (y.saturating_sub(1)..=(y + 1).min(height - 1)).flat_map(|ny| {
                (x.saturating_sub(1)..=(x + 1).min(width - 1)).map(move |nx| (nx, ny))
            });
            let lowest = neighbours.map(|(nx, ny)| alpha(nx, ny)).min().unwrap_or(0);
            let edge = f32::from(cover.saturating_sub(lowest)) / 255.0;
            let mix = |grey: f32, own: f32, edge_color: f32| {
                let base = grey * 0.9 + own * 0.1;
                (base + (edge_color - base) * edge).round() as u8
            };
            out.push(Color32::from_rgba_unmultiplied(
                mix(grey[0], r, EDGE[0]),
                mix(grey[1], g, EDGE[1]),
                mix(grey[2], b, EDGE[2]),
                cover,
            ));
        }
    }
    if !used.is_positive() {
        used = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
    }
    (out, used)
}

/// Where places on the map are on screen.
#[derive(Debug, Clone, Copy)]
pub struct MapView {
    projection: MapProjection,
    origin: Pos2,
}

impl MapView {
    /// Fit `ground` into `area`, then enlarge it by `scale` around `middle` (world units from
    /// the middle of the ground).
    pub fn new(ground: MapBounds, area: Rect, scale: f32, middle: Vec2) -> Self {
        let room = Vec2::splat(PROJECTION_MARGIN * 2.0);
        let canvas = area.size() + room;
        let mut projection = MapProjection::new(ground, canvas.x, canvas.y);
        projection.zoom = scale;
        let points = projection.scale();
        projection.pan = [-middle.x * points, middle.y * points];
        Self {
            projection,
            origin: area.min - room / 2.0,
        }
    }

    pub fn at(&self, place: WorldPoint) -> Pos2 {
        let [x, y] = self.projection.world_to_map(place);
        self.origin + vec2(x, y)
    }

    /// Points on screen for a length on the map.
    pub fn length(&self, units: f32) -> f32 {
        units * self.projection.scale()
    }

    /// The way a view direction points on screen, in radians clockwise from the right.
    pub fn angle(&self, yaw_deg: f32) -> f32 {
        let forward = demosight_domain::ViewAngles::new(0.0, yaw_deg).forward_xy();
        let [x, y] = self.projection.screen_direction(forward);
        y.atan2(x)
    }

    /// The middle to use so that the place under `pointer` stays there at another scale.
    pub fn middle_for(&self, pointer: Pos2, middle: Vec2, to_scale: f32) -> Vec2 {
        let from_scale = self.projection.zoom;
        let canvas = vec2(self.projection.canvas_w, self.projection.canvas_h);
        let away = pointer - self.origin - canvas / 2.0;
        let fit = self.projection.base_scale();
        let moved = away / fit * (1.0 / from_scale - 1.0 / to_scale);
        middle + vec2(moved.x, -moved.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: MapBounds = MapBounds {
        min_x: -1000.0,
        max_x: 1000.0,
        min_y: -500.0,
        max_y: 1500.0,
    };
    const AREA: Rect = Rect {
        min: Pos2 { x: 100.0, y: 50.0 },
        max: Pos2 { x: 700.0, y: 450.0 },
    };

    #[test]
    fn the_ground_fills_the_area_and_is_centred() {
        let view = MapView::new(GROUND, AREA, 1.0, Vec2::ZERO);
        let middle = view.at(WorldPoint::new(0.0, 500.0, 0.0));
        assert!(middle.distance(AREA.center()) < 0.01);
        let top = view.at(WorldPoint::new(0.0, 1500.0, 0.0));
        assert!((top.y - AREA.top()).abs() < 0.01);
        assert!((view.length(2000.0) - AREA.height()).abs() < 0.01);
    }

    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        let (scale, middle) = (1.5, vec2(120.0, -40.0));
        let before = MapView::new(GROUND, AREA, scale, middle);
        let place = WorldPoint::new(300.0, 900.0, 0.0);
        let pointer = before.at(place);
        let middle = before.middle_for(pointer, middle, 3.0);
        let after = MapView::new(GROUND, AREA, 3.0, middle);
        assert!(after.at(place).distance(pointer) < 0.01);
    }

    #[test]
    fn looking_north_points_up_on_screen() {
        let view = MapView::new(GROUND, AREA, 1.0, Vec2::ZERO);
        let north = view.angle(90.0);
        assert!((north + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    }

    #[test]
    fn things_on_another_floor_are_faint() {
        let floor = |name: &str, min_z, max_z| RadarFloor {
            name: name.to_string(),
            min_z,
            max_z,
            image: RadarData {
                map: "de_test".to_string(),
                material: String::new(),
                width: 0,
                height: 0,
                rgba: Vec::new(),
                pos_x: 0.0,
                pos_y: 0.0,
                scale: 1.0,
                rotate: 0.0,
                zoom: 1.0,
            },
        };
        let floors = [
            floor("default", -495.0, 10_000.0),
            floor("lower", -10_000.0, -495.0),
        ];
        let level = Level {
            floors: &floors,
            shown: 1,
        };
        assert!(level.has(WorldPoint::new(0.0, 0.0, -700.0)));
        assert!(!level.has(WorldPoint::new(0.0, 0.0, -400.0)));
        assert!(Level::default().has(WorldPoint::new(0.0, 0.0, -700.0)));
        let names: Vec<&str> = (0..3).map(|floor| floor_name(floor, 3)).collect();
        assert_eq!(names, ["上层", "中层", "下层"]);
        assert_eq!(floor_name(1, 2), "下层");
    }

    #[test]
    fn the_empty_border_of_a_radar_is_left_out() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for (x, y) in [(2, 3), (3, 3), (4, 3), (3, 4)] {
            rgba[(y * 8 + x) * 4..][..4].copy_from_slice(&[90, 90, 90, 255]);
        }
        let (pixels, used) = recolor(&rgba, [8, 8], INSIDE);
        assert_eq!(used, Rect::from_min_max(pos2(2.0, 3.0), pos2(5.0, 5.0)));
        assert_eq!(pixels[0], Color32::TRANSPARENT);
        assert!(pixels[3 * 8 + 3].r() > 150, "its edge is light");
    }

    #[test]
    fn a_floor_picture_is_fitted_to_its_own_ground_not_the_ghost_of_the_other_floor() {
        // A floor drawn in the middle, and the other floor's faint picture reaching the edges.
        let mut rgba = vec![0u8; 32 * 32 * 4];
        let mut put = |x: usize, y: usize, alpha: u8| {
            rgba[(y * 32 + x) * 4..][..4].copy_from_slice(&[120, 120, 120, alpha]);
        };
        for y in 8..24 {
            for x in 12..20 {
                put(x, y, 255);
            }
        }
        for x in 0..32 {
            put(x, 0, 141);
            put(x, 31, 141);
        }
        let (_, own) = recolor(&rgba, [32, 32], SOLID);
        assert_eq!(own, Rect::from_min_max(pos2(12.0, 8.0), pos2(20.0, 24.0)));
        // The faint picture is still drawn, just not counted as ground of this floor.
        let (pixels, _) = recolor(&rgba, [32, 32], SOLID);
        assert_ne!(pixels[0], Color32::TRANSPARENT);
    }
}
