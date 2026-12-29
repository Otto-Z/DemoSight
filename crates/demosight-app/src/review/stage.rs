//! What lies behind the panels: the 3D pictures, or the large map.

use super::data::{ReviewMatch, ReviewRound};
use super::map::{self, Scene};
use super::paint::{Canvas, radius, shade};
use super::radar::{Level, MapView, RadarArt};
use super::screen::{Frame, hint};
use super::state::{MapZoom, Tab, View};
use super::theme::{self, white};
use crate::app::DemoSightApp;
use crate::five_view::{main_view_target_size, small_view_target_size};
use demosight_assets::{RadarFloor, radar_floor_at};
use demosight_demo::tickstore::PlayerTickState;
use demosight_domain::{PlayerId, ViewAngles};
use demosight_render3d::{Backdrop, BackdropPicture, BackdropShade, CameraMode, Lens};
use demosight_render3d::{FIVE_VIEW_COUNT, ViewQuality};
use eframe::{egui, wgpu};
use egui::{Color32, CursorIcon, Pos2, Rect, Sense, TextureId, pos2, vec2};
use std::time::{Duration, Instant};

/// The picture is drawn a little smaller than the window it fills, because panels cover its
/// edges; two pictures side by side need it more.
const ONE_SCALE: f32 = 0.92;
const PAIR_SCALE: f32 = 0.8;
const TOP_SHADE: f32 = 150.0;
const BOTTOM_SHADE: f32 = 480.0;
const BLUR: f32 = 30.0;
const TILE_GAP: f32 = 10.0;
/// One step of the mouse wheel moves the free camera this far.
const WHEEL_STEP: f32 = 70.0;
const LARGEST_ZOOM: f32 = 6.0;
/// A dead player is shown standing where they were this long before the kill.
const BEFORE_DEATH_TICKS: i32 = 6;

/// One 3D picture and the part of the window it fills.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Picture {
    viewport: usize,
    place: Rect,
    /// Where in the window its middle is, which is where the player aims.
    aim: Pos2,
    scale: f32,
    player: Option<usize>,
}

impl Picture {
    /// How the picture has to be moved and scaled for its middle to lie at `aim`.
    fn lens(&self) -> Lens {
        let part = (self.aim - self.place.min) / self.place.size();
        Lens {
            shift: [2.0 * part.x - 1.0, 1.0 - 2.0 * part.y],
            scale: self.scale,
        }
    }
}

fn pictures(f: &Frame<'_>, pair: Option<[usize; 2]>, single: usize, five: bool) -> Vec<Picture> {
    let window = f.layout.window;
    let aim = f.layout.area.center();
    if let Some([left, right]) = pair {
        let split = aim.x;
        let half = split - window.left();
        return vec![
            Picture {
                viewport: 0,
                place: Rect::from_min_max(window.min, pos2(split, window.bottom())),
                aim: pos2(window.left() + half / 2.0, aim.y),
                scale: PAIR_SCALE,
                player: Some(left),
            },
            Picture {
                viewport: 1,
                place: Rect::from_min_max(pos2(split, window.top()), window.max),
                aim: pos2(split + half / 2.0, aim.y),
                scale: PAIR_SCALE,
                player: Some(right),
            },
        ];
    }
    let mut out = vec![Picture {
        viewport: 0,
        place: window,
        aim,
        scale: ONE_SCALE,
        player: Some(single),
    }];
    if five {
        out.extend(
            tiles(f.layout.side)
                .into_iter()
                .enumerate()
                .map(|(index, place)| Picture {
                    viewport: index + 1,
                    place,
                    aim: place.center(),
                    scale: 1.0,
                    player: None,
                }),
        );
    }
    out
}

/// Where the four teammates are shown in the right column.
pub fn tiles(side: Rect) -> [Rect; FIVE_VIEW_COUNT - 1] {
    let height = (side.height() - 3.0 * TILE_GAP) / 4.0;
    std::array::from_fn(|index| {
        let top = side.top() + index as f32 * (height + TILE_GAP);
        Rect::from_min_size(pos2(side.left(), top), vec2(side.width(), height))
    })
}

impl DemoSightApp {
    pub fn draw_stage(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let flat = match self.review.tab {
            Tab::Watch => self.review.view == View::Map && self.review.replay.is_none(),
            Tab::Utility => true,
            Tab::Summary => false,
        };
        if flat {
            self.draw_large_map(c, f);
            return;
        }
        let watching = self.review.tab == Tab::Watch;
        let pair = self
            .review
            .replay
            .as_ref()
            .filter(|_| self.review.side_by_side())
            .map(|replay| [replay.victim, replay.killer]);
        let five = self.review.picture_count() == FIVE_VIEW_COUNT;
        let pictures = pictures(f, pair, self.review.watched(), five);
        if watching {
            self.steer_camera(c, pictures[0].place);
        }
        if !self.render_pictures(c.ui.ctx(), &pictures, watching) {
            let words = "这台电脑的显卡不支持 3D 画面，大地图仍然可以用";
            hint(c, f.layout.area.center() - vec2(170.0, 0.0), words);
            return;
        }
        for picture in &pictures {
            let round = if picture.place == f.layout.window || pair.is_some() {
                0.0
            } else {
                14.0
            };
            if let Some(image) = self.viewport_textures[picture.viewport] {
                paint_image(c, image, picture.place, round);
            }
            let white_part = self.whiteness(f, picture);
            if white_part > 0.001 {
                c.painter()
                    .rect_filled(picture.place, radius(round), white(white_part));
            }
        }
        if !watching {
            let ground = [(0.0, 0.86), (0.4, 0.93), (1.0, 0.97)];
            shade(c.painter(), f.layout.window, &ground);
            return;
        }
        if pair.is_some() {
            let x = pictures[0].place.right();
            // The clock at the top stands in the middle too.
            let below = f.layout.area.top()..=f.layout.window.bottom();
            let line = Rect::from_x_y_ranges(x - 1.0..=x + 1.0, below);
            c.painter().rect_filled(line, 0.0, theme::BACKGROUND);
        }
        if self.review.panels {
            c.backdrop.image = self.blur_behind(c.ui.ctx(), f, &pictures);
            let window = f.layout.window;
            let top = Rect::from_min_size(window.min, vec2(window.width(), TOP_SHADE));
            shade(c.painter(), top, &[(0.0, 0.74), (0.45, 0.44), (1.0, 0.0)]);
            let bottom = Rect::from_min_max(
                pos2(window.left(), window.bottom() - BOTTOM_SHADE),
                window.max,
            );
            let stops = [(0.0, 0.0), (0.38, 0.4), (0.62, 0.66), (1.0, 0.82)];
            shade(c.painter(), bottom, &stops);
        }
        if self.map.is_some() {
            self.draw_crosshairs(c, f, &pictures);
        } else {
            let words = if self.loading_map {
                "正在载入 3D 地图"
            } else {
                "没有找到这张地图的 3D 模型，请在设置里检查 CS2 的位置"
            };
            let width = super::screen::width_of(c, words, theme::text(13.0, theme::TEXT));
            hint(c, f.layout.area.center() - vec2(width / 2.0, 0.0), words);
        }
    }

    /// Turn, move and zoom the camera with the mouse where no panel is in the way.
    fn steer_camera(&mut self, c: &mut Canvas<'_>, place: Rect) {
        let id = c.id("stage");
        let response = c.ui.interact(place, id, Sense::drag());
        let covered = self.review.help
            || self.review.settings.is_some()
            || self.review.export.open
            || self.review.draft.is_some();
        if covered {
            return;
        }
        let Some(renderer) = self.render3d.as_mut() else {
            return;
        };
        let camera = &mut renderer.camera;
        let mode = camera.mode;
        if mode == CameraMode::FirstPerson {
            return;
        }
        let response = response.on_hover_cursor(CursorIcon::Grab);
        let typing = c.ui.ctx().egui_wants_keyboard_input();
        if response.dragged() {
            let delta = response.drag_delta() * c.ui.ctx().zoom_factor();
            camera.orbit(delta.x, delta.y);
        }
        if !response.hovered() {
            return;
        }
        let (scroll, keys, fast) = c.ui.input(|input| {
            let axis = |more, less| {
                f32::from(i8::from(input.key_down(more)) - i8::from(input.key_down(less)))
            };
            (
                input.smooth_scroll_delta.y,
                [
                    axis(egui::Key::W, egui::Key::S),
                    axis(egui::Key::D, egui::Key::A),
                    axis(egui::Key::E, egui::Key::Q),
                ],
                input.modifiers.shift,
            )
        });
        if mode == CameraMode::Follow {
            if scroll != 0.0 {
                camera.zoom(1.0 - scroll * 0.0012);
            }
            return;
        }
        if scroll != 0.0 {
            // A wheel notch is 40 to 50 points.
            let way = ViewAngles::new(camera.free.pitch_deg, camera.free.yaw_deg).forward();
            let far = scroll / 45.0 * WHEEL_STEP;
            camera.free.position =
                camera
                    .free
                    .position
                    .offset(way[0] * far, way[1] * far, way[2] * far);
        }
        if !typing {
            camera.move_free(self.camera_last_dt, keys[0], keys[1], keys[2], fast);
        }
    }

    /// Render the pictures that need it. Returns false when there is no 3D renderer.
    fn render_pictures(&mut self, ctx: &egui::Context, pictures: &[Picture], live: bool) -> bool {
        let pixels = ctx.pixels_per_point();
        let half = self.render_settings.small_view_half_resolution;
        let small = self.render_settings.small_view_quality();
        let second = ViewQuality::full(self.render_settings.msaa_4x);
        let interval = small
            .max_fps
            .map(|fps| Duration::from_secs_f64(1.0 / f64::from(fps)));
        let (stretch, recoil) = (
            self.camera_settings.stretch_4_3,
            self.camera_settings.apply_recoil,
        );
        let Some(renderer) = self.render3d.as_mut() else {
            return false;
        };
        renderer.stretch_4_3 = stretch;
        let mut resized = [false; FIVE_VIEW_COUNT];
        // Teammates' pictures may be drawn less often than the main one.
        let tiled = pictures.len() == FIVE_VIEW_COUNT;
        for picture in pictures {
            let index = picture.viewport;
            let size = if tiled && index > 0 {
                renderer.set_viewport_quality(index, small);
                small_view_target_size(picture.place, pixels, half)
            } else {
                if index > 0 {
                    renderer.set_viewport_quality(index, second);
                }
                main_view_target_size(picture.place, pixels)
            };
            resized[index] = renderer.viewport_size(index) != Some(size);
            renderer.resize_viewport(index, size);
            let camera = if index == 0 {
                Some(&mut renderer.camera)
            } else {
                renderer.viewport_camera_mut(index)
            };
            if let Some(camera) = camera {
                camera.apply_recoil = recoil;
                camera.lens = picture.lens();
            }
        }
        self.viewport_size = renderer.viewport_size(0).unwrap_or(renderer.size);
        if live || resized.contains(&true) || self.viewport_textures[0].is_none() {
            let now = Instant::now();
            let due = !tiled
                || resized.contains(&true)
                || interval.is_none_or(|interval| {
                    self.five_view_last_small_render[1]
                        .is_none_or(|last| now.duration_since(last) >= interval)
                });
            if due {
                renderer.render_first(pictures.len());
                self.five_view_last_small_render[1] = Some(now);
            } else {
                renderer.render();
            }
        }
        for picture in pictures {
            let index = picture.viewport;
            if resized[index] || self.viewport_textures[index].is_none() {
                self.reregister_viewport_texture(index);
            }
        }
        true
    }

    /// How much of a picture is covered by a flash.
    fn whiteness(&self, f: &Frame<'_>, picture: &Picture) -> f32 {
        let player = match picture.player {
            Some(player) => Some(player),
            None => self.five_view.plan.slots[picture.viewport]
                .player
                .as_ref()
                .and_then(|id| f.game.player_of(id)),
        };
        let through_their_eyes = self.camera_mode == CameraMode::FirstPerson;
        let opacity = self.hud_settings.flash_opacity();
        player
            .filter(|player| through_their_eyes && f.figure(*player).is_some_and(|f| f.alive))
            .map_or(0.0, |player| f.game.blind_at(player, f.tick) * opacity)
    }

    fn blur_behind(
        &mut self,
        ctx: &egui::Context,
        f: &Frame<'_>,
        pictures: &[Picture],
    ) -> Option<TextureId> {
        let state = self.wgpu_state.as_ref()?;
        let renderer = self.render3d.as_ref()?;
        let pixels = ctx.pixels_per_point();
        let window = f.layout.window;
        let size = [window.width(), window.height()].map(|side| (side * pixels).round() as u32);
        let shown: Vec<_> = pictures
            .iter()
            .filter_map(|picture| {
                let place = picture.place.translate(-window.min.to_vec2());
                Some(BackdropPicture {
                    view: renderer.viewport_texture_view(picture.viewport)?,
                    place: [
                        place.left() * pixels,
                        place.top() * pixels,
                        place.width() * pixels,
                        place.height() * pixels,
                    ],
                    white: self.whiteness(f, picture),
                })
            })
            .collect();
        let bands = BackdropShade {
            top: TOP_SHADE * pixels,
            bottom: BOTTOM_SHADE * pixels,
        };
        let backdrop = self
            .review
            .backdrop
            .get_or_insert_with(|| Backdrop::new(&state.device, &state.queue));
        let renewed = backdrop.draw(size, &shown, bands, BLUR * pixels);
        if renewed || self.review.backdrop_image.is_none() {
            let mut painter = state.renderer.write();
            if let Some(old) = self.review.backdrop_image.take() {
                painter.free_texture(&old);
            }
            let view = backdrop.view()?;
            let id = painter.register_native_texture(&state.device, view, wgpu::FilterMode::Linear);
            self.review.backdrop_image = Some(id);
        }
        self.review.backdrop_image
    }

    fn draw_crosshairs(&mut self, c: &Canvas<'_>, f: &Frame<'_>, pictures: &[Picture]) {
        if self.camera_mode != CameraMode::FirstPerson {
            return;
        }
        for picture in pictures {
            let player = match picture.player {
                Some(player) => Some(player),
                None => self.five_view.plan.slots[picture.viewport]
                    .player
                    .as_ref()
                    .and_then(|id| f.game.player_of(id)),
            };
            let Some(player) = player else {
                continue;
            };
            let Some(figure) = f.figure(player).filter(|figure| figure.alive) else {
                continue;
            };
            let id = &f.game.players[player].id;
            // A scoped sniper does not need the crosshair code: the scope belongs to the gun.
            let needs_code = !(figure.scoped
                && demosight_domain::classify_weapon(
                    figure.weapon_key.as_deref().unwrap_or_default(),
                ) == demosight_domain::WeaponCategory::Sniper);
            let own = self
                .demo
                .as_ref()
                .filter(|_| needs_code)
                .and_then(|demo| crate::hud_data::crosshair_of(&demo.doc, id, f.now()));
            let view = crate::sight::aim_view(
                figure.scoped,
                figure.weapon_key.as_deref(),
                own.as_ref().map(|crosshair| &crosshair.spec),
            );
            let painter = c.painter();
            match view {
                crate::sight::AimView::None => {}
                crate::sight::AimView::Crosshair => {
                    if self.hud_settings.crosshair_enabled {
                        let fallback = crate::sight::default_fallback_crosshair();
                        let spec = own.as_ref().map_or(&fallback, |crosshair| &crosshair.spec);
                        crate::hud::paint_crosshair_at(painter, picture.place, picture.aim, spec);
                    }
                }
                crate::sight::AimView::Sight(sight) => {
                    let blur = crate::sight::sniper_blur(
                        self.hud_settings.sniper_move_blur,
                        figure.speed_xy,
                    );
                    crate::sight::paint_sight_with_blur(
                        painter,
                        picture.place,
                        picture.aim,
                        sight,
                        blur,
                    );
                }
            }
        }
    }

    // ---- the large map ----

    pub fn recolor_radar(&mut self, ctx: &egui::Context) {
        let Some(map) = &self.map else {
            self.review.radar = None;
            return;
        };
        if self.review.radar.is_none()
            && let Some(radar) = &map.scene.radar
        {
            self.review.radar = RadarArt::new(ctx, radar, &map.scene.radar_floors);
        }
    }

    /// The floors of this map from the highest down; none when it has a single one.
    pub fn radar_floors(&self) -> &[RadarFloor] {
        self.map.as_ref().map_or(&[], |map| &map.scene.radar_floors)
    }

    /// The floor someone picked, or the one with what is being looked at.
    pub fn floor_shown(&self, f: &Frame<'_>) -> usize {
        let floors = self.radar_floors();
        if let Some(floor) = self.review.floor.filter(|floor| *floor < floors.len()) {
            return floor;
        }
        let thrown = self
            .review
            .throw
            .filter(|_| self.review.tab == Tab::Utility)
            .and_then(|throw| f.game.throws.get(throw))
            .map(|throw| throw.at);
        let standing = || f.figure(self.review.watched())?.position;
        thrown
            .or_else(standing)
            .map_or(0, |place| radar_floor_at(floors, place.z))
    }

    /// The players of a round, or what they threw, on the whole free area.
    fn draw_large_map(&mut self, c: &mut Canvas<'_>, f: &Frame<'_>) {
        let area = f.layout.area;
        let place = if self.review.panels {
            Rect::from_min_max(area.min + vec2(8.0, 44.0), area.max - vec2(8.0, 4.0))
        } else {
            area.shrink2(vec2(8.0, 20.0))
        };
        let id = c.id("large map");
        let response = c.ui.interact(f.layout.window, id, Sense::click_and_drag());
        let shown_floor = self.floor_shown(f);
        let Some(radar) = &self.review.radar else {
            let words = if self.loading_map {
                "正在载入地图"
            } else {
                "没有找到这张地图的俯视图，请在设置里检查 CS2 的位置"
            };
            hint(c, area.center() - vec2(120.0, 0.0), words);
            return;
        };
        let ground = radar.ground;
        let zoom = &mut self.review.zoom;
        let mut view = MapView::new(ground, place, zoom.scale, zoom.middle);
        if let Some(pointer) = response.hover_pos() {
            let scroll = c.ui.input(|input| input.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let scale = (zoom.scale * (scroll / 280.0).exp()).clamp(1.0, LARGEST_ZOOM);
                zoom.middle = view.middle_for(pointer, zoom.middle, scale);
                zoom.scale = scale;
            }
        }
        if response.dragged() {
            // North is up on the map, but down is positive on screen.
            let moved = response.drag_delta() / view.length(1.0);
            zoom.middle += vec2(-moved.x, moved.y);
        }
        if zoom.scale <= 1.0 {
            *zoom = MapZoom::default();
        }
        view = MapView::new(ground, place, zoom.scale, zoom.middle);
        let painter = c.painter().with_clip_rect(f.layout.window);
        radar.paint(&painter, &view, shown_floor);
        let level = Level {
            floors: self.radar_floors(),
            shown: shown_floor,
        };
        let Some(demo) = &self.demo else {
            return;
        };
        let store = demo.doc.tick_store();
        let clicked = response.clicked().then(|| response.interact_pointer_pos());
        if self.review.tab == Tab::Utility {
            let shown = self.review.throws_shown(f.game, f.index);
            map::paint_throws(
                &painter,
                (view, level),
                f.game,
                store,
                &shown,
                self.review.throw,
            );
            if let Some(Some(pointer)) = clicked {
                self.review.throw = map::throw_near(&view, f.game, &shown, pointer);
            }
            return;
        }
        let scene = Scene {
            game: f.game,
            round: f.round,
            round_index: f.index,
            store,
            loose: &demo.doc.hud_store().loose,
            tick: f.tick,
            figures: f.figures,
            selected: f.selected,
            pair: None,
            large: true,
            level,
        };
        map::paint_round(&painter, view, &scene);
        if let Some(Some(pointer)) = clicked
            && let Some(player) = map::player_near(&view, f.figures, pointer)
        {
            self.choose_player(player);
        }
    }

    /// The player as they were just before they died, while they are dead. Their picture then
    /// shows that place from behind instead of the view of whoever they spectated.
    pub fn fallen(&self, id: &PlayerId) -> Option<PlayerTickState> {
        let game = self.review.game.as_ref()?;
        let tick = self.clock.exact_tick().get();
        let store = self.demo.as_ref()?.doc.tick_store();
        if store.player_row(id, tick).is_some_and(|state| state.alive) {
            return None;
        }
        let round = game.rounds.get(game.round_at(tick))?;
        let died = last_death(game, round, id, tick)?;
        store
            .player_row(id, died - BEFORE_DEATH_TICKS)
            .filter(|state| state.position.is_some())
    }
}

/// When a player who is dead at `tick` died.
fn last_death(game: &ReviewMatch, round: &ReviewRound, id: &PlayerId, tick: i32) -> Option<i32> {
    let player = game.player_of(id)?;
    round
        .kills
        .iter()
        .filter(|kill| kill.victim == player && kill.tick <= tick)
        .map(|kill| kill.tick)
        .next_back()
}

fn paint_image(c: &Canvas<'_>, image: TextureId, place: Rect, round: f32) {
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    c.painter().add(
        egui::epaint::RectShape::filled(place, radius(round), Color32::WHITE)
            .with_texture(image, whole),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_of_a_picture_moves_to_where_the_player_should_aim() {
        let picture = Picture {
            viewport: 0,
            place: Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 900.0)),
            aim: pos2(600.0, 300.0),
            scale: ONE_SCALE,
            player: None,
        };
        let lens = picture.lens();
        assert!((lens.shift[0] + 0.25).abs() < 1e-5, "left of the middle");
        assert!((lens.shift[1] - 1.0 / 3.0).abs() < 1e-5, "above the middle");
    }

    #[test]
    fn the_tiles_fill_the_column() {
        let side = Rect::from_min_size(pos2(1200.0, 72.0), vec2(340.0, 640.0));
        let tiles = tiles(side);
        assert_eq!(tiles[0].min, side.min);
        assert!((tiles[3].max - side.max).length() < 0.01);
        for pair in tiles.windows(2) {
            assert!((pair[1].top() - pair[0].bottom() - TILE_GAP).abs() < 0.01);
        }
    }
}
