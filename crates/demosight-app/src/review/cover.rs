//! The last picture seen of a map, shown behind the list of matches and while a demo opens.

use super::paint::{Canvas, shade, shade_in};
use super::theme;
use crate::app::DemoSightApp;
use eframe::{egui, wgpu};
use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureId, TextureOptions, Vec2};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Wide enough for a background that is darkened and has text over it.
const WIDTH: u32 = 1600;

struct Loaded {
    map: String,
    picture: Option<ColorImage>,
}

#[derive(Default)]
pub struct Cover {
    /// Of which map, and its picture when there is one.
    shown: Option<(String, Option<TextureHandle>)>,
    coming: Option<Receiver<Loaded>>,
}

impl Cover {
    /// The picture of `map`, once it has been read from disk.
    fn of(&mut self, ctx: &egui::Context, map: &str) -> Option<&TextureHandle> {
        if let Some(coming) = &self.coming {
            match coming.try_recv() {
                Ok(loaded) => {
                    let texture = loaded
                        .picture
                        .map(|picture| ctx.load_texture("cover", picture, TextureOptions::LINEAR));
                    self.shown = Some((loaded.map, texture));
                    self.coming = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint(),
                Err(TryRecvError::Disconnected) => self.coming = None,
            }
        }
        let known = self.shown.as_ref().is_some_and(|(shown, _)| shown == map);
        if !known && self.coming.is_none() {
            let map = map.to_string();
            let (done, coming) = channel();
            std::thread::spawn(move || {
                let picture = read(&path_of(&map));
                // Nobody waits any more when the program was closed.
                let _ = done.send(Loaded { map, picture });
            });
            self.coming = Some(coming);
            ctx.request_repaint();
        }
        let (_, texture) = self.shown.as_ref().filter(|(shown, _)| shown == map)?;
        texture.as_ref()
    }
}

impl DemoSightApp {
    /// Paint the picture of `map` over the window, darkened by `stops`.
    pub fn draw_cover(&mut self, c: &Canvas<'_>, map: Option<&str>, stops: &[(f32, f32)]) {
        let window = c.backdrop.window;
        let ctx = c.ui.ctx();
        let Some(texture) = map.and_then(|map| self.review.cover.of(ctx, map)) else {
            // Light from above instead of a picture.
            shade_in(c.painter(), window, theme::DUSK, &[(0.0, 1.0), (0.7, 0.0)]);
            return;
        };
        let uv = filling(texture.resolution_vec2(), window.size());
        c.painter()
            .image(TextureId::from(texture), window, uv, Color32::WHITE);
        shade(c.painter(), window, stops);
    }

    /// Keep what the main picture shows now as the picture of this map.
    pub fn keep_cover(&mut self) {
        let (Some(demo), Some(renderer)) = (&self.demo, &self.render3d) else {
            return;
        };
        let seen = self.map.is_some() && self.viewport_textures[0].is_some();
        let Some(texture) = renderer.viewport_texture(0).filter(|_| seen) else {
            return;
        };
        let (width, height) = (texture.width(), texture.height());
        let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let device = renderer.device.clone();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cover"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut commands =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        commands.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        renderer.queue.submit(Some(commands.finish()));
        let map = demo.map_name.clone();
        let (done, coming) = channel();
        std::thread::spawn(move || {
            let picture = read_back(&device, &buffer)
                .map(|bytes| shrink(&bytes, stride as usize, [width as usize, height as usize]));
            if let Some(picture) = &picture
                && let Err(error) = write(&path_of(&map), picture)
            {
                tracing::warn!(%error, "the picture of the map could not be saved");
            }
            // Without a picture the list keeps the one it had.
            if picture.is_some() {
                let _ = done.send(Loaded { map, picture });
            }
        });
        self.review.cover.coming = Some(coming);
    }
}

fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Option<Vec<u8>> {
    let (done, ready) = channel();
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = done.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    ready.recv().ok()?.ok()?;
    let bytes = slice.get_mapped_range().ok()?.to_vec();
    Some(bytes)
}

/// Average the pixels of a picture down to the width covers are kept at.
fn shrink(bytes: &[u8], stride: usize, [width, height]: [usize; 2]) -> ColorImage {
    let step = width.div_ceil(WIDTH as usize).max(1);
    let size = [width / step, height / step];
    let count = (step * step) as u32;
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let mut sum = [0u32; 3];
            for row in 0..step {
                let first = (y * step + row) * stride + x * step * 4;
                for pixel in bytes[first..first + step * 4].as_chunks::<4>().0 {
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(*value);
                    }
                }
            }
            let [r, g, b] = sum.map(|sum| (sum / count) as u8);
            pixels.push(Color32::from_rgb(r, g, b));
        }
    }
    ColorImage::new(size, pixels)
}

fn path_of(map: &str) -> PathBuf {
    let name: String = map
        .chars()
        .map(|letter| {
            if letter.is_ascii_alphanumeric() {
                letter
            } else {
                '_'
            }
        })
        .collect();
    demosight_platform::app_data_dir()
        .join("covers")
        .join(format!("{name}.png"))
}

fn write(path: &Path, picture: &ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    let [width, height] = picture.resolution();
    let mut encoder = png::Encoder::new(&mut bytes, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels: Vec<u8> = picture
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
        .collect();
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    demosight_platform::atomic_write(path, &bytes)?;
    Ok(())
}

/// A cover written by [`write`]. Anything else in its place counts as no cover.
fn read(path: &Path) -> Option<ColorImage> {
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut reader = png::Decoder::new(file).read_info().ok()?;
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut bytes).ok()?;
    if info.color_type != png::ColorType::Rgb || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let size = [info.width as usize, info.height as usize];
    Some(ColorImage::from_rgb(size, &bytes[..info.buffer_size()]))
}

/// The part of a picture that fills a window of another shape without stretching.
fn filling(picture: Vec2, window: Vec2) -> Rect {
    let scale = (window.x / picture.x).max(window.y / picture.y);
    let part = window / (picture * scale);
    Rect::from_center_size(Pos2::new(0.5, 0.5), part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cover_is_the_same_after_writing_and_reading_it() {
        let folder = std::env::temp_dir().join(format!("demosight-cover-{}", std::process::id()));
        let path = folder.join("de_mirage.png");
        let pixels = (0..6).map(|value| Color32::from_rgb(value * 40, 7, 255 - value));
        let picture = ColorImage::new([3, 2], pixels.collect());
        write(&path, &picture).unwrap();
        assert_eq!(read(&path).unwrap(), picture);
        std::fs::write(&path, b"not a picture").unwrap();
        assert!(read(&path).is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_large_picture_is_averaged() {
        // 3200 wide, two rows, with padding at the end of each row.
        let stride = 3200 * 4 + 256;
        let mut bytes = vec![0; stride * 2];
        for row in bytes.chunks_mut(stride) {
            for (index, pixel) in row[..3200 * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .enumerate()
            {
                pixel.copy_from_slice(&[if index % 2 == 0 { 100 } else { 200 }, 10, 20, 0]);
            }
        }
        let small = shrink(&bytes, stride, [3200, 2]);
        assert_eq!(small.resolution(), [1600, 1]);
        assert!(
            small
                .pixels()
                .iter()
                .all(|p| *p == Color32::from_rgb(150, 10, 20))
        );
    }

    #[test]
    fn a_cover_fills_the_window_and_keeps_its_shape() {
        let uv = filling(Vec2::new(1600.0, 900.0), Vec2::new(1000.0, 1000.0));
        assert_eq!(uv.height(), 1.0);
        assert!((uv.width() - 0.5625).abs() < 1e-4);
        assert!((uv.center().x - 0.5).abs() < 1e-4);
    }
}
