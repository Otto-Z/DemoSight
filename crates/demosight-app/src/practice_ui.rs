//! B1 UI helpers. This module draws widgets and queues user intents; it never parses demos,
//! hashes files or performs data algorithms.

use crate::app::DemoSightApp;
use crate::foreground_policy::PracticePerformanceDecision;
use crate::practice_config::{practice_server_config, practice_server_config_note};
use crate::practice_settings::{B1Settings, Cs2FpsLimit, LibrarySort, PositionBasis};
use demosight_platform::hotkeys::{GlobalHotkeyAction, HotkeyBinding, HotkeyModifiers};
use demosight_platform::window::WindowMode;
use eframe::egui;

#[derive(Debug, Clone, PartialEq)]
pub enum B1UiIntent {
    ToggleSideScreen,
    ToggleAlwaysOnTop,
    SetHotkeysEnabled(bool),
    BeginHotkeyCapture(GlobalHotkeyAction),
    CancelHotkeyCapture,
    ResetHotkeys,
    CopyPracticeConfig,
    CopyPosition,
    SetA,
    SetB,
    ToggleAbLoop,
    DisableAbLoop,
    SetPauseBeforeLoop(bool),
    ToggleDemoLibrary,
    RefreshDemoLibrary,
    OpenDemo(std::path::PathBuf),
    JumpBookmark(i32),
    AddBookmark {
        text: String,
        tags: String,
    },
    DeleteBookmark(String),
    EditBookmark {
        id: String,
        text: String,
        tags: String,
    },
}

/// Mutable text buffers kept by the app while the notes panel is open.
#[derive(Debug, Clone, Default)]
pub struct BookmarkEditorState {
    pub new_text: String,
    pub new_tags: String,
    pub editing_id: Option<String>,
    pub edit_text: String,
    pub edit_tags: String,
}

pub fn draw_b1_settings(
    ui: &mut egui::Ui,
    settings: &mut B1Settings,
    intents: &mut Vec<B1UiIntent>,
) {
    ui.separator();
    ui.heading("B1 练习工作流");
    ui.checkbox(&mut settings.global_hotkeys_enabled, "启用全局热键");
    if ui.button("恢复默认全局热键").clicked() {
        intents.push(B1UiIntent::ResetHotkeys);
    }
    ui.label("全局热键（按下新键捕获；Esc 取消；冲突会提示且保留旧绑定）");
    for action in GlobalHotkeyAction::ALL {
        ui.horizontal(|ui| {
            ui.label(format!("{}：", action.label()));
            let binding = settings.global_hotkeys.binding_or_default(action).display();
            ui.label(binding);
            if ui.button("改键").clicked() {
                intents.push(B1UiIntent::BeginHotkeyCapture(action));
            }
        });
    }
    ui.separator();
    ui.heading("副屏模式");
    ui.checkbox(&mut settings.side_screen_always_on_top, "副屏模式置顶");
    if ui.button("切换普通 / 副屏模式").clicked() {
        intents.push(B1UiIntent::ToggleSideScreen);
    }
    ui.label("副屏优先使用设置中的显示器；若不存在则选择非主显示器并记录诊断。");
    ui.separator();
    ui.heading("CS2 前台性能策略");
    ui.horizontal(|ui| {
        ui.label("CS2 前台限帧：");
        ui.selectable_value(
            &mut settings.cs2_foreground_fps_limit,
            Cs2FpsLimit::Sixty,
            "60 FPS",
        );
        ui.selectable_value(
            &mut settings.cs2_foreground_fps_limit,
            Cs2FpsLimit::Thirty,
            "30 FPS",
        );
    });
    ui.checkbox(
        &mut settings.reduce_effects_when_cs2,
        "CS2 在前台时降低特效（切回回放器立即恢复）",
    );
    ui.separator();
    ui.heading("一键站位命令");
    ui.label("Z 基准（脚底/眼睛的最终结论需本地服务器 getpos 实测）：");
    ui.horizontal(|ui| {
        ui.selectable_value(&mut settings.position_z_basis, PositionBasis::Foot, "脚底");
        ui.selectable_value(&mut settings.position_z_basis, PositionBasis::Eye, "眼睛");
    });
    if ui.button("复制当前玩家站位命令").clicked() {
        intents.push(B1UiIntent::CopyPosition);
    }
    ui.separator();
    ui.heading("练习服务器配置（只复制文本）");
    ui.label(practice_server_config_note());
    egui::ScrollArea::vertical()
        .max_height(150.0)
        .show(ui, |ui| {
            ui.monospace(practice_server_config());
        });
    if ui.button("复制配置文本").clicked() {
        intents.push(B1UiIntent::CopyPracticeConfig);
    }
}

pub fn draw_b1_toolbar(ui: &mut egui::Ui, app: &mut DemoSightApp) {
    if ui
        .button(match app.window_controller.active_mode() {
            WindowMode::Normal => "副屏模式",
            WindowMode::SideScreen => "退出副屏",
        })
        .clicked()
    {
        app.toggle_side_screen_mode();
    }
    if ui.button("Demo 库").clicked() {
        app.show_demo_library = !app.show_demo_library;
        if app.show_demo_library {
            app.start_library_scan();
        }
    }
    let ab = app.ab_loop.state().clone();
    let ab_label = if ab.enabled {
        "A-B 循环：开"
    } else {
        "A-B 循环：关"
    };
    ui.menu_button(ab_label, |ui| {
        ui.label(format!(
            "A: {}   B: {}",
            ab.a_tick
                .map(|t| t.to_string())
                .unwrap_or_else(|| "未设".into()),
            ab.b_tick
                .map(|t| t.to_string())
                .unwrap_or_else(|| "未设".into())
        ));
        if ui.button("设 A（当前 tick）").clicked() {
            app.set_ab_a();
            ui.close();
        }
        if ui.button("设 B（当前 tick）").clicked() {
            app.set_ab_b();
            ui.close();
        }
        if ui.button("开关循环").clicked() {
            app.toggle_ab_loop();
            ui.close();
        }
        if ui.button("关闭循环").clicked() {
            app.disable_ab_loop();
            ui.close();
        }
        let mut pause = app.ab_loop.state().pause_before_loop;
        if ui.checkbox(&mut pause, "每次循环前停 1 秒").changed() {
            app.set_ab_pause(pause);
        }
    });
}

pub fn draw_demo_library(app: &mut DemoSightApp, ctx: &egui::Context) {
    let mut open = app.show_demo_library;
    egui::Window::new("Demo 库")
        .open(&mut open)
        .resizable(true)
        .default_width(980.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("搜索：");
                ui.text_edit_singleline(&mut app.library_query);
                if ui.button("刷新").clicked() {
                    app.start_library_scan();
                }
                egui::ComboBox::from_id_salt("library-sort")
                    .selected_text(app.b1_settings.library_sort.label())
                    .show_ui(ui, |ui| {
                        for sort in LibrarySort::ALL {
                            if ui
                                .selectable_value(
                                    &mut app.b1_settings.library_sort,
                                    sort,
                                    sort.label(),
                                )
                                .changed()
                            {
                                let _ =
                                    crate::practice_settings::save_b1_settings(&app.b1_settings);
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                let mut folder = app.library_custom_folder_input.clone();
                ui.label("自定义文件夹：");
                ui.text_edit_singleline(&mut folder);
                app.library_custom_folder_input = folder;
                if ui.button("添加").clicked() {
                    let trimmed = app.library_custom_folder_input.trim().to_string();
                    if !trimmed.is_empty() {
                        app.b1_settings.custom_demo_folders.push(trimmed);
                        app.b1_settings.clamp_values();
                        app.library_custom_folder_input.clear();
                        let _ = crate::practice_settings::save_b1_settings(&app.b1_settings);
                        app.start_library_scan();
                    }
                }
            });
            if app.library_scanning {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("后台只读扫描文件头…");
                });
            }
            for diag in app.library_diagnostics.iter().take(8) {
                ui.colored_label(egui::Color32::from_rgb(255, 190, 80), diag);
            }
            let rows = crate::demo_library::filter_and_sort(
                &app.library_entries,
                &app.library_query,
                app.b1_settings.library_sort,
            );
            ui.separator();
            egui::ScrollArea::both().max_height(480.0).show(ui, |ui| {
                egui::Grid::new("demo-library-grid")
                    .striped(true)
                    .num_columns(7)
                    .show(ui, |ui| {
                        for heading in ["文件名", "地图", "日期", "时长", "比分", "大小", "操作"]
                        {
                            ui.strong(heading);
                        }
                        ui.end_row();
                        for entry in rows {
                            ui.label(&entry.file_name);
                            ui.label(entry.map_name.as_deref().unwrap_or("—"));
                            ui.label(entry.recorded_at.as_deref().unwrap_or("—"));
                            ui.label(
                                entry
                                    .duration_secs
                                    .map(|d| format!("{:.1}s", d))
                                    .unwrap_or_else(|| "—".into()),
                            );
                            ui.label(
                                entry
                                    .score
                                    .map(|s| format!("CT {} : {} T", s.ct, s.t))
                                    .unwrap_or_else(|| "—".into()),
                            );
                            ui.label(format!("{:.1} MiB", entry.size_bytes as f64 / 1048576.0));
                            if ui.button("打开").clicked() {
                                app.open_demo(entry.path.clone());
                            }
                            if let Some(diag) = &entry.diagnostic {
                                ui.small(diag);
                            }
                            ui.end_row();
                        }
                    });
            });
            if app.library_entries.is_empty() && !app.library_scanning {
                ui.label("未找到 .dem 文件。可添加自定义文件夹或点击刷新。");
            }
        });
    app.show_demo_library = open;
}

pub fn draw_notes_panel(app: &mut DemoSightApp, ctx: &egui::Context) {
    let mut open = app.show_notes_panel;
    egui::Window::new("书签与笔记")
        .open(&mut open)
        .resizable(true)
        .default_width(420.0)
        .show(ctx, |ui| {
            let Some(demo) = &app.demo else {
                ui.label("请先打开一个 demo；笔记按文件内容 BLAKE3 哈希隔离。");
                return;
            };
            if app.notes_hash.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("后台计算 demo 内容哈希…");
                });
            }
            if let Some(diag) = &app.notes_diag {
                ui.colored_label(egui::Color32::from_rgb(255, 190, 80), diag);
            }
            ui.label(format!(
                "{} · {}",
                demo.map_name,
                app.notes_hash.as_deref().unwrap_or("哈希计算中")
            ));
            ui.separator();
            ui.heading("添加书签（当前 tick）");
            ui.label("文字：");
            ui.text_edit_multiline(&mut app.bookmark_editor.new_text);
            ui.label("标签（逗号/空格分隔）：");
            ui.text_edit_singleline(&mut app.bookmark_editor.new_tags);
            if ui.button("添加").clicked() {
                let text = app.bookmark_editor.new_text.clone();
                let tags = app.bookmark_editor.new_tags.clone();
                app.add_bookmark(text, tags);
            }
            ui.separator();
            ui.heading("时间轴书签");
            if app.notes.bookmarks.is_empty() {
                ui.label("还没有书签。");
            }
            let bookmarks: Vec<_> = app
                .notes
                .bookmarks_sorted_by_tick()
                .into_iter()
                .cloned()
                .collect();
            for bookmark in bookmarks {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .button(format!(
                                "Tick {} · {:.1}s",
                                bookmark.tick, bookmark.time_seconds
                            ))
                            .clicked()
                        {
                            app.jump_to_bookmark(bookmark.tick);
                        }
                        if ui.button("删除").clicked() {
                            app.delete_bookmark(&bookmark.id);
                        }
                    });
                    if app.bookmark_editor.editing_id.as_deref() == Some(bookmark.id.as_str()) {
                        ui.text_edit_multiline(&mut app.bookmark_editor.edit_text);
                        ui.text_edit_singleline(&mut app.bookmark_editor.edit_tags);
                        ui.horizontal(|ui| {
                            if ui.button("保存修改").clicked() {
                                let text = app.bookmark_editor.edit_text.clone();
                                let tags = app.bookmark_editor.edit_tags.clone();
                                let id = bookmark.id.clone();
                                app.edit_bookmark(&id, text, tags);
                            }
                            if ui.button("取消").clicked() {
                                app.bookmark_editor.editing_id = None;
                            }
                        });
                    } else {
                        if !bookmark.text.is_empty() {
                            ui.label(&bookmark.text);
                        }
                        if !bookmark.tags.is_empty() {
                            ui.label(format!("标签：{}", bookmark.tags.join("、")));
                        }
                        if ui.button("编辑").clicked() {
                            app.bookmark_editor.editing_id = Some(bookmark.id.clone());
                            app.bookmark_editor.edit_text = bookmark.text.clone();
                            app.bookmark_editor.edit_tags = bookmark.tags.join(", ");
                        }
                    }
                });
            }
        });
    app.show_notes_panel = open;
}

pub fn draw_performance_indicator(ui: &mut egui::Ui, decision: &PracticePerformanceDecision) {
    if decision.low_effects {
        ui.colored_label(
            egui::Color32::from_rgb(255, 190, 80),
            "CS2 前台：低特效 + 限帧",
        );
    } else if let Some(interval) = decision.repaint_interval {
        let fps = if interval.as_secs_f64() > 0.0 {
            1.0 / interval.as_secs_f64()
        } else {
            0.0
        };
        ui.small(format!("重绘目标 {:.0} FPS", fps));
    }
}

/// Convert an egui key into the platform hotkey key name used by the pure model.
pub fn egui_key_name(key: egui::Key) -> String {
    match key {
        egui::Key::Space => "Space".into(),
        egui::Key::ArrowLeft => "ArrowLeft".into(),
        egui::Key::ArrowRight => "ArrowRight".into(),
        egui::Key::ArrowUp => "ArrowUp".into(),
        egui::Key::ArrowDown => "ArrowDown".into(),
        egui::Key::Enter => "Enter".into(),
        egui::Key::Escape => "Escape".into(),
        egui::Key::Tab => "Tab".into(),
        egui::Key::Backspace => "Backspace".into(),
        egui::Key::Delete => "Delete".into(),
        egui::Key::Insert => "Insert".into(),
        egui::Key::Home => "Home".into(),
        egui::Key::End => "End".into(),
        egui::Key::PageUp => "PageUp".into(),
        egui::Key::PageDown => "PageDown".into(),
        egui::Key::F1 => "F1".into(),
        egui::Key::F2 => "F2".into(),
        egui::Key::F3 => "F3".into(),
        egui::Key::F4 => "F4".into(),
        egui::Key::F5 => "F5".into(),
        egui::Key::F6 => "F6".into(),
        egui::Key::F7 => "F7".into(),
        egui::Key::F8 => "F8".into(),
        egui::Key::F9 => "F9".into(),
        egui::Key::F10 => "F10".into(),
        egui::Key::F11 => "F11".into(),
        egui::Key::F12 => "F12".into(),
        egui::Key::Num0 => "0".into(),
        egui::Key::Num1 => "1".into(),
        egui::Key::Num2 => "2".into(),
        egui::Key::Num3 => "3".into(),
        egui::Key::Num4 => "4".into(),
        egui::Key::Num5 => "5".into(),
        egui::Key::Num6 => "6".into(),
        egui::Key::Num7 => "7".into(),
        egui::Key::Num8 => "8".into(),
        egui::Key::Num9 => "9".into(),
        other => format!("{other:?}"),
    }
}

pub fn capture_global_hotkey_event(ctx: &egui::Context) -> Option<Option<HotkeyBinding>> {
    let mut captured: Option<(egui::Key, egui::Modifiers)> = None;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            if captured.is_some() {
                return true;
            }
            let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } = event
            else {
                return true;
            };
            captured = Some((*key, *modifiers));
            false
        });
    });
    captured.map(|(key, modifiers)| {
        if key == egui::Key::Escape {
            None
        } else {
            let key_name = egui_key_name(key);
            Some(HotkeyBinding::new(
                HotkeyModifiers::new(
                    modifiers.ctrl || modifiers.command,
                    modifiers.alt,
                    modifiers.shift,
                ),
                key_name,
            ))
        }
    })
}
