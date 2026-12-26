//! The picture of the program in the title bar and the taskbar.

use super::theme::{CT, T};
use eframe::egui;
use egui::{Color32, IconData, Pos2, Vec2, pos2, vec2};

const SIZE: usize = 64;
/// Points looked at along each side of a pixel, for smooth edges.
const SAMPLES: usize = 4;
const GROUND: Color32 = Color32::from_rgb(20, 20, 22);

/// A play sign above a line in the colours of the two teams.
pub fn window_icon() -> IconData {
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut sum = [0.0f32; 4];
            for sample in 0..SAMPLES * SAMPLES {
                let part = vec2((sample % SAMPLES) as f32, (sample / SAMPLES) as f32);
                let at = pos2(x as f32, y as f32) + (part + Vec2::splat(0.5)) / SAMPLES as f32;
                if let Some(color) = color_at(at * (1.0 / SIZE as f32)) {
                    for (sum, value) in sum.iter_mut().zip(color.to_array()) {
                        *sum += f32::from(value);
                    }
                }
            }
            let cover = sum[3] / 255.0;
            let share = if cover > 0.0 { 1.0 / cover } else { 0.0 };
            rgba.extend(sum[..3].iter().map(|value| (value * share).round() as u8));
            rgba.push((sum[3] / (SAMPLES * SAMPLES) as f32).round() as u8);
        }
    }
    IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

/// The colour at a place in a square of one by one.
fn color_at(at: Pos2) -> Option<Color32> {
    const ROUND: f32 = 0.23;
    let past = ((at - pos2(0.5, 0.5)).abs() - Vec2::splat(0.5 - ROUND)).max(Vec2::ZERO);
    if past.length() > ROUND {
        return None;
    }
    let (left, right, top, bottom) = (0.37, 0.71, 0.2, 0.62);
    let middle = (top + bottom) / 2.0;
    let reach = (right - at.x) / (right - left) * (bottom - top) / 2.0;
    if at.x >= left && (at.y - middle).abs() <= reach {
        return Some(Color32::WHITE);
    }
    if (0.735..0.8).contains(&at.y) && (0.24..0.76).contains(&at.x) {
        return Some(if at.x < 0.5 { T } else { CT });
    }
    Some(GROUND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_has_clear_corners_and_a_white_sign() {
        let icon = window_icon();
        assert_eq!(icon.rgba.len(), SIZE * SIZE * 4);
        let pixel = |x: usize, y: usize| &icon.rgba[(y * SIZE + x) * 4..][..4];
        assert_eq!(pixel(0, 0)[3], 0);
        assert_eq!(pixel(30, 26), [255, 255, 255, 255]);
        assert_eq!(pixel(20, 49), [T.r(), T.g(), T.b(), 255]);
        assert_eq!(pixel(44, 49), [CT.r(), CT.g(), CT.b(), 255]);
    }
}
