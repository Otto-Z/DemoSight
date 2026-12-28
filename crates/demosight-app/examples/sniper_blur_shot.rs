//! Captures real-demo offscreen screenshots proving M5 sniper scope movement blur.
//!
//! Isolates app data to `.demosight-local/s2-data` before creating `DemoSightApp`.
//! Reads `$USERPROFILE\OttoSamples\demo21.dem` (or optional first CLI arg) read-only.
//! Never prints player names, SteamIDs, or local username paths.
//!
//! Run:
//!   cargo run --release -p demosight-app --example sniper_blur_shot

use demosight_app::DemoSightApp;
use demosight_app::review::state::Tab;
use demosight_app::sight::sniper_blur;
use demosight_domain::{PlayerId, WeaponCategory, classify_weapon};
use demosight_render3d::CameraMode;
use eframe::{App, egui, egui_wgpu};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Instant;

type Outcome<T> = Result<T, Box<dyn Error>>;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const OUT_DIR: &str = ".demosight-local/night/s2-sniper";
const DATA_DIR: &str = ".demosight-local/s2-data";

#[derive(Clone)]
struct Moment {
    label: &'static str,
    player: PlayerId,
    tick: i32,
    weapon_category: WeaponCategory,
    speed_xy: f32,
    flash: f32,
}

fn default_demo_path() -> Outcome<PathBuf> {
    if let Some(arg) = std::env::args().nth(1) {
        return Ok(PathBuf::from(arg));
    }
    let home = std::env::var_os("USERPROFILE")
        .ok_or("USERPROFILE is not set; pass a demo path as argument")?;
    Ok(PathBuf::from(home).join("OttoSamples").join("demo21.dem"))
}

fn is_target_sniper(weapon: &str) -> bool {
    let lower = weapon.to_ascii_lowercase();
    lower.contains("awp") || lower.contains("ssg08") || lower.contains("ssg 08")
}

fn find_moments(app: &DemoSightApp) -> Outcome<(Moment, Moment)> {
    let demo = app.demo.as_ref().ok_or("demo not loaded")?;
    let store = demo.doc.tick_store();
    let names = &store.weapon_names;
    let first = store.first_tick;
    let last = store.last_tick;

    let mut still: Option<Moment> = None;
    let mut moving: Option<Moment> = None;
    let mut scanned_scoped = 0usize;

    // Step through ticks in coarse increments first so the scan finishes quickly.
    for tick in (first..=last).step_by(4) {
        for state in store.players_at_exact(tick) {
            if !state.alive || !state.is_scoped || state.flash > 0.05 {
                continue;
            }
            let Some(wid) = state.weapon_id else {
                continue;
            };
            let Some(weapon_name) = names.get(wid as usize) else {
                continue;
            };
            if classify_weapon(weapon_name) != WeaponCategory::Sniper
                || !is_target_sniper(weapon_name)
            {
                continue;
            }
            scanned_scoped += 1;
            let speed_xy = state.velocity[0].hypot(state.velocity[1]);
            if speed_xy < 10.0 && still.is_none() {
                still = Some(Moment {
                    label: "still",
                    player: state.id.clone(),
                    tick,
                    weapon_category: WeaponCategory::Sniper,
                    speed_xy,
                    flash: state.flash,
                });
            }
            if speed_xy >= 80.0 {
                let replace = match &moving {
                    None => true,
                    Some(prev) => {
                        // Prefer a clear, high-speed scoped strafe near full blur (~120..180).
                        let prev_score = (prev.speed_xy - 150.0).abs();
                        let next_score = (speed_xy - 150.0).abs();
                        prev.speed_xy < 110.0 && speed_xy >= 110.0
                            || (prev.speed_xy >= 110.0 && next_score < prev_score)
                            || (prev.speed_xy < 110.0 && speed_xy > prev.speed_xy)
                    }
                };
                if replace {
                    moving = Some(Moment {
                        label: "moving",
                        player: state.id.clone(),
                        tick,
                        weapon_category: WeaponCategory::Sniper,
                        speed_xy,
                        flash: state.flash,
                    });
                }
            }
        }
    }

    println!(
        "scan complete: tick_range={}..={} scoped_awp_ssg_samples={}",
        first, last, scanned_scoped
    );
    let still = still.ok_or("no still scoped AWP/SSG 08 moment (speed_xy < 10.0) found")?;
    let moving = moving.ok_or("no moving scoped AWP/SSG 08 moment (speed_xy >= 80.0) found")?;
    Ok((still, moving))
}

fn save_png(path: &Path, image: &egui::ColorImage) -> Outcome<()> {
    let [width, height] = [image.width() as u32, image.height() as u32];
    let rgb: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
        .collect();
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

fn pixel_diff_around_center(
    a: &egui::ColorImage,
    b: &egui::ColorImage,
    half_box: usize,
) -> (usize, usize, u8) {
    let [w, h] = [a.width(), a.height()];
    assert_eq!([b.width(), b.height()], [w, h], "image sizes must match");
    let cx = w / 2;
    let cy = h / 2;
    let x0 = cx.saturating_sub(half_box);
    let x1 = (cx + half_box).min(w);
    let y0 = cy.saturating_sub(half_box);
    let y1 = (cy + half_box).min(h);
    let mut box_diff = 0usize;
    let mut total_diff = 0usize;
    let mut max_delta = 0u8;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let pa = a.pixels()[row + x];
            let pb = b.pixels()[row + x];
            let dr = pa.r().abs_diff(pb.r());
            let dg = pa.g().abs_diff(pb.g());
            let db = pa.b().abs_diff(pb.b());
            let d = dr.max(dg).max(db);
            if d > 0 {
                total_diff += 1;
                if d > max_delta {
                    max_delta = d;
                }
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    box_diff += 1;
                }
            }
        }
    }
    (box_diff, total_diff, max_delta)
}

fn capture_shot(
    screen: &mut Screen,
    app: &mut DemoSightApp,
    frame: &mut eframe::Frame,
    moment: &Moment,
    blur_enabled: bool,
    filename: &str,
) -> Outcome<egui::ColorImage> {
    app.clock.pause();
    app.open_tab(Tab::Watch);
    app.review.panels = false;
    app.review.replay = None;
    if let Some(index) = app.game().and_then(|g| g.player_of(&moment.player)) {
        app.review.selected = index;
    }
    app.show_view(demosight_app::review::state::View::One);
    app.hud_settings.sniper_move_blur = blur_enabled;
    app.set_camera_mode(CameraMode::FirstPerson);
    app.select_player(moment.player.clone());
    app.follow_selected = true;
    app.clock.seek(moment.tick as f64);
    app.invalidate_scene_cache();
    for _ in 0..12 {
        screen.draw(app, frame)?;
    }
    screen
        .state
        .device
        .poll(wgpu::PollType::wait_indefinitely())?;
    let actual_tick = app.clock.exact_tick().get();
    if let Some(snap) = app.current_players.iter().find(|p| p.id == moment.player) {
        let actual_speed = app
            .demo
            .as_ref()
            .and_then(|d| d.doc.tick_store().velocity_at(&moment.player, actual_tick))
            .map_or(0.0, |v| v[0].hypot(v[1]));
        println!(
            "  state check: req_tick={} actual_tick={} cam={:?} alive={} scoped={} weapon={:?} actual_speed_xy={:.2}",
            moment.tick,
            actual_tick,
            app.camera_mode,
            snap.alive,
            snap.is_scoped,
            snap.active_weapon,
            actual_speed
        );
    } else {
        println!(
            "  state check: req_tick={} actual_tick={} cam={:?} player NOT in current_players (len={})",
            moment.tick,
            actual_tick,
            app.camera_mode,
            app.current_players.len()
        );
    }
    let image = screen.read()?;
    let out_path = Path::new(OUT_DIR).join(filename);
    save_png(&out_path, &image)?;
    let blur = sniper_blur(blur_enabled, moment.speed_xy);
    println!(
        "shot={filename} size={}x{} moment={} tick={} category={:?} speed_xy={:.2} flash={:.3} blur_enabled={blur_enabled} blur={blur:.4}",
        image.width(),
        image.height(),
        moment.label,
        moment.tick,
        moment.weapon_category,
        moment.speed_xy,
        moment.flash
    );
    Ok(image)
}

fn wait_ready(
    screen: &mut Screen,
    app: &mut DemoSightApp,
    frame: &mut eframe::Frame,
    demo_path: &Path,
) -> Outcome<()> {
    app.set_hotkeys_enabled(false);
    app.settings.audio_volume = 0.0;
    app.open_match(demo_path.to_path_buf());
    let began = Instant::now();
    while began.elapsed().as_secs() < 180 {
        screen.draw(app, frame)?;
        if app.game().is_some() && app.map.is_some() && !app.map_upload_pending {
            return Ok(());
        }
    }
    Err("timed out waiting for demo and map to finish loading".into())
}

fn main() -> Outcome<()> {
    let demo_path = default_demo_path()?;
    if !demo_path.exists() {
        return Err("demo file not found".into());
    }
    let data_dir = std::env::current_dir()?.join(DATA_DIR);
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(OUT_DIR)?;
    demosight_platform::use_app_data_dir(data_dir);

    // 1080p capture session
    let mut screen_1080 = Screen::open([1920, 1080])?;
    let mut app_1080 = DemoSightApp::new(&screen_1080.creation());
    let mut frame_1080 = eframe::Frame::_new_kittest();
    wait_ready(&mut screen_1080, &mut app_1080, &mut frame_1080, &demo_path)?;
    let (still, moving) = find_moments(&app_1080)?;
    let _still_1080 = capture_shot(
        &mut screen_1080,
        &mut app_1080,
        &mut frame_1080,
        &still,
        true,
        "still-1080p-blur-on.png",
    )?;
    let moving_1080_on = capture_shot(
        &mut screen_1080,
        &mut app_1080,
        &mut frame_1080,
        &moving,
        true,
        "moving-1080p-blur-on.png",
    )?;
    let moving_1080_off = capture_shot(
        &mut screen_1080,
        &mut app_1080,
        &mut frame_1080,
        &moving,
        false,
        "moving-1080p-blur-off.png",
    )?;

    let (box_diff, total_diff, max_delta) =
        pixel_diff_around_center(&moving_1080_on, &moving_1080_off, 120);
    println!(
        "diff(moving-1080p-blur-on vs off): center_240x240_changed_px={box_diff} total_changed_px={total_diff} max_channel_delta={max_delta}"
    );
    drop(app_1080);
    drop(screen_1080);

    // 1440p capture session
    let mut screen_1440 = Screen::open([2560, 1440])?;
    let mut app_1440 = DemoSightApp::new(&screen_1440.creation());
    let mut frame_1440 = eframe::Frame::_new_kittest();
    wait_ready(&mut screen_1440, &mut app_1440, &mut frame_1440, &demo_path)?;
    let _moving_1440_on = capture_shot(
        &mut screen_1440,
        &mut app_1440,
        &mut frame_1440,
        &moving,
        true,
        "moving-1440p-blur-on.png",
    )?;
    Ok(())
}

/// Offscreen egui+wgpu host mirroring `examples/screens.rs`.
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
