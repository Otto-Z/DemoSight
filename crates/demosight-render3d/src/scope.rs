//! Pure model of what a scoped first-person picture shows besides the world: the sniper scope
//! tube with its reticle, and the dot of the magnifying rifles (AUG and SG 553).
//!
//! No GPU or window dependency: callers hand in the picture size in physical pixels and the
//! centre of the picture (where the player aims) and get back a circle and rectangles to paint.
//! The sizes are measured from reference frames of the game:
//!
//! * Sniper scope (AWP, SSG 08, SCAR-20, G3SG1): the world shows through a soft-edged circle
//!   about 0.40 of the picture height in radius (Valve's SSG 08 trailer frame: half-brightness
//!   at 0.391 h, soft from about 0.37 h to 0.41 h; csgamer's 1920x1080 AWP frames: 0.410 h).
//!   Everything outside the circle is black. A black reticle two pixels thick crosses the
//!   circle through its centre, both for the first and the second zoom; the zoom only changes
//!   the world behind it (the camera's vertical FOV, handled by the camera).
//! * AUG and SG 553: a low-power sight with a green dot by default. The dot takes the player's
//!   crosshair colour when `scope_dot_use_crosshair_color` is set, and its diameter is the
//!   default dot diameter (about 7 px at 1080 high, measured from the game's screenshot) times
//!   `scope_dot_scale`.

/// What the overlay of a scoped first-person picture is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScopedSight {
    /// A magnifying sniper scope with a black tube and a black cross reticle.
    Sniper,
    /// The AUG / SG 553 sight: only a dot at the centre.
    Dot {
        /// Colour of the dot.
        color: [u8; 4],
        /// Diameter of the dot in pixels of a picture 1080 px high, before `scale`.
        diameter: f32,
        /// `scope_dot_scale` from the player's crosshair settings (0.1 to 2.0).
        scale: f32,
    },
}

/// The colour of the AUG / SG 553 dot when the player did not ask for their crosshair colour.
/// Measured from the game's default green scope dot: brightest pixels around (159, 255, 136).
pub const DEFAULT_SCOPE_DOT_COLOR: [u8; 4] = [158, 255, 136, 255];

/// Diameter of the default AUG / SG 553 scope dot in pixels of a picture 1080 px high.
/// Measured from the game's screenshot: the bright core spans 8 px across at about 7 px
/// full width at half maximum, with the soft halo of the lens glow around it.
pub const DEFAULT_SCOPE_DOT_DIAMETER: f32 = 7.0;

/// Radius of the sniper scope circle as a share of the picture height (half-brightness edge).
pub const SNIPER_SCOPE_RADIUS: f32 = 0.40;

/// How far the scope edge fades, as a share of the picture height on each side of the
/// half-brightness radius: inside it the world is already darkening, outside it is black.
pub const SNIPER_SCOPE_FEATHER: f32 = 0.02;

/// Width of the black reticle lines of the sniper scope, in pixels of a picture 1080 px high.
/// Both reference frames show two-pixel lines at 1080 px high.
pub const SNIPER_RETICLE_WIDTH: f32 = 2.0;

/// The scope circle and reticle of a sniper scope, in pixels of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SniperScope {
    /// Centre of the circle: where the player aims, in picture pixels.
    pub center: [f32; 2],
    /// Radius at which the darkening is half strength.
    pub radius: f32,
    /// Half width of the soft edge around `radius`.
    pub feather: f32,
    /// Width of the black reticle lines.
    pub reticle_width: f32,
}

impl SniperScope {
    /// The scope of a picture `height` pixels high with its aim at `center`.
    pub fn for_picture(center: [f32; 2], height: f32) -> Self {
        let height = height.max(1.0);
        let scale = height / 1080.0;
        Self {
            center,
            radius: height * SNIPER_SCOPE_RADIUS,
            feather: height * SNIPER_SCOPE_FEATHER,
            reticle_width: (SNIPER_RETICLE_WIDTH * scale).round().max(1.0),
        }
    }

    /// How much of the world at distance `distance` from the centre shows through, from 0
    /// (black) to 1 (clear). The circle is fully clear inside `radius - feather`, half at
    /// `radius` and fully dark outside `radius + feather`.
    pub fn transmission(&self, distance: f32) -> f32 {
        let inner = self.radius - self.feather;
        let outer = self.radius + self.feather;
        if distance <= inner {
            return 1.0;
        }
        if distance >= outer {
            return 0.0;
        }
        let t = (distance - inner) / (outer - inner);
        // Smooth step: the references show a soft shoulder, not a hard ring.
        let eased = t * t * (3.0 - 2.0 * t);
        1.0 - eased
    }

    /// The two rectangles of the reticle, as `[min_x, min_y, max_x, max_y]` in picture
    /// pixels: the horizontal bar and the vertical bar. Both cross the whole picture so they
    /// disappear under the black mask at the circle's edge, like the game's reticle texture;
    /// they meet at the centre, so the cross has no hole there.
    pub fn reticle_rects(&self, width: f32, height: f32) -> [[f32; 4]; 2] {
        let [cx, cy] = self.center;
        // Whole pixels so the lines stay crisp, centred on the aim as well as whole pixels allow.
        let half = self.reticle_width * 0.5;
        let left = (cx - half).round();
        let top = (cy - half).round();
        let right = left + self.reticle_width;
        let bottom = top + self.reticle_width;
        [
            [0.0, top, width.max(right), bottom],
            [left, 0.0, right, height.max(bottom)],
        ]
    }
}

/// The dot of the AUG / SG 553 sight, in pixels of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScopeDot {
    /// Centre of the dot: where the player aims, in picture pixels.
    pub center: [f32; 2],
    /// Radius of the dot, at least one pixel.
    pub radius: f32,
    /// Colour of the dot.
    pub color: [u8; 4],
}

impl ScopedSight {
    /// The overlay this sight draws in a picture `height` pixels high with its aim at
    /// `center`. `None` for a sight without an overlay.
    pub fn overlay(&self, center: [f32; 2], height: f32) -> Option<SightOverlay> {
        let height = height.max(1.0);
        match *self {
            ScopedSight::Sniper => Some(SightOverlay::Sniper(SniperScope::for_picture(
                center, height,
            ))),
            ScopedSight::Dot {
                color,
                diameter,
                scale,
            } => {
                let scale = if scale.is_finite() && scale > 0.0 {
                    scale.clamp(0.1, 2.0)
                } else {
                    1.0
                };
                let diameter = if diameter.is_finite() && diameter > 0.0 {
                    diameter
                } else {
                    DEFAULT_SCOPE_DOT_DIAMETER
                };
                let radius = (diameter * scale * height / 1080.0 * 0.5).max(1.0);
                Some(SightOverlay::Dot(ScopeDot {
                    center,
                    radius,
                    color,
                }))
            }
        }
    }
}

/// What a scoped picture paints over the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SightOverlay {
    Sniper(SniperScope),
    Dot(ScopeDot),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniper_scope_is_two_fifths_of_the_picture_height_around_the_aim() {
        let scope = SniperScope::for_picture([747.8, 468.2], 1080.0);
        assert_eq!(scope.center, [747.8, 468.2]);
        assert!((scope.radius - 432.0).abs() < 1e-3);
        assert!((scope.feather - 21.6).abs() < 1e-3);
        assert_eq!(scope.reticle_width, 2.0);
        // Half-brightness at the radius, clear well inside, black outside.
        assert!((scope.transmission(432.0) - 0.5).abs() < 1e-5);
        assert_eq!(scope.transmission(410.0), 1.0);
        assert_eq!(scope.transmission(454.0), 0.0);
        assert!(scope.transmission(420.0) > scope.transmission(430.0));
        assert!(scope.transmission(430.0) > scope.transmission(440.0));
        // The same share of the picture at another resolution.
        let small = SniperScope::for_picture([480.0, 270.0], 540.0);
        assert!((small.radius - 216.0).abs() < 1e-3);
        assert_eq!(small.reticle_width, 1.0);
        let large = SniperScope::for_picture([1280.0, 720.0], 1440.0);
        assert!((large.radius - 576.0).abs() < 1e-3);
        assert!((large.feather - 28.8).abs() < 1e-3);
        assert_eq!(large.reticle_width, 3.0);
    }

    #[test]
    fn reticle_crosses_the_centre_and_runs_past_the_scope_edge() {
        let scope = SniperScope::for_picture([960.0, 540.0], 1080.0);
        let rects = scope.reticle_rects(1920.0, 1080.0);
        // A horizontal bar and a vertical bar, two pixels thick, centred on the aim.
        assert_eq!(rects[0], [0.0, 539.0, 1920.0, 541.0]);
        assert_eq!(rects[1], [959.0, 0.0, 961.0, 1080.0]);
        // They overlap at the centre: no hole in the middle of the cross.
        assert!(rects[0][2] > rects[1][0] && rects[1][3] > rects[0][1]);
        assert!(rects[1][0] <= scope.center[0] && rects[1][2] >= scope.center[0]);
        assert!(rects[0][1] <= scope.center[1] && rects[0][3] >= scope.center[1]);
        // The arms reach well past the circle so the mask hides their ends.
        assert!(rects[0][2] > scope.center[0] + scope.radius + scope.feather);
        assert!(rects[1][3] > scope.center[1] + scope.radius + scope.feather);
        // An odd width stays one whole pixel wide, on the pixel at the centre.
        let thin = SniperScope::for_picture([960.6, 540.6], 540.0);
        assert_eq!(thin.reticle_width, 1.0);
        let rects = thin.reticle_rects(1920.0, 540.0);
        assert_eq!(rects[0][3] - rects[0][1], 1.0);
        assert_eq!(rects[1][2] - rects[1][0], 1.0);
        assert!(rects[0][1] <= 540.6 && rects[0][3] >= 540.6);
        assert!(rects[1][0] <= 960.6 && rects[1][2] >= 960.6);
        assert_eq!(rects[0][1].fract(), 0.0);
        assert_eq!(rects[1][0].fract(), 0.0);
    }

    #[test]
    fn sniper_sight_overlay_is_the_scope() {
        let sight = ScopedSight::Sniper;
        let overlay = sight.overlay([960.0, 540.0], 1080.0).unwrap();
        assert_eq!(
            overlay,
            SightOverlay::Sniper(SniperScope::for_picture([960.0, 540.0], 1080.0))
        );
    }

    #[test]
    fn rifle_dot_uses_its_colour_and_scale() {
        let sight = ScopedSight::Dot {
            color: [0, 255, 0, 255],
            diameter: DEFAULT_SCOPE_DOT_DIAMETER,
            scale: 1.0,
        };
        let overlay = sight.overlay([700.0, 400.0], 1080.0).unwrap();
        let SightOverlay::Dot(dot) = overlay else {
            panic!("expected a dot");
        };
        assert_eq!(dot.center, [700.0, 400.0]);
        assert_eq!(dot.color, [0, 255, 0, 255]);
        assert!((dot.radius - 3.5).abs() < 1e-4);
        // Bigger scale, bigger dot; it grows with the picture height.
        let larger = ScopedSight::Dot {
            color: [255, 0, 0, 255],
            diameter: DEFAULT_SCOPE_DOT_DIAMETER,
            scale: 2.0,
        }
        .overlay([700.0, 400.0], 1080.0)
        .unwrap();
        let SightOverlay::Dot(dot) = larger else {
            panic!("expected a dot");
        };
        assert_eq!(dot.color, [255, 0, 0, 255]);
        assert!((dot.radius - 7.0).abs() < 1e-4);
        let half = sight.overlay([0.0, 0.0], 540.0).unwrap();
        let SightOverlay::Dot(dot) = half else {
            panic!("expected a dot");
        };
        assert!((dot.radius - 1.75).abs() < 1e-4);
        // Never thinner than one pixel, whatever the scale.
        let tiny = ScopedSight::Dot {
            color: DEFAULT_SCOPE_DOT_COLOR,
            diameter: 0.1,
            scale: 0.1,
        }
        .overlay([0.0, 0.0], 1080.0)
        .unwrap();
        let SightOverlay::Dot(dot) = tiny else {
            panic!("expected a dot");
        };
        assert_eq!(dot.radius, 1.0);
        // A broken scale falls back to 1.
        let broken = ScopedSight::Dot {
            color: DEFAULT_SCOPE_DOT_COLOR,
            diameter: DEFAULT_SCOPE_DOT_DIAMETER,
            scale: f32::NAN,
        }
        .overlay([0.0, 0.0], 1080.0)
        .unwrap();
        let SightOverlay::Dot(dot) = broken else {
            panic!("expected a dot");
        };
        assert!((dot.radius - 3.5).abs() < 1e-4);
    }

    #[test]
    fn default_dot_is_the_games_green() {
        // Brighter in green than in red or blue: the green scope dot, not the crosshair.
        assert!(DEFAULT_SCOPE_DOT_COLOR[1] > DEFAULT_SCOPE_DOT_COLOR[0] + 60);
        assert!(DEFAULT_SCOPE_DOT_COLOR[1] > DEFAULT_SCOPE_DOT_COLOR[2] + 60);
        assert_eq!(DEFAULT_SCOPE_DOT_COLOR[3], 255);
    }
}
