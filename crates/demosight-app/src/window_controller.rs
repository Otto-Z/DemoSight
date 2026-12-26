//! Main-thread window mode controller: captures physical placements, switches between normal
//! and side-screen modes, restores monitor selection and saves layouts with throttling.

use demosight_platform::window::{
    MonitorInfo, WindowLayouts, WindowMode, WindowPlacement, choose_secondary_monitor,
    fit_placement_to_monitor, save_window_layouts_to,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const MIN_WINDOW_WIDTH: u32 = 1000;
pub const MIN_WINDOW_HEIGHT: u32 = 640;
const SAVE_THROTTLE: Duration = Duration::from_millis(500);

/// Convert a live winit monitor into the pure platform `MonitorInfo`.
pub fn monitor_info_from_winit(
    monitor: &winit::monitor::MonitorHandle,
    is_primary: bool,
) -> MonitorInfo {
    let name = monitor.name();
    let position = monitor.position();
    let size = monitor.size();
    let key = MonitorInfo::stable_key(
        name.as_deref(),
        position.x,
        position.y,
        size.width,
        size.height,
    );
    MonitorInfo {
        key,
        name,
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
        scale_factor: monitor.scale_factor(),
        is_primary,
    }
}

pub fn current_monitors(window: &winit::window::Window) -> Vec<MonitorInfo> {
    let primary = window.primary_monitor().map(|m| {
        MonitorInfo::stable_key(
            m.name().as_deref(),
            m.position().x,
            m.position().y,
            m.size().width,
            m.size().height,
        )
    });
    let mut monitors: Vec<MonitorInfo> = window
        .available_monitors()
        .map(|monitor| {
            let info = monitor_info_from_winit(&monitor, false);
            let is_primary = primary.as_deref() == Some(info.key.as_str());
            MonitorInfo { is_primary, ..info }
        })
        .collect();
    if !monitors.iter().any(|m| m.is_primary)
        && let Some(first) = monitors.first_mut()
    {
        first.is_primary = true;
    }
    monitors
}

#[derive(Debug, Clone, PartialEq)]
pub enum WindowModeRequest {
    None,
    Toggle,
    EnterSideScreen,
    ExitSideScreen,
    RestoreSaved,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PendingWindowCommands {
    pub placement: Option<WindowPlacement>,
    pub decorations: Option<bool>,
    pub always_on_top: Option<bool>,
    pub monitor_index: Option<usize>,
}

impl PendingWindowCommands {
    pub fn empty() -> Self {
        Self {
            placement: None,
            decorations: None,
            always_on_top: None,
            monitor_index: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WindowController {
    layouts: WindowLayouts,
    layouts_path: PathBuf,
    last_save: Option<Instant>,
    last_observed: Option<WindowPlacement>,
    diagnostic: Option<String>,
    pending_save: bool,
    last_commands: PendingWindowCommands,
}

impl WindowController {
    pub fn new(layouts: WindowLayouts, layouts_path: PathBuf) -> Self {
        Self {
            layouts,
            layouts_path,
            last_save: None,
            last_observed: None,
            diagnostic: None,
            pending_save: false,
            last_commands: PendingWindowCommands::empty(),
        }
    }

    pub fn production(layouts: WindowLayouts) -> Self {
        Self::new(layouts, demosight_platform::window_layouts_path())
    }

    pub fn layouts(&self) -> &WindowLayouts {
        &self.layouts
    }

    pub fn active_mode(&self) -> WindowMode {
        self.layouts.active_mode
    }

    pub fn diagnostic(&self) -> Option<&str> {
        self.diagnostic.as_deref()
    }

    pub fn last_commands(&self) -> &PendingWindowCommands {
        &self.last_commands
    }

    /// Capture the current live placement and decide whether to save (throttled).
    pub fn observe_live_placement(
        &mut self,
        placement: WindowPlacement,
        now: Instant,
        force_save: bool,
    ) {
        if !placement.is_valid() {
            return;
        }
        if self.last_observed == Some(placement) && !force_save {
            return;
        }
        self.last_observed = Some(placement);
        match self.layouts.active_mode {
            WindowMode::Normal => self.layouts.remember_normal(placement),
            WindowMode::SideScreen => {
                self.layouts
                    .remember_side_screen(placement, self.layouts.side_screen_monitor.clone());
            }
        }
        self.pending_save = true;
        let due = self
            .last_save
            .map(|last| now.duration_since(last) >= SAVE_THROTTLE)
            .unwrap_or(true);
        if force_save || due {
            self.save(now);
        }
    }

    pub fn flush(&mut self, now: Instant) {
        if self.pending_save {
            self.save(now);
        }
    }

    fn save(&mut self, now: Instant) {
        match save_window_layouts_to(&self.layouts_path, &self.layouts) {
            Ok(()) => {
                self.last_save = Some(now);
                self.pending_save = false;
            }
            Err(error) => {
                self.diagnostic = Some(format!("保存窗口布局失败：{error}"));
            }
        }
    }

    /// Compute the commands for switching modes. The caller executes them on the UI thread.
    pub fn request_mode(
        &mut self,
        request: WindowModeRequest,
        live_placement: Option<WindowPlacement>,
        monitors: &[MonitorInfo],
        preferred_monitor: Option<&str>,
        always_on_top: bool,
    ) -> PendingWindowCommands {
        let mut commands = PendingWindowCommands::empty();
        match request {
            WindowModeRequest::None => {}
            WindowModeRequest::Toggle => {
                let target = match self.layouts.active_mode {
                    WindowMode::Normal => WindowMode::SideScreen,
                    WindowMode::SideScreen => WindowMode::Normal,
                };
                let nested = if target == WindowMode::SideScreen {
                    WindowModeRequest::EnterSideScreen
                } else {
                    WindowModeRequest::ExitSideScreen
                };
                return self.request_mode(
                    nested,
                    live_placement,
                    monitors,
                    preferred_monitor,
                    always_on_top,
                );
            }
            WindowModeRequest::EnterSideScreen => {
                if let Some(live) = live_placement.filter(|p| p.is_valid()) {
                    self.layouts.remember_normal(live);
                }
                let current_key = live_placement.and_then(|p| {
                    monitors
                        .iter()
                        .find(|m| m.contains_placement(p))
                        .map(|m| m.key.clone())
                });
                let Some(index) = choose_secondary_monitor(
                    monitors,
                    preferred_monitor.or(self.layouts.side_screen_monitor.as_deref()),
                    current_key.as_deref(),
                ) else {
                    self.diagnostic = Some("未检测到可用显示器，无法进入副屏模式".to_string());
                    return commands;
                };
                let monitor = &monitors[index];
                let base = self.layouts.side_screen.unwrap_or_else(|| {
                    WindowPlacement::new(monitor.x, monitor.y, monitor.width, monitor.height)
                });
                let fitted =
                    fit_placement_to_monitor(base, monitor, MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
                self.layouts.side_screen = Some(fitted);
                self.layouts.side_screen_monitor = Some(monitor.key.clone());
                self.layouts.active_mode = WindowMode::SideScreen;
                commands.placement = Some(fitted);
                commands.decorations = Some(false);
                commands.always_on_top = Some(always_on_top);
                commands.monitor_index = Some(index);
                self.pending_save = true;
                self.last_observed = Some(fitted);
            }
            WindowModeRequest::ExitSideScreen => {
                if let Some(live) = live_placement.filter(|p| p.is_valid()) {
                    self.layouts
                        .remember_side_screen(live, self.layouts.side_screen_monitor.clone());
                }
                let primary = monitors
                    .iter()
                    .find(|m| m.is_primary)
                    .or_else(|| monitors.first());
                let base = self
                    .layouts
                    .normal
                    .or_else(|| primary.map(|m| WindowPlacement::new(m.x, m.y, 1480, 900)))
                    .unwrap_or_default();
                let fitted = primary
                    .map(|m| fit_placement_to_monitor(base, m, MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT))
                    .unwrap_or(base);
                self.layouts.normal = Some(fitted);
                self.layouts.active_mode = WindowMode::Normal;
                commands.placement = Some(fitted);
                commands.decorations = Some(true);
                commands.always_on_top = Some(false);
                if let Some(index) = monitors
                    .iter()
                    .position(|m| m.is_primary)
                    .or(if monitors.is_empty() { None } else { Some(0) })
                {
                    commands.monitor_index = Some(index);
                }
                self.pending_save = true;
                self.last_observed = Some(fitted);
            }
            WindowModeRequest::RestoreSaved => {
                // Called once on the first frame; recompute a safe placement for hot-plug changes.
                let mode = self.layouts.active_mode;
                match mode {
                    WindowMode::Normal => {
                        if let Some(saved) = self.layouts.normal {
                            let monitor = monitors
                                .iter()
                                .find(|m| m.contains_placement(saved))
                                .or_else(|| monitors.iter().find(|m| m.is_primary))
                                .or_else(|| monitors.first());
                            if let Some(monitor) = monitor {
                                let fitted = fit_placement_to_monitor(
                                    saved,
                                    monitor,
                                    MIN_WINDOW_WIDTH,
                                    MIN_WINDOW_HEIGHT,
                                );
                                commands.placement = Some(fitted);
                                commands.decorations = Some(true);
                                commands.always_on_top = Some(false);
                                self.layouts.normal = Some(fitted);
                                if !monitor.contains_placement(saved) {
                                    self.diagnostic = Some(
                                        "保存的普通窗口位置已离屏，已适配到主显示器".to_string(),
                                    );
                                }
                            }
                        }
                    }
                    WindowMode::SideScreen => {
                        let preferred = self.layouts.side_screen_monitor.as_deref();
                        let Some(index) = choose_secondary_monitor(monitors, preferred, None)
                        else {
                            self.layouts.active_mode = WindowMode::Normal;
                            self.diagnostic = Some("副屏已断开，回退到普通模式".to_string());
                            return commands;
                        };
                        let monitor = &monitors[index];
                        let base = self.layouts.side_screen.unwrap_or_else(|| {
                            WindowPlacement::new(
                                monitor.x,
                                monitor.y,
                                monitor.width,
                                monitor.height,
                            )
                        });
                        let fitted = fit_placement_to_monitor(
                            base,
                            monitor,
                            MIN_WINDOW_WIDTH,
                            MIN_WINDOW_HEIGHT,
                        );
                        if preferred != Some(monitor.key.as_str()) {
                            self.diagnostic = Some(format!(
                                "保存的副屏 {} 不存在，已回退到 {}",
                                preferred.unwrap_or("（未指定）"),
                                monitor.key
                            ));
                        }
                        commands.placement = Some(fitted);
                        commands.decorations = Some(false);
                        commands.always_on_top = Some(always_on_top);
                        commands.monitor_index = Some(index);
                        self.layouts.side_screen = Some(fitted);
                        self.layouts.side_screen_monitor = Some(monitor.key.clone());
                    }
                }
            }
        }
        self.last_commands = commands.clone();
        commands
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_platform::window::load_window_layouts_text;

    fn monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                key: "primary@0,0:1920x1080".into(),
                name: Some("primary".into()),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                scale_factor: 1.0,
                is_primary: true,
            },
            MonitorInfo {
                key: "side@1920,0:2560x1440".into(),
                name: Some("side".into()),
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
                scale_factor: 1.0,
                is_primary: false,
            },
        ]
    }

    #[test]
    fn enter_and_exit_side_screen_keep_independent_placements() {
        let dir =
            std::env::temp_dir().join(format!("otto-b1-window-controller-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("window-layout.json");
        let mut c = WindowController::new(WindowLayouts::default(), path.clone());
        let normal = WindowPlacement::new(50, 60, 1200, 800);
        let commands = c.request_mode(
            WindowModeRequest::EnterSideScreen,
            Some(normal),
            &monitors(),
            Some("side@1920,0:2560x1440"),
            true,
        );
        assert_eq!(c.active_mode(), WindowMode::SideScreen);
        assert_eq!(commands.decorations, Some(false));
        assert_eq!(commands.always_on_top, Some(true));
        assert_eq!(c.layouts().normal, Some(normal));
        assert_eq!(
            c.layouts().side_screen,
            Some(WindowPlacement::new(1920, 0, 2560, 1440))
        );
        c.flush(Instant::now());
        let loaded = load_window_layouts_text(&std::fs::read_to_string(&path).unwrap(), None);
        assert_eq!(loaded.layouts.active_mode, WindowMode::SideScreen);
        assert_eq!(loaded.layouts.normal, Some(normal));

        let side_live = WindowPlacement::new(2000, 20, 2200, 1300);
        let commands = c.request_mode(
            WindowModeRequest::ExitSideScreen,
            Some(side_live),
            &monitors(),
            None,
            true,
        );
        assert_eq!(c.active_mode(), WindowMode::Normal);
        assert_eq!(commands.decorations, Some(true));
        assert_eq!(commands.always_on_top, Some(false));
        assert_eq!(commands.placement, Some(normal));
        assert_eq!(c.layouts().side_screen, Some(side_live));
        c.flush(Instant::now());
        let loaded = load_window_layouts_text(&std::fs::read_to_string(&path).unwrap(), None);
        assert_eq!(loaded.layouts.active_mode, WindowMode::Normal);
        assert_eq!(loaded.layouts.side_screen, Some(side_live));
        assert_eq!(loaded.layouts.normal, Some(normal));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_falls_back_when_saved_monitor_disappears() {
        let layouts = WindowLayouts {
            active_mode: WindowMode::SideScreen,
            side_screen_monitor: Some("gone@9999,0:1920x1080".into()),
            side_screen: Some(WindowPlacement::new(9999, 0, 1920, 1080)),
            ..WindowLayouts::default()
        };
        let mut c = WindowController::new(layouts, PathBuf::from("unused.json"));
        let commands = c.request_mode(
            WindowModeRequest::RestoreSaved,
            None,
            &monitors(),
            None,
            true,
        );
        assert_eq!(
            commands.placement,
            Some(WindowPlacement::new(2560, 0, 1920, 1080))
        );
        assert!(c.diagnostic().is_some());
    }

    #[test]
    fn throttled_observation_saves_only_when_due_or_forced() {
        let dir =
            std::env::temp_dir().join(format!("otto-b1-window-throttle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("window-layout.json");
        let mut c = WindowController::new(WindowLayouts::default(), path);
        let start = Instant::now();
        c.observe_live_placement(WindowPlacement::new(1, 2, 1000, 700), start, false);
        assert!(c.layouts().normal.is_some());
        c.observe_live_placement(
            WindowPlacement::new(3, 4, 1001, 701),
            start + Duration::from_millis(100),
            false,
        );
        assert_eq!(
            c.layouts().normal,
            Some(WindowPlacement::new(3, 4, 1001, 701))
        );
        assert!(c.pending_save);
        c.observe_live_placement(
            WindowPlacement::new(5, 6, 1002, 702),
            start + Duration::from_millis(600),
            false,
        );
        assert!(!c.pending_save);
        c.flush(start + Duration::from_millis(700));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_saved_normal_keeps_window_on_connected_secondary_monitor() {
        let saved = WindowPlacement::new(2600, 100, 1280, 720);
        let layouts = WindowLayouts {
            active_mode: WindowMode::Normal,
            normal: Some(saved),
            ..WindowLayouts::default()
        };
        let mut c = WindowController::new(layouts, PathBuf::from("unused.json"));
        let cmds = c.request_mode(
            WindowModeRequest::RestoreSaved,
            None,
            &monitors(),
            None,
            true,
        );
        assert_eq!(cmds.placement, Some(saved));
        assert!(c.diagnostic().is_none());
    }
}
