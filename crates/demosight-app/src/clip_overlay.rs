//! What an exported clip shows on top of the 3D picture: the crosshair or scope, whose view it
//! is, the kill feed and the round. Drawn like the player's own interface: black, white and
//! grey, with the team colours only on names.

use crate::hud_data::{CrosshairModel, HudBottomModel, HudModel, HudTopModel, KillFeedEntry};
use crate::sight::{AimView, aim_view, paint_sight_with_blur, sniper_blur};
use demosight_domain::Team;
use eframe::egui;
use egui::{Align2, Color32, FontId, Pos2, Rect, Vec2};

const TEXT: Color32 = Color32::from_rgb(244, 244, 242);
const MUTED: Color32 = Color32::from_rgb(176, 178, 180);
const PANEL: Color32 = Color32::from_rgba_premultiplied(8, 8, 9, 150);
const T_COLOR: Color32 = Color32::from_rgb(226, 178, 96);
const CT_COLOR: Color32 = Color32::from_rgb(126, 178, 232);

/// One frame's worth of facts to show.
pub struct ClipOverlay<'a> {
    pub hud: &'a HudModel,
    pub team: Team,
    /// First-person views have a crosshair, a scope and flashes.
    pub first_person: bool,
    pub alive: bool,
    pub scoped: bool,
    /// Player horizontal speed (CS2 units/s) from `TickStore::velocity_at`, for sniper blur.
    pub player_speed_xy: f32,
    /// Whether sniper scope movement blur is enabled (mirrors `HudSettings::sniper_move_blur`).
    pub sniper_move_blur: bool,
    /// How white a flashbang makes the screen, from 0 to 1.
    pub flash: f32,
    pub speed: f64,
    /// Team of a player by name, for the kill feed.
    pub team_of: &'a dyn Fn(&str) -> Team,
}

fn team_color(team: Team) -> Color32 {
    match team {
        Team::Terrorist => T_COLOR,
        Team::CounterTerrorist => CT_COLOR,
        _ => TEXT,
    }
}

/// Paint onto `rect`, laid out for a picture 720 points high.
pub fn paint(painter: &egui::Painter, rect: Rect, overlay: &ClipOverlay<'_>) {
    paint_aim(painter, rect, overlay);
    if overlay.first_person && overlay.alive && overlay.flash > 0.001 {
        let white = Color32::from_white_alpha((overlay.flash.min(1.0) * 255.0) as u8);
        painter.rect_filled(rect, 0.0, white);
    }
    if let Some(top) = &overlay.hud.top {
        paint_round(painter, rect, top);
    }
    if let Some(bottom) = &overlay.hud.bottom {
        paint_player(painter, rect, bottom, overlay);
    }
    paint_kill_feed(painter, rect, &overlay.hud.kill_feed, overlay.team_of);
}

/// What a first-person exported frame shows at its aim point: the player's crosshair, the
/// sniper scope or the AUG / SG 553 dot. Shares its rules and painting with the review screen.
fn paint_aim(painter: &egui::Painter, rect: Rect, overlay: &ClipOverlay<'_>) {
    if !overlay.first_person || !overlay.alive {
        return;
    }
    let weapon = overlay
        .hud
        .bottom
        .as_ref()
        .and_then(|b| b.weapon.as_deref());
    let crosshair = overlay.hud.crosshair.as_ref();
    match aim_view(
        overlay.scoped,
        weapon,
        crosshair.map(|crosshair| &crosshair.spec),
    ) {
        AimView::None => {}
        AimView::Crosshair => paint_crosshair(painter, rect, crosshair),
        AimView::Sight(sight) => {
            let blur = sniper_blur(overlay.sniper_move_blur, overlay.player_speed_xy);
            paint_sight_with_blur(painter, rect, rect.center(), sight, blur);
        }
    }
}

/// Text on one line, each piece in its own colour, on a dark strip.
struct Strip {
    pieces: Vec<(String, f32, Color32)>,
}

impl Strip {
    const HEIGHT: f32 = 26.0;

    /// `anchor` is the corner or edge of the strip that is at `at`.
    fn paint(&self, painter: &egui::Painter, at: Pos2, anchor: Align2) -> Rect {
        let galleys: Vec<_> = self
            .pieces
            .iter()
            .map(|(text, size, color)| {
                painter.layout_no_wrap(text.clone(), FontId::proportional(*size), *color)
            })
            .collect();
        const GAP: f32 = 8.0;
        let text: f32 = galleys.iter().map(|galley| galley.size().x).sum();
        let width = text + GAP * galleys.len().saturating_sub(1) as f32 + 20.0;
        let rect = anchor.anchor_size(at, Vec2::new(width, Self::HEIGHT));
        painter.rect_filled(rect, 5.0, PANEL);
        let mut x = rect.left() + 10.0;
        for galley in galleys {
            let size = galley.size();
            let top = rect.center().y - size.y / 2.0;
            painter.galley(Pos2::new(x, top), galley, TEXT);
            x += size.x + GAP;
        }
        rect
    }
}

fn paint_round(painter: &egui::Painter, rect: Rect, top: &HudTopModel) {
    let mut pieces = vec![(top.score_ct.to_string(), 16.0, CT_COLOR)];
    if let Some(number) = top.round_number {
        pieces.push((format!("第 {number} 回合"), 12.0, MUTED));
    }
    pieces.push((top.score_t.to_string(), 16.0, T_COLOR));
    let at = Pos2::new(rect.center().x, rect.top() + 16.0);
    Strip { pieces }.paint(painter, at, Align2::CENTER_TOP);
}

fn paint_player(
    painter: &egui::Painter,
    rect: Rect,
    player: &HudBottomModel,
    overlay: &ClipOverlay<'_>,
) {
    let mut pieces = vec![(player.name.clone(), 15.0, team_color(overlay.team))];
    if overlay.alive {
        pieces.push((format!("{} 血", player.health), 13.0, TEXT));
        if let Some(weapon) = &player.weapon {
            pieces.push((weapon_label(weapon), 13.0, TEXT));
        }
        if let Some(rounds) = player.clip_ammo {
            pieces.push((format!("{rounds} 发"), 13.0, TEXT));
        }
        // Since March 2026 the game counts what is left in whole magazines.
        if let Some(magazines) = player.reserve_ammo {
            pieces.push((format!("{magazines} 弹匣"), 13.0, MUTED));
        }
    } else {
        pieces.push(("已阵亡".to_string(), 13.0, MUTED));
    }
    if (overlay.speed - 1.0).abs() > 0.001 {
        pieces.push((format!("{} 倍速", overlay.speed), 13.0, MUTED));
    }
    let at = Pos2::new(rect.center().x, rect.bottom() - 20.0);
    Strip { pieces }.paint(painter, at, Align2::CENTER_BOTTOM);
}

fn paint_kill_feed(
    painter: &egui::Painter,
    rect: Rect,
    kills: &[KillFeedEntry],
    team_of: &dyn Fn(&str) -> Team,
) {
    let mut at = Pos2::new(rect.right() - 16.0, rect.top() + 16.0);
    // Oldest on top, as in the game.
    for kill in kills.iter().rev() {
        let mut pieces = Vec::new();
        if let Some(killer) = &kill.attacker_name {
            pieces.push((killer.clone(), 13.0, team_color(team_of(killer))));
        }
        if let Some(weapon) = &kill.weapon {
            pieces.push((weapon_label(weapon), 12.0, TEXT));
        }
        let details = [
            (kill.headshot, "爆头"),
            (kill.penetrated, "穿射"),
            (kill.through_smoke == Some(true), "穿烟"),
            (kill.noscope == Some(true), "盲狙"),
        ];
        for (_, label) in details.iter().filter(|(on, _)| *on) {
            pieces.push((label.to_string(), 11.0, MUTED));
        }
        if let Some(victim) = &kill.victim_name {
            pieces.push((victim.clone(), 13.0, team_color(team_of(victim))));
        }
        at.y = Strip { pieces }
            .paint(painter, at, Align2::RIGHT_TOP)
            .bottom()
            + 5.0;
    }
}

/// How the game writes a weapon's name. Unknown names are shown as the demo has them.
fn weapon_label(name: &str) -> String {
    let key = name.trim_start_matches("weapon_").to_ascii_lowercase();
    let label = match key.as_str() {
        "ak47" => "AK-47",
        "m4a1" => "M4A4",
        "m4a1_silencer" | "m4a1-s" => "M4A1-S",
        "aug" => "AUG",
        "sg556" => "SG 553",
        "famas" => "FAMAS",
        "galilar" => "Galil AR",
        "awp" => "AWP",
        "ssg08" => "SSG 08",
        "scar20" => "SCAR-20",
        "g3sg1" => "G3SG1",
        "glock" => "Glock-18",
        "hkp2000" => "P2000",
        "usp_silencer" => "USP-S",
        "p250" => "P250",
        "cz75a" => "CZ75",
        "fiveseven" => "Five-SeveN",
        "tec9" => "Tec-9",
        "elite" => "双持贝瑞塔",
        "deagle" => "沙漠之鹰",
        "revolver" => "R8",
        "mac10" => "MAC-10",
        "mp9" => "MP9",
        "mp7" => "MP7",
        "mp5sd" => "MP5-SD",
        "ump45" => "UMP-45",
        "p90" => "P90",
        "bizon" => "PP-野牛",
        "nova" => "新星",
        "xm1014" => "XM1014",
        "mag7" => "MAG-7",
        "sawedoff" => "截短霰弹枪",
        "m249" => "M249",
        "negev" => "内格夫",
        "taser" => "宙斯",
        "hegrenade" => "手雷",
        "flashbang" => "闪光弹",
        "smokegrenade" => "烟雾弹",
        "molotov" | "inferno" => "燃烧瓶",
        "incgrenade" => "燃烧弹",
        "decoy" => "诱饵弹",
        "c4" | "planted_c4" => "C4",
        "world" | "worldspawn" => "坠落",
        key if key.contains("knife") || key == "bayonet" => {
            demosight_review::names::weapon_label(key)
        }
        _ => return name.to_string(),
    };
    label.to_string()
}

fn paint_crosshair(painter: &egui::Painter, rect: Rect, crosshair: Option<&CrosshairModel>) {
    let Some(crosshair) = crosshair else {
        painter.circle_filled(rect.center(), 1.6, TEXT);
        return;
    };
    crate::hud::paint_crosshair_at(painter, rect, rect.center(), &crosshair.spec);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud_data::{CrosshairModel, HudBottomModel};
    use demosight_domain::{PlayerId, decode_crosshair_share_code};

    fn overlay_hud(weapon: &str) -> HudModel {
        HudModel {
            bottom: Some(HudBottomModel {
                player: PlayerId::canonical(Some(1), Some(1)),
                name: "P".into(),
                health: 100,
                armor: 0,
                has_helmet: false,
                has_defuser: false,
                weapon: Some(weapon.into()),
                clip_ammo: Some(10),
                reserve_ammo: Some(30),
                money: 0,
                utility: Vec::new(),
            }),
            top: None,
            kill_feed: Vec::new(),
            scoreboard: None,
            minimap: None,
            crosshair: Some(CrosshairModel {
                player: PlayerId::canonical(Some(1), Some(1)),
                spec: decode_crosshair_share_code("CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi")
                    .unwrap(),
            }),
            crosshair_diagnostic: None,
        }
    }

    /// Run the real `paint_aim` in an egui context and return the shapes it painted.
    fn aim_shapes(weapon: &str, first_person: bool, alive: bool, scoped: bool) -> Vec<egui::Shape> {
        aim_shapes_with_blur(weapon, first_person, alive, scoped, 0.0, true)
    }

    fn aim_shapes_with_blur(
        weapon: &str,
        first_person: bool,
        alive: bool,
        scoped: bool,
        player_speed_xy: f32,
        sniper_move_blur: bool,
    ) -> Vec<egui::Shape> {
        let hud = overlay_hud(weapon);
        let overlay = ClipOverlay {
            hud: &hud,
            team: Team::CounterTerrorist,
            first_person,
            alive,
            scoped,
            player_speed_xy,
            sniper_move_blur,
            flash: 0.0,
            speed: 0.0,
            team_of: &|_| Team::Unknown,
        };
        // A picture 720 points high and 1280 wide (a 720p export).
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            paint_aim(ui.painter(), rect, &overlay);
        });
        output.textures_delta.clear();
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        walk(shape, out);
                    }
                }
                other => out.push(other.clone()),
            }
        }
        let mut shapes = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut shapes);
        }
        shapes
    }

    #[test]
    fn weapons_are_named_as_in_the_game() {
        assert_eq!(weapon_label("ak47"), "AK-47");
        assert_eq!(weapon_label("weapon_usp_silencer"), "USP-S");
        assert_eq!(weapon_label("knife_butterfly"), "蝴蝶刀");
        assert_eq!(weapon_label("knife"), "刀");
        assert_eq!(weapon_label("something new"), "something new");
    }

    #[test]
    fn exported_sniper_scope_uses_the_shared_scope_overlay() {
        for (weapon, scoped) in [("awp", true), ("ssg08", true), ("scar20", true)] {
            let shapes = aim_shapes(weapon, true, true, scoped);
            // One mask mesh, then two black reticle bars: horizontal and vertical.
            let meshes = shapes
                .iter()
                .filter(|shape| matches!(shape, egui::Shape::Mesh(_)))
                .count();
            assert_eq!(meshes, 1, "{weapon}: a black mask mesh");
            let black_rects: Vec<&egui::Rect> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect) if rect.fill == Color32::BLACK => Some(&rect.rect),
                    _ => None,
                })
                .collect();
            assert_eq!(black_rects.len(), 2, "{weapon}: two reticle bars");
            let horizontal = black_rects
                .iter()
                .find(|rect| rect.width() > rect.height())
                .expect("horizontal bar");
            let vertical = black_rects
                .iter()
                .find(|rect| rect.height() > rect.width())
                .expect("vertical bar");
            // At 720p the reticle is (2 * 720/1080).round() = 1.33 -> 1 px, at least one pixel.
            assert!(horizontal.height() >= 1.0 && vertical.width() >= 1.0);
            // Both cross the middle of the picture.
            assert!((horizontal.center().y - 360.0).abs() <= 0.5);
            assert!((vertical.center().x - 640.0).abs() <= 0.5);
            // The reticle reaches past the circle (0.40 * 720 = 288 px).
            assert!(horizontal.width() / 2.0 > 288.0);
            assert!(vertical.height() / 2.0 > 288.0);
        }
    }

    #[test]
    fn exported_aug_shows_its_dot_and_unscoped_snipers_show_no_crosshair() {
        let aug = aim_shapes("aug", true, true, true);
        let circles: Vec<&egui::epaint::CircleShape> = aug
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Circle(circle) => Some(circle),
                _ => None,
            })
            .collect();
        assert_eq!(circles.len(), 1, "the AUG scope shows only its dot");
        assert_eq!(
            circles[0].fill,
            Color32::from_rgba_unmultiplied(158, 255, 136, 255)
        );
        assert_eq!(circles[0].center, Pos2::new(640.0, 360.0));
        assert!(
            !aug.iter()
                .any(|shape| matches!(shape, egui::Shape::Mesh(_)))
        );
        // Unscoped AWP: no crosshair at all (the game hides it for snipers).
        let awp_hip = aim_shapes("awp", true, true, false);
        assert!(!awp_hip.iter().any(|shape| matches!(
            shape,
            egui::Shape::Rect(_) | egui::Shape::Circle(_) | egui::Shape::Mesh(_)
        )));
        // Dead or not first person: nothing at the aim either.
        for shapes in [
            aim_shapes("awp", true, false, true),
            aim_shapes("awp", false, true, true),
            aim_shapes("aug", true, false, true),
        ] {
            assert!(!shapes.iter().any(|shape| matches!(
                shape,
                egui::Shape::Rect(_) | egui::Shape::Circle(_) | egui::Shape::Mesh(_)
            )));
        }
        // Unscoped rifle: the player's own crosshair, whole-pixel rectangles only.
        let rifle = aim_shapes("ak47", true, true, false);
        let rects = rifle
            .iter()
            .filter(|shape| matches!(shape, egui::Shape::Rect(_)))
            .count();
        assert_eq!(rects, 8, "4 outline + 4 fill bars at 720p");
    }

    #[test]
    fn exported_sniper_blur_matches_main_ui_and_respects_toggle() {
        let moving = aim_shapes_with_blur("awp", true, true, true, 160.0, true);
        let moving_rects: Vec<&egui::epaint::RectShape> = moving
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(moving_rects.len(), 8, "6 blur + 2 core bars when moving");
        assert!(
            moving_rects[..6]
                .iter()
                .all(|rect| rect.fill.a() > 0 && rect.fill.a() < 255)
        );

        let disabled = aim_shapes_with_blur("awp", true, true, true, 160.0, false);
        let disabled_rects: Vec<&egui::epaint::RectShape> = disabled
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(
            disabled_rects.len(),
            2,
            "toggle off forces crisp 2-bar reticle"
        );
        assert!(
            disabled_rects
                .iter()
                .all(|rect| rect.fill == Color32::BLACK)
        );

        // Compare export path directly against calling the shared sight painter.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        let ctx = egui::Context::default();
        let mut main_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let blur = sniper_blur(true, 100.0);
            paint_sight_with_blur(
                ui.painter(),
                rect,
                rect.center(),
                demosight_render3d::scope::ScopedSight::Sniper,
                blur,
            );
        });
        main_output.textures_delta.clear();
        let mut main_rects = Vec::new();
        for clipped in &main_output.shapes {
            if let egui::Shape::Rect(r) = &clipped.shape {
                main_rects.push((r.rect, r.fill));
            }
        }
        let export = aim_shapes_with_blur("awp", true, true, true, 100.0, true);
        let export_rects: Vec<(egui::Rect, Color32)> = export
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(r) => Some((r.rect, r.fill)),
                _ => None,
            })
            .collect();
        assert_eq!(export_rects, main_rects);
    }
}
