//! Active viewport texture registration, performance panel, and eframe::App entry point.

use crate::app::*;
use demosight_render3d::PerfSnapshot;
use eframe::egui;
use std::time::Instant;

impl DemoSightApp {
    /// Register or refresh native egui textures for all five viewports. Only a viewport
    /// whose target size changed is re-registered; stable frames allocate nothing.
    pub fn reregister_viewport_texture(&mut self, index: usize) {
        let (Some(rs), Some(renderer)) = (&self.wgpu_state, &self.render3d) else {
            return;
        };
        let Some(view) = renderer.viewport_texture_view(index) else {
            return;
        };
        let mut rw = rs.renderer.write();
        if let Some(old) = self.viewport_textures[index].take() {
            rw.free_texture(&old);
        }
        let id = rw.register_native_texture(&rs.device, view, wgpu::FilterMode::Linear);
        self.viewport_textures[index] = Some(id);
        if index == 0 {
            self.texture_id = Some(id);
        }
    }

    pub fn draw_performance_panel(&mut self, ctx: &egui::Context) {
        let mut open = self.show_perf_panel;
        let snapshot = self.performance_stats();
        let (mean, worst, draws, triangles, buffers) = performance_panel_values(&snapshot);
        egui::Window::new("性能面板")
            .open(&mut open)
            .resizable(false)
            .default_width(320.0)
            .show(ctx, |ui| {
                ui.label("帧时间口径：窗口内最近最多 600 帧；最慢 1% 为降序最慢 ceil(N×1%) 帧（至少 1 帧）的平均。");
                ui.label("GPU 口径：仅本帧 Render3d::render() 的实际 3D 提交；初始化 buffer 不计入每帧新建数。");
                ui.separator();
                ui.label(format!("平均帧时间：{mean}"));
                ui.label(format!("最慢 1% 帧：{worst}"));
                ui.label(format!("绘制次数：{draws}"));
                ui.label(format!("三角形数：{triangles}"));
                ui.label(format!("每帧新建 GPU 缓冲：{buffers}"));
            });
        self.show_perf_panel = open;
    }
}

fn format_metric(value: Option<f32>, suffix: &str) -> String {
    match value {
        Some(value) if value.is_finite() => format!("{value:.2} {suffix}"),
        _ => "—".to_string(),
    }
}

/// Pure formatting for the performance panel. All values come from `PerfSnapshot`; absent
/// data is shown as an em dash rather than guessed as zero.
pub fn performance_panel_values(
    snapshot: &PerfSnapshot,
) -> (String, String, String, String, String) {
    let mean = format_metric(snapshot.frame.mean_ms(), "ms");
    let worst = format_metric(snapshot.frame.worst_one_percent_ms(), "ms");
    let draws = if snapshot.has_3d_view {
        snapshot.gpu.draw_calls.to_string()
    } else {
        "—".to_string()
    };
    let triangles = if snapshot.has_3d_view {
        snapshot.gpu.triangles.to_string()
    } else {
        "—".to_string()
    };
    let buffers = if snapshot.has_3d_view {
        snapshot.gpu.buffers_created.to_string()
    } else {
        "—".to_string()
    };
    (mean, worst, draws, triangles, buffers)
}

impl eframe::App for DemoSightApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // The native frame is available here on the main thread; capture physical window
        // geometry and monitor list before drawing the app.
        self.sync_window_geometry(ui.ctx(), frame);
        let started = Instant::now();
        self.draw_ui(ui);
        if let Some(mut capture) = self.capture.take() {
            capture.after_frame(self, ui.ctx(), started.elapsed());
            self.capture = Some(capture);
        }
    }

    fn on_exit(&mut self) {
        self.window_controller.flush(Instant::now());
        // The sheet keeps its changes when it closes, also when the whole window does.
        if self.review.settings.is_some() {
            self.close_options();
        } else {
            self.save_b1_settings();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_playback::FramePolicy;
    use demosight_render3d::{FrameTimeStats, GpuStats};

    #[test]
    fn perf_policy_skips_paused_or_minimized_frames() {
        let active = FramePolicy {
            minimized: false,
            focused: true,
            paused_when_minimized: true,
            unfocused_fps: 15,
        };
        assert!(DemoSightApp::should_record_perf_frame(active));
        let minimized = FramePolicy {
            minimized: true,
            focused: true,
            paused_when_minimized: true,
            unfocused_fps: 15,
        };
        assert!(!DemoSightApp::should_record_perf_frame(minimized));
        assert!(DemoSightApp::has_3d_perf_view(ViewMode::Split));
        assert!(DemoSightApp::has_3d_perf_view(ViewMode::View3d));
        assert!(!DemoSightApp::has_3d_perf_view(ViewMode::Map2d));
        assert!(!DemoSightApp::has_3d_perf_view(ViewMode::Inspector));
    }

    #[test]
    fn performance_panel_empty_state_is_dash() {
        let snapshot = PerfSnapshot::default();
        let values = performance_panel_values(&snapshot);
        assert_eq!(
            values,
            ("—".into(), "—".into(), "—".into(), "—".into(), "—".into())
        );
    }

    #[test]
    fn performance_panel_formats_read_only_snapshot() {
        let mut frame = FrameTimeStats::new(600);
        frame.record_ms(16.0);
        frame.record_ms(32.0);
        let snapshot = PerfSnapshot {
            frame,
            gpu: GpuStats {
                draw_calls: 4,
                triangles: 1200,
                buffers_created: 3,
            },
            has_3d_view: true,
        };
        let values = performance_panel_values(&snapshot);
        assert_eq!(values.0, "24.00 ms");
        assert_eq!(values.1, "32.00 ms");
        assert_eq!(values.2, "4");
        assert_eq!(values.3, "1200");
        assert_eq!(values.4, "3");
    }

    #[test]
    fn performance_panel_hides_gpu_values_without_3d_view() {
        let snapshot = PerfSnapshot {
            gpu: GpuStats {
                draw_calls: 4,
                triangles: 1200,
                buffers_created: 3,
            },
            has_3d_view: false,
            ..PerfSnapshot::default()
        };
        let values = performance_panel_values(&snapshot);
        assert_eq!(values.2, "—");
        assert_eq!(values.3, "—");
        assert_eq!(values.4, "—");
    }
}
