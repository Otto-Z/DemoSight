//! egui-only HUD painter. All data comes from `HudModel`; this module never
//! parses demo events or reads TickStore columns directly.

use crate::hud_data::{
    BombModel, CrosshairModel, HudModel, HudTopModel, KillFeedEntry, MinimapModel, ScoreboardModel,
};
use crate::hud_settings::HudSettings;
use demosight_domain::{CrosshairSpec, PlayerId, Team, WorldPoint};
use demosight_map2d::{MapBounds, MapProjection};
use demosight_render3d::hud::{CrosshairGeometry, CrosshairPrimitive, crosshair_geometry};
use eframe::egui;
use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};

const HUD_TEXT: Color32 = Color32::from_rgb(238, 242, 248);
const HUD_MUTED: Color32 = Color32::from_rgb(165, 176, 190);
const HUD_T: Color32 = Color32::from_rgb(238, 172, 74);
const HUD_CT: Color32 = Color32::from_rgb(94, 176, 255);
const HUD_HP: Color32 = Color32::from_rgb(232, 238, 244);
const HUD_LOW_HP: Color32 = Color32::from_rgb(255, 86, 86);
const HUD_ACCENT: Color32 = Color32::from_rgb(255, 204, 72);

/// Tab scoreboard is shown only while Tab is held, no text edit or shortcut
/// capture owns the keyboard, a demo is loaded, and the user enabled it.
pub fn scoreboard_visible(
    tab_down: bool,
    keyboard_owned: bool,
    has_demo: bool,
    scoreboard_enabled: bool,
) -> bool {
    tab_down && !keyboard_owned && has_demo && scoreboard_enabled
}

/// Painting input for one 3D viewport. Optional textures and map projection
/// are supplied by the view layer; this function only draws.
pub struct HudPaintContext<'a> {
    pub rect: Rect,
    pub model: Option<&'a HudModel>,
    pub settings: &'a HudSettings,
    pub show_scoreboard: bool,
    pub radar_texture: Option<egui::TextureId>,
    pub floorplan_texture: Option<egui::TextureId>,
    pub radar_bounds: Option<(f32, f32, f32, f32)>,
    pub floorplan_bounds: Option<(WorldPoint, WorldPoint)>,
    pub radar_size: Option<(u32, u32)>,
    pub selected: Option<&'a PlayerId>,
    pub weapon_names: &'a [String],
}

pub fn paint_hud(painter: &egui::Painter, ctx: &HudPaintContext<'_>) {
    let rect = ctx.rect;
    let Some(model) = ctx.model else {
        return;
    };
    let scale = (rect.height() / 720.0).clamp(0.72, 1.35);
    let _ = scale;
    paint_crosshair(painter, rect, model.crosshair.as_ref(), ctx.settings);
    paint_top(painter, rect, model.top.as_ref(), ctx.settings, scale);
    paint_bottom(painter, rect, model.bottom.as_ref(), ctx.settings, scale);
    paint_kill_feed(painter, rect, &model.kill_feed, ctx.settings, scale);
    paint_minimap(painter, ctx, model.minimap.as_ref(), scale);
    if let Some(diag) = &model.crosshair_diagnostic {
        painter.text(
            Pos2::new(rect.center().x, rect.center().y + 24.0 * scale),
            Align2::CENTER_TOP,
            diag,
            FontId::proportional(11.0),
            Color32::from_rgba_unmultiplied(255, 190, 100, 190),
        );
    }
    if ctx.show_scoreboard
        && let Some(scoreboard) = model.scoreboard.as_ref()
    {
        paint_scoreboard(painter, rect, scoreboard, ctx.selected, scale);
    }
}

fn rgba(color: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3])
}

fn team_color(team: Team) -> Color32 {
    match team {
        Team::Terrorist => HUD_T,
        Team::CounterTerrorist => HUD_CT,
        _ => HUD_MUTED,
    }
}

fn fmt_time(seconds: Option<f32>) -> String {
    match seconds.filter(|v| v.is_finite() && *v >= 0.0) {
        Some(v) => {
            let total = v.floor() as u32;
            format!("{:02}:{:02}", total / 60, total % 60)
        }
        None => "—".to_string(),
    }
}

fn paint_panel(painter: &egui::Painter, rect: Rect, alpha: u8) {
    let fill = Color32::from_rgba_unmultiplied(8, 12, 18, alpha);
    painter.rect_filled(rect, 6.0, fill);
    painter.rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(130, 150, 175, 95)),
        StrokeKind::Inside,
    );
}

fn paint_top(
    painter: &egui::Painter,
    rect: Rect,
    top: Option<&HudTopModel>,
    settings: &HudSettings,
    scale: f32,
) {
    let Some(top) = top else {
        return;
    };
    if !settings.top_enabled {
        return;
    }
    let w = (460.0 * scale).min(rect.width() - 24.0);
    let h = 54.0 * scale;
    let panel = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + 18.0 + h * 0.5),
        Vec2::new(w, h),
    );
    paint_panel(painter, panel, 190);
    let font = FontId::proportional(15.0 * scale);
    let small = FontId::proportional(12.0 * scale);
    if settings.top_score {
        painter.text(
            Pos2::new(panel.left() + 26.0 * scale, panel.center().y),
            Align2::LEFT_CENTER,
            format!("T  {}", top.score_t),
            font.clone(),
            HUD_T,
        );
        painter.text(
            Pos2::new(panel.right() - 26.0 * scale, panel.center().y),
            Align2::RIGHT_CENTER,
            format!("{}  CT", top.score_ct),
            font.clone(),
            HUD_CT,
        );
    }
    if settings.top_round_timer {
        let timer = fmt_time(top.round_time_remaining);
        let timer_color = if top.bomb.is_some() {
            HUD_ACCENT
        } else {
            HUD_TEXT
        };
        painter.text(
            panel.center() + Vec2::new(0.0, -8.0 * scale),
            Align2::CENTER_CENTER,
            timer,
            FontId::monospace(19.0 * scale),
            timer_color,
        );
        if let Some(round) = top.round_number {
            painter.text(
                panel.center() + Vec2::new(0.0, 12.0 * scale),
                Align2::CENTER_CENTER,
                format!("R{round}"),
                small.clone(),
                HUD_MUTED,
            );
        }
    }
    if settings.top_bomb
        && let Some(bomb) = top.bomb.as_ref()
    {
        paint_bomb(painter, panel, bomb, scale, true);
    }
    if settings.top_alive {
        painter.text(
            Pos2::new(panel.left() + 78.0 * scale, panel.center().y),
            Align2::LEFT_CENTER,
            format!("存活 {}", top.alive_t),
            small.clone(),
            HUD_MUTED,
        );
        painter.text(
            Pos2::new(panel.right() - 78.0 * scale, panel.center().y),
            Align2::RIGHT_CENTER,
            format!("存活 {}", top.alive_ct),
            small,
            HUD_MUTED,
        );
    }
}

fn paint_bomb(
    painter: &egui::Painter,
    panel: Rect,
    bomb: &BombModel,
    scale: f32,
    top_banner: bool,
) {
    if !bomb.planted {
        return;
    }
    let pos = if top_banner {
        Pos2::new(panel.center().x, panel.bottom() + 14.0 * scale)
    } else {
        Pos2::new(panel.right() - 28.0 * scale, panel.bottom() - 28.0 * scale)
    };
    let r = 11.0 * scale;
    painter.circle_filled(pos, r, Color32::from_rgb(180, 38, 30));
    painter.circle_stroke(pos, r, Stroke::new(2.0, HUD_ACCENT));
    painter.line_segment(
        [
            Pos2::new(pos.x, pos.y - 6.0 * scale),
            Pos2::new(pos.x, pos.y + 1.0 * scale),
        ],
        Stroke::new(2.0, Color32::WHITE),
    );
    painter.circle_filled(
        pos + Vec2::new(0.0, 4.5 * scale),
        1.5 * scale,
        Color32::WHITE,
    );
    let label = format!(
        "C4{} {}",
        bomb.site
            .as_deref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default(),
        fmt_time(bomb.countdown)
    );
    if top_banner {
        painter.text(
            pos + Vec2::new(0.0, 15.0 * scale),
            Align2::CENTER_TOP,
            label,
            FontId::monospace(12.0 * scale),
            HUD_ACCENT,
        );
    } else {
        painter.text(
            pos + Vec2::new(-15.0 * scale, 0.0),
            Align2::RIGHT_CENTER,
            label,
            FontId::monospace(10.0 * scale),
            HUD_ACCENT,
        );
    }
}

fn paint_bottom(
    painter: &egui::Painter,
    rect: Rect,
    bottom: Option<&crate::hud_data::HudBottomModel>,
    settings: &HudSettings,
    scale: f32,
) {
    let Some(bottom) = bottom else {
        return;
    };
    if !settings.bottom_enabled {
        return;
    }
    let w = (520.0 * scale).min(rect.width() - 28.0);
    let h = 78.0 * scale;
    let panel = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.bottom() - 18.0 - h * 0.5),
        Vec2::new(w, h),
    );
    paint_panel(painter, panel, 200);
    let font = FontId::proportional(14.0 * scale);
    let small = FontId::proportional(12.0 * scale);

    painter.text(
        Pos2::new(panel.left() + 14.0 * scale, panel.top() + 15.0 * scale),
        Align2::LEFT_CENTER,
        &bottom.name,
        font.clone(),
        HUD_TEXT,
    );
    let mut x = panel.left() + 14.0 * scale;
    let y = panel.top() + 42.0 * scale;
    if settings.bottom_health {
        let color = if bottom.health <= 25 {
            HUD_LOW_HP
        } else {
            HUD_HP
        };
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            format!("♥ {}", bottom.health.max(0)),
            FontId::proportional(22.0 * scale),
            color,
        );
        x += 74.0 * scale;
    }
    if settings.bottom_armor {
        let helmet = if bottom.has_helmet { " +盔" } else { "" };
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            format!("甲 {}{}", bottom.armor.max(0), helmet),
            small.clone(),
            HUD_TEXT,
        );
        x += 78.0 * scale;
    }
    if settings.bottom_defuser && bottom.has_defuser {
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            "拆弹器",
            small.clone(),
            HUD_CT,
        );
        x += 54.0 * scale;
    }
    if settings.bottom_weapon {
        let weapon = bottom.weapon.as_deref().unwrap_or("—");
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            weapon,
            font.clone(),
            HUD_TEXT,
        );
        x += 92.0 * scale;
    }
    if settings.bottom_ammo {
        let clip = bottom
            .clip_ammo
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".to_string());
        let reserve = bottom
            .reserve_ammo
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".to_string());
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            format!("{clip} / {reserve}"),
            FontId::monospace(16.0 * scale),
            HUD_ACCENT,
        );
        x += 82.0 * scale;
    }
    if settings.bottom_money {
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            format!("${}", bottom.money.max(0)),
            small.clone(),
            Color32::from_rgb(134, 232, 150),
        );
    }
    if settings.bottom_utility {
        let mut ux = panel.left() + 14.0 * scale;
        let uy = panel.bottom() - 15.0 * scale;
        for utility in &bottom.utility {
            let label = format!("{}×{}", utility.name, utility.count);
            painter.text(
                Pos2::new(ux, uy),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(11.0 * scale),
                HUD_MUTED,
            );
            ux += 72.0 * scale;
        }
    }
}

fn paint_kill_feed(
    painter: &egui::Painter,
    rect: Rect,
    entries: &[KillFeedEntry],
    settings: &HudSettings,
    scale: f32,
) {
    if !settings.kill_feed_enabled || entries.is_empty() {
        return;
    }
    let row_h = 23.0 * scale;
    let row_w = (310.0 * scale).min(rect.width() * 0.42);
    let mut y = rect.top() + 78.0 * scale;
    for entry in entries.iter().take(5) {
        let age = entry.age_seconds.clamp(0.0, 5.0);
        let alpha = ((1.0 - age / 5.0).clamp(0.18, 1.0) * 255.0) as u8;
        let row = Rect::from_min_size(
            Pos2::new(rect.right() - row_w - 12.0, y),
            Vec2::new(row_w, row_h),
        );
        painter.rect_filled(
            row,
            3.0,
            Color32::from_rgba_unmultiplied(8, 12, 18, (alpha as u16 * 3 / 4) as u8),
        );
        let attacker = entry.attacker_name.as_deref().unwrap_or("?");
        let victim = entry.victim_name.as_deref().unwrap_or("?");
        let weapon = entry.weapon.as_deref().unwrap_or("?");
        let mut flags = String::new();
        if entry.headshot {
            flags.push_str(" HS");
        }
        if entry.penetrated {
            flags.push_str(" 穿墙");
        }
        if entry.through_smoke == Some(true) {
            flags.push_str(" 烟");
        }
        if entry.blinded == Some(true) {
            flags.push_str(" 盲");
        }
        if entry.noscope == Some(true) {
            flags.push_str(" 无镜");
        }
        painter.text(
            Pos2::new(row.left() + 8.0, row.center().y),
            Align2::LEFT_CENTER,
            format!("{attacker}  [{weapon}{flags}]  {victim}"),
            FontId::proportional(11.0 * scale),
            Color32::from_rgba_unmultiplied(240, 244, 250, alpha),
        );
        y += row_h + 3.0 * scale;
    }
}

fn paint_scoreboard(
    painter: &egui::Painter,
    rect: Rect,
    scoreboard: &ScoreboardModel,
    selected: Option<&PlayerId>,
    scale: f32,
) {
    let w = (860.0 * scale).min(rect.width() - 24.0);
    let row_h = 25.0 * scale;
    let h = ((scoreboard.rows.len() as f32 + 2.0) * row_h + 26.0 * scale).min(rect.height() - 28.0);
    let panel = Rect::from_center_size(rect.center(), Vec2::new(w, h));
    painter.rect_filled(panel, 6.0, Color32::from_rgba_unmultiplied(5, 8, 13, 224));
    painter.rect_stroke(
        panel,
        6.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 175, 205, 130)),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(panel.center().x, panel.top() + 15.0 * scale),
        Align2::CENTER_CENTER,
        "记分板",
        FontId::proportional(15.0 * scale),
        HUD_TEXT,
    );
    let left = panel.left() + 16.0 * scale;
    let right = panel.right() - 16.0 * scale;
    let mut y = panel.top() + 36.0 * scale;
    painter.text(
        Pos2::new(left, y),
        Align2::LEFT_CENTER,
        "玩家",
        FontId::proportional(11.0 * scale),
        HUD_MUTED,
    );
    for (label, x) in [
        ("K", right - 250.0 * scale),
        ("D", right - 205.0 * scale),
        ("A", right - 160.0 * scale),
        ("伤害", right - 112.0 * scale),
        ("金钱", right - 52.0 * scale),
        ("MVP", right),
    ] {
        painter.text(
            Pos2::new(x, y),
            Align2::RIGHT_CENTER,
            label,
            FontId::proportional(11.0 * scale),
            HUD_MUTED,
        );
    }
    y += row_h;
    for row in &scoreboard.rows {
        let row_rect = Rect::from_min_max(
            Pos2::new(left, y - row_h * 0.45),
            Pos2::new(right, y + row_h * 0.55),
        );
        if selected == Some(&row.player) {
            painter.rect_filled(
                row_rect,
                3.0,
                Color32::from_rgba_unmultiplied(70, 95, 130, 100),
            );
        }
        let color = team_color(row.team);
        painter.text(
            Pos2::new(left, y),
            Align2::LEFT_CENTER,
            &row.name,
            FontId::proportional(12.0 * scale),
            color,
        );
        for (value, x) in [
            (row.kills.to_string(), right - 250.0 * scale),
            (row.deaths.to_string(), right - 205.0 * scale),
            (row.assists.to_string(), right - 160.0 * scale),
            (row.damage.to_string(), right - 112.0 * scale),
            (format!("${}", row.money), right - 52.0 * scale),
            (
                row.mvps
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into()),
                right,
            ),
        ] {
            painter.text(
                Pos2::new(x, y),
                Align2::RIGHT_CENTER,
                value,
                FontId::monospace(12.0 * scale),
                HUD_TEXT,
            );
        }
        y += row_h;
    }
}

fn paint_minimap(
    painter: &egui::Painter,
    ctx: &HudPaintContext<'_>,
    minimap: Option<&MinimapModel>,
    scale: f32,
) {
    if !ctx.settings.minimap_enabled {
        return;
    }
    let Some(minimap) = minimap else {
        return;
    };
    let size = (190.0 * scale)
        .min(ctx.rect.width() * 0.34)
        .min(ctx.rect.height() * 0.42);
    let rect = Rect::from_min_size(
        Pos2::new(
            ctx.rect.right() - size - 12.0,
            ctx.rect.bottom() - size - 108.0 * scale,
        ),
        Vec2::splat(size),
    );
    painter.rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(10, 14, 20, 205));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(145, 165, 190, 130)),
        StrokeKind::Inside,
    );
    let mut projection = MapProjection::new(MapBounds::default(), rect.width(), rect.height());
    let mut drew_map = false;
    if let (Some(tid), Some((px, py, scale, image_size))) = (ctx.radar_texture, ctx.radar_bounds) {
        projection.set_official_radar(px, py, scale, image_size);
        let a = projection.world_to_map(WorldPoint::new(px, py, 0.0));
        let b = projection.world_to_map(WorldPoint::new(
            px + scale * image_size,
            py - scale * image_size,
            0.0,
        ));
        let image_rect = Rect::from_min_max(
            Pos2::new(rect.left() + a[0].min(b[0]), rect.top() + a[1].min(b[1])),
            Pos2::new(rect.left() + a[0].max(b[0]), rect.top() + a[1].max(b[1])),
        );
        painter.image(
            tid,
            image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        drew_map = true;
    } else if let (Some(tid), Some((lo, hi))) = (ctx.floorplan_texture, ctx.floorplan_bounds) {
        projection.bounds = MapBounds {
            min_x: lo.x.min(hi.x),
            max_x: lo.x.max(hi.x),
            min_y: lo.y.min(hi.y),
            max_y: lo.y.max(hi.y),
        };
        let a = projection.world_to_map(WorldPoint::new(lo.x, hi.y, 0.0));
        let b = projection.world_to_map(WorldPoint::new(hi.x, lo.y, 0.0));
        let image_rect = Rect::from_min_max(
            Pos2::new(rect.left() + a[0].min(b[0]), rect.top() + a[1].min(b[1])),
            Pos2::new(rect.left() + a[0].max(b[0]), rect.top() + a[1].max(b[1])),
        );
        painter.image(
            tid,
            image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::from_rgba_unmultiplied(255, 255, 255, 190),
        );
        drew_map = true;
    }
    if !drew_map {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "官方雷达不可用",
            FontId::proportional(12.0 * scale),
            HUD_MUTED,
        );
        return;
    }
    let to_screen = |pos: WorldPoint| {
        let p = projection.world_to_map(pos);
        Pos2::new(rect.left() + p[0], rect.top() + p[1])
    };
    for marker in &minimap.markers {
        let p = to_screen(marker.position);
        if !rect.contains(p) {
            continue;
        }
        let color = if marker.alive {
            team_color(marker.team)
        } else {
            Color32::from_rgb(75, 80, 90)
        };
        if marker.alive {
            let dir = marker.yaw_deg.to_radians();
            let len = 7.0 * scale;
            painter.line_segment(
                [p, Pos2::new(p.x + dir.sin() * len, p.y - dir.cos() * len)],
                Stroke::new(1.5, Color32::WHITE),
            );
        }
        painter.circle_filled(
            p,
            if marker.selected {
                4.2 * scale
            } else {
                3.2 * scale
            },
            color,
        );
        if marker.selected {
            painter.circle_stroke(p, 6.0 * scale, Stroke::new(1.5, Color32::WHITE));
        }
    }
    if let Some(bomb) = minimap.bomb.as_ref()
        && bomb.planted
    {
        let p = Pos2::new(rect.center().x, rect.center().y);
        painter.circle_filled(p, 5.0 * scale, Color32::from_rgb(230, 54, 42));
        painter.circle_stroke(p, 7.0 * scale, Stroke::new(1.5, HUD_ACCENT));
    }
    painter.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 6.0),
        Align2::LEFT_TOP,
        "RADAR",
        FontId::proportional(9.0 * scale),
        HUD_MUTED,
    );
}

pub(crate) fn paint_crosshair(
    painter: &egui::Painter,
    rect: Rect,
    crosshair: Option<&CrosshairModel>,
    settings: &HudSettings,
) {
    if !settings.crosshair_enabled {
        return;
    }
    let Some(crosshair) = crosshair else {
        return;
    };
    paint_crosshair_at(painter, rect, rect.center(), &crosshair.spec);
}

/// Paint a player's crosshair so its centre lies at `aim`, over a picture occupying
/// `picture`. Sizes are physical pixels of the picture, as CS2 defines them; the painter's
/// pixels-per-point maps them onto the screen.
pub(crate) fn paint_crosshair_at(
    painter: &egui::Painter,
    picture: Rect,
    aim: Pos2,
    spec: &CrosshairSpec,
) {
    let ppp = painter.pixels_per_point();
    if !(ppp > 0.0 && ppp.is_finite()) || picture.width() <= 0.0 || picture.height() <= 0.0 {
        return;
    }
    // Snap the picture origin to whole physical pixels.
    let origin = [
        (picture.left() * ppp).round(),
        (picture.top() * ppp).round(),
    ];
    let width_px = picture.width() * ppp;
    let height_px = picture.height() * ppp;
    let geometry: CrosshairGeometry = crosshair_geometry(spec, [width_px, height_px]);
    // Move the geometry's own middle (the middle of the picture) onto the aim point.
    let centre = [(width_px * 0.5).floor(), (height_px * 0.5).floor()];
    let aim_px = [aim.x * ppp - origin[0], aim.y * ppp - origin[1]];
    // Whole pixels only: a pixel crosshair keeps its rectangle edges on the pixel grid, so
    // the aim is snapped to the nearest whole pixel.
    let shift = [
        (aim_px[0] - centre[0]).round(),
        (aim_px[1] - centre[1]).round(),
    ];
    let to_points = |pixel: [f32; 2]| -> Pos2 {
        Pos2::new(
            (origin[0] + pixel[0] + shift[0]) / ppp,
            (origin[1] + pixel[1] + shift[1]) / ppp,
        )
    };
    let painter = painter.with_clip_rect(picture);
    for primitive in &geometry.primitives {
        match primitive {
            CrosshairPrimitive::Rect { min, max, color } => {
                let r = Rect::from_min_max(to_points(*min), to_points(*max));
                painter.rect_filled(r, 0.0, rgba(*color));
            }
            CrosshairPrimitive::Ring {
                center,
                radius,
                thickness,
                color,
            } => {
                // `radius` is the outer radius of the annulus.
                let c = to_points(*center);
                let outer = radius / ppp;
                let width = thickness / ppp;
                let inner = (outer - width).max(0.0);
                if width > 0.0 {
                    painter.circle_stroke(c, inner, Stroke::new(width, rgba(*color)));
                }
            }
            CrosshairPrimitive::Arc {
                center,
                radius,
                thickness,
                start_deg,
                end_deg,
                color,
            } => {
                paint_arc(
                    &painter,
                    *center,
                    *radius,
                    *thickness,
                    *start_deg,
                    *end_deg,
                    rgba(*color),
                    ppp,
                    &to_points,
                );
            }
            CrosshairPrimitive::Dot {
                center,
                radius,
                color,
            } => {
                // A CS2 dot is a square, not a circle.
                let min = [center[0] - radius, center[1] - radius];
                let max = [center[0] + radius, center[1] + radius];
                painter.rect_filled(
                    Rect::from_min_max(to_points(min), to_points(max)),
                    0.0,
                    rgba(*color),
                );
            }
        }
    }
}

/// Fill an annulus sector between `radius - thickness` and `radius`, from `start_deg` to
/// `end_deg` (degrees, y down). `to_points` maps picture pixels to egui points.
#[allow(clippy::too_many_arguments)]
fn paint_arc(
    painter: &egui::Painter,
    center: [f32; 2],
    radius: f32,
    thickness: f32,
    start_deg: f32,
    end_deg: f32,
    color: Color32,
    ppp: f32,
    to_points: &impl Fn([f32; 2]) -> Pos2,
) {
    let outer = radius / ppp;
    let width = thickness / ppp;
    if width <= 0.0 || outer <= 0.0 || end_deg <= start_deg {
        return;
    }
    let inner = (outer - width).max(0.0);
    let span = (end_deg - start_deg).to_radians();
    let segments = ((span / std::f32::consts::TAU * 192.0).ceil() as usize).max(2);
    let mut mesh = egui::Mesh::default();
    for i in 0..=segments {
        let angle = start_deg.to_radians() + span * i as f32 / segments as f32;
        let (sin, cos) = angle.sin_cos();
        let at = |r: f32| to_points([center[0] + r * cos, center[1] + r * sin]);
        mesh.colored_vertex(at(outer), color);
        mesh.colored_vertex(at(inner), color);
    }
    for i in 0..segments as u32 {
        let a = 2 * i;
        let b = a + 1;
        let c = a + 2;
        let d = a + 3;
        mesh.add_triangle(a, c, b);
        mesh.add_triangle(b, c, d);
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoreboard_visibility_requires_tab_without_keyboard_owner_and_demo_enabled() {
        assert!(scoreboard_visible(true, false, true, true));
        assert!(!scoreboard_visible(false, false, true, true));
        assert!(!scoreboard_visible(true, true, true, true));
        assert!(!scoreboard_visible(true, false, false, true));
        assert!(!scoreboard_visible(true, false, true, false));
    }
}
