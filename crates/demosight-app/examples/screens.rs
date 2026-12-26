//! Takes the pictures and frame times of the evidence capture without opening a window.
//!
//! Set `DEMOSIGHT_CAPTURE_DIR` (or legacy `OTTO_CAPTURE_DIR`) to the directory for the results, and `LOCALAPPDATA` to a directory in
//! it, so that the settings, notes and list of matches of the person are neither read nor changed:
//! `cargo run --release -p demosight-app --example screens -- <demo> [width]x[height]`
//!
//! A frame time here covers building the frame and waiting until the graphics card has drawn it.
//! In a window the two overlap, and putting the picture on the screen comes on top.

use demosight_app::DemoSightApp;
use demosight_app::capture::capture_dir_from_env;
use eframe::{App, egui, egui_wgpu};
use std::error::Error;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Instant;

type Outcome<T> = Result<T, Box<dyn Error>>;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn main() -> Outcome<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (demo, size) = match arguments.as_slice() {
        [demo] => (demo, [2560, 1440]),
        [demo, size] => (
            demo,
            size_of(size).ok_or("the size is written as 1920x1080")?,
        ),
        _ => return Err("screens <demo> [width]x[height]".into()),
    };
    let results =
        std::path::absolute(capture_dir_from_env().ok_or("DEMOSIGHT_CAPTURE_DIR is not set")?)?;
    if !std::path::absolute(demosight_platform::app_data_dir())?.starts_with(&results) {
        return Err("LOCALAPPDATA has to be a directory in DEMOSIGHT_CAPTURE_DIR".into());
    }
    let mut screen = Screen::open(size)?;
    let mut app = DemoSightApp::new(&screen.creation());
    app.set_hotkeys_enabled(false);
    app.settings.audio_volume = 0.0;
    app.open_match(demo.into());
    let mut frame = eframe::Frame::_new_kittest();
    while screen.draw(&mut app, &mut frame)? {}
    Ok(())
}

fn size_of(text: &str) -> Option<[u32; 2]> {
    let (width, height) = text.split_once('x')?;
    Some([width.parse().ok()?, height.parse().ok()?])
}

/// Stands in for the window.
struct Screen {
    context: egui::Context,
    state: egui_wgpu::RenderState,
    picture: wgpu::Texture,
    began: Instant,
}

impl Screen {
    fn open([width, height]: [u32; 2]) -> Outcome<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let mut limits = wgpu::Limits::default();
        limits.max_buffer_size = adapter.limits().max_buffer_size;
        limits.max_texture_array_layers = adapter.limits().max_texture_array_layers;
        let required_features = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features,
                required_limits: limits,
                ..Default::default()
            }))?;
        let picture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let options = egui_wgpu::RendererOptions::default();
        let renderer = egui_wgpu::Renderer::new(&device, FORMAT, options);
        Ok(Self {
            context: egui::Context::default(),
            state: egui_wgpu::RenderState {
                adapter,
                available_adapters: Vec::new(),
                instance,
                device,
                queue,
                target_format: FORMAT,
                renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
            },
            picture,
            began: Instant::now(),
        })
    }

    fn creation(&self) -> eframe::CreationContext<'static> {
        let mut creation = eframe::CreationContext::_new_kittest(self.context.clone());
        creation.wgpu_render_state = Some(self.state.clone());
        creation
    }

    /// Draw one frame. False once the app has closed its window.
    fn draw(&mut self, app: &mut DemoSightApp, frame: &mut eframe::Frame) -> Outcome<bool> {
        let pixels = egui::vec2(self.picture.width() as f32, self.picture.height() as f32);
        let points = pixels / self.context.pixels_per_point();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points)),
            max_texture_side: Some(self.state.device.limits().max_texture_dimension_2d as usize),
            time: Some(self.began.elapsed().as_secs_f64()),
            ..Default::default()
        };
        let output = self.context.run_ui(input, |ui| app.ui(ui, frame));
        let pixels_per_point = output.pixels_per_point;
        let shapes = self.context.tessellate(output.shapes, pixels_per_point);
        self.paint(&shapes, &output.textures_delta, pixels_per_point);
        self.state
            .device
            .poll(wgpu::PollType::wait_indefinitely())?;
        let commands = output
            .viewport_output
            .into_values()
            .flat_map(|viewport| viewport.commands);
        let mut open = true;
        for command in commands {
            match command {
                egui::ViewportCommand::Screenshot(callback) => {
                    callback.complete(Arc::new(self.read()?));
                }
                egui::ViewportCommand::Close => open = false,
                _ => {}
            }
        }
        Ok(open)
    }

    fn paint(
        &self,
        shapes: &[egui::ClippedPrimitive],
        textures: &egui::TexturesDelta,
        pixels_per_point: f32,
    ) {
        let egui_wgpu::RenderState { device, queue, .. } = &self.state;
        let mut renderer = self.state.renderer.write();
        for (id, changes) in &textures.set {
            for change in changes {
                renderer.update_texture(device, queue, *id, change);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.picture.width(), self.picture.height()],
            pixels_per_point,
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let mut commands = renderer.update_buffers(device, queue, &mut encoder, shapes, &screen);
        let view = self
            .picture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("screen"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), shapes, &screen);
        commands.push(encoder.finish());
        queue.submit(commands);
        for id in &textures.free {
            renderer.free_texture(id);
        }
    }

    fn read(&self) -> Outcome<egui::ColorImage> {
        let egui_wgpu::RenderState { device, queue, .. } = &self.state;
        let [width, height] = [self.picture.width(), self.picture.height()];
        let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screen"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            self.picture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            self.picture.size(),
        );
        queue.submit(Some(encoder.finish()));
        let (done, ready) = channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                // The receiver waits below.
                let _ = done.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        ready.recv()??;
        let bytes = buffer.slice(..).get_mapped_range()?.to_vec();
        let row = width as usize * 4;
        let pixels: Vec<u8> = bytes
            .chunks(stride as usize)
            .flat_map(|line| &line[..row])
            .copied()
            .collect();
        let size = [width as usize, height as usize];
        Ok(egui::ColorImage::from_rgba_premultiplied(size, &pixels))
    }
}
