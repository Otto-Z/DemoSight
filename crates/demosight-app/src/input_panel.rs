//! Pure drawing helpers for the B2 input and speed panel.
//!
//! This module receives a ready `InputPanelModel` and only formats/draws it.
//! It never reads TickStore, parses weapon data, or computes gameplay rules.

use crate::input_panel_data::InputPanelModel;
use demosight_domain::horizontal_speed;
use demosight_playback::{
    ButtonKind, IN_ATTACK, IN_ATTACK2, MOUSE_TRAIL_COUNTS_LABEL, MOUSE_TRAIL_RAW_UNAVAILABLE_HINT,
    MouseTrailSource, SpeedBand, SpeedSnapshot, WeaponSpeedTable,
};
use eframe::egui;
use egui::{Color32, Pos2, Rect, Stroke, Vec2};

/// Pure text formatter for the horizontal speed number (1 decimal, u/s).
pub fn format_speed(value: f32) -> String {
    if value.is_finite() {
        format!("{value:.1} u/s")
    } else {
        "未知".to_string()
    }
}

/// Pure text formatter for an optional accurate-speed limit.
pub fn format_limit(value: Option<f32>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{v:.1} u/s"),
        _ => "未知".to_string(),
    }
}

/// Color for the current speed band. Unknown stays gray and never pretends safe/red.
pub fn speed_band_color(band: SpeedBand) -> Color32 {
    match band {
        SpeedBand::Safe => Color32::from_rgb(80, 220, 180),
        SpeedBand::OverLimit => Color32::from_rgb(245, 80, 80),
        SpeedBand::Unknown => Color32::from_rgb(150, 155, 165),
    }
}

/// Draw the movable/resizable input panel and update its local UI controls.
#[allow(clippy::too_many_arguments)]
pub fn draw_input_panel(
    ctx: &egui::Context,
    model: Option<InputPanelModel>,
    show: &mut bool,
    opacity: &mut f32,
    scale: &mut f32,
    weapon_table: &WeaponSpeedTable,
    weapon_table_loaded: bool,
    weapon_table_diag: Option<&str>,
) -> Option<i32> {
    let mut open = *show;
    let mut requested_tick = None;
    egui::Window::new("按键与速度面板")
        .id(egui::Id::unique("b2_input_panel"))
        .open(&mut open)
        .movable(true)
        .resizable(true)
        .default_size([420.0, 560.0])
        .default_pos([20.0, 100.0])
        .show(ctx, |ui| {
            let clamped_opacity = if opacity.is_finite() {
                opacity.clamp(0.25, 1.0)
            } else {
                0.92
            };
            *opacity = clamped_opacity;
            let clamped_scale = if scale.is_finite() {
                scale.clamp(0.75, 1.5)
            } else {
                1.0
            };
            *scale = clamped_scale;
            ui.scope(|ui| {
                ui.multiply_opacity(clamped_opacity);
                let s = clamped_scale * (ui.available_width() / 360.0).clamp(0.8, 1.4);
                ui.spacing_mut().item_spacing.y = 4.0 * s;
                if let Some(model) = &model {
                    draw_header(ui, model, s);
                    ui.separator();
                    draw_buttons(ui, model, s);
                    ui.separator();
                    draw_mouse_panel(ui, model, s);
                    ui.separator();
                    draw_speed_panel(
                        ui,
                        model,
                        s,
                        weapon_table,
                        weapon_table_loaded,
                        weapon_table_diag,
                    );
                    ui.separator();
                    draw_shot_timeline(ui, model, s, &mut requested_tick);
                    ui.separator();
                    draw_ad_strip(ui, model, s);
                } else {
                    ui.label("加载回放并选择玩家后显示");
                    ui.label(format!(
                        "武器数据：{}",
                        if weapon_table_loaded {
                            format!("已加载 {} 项", weapon_table.len())
                        } else {
                            "未加载/未知".to_string()
                        }
                    ));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("透明度");
                    ui.add(egui::Slider::new(opacity, 0.25..=1.0).show_value(false));
                    ui.label("内容缩放");
                    ui.add(egui::Slider::new(scale, 0.75..=1.5).show_value(false));
                    if ui.button("隐藏").clicked() {
                        *show = false;
                    }
                });
            });
        });
    if !open {
        *show = false;
    }
    requested_tick
}

fn draw_header(ui: &mut egui::Ui, model: &InputPanelModel, s: f32) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{}  ·  Tick {}  ·  {}",
                if model.player_name.is_empty() {
                    "玩家"
                } else {
                    model.player_name.as_str()
                },
                model.tick,
                model.velocity_storage
            ))
            .strong()
            .size(14.0 * s),
        );
        if model.alive {
            ui.colored_label(Color32::from_rgb(90, 220, 150), "存活");
        } else {
            ui.colored_label(Color32::from_rgb(170, 170, 170), "阵亡");
        }
    });
    ui.label(egui::RichText::new(format!("raw_mask=0x{:016x}", model.raw_buttons)).monospace());
    if model.buttons_all_zero {
        ui.colored_label(
            Color32::from_rgb(255, 190, 80),
            "该玩家 TickStore.buttons 全 0（可能未录制/无变化），不推断真实按键",
        );
    }
}

fn draw_buttons(ui: &mut egui::Ui, model: &InputPanelModel, s: f32) {
    ui.label("按键（TickStore.buttons 原始位）");
    egui::Grid::new("b2_button_grid")
        .num_columns(4)
        .spacing([6.0 * s, 5.0 * s])
        .show(ui, |ui| {
            for (idx, kind) in ButtonKind::ALL.iter().enumerate() {
                let pressed = model.buttons.pressed(*kind);
                let fill = if pressed {
                    Color32::from_rgb(45, 140, 220)
                } else {
                    Color32::from_rgb(35, 40, 48)
                };
                let text_color = if pressed {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(150, 158, 170)
                };
                let size = Vec2::new(72.0 * s, 26.0 * s);
                let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, fill);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    kind.label(),
                    egui::FontId::proportional(13.0 * s),
                    text_color,
                );
                resp.on_hover_text(format!(
                    "{} raw_mask=0x{:016x} bit={:#x}",
                    kind.label(),
                    model.raw_buttons,
                    kind.bit()
                ));
                if (idx + 1) % 4 == 0 {
                    ui.end_row();
                }
            }
        });
    ui.horizontal(|ui| {
        ui.label("鼠标：");
        let left = model.buttons.pressed(ButtonKind::Fire);
        let right = model.buttons.pressed(ButtonKind::Attack2);
        ui.colored_label(
            if left {
                Color32::from_rgb(245, 80, 80)
            } else {
                Color32::from_rgb(140, 145, 155)
            },
            if left { "左键 ●" } else { "左键 ○" },
        );
        ui.colored_label(
            if right {
                Color32::from_rgb(245, 180, 80)
            } else {
                Color32::from_rgb(140, 145, 155)
            },
            if right { "右键 ●" } else { "右键 ○" },
        );
        ui.label(format!(
            "mask: attack={} attack2={}",
            model.raw_buttons & IN_ATTACK != 0,
            model.raw_buttons & IN_ATTACK2 != 0
        ));
    });
}

fn draw_mouse_panel(ui: &mut egui::Ui, model: &InputPanelModel, s: f32) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("鼠标拖尾（最近 1 秒）").strong());
        ui.label(format!("来源：{}", model.mouse.source_label));
    });
    if model.mouse.source == MouseTrailSource::ViewAnglesDerived && !model.mouse.raw_available {
        ui.label(
            egui::RichText::new(MOUSE_TRAIL_RAW_UNAVAILABLE_HINT)
                .small()
                .color(Color32::from_rgb(255, 190, 80)),
        );
    } else if model.mouse.source == MouseTrailSource::UserCmdRaw
        && model.mouse.source_label == MOUSE_TRAIL_COUNTS_LABEL
    {
        ui.label(
            egui::RichText::new("counts/s（无灵敏度/CPI，不换算度/秒）")
                .small()
                .color(Color32::from_rgb(255, 190, 80)),
        );
    }
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(260.0), 86.0 * s),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::from_rgb(18, 22, 30));
    let mid_y = rect.center().y;
    p.line_segment(
        [
            Pos2::new(rect.left(), mid_y),
            Pos2::new(rect.right(), mid_y),
        ],
        Stroke::new(1.0, Color32::from_rgb(55, 62, 75)),
    );
    if model.mouse.points.is_empty() {
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "窗口内无可用鼠标样本",
            egui::FontId::proportional(11.0 * s),
            Color32::from_rgb(140, 145, 155),
        );
        return;
    }
    let max_abs = model
        .mouse
        .points
        .iter()
        .flat_map(|point| {
            [
                point.pitch_rate_deg_s,
                point.yaw_rate_deg_s,
                point.raw_dx_per_sec,
                point.raw_dy_per_sec,
            ]
        })
        .flatten()
        .filter(|v| v.is_finite())
        .fold(1.0f32, |acc, v| acc.max(v.abs()));
    let x_span = (model.mouse.window_end_tick - model.mouse.window_start_tick).max(1.0);
    for (i, point) in model.mouse.points.iter().enumerate() {
        let x = rect.left()
            + (((point.tick - model.mouse.window_start_tick) / x_span).clamp(0.0, 1.0) as f32)
                * rect.width();
        let yaw = point.yaw_rate_deg_s.or(point.raw_dy_per_sec).unwrap_or(0.0);
        let pitch = point
            .pitch_rate_deg_s
            .or(point.raw_dx_per_sec)
            .unwrap_or(0.0);
        let y_yaw = mid_y - (yaw / max_abs).clamp(-1.0, 1.0) * (rect.height() * 0.38);
        let y_pitch = mid_y - (pitch / max_abs).clamp(-1.0, 1.0) * (rect.height() * 0.38);
        if i > 0 {
            let prev = &model.mouse.points[i - 1];
            let px = rect.left()
                + (((prev.tick - model.mouse.window_start_tick) / x_span).clamp(0.0, 1.0) as f32)
                    * rect.width();
            let py_yaw = mid_y
                - ((prev.yaw_rate_deg_s.or(prev.raw_dy_per_sec).unwrap_or(0.0) / max_abs)
                    .clamp(-1.0, 1.0))
                    * (rect.height() * 0.38);
            let py_pitch = mid_y
                - ((prev.pitch_rate_deg_s.or(prev.raw_dx_per_sec).unwrap_or(0.0) / max_abs)
                    .clamp(-1.0, 1.0))
                    * (rect.height() * 0.38);
            p.line_segment(
                [Pos2::new(px, py_yaw), Pos2::new(x, y_yaw)],
                Stroke::new(1.5, Color32::from_rgb(90, 220, 255)),
            );
            p.line_segment(
                [Pos2::new(px, py_pitch), Pos2::new(x, y_pitch)],
                Stroke::new(1.5, Color32::from_rgb(255, 170, 70)),
            );
        }
        p.circle_filled(Pos2::new(x, y_yaw), 2.0, Color32::from_rgb(90, 220, 255));
        p.circle_filled(Pos2::new(x, y_pitch), 2.0, Color32::from_rgb(255, 170, 70));
    }
    p.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 5.0),
        egui::Align2::LEFT_TOP,
        "青: yaw  橙: pitch（度/秒，或 counts/s）",
        egui::FontId::proportional(10.0 * s),
        Color32::from_rgb(170, 175, 185),
    );
}

fn draw_speed_panel(
    ui: &mut egui::Ui,
    model: &InputPanelModel,
    s: f32,
    weapon_table: &WeaponSpeedTable,
    weapon_table_loaded: bool,
    weapon_table_diag: Option<&str>,
) {
    let snapshot = &model.speed;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "水平速度：{}",
                format_speed(snapshot.horizontal_speed)
            ))
            .strong()
            .size(16.0 * s),
        );
        ui.colored_label(
            speed_band_color(snapshot.band),
            match snapshot.band {
                SpeedBand::Safe => "未超精准上限",
                SpeedBand::OverLimit => "超过精准上限",
                SpeedBand::Unknown => "上限未知",
            },
        );
    });
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(260.0), 24.0 * s),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::from_rgb(18, 22, 30));
    let bar_width = rect.width().max(1.0);
    let reference_max = snapshot
        .max_speed
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(320.0);
    let speed_frac = (snapshot.horizontal_speed / reference_max).clamp(0.0, 1.0);
    let bar_rect = Rect::from_min_size(rect.min, Vec2::new(bar_width * speed_frac, rect.height()));
    p.rect_filled(bar_rect, 4.0, speed_band_color(snapshot.band));
    if let Some(limit) = snapshot
        .accurate_limit
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        let x = rect.left() + (limit / reference_max).clamp(0.0, 1.0) * rect.width();
        p.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(2.0, Color32::from_rgb(255, 220, 90)),
        );
        p.text(
            Pos2::new(x + 3.0, rect.top() + 2.0),
            egui::Align2::LEFT_TOP,
            format!("上限 {:.1}", limit),
            egui::FontId::proportional(10.0 * s),
            Color32::from_rgb(255, 220, 90),
        );
    }
    ui.label(format!(
        "武器：{}  ·  m_flMaxSpeed：{}  ·  精准上限：{}",
        snapshot.weapon.as_deref().unwrap_or("未知"),
        format_limit(snapshot.max_speed),
        format_limit(snapshot.accurate_limit)
    ));
    ui.label(
        egui::RichText::new(
            "精准上限 = 0.34 × m_flMaxSpeed（社区/Leetify 口径，非 Valve 官方字段）",
        )
        .small()
        .color(Color32::from_rgb(255, 190, 80)),
    );
    if weapon_table_loaded {
        ui.label(
            egui::RichText::new(format!(
                "来源：{}  ·  已加载 {} 项",
                weapon_table.source(),
                weapon_table.len()
            ))
            .small(),
        );
    } else {
        ui.label(
            egui::RichText::new(format!(
                "武器数据未加载/未知{}",
                weapon_table_diag
                    .map(|d| format!("：{d}"))
                    .unwrap_or_default()
            ))
            .small()
            .color(Color32::from_rgb(255, 120, 100)),
        );
    }
}

fn draw_shot_timeline(
    ui: &mut egui::Ui,
    model: &InputPanelModel,
    s: f32,
    requested_tick: &mut Option<i32>,
) {
    ui.label(egui::RichText::new("开火速度时间轴").strong());
    if model.shots.is_empty() {
        ui.label("本玩家暂无开火事件");
        return;
    }
    let first_tick = model.ad_strip.window_start_tick.min(model.tick);
    let last_tick = model
        .ad_strip
        .window_end_tick
        .max(model.tick)
        .max(first_tick + 1);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(260.0), 54.0 * s),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::from_rgb(18, 22, 30));
    let span = (last_tick - first_tick).max(1) as f32;
    let x_of = |tick: i32| {
        rect.left() + ((tick - first_tick) as f32 / span).clamp(0.0, 1.0) * rect.width()
    };
    p.line_segment(
        [
            Pos2::new(rect.left(), rect.bottom() - 8.0),
            Pos2::new(rect.right(), rect.bottom() - 8.0),
        ],
        Stroke::new(1.0, Color32::from_rgb(70, 78, 90)),
    );
    let mut hover: Option<String> = None;
    for shot in &model.shots {
        if shot.tick < first_tick || shot.tick > last_tick {
            continue;
        }
        let x = x_of(shot.tick);
        let color = match shot.over_limit {
            Some(true) => Color32::from_rgb(245, 80, 80),
            Some(false) => Color32::from_rgb(80, 220, 180),
            None => Color32::from_rgb(150, 155, 165),
        };
        p.line_segment(
            [
                Pos2::new(x, rect.top() + 4.0),
                Pos2::new(x, rect.bottom() - 8.0),
            ],
            Stroke::new(2.0, color),
        );
        let hit =
            Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(8.0, rect.height()));
        if ui.rect_contains_pointer(hit) {
            hover = Some(format!(
                "Tick {} · {:.1} u/s · 上限 {} · {} · scoped={}",
                shot.tick,
                shot.speed,
                format_limit(shot.limit),
                shot.weapon.as_deref().unwrap_or("未知"),
                shot.scoped
            ));
            if ui.input(|i| i.pointer.primary_clicked()) {
                *requested_tick = Some(shot.tick);
            }
        }
    }
    if let Some(text) = hover {
        ui.label(egui::RichText::new(text).small());
    } else {
        ui.label(
            egui::RichText::new("悬停/点击标记查看并跳转；红色=超限，青色=未超，灰色=未知").small(),
        );
    }
}

fn draw_ad_strip(ui: &mut egui::Ui, model: &InputPanelModel, s: f32) {
    ui.label(egui::RichText::new("最近 2 秒 A/D 急停条带").strong());
    if model.ad_strip.buttons_all_zero {
        ui.colored_label(
            Color32::from_rgb(255, 190, 80),
            "原始 buttons 全 0，条带为空（可能未录制/无变化）",
        );
    }
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(260.0), 78.0 * s),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::from_rgb(18, 22, 30));
    let start = model.ad_strip.window_start_tick;
    let end = model.ad_strip.window_end_tick.max(start + 1);
    let span = (end - start).max(1) as f32;
    let x_of =
        |tick: i32| rect.left() + ((tick - start) as f32 / span).clamp(0.0, 1.0) * rect.width();
    let a_y = rect.top() + rect.height() * 0.38;
    let d_y = rect.top() + rect.height() * 0.62;
    p.text(
        Pos2::new(rect.left() + 4.0, a_y),
        egui::Align2::LEFT_CENTER,
        "A",
        egui::FontId::proportional(11.0 * s),
        Color32::from_rgb(170, 175, 185),
    );
    p.text(
        Pos2::new(rect.left() + 4.0, d_y),
        egui::Align2::LEFT_CENTER,
        "D",
        egui::FontId::proportional(11.0 * s),
        Color32::from_rgb(170, 175, 185),
    );
    for seg in &model.ad_strip.a_segments {
        let x0 = x_of(seg.start_tick);
        let x1 = x_of(seg.end_tick).max(x0 + 1.0);
        p.rect_filled(
            Rect::from_min_max(Pos2::new(x0, a_y - 5.0 * s), Pos2::new(x1, a_y + 5.0 * s)),
            2.0,
            Color32::from_rgb(90, 220, 255),
        );
    }
    for seg in &model.ad_strip.d_segments {
        let x0 = x_of(seg.start_tick);
        let x1 = x_of(seg.end_tick).max(x0 + 1.0);
        p.rect_filled(
            Rect::from_min_max(Pos2::new(x0, d_y - 5.0 * s), Pos2::new(x1, d_y + 5.0 * s)),
            2.0,
            Color32::from_rgb(255, 170, 70),
        );
    }
    for shot in &model.ad_strip.shots {
        let x = x_of(shot.tick);
        let color = match shot.over_limit {
            Some(true) => Color32::from_rgb(245, 80, 80),
            Some(false) => Color32::from_rgb(80, 220, 180),
            None => Color32::from_rgb(150, 155, 165),
        };
        p.line_segment(
            [
                Pos2::new(x, rect.top() + 3.0),
                Pos2::new(x, rect.bottom() - 3.0),
            ],
            Stroke::new(2.0, color),
        );
    }
    let cur_x = x_of(model.ad_strip.current_tick);
    p.line_segment(
        [
            Pos2::new(cur_x, rect.top()),
            Pos2::new(cur_x, rect.bottom()),
        ],
        Stroke::new(1.0, Color32::WHITE),
    );
    p.text(
        Pos2::new(rect.left() + 4.0, rect.bottom() - 4.0),
        egui::Align2::LEFT_BOTTOM,
        "只显示 TickStore.buttons 的 A/D 原始位，不用速度反推",
        egui::FontId::proportional(9.0 * s),
        Color32::from_rgb(150, 158, 170),
    );
}

/// Pure check used by tests: speed formatting and band color never confuse unknown with safe.
pub fn speed_consistency_check(snapshot: &SpeedSnapshot, velocity: [f32; 3]) -> bool {
    snapshot.horizontal_speed == horizontal_speed(velocity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_formatting_is_one_decimal_and_unknown_is_not_zero() {
        assert_eq!(format_speed(73.14), "73.1 u/s");
        assert_eq!(format_speed(f32::NAN), "未知");
        assert_eq!(format_limit(None), "未知");
        assert_eq!(format_limit(Some(73.1)), "73.1 u/s");
        assert_eq!(
            speed_band_color(SpeedBand::Unknown),
            Color32::from_rgb(150, 155, 165)
        );
        assert_eq!(
            speed_band_color(SpeedBand::OverLimit),
            Color32::from_rgb(245, 80, 80)
        );
    }

    #[test]
    fn speed_consistency_check_matches_domain_horizontal_speed() {
        let table = WeaponSpeedTable::default();
        let snapshot =
            demosight_playback::build_speed_snapshot([30.0, 40.0, 99.0], None, false, &table);
        assert!(speed_consistency_check(&snapshot, [30.0, 40.0, 99.0]));
        assert_eq!(format_speed(snapshot.horizontal_speed), "50.0 u/s");
    }
}
