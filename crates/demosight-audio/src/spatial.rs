//! Stereo spatialization using demosight-domain world helpers only.

use demosight_domain::{ViewAngles, WorldPoint};

pub const DEFAULT_MAX_DISTANCE_UNITS: f32 = 4096.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListenerPose {
    pub position: WorldPoint,
    pub view: ViewAngles,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StereoGain {
    pub left: f32,
    pub right: f32,
    pub attenuation: f32,
}

/// Equal-power pan and smooth distance rolloff in Hammer units.
pub fn spatialize(listener: &ListenerPose, source: WorldPoint, max_distance: f32) -> StereoGain {
    let distance = source.distance(listener.position);
    if !distance.is_finite() {
        return StereoGain {
            left: 0.0,
            right: 0.0,
            attenuation: 0.0,
        };
    }
    let max_distance = if max_distance.is_finite() && max_distance > 0.0 {
        max_distance
    } else {
        DEFAULT_MAX_DISTANCE_UNITS
    };
    let attenuation = if distance <= 0.0 {
        1.0
    } else {
        ((1.0 - distance / max_distance).clamp(0.0, 1.0)).powf(1.5)
    };
    pan(listener, source, attenuation)
}

/// Equal-power pan with the falloff a sound states itself: straight lines between
/// `[distance, gain]` points, flat beyond both ends.
pub fn spatialize_curve(
    listener: &ListenerPose,
    source: WorldPoint,
    curve: &[[f32; 2]],
) -> StereoGain {
    let distance = source.distance(listener.position);
    if !distance.is_finite() {
        return StereoGain {
            left: 0.0,
            right: 0.0,
            attenuation: 0.0,
        };
    }
    pan(listener, source, curve_gain(curve, distance))
}

fn curve_gain(curve: &[[f32; 2]], distance: f32) -> f32 {
    let Some(next) = curve.iter().position(|point| distance <= point[0]) else {
        return curve.last().map_or(1.0, |last| last[1]);
    };
    let [d1, g1] = curve[next];
    let Some([d0, g0]) = next.checked_sub(1).map(|before| curve[before]) else {
        return g1;
    };
    let span = d1 - d0;
    if span <= f32::EPSILON {
        g1
    } else {
        g0 + (g1 - g0) * (distance - d0) / span
    }
}

fn pan(listener: &ListenerPose, source: WorldPoint, attenuation: f32) -> StereoGain {
    let dx = source.x - listener.position.x;
    let dy = source.y - listener.position.y;
    let horizontal = (dx * dx + dy * dy).sqrt();
    let pan = if horizontal <= 1e-6 {
        0.0
    } else {
        let right = listener.view.right_xy();
        ((dx * right[0] + dy * right[1]) / horizontal).clamp(-1.0, 1.0)
    };
    let theta = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
    StereoGain {
        left: theta.cos() * attenuation,
        right: theta.sin() * attenuation,
        attenuation,
    }
}

/// Center a near-field self source (e.g. first-person own gun) while retaining attenuation.
pub fn spatialize_self(
    listener: &ListenerPose,
    source: WorldPoint,
    max_distance: f32,
) -> StereoGain {
    let mut gain = spatialize(listener, source, max_distance);
    let d = source.distance(listener.position);
    if d < 96.0 {
        let center = gain.attenuation.max(0.85) * std::f32::consts::FRAC_1_SQRT_2;
        gain.left = center;
        gain.right = center;
    }
    gain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener(yaw: f32) -> ListenerPose {
        ListenerPose {
            position: WorldPoint::ZERO,
            view: ViewAngles::new(0.0, yaw),
        }
    }

    #[test]
    fn facing_plus_x_right_is_minus_y_and_left_is_plus_y() {
        let l = listener(0.0);
        let right = spatialize(&l, WorldPoint::new(0.0, -100.0, 0.0), 4096.0);
        let left = spatialize(&l, WorldPoint::new(0.0, 100.0, 0.0), 4096.0);
        assert!(right.right > right.left, "right={right:?}");
        assert!(left.left > left.right, "left={left:?}");
        assert!((right.left - left.right).abs() < 1e-5);
        assert!((right.right - left.left).abs() < 1e-5);
    }

    #[test]
    fn curve_is_piecewise_linear_and_flat_beyond_its_ends() {
        let curve = [[100.0, 1.0], [200.0, 0.5], [200.0, 0.25], [300.0, 0.0]];
        for (distance, gain) in [(0.0, 1.0), (150.0, 0.75), (250.0, 0.125), (9e3, 0.0)] {
            assert!((curve_gain(&curve, distance) - gain).abs() < 1e-6);
        }
        assert_eq!(curve_gain(&[], 5.0), 1.0);
    }

    #[test]
    fn front_and_back_are_centered_and_attenuate_monotonically() {
        let l = listener(0.0);
        let front = spatialize(&l, WorldPoint::new(100.0, 0.0, 0.0), 4096.0);
        let back = spatialize(&l, WorldPoint::new(-100.0, 0.0, 0.0), 4096.0);
        assert!((front.left - front.right).abs() < 1e-5);
        assert!((back.left - back.right).abs() < 1e-5);
        let near = spatialize(&l, WorldPoint::new(100.0, 0.0, 0.0), 4096.0);
        let far = spatialize(&l, WorldPoint::new(1000.0, 0.0, 0.0), 4096.0);
        assert!(near.attenuation > far.attenuation);
        assert!(near.attenuation > 0.0);
        assert!(far.attenuation >= 0.0);
    }

    #[test]
    fn distance_zero_max_zero_and_finite_energy() {
        let l = listener(0.0);
        let same = spatialize(&l, WorldPoint::ZERO, 0.0);
        assert!(same.left.is_finite() && same.right.is_finite());
        assert!(same.left > 0.0 && same.right > 0.0);
        for (x, y, z) in [(0.0, 0.0, 0.0), (10.0, -20.0, 5.0), (5000.0, 10.0, 0.0)] {
            let g = spatialize(&l, WorldPoint::new(x, y, z), 4096.0);
            assert!(g.left.is_finite() && g.right.is_finite() && g.attenuation.is_finite());
            assert!(g.left * g.left + g.right * g.right <= 1.0 + 1e-5);
            assert!(g.left >= 0.0 && g.right >= 0.0);
        }
    }

    #[test]
    fn self_source_is_centered_and_loud() {
        let l = listener(30.0);
        let g = spatialize_self(&l, WorldPoint::new(2.0, -3.0, 4.0), 4096.0);
        assert!((g.left - g.right).abs() < 1e-5);
        assert!(g.left > 0.6);
    }

    #[test]
    fn non_finite_distance_returns_zero_gain() {
        let l = listener(0.0);
        let nan_src = WorldPoint::new(f32::NAN, 0.0, 0.0);
        let g1 = spatialize(&l, nan_src, 4096.0);
        let g2 = spatialize_curve(&l, nan_src, &[[0.0, 1.0], [100.0, 0.0]]);
        assert_eq!(g1.attenuation, 0.0);
        assert_eq!(g1.left, 0.0);
        assert_eq!(g1.right, 0.0);
        assert_eq!(g2.attenuation, 0.0);
        assert_eq!(g2.left, 0.0);
        assert_eq!(g2.right, 0.0);
    }
}
