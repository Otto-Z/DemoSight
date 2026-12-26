//! Textures as plain RGBA8 pixels: decoding any level to them and writing them as a PNG.

use super::format::PixelFormat;
use crate::error::{Result, malformed};

const WHAT: &str = "texture";

/// The RGBA8 pixels of a level `width` x `height` in `format`: plain RGBA8 as it is, the colour
/// block formats (BC1, BC3, BC4, BC5, BC7) decoded, and BC6H as linear light cut off at 1. Other
/// formats are errors.
pub(super) fn decode(
    format: PixelFormat,
    level: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    let decoder = match format {
        PixelFormat::Rgba8 => return Ok(level.to_vec()),
        PixelFormat::Bc1 => texture2ddecoder::decode_bc1,
        PixelFormat::Bc3 => texture2ddecoder::decode_bc3,
        PixelFormat::Bc4 => texture2ddecoder::decode_bc4,
        PixelFormat::Bc5 => texture2ddecoder::decode_bc5,
        PixelFormat::Bc6h => return decode_bc6h(level, w, h),
        PixelFormat::Bc7 => texture2ddecoder::decode_bc7,
        other => return Err(malformed(WHAT, format!("no RGBA8 decoding of {other:?}"))),
    };
    let px = decode_blocks(format, decoder, level, (w, h))?;
    Ok(px
        .iter()
        .flat_map(|p| {
            let [b, g, r, a] = p.to_le_bytes();
            [r, g, b, a]
        })
        .collect())
}

/// The pixels of a BC6H level, cut off at 1. texture2ddecoder makes the second end of a block whose
/// ends have 16 bits black, and a value in the middle of the range the brightest.
fn decode_bc6h(level: &[u8], w: usize, h: usize) -> Result<Vec<u8>> {
    let blocks_x = w.div_ceil(4);
    let blocks = level.as_chunks::<16>().0;
    if blocks.len() < blocks_x * h.div_ceil(4) {
        return Err(malformed(WHAT, "Bc6h blocks: too few"));
    }
    let mut out = vec![255; w * h * 4];
    if w == 0 {
        return Ok(out);
    }
    for (row, blocks) in out.chunks_mut(w * 4 * 4).zip(blocks.chunks(blocks_x)) {
        for (bx, block) in blocks.iter().enumerate() {
            let mut texels = [0f32; 48];
            bcdec_rs::bc6h_float(block, &mut texels, 12, false);
            for (line, texels) in row.chunks_mut(w * 4).zip(texels.as_chunks::<12>().0) {
                let pixels = line.as_chunks_mut::<4>().0.iter_mut().skip(bx * 4);
                for (pixel, light) in pixels.zip(texels.as_chunks::<3>().0) {
                    for (to, light) in pixel.iter_mut().zip(light) {
                        *to = (light * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    Ok(out)
}

/// texture2ddecoder's block decoders: blocks, width, height, packed pixels out.
pub(super) type BlockDecoder =
    fn(&[u8], usize, usize, &mut [u32]) -> std::result::Result<(), &'static str>;

/// The pixels of a block-compressed level as the decoder makes them, packed as it packs them (a
/// byte each of blue, green, red and alpha from the lowest), with the channels that `fix`
/// rewrites made whole: texture2ddecoder reads the 48 bits of indices of a BC3 alpha or a BC4 or
/// BC5 channel into a `usize`, which keeps 32 of them on a 32-bit target (the browser's wasm), so
/// the last five texels of every block were drawn as the block's first value there.
pub(super) fn decode_blocks(
    format: PixelFormat,
    decoder: BlockDecoder,
    level: &[u8],
    (w, h): (usize, usize),
) -> Result<Vec<u32>> {
    let mut px = vec![0u32; w * h];
    decoder(level, w, h, &mut px)
        .map_err(|e| malformed(WHAT, format!("{format:?} blocks: {e}")))?;
    // (offset of the channel's 8 bytes in a block, the channel's place in the packed pixel)
    let channels: &[(usize, u32)] = match format {
        PixelFormat::Bc3 => &[(0, 3)],
        PixelFormat::Bc4 => &[(0, 2)],
        PixelFormat::Bc5 => &[(0, 2), (8, 1)],
        _ => &[],
    };
    let (bytes, blocks_x) = (format.block().2, w.div_ceil(4));
    for (block, data) in level.chunks_exact(bytes).enumerate() {
        let (bx, by) = (block % blocks_x * 4, block / blocks_x * 4);
        for &(at, channel) in channels {
            for (i, value) in channel_values(&data[at..at + 8]).into_iter().enumerate() {
                let (x, y) = (bx + i % 4, by + i / 4);
                if x < w && y < h {
                    let p = &mut px[y * w + x];
                    *p = *p & !(0xFF << (channel * 8)) | u32::from(value) << (channel * 8);
                }
            }
        }
    }
    Ok(px)
}

/// The 16 values of a block's 8-byte channel (the alpha of BC3, BC4's red, each of BC5's two), in
/// reading order: two end values and sixteen 3-bit steps between them.
fn channel_values(block: &[u8]) -> [u8; 16] {
    let (a, b) = (u16::from(block[0]), u16::from(block[1]));
    let mut steps = [a, b, 0, 0, 0, 0, 0, 255];
    if a > b {
        for (i, step) in steps.iter_mut().enumerate().skip(2) {
            *step = ((8 - i as u16) * a + (i as u16 - 1) * b) / 7;
        }
    } else {
        for (i, step) in steps.iter_mut().enumerate().take(6).skip(2) {
            *step = ((6 - i as u16) * a + (i as u16 - 1) * b) / 5;
        }
        steps[6] = 0;
    }
    let mut bits = u64::from_le_bytes([
        block[2], block[3], block[4], block[5], block[6], block[7], 0, 0,
    ]);
    std::array::from_fn(|_| {
        let value = steps[(bits & 7) as usize] as u8;
        bits >>= 3;
        value
    })
}

/// A PNG file of RGBA8 `pixels`.
pub(super) fn png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let err = |e: png::EncodingError| malformed(WHAT, format!("png: {e}"));
    let mut writer = encoder.write_header().map_err(err)?;
    writer.write_image_data(pixels).map_err(err)?;
    writer.finish().map_err(err)?;
    Ok(out)
}

/// RGBA8 `pixels` of `width` x `height` halved with a 2 x 2 box (a side of 1 stays 1); with
/// `srgb` the colour channels are averaged as light, alpha as it is.
pub(super) fn halve(pixels: &[u8], width: u32, height: u32, srgb: bool) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let (hw, hh) = ((w / 2).max(1), (h / 2).max(1));
    let to_light = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let from_light = |l: f32| {
        let c = if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        (c * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let mut out = vec![0u8; hw * hh * 4];
    for y in 0..hh {
        for x in 0..hw {
            let rows = [(2 * y).min(h - 1), (2 * y + 1).min(h - 1)];
            let cols = [(2 * x).min(w - 1), (2 * x + 1).min(w - 1)];
            for c in 0..4 {
                let texels = rows
                    .iter()
                    .flat_map(|r| cols.iter().map(move |col| pixels[(r * w + col) * 4 + c]));
                out[(y * hw + x) * 4 + c] = if srgb && c < 3 {
                    from_light(texels.map(to_light).sum::<f32>() / 4.0)
                } else {
                    (texels.map(u32::from).sum::<u32>() as f32 / 4.0).round() as u8
                };
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block of one colour whose ends have 16 bits, each texel drawn as the second end, which
    /// differs from the first by the 4 bits of `step`. The skies of CS2 are full of these.
    fn block(ends: [u16; 3], step: u16) -> [u8; 16] {
        let mut bits = 0b01111u128;
        let mut at = 5;
        let mut put = |value: u16, count: u32| {
            bits |= u128::from(value & (0xFFFF >> (16 - count))) << at;
            at += count;
        };
        for end in ends {
            put(end, 10);
        }
        for end in ends {
            put(step, 4);
            // The upper six bits come the other way round.
            put((end >> 10).reverse_bits() >> 10, 6);
        }
        put(0xFFFF, 15);
        for _ in 0..3 {
            put(0xFFFF, 16);
        }
        bits.to_le_bytes()
    }

    #[test]
    fn a_bc6h_block_of_16_bit_ends_keeps_its_second_end() {
        // Light of 1/2, 1 and 1/4, and of more than 1.
        let sky = block([29597, 31712, 27483], 0);
        let sun = block([40000; 3], 0b1111);
        let level = [sky, sun, sun, sky].concat();
        let pixels = decode(PixelFormat::Bc6h, &level, 6, 5).unwrap();
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&pixels[(y * 6 + x) * 4..][..4]).unwrap();
        for (x, y) in [(0, 0), (3, 3), (4, 4), (5, 4)] {
            assert_eq!(at(x, y), [128, 255, 64, 255], "{x} {y}");
        }
        for (x, y) in [(4, 0), (5, 3), (0, 4), (3, 4)] {
            assert_eq!(at(x, y), [255; 4], "{x} {y}");
        }
        assert_eq!(pixels.len(), 6 * 5 * 4);
        assert!(decode(PixelFormat::Bc6h, &level[..48], 6, 5).is_err());
    }
}
