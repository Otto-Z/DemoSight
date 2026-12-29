//! Pure crosshair geometry model. No GPU or window dependency.
//!
//! CS2 rebuilt its crosshair in September 2026 as a whole-pixel system: `length`, `thickness`
//! and `gap` are pixels authored at `screen_height`; a picture of another height scales them by
//! the ratio of the heights and rounds them, and the screen width plays no part. Shapes are
//! rectangles with whole-pixel bounds (x1/y1 are one past the last pixel), rings and rings cut
//! into four arcs. This module follows the client routines as documented by
//! <https://github.com/setposgg/cs2-crosshair> (`src/crosshair.ts`, `src/renderers.ts`).
//!
//! The primitive coordinates are physical pixels of the picture, origin at its top-left corner.

use demosight_domain::{CrosshairSpec, CrosshairStyle, OutlineMode};

#[derive(Debug, Clone, PartialEq)]
pub enum CrosshairPrimitive {
    /// A whole-pixel rectangle: covers pixels `min[0]..max[0]` by `min[1]..max[1]`.
    Rect {
        min: [f32; 2],
        max: [f32; 2],
        color: [u8; 4],
    },
    /// An annulus: `radius` is the outer radius and `thickness` the width of the ring.
    Ring {
        center: [f32; 2],
        radius: f32,
        thickness: f32,
        color: [u8; 4],
    },
    /// A piece of an annulus from `start_deg` to `end_deg` (degrees, y down). `radius` is the
    /// outer radius and `thickness` the width of the stroke.
    Arc {
        center: [f32; 2],
        radius: f32,
        thickness: f32,
        start_deg: f32,
        end_deg: f32,
        color: [u8; 4],
    },
    /// A square dot: `center` is its middle and `radius` half its side, in pixels.
    Dot {
        center: [f32; 2],
        radius: f32,
        color: [u8; 4],
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrosshairGeometry {
    pub primitives: Vec<CrosshairPrimitive>,
    pub bounds: [f32; 4],
}

/// Whole pixels a size authored at `screen_height` covers in a picture `height` pixels high.
/// Nothing that was set rounds away: positive sizes are at least 1, a negative gap at most -1.
struct Sizes {
    thickness: i32,
    length: i32,
    gap: i32,
}

fn round_away(value: f32) -> i32 {
    let rounded = (value.abs() + 0.5).floor();
    if value < 0.0 {
        -(rounded as i32)
    } else {
        rounded as i32
    }
}

fn sizes_for(spec: &CrosshairSpec, height: f32) -> Sizes {
    let raw = |value: f32| -> i32 {
        if value > 0.0 {
            round_away(value).max(1)
        } else if value < 0.0 {
            round_away(value).min(-1)
        } else {
            0
        }
    };
    let authored = f32::from(spec.screen_height);
    if authored <= 0.0 || authored == height {
        return Sizes {
            thickness: i32::from(spec.thickness),
            length: i32::from(spec.length),
            gap: i32::from(spec.gap),
        };
    }
    let scale = height / authored;
    Sizes {
        thickness: raw(f32::from(spec.thickness) * scale),
        length: raw(f32::from(spec.length) * scale),
        gap: raw(f32::from(spec.gap) * scale),
    }
}

/// A line `size` pixels thick about the centre: pixels before and after the centre.
/// An odd thickness has its middle on the pixel before the centre.
fn halves(size: i32) -> (i32, i32) {
    let whole = size.max(1);
    let before = (whole + 1) / 2;
    (before, whole - before)
}

/// The colours an outline covers past a shape: left and above, then right and below.
fn outline_reach(mode: OutlineMode) -> (i32, i32) {
    match mode {
        OutlineMode::None => (0, 0),
        OutlineMode::Full => (1, 1),
        OutlineMode::Half => (1, 0),
    }
}

struct Builder {
    cx: i32,
    cy: i32,
    fills: Vec<CrosshairPrimitive>,
}

impl Builder {
    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 4]) {
        if x1 > x0 && y1 > y0 {
            self.fills.push(CrosshairPrimitive::Rect {
                min: [x0 as f32, y0 as f32],
                max: [x1 as f32, y1 as f32],
                color,
            });
        }
    }

    fn dot(&mut self, size: i32, color: [u8; 4]) {
        if size <= 0 {
            return;
        }
        let (before, after) = halves(size);
        let (x0, y0) = (self.cx - before, self.cy - before);
        let (x1, y1) = (self.cx + after, self.cy + after);
        self.fills.push(CrosshairPrimitive::Dot {
            center: [(x0 + x1) as f32 * 0.5, (y0 + y1) as f32 * 0.5],
            radius: (x1 - x0) as f32 * 0.5,
            color,
        });
    }

    fn cross(&mut self, gap: i32, length: i32, thickness: i32, t_style: bool, color: [u8; 4]) {
        if length <= 0 || thickness <= 0 {
            return;
        }
        // Negative gaps pull the inner edges inward across the centre pixel as CS2 allows.
        let open = gap;
        let (before, after) = halves(thickness);
        let even = before == after;
        // With an odd thickness the bars keep their distance from the middle pixel.
        let shift = if even { 0 } else { -1 };
        let left = self.cx - open;
        let right = self.cx + open + shift;
        self.rect(
            left - length,
            self.cy - before,
            left,
            self.cy + after,
            color,
        );
        self.rect(
            right,
            self.cy - before,
            right + length,
            self.cy + after,
            color,
        );
        let top = self.cy - open - length;
        let bottom = self.cy + open + shift;
        if !t_style {
            self.rect(self.cx - before, top, self.cx + after, top + length, color);
        }
        self.rect(
            self.cx - before,
            bottom,
            self.cx + after,
            bottom + length,
            color,
        );
    }

    fn ring(&mut self, radius: i32, thickness: i32, color: [u8; 4]) {
        if radius < 0 || thickness <= 0 {
            return;
        }
        let offset = if thickness % 2 == 1 { 0.5 } else { 0.0 };
        self.fills.push(CrosshairPrimitive::Ring {
            center: [self.cx as f32 - offset, self.cy as f32 - offset],
            radius: (radius + thickness) as f32,
            thickness: (thickness - 1).max(1) as f32,
            color,
        });
    }

    fn arcs(&mut self, outer: i32, thickness: i32, degrees: f32, color: [u8; 4]) {
        if thickness <= 0 {
            return;
        }
        let offset = if thickness % 2 == 1 { 0.5 } else { 0.0 };
        let half = (degrees * std::f32::consts::PI / 360.0).clamp(0.0, std::f32::consts::FRAC_PI_4);
        if half <= 0.0 {
            return;
        }
        for diagonal in [45.0_f32, 135.0, 225.0, 315.0] {
            let middle = (diagonal - 90.0).to_radians();
            self.fills.push(CrosshairPrimitive::Arc {
                center: [self.cx as f32 - offset, self.cy as f32 - offset],
                radius: outer as f32,
                thickness: thickness as f32,
                start_deg: (middle - half).to_degrees(),
                end_deg: (middle + half).to_degrees(),
                color,
            });
        }
    }

    fn square(&mut self, gap: i32, thickness: i32, dot: bool, color: [u8; 4]) {
        if thickness <= 0 {
            return;
        }
        let open = gap.max(0);
        let odd = thickness % 2 == 1;
        let shift = if dot && odd { -1 } else { 0 };
        let x0 = self.cx - open - thickness + shift;
        let x1 = self.cx + open;
        let y0 = self.cy - open - thickness + shift;
        let y1 = self.cy + open;
        self.rect(x0, y0, x1, y0 + thickness, color);
        self.rect(x0, y1, x1, y1 + thickness, color);
        self.rect(x0, y0, x0 + thickness, y1 + thickness, color);
        self.rect(x1, y0, x1 + thickness, y1 + thickness, color);
    }

    /// The outline of every fill, one pixel all round or only above and to the left.
    fn outline(&self, mode: OutlineMode, color: [u8; 4]) -> Vec<CrosshairPrimitive> {
        let (before, after) = outline_reach(mode);
        let reach = before + after;
        if reach == 0 {
            return Vec::new();
        }
        let shift = if after == 0 { -0.5 } else { 0.0 };
        let mut out = Vec::with_capacity(self.fills.len());
        for fill in &self.fills {
            match *fill {
                CrosshairPrimitive::Rect { min, max, .. } => {
                    let rect = CrosshairPrimitive::Rect {
                        min: [min[0] - before as f32, min[1] - before as f32],
                        max: [max[0] + after as f32, max[1] + after as f32],
                        color,
                    };
                    out.push(rect);
                }
                CrosshairPrimitive::Dot { center, radius, .. } => {
                    out.push(CrosshairPrimitive::Rect {
                        min: [
                            center[0] - radius - before as f32,
                            center[1] - radius - before as f32,
                        ],
                        max: [
                            center[0] + radius + after as f32,
                            center[1] + radius + after as f32,
                        ],
                        color,
                    });
                }
                CrosshairPrimitive::Ring {
                    center,
                    radius,
                    thickness,
                    ..
                } => {
                    let middle = radius - thickness * 0.5;
                    let width = thickness + reach as f32;
                    out.push(CrosshairPrimitive::Ring {
                        center: [center[0] + shift, center[1] + shift],
                        radius: middle + width * 0.5,
                        thickness: width,
                        color,
                    });
                }
                CrosshairPrimitive::Arc {
                    center,
                    radius,
                    thickness,
                    start_deg,
                    end_deg,
                    ..
                } => {
                    let middle = radius - thickness * 0.5;
                    let width = thickness + reach as f32;
                    if middle <= 0.0 {
                        continue;
                    }
                    let span = ((end_deg - start_deg).to_radians() + reach as f32 / middle)
                        .min(std::f32::consts::FRAC_PI_2);
                    let centre = (start_deg + end_deg) * 0.5;
                    out.push(CrosshairPrimitive::Arc {
                        center: [center[0] + shift, center[1] + shift],
                        radius: middle + width * 0.5,
                        thickness: width,
                        start_deg: centre - span.to_degrees() * 0.5,
                        end_deg: centre + span.to_degrees() * 0.5,
                        color,
                    });
                }
            }
        }
        out
    }
}

fn primitive_bounds(primitive: &CrosshairPrimitive) -> ([f32; 2], [f32; 2]) {
    match *primitive {
        CrosshairPrimitive::Rect { min, max, .. } => (min, max),
        CrosshairPrimitive::Ring { center, radius, .. } => {
            // `radius` is the outer radius of the annulus.
            (
                [center[0] - radius, center[1] - radius],
                [center[0] + radius, center[1] + radius],
            )
        }
        CrosshairPrimitive::Arc { center, radius, .. } => (
            [center[0] - radius, center[1] - radius],
            [center[0] + radius, center[1] + radius],
        ),
        CrosshairPrimitive::Dot { center, radius, .. } => (
            [center[0] - radius, center[1] - radius],
            [center[0] + radius, center[1] + radius],
        ),
    }
}

/// Build crosshair primitives for a picture of `viewport` physical pixels. Sizes are pixels
/// authored at `spec.screen_height`, scaled to the picture height; the width plays no part.
pub fn crosshair_geometry(spec: &CrosshairSpec, viewport: [f32; 2]) -> CrosshairGeometry {
    let w = viewport[0].max(1.0);
    let h = viewport[1].max(1.0);
    let cx = (w * 0.5).floor() as i32;
    let cy = (h * 0.5).floor() as i32;
    let Sizes {
        thickness,
        length,
        gap: raw_gap,
    } = sizes_for(spec, h);
    // Legacy CS:GO v1 codes encode gap relative to the classic +4 pixel base offset.
    let gap = if spec.format == demosight_domain::CrosshairFormat::LegacyV1 {
        raw_gap + 4
    } else {
        raw_gap
    };
    let color = spec.color;
    let mut builder = Builder {
        cx,
        cy,
        fills: Vec::new(),
    };
    if spec.center_dot {
        builder.dot(thickness, color);
    }
    // What a dynamic style adds to its gap at rest: nothing, or room for the dot.
    let rest = if spec.center_dot { thickness.max(0) } else { 0 };
    match spec.style {
        CrosshairStyle::DynamicCross => builder.cross(rest, length, thickness, spec.t_style, color),
        CrosshairStyle::DynamicCircle => builder.ring(rest, thickness, color),
        CrosshairStyle::DynamicCrossLegacy => {
            builder.cross(gap.max(0), length, thickness, spec.t_style, color);
        }
        CrosshairStyle::StaticCircle => builder.ring(gap.max(1), thickness, color),
        CrosshairStyle::StaticCross | CrosshairStyle::DynamicQuad => {
            builder.cross(gap, length, thickness, spec.t_style, color);
        }
        CrosshairStyle::StaticCrossFeedback => {
            builder.cross(gap.max(0), length, thickness, spec.t_style, color);
        }
        CrosshairStyle::DotOnly => {
            if !spec.center_dot {
                builder.dot(thickness, color);
            }
        }
        CrosshairStyle::StaticSquare => builder.square(gap, thickness, spec.center_dot, color),
        CrosshairStyle::StaticQuad => {
            let outer = gap.max(1) + thickness;
            let degrees = spec.split_size_ratio.clamp(0.0, 1.0) * 90.0;
            builder.arcs(outer, thickness, degrees, color);
        }
    }
    let outline = if spec.outline_color[3] > 0 {
        builder.outline(spec.outline_mode, spec.outline_color)
    } else {
        Vec::new()
    };
    let mut primitives = outline;
    primitives.extend(builder.fills);
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for primitive in &primitives {
        let (min, max) = primitive_bounds(primitive);
        bounds[0] = bounds[0].min(min[0]);
        bounds[1] = bounds[1].min(min[1]);
        bounds[2] = bounds[2].max(max[0]);
        bounds[3] = bounds[3].max(max[1]);
    }
    if primitives.is_empty() {
        bounds = [cx as f32, cy as f32, cx as f32, cy as f32];
    }
    CrosshairGeometry { primitives, bounds }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{CrosshairFormat, decode_crosshair_share_code};

    fn real_spec() -> CrosshairSpec {
        decode_crosshair_share_code("CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi").unwrap()
    }

    fn plain(style: CrosshairStyle) -> CrosshairSpec {
        let mut spec = real_spec();
        spec.style = style;
        spec.center_dot = false;
        spec.t_style = false;
        spec.outline_mode = OutlineMode::None;
        spec.gap = 4;
        spec.thickness = 2;
        spec.length = 8;
        spec.screen_height = 1080;
        spec.split_size_ratio = 1.0;
        spec
    }

    fn rects(geometry: &CrosshairGeometry, color: [u8; 4]) -> Vec<[f32; 4]> {
        geometry
            .primitives
            .iter()
            .filter_map(|p| match *p {
                CrosshairPrimitive::Rect { min, max, color: c } if c == color => {
                    Some([min[0], min[1], max[0], max[1]])
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn real_crosshair_geometry_is_scaled_and_nonempty() {
        let geometry = crosshair_geometry(&real_spec(), [1920.0, 1080.0]);
        assert!(!geometry.primitives.is_empty());
        assert!(
            geometry
                .primitives
                .iter()
                .any(|p| matches!(p, CrosshairPrimitive::Rect { .. }))
        );
        assert!(geometry.bounds[0] < geometry.bounds[2]);
        assert!(geometry.bounds[1] < geometry.bounds[3]);
        assert_eq!(real_spec().format, CrosshairFormat::Cs2V1);
    }

    #[test]
    fn dot_only_and_t_style_and_outline_modes_are_supported() {
        let mut spec = real_spec();
        spec.style = CrosshairStyle::DotOnly;
        spec.center_dot = true;
        spec.outline_mode = OutlineMode::None;
        let geometry = crosshair_geometry(&spec, [800.0, 600.0]);
        assert!(
            geometry
                .primitives
                .iter()
                .any(|p| matches!(p, CrosshairPrimitive::Dot { .. }))
        );
        spec.style = CrosshairStyle::StaticCross;
        spec.t_style = true;
        let geometry = crosshair_geometry(&spec, [800.0, 600.0]);
        assert!(
            geometry
                .primitives
                .iter()
                .any(|p| matches!(p, CrosshairPrimitive::Rect { .. }))
        );
    }

    #[test]
    fn negative_gap_and_high_dpi_keep_valid_bounds() {
        let mut spec = real_spec();
        spec.gap = -4;
        spec.outline_mode = OutlineMode::Half;
        let geometry = crosshair_geometry(&spec, [2560.0, 1440.0]);
        assert!(geometry.bounds.iter().all(|v| v.is_finite()));
        assert!(geometry.bounds[0] < geometry.bounds[2]);
    }

    #[test]
    fn crosshair_arms_are_symmetric_and_outlines_preserve_gap_and_t_style() {
        let mut spec = real_spec();
        spec.style = CrosshairStyle::StaticCross;
        spec.t_style = false;
        spec.center_dot = false;
        spec.outline_mode = OutlineMode::Full;
        spec.gap = 3;
        spec.length = 6;
        spec.thickness = 2;
        let [w, h] = [1920.0, 1080.0];
        let cx = w * 0.5;
        let cy = h * 0.5;
        let geometry = crosshair_geometry(&spec, [w, h]);
        // 4 outline rects + 4 fill rects
        let rects: Vec<_> = geometry
            .primitives
            .iter()
            .filter_map(|p| match p {
                CrosshairPrimitive::Rect { min, max, .. } => Some((*min, *max)),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 8);
        let fill = &rects[4..8];
        let outline = &rects[0..4];
        // Bottom fill arm (index 2) must match top fill arm (index 3) mirrored around cy.
        let (_, b_max) = fill[2];
        let (b_min, _) = fill[2];
        let (t_min, t_max) = fill[3];
        assert!((b_min[1] - cy - (cy - t_max[1])).abs() < 1e-4);
        assert!((b_max[1] - cy - (cy - t_min[1])).abs() < 1e-4);
        // No outline rect covers the center pixel (cx, cy).
        for (min, max) in outline {
            let covers_center = cx > min[0] && cx < max[0] && cy > min[1] && cy < max[1];
            assert!(
                !covers_center,
                "outline filled center gap: {min:?}..{max:?}"
            );
        }
        // T-style has 3 outline rects + 3 fill rects (no top arm).
        spec.t_style = true;
        let t_geom = crosshair_geometry(&spec, [w, h]);
        let t_rects: Vec<_> = t_geom
            .primitives
            .iter()
            .filter_map(|p| match p {
                CrosshairPrimitive::Rect { min, max, .. } => Some((*min, *max)),
                _ => None,
            })
            .collect();
        assert_eq!(t_rects.len(), 6);
    }

    #[test]
    fn static_cross_uses_the_games_whole_pixel_rectangles() {
        let spec = plain(CrosshairStyle::StaticCross);
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(
            rects(&geometry, spec.color),
            vec![
                [948.0, 539.0, 956.0, 541.0],
                [964.0, 539.0, 972.0, 541.0],
                [959.0, 528.0, 961.0, 536.0],
                [959.0, 544.0, 961.0, 552.0],
            ]
        );
        // An odd thickness sits on the pixel before the centre, and the bars close in to stay level.
        let mut odd = plain(CrosshairStyle::StaticCross);
        odd.thickness = 1;
        let geometry = crosshair_geometry(&odd, [1920.0, 1080.0]);
        assert_eq!(
            rects(&geometry, odd.color),
            vec![
                [948.0, 539.0, 956.0, 540.0],
                [963.0, 539.0, 971.0, 540.0],
                [959.0, 528.0, 960.0, 536.0],
                [959.0, 543.0, 960.0, 551.0],
            ]
        );
    }

    #[test]
    fn t_style_and_dot_take_whole_pixels_and_the_dot_comes_first() {
        let mut spec = plain(CrosshairStyle::StaticCross);
        spec.t_style = true;
        spec.center_dot = true;
        spec.outline_mode = OutlineMode::Half;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        // Half outline covers only above and to the left: one pixel more on those sides.
        // Outline layer: dot, left, right, bottom (no top bar). Fill layer: the same four.
        assert_eq!(
            rects(&geometry, spec.outline_color),
            vec![
                [958.0, 538.0, 961.0, 541.0],
                [947.0, 538.0, 956.0, 541.0],
                [963.0, 538.0, 972.0, 541.0],
                [958.0, 543.0, 961.0, 552.0],
            ]
        );
        assert_eq!(
            rects(&geometry, spec.color),
            vec![
                [948.0, 539.0, 956.0, 541.0],
                [964.0, 539.0, 972.0, 541.0],
                [959.0, 544.0, 961.0, 552.0],
            ]
        );
        assert!(matches!(
            geometry.primitives[0],
            CrosshairPrimitive::Rect { .. }
        ));
        // Fills in order: the dot first, then left, right and the bottom bar (no top bar).
        assert!(matches!(
            geometry.primitives[geometry.primitives.len() - 4],
            CrosshairPrimitive::Dot { .. }
        ));
        assert!(matches!(
            geometry.primitives[geometry.primitives.len() - 3],
            CrosshairPrimitive::Rect { .. }
        ));
    }

    #[test]
    fn crosshair_scales_with_the_picture_height_only() {
        // A code made on a 960 px high screen, shown in a 1080 px high picture.
        let read =
            decode_crosshair_share_code("CSqvLJtn4UrvzStpGJP9PjwVCYhsA44tkbwDWbeiLZKGhF").unwrap();
        let mut spec = read.clone();
        spec.outline_mode = OutlineMode::None;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(
            rects(&geometry, spec.color),
            vec![
                [957.0, 539.0, 959.0, 541.0],
                [961.0, 539.0, 963.0, 541.0],
                [959.0, 537.0, 961.0, 539.0],
                [959.0, 541.0, 961.0, 543.0],
            ]
        );
        // In a 2160 px high picture every size is 2.25 times its own: gap 2, bars 5 by 5.
        let geometry = crosshair_geometry(&spec, [3840.0, 2160.0]);
        assert_eq!(
            rects(&geometry, spec.color),
            vec![
                [1913.0, 1077.0, 1918.0, 1082.0],
                [1921.0, 1077.0, 1926.0, 1082.0],
                [1917.0, 1073.0, 1922.0, 1078.0],
                [1917.0, 1081.0, 1922.0, 1086.0],
            ]
        );
        // Width plays no part in the sizes: a 4:3 picture of the same height has the same
        // crosshair, only moved to its own centre.
        let narrow = crosshair_geometry(&spec, [1440.0, 1080.0]);
        let wide = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(narrow.primitives.len(), wide.primitives.len());
        for (n, w) in rects(&narrow, spec.color)
            .iter()
            .zip(rects(&wide, spec.color).iter())
        {
            assert_eq!([n[2] - n[0], n[3] - n[1]], [w[2] - w[0], w[3] - w[1]]);
            assert_eq!(
                [(n[0] + n[2]) * 0.5 - 720.0, (n[1] + n[3]) * 0.5],
                [(w[0] + w[2]) * 0.5 - 960.0, (w[1] + w[3]) * 0.5]
            );
        }
        // Nothing that was set rounds away to nothing; a negative gap stays negative.
        let mut tiny = plain(CrosshairStyle::DynamicCrossLegacy);
        tiny.screen_height = 1080;
        tiny.gap = -1;
        tiny.thickness = 1;
        tiny.length = 1;
        let geometry = crosshair_geometry(&tiny, [640.0, 480.0]);
        // gap -1 at 480 px high stays -1, which closes the cross like a gap of 0.
        assert_eq!(geometry.primitives.len(), 4);
        tiny.gap = 1;
        let shrunk = crosshair_geometry(&tiny, [640.0, 270.0]);
        assert_eq!(rects(&shrunk, tiny.color).len(), 4);
    }

    #[test]
    fn dynamic_styles_at_rest_follow_the_same_rules() {
        // Dynamic Cross closes up, leaving room for the dot when there is one.
        let mut spec = plain(CrosshairStyle::DynamicCross);
        spec.gap = 7;
        let closed = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(
            rects(&closed, spec.color),
            vec![
                [952.0, 539.0, 960.0, 541.0],
                [960.0, 539.0, 968.0, 541.0],
                [959.0, 532.0, 961.0, 540.0],
                [959.0, 540.0, 961.0, 548.0],
            ]
        );
        spec.center_dot = true;
        let with_dot = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert!(matches!(
            with_dot.primitives[0],
            CrosshairPrimitive::Dot { .. }
        ));
        assert_eq!(
            rects(&with_dot, spec.color)[0],
            [950.0, 539.0, 958.0, 541.0],
            "the dot leaves room for itself"
        );
        // Dynamic Quad and the legacy style are their plain cross.
        let cross = rects(
            &crosshair_geometry(&plain(CrosshairStyle::StaticCross), [1920.0, 1080.0]),
            spec.color,
        );
        for style in [
            CrosshairStyle::DynamicCrossLegacy,
            CrosshairStyle::StaticCrossFeedback,
            CrosshairStyle::DynamicQuad,
        ] {
            let geometry = crosshair_geometry(&plain(style), [1920.0, 1080.0]);
            assert_eq!(rects(&geometry, spec.color), cross, "{style:?}");
        }
        // A negative gap only closes the classic dynamic cross.
        let mut classic = plain(CrosshairStyle::DynamicCrossLegacy);
        classic.gap = -3;
        assert_eq!(
            rects(
                &crosshair_geometry(&classic, [1920.0, 1080.0]),
                classic.color
            )[0],
            [952.0, 539.0, 960.0, 541.0]
        );
        // The legacy feedback style clamps a negative gap to zero.
        let mut feedback = plain(CrosshairStyle::StaticCrossFeedback);
        feedback.gap = -3;
        assert_eq!(
            rects(
                &crosshair_geometry(&feedback, [1920.0, 1080.0]),
                feedback.color
            )[0],
            [952.0, 539.0, 960.0, 541.0]
        );
        // Dynamic Circle at rest is its line at the centre.
        let mut circle = plain(CrosshairStyle::DynamicCircle);
        circle.gap = 6;
        let geometry = crosshair_geometry(&circle, [1920.0, 1080.0]);
        assert_eq!(
            geometry.primitives,
            vec![CrosshairPrimitive::Ring {
                center: [960.0, 540.0],
                radius: 2.0,
                thickness: 1.0,
                color: circle.color,
            }]
        );
    }

    #[test]
    fn dots_are_squares_of_the_thickness() {
        let mut spec = plain(CrosshairStyle::DotOnly);
        spec.thickness = 3;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(
            geometry.primitives,
            vec![CrosshairPrimitive::Dot {
                center: [959.5, 539.5],
                radius: 1.5,
                color: spec.color,
            }]
        );
        assert_eq!(geometry.bounds, [958.0, 538.0, 961.0, 541.0]);
        // A dot with any style is drawn once, and a dot alone is never drawn twice.
        spec.center_dot = true;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(geometry.primitives.len(), 1);
        spec.style = CrosshairStyle::StaticCross;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        let dots = geometry
            .primitives
            .iter()
            .filter(|p| matches!(p, CrosshairPrimitive::Dot { .. }))
            .count();
        assert_eq!(dots, 1);
        // A zero thickness draws nothing at all.
        spec.thickness = 0;
        spec.center_dot = false;
        spec.style = CrosshairStyle::DotOnly;
        assert!(
            crosshair_geometry(&spec, [1920.0, 1080.0])
                .primitives
                .is_empty()
        );
    }

    #[test]
    fn rings_and_squares_follow_the_games_outer_radius_and_hole() {
        let mut circle = plain(CrosshairStyle::StaticCircle);
        circle.gap = 6;
        let geometry = crosshair_geometry(&circle, [1920.0, 1080.0]);
        assert_eq!(
            geometry.primitives,
            vec![CrosshairPrimitive::Ring {
                center: [960.0, 540.0],
                radius: 8.0,
                thickness: 1.0,
                color: circle.color,
            }]
        );
        // An odd thickness is centred on the pixel before the middle; a gap under 1 counts as 1.
        circle.gap = 0;
        circle.thickness = 3;
        let geometry = crosshair_geometry(&circle, [1920.0, 1080.0]);
        assert_eq!(
            geometry.primitives,
            vec![CrosshairPrimitive::Ring {
                center: [959.5, 539.5],
                radius: 4.0,
                thickness: 2.0,
                color: circle.color,
            }]
        );
        let mut square = plain(CrosshairStyle::StaticSquare);
        let geometry = crosshair_geometry(&square, [1920.0, 1080.0]);
        assert_eq!(
            rects(&geometry, square.color),
            vec![
                [954.0, 534.0, 964.0, 536.0],
                [954.0, 544.0, 964.0, 546.0],
                [954.0, 534.0, 956.0, 546.0],
                [964.0, 534.0, 966.0, 546.0],
            ]
        );
        // With a centre dot and an odd thickness the square shifts to make room for the dot.
        square.center_dot = true;
        square.thickness = 3;
        let geometry = crosshair_geometry(&square, [1920.0, 1080.0]);
        let fills = rects(&geometry, square.color);
        assert_eq!(fills[0], [952.0, 532.0, 964.0, 535.0]);
        assert!(matches!(
            geometry.primitives[0],
            CrosshairPrimitive::Dot { .. }
        ));
    }

    #[test]
    fn static_quadrant_draws_four_arcs_about_the_diagonals() {
        let mut spec = plain(CrosshairStyle::StaticQuad);
        spec.gap = 5;
        spec.split_size_ratio = 0.5;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(geometry.primitives.len(), 4);
        for (index, diagonal) in [45.0_f32, 135.0, 225.0, 315.0].into_iter().enumerate() {
            match geometry.primitives[index] {
                CrosshairPrimitive::Arc {
                    center,
                    radius,
                    thickness,
                    start_deg,
                    end_deg,
                    color,
                } => {
                    assert_eq!(center, [960.0, 540.0]);
                    assert_eq!(radius, 7.0);
                    assert_eq!(thickness, 2.0);
                    assert_eq!(color, spec.color);
                    let middle = diagonal - 90.0;
                    assert!((start_deg - (middle - 22.5)).abs() < 1e-3, "{start_deg}");
                    assert!((end_deg - (middle + 22.5)).abs() < 1e-3, "{end_deg}");
                }
                ref other => panic!("expected an arc, got {other:?}"),
            }
        }
        // A full quadrant fills its whole quarter: 90 degrees wide. The outline is one pixel
        // wider on each side and stays inside the quarter.
        spec.split_size_ratio = 1.0;
        spec.outline_mode = OutlineMode::Full;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(geometry.primitives.len(), 8);
        match geometry.primitives[0] {
            CrosshairPrimitive::Arc {
                radius,
                thickness,
                start_deg,
                end_deg,
                color,
                ..
            } => {
                assert_eq!(color, spec.outline_color);
                assert_eq!(radius, 8.0);
                assert_eq!(thickness, 4.0);
                assert!((end_deg - start_deg - 90.0).abs() < 1e-3, "a full quarter");
            }
            ref other => panic!("expected the outline arc first, got {other:?}"),
        }
        // A half quadrant is 45 degrees of fill, and its outline is softened over a pixel on
        // each side of the arc.
        spec.split_size_ratio = 0.5;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        match geometry.primitives[0] {
            CrosshairPrimitive::Arc {
                radius,
                thickness,
                start_deg,
                end_deg,
                ..
            } => {
                assert_eq!(radius, 8.0);
                assert_eq!(thickness, 4.0);
                let span = end_deg - start_deg;
                assert!(span > 45.0 && span < 90.0, "softened over a pixel: {span}");
            }
            ref other => panic!("expected the outline arc first, got {other:?}"),
        }
        // Without a split size the arcs have no width and nothing is drawn.
        spec.split_size_ratio = 0.0;
        spec.outline_mode = OutlineMode::None;
        assert!(
            crosshair_geometry(&spec, [1920.0, 1080.0])
                .primitives
                .is_empty()
        );
    }

    #[test]
    fn outlines_are_one_pixel_and_a_transparent_outline_colour_draws_none() {
        let mut spec = plain(CrosshairStyle::StaticCircle);
        spec.gap = 6;
        spec.outline_mode = OutlineMode::Full;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(
            geometry.primitives,
            vec![
                CrosshairPrimitive::Ring {
                    center: [960.0, 540.0],
                    radius: 9.0,
                    thickness: 3.0,
                    color: spec.outline_color,
                },
                CrosshairPrimitive::Ring {
                    center: [960.0, 540.0],
                    radius: 8.0,
                    thickness: 1.0,
                    color: spec.color,
                },
            ]
        );
        // A half outline only covers above and to the left, shifted half a pixel.
        spec.outline_mode = OutlineMode::Half;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(
            geometry.primitives[0],
            CrosshairPrimitive::Ring {
                center: [959.5, 539.5],
                radius: 8.5,
                thickness: 2.0,
                color: spec.outline_color,
            }
        );
        spec.outline_color[3] = 0;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        assert_eq!(geometry.primitives.len(), 1);
        assert!(matches!(
            geometry.primitives[0],
            CrosshairPrimitive::Ring { color, .. } if color == spec.color
        ));
    }

    #[test]
    fn outline_layer_lies_under_every_fill() {
        let mut spec = plain(CrosshairStyle::StaticCross);
        spec.outline_mode = OutlineMode::Full;
        let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
        let first_fill = geometry
            .primitives
            .iter()
            .position(
                |p| matches!(p, CrosshairPrimitive::Rect { color, .. } if *color == spec.color),
            )
            .unwrap();
        assert_eq!(first_fill, 4);
        assert!(geometry.primitives[..first_fill].iter().all(
            |p| matches!(p, CrosshairPrimitive::Rect { color, .. } if *color == spec.outline_color)
        ));
        // The outline of an arm is the arm grown by one pixel on every side.
        let fills = rects(&geometry, spec.color);
        let outlines = rects(&geometry, spec.outline_color);
        for (fill, outline) in fills.iter().zip(&outlines) {
            assert_eq!(
                *outline,
                [fill[0] - 1.0, fill[1] - 1.0, fill[2] + 1.0, fill[3] + 1.0]
            );
        }
    }

    #[test]
    fn negative_gap_pulls_arms_inward_symmetrically_and_legacy_v1_applies_offset() {
        let mut neg = plain(CrosshairStyle::StaticCross);
        neg.screen_height = 1080;
        neg.outline_mode = OutlineMode::None;
        neg.thickness = 2;
        neg.length = 6;
        neg.gap = -2;
        let zero = {
            let mut z = neg.clone();
            z.gap = 0;
            z
        };
        let g_neg = crosshair_geometry(&neg, [1920.0, 1080.0]);
        let g_zero = crosshair_geometry(&zero, [1920.0, 1080.0]);
        assert_ne!(g_neg.primitives, g_zero.primitives);
        let neg_rects = rects(&g_neg, neg.color);
        assert_eq!(neg_rects.len(), 4);
        // Left arm inner edge shifts inward by 2px relative to gap=0.
        let zero_rects = rects(&g_zero, zero.color);
        assert_eq!(neg_rects[0][2] - zero_rects[0][2], 2.0);
        assert_eq!(zero_rects[1][0] - neg_rects[1][0], 2.0);

        let mut legacy = zero;
        legacy.format = CrosshairFormat::LegacyV1;
        legacy.gap = -1;
        let g_legacy = crosshair_geometry(&legacy, [1920.0, 1080.0]);
        let mut cs2_equiv = legacy.clone();
        cs2_equiv.format = CrosshairFormat::Cs2V1;
        cs2_equiv.gap = 3;
        let g_equiv = crosshair_geometry(&cs2_equiv, [1920.0, 1080.0]);
        assert_eq!(g_legacy.primitives, g_equiv.primitives);
    }
}
