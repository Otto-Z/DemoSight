//! Converts rendered pixels to the colour format video encoders take.

pub use rusty_h264_common::YuvFrame;

const SHIFT: i32 = 16;
const HALF: i32 = 1 << (SHIFT - 1);

/// `value` as a 16.16 fixed-point number scaled to the narrowed range of video levels.
const fn fixed(value: f64, levels: f64) -> i32 {
    (value * levels / 255.0 * (1 << SHIFT) as f64 + if value < 0.0 { -0.5 } else { 0.5 }) as i32
}

// BT.709, the colours every player assumes for HD video, in the usual 16-235 range.
const Y_R: i32 = fixed(0.2126, 219.0);
const Y_G: i32 = fixed(0.7152, 219.0);
const Y_B: i32 = fixed(0.0722, 219.0);
const U_R: i32 = fixed(-0.2126 / 1.8556, 224.0);
const U_G: i32 = fixed(-0.7152 / 1.8556, 224.0);
const U_B: i32 = fixed(0.5, 224.0);
const V_R: i32 = fixed(0.5, 224.0);
const V_G: i32 = fixed(-0.7152 / 1.5748, 224.0);
const V_B: i32 = fixed(-0.0722 / 1.5748, 224.0);

/// Convert `rgba` rows that start `stride` bytes apart, as read back from the GPU. `width` and
/// `height` must be even.
pub fn from_rgba(rgba: &[u8], stride: usize, width: usize, height: usize) -> YuvFrame {
    assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
    assert!(stride >= width * 4 && rgba.len() >= stride * (height - 1) + width * 4);
    let (half_w, half_h) = (width / 2, height / 2);
    let mut y = vec![0u8; width * height];
    let mut u = vec![0u8; half_w * half_h];
    let mut v = vec![0u8; half_w * half_h];
    let row = |index: usize| &rgba[index * stride..index * stride + width * 4];

    for (index, out) in y.chunks_exact_mut(width).enumerate() {
        for (out, pixel) in out.iter_mut().zip(row(index).as_chunks::<4>().0) {
            let [r, g, b, _] = pixel.map(i32::from);
            *out = (((Y_R * r + Y_G * g + Y_B * b + HALF) >> SHIFT) + 16) as u8;
        }
    }
    // One colour sample for every 2x2 pixels.
    for (index, (out_u, out_v)) in u
        .chunks_exact_mut(half_w)
        .zip(v.chunks_exact_mut(half_w))
        .enumerate()
    {
        let (top, bottom) = (row(index * 2), row(index * 2 + 1));
        for (((out_u, out_v), a), b) in out_u
            .iter_mut()
            .zip(out_v)
            .zip(top.as_chunks::<8>().0)
            .zip(bottom.as_chunks::<8>().0)
        {
            let sum = |c: usize| {
                i32::from(a[c]) + i32::from(a[c + 4]) + i32::from(b[c]) + i32::from(b[c + 4])
            };
            let [r, g, b] = [sum(0), sum(1), sum(2)];
            let scale = |value: i32| (((value + 2 * HALF * 2) >> (SHIFT + 2)) + 128) as u8;
            *out_u = scale(U_R * r + U_G * g + U_B * b);
            *out_v = scale(V_R * r + V_G * g + V_B * b);
        }
    }
    YuvFrame {
        width,
        height,
        y,
        u,
        v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(color: [u8; 3]) -> [u8; 3] {
        // A padded row length, as GPU read-back has.
        let stride = 256;
        let rgba: Vec<u8> = (0..stride * 4)
            .map(|byte| match byte % stride {
                column if column < 16 && column % 4 < 3 => color[column % 4],
                _ => 77,
            })
            .collect();
        let frame = from_rgba(&rgba, stride, 4, 4);
        assert!(frame.y.iter().all(|value| *value == frame.y[0]));
        assert!(frame.u.iter().all(|value| *value == frame.u[0]));
        assert!(frame.v.iter().all(|value| *value == frame.v[0]));
        assert_eq!((frame.y.len(), frame.u.len(), frame.v.len()), (16, 4, 4));
        [frame.y[0], frame.u[0], frame.v[0]]
    }

    #[test]
    fn known_colours_have_their_bt709_values() {
        assert_eq!(flat([0, 0, 0]), [16, 128, 128]);
        assert_eq!(flat([255, 255, 255]), [235, 128, 128]);
        assert_eq!(flat([255, 0, 0]), [63, 102, 240]);
        assert_eq!(flat([0, 255, 0]), [173, 42, 26]);
        assert_eq!(flat([0, 0, 255]), [32, 240, 118]);
    }
}
