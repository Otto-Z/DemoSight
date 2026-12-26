//! Takes one picture of the notes side of the watch screen, without a window. Evidence for N13.
//! The player's data folder is moved under `.demosight-local/night/notes-shot-data-<pid>` before the
//! app is created, so running this example cannot read or change the real settings, notes or
//! caches, even without setting `LOCALAPPDATA`.

use demosight_app::DemoSightApp;
use demosight_app::review::state::{Side, Tab};
use eframe::{App, egui, egui_wgpu};
use std::error::Error;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Instant;

type Outcome<T> = Result<T, Box<dyn Error>>;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn main() -> Outcome<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [demo, output] = arguments.as_slice() else {
        return Err("notes_shot <demo> <out.png>".into());
    };
    let work = std::env::current_dir()?.join(format!(
        ".demosight-local/night/notes-shot-data-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&work)?;
    demosight_platform::use_app_data_dir(work);
    let mut screen = Screen::open([1920, 1080])?;
    let mut app = DemoSightApp::new(&screen.creation());
    app.set_hotkeys_enabled(false);
    app.settings.audio_volume = 0.0;
    app.open_match(demo.into());
    let mut frame = eframe::Frame::_new_kittest();
    let began = Instant::now();
    let mut taken: Option<egui::ColorImage> = None;
    let mut added = false;
    while taken.is_none() && began.elapsed().as_secs() < 120 {
        screen.draw(&mut app, &mut frame)?;
        if let Some(game) = app.game()
            && app.map.is_some()
            && !app.map_upload_pending
            && !added
        {
            {
                added = true;
                app.clock.pause();
                app.open_tab(Tab::Watch);
                app.review.side = Side::Notes;
                app.review.panels = true;
                let player = game.players[0].id.display_key();
                let tick = game.rounds[0].live + 640;
                let _ = app.add_note(tick, "先架中路，等队友闪光再出", &[], Some(player));
                let player = game.players[6].id.display_key();
                let tick = game.rounds[game.rounds.len() / 2].live + 1920;
                let _ = app.add_note(tick, "B 点回防走拱门", &[], Some(player));
                for _ in 0..10 {
                    screen.draw(&mut app, &mut frame)?;
                }
                screen
                    .state
                    .device
                    .poll(wgpu::PollType::wait_indefinitely())?;
                taken = Some(screen.read()?);
            }
        }
    }
    let image = taken.ok_or("no picture was taken")?;
    let [width, height] = [image.width() as u32, image.height() as u32];
    let rgb: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
        .collect();
    let file = std::fs::File::create(output)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&rgb)?;
    println!("saved {output} {width}x{height}");
    Ok(())
}

/// Stands in for the window. Copied from `examples/screens.rs`, plus the last picture read back.
struct Screen {
    context: egui::Context,
    state: egui_wgpu::RenderState,
    picture: wgpu::Texture,
    began: Instant,
    last: Option<egui::ColorImage>,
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
            last: None,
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
        let mut output = self.context.run_ui(input, |ui| app.ui(ui, frame));
        let pixels_per_point = output.pixels_per_point;
        let shapes = self.context.tessellate(output.shapes, pixels_per_point);
        self.paint(&shapes, &output.textures_delta, pixels_per_point);
        // `paint` uploaded every delta; mark them consumed so the debug-build drop check passes.
        output.textures_delta.clear();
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
                    let image = self.read()?;
                    self.last = Some(image.clone());
                    callback.complete(Arc::new(image));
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
