//! What a first-person picture shows at the player's aim: their crosshair, a sniper scope or
//! the dot of the magnifying rifles (AUG and SG 553). Both the review screen and exported
//! clips paint from here, so they agree on when a sight is shown and how it looks.
//!
//! The geometry lives in `demosight-render3d::scope` and `demosight-render3d::hud`; this module only
//! decides which one applies and paints it onto an egui painter.

use demosight_domain::{CrosshairSpec, WeaponCategory, classify_weapon, is_ironsight_weapon};
use demosight_render3d::scope::{
    DEFAULT_SCOPE_DOT_COLOR, DEFAULT_SCOPE_DOT_DIAMETER, ScopedSight, SightOverlay, SniperScope,
    sniper_blur_for_speed,
};
use eframe::egui;
use egui::{Color32, Mesh, Painter, Pos2, Rect, Shape};

/// What sits at the aim point of a first-person picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AimView {
    /// Nothing: a dead player, a view without a weapon, or a sight this build cannot draw.
    None,
    /// The player's own crosshair, as decoded from their share code.
    Crosshair,
    /// A weapon sight: the sniper scope or the AUG / SG 553 dot. A sight belongs to the weapon,
    /// so it is shown whatever the HUD "crosshair" switch says.
    Sight(ScopedSight),
}

/// Decide what a first-person picture shows at its aim point.
///
/// * A living, scoped sniper (AWP, SSG 08, SCAR-20, G3SG1) shows the scope tube.
/// * A living, scoped AUG or SG 553 shows its dot, in the player's crosshair colour when their
///   settings ask for it, at their dot scale.
/// * A scoped weapon without a known sight shows nothing.
/// * An unscoped sniper shows no crosshair (the game hides it while holding a sniper rifle).
/// * Any other weapon shows the player's crosshair.
pub fn aim_view(scoped: bool, weapon: Option<&str>, crosshair: Option<&CrosshairSpec>) -> AimView {
    let Some(weapon) = weapon else {
        return AimView::None;
    };
    let sniper = classify_weapon(weapon) == WeaponCategory::Sniper;
    if scoped {
        if sniper {
            return AimView::Sight(ScopedSight::Sniper);
        }
        if is_ironsight_weapon(weapon) {
            let (color, scale) = match crosshair {
                Some(spec) if spec.scope_dot_use_crosshair_color => {
                    (spec.color, spec.scope_dot_scale)
                }
                Some(spec) => (DEFAULT_SCOPE_DOT_COLOR, spec.scope_dot_scale),
                None => (DEFAULT_SCOPE_DOT_COLOR, 1.0),
            };
            return AimView::Sight(ScopedSight::Dot {
                color,
                diameter: DEFAULT_SCOPE_DOT_DIAMETER,
                scale,
            });
        }
        return AimView::None;
    }
    if sniper {
        AimView::None
    } else {
        AimView::Crosshair
    }
}

/// Clean CS2-style green static crosshair used when a player has no valid share code.
pub fn default_fallback_crosshair() -> CrosshairSpec {
    CrosshairSpec {
        format: demosight_domain::CrosshairFormat::Cs2V1,
        style: demosight_domain::CrosshairStyle::StaticCross,
        follow_recoil: false,
        center_dot: false,
        t_style: false,
        outline_mode: demosight_domain::OutlineMode::Full,
        color: [0, 255, 80, 255],
        outline_color: [0, 0, 0, 255],
        gap: 2,
        length: 5,
        thickness: 2,
        dynamic_spread_limit: 0,
        split_distance: 0,
        inner_split_alpha: 1.0,
        outer_split_alpha: 1.0,
        split_size_ratio: 0.0,
        screen_height: 1080,
        scope_dot_scale: 1.0,
        scope_dot_use_crosshair_color: false,
    }
}

fn rgba(color: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3])
}

/// Effective sniper movement blur (`0.0..=1.0`) shared by the review screen and clip export.
pub fn sniper_blur(enabled: bool, speed_xy: f32) -> f32 {
    if enabled {
        sniper_blur_for_speed(speed_xy)
    } else {
        0.0
    }
}

/// Paint `sight` onto a picture occupying `picture` (in egui points) with its aim at `aim`
/// and no movement blur. The overlay is clipped to the picture.
pub fn paint_sight(painter: &Painter, picture: Rect, aim: Pos2, sight: ScopedSight) {
    paint_sight_with_blur(painter, picture, aim, sight, 0.0);
}

/// Paint `sight` onto a picture occupying `picture` (in egui points) with its aim at `aim`
/// and sniper movement blur `blur` (`0.0..=1.0`). The overlay is clipped to the picture.
pub fn paint_sight_with_blur(
    painter: &Painter,
    picture: Rect,
    aim: Pos2,
    sight: ScopedSight,
    blur: f32,
) {
    let ppp = painter.pixels_per_point();
    if !(ppp > 0.0 && ppp.is_finite()) || picture.width() <= 0.0 || picture.height() <= 0.0 {
        return;
    }
    // Snap the picture origin to whole physical pixels so one-pixel reticle lines stay crisp.
    let origin = [
        (picture.left() * ppp).round(),
        (picture.top() * ppp).round(),
    ];
    let width_px = picture.width() * ppp;
    let height_px = picture.height() * ppp;
    let center_px = [aim.x * ppp - origin[0], aim.y * ppp - origin[1]];
    let Some(overlay) = sight.overlay_with_blur(center_px, height_px, blur) else {
        return;
    };
    let painter = painter.with_clip_rect(picture);
    let to_points = |pixel: [f32; 2]| -> Pos2 {
        Pos2::new((origin[0] + pixel[0]) / ppp, (origin[1] + pixel[1]) / ppp)
    };
    match overlay {
        SightOverlay::Sniper(scope) => {
            paint_sniper_mask(&painter, &scope, width_px, height_px, &to_points);
            for (rect, alpha) in scope.blur_layers(width_px, height_px) {
                let min = to_points([rect[0], rect[1]]);
                let max = to_points([rect[2], rect[3]]);
                painter.rect_filled(
                    Rect::from_min_max(min, max),
                    0.0,
                    Color32::from_black_alpha(alpha),
                );
            }
            let core_color = Color32::from_black_alpha(scope.core_reticle_alpha());
            for rect in scope.reticle_rects(width_px, height_px) {
                let min = to_points([rect[0], rect[1]]);
                let max = to_points([rect[2], rect[3]]);
                painter.rect_filled(Rect::from_min_max(min, max), 0.0, core_color);
            }
        }
        SightOverlay::Dot(dot) => {
            painter.circle_filled(to_points(dot.center), dot.radius / ppp, rgba(dot.color));
        }
    }
}

/// The black mask around a sniper scope: clear inside the lens, fading to black across the
/// soft edge, solid black everywhere outside. Painted as one mesh of triangles in whole-pixel
/// coordinates, so the edge follows the picture's physical pixels at any UI scale.
fn paint_sniper_mask(
    painter: &Painter,
    scope: &SniperScope,
    width_px: f32,
    height_px: f32,
    to_points: &impl Fn([f32; 2]) -> Pos2,
) {
    const SEGMENTS: usize = 160;
    const BANDS: usize = 12;
    let [cx, cy] = scope.center;
    let inner = (scope.radius - scope.feather).max(0.0);
    let outer = scope.radius + scope.feather;
    let black = |alpha: u8| Color32::from_black_alpha(alpha);
    let alpha_at = |radius: f32| -> u8 {
        ((1.0 - scope.transmission(radius)).clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let mut mesh = Mesh::default();
    let ring = |radius: f32, alpha: u8, mesh: &mut Mesh| {
        for i in 0..=SEGMENTS {
            let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            let pixel = [cx + radius * angle.cos(), cy + radius * angle.sin()];
            mesh.colored_vertex(to_points(pixel), black(alpha));
        }
    };
    // Bands across the feathered edge, from fully clear to fully black.
    for band in 0..=BANDS {
        let radius = inner + (outer - inner) * band as f32 / BANDS as f32;
        ring(radius, alpha_at(radius), &mut mesh);
    }
    let layer = (SEGMENTS + 1) as u32;
    for band in 0..BANDS as u32 {
        for i in 0..SEGMENTS as u32 {
            let a = band * layer + i;
            let b = a + 1;
            let c = a + layer;
            let d = c + 1;
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    // Solid black outside the edge, out to a ring beyond every corner of the picture.
    let far = width_px.hypot(height_px) + outer + 16.0;
    let base = mesh.vertices.len() as u32;
    for i in 0..=SEGMENTS {
        let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        mesh.colored_vertex(
            to_points([cx + outer * cos, cy + outer * sin]),
            Color32::BLACK,
        );
        mesh.colored_vertex(to_points([cx + far * cos, cy + far * sin]), Color32::BLACK);
    }
    for i in 0..SEGMENTS as u32 {
        let a = base + 2 * i;
        let b = a + 1;
        let c = a + 2;
        let d = a + 3;
        mesh.add_triangle(a, c, b);
        mesh.add_triangle(b, c, d);
    }
    painter.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{CrosshairStyle, OutlineMode, decode_crosshair_share_code};
    use egui::vec2;

    fn spec() -> CrosshairSpec {
        decode_crosshair_share_code("CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi").unwrap()
    }

    #[test]
    fn snipers_show_the_scope_when_scoped_and_no_crosshair_when_not() {
        for weapon in [
            "awp",
            "weapon_awp",
            "ssg08",
            "weapon_ssg08",
            "scar20",
            "g3sg1",
        ] {
            assert_eq!(
                aim_view(true, Some(weapon), None),
                AimView::Sight(ScopedSight::Sniper),
                "{weapon}"
            );
            assert_eq!(
                aim_view(false, Some(weapon), None),
                AimView::None,
                "{weapon}"
            );
        }
    }

    #[test]
    fn aug_and_sg553_show_a_dot_only_when_scoped() {
        let mut custom = spec();
        custom.scope_dot_use_crosshair_color = true;
        custom.scope_dot_scale = 1.5;
        custom.color = [10, 20, 30, 255];
        for weapon in ["aug", "weapon_aug", "sg556", "weapon_sg553"] {
            assert_eq!(
                aim_view(true, Some(weapon), None),
                AimView::Sight(ScopedSight::Dot {
                    color: DEFAULT_SCOPE_DOT_COLOR,
                    diameter: DEFAULT_SCOPE_DOT_DIAMETER,
                    scale: 1.0,
                }),
                "{weapon}"
            );
            assert_eq!(
                aim_view(true, Some(weapon), Some(&custom)),
                AimView::Sight(ScopedSight::Dot {
                    color: [10, 20, 30, 255],
                    diameter: DEFAULT_SCOPE_DOT_DIAMETER,
                    scale: 1.5,
                }),
                "{weapon}"
            );
            // Unscoped the rifle uses its normal crosshair.
            assert_eq!(
                aim_view(false, Some(weapon), Some(&custom)),
                AimView::Crosshair,
                "{weapon}"
            );
        }
        // The player's dot colour is only taken when their settings ask for it.
        let mut green = spec();
        green.color = [255, 0, 0, 255];
        green.scope_dot_use_crosshair_color = false;
        assert_eq!(
            aim_view(true, Some("aug"), Some(&green)),
            AimView::Sight(ScopedSight::Dot {
                color: DEFAULT_SCOPE_DOT_COLOR,
                diameter: DEFAULT_SCOPE_DOT_DIAMETER,
                scale: green.scope_dot_scale,
            })
        );
    }

    #[test]
    fn other_weapons_show_their_crosshair_unless_scoped() {
        for weapon in [
            "ak47",
            "weapon_m4a4",
            "deagle",
            "knife_butterfly",
            "smokegrenade",
        ] {
            assert_eq!(
                aim_view(false, Some(weapon), None),
                AimView::Crosshair,
                "{weapon}"
            );
            assert_eq!(
                aim_view(true, Some(weapon), None),
                AimView::None,
                "{weapon}"
            );
        }
        assert_eq!(aim_view(false, None, None), AimView::None);
        assert_eq!(aim_view(true, None, None), AimView::None);
    }

    #[test]
    fn a_sight_does_not_depend_on_the_crosshair_style() {
        // Even a player whose crosshair is a dot or a circle still gets the scope or the dot
        // of their weapon when they scope in.
        let mut dot = spec();
        dot.style = CrosshairStyle::DotOnly;
        dot.outline_mode = OutlineMode::None;
        assert_eq!(
            aim_view(true, Some("awp"), Some(&dot)),
            AimView::Sight(ScopedSight::Sniper)
        );
        assert_eq!(
            aim_view(true, Some("aug"), Some(&dot)),
            AimView::Sight(ScopedSight::Dot {
                color: DEFAULT_SCOPE_DOT_COLOR,
                diameter: DEFAULT_SCOPE_DOT_DIAMETER,
                scale: dot.scope_dot_scale,
            })
        );
    }

    fn flat_shapes(output: &egui::FullOutput) -> Vec<egui::Shape> {
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        walk(shape, out);
                    }
                }
                other => out.push(other.clone()),
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    fn run_paint(
        ppp: f32,
        picture: Rect,
        paint: impl FnOnce(&Painter, Rect),
    ) -> (egui::FullOutput, Vec<egui::Shape>) {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(ppp);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2000.0, 1200.0))),
            ..Default::default()
        };
        let mut paint = Some(paint);
        let mut output = ctx.run_ui(input, |ui| {
            if let Some(paint) = paint.take() {
                paint(ui.painter(), picture);
            }
        });
        output.textures_delta.clear();
        let shapes = flat_shapes(&output);
        (output, shapes)
    }

    #[test]
    fn sniper_scope_paints_a_black_mask_with_a_clear_centre_and_a_two_pixel_cross() {
        let ppp = 1.08_f32;
        let picture = Rect::from_min_size(Pos2::ZERO, vec2(1920.0 / ppp, 1080.0 / ppp));
        let aim_px = [747.8_f32, 468.2];
        let aim = Pos2::new(aim_px[0] / ppp, aim_px[1] / ppp);
        let (output, shapes) = run_paint(ppp, picture, |painter, picture| {
            paint_sight(painter, picture, aim, ScopedSight::Sniper);
        });
        // The mask is one triangle mesh, painted before the reticle.
        let egui::Shape::Mesh(mesh) = &shapes[0] else {
            panic!("expected the mask mesh first, got {:?}", shapes[0]);
        };
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);
        assert!(mesh.texture_id == egui::TextureId::default());
        // Every vertex is black with some alpha; the first ring is fully clear, the outer
        // rings are solid black.
        let mut saw_clear = false;
        let mut saw_solid = false;
        for vertex in &mesh.vertices {
            let [r, g, b, a] = vertex.color.to_array();
            assert_eq!([r, g, b], [0, 0, 0], "the mask only darkens");
            if a == 0 {
                saw_clear = true;
            }
            if a == 255 {
                saw_solid = true;
            }
        }
        assert!(saw_clear, "the centre of the lens must stay clear");
        assert!(saw_solid, "outside the lens must be black");
        // The clear ring sits at radius - feather, in physical pixels around the aim.
        let scope = SniperScope::for_picture(aim_px, 1080.0);
        let clear = mesh
            .vertices
            .iter()
            .find(|vertex| vertex.color.a() == 0)
            .unwrap();
        let dx = clear.pos.x * ppp - aim_px[0];
        let dy = clear.pos.y * ppp - aim_px[1];
        let radius = dx.hypot(dy);
        assert!(
            (radius - (scope.radius - scope.feather)).abs() < 0.05,
            "clear edge at {radius}, expected {}",
            scope.radius - scope.feather
        );
        // Two solid black rectangles form the reticle: horizontal and vertical, crossing at
        // the aim, two physical pixels thick.
        let rects: Vec<&egui::epaint::RectShape> = shapes[1..]
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 2, "one horizontal and one vertical bar");
        for rect in &rects {
            assert_eq!(rect.fill, Color32::BLACK);
        }
        let horizontal = rects[0].rect;
        let vertical = rects[1].rect;
        assert!(horizontal.width() * ppp >= 1920.0 - 0.01);
        assert!(vertical.height() * ppp >= 1080.0 - 0.01);
        assert!((horizontal.height() * ppp - 2.0).abs() < 0.01);
        assert!((vertical.width() * ppp - 2.0).abs() < 0.01);
        assert!((horizontal.center().y * ppp - aim_px[1]).abs() <= 0.5);
        assert!((vertical.center().x * ppp - aim_px[0]).abs() <= 0.5);
        // Whole physical pixels: the snapped edges land on integer pixel coordinates.
        assert!((horizontal.top() * ppp - (horizontal.top() * ppp).round()).abs() < 0.01);
        assert!((vertical.left() * ppp - (vertical.left() * ppp).round()).abs() < 0.01);
        // Clipped to the picture.
        assert!(
            output
                .shapes
                .iter()
                .all(|clipped| clipped.clip_rect == picture)
        );
    }

    #[test]
    fn sniper_scope_is_clipped_to_a_tile_and_centred_on_its_own_aim() {
        let ppp = 1.0_f32;
        // A teammate tile in the right column: not the window, its own aim in its middle.
        let picture = Rect::from_min_size(Pos2::new(1516.0, 76.0), vec2(386.0, 190.0));
        let aim = picture.center();
        let (output, shapes) = run_paint(ppp, picture, |painter, picture| {
            paint_sight(painter, picture, aim, ScopedSight::Sniper);
        });
        let rects: Vec<egui::Rect> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect.rect),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 2);
        // The reticle crosses at the tile's aim, not the window's middle.
        assert!((rects[0].center().y - aim.y).abs() <= 0.5);
        assert!((rects[1].center().x - aim.x).abs() <= 0.5);
        // Every painted shape is clipped to the tile.
        assert!(!output.shapes.is_empty());
        assert!(
            output
                .shapes
                .iter()
                .all(|clipped| clipped.clip_rect == picture)
        );
        // The tile's scope is scaled to its own height: its reticle is still at least 1 px.
        assert!((rects[0].height() - 1.0).abs() < 0.01);
    }

    #[test]
    fn aug_dot_paints_a_circle_in_the_chosen_colour_at_the_aim() {
        let ppp = 1.08_f32;
        let picture = Rect::from_min_size(Pos2::ZERO, vec2(1920.0 / ppp, 1080.0 / ppp));
        let aim = Pos2::new(747.8 / ppp, 468.2 / ppp);
        let sight = ScopedSight::Dot {
            color: [158, 255, 136, 255],
            diameter: 7.0,
            scale: 1.0,
        };
        let (output, shapes) = run_paint(ppp, picture, |painter, picture| {
            paint_sight(painter, picture, aim, sight);
        });
        let circles: Vec<&egui::epaint::CircleShape> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Circle(circle) => Some(circle),
                _ => None,
            })
            .collect();
        assert_eq!(circles.len(), 1);
        let dot = circles[0];
        assert!((dot.center.x - aim.x).abs() < 1e-4);
        assert!((dot.center.y - aim.y).abs() < 1e-4);
        assert!((dot.radius * ppp - 3.5).abs() < 1e-3);
        assert_eq!(
            dot.fill,
            Color32::from_rgba_unmultiplied(158, 255, 136, 255)
        );
        assert!(dot.stroke.is_empty());
        // A dot is only a dot: no mask, no reticle.
        assert_eq!(shapes.len(), 1);
        assert!(
            output
                .shapes
                .iter()
                .all(|clipped| clipped.clip_rect == picture)
        );
    }

    #[test]
    fn crosshair_rectangles_land_on_whole_physical_pixels_at_the_players_aim() {
        let ppp = 1.08_f32;
        // The first-person picture spans the window; the aim is the middle of the area left
        // of the panels, not the middle of the window.
        let picture = Rect::from_min_size(Pos2::ZERO, vec2(1920.0 / ppp, 1080.0 / ppp));
        let aim_px = [747.8_f32, 468.2];
        let aim = Pos2::new(aim_px[0] / ppp, aim_px[1] / ppp);
        let mut spec = spec();
        spec.style = CrosshairStyle::StaticCross;
        spec.outline_mode = OutlineMode::Full;
        spec.center_dot = false;
        spec.t_style = false;
        spec.gap = 3;
        spec.length = 6;
        spec.thickness = 2;
        spec.screen_height = 1080;
        let (output, shapes) = run_paint(ppp, picture, |painter, picture| {
            crate::hud::paint_crosshair_at(painter, picture, aim, &spec);
        });
        let rects: Vec<egui::epaint::RectShape> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect.clone()),
                _ => None,
            })
            .collect();
        // 4 outline rects, then 4 fill rects.
        assert_eq!(rects.len(), 8);
        assert!(
            rects[..4]
                .iter()
                .all(|rect| rect.fill == rgba(spec.outline_color))
        );
        assert!(rects[4..].iter().all(|rect| rect.fill == rgba(spec.color)));
        // The fill arms are whole-pixel rectangles around the aim.
        let fill: Vec<egui::Rect> = rects[4..].iter().map(|rect| rect.rect).collect();
        // Expected: the same geometry as at the picture middle, shifted to the aim.
        let geometry = demosight_render3d::hud::crosshair_geometry(&spec, [1920.0, 1080.0]);
        let fills: Vec<[f32; 4]> = geometry
            .primitives
            .iter()
            .filter_map(|primitive| match primitive {
                demosight_render3d::hud::CrosshairPrimitive::Rect { min, max, color }
                    if *color == spec.color =>
                {
                    Some([min[0], min[1], max[0], max[1]])
                }
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 4);
        // The aim snaps to the nearest whole pixel (748, 468) so edges stay on the pixel grid.
        let centre = [960.0_f32, 540.0_f32];
        let aim_whole = [aim_px[0].round(), aim_px[1].round()];
        for (rect, expected) in fill.iter().zip(&fills) {
            // Pixel bounds, relative to the aim.
            let left = rect.left() * ppp - aim_whole[0] + (centre[0] - expected[0]);
            let top = rect.top() * ppp - aim_whole[1] + (centre[1] - expected[1]);
            let right = rect.right() * ppp - aim_whole[0] + (centre[0] - expected[2]);
            let bottom = rect.bottom() * ppp - aim_whole[1] + (centre[1] - expected[3]);
            assert!(left.abs() < 0.02 && top.abs() < 0.02, "{left} {top}");
            assert!(
                right.abs() < 0.02 && bottom.abs() < 0.02,
                "{right} {bottom}"
            );
            // Whole-pixel edges on screen.
            assert!((rect.left() * ppp - (rect.left() * ppp).round()).abs() < 0.02);
            assert!((rect.top() * ppp - (rect.top() * ppp).round()).abs() < 0.02);
        }
        // The cross is centred on the aim: left/right arms balance around its x.
        let left = fill[0];
        let right = fill[1];
        assert!(((left.right() + right.left()) * 0.5 * ppp - aim_px[0]).abs() <= 1.0);
        assert!(
            output
                .shapes
                .iter()
                .all(|clipped| clipped.clip_rect == picture)
        );
    }

    #[test]
    fn a_dot_only_crosshair_is_painted_as_a_square() {
        let picture = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
        let mut spec = spec();
        spec.style = CrosshairStyle::DotOnly;
        spec.center_dot = false;
        spec.outline_mode = OutlineMode::None;
        spec.thickness = 3;
        spec.screen_height = 1080;
        let (_output, shapes) = run_paint(1.0, picture, |painter, picture| {
            crate::hud::paint_crosshair_at(painter, picture, Pos2::new(960.0, 540.0), &spec);
        });
        assert_eq!(
            shapes.len(),
            1,
            "a dot-only crosshair is one square, no circle"
        );
        let egui::Shape::Rect(dot) = &shapes[0] else {
            panic!("expected a square dot, got {:?}", shapes[0]);
        };
        assert_eq!(dot.fill, rgba(spec.color));
        assert_eq!(
            dot.rect,
            Rect::from_min_max(Pos2::new(958.0, 538.0), Pos2::new(961.0, 541.0))
        );
    }

    #[test]
    fn sniper_blur_zero_keeps_two_solid_bars_and_nonzero_adds_soft_layers() {
        let picture = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
        let aim = Pos2::new(960.0, 540.0);

        let (_out_sharp, sharp_shapes) = run_paint(1.0, picture, |painter, picture| {
            paint_sight_with_blur(painter, picture, aim, ScopedSight::Sniper, 0.0);
        });
        let sharp_rects: Vec<&egui::epaint::RectShape> = sharp_shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(sharp_rects.len(), 2);
        assert!(sharp_rects.iter().all(|rect| rect.fill == Color32::BLACK));
        assert!((sharp_rects[0].rect.height() - 2.0).abs() < 0.01);
        assert!((sharp_rects[1].rect.width() - 2.0).abs() < 0.01);

        let (_out_blur, blur_shapes) = run_paint(1.0, picture, |painter, picture| {
            paint_sight_with_blur(painter, picture, aim, ScopedSight::Sniper, 0.75);
        });
        let blur_rects: Vec<&egui::epaint::RectShape> = blur_shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(blur_rects.len(), 8, "6 semi-transparent blur + 2 core bars");
        assert!(
            blur_rects[..6]
                .iter()
                .all(|rect| rect.fill.a() > 0 && rect.fill.a() < 255)
        );
        assert!(
            blur_rects[6..]
                .iter()
                .all(|rect| rect.fill.a() > blur_rects[4].fill.a() && rect.fill.a() < 255)
        );
        // Core bar stays 2px wide; outer blur bar is wider.
        assert!((blur_rects[6].rect.height() - 2.0).abs() < 0.01);
        assert!(blur_rects[0].rect.height() > blur_rects[6].rect.height());

        assert_eq!(sniper_blur(false, 250.0), 0.0);
        assert_eq!(sniper_blur(true, 30.0), 0.0);
        assert_eq!(sniper_blur(true, 250.0), 1.0);
    }
}
