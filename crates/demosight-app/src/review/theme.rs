//! Colours, type and scale of the review screens.
//!
//! The interface itself has no colour. The two team colours mark names, dots and thin lines,
//! red marks deaths and the bomb, green marks notes.

use demosight_domain::Team;
use eframe::egui;
use egui::epaint::text::VariationCoords;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, Rect, Vec2};
use std::sync::Arc;

pub const BACKGROUND: Color32 = Color32::from_rgb(11, 11, 12);
/// Light at the top of a page that has no picture behind it.
pub const DUSK: Color32 = Color32::from_rgb(46, 47, 52);
pub const TEXT: Color32 = Color32::from_rgb(245, 244, 242);
/// Text on a white button.
pub const ON_WHITE: Color32 = Color32::from_rgb(16, 16, 18);
pub const T: Color32 = Color32::from_rgb(237, 180, 88);
pub const CT: Color32 = Color32::from_rgb(125, 180, 245);
pub const RED: Color32 = Color32::from_rgb(240, 118, 106);
pub const RED_TEXT: Color32 = Color32::from_rgb(245, 140, 128);
pub const NOTE: Color32 = Color32::from_rgb(165, 220, 194);
pub const PANEL: Color32 = Color32::from_rgb(17, 17, 19);
/// Panels that lie on top of others.
pub const SHEET: Color32 = Color32::from_rgb(22, 22, 25);

/// Health at which a player is one hit from dying to most weapons.
pub const LOW_HEALTH: i32 = 30;

const DESIGN_SIZE: Vec2 = Vec2::new(1760.0, 1000.0);
const LARGEST_SCALE: f32 = 1.3;

/// The usual text colour at a part of its strength: 0.74 for secondary text, 0.58 for hints.
pub fn ink(strength: f32) -> Color32 {
    TEXT.gamma_multiply(strength)
}

pub fn second() -> Color32 {
    ink(0.74)
}

pub fn third() -> Color32 {
    ink(0.58)
}

pub fn white(strength: f32) -> Color32 {
    Color32::from_white_alpha((strength.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub fn side_color(side: Team) -> Color32 {
    match side {
        Team::Terrorist => T,
        Team::CounterTerrorist => CT,
        _ => second(),
    }
}

pub fn health_color(health: i32) -> Color32 {
    if health <= LOW_HEALTH { RED_TEXT } else { TEXT }
}

/// How much larger than designed the interface is drawn in a window of this many points.
pub fn scale_for(window: Vec2) -> f32 {
    (window.x / DESIGN_SIZE.x)
        .min(window.y / DESIGN_SIZE.y)
        .clamp(1.0, LARGEST_SCALE)
}

const UI: &str = "otto";
const FIGURES: &str = "otto figures";

/// Install the fonts of the review screens for everything the program draws.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, data: FontData| {
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
    };
    add(
        "geist",
        FontData::from_static(include_bytes!("../../assets/fonts/Geist-UI.ttf")),
    );
    // Digits as wide as their shape, for scores that do not change while one watches.
    add(
        "geist proportional",
        FontData::from_static(include_bytes!(
            "../../assets/fonts/Geist-UI-Proportional.ttf"
        )),
    );
    add(
        "noto",
        FontData::from_static(include_bytes!("../../assets/fonts/NotoSansSC-UI.ttf")),
    );
    // Player names can hold characters that the built-in fonts leave out.
    let mut system = Vec::new();
    for (name, path) in [
        ("yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("symbols", r"C:\Windows\Fonts\seguisym.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            add(name, FontData::from_owned(bytes));
            system.push(name.to_owned());
        }
    }
    let defaults = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let family = |first: &str| -> Vec<String> {
        [first, "noto"]
            .into_iter()
            .map(str::to_owned)
            .chain(system.iter().cloned())
            .chain(defaults.iter().cloned())
            .collect()
    };
    let (ui, figures) = (family("geist"), family("geist proportional"));
    fonts
        .families
        .insert(FontFamily::Name(UI.into()), ui.clone());
    fonts
        .families
        .insert(FontFamily::Name(FIGURES.into()), figures);
    fonts.families.insert(FontFamily::Proportional, ui);
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.push("noto".to_owned());
        mono.extend(system);
    }
    ctx.set_fonts(fonts);
}

/// Colours of the few standard widgets the review screens use: tooltips, text fields, sliders.
pub fn install_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
    ctx.all_styles_mut(|style| {
        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = SHEET;
        visuals.extreme_bg_color = Color32::from_rgb(30, 30, 33);
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = white(0.22);
        visuals.selection.stroke = egui::Stroke::new(1.0, TEXT);
        visuals.window_stroke = egui::Stroke::new(1.0, white(0.08));
        visuals.menu_corner_radius = egui::CornerRadius::same(10);
        visuals.window_corner_radius = egui::CornerRadius::same(16);
        visuals.popup_shadow = egui::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            widget.bg_fill = white(0.16);
            widget.weak_bg_fill = white(0.09);
            widget.bg_stroke = egui::Stroke::NONE;
            widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
            widget.corner_radius = egui::CornerRadius::same(8);
            widget.expansion = 0.0;
        }
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.35;
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        // Lists draw their own, in the color of the panels.
        style.spacing.scroll.fade.strength = 0.0;
        for (kind, size) in [
            (egui::TextStyle::Body, 13.5),
            (egui::TextStyle::Button, 13.5),
            (egui::TextStyle::Small, 12.0),
        ] {
            style
                .text_styles
                .insert(kind, FontId::new(size, FontFamily::Proportional));
        }
    });
}

/// How a piece of text is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    pub size: f32,
    pub weight: f32,
    pub color: Color32,
    /// Extra space between letters, as a part of the size.
    pub tracking: f32,
    /// Digits as wide as their shape instead of all equally wide.
    pub figures: bool,
}

pub fn text(size: f32, color: Color32) -> Type {
    Type {
        size,
        weight: 400.0,
        color,
        tracking: 0.0,
        figures: false,
    }
}

impl Type {
    pub fn weight(self, weight: f32) -> Self {
        Self { weight, ..self }
    }

    pub fn medium(self) -> Self {
        self.weight(500.0)
    }

    pub fn light(self) -> Self {
        self.weight(300.0)
    }

    pub fn tracking(self, tracking: f32) -> Self {
        Self { tracking, ..self }
    }

    pub fn figures(self) -> Self {
        Self {
            figures: true,
            ..self
        }
    }

    pub fn font(self) -> FontId {
        let family = if self.figures { FIGURES } else { UI };
        FontId::new(self.size, FontFamily::Name(family.into()))
    }

    pub fn format(self) -> TextFormat {
        TextFormat {
            font_id: self.font(),
            color: self.color,
            extra_letter_spacing: self.tracking * self.size,
            coords: VariationCoords::new([(b"wght", self.weight)]),
            // Smaller pieces of a line stand on the same baseline as the larger ones.
            valign: egui::Align::BOTTOM,
            ..Default::default()
        }
    }
}

/// One line of text made of differently set pieces.
#[derive(Debug, Clone, Default)]
pub struct Line {
    job: LayoutJob,
    gap: f32,
}

impl Line {
    pub fn new(words: &str, kind: Type) -> Self {
        Self::default().then(words, kind)
    }

    pub fn then(mut self, words: &str, kind: Type) -> Self {
        if !words.is_empty() {
            self.job
                .append(words, std::mem::take(&mut self.gap), kind.format());
        }
        self
    }

    /// Space before the next piece.
    pub fn gap(mut self, points: f32) -> Self {
        self.gap += points;
        self
    }

    /// Cut the line with an ellipsis when it is wider than this.
    pub fn within(mut self, width: f32) -> Self {
        self.job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
        self
    }

    /// Let the text run over several lines of this width.
    pub fn wrapped(mut self, width: f32, line_height: f32) -> Self {
        self.job.wrap = TextWrapping::wrap_at_width(width.max(1.0));
        for section in &mut self.job.sections {
            section.format.line_height = Some(line_height);
        }
        self
    }

    pub fn galley(self, painter: &egui::Painter) -> Arc<egui::Galley> {
        painter.layout_job(self.job)
    }
}

/// `rect` moved so that text of any font height sits on whole pixels.
pub fn snap(painter: &egui::Painter, rect: Rect) -> Rect {
    use egui::emath::GuiRounding;
    rect.round_to_pixels(painter.pixels_per_point())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn the_interface_grows_with_large_windows_only() {
        assert_eq!(scale_for(Vec2::new(1280.0, 720.0)), 1.0);
        assert_eq!(scale_for(Vec2::new(1760.0, 1000.0)), 1.0);
        assert!((scale_for(Vec2::new(2112.0, 1200.0)) - 1.2).abs() < 1e-4);
        assert_eq!(scale_for(Vec2::new(3840.0, 2160.0)), LARGEST_SCALE);
        // A wide but low window has no room for larger panels.
        assert_eq!(scale_for(Vec2::new(3440.0, 900.0)), 1.0);
    }

    #[test]
    fn the_fonts_hold_the_characters_the_screens_use() {
        // Everything these files say, on any computer, without the fonts of Windows.
        let sources = [
            include_str!("dock.rs"),
            include_str!("export.rs"),
            include_str!("history.rs"),
            include_str!("history_page.rs"),
            include_str!("library.rs"),
            include_str!("map.rs"),
            include_str!("notes.rs"),
            include_str!("options.rs"),
            include_str!("overlays.rs"),
            include_str!("panel.rs"),
            include_str!("places.rs"),
            include_str!("radar.rs"),
            include_str!("screen.rs"),
            include_str!("sight.rs"),
            include_str!("stage.rs"),
            include_str!("state.rs"),
            include_str!("summary.rs"),
            include_str!("utility.rs"),
            include_str!("../demo_library.rs"),
            include_str!("../errors.rs"),
            include_str!("../loading.rs"),
            include_str!("../notes.rs"),
            include_str!("../../../demosight-review/src/data.rs"),
            include_str!("../../../demosight-review/src/names.rs"),
        ];
        let used: BTreeSet<char> = sources
            .iter()
            .flat_map(|source| source.chars())
            .filter(|c| !c.is_control())
            .collect();
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let mut missing = String::new();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.ctx().fonts_mut(|fonts| {
                let font = text(14.0, TEXT).font();
                missing = used
                    .iter()
                    .filter(|c| !fonts.has_glyph(&font, **c))
                    .collect();
            });
        });
        output.textures_delta.clear();
        assert_eq!(missing, "");
    }
}
