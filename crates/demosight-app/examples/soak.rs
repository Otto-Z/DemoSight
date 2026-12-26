//! Long soak: jumps around a demo and draws frames without opening a window, printing memory and
//! frame times every fifty jumps.
//!
//! `cargo run --release -p demosight-app --example soak -- <demo> [jumps]`
//!
//! The first thing `main` does is send the player's data folder to `.demosight-local/night/soak-data`,
//! so settings, notes and caches of the person are neither read nor changed. The window stand-in
//! is copied from `examples/screens.rs`.

use demosight_app::DemoSightApp;
use demosight_app::review::state::{ReplayView, View};
use demosight_render3d::CameraMode;
use eframe::{App, egui, egui_wgpu};
use std::error::Error;
use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

type Outcome<T> = Result<T, Box<dyn Error>>;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// How many jumps the full run makes.
const JUMPS: usize = 600;
/// How many frames are drawn at each jump.
const FRAMES_PER_JUMP: usize = 20;
/// Every this many jumps the player, the camera and the view are changed.
const CHANGE_EVERY: usize = 50;
/// A fixed seed, so two runs jump to the same ticks.
const SEED: u64 = 0x5EA0_C0DE_1234_5678;
/// The order of the four ways of looking at the match.
const LOOKS: [Look; 4] = [Look::FirstPerson, Look::Follow, Look::Five, Look::Replay];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    FirstPerson,
    Follow,
    Five,
    Replay,
}

/// A small deterministic generator, so the run needs no new library.
struct Rolls(u64);

impl Rolls {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 { 0 } else { self.next() % bound }
    }
}

fn main() -> Outcome<()> {
    let work = std::env::current_dir()?.join(".demosight-local/night/soak-data");
    std::fs::create_dir_all(&work)?;
    demosight_platform::use_app_data_dir(work);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (demo, jumps) = match arguments.as_slice() {
        [demo] => (demo.clone(), JUMPS),
        [demo, count] => (
            demo.clone(),
            count.parse().map_err(|_| "jumps is a number")?,
        ),
        _ => return Err("soak <demo> [jumps]".into()),
    };
    let mut screen = Screen::open([1920, 1080])?;
    let mut app = DemoSightApp::new(&screen.creation());
    app.set_hotkeys_enabled(false);
    app.settings.audio_volume = 0.0;
    app.open_match(demo.into());
    let mut frame = eframe::Frame::_new_kittest();

    // 1. Load the demo and wait until the map and models are there.
    let loading = Instant::now();
    let mut loading_frames = 0usize;
    while !(app.demo.is_some()
        && app.game().is_some()
        && app.map.is_some()
        && !app.map_upload_pending)
    {
        if loading.elapsed() > Duration::from_secs(600) {
            return Err("the demo or map did not finish loading".into());
        }
        screen.draw(&mut app, &mut frame)?;
        loading_frames += 1;
    }
    println!(
        "载入完成：{} 帧，{:.1} 秒",
        loading_frames,
        loading.elapsed().as_secs_f32()
    );

    // 2. Fixed seed, 600 ticks picked inside the playback range.
    let first = app.clock.first_tick().get();
    let last = app.clock.last_tick().get();
    let mut rolls = Rolls(SEED);
    let mut ticks = Vec::with_capacity(jumps);
    for _ in 0..jumps {
        ticks.push(first + rolls.below((last - first + 1).max(1) as u64) as i32);
    }

    let mut total_draws = 0usize;
    for (index, tick) in ticks.iter().enumerate() {
        let look = LOOKS[(index / CHANGE_EVERY) % LOOKS.len()];
        if index % CHANGE_EVERY == 0 {
            change_look(&mut app, look, index / CHANGE_EVERY);
        }
        // Go to the chosen tick once. For the death replay, the jump is to the selected player's
        // death in the round at that tick, when they died there.
        app.clock.seek(f64::from(*tick));
        app.invalidate_scene_cache();
        if look == Look::Replay {
            let death = app.game().and_then(|game| app.death_on_screen(&game));
            match death {
                Some(at) => app.start_replay(at),
                None => app.leave_replay(),
            }
        }
        // Draw a few frames to let the jump settle before timing the twenty.
        for _ in 0..2 {
            screen.draw(&mut app, &mut frame)?;
            total_draws += 1;
        }
        let mut times = Vec::with_capacity(FRAMES_PER_JUMP);
        for _ in 0..FRAMES_PER_JUMP {
            let began = Instant::now();
            if look != Look::Replay {
                app.clock.seek(f64::from(*tick));
            }
            app.invalidate_scene_cache();
            screen.draw(&mut app, &mut frame)?;
            times.push(began.elapsed().as_secs_f32() * 1000.0);
            total_draws += 1;
        }
        if (index + 1) % CHANGE_EVERY == 0 {
            let average = times.iter().sum::<f32>() / times.len() as f32;
            let slowest = times.iter().copied().fold(0.0f32, f32::max);
            let memory = process_memory_bytes().map_or_else(
                || "?".to_string(),
                |bytes| format!("{:.1}", bytes as f64 / (1024.0 * 1024.0)),
            );
            println!(
                "第 {:>3} 次：内存 {:>8} MB，这 {} 次平均帧时间 {:>6.2} 毫秒，最慢一帧 {:>6.2} 毫秒（累计画了 {} 帧）",
                index + 1,
                memory,
                CHANGE_EVERY,
                average,
                slowest,
                total_draws
            );
            let _ = std::io::stdout().flush();
        }
    }
    println!("完成 {} 次跳转，共画 {} 帧。", ticks.len(), total_draws);
    Ok(())
}

/// Every fifty jumps: the next player, then the next way of looking at the match.
fn change_look(app: &mut DemoSightApp, look: Look, round: usize) {
    let players = app.game().map_or(0, |game| game.players.len());
    if players > 0 {
        let player = round % players;
        app.review.selected = player;
        app.review.floor = None;
    }
    app.leave_replay();
    app.show_view(View::One);
    app.review.panels = true;
    match look {
        Look::FirstPerson => app.set_camera_mode(CameraMode::FirstPerson),
        Look::Follow => app.set_camera_mode(CameraMode::Follow),
        Look::Five => {
            app.set_camera_mode(CameraMode::FirstPerson);
            app.show_view(View::Five);
        }
        Look::Replay => {
            app.set_camera_mode(CameraMode::FirstPerson);
            app.review.replay_view = match round % 3 {
                0 => ReplayView::Both,
                1 => ReplayView::Killer,
                _ => ReplayView::Victim,
            };
        }
    }
}

/// How many bytes this process uses now, asked of the operating system from outside: the
/// working set that Task Manager shows as memory. PowerShell is already on the machine.
fn process_memory_bytes() -> Option<u64> {
    let script = format!("(Get-Process -Id {}).WorkingSet64", std::process::id());
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.trim().parse().ok()
}

/// Stands in for the window. Copied from `examples/screens.rs`.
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
