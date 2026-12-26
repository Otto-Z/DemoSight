//! Single source of truth for coordinate frames and unit conversions.
//!
//! Hammer world space is Z-up and measured in Hammer units (inches).
//! Render space is right-handed Y-up and measured in Hammer units:
//! `render = (x, z, -y)`. glTF space is Y-up and measured in metres, with the
//! heatel export convention `gltf (x, y, z) -> Hammer (z, x, y) * units`.

use crate::{ViewAngles, WorldPoint};

/// 1 Hammer unit = 0.0254 m (one inch).
pub const METERS_PER_HAMMER_UNIT: f32 = 0.0254;
/// Hammer units per metre.
pub const HAMMER_UNITS_PER_METER: f32 = 1.0 / METERS_PER_HAMMER_UNIT;

/// Convert metres to Hammer units.
pub const fn meters_to_hammer_units(m: f32) -> f32 {
    m * HAMMER_UNITS_PER_METER
}

/// Convert Hammer units to metres.
pub const fn hammer_units_to_meters(u: f32) -> f32 {
    u * METERS_PER_HAMMER_UNIT
}

/// Convert a glTF position (Y-up, metres) to Hammer world space (Z-up, units).
pub fn gltf_to_world(point: [f32; 3]) -> WorldPoint {
    WorldPoint::new(
        meters_to_hammer_units(point[2]),
        meters_to_hammer_units(point[0]),
        meters_to_hammer_units(point[1]),
    )
}

/// Convert a Hammer world position to glTF space (Y-up, metres).
pub fn world_to_gltf(point: WorldPoint) -> [f32; 3] {
    [
        hammer_units_to_meters(point.y),
        hammer_units_to_meters(point.z),
        hammer_units_to_meters(point.x),
    ]
}

/// Convert a glTF direction (Y-up) to a Hammer world direction (Z-up).
pub fn gltf_dir_to_world(dir: [f32; 3]) -> [f32; 3] {
    [dir[2], dir[0], dir[1]]
}

/// Convert a Hammer world direction (Z-up) to a glTF direction (Y-up).
pub fn world_dir_to_gltf(dir: [f32; 3]) -> [f32; 3] {
    [dir[1], dir[2], dir[0]]
}

/// Convert a Hammer world direction to render space.
pub fn world_dir_to_render(dir: [f32; 3]) -> [f32; 3] {
    [dir[0], dir[2], -dir[1]]
}

/// Convert a render-space direction to Hammer world space.
pub fn render_dir_to_world(dir: [f32; 3]) -> [f32; 3] {
    [dir[0], -dir[2], dir[1]]
}

/// Convert a glTF position (Y-up, metres) to render space (Y-up, Hammer units).
pub fn gltf_to_render(point: [f32; 3]) -> [f32; 3] {
    gltf_to_world(point).to_render()
}

/// Convert a render-space position to glTF space (Y-up, metres).
pub fn render_to_gltf(point: [f32; 3]) -> [f32; 3] {
    world_to_gltf(WorldPoint::from_render(point))
}

/// Turns a direction by the pitch, yaw and roll of an entity of the game, in degrees: the roll
/// first, around x, then the pitch, on which down is positive, then the yaw.
pub fn rotate_by_angles([x, y, z]: [f32; 3], [pitch, yaw, roll]: [f32; 3]) -> [f32; 3] {
    let (sin, cos) = roll.to_radians().sin_cos();
    let (y, z) = (y * cos - z * sin, y * sin + z * cos);
    let (sin, cos) = pitch.to_radians().sin_cos();
    let (x, z) = (x * cos + z * sin, z * cos - x * sin);
    rotate_world_z([x, y, z], yaw)
}

/// Rotate a world-space vector around the Z axis by degrees (positive yaw turns left, +X to +Y).
pub fn rotate_world_z(v: [f32; 3], degrees: f32) -> [f32; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]]
}
/// Right-handed camera basis in Hammer world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewBasis {
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
}

impl ViewAngles {
    /// Normalized right-handed camera basis. Pitch is clamped to [-89, 89] to
    /// avoid a degenerate up vector for look-at matrices.
    pub fn basis(self) -> ViewBasis {
        let pitch = if self.pitch.is_finite() {
            self.pitch.clamp(-89.0, 89.0)
        } else {
            0.0
        };
        let yaw = if self.yaw.is_finite() { self.yaw } else { 0.0 };
        let forward = Self::new(pitch, yaw).forward();
        let world_up = [0.0_f32, 0.0, 1.0];
        // right = normalize(cross(forward, world_up))
        let mut right = cross(forward, world_up);
        let rl = (right[0] * right[0] + right[1] * right[1] + right[2] * right[2]).sqrt();
        if rl > 1e-6 {
            right = [right[0] / rl, right[1] / rl, right[2] / rl];
        } else {
            right = [0.0, 1.0, 0.0];
        }
        // up = cross(right, forward)
        let mut up = cross(right, forward);
        let ul = (up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt();
        if ul > 1e-6 {
            up = [up[0] / ul, up[1] / ul, up[2] / ul];
        } else {
            up = world_up;
        }
        ViewBasis { forward, right, up }
    }

    /// Add TickStore punch `[pitch, yaw]` in degrees to this view angle.
    /// Pitch is clamped to [-89, 89] and yaw is wrapped to [-180, 180].
    pub fn with_punch(self, punch: [f32; 2]) -> Self {
        let mut pitch = if self.pitch.is_finite() {
            self.pitch
        } else {
            0.0
        } + if punch[0].is_finite() { punch[0] } else { 0.0 };
        if !pitch.is_finite() {
            pitch = 0.0;
        }
        pitch = pitch.clamp(-89.0, 89.0);
        let mut yaw = if self.yaw.is_finite() { self.yaw } else { 0.0 }
            + if punch[1].is_finite() { punch[1] } else { 0.0 };
        if !yaw.is_finite() {
            yaw = 0.0;
        }
        yaw %= 360.0;
        if yaw > 180.0 {
            yaw -= 360.0;
        } else if yaw < -180.0 {
            yaw += 360.0;
        }
        Self { pitch, yaw }
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-4;

    fn close(a: [f32; 3], b: [f32; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < EPS, "a={a:?} b={b:?} i={i}");
        }
    }

    #[test]
    fn units_roundtrip_and_exact_ratio() {
        for v in [0.0_f32, 1.0, -1.0, 2.54, -12.5, 1000.0] {
            let h = meters_to_hammer_units(v);
            assert!((hammer_units_to_meters(h) - v).abs() < EPS);
            assert!((h - v * 39.37008).abs() < 0.01);
        }
        assert!((hammer_units_to_meters(1.0) - 0.0254).abs() < 1e-7);
        assert!((meters_to_hammer_units(1.0) - 39.37008).abs() < 1e-4);
    }

    #[test]
    fn world_render_quadrants_roundtrip() {
        let cases = [
            WorldPoint::new(10.0, 20.0, 30.0),
            WorldPoint::new(-10.0, 20.0, 30.0),
            WorldPoint::new(-10.0, -20.0, 30.0),
            WorldPoint::new(10.0, -20.0, 30.0),
        ];
        for p in cases {
            let r = p.to_render();
            close(r, [p.x, p.z, -p.y]);
            let back = WorldPoint::from_render(r);
            close([back.x, back.y, back.z], [p.x, p.y, p.z]);
            close(world_dir_to_render([p.x, p.y, p.z]), r);
            close(render_dir_to_world(r), [p.x, p.y, p.z]);
        }
    }

    #[test]
    fn gltf_world_quadrants_and_roundtrip() {
        let cases = [
            [1.0_f32, 2.0, 3.0],
            [-1.0, 2.0, 3.0],
            [-1.0, -2.0, 3.0],
            [1.0, -2.0, 3.0],
            [0.0, 0.0, 0.0],
            [2.54, -5.08, 7.62],
        ];
        for g in cases {
            let w = gltf_to_world(g);
            close(
                [w.x, w.y, w.z],
                [g[2] * 39.37008, g[0] * 39.37008, g[1] * 39.37008],
            );
            let back = world_to_gltf(w);
            close(back, g);
            let r = gltf_to_render(g);
            close(r, w.to_render());
            close(render_to_gltf(r), g);
        }
        let d = [1.0, -2.0, 3.0];
        close(world_dir_to_gltf(gltf_dir_to_world(d)), d);
        close(gltf_dir_to_world(d), [d[2], d[0], d[1]]);
    }

    #[test]
    fn view_basis_quadrants_are_orthonormal() {
        let cases = [
            (0.0, [1.0, 0.0, 0.0]),
            (90.0, [0.0, 1.0, 0.0]),
            (180.0, [-1.0, 0.0, 0.0]),
            (-90.0, [0.0, -1.0, 0.0]),
        ];
        for (yaw, expected) in cases {
            let b = ViewAngles::new(0.0, yaw).basis();
            close(b.forward, expected);
            let dot =
                b.forward[0] * b.right[0] + b.forward[1] * b.right[1] + b.forward[2] * b.right[2];
            assert!(dot.abs() < EPS);
            let up_dot = b.right[0] * b.up[0] + b.right[1] * b.up[1] + b.right[2] * b.up[2];
            assert!(up_dot.abs() < EPS);
            let len = (b.up[0] * b.up[0] + b.up[1] * b.up[1] + b.up[2] * b.up[2]).sqrt();
            assert!((len - 1.0).abs() < EPS);
        }
        let high = ViewAngles::new(89.9, 45.0).basis();
        assert!(high.forward.iter().all(|v| v.is_finite()));
        assert!(high.right.iter().all(|v| v.is_finite()));
        assert!(high.up.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn with_punch_clamps_and_wraps() {
        let base = ViewAngles::new(10.0, 170.0);
        let out = base.with_punch([200.0, 30.0]);
        assert!((out.pitch - 89.0).abs() < EPS);
        assert!((out.yaw + 160.0).abs() < EPS);
        let low = base.with_punch([-500.0, -400.0]);
        assert!((low.pitch + 89.0).abs() < EPS);
        assert!((low.yaw - 130.0).abs() < EPS);
        assert_eq!(base, ViewAngles::new(10.0, 170.0));
    }
}
