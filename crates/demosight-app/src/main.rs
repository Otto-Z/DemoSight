// A window, without a console behind it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    let migrated = demosight_platform::migrate_legacy_user_data_if_needed();
    let _logging = demosight_logging::init_logging();
    match migrated {
        Ok(true) => tracing::info!("migrated legacy user data from OttoDemoCs2 to DemoSight"),
        Ok(false) => {}
        Err(error) => tracing::warn!("legacy user data migration skipped: {error}"),
    }
    tracing::info!("application startup: renderer=wgpu ui=egui");
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = wgpu_options.wgpu_setup {
        setup.device_descriptor = std::sync::Arc::new(|adapter| {
            let mut limits = eframe::wgpu::Limits::default();
            limits.max_buffer_size = adapter.limits().max_buffer_size;
            limits.max_texture_array_layers = adapter.limits().max_texture_array_layers;
            let required_features =
                adapter.features() & eframe::wgpu::Features::TEXTURE_COMPRESSION_BC;
            eframe::wgpu::DeviceDescriptor {
                label: Some("demosight"),
                required_features,
                required_limits: limits,
                ..Default::default()
            }
        });
    }
    if demosight_app::capture::capture_dir_from_env().is_some() {
        // Frame rates are only comparable between builds when they are not capped by vsync.
        wgpu_options.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1600.0, 900.0])
            .with_min_inner_size([1200.0, 680.0])
            .with_icon(demosight_app::review::icon::window_icon())
            .with_title("DemoSight v0.1.0"),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    let result = eframe::run_native(
        "DemoSight",
        options,
        Box::new(|cc| {
            let mut app = demosight_app::DemoSightApp::new(cc);
            app.open_arguments(std::env::args_os().skip(1));
            demosight_app::cache_cleanup::spawn_default_cleanup();
            Ok(Box::new(app))
        }),
    );
    match &result {
        Ok(()) => tracing::info!("application shutdown: normal"),
        Err(error) => tracing::error!("application shutdown: {error}"),
    }
    result
}
