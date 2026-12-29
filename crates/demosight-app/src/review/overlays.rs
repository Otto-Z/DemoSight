//! What opens on top of a screen: writing a note, the keys, and short messages.

use super::paint::{Canvas, put};
use super::screen::Layout;
use super::state::NOTE_TAGS;
use super::theme::{self, Line, text, white};
use crate::app::DemoSightApp;
use demosight_playback::ShortcutAction;
use eframe::egui;
use egui::{Align2, Color32, Rect, Sense, Stroke, pos2, vec2};

const NOTE_HINT: &str = "例如：这里应该等闪再出去";
const LONGEST_NOTE: usize = 200;

/// Draw in a layer above the screen.
fn above(c: &Canvas<'_>, name: &str, modal: bool, show: impl FnOnce(&mut Canvas<'_>)) {
    let backdrop = c.backdrop;
    egui::Area::new(egui::Id::unique(name))
        .order(egui::Order::Foreground)
        .fixed_pos(backdrop.window.min)
        .interactable(modal)
        .constrain(false)
        .show(c.ui.ctx(), |ui| {
            let builder = egui::UiBuilder::new().max_rect(backdrop.window);
            ui.scope_builder(builder, |ui| {
                ui.set_clip_rect(backdrop.window);
                show(&mut Canvas { ui, backdrop });
            });
        });
}

/// Darken the screen behind a sheet. Returns true when the person pressed beside the sheet.
fn behind_sheet(c: &mut Canvas<'_>, sheet: Rect) -> bool {
    let window = c.backdrop.window;
    let ground =
        c.ui.interact(window, c.id("behind"), Sense::click_and_drag());
    c.painter()
        .rect_filled(window, 0.0, Color32::from_rgba_unmultiplied(6, 6, 7, 128));
    c.ui.interact(sheet, c.id("sheet"), Sense::click_and_drag());
    ground.clicked()
}

impl DemoSightApp {
    pub fn draw_overlays(&mut self, c: &mut Canvas<'_>) {
        if self.review.draft.is_some() {
            above(c, "note", true, |c| self.draw_note_sheet(c));
        }
        if self.review.help {
            above(c, "keys", true, |c| self.draw_keys(c));
        }
        if self.review.settings.is_some() {
            above(c, "settings", true, |c| self.draw_options(c));
        }
        self.follow_clip(c.ui.ctx());
        if self.review.export.open {
            above(c, "clip", true, |c| self.draw_clip_sheet(c));
        }
        if let Some(words) = self.review.toast().map(str::to_owned) {
            above(c, "message", false, |c| draw_message(c, &words));
            c.ui.ctx().request_repaint();
        }
    }

    fn draw_note_sheet(&mut self, c: &mut Canvas<'_>) {
        let Some(game) = self.game() else {
            return;
        };
        let Some(mut draft) = self.review.draft.clone() else {
            return;
        };
        let window = c.backdrop.window;
        let x = Layout::new(window, 0.0).area.center().x;
        let bottom = window.bottom() - 214.0;
        let sheet = Rect::from_min_max(pos2(x - 280.0, bottom - 150.0), pos2(x + 280.0, bottom));
        // The picture stays visible, because the note is about it.
        if c.ui
            .interact(window, c.id("behind"), Sense::click_and_drag())
            .clicked()
        {
            self.review.draft = None;
            return;
        }
        c.ui.interact(sheet, c.id("sheet"), Sense::click_and_drag());
        c.sheet(sheet, 18.0);
        let inner = sheet.shrink(18.0);
        let Some(round) = game.rounds.get(game.round_at(draft.tick)) else {
            self.review.draft = None;
            return;
        };
        let player_name = game
            .players
            .get(draft.player)
            .map_or("", |p| p.name.as_str());
        let when = format!(
            "第 {} 回合 {} · {player_name}",
            round.number,
            round.clock(draft.tick, game.tick_rate).text,
        );
        let line = Line::new(&when, text(12.5, theme::NOTE));
        put(
            c.painter(),
            inner.min + vec2(0.0, 9.0),
            Align2::LEFT_CENTER,
            line,
        );

        let field = Rect::from_min_size(inner.min + vec2(0.0, 24.0), vec2(inner.width(), 40.0));
        let kind = text(20.0, theme::TEXT);
        let edit = egui::TextEdit::singleline(&mut draft.words)
            .id(egui::Id::unique("note words"))
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(kind.font())
            .text_color(theme::TEXT)
            .char_limit(LONGEST_NOTE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(
                egui::RichText::new(NOTE_HINT)
                    .font(kind.font())
                    .color(theme::third()),
            );
        let response = c.ui.put(field, edit);
        let (enter, escape) = c.ui.input(|input| {
            (
                input.key_pressed(egui::Key::Enter),
                input.key_pressed(egui::Key::Escape),
            )
        });
        let submitted = response.lost_focus() && enter;
        if !response.has_focus() && !submitted {
            response.request_focus();
        }

        let mut x = inner.left();
        let middle = inner.bottom() - 17.0;
        for tag in NOTE_TAGS {
            let on = draft.tag == Some(tag);
            let (color, ground) = if on {
                (theme::ON_WHITE, theme::TEXT)
            } else {
                (theme::second(), white(0.09))
            };
            let galley = Line::new(tag, text(13.0, color)).galley(c.painter());
            let width = galley.size().x + 24.0;
            let rect = Rect::from_min_size(pos2(x, middle - 14.0), vec2(width, 28.0));
            if c.press((tag, "tag"), rect, 14.0, ground, tag).clicked() {
                draft.tag = (!on).then_some(tag);
            }
            let at = rect.center() - galley.size() / 2.0;
            c.painter().galley(at, galley, theme::TEXT);
            x = rect.right() + 6.0;
        }
        let save = Rect::from_min_max(pos2(inner.right() - 64.0, middle - 17.0), inner.max);
        let cancel = Rect::from_min_max(
            pos2(save.left() - 62.0, save.top()),
            pos2(save.left() - 6.0, save.bottom()),
        );
        let keep = c.main_button(save, "保存").clicked() || submitted;
        let drop = c.quiet_button(cancel, "取消").clicked() || escape;
        self.review.draft = Some(draft);
        if drop {
            self.review.draft = None;
        } else if keep {
            self.save_note();
        }
    }

    fn draw_keys(&mut self, c: &mut Canvas<'_>) {
        const ROW: f32 = 42.0;
        const SPACE: f32 = 40.0;
        let own = |action| {
            self.shortcut_map
                .binding(action)
                .map(|binding| match binding.display().as_str() {
                    "Space" => "空格".to_string(),
                    "Comma" => ",".to_string(),
                    "Period" => ".".to_string(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "未设置".to_string())
        };
        let fixed = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        let rows: [(Vec<String>, &str); 13] = [
            (fixed(&["1", "0"]), "切换选手"),
            (vec![own(ShortcutAction::PlayPause)], "播放 / 暂停"),
            (
                vec![
                    own(ShortcutAction::SeekBack5s),
                    own(ShortcutAction::SeekForward5s),
                ],
                "后退 / 前进 5 秒",
            ),
            (
                vec![
                    own(ShortcutAction::StepBackward),
                    own(ShortcutAction::StepForward),
                ],
                "逐帧",
            ),
            (fixed(&["Z", "X"]), "上一个 / 下一个时刻"),
            (fixed(&["[", "]"]), "上一回合 / 下一回合"),
            (fixed(&["R"]), "回放阵亡 / 退出"),
            (fixed(&["C"]), "第一人称 / 跟随"),
            (fixed(&["V"]), "单画面 / 大地图 / 五画面"),
            (fixed(&["M"]), "写笔记"),
            (fixed(&["H"]), "只看画面 / 显示界面"),
            (fixed(&["F11"]), "全屏 / 退出全屏"),
            (fixed(&["Esc"]), "退出全屏 / 关闭"),
        ];
        let row_count = rows.len().div_ceil(2) as f32;
        let height = 22.0 + 34.0 + 16.0 + row_count * ROW + 26.0;
        let sheet = Rect::from_center_size(c.backdrop.window.center(), vec2(660.0, height));
        let mut close = behind_sheet(c, sheet);
        c.sheet(sheet, 20.0);
        let inner = sheet.shrink2(vec2(26.0, 22.0));
        close |= sheet_title(c, inner, "按键");
        let width = (inner.width() - SPACE) / 2.0;
        for (index, (keys, words)) in rows.iter().enumerate() {
            let column = (index % 2) as f32;
            let row = (index / 2) as f32;
            let left = inner.left() + column * (width + SPACE);
            let top = inner.top() + 50.0 + row * ROW;
            let middle = top + ROW / 2.0;
            let line = Stroke::new(1.0, white(0.07));
            c.painter().hline(left..=left + width, top + 0.5, line);
            let label = Line::new(words, text(14.0, theme::TEXT));
            put(c.painter(), pos2(left, middle), Align2::LEFT_CENTER, label);
            let mut right = left + width;
            for key in keys.iter().rev() {
                right -= c.key(key, pos2(right, middle)) + 4.0;
            }
        }
        if close {
            self.review.help = false;
        }
    }
}

/// The title of a sheet and its close button. Returns whether that was pressed.
pub fn sheet_title(c: &mut Canvas<'_>, inner: Rect, title: &str) -> bool {
    let middle = inner.top() + 17.0;
    let line = Line::new(title, text(18.0, theme::TEXT).medium());
    put(
        c.painter(),
        pos2(inner.left(), middle),
        Align2::LEFT_CENTER,
        line,
    );
    let button = Rect::from_min_max(
        pos2(inner.right() - 56.0, inner.top()),
        pos2(inner.right(), inner.top() + 34.0),
    );
    c.quiet_button(button, "关闭").clicked()
}

/// A sheet with the screen behind it darkened. Returns whether to close it.
pub fn open_sheet(c: &mut Canvas<'_>, sheet: Rect) -> bool {
    let close = behind_sheet(c, sheet);
    c.sheet(sheet, 20.0);
    close
}

fn draw_message(c: &Canvas<'_>, words: &str) {
    let window = c.backdrop.window;
    let galley = Line::new(words, text(13.5, theme::TEXT)).galley(c.painter());
    let size = galley.size() + vec2(36.0, 20.0);
    // Position above the bottom dock so short toasts never collide with the top-center
    // defuse / flash status stack.
    let rect = Rect::from_min_size(
        pos2(
            window.center().x - size.x / 2.0,
            (window.bottom() - 210.0 - size.y).max(window.top() + 84.0),
        ),
        size,
    );
    c.sheet(rect, (size.y / 2.0).min(20.0));
    let at = rect.min + vec2(18.0, 10.0);
    c.painter().galley(at, galley, theme::TEXT);
}
