//! The few things every review screen is drawn with: glass, text, icons and buttons.
//!
//! Everything is placed by hand on one canvas, because the panels float over the picture and
//! line up with it instead of flowing one after another.

use super::theme::{self, Line, Type, white};
use eframe::egui;
use egui::emath::GuiRounding;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, Mesh, Painter, Pos2, Rect, Response, Sense,
    Shape, Stroke, StrokeKind, TextureId, Vec2, pos2, vec2,
};

/// How strongly a panel covers the blurred picture behind it.
const GLASS: f32 = 0.76;
/// Panels over something that is not blurred have to cover it themselves.
const PLAIN: f32 = 0.94;
const TRANSITION_SECONDS: f32 = 0.14;
/// What is left of a row that is almost out of its list.
const LEAVING: f32 = 0.12;

/// The blurred copy of the window that panels show, and the window it is a copy of.
#[derive(Debug, Clone, Copy)]
pub struct Backdrop {
    pub image: Option<TextureId>,
    pub window: Rect,
}

pub struct Canvas<'a> {
    pub ui: &'a mut egui::Ui,
    pub backdrop: Backdrop,
}

pub fn radius(points: f32) -> CornerRadius {
    CornerRadius::same(points.round().clamp(0.0, 255.0) as u8)
}

/// Move `color` towards transparent.
pub fn fade(color: Color32, strength: f32) -> Color32 {
    color.gamma_multiply(strength.clamp(0.0, 1.0))
}

impl Canvas<'_> {
    pub fn painter(&self) -> &Painter {
        self.ui.painter()
    }

    pub fn id(&self, name: impl egui::AsIdSalt) -> Id {
        self.ui.scope_id().with(name)
    }

    /// A panel floating over the picture.
    pub fn glass(&self, rect: Rect, round: f32) {
        self.panel(rect, round, theme::PANEL, GLASS);
    }

    /// A panel over other panels.
    pub fn sheet(&self, rect: Rect, round: f32) {
        self.panel(rect, round, theme::SHEET, 0.92);
    }

    fn panel(&self, rect: Rect, round: f32, color: Color32, cover: f32) {
        let painter = self.painter();
        let rect = theme::snap(painter, rect);
        let corners = radius(round);
        // Blurring rounds the corners further; when they meet, the shadow gets visible seams.
        let blur = (rect.width().min(rect.height()) - 2.0 * round).min(60.0);
        if blur >= 6.0 {
            let shadow = egui::Shadow {
                offset: [0, (blur * 0.4) as i8],
                blur: blur as u8,
                spread: 0,
                color: Color32::from_black_alpha(86),
            };
            painter.add(shadow.as_shape(rect, corners));
        }
        let mut cover = cover;
        if let Some(image) = self.backdrop.image {
            let window = self.backdrop.window;
            let part = |p: Pos2| {
                pos2(
                    (p.x - window.left()) / window.width().max(1.0),
                    (p.y - window.top()) / window.height().max(1.0),
                )
            };
            let uv = Rect::from_min_max(part(rect.min), part(rect.max));
            painter.add(
                egui::epaint::RectShape::filled(rect, corners, Color32::WHITE)
                    .with_texture(image, uv),
            );
        } else {
            cover = cover.max(PLAIN);
            painter.rect_filled(rect, corners, fade(theme::BACKGROUND, 0.9));
        }
        painter.rect(
            rect,
            corners,
            fade(color, cover),
            Stroke::new(1.0, white(0.065)),
            StrokeKind::Inside,
        );
        // Light catches the upper edge.
        let y = rect.top() + 0.5;
        painter.line_segment(
            [pos2(rect.left() + round, y), pos2(rect.right() - round, y)],
            Stroke::new(1.0, white(0.07)),
        );
    }

    /// Something to press. The caller draws what is on it; this draws the ground under it.
    pub fn press(
        &mut self,
        name: impl egui::AsIdSalt,
        rect: Rect,
        round: f32,
        ground: Color32,
        label: &str,
    ) -> Response {
        let response = self.touch(name, rect, label);
        let over = self.over(&response);
        self.painter().rect_filled(rect, radius(round), ground);
        self.painter()
            .rect_filled(rect, radius(round), white(0.075 * over));
        response
    }

    /// Something to press that shows no ground of its own.
    pub fn touch(&mut self, name: impl egui::AsIdSalt, rect: Rect, label: &str) -> Response {
        let response = self
            .ui
            .interact(rect, self.ui.scope_id().with(name), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let enabled = self.ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        response
    }

    /// How far the pointer has settled on something, from 0 to 1.
    pub fn over(&self, response: &Response) -> f32 {
        let time = if self.ui.style().animation_time > 0.0 {
            TRANSITION_SECONDS
        } else {
            0.0
        };
        self.ui
            .ctx()
            .animate_bool_with_time(response.id.with("over"), response.hovered(), time)
    }

    pub fn icon_button(&mut self, icon: Icon, center: Pos2, size: f32, label: &str) -> Response {
        let rect = Rect::from_center_size(center, Vec2::splat(size));
        let response = self.press(
            (label, "icon"),
            rect,
            size * 0.3,
            Color32::TRANSPARENT,
            label,
        );
        let color = if response.hovered() {
            theme::TEXT
        } else {
            theme::second()
        };
        icon.paint(self.painter(), center, 18.0, color);
        response.on_hover_text(label)
    }

    /// The one button on a screen that matters most: white, with dark text.
    pub fn main_button(&mut self, rect: Rect, label: &str) -> Response {
        let response = self.touch((label, "main"), rect, label);
        let strength = 1.0 - 0.12 * self.over(&response);
        self.painter().rect_filled(
            rect,
            radius(rect.height() / 2.0),
            fade(theme::TEXT, strength),
        );
        put(
            self.painter(),
            rect.center(),
            Align2::CENTER_CENTER,
            Line::new(label, theme::text(13.5, theme::ON_WHITE).medium()),
        );
        response
    }

    /// A quiet button that only has words.
    pub fn quiet_button(&mut self, rect: Rect, label: &str) -> Response {
        let round = rect.height() / 2.0;
        let response = self.press((label, "quiet"), rect, round, Color32::TRANSPARENT, label);
        put(
            self.painter(),
            rect.center(),
            Align2::CENTER_CENTER,
            Line::new(label, theme::text(13.5, theme::second())),
        );
        response
    }

    /// Choices next to each other on one piece of glass. Returns the one that was pressed and
    /// the width of the group.
    pub fn choices(&mut self, name: &str, at: Pos2, items: &[Choice]) -> (Option<usize>, f32) {
        const PADDING: f32 = 3.0;
        const HEIGHT: f32 = 28.0;
        let galleys: Vec<_> = items.iter().map(|item| item.line(self.painter())).collect();
        let widths: Vec<f32> = items
            .iter()
            .zip(&galleys)
            .map(|(item, galley)| {
                let dot = if item.dot.is_some() { 14.0 } else { 0.0 };
                galley.size().x + dot + 22.0
            })
            .collect();
        let width = widths.iter().sum::<f32>() + 2.0 * PADDING;
        let group = Rect::from_min_size(at, vec2(width, HEIGHT + 2.0 * PADDING));
        self.glass(group, 11.0);
        let mut pressed = None;
        let mut x = at.x + PADDING;
        for (index, ((item, galley), width)) in items.iter().zip(galleys).zip(&widths).enumerate() {
            let rect = Rect::from_min_size(pos2(x, at.y + PADDING), vec2(*width, HEIGHT));
            x += width;
            let response = self.touch((name, index), rect, &item.label);
            let ground = if item.on {
                white(0.15)
            } else {
                white(0.05 * self.over(&response))
            };
            self.painter().rect_filled(rect, radius(8.0), ground);
            let mut left = rect.left() + 11.0;
            if let Some(dot) = item.dot {
                let color = fade(dot, if item.on { 1.0 } else { 0.4 });
                self.painter()
                    .circle_filled(pos2(left + 3.5, rect.center().y), 3.5, color);
                left += 14.0;
            }
            let y = rect.center().y - galley.size().y / 2.0;
            self.painter().galley(pos2(left, y), galley, theme::TEXT);
            if response.clicked() {
                pressed = Some(index);
            }
        }
        (pressed, width)
    }

    /// A key as it is written on a keyboard. Returns its width.
    pub fn key(&self, name: &str, right_center: Pos2) -> f32 {
        let galley =
            Line::new(name, theme::text(11.5, theme::second()).medium()).galley(self.painter());
        let width = (galley.size().x + 12.0).max(20.0);
        let rect = Rect::from_min_size(
            pos2(right_center.x - width, right_center.y - 10.0),
            vec2(width, 20.0),
        );
        self.painter().rect(
            rect,
            radius(6.0),
            white(0.08),
            Stroke::new(1.0, white(0.08)),
            StrokeKind::Inside,
        );
        let at = rect.center() - galley.size() / 2.0;
        self.painter().galley(at, galley, theme::TEXT);
        width
    }

    /// A list that scrolls when it is longer than `rect`.
    pub fn scroll(&mut self, name: &str, rect: Rect, show: impl FnOnce(&mut Canvas<'_>)) {
        let backdrop = self.backdrop;
        let builder = egui::UiBuilder::new()
            .id_salt(name)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min));
        self.ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            egui::ScrollArea::vertical()
                .id_salt(name)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    show(&mut Canvas { ui, backdrop });
                });
        });
    }

    /// The next row of a list inside [`Self::scroll`]. It is fainter the more of it is cut
    /// off, which shows that the list goes on.
    pub fn row(&mut self, height: f32) -> Rect {
        let width = self.ui.available_width();
        let (rect, _) = self
            .ui
            .allocate_exact_size(vec2(width, height), Sense::hover());
        let shown = rect.intersect(self.ui.clip_rect()).height() / height.max(1.0);
        self.ui
            .set_opacity(egui::lerp(LEAVING..=1.0, shown.clamp(0.0, 1.0)));
        rect
    }
}

pub struct Choice {
    pub label: String,
    pub on: bool,
    pub dot: Option<Color32>,
}

impl Choice {
    pub fn new(label: impl Into<String>, on: bool) -> Self {
        Self {
            label: label.into(),
            on,
            dot: None,
        }
    }

    pub fn dot(self, color: Color32) -> Self {
        Self {
            dot: Some(color),
            ..self
        }
    }

    fn line(&self, painter: &Painter) -> std::sync::Arc<egui::Galley> {
        let color = if self.on {
            theme::TEXT
        } else {
            theme::second()
        };
        Line::new(&self.label, theme::text(13.0, color)).galley(painter)
    }
}

/// Draw a line of text against a point. Returns where it is.
pub fn put(painter: &Painter, at: Pos2, anchor: Align2, line: Line) -> Rect {
    let galley = line.galley(painter);
    let rect = anchor.anchor_size(at, galley.size());
    painter.galley(rect.min, galley, theme::TEXT);
    rect
}

/// Draw differently sized pieces on one baseline, each after a gap. Returns the right end.
pub fn on_baseline(painter: &Painter, at: Pos2, pieces: &[(f32, &str, Type)]) -> f32 {
    let mut x = at.x;
    for (gap, words, kind) in pieces.iter().filter(|(_, words, _)| !words.is_empty()) {
        x += gap;
        let galley = Line::new(words, *kind).galley(painter);
        let top = at.y - baseline(&galley);
        let width = galley.size().x;
        painter.galley(pos2(x, top), galley, theme::TEXT);
        x += width;
    }
    x
}

/// Width of what [`on_baseline`] would draw.
pub fn baseline_width(painter: &Painter, pieces: &[(f32, &str, Type)]) -> f32 {
    pieces
        .iter()
        .filter(|(_, words, _)| !words.is_empty())
        .map(|(gap, words, kind)| gap + Line::new(words, *kind).galley(painter).size().x)
        .sum()
}

fn baseline(galley: &egui::Galley) -> f32 {
    galley.rows.first().map_or(0.0, |row| {
        row.pos.y + row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y)
    })
}

/// Darken a picture from `top` to `bottom` through the given parts and strengths.
pub fn shade(painter: &Painter, rect: Rect, stops: &[(f32, f32)]) {
    shade_in(painter, rect, Color32::from_rgb(9, 9, 10), stops);
}

pub fn shade_in(painter: &Painter, rect: Rect, color: Color32, stops: &[(f32, f32)]) {
    let mut mesh = Mesh::default();
    for (part, strength) in stops {
        let y = rect.top() + rect.height() * part;
        let color = fade(color, *strength);
        mesh.colored_vertex(pos2(rect.left(), y), color);
        mesh.colored_vertex(pos2(rect.right(), y), color);
    }
    for band in 0..stops.len().saturating_sub(1) as u32 {
        let first = band * 2;
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 2, first + 3);
    }
    painter.add(Shape::mesh(mesh));
}

/// Darken a picture with round lower corners towards its bottom.
pub fn shade_foot(painter: &Painter, rect: Rect, round: f32, strength: f32) {
    const STEPS: u8 = 8;
    // Pictures end on whole pixels.
    let rect = rect.round_to_pixels(painter.pixels_per_point());
    let mut mesh = Mesh::default();
    let mut row = |y: f32, inset: f32| {
        let part = (y - rect.top()) / rect.height().max(1.0);
        let color = fade(Color32::from_rgb(9, 9, 10), strength * part);
        mesh.colored_vertex(pos2(rect.left() + inset, y), color);
        mesh.colored_vertex(pos2(rect.right() - inset, y), color);
    };
    row(rect.top(), 0.0);
    for step in 0..=STEPS {
        let angle = f32::from(step) / f32::from(STEPS) * std::f32::consts::FRAC_PI_2;
        let y = rect.bottom() - round * (1.0 - angle.sin());
        row(y, round * (1.0 - angle.cos()));
    }
    for band in 0..=u32::from(STEPS) {
        let first = band * 2;
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 2, first + 3);
    }
    painter.add(Shape::mesh(mesh));
}

pub fn dashed(painter: &Painter, from: Pos2, to: Pos2, stroke: Stroke) {
    painter.extend(Shape::dashed_line(&[from, to], stroke, 2.0, 5.0));
}

/// Line drawings on an 18 by 18 grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Back,
    Forward,
    Frame,
    Fullscreen,
    ExitFullscreen,
    Keyboard,
    Sliders,
    Replay,
    Previous,
    Next,
    Play,
    Pause,
    Pen,
    Cross,
    Save,
}

enum Stroked {
    Line(&'static [[f32; 2]]),
    /// Centre, radius, and where the arc starts and ends in turns, clockwise from the right.
    Arc([f32; 2], f32, f32, f32),
    Solid(&'static [[f32; 2]]),
}

impl Icon {
    fn parts(self) -> &'static [Stroked] {
        use Stroked::{Arc, Line, Solid};
        match self {
            Self::Back => &[Line(&[[11.0, 4.0], [6.0, 9.0], [11.0, 14.0]])],
            Self::Forward => &[Line(&[[7.0, 4.0], [12.0, 9.0], [7.0, 14.0]])],
            Self::Frame => &[
                Line(&[[3.0, 6.5], [3.0, 3.0], [6.5, 3.0]]),
                Line(&[[11.5, 3.0], [15.0, 3.0], [15.0, 6.5]]),
                Line(&[[15.0, 11.5], [15.0, 15.0], [11.5, 15.0]]),
                Line(&[[6.5, 15.0], [3.0, 15.0], [3.0, 11.5]]),
            ],
            Self::Fullscreen => &[
                Line(&[[10.5, 3.5], [14.5, 3.5], [14.5, 7.5]]),
                Line(&[[14.5, 3.5], [10.0, 8.0]]),
                Line(&[[7.5, 14.5], [3.5, 14.5], [3.5, 10.5]]),
                Line(&[[3.5, 14.5], [8.0, 10.0]]),
            ],
            Self::ExitFullscreen => &[
                Line(&[[10.0, 4.0], [10.0, 8.0], [14.0, 8.0]]),
                Line(&[[10.0, 8.0], [14.5, 3.5]]),
                Line(&[[8.0, 14.0], [8.0, 10.0], [4.0, 10.0]]),
                Line(&[[8.0, 10.0], [3.5, 14.5]]),
            ],
            Self::Keyboard => &[
                Line(&[
                    [3.5, 4.5],
                    [14.5, 4.5],
                    [16.0, 6.0],
                    [16.0, 12.0],
                    [14.5, 13.5],
                    [3.5, 13.5],
                    [2.0, 12.0],
                    [2.0, 6.0],
                    [3.5, 4.5],
                ]),
                Line(&[[4.7, 7.5], [5.3, 7.5]]),
                Line(&[[7.7, 7.5], [8.3, 7.5]]),
                Line(&[[10.7, 7.5], [11.3, 7.5]]),
                Line(&[[13.0, 7.5], [13.6, 7.5]]),
                Line(&[[6.0, 10.7], [12.0, 10.7]]),
            ],
            Self::Sliders => &[
                Line(&[[2.5, 5.5], [8.5, 5.5]]),
                Line(&[[12.5, 5.5], [15.5, 5.5]]),
                Line(&[[2.5, 12.5], [5.5, 12.5]]),
                Line(&[[9.5, 12.5], [15.5, 12.5]]),
                Arc([10.5, 5.5], 2.0, 0.0, 1.0),
                Arc([7.5, 12.5], 2.0, 0.0, 1.0),
            ],
            Self::Replay => &[
                Arc([9.0, 9.0], 5.5, -0.35, 0.5),
                Line(&[[5.5, 2.5], [5.5, 5.2], [8.2, 5.2]]),
            ],
            Self::Previous => &[
                Line(&[[4.5, 4.0], [4.5, 14.0]]),
                Line(&[[13.5, 4.2], [13.5, 13.8], [7.0, 9.0], [13.5, 4.2]]),
            ],
            Self::Next => &[
                Line(&[[13.5, 4.0], [13.5, 14.0]]),
                Line(&[[4.5, 4.2], [4.5, 13.8], [11.0, 9.0], [4.5, 4.2]]),
            ],
            Self::Play => &[Solid(&[[5.8, 3.4], [14.6, 9.0], [5.8, 14.6]])],
            Self::Pause => &[
                Solid(&[[4.8, 3.6], [7.7, 3.6], [7.7, 14.4], [4.8, 14.4]]),
                Solid(&[[10.3, 3.6], [13.2, 3.6], [13.2, 14.4], [10.3, 14.4]]),
            ],
            Self::Pen => &[
                Line(&[[10.8, 4.2], [13.8, 7.2]]),
                Line(&[
                    [3.5, 14.5],
                    [4.3, 11.0],
                    [12.0, 3.3],
                    [13.0, 3.0],
                    [14.8, 4.6],
                    [14.7, 6.0],
                    [7.0, 13.7],
                    [3.5, 14.5],
                ]),
            ],
            Self::Cross => &[
                Line(&[[5.0, 5.0], [13.0, 13.0]]),
                Line(&[[13.0, 5.0], [5.0, 13.0]]),
            ],
            Self::Save => &[
                Line(&[[9.0, 2.8], [9.0, 11.2]]),
                Line(&[[5.6, 8.0], [9.0, 11.4], [12.4, 8.0]]),
                Line(&[[3.0, 12.2], [3.0, 15.0], [15.0, 15.0], [15.0, 12.2]]),
            ],
        }
    }

    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let scale = size / 18.0;
        let place = |[x, y]: [f32; 2]| center + vec2(x - 9.0, y - 9.0) * scale;
        let stroke = Stroke::new(1.5 * scale.max(0.9), color);
        for part in self.parts() {
            match part {
                Stroked::Line(points) => {
                    let points = points.iter().copied().map(place).collect();
                    painter.add(Shape::line(points, stroke));
                }
                Stroked::Arc(middle, reach, from, to) => {
                    painter.add(Shape::line(
                        arc(place(*middle), reach * scale, *from, *to),
                        stroke,
                    ));
                }
                Stroked::Solid(points) => {
                    let points = points.iter().copied().map(place).collect();
                    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
                }
            }
        }
    }
}

/// Points along an arc; turns run clockwise from the right.
pub fn arc(center: Pos2, reach: f32, from: f32, to: f32) -> Vec<Pos2> {
    let steps = ((to - from).abs() * 48.0).ceil().max(2.0) as usize;
    (0..=steps)
        .map(|step| {
            let turn = from + (to - from) * step as f32 / steps as f32;
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            center + vec2(cos, sin) * reach
        })
        .collect()
}
