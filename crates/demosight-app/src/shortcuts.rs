//! egui key-event translation and window-local shortcut dispatch.

use demosight_playback::{ModifierMask, ShortcutAction, ShortcutBinding, ShortcutMap};
use eframe::egui;

pub fn key_name(key: egui::Key) -> String {
    format!("{key:?}")
}

pub fn modifier_mask(modifiers: egui::Modifiers) -> ModifierMask {
    ModifierMask {
        ctrl: modifiers.ctrl || modifiers.command,
        shift: modifiers.shift,
        alt: modifiers.alt,
    }
}

pub fn event_binding(key: egui::Key, modifiers: egui::Modifiers) -> ShortcutBinding {
    ShortcutBinding::new(modifier_mask(modifiers), key_name(key))
}

/// Match pressed key events against the shortcut map and consume only matched events.
/// Text input events are never consumed here; focused text edits suppress dispatch before
/// this function is called.
pub fn dispatch_shortcuts_in_events(
    events: &mut Vec<egui::Event>,
    map: &ShortcutMap,
) -> Vec<ShortcutAction> {
    let mut actions = Vec::new();
    events.retain(|event| {
        let egui::Event::Key {
            key,
            modifiers,
            pressed: true,
            ..
        } = event
        else {
            return true;
        };
        let binding = event_binding(*key, *modifiers);
        if let Some(action) = map.action_for(binding.modifiers, &binding.key) {
            actions.push(action);
            false
        } else {
            true
        }
    });
    actions
}

/// Capture one key event for the settings UI. `None` when no key was pressed. `Some(None)`
/// when the key was Esc, which cancels choosing a new key; `Some(Some(binding))` otherwise.
pub fn capture_key_event(ctx: &egui::Context) -> Option<Option<ShortcutBinding>> {
    let mut captured = None;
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
            Some(event_binding(key, modifiers))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_playback::ShortcutBinding;

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn event_dispatch_matches_shift_arrow_before_plain_arrow() {
        let map = ShortcutMap::default();
        let mut events = vec![
            key_event(egui::Key::ArrowLeft, egui::Modifiers::SHIFT),
            key_event(egui::Key::ArrowLeft, egui::Modifiers::NONE),
            key_event(egui::Key::Space, egui::Modifiers::NONE),
        ];
        let actions = dispatch_shortcuts_in_events(&mut events, &map);
        assert_eq!(
            actions,
            vec![
                ShortcutAction::SeekBack1s,
                ShortcutAction::SeekBack5s,
                ShortcutAction::PlayPause
            ]
        );
        assert!(events.is_empty());
    }

    #[test]
    fn event_dispatch_consumes_only_bound_keys_and_preserves_text() {
        let map = ShortcutMap::default();
        let mut events = vec![
            key_event(egui::Key::A, egui::Modifiers::NONE),
            egui::Event::Text("hello".into()),
            key_event(egui::Key::F, egui::Modifiers::NONE),
        ];
        let actions = dispatch_shortcuts_in_events(&mut events, &map);
        assert_eq!(actions, vec![ShortcutAction::FollowPlayer]);
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[0],
            egui::Event::Key {
                key: egui::Key::A,
                ..
            }
        ));
        assert!(matches!(events[1], egui::Event::Text(_)));
    }

    #[test]
    fn modifier_conversion_maps_command_to_ctrl_and_keeps_shift() {
        let mask = modifier_mask(egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        assert_eq!(
            mask,
            ModifierMask {
                ctrl: true,
                shift: true,
                alt: false
            }
        );
        assert_eq!(key_name(egui::Key::ArrowLeft), "ArrowLeft");
        assert_eq!(key_name(egui::Key::Num0), "Num0");
        assert_eq!(
            event_binding(egui::Key::O, egui::Modifiers::CTRL),
            ShortcutBinding::ctrl("O")
        );
    }

    #[test]
    fn escape_cancels_choosing_a_key_and_another_key_is_captured_as_a_binding() {
        let ctx = egui::Context::default();
        // Nothing pressed: there is nothing to report yet.
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        assert_eq!(capture_key_event(&ctx), None);

        // Esc is a cancel, not a binding of Escape.
        let mut input = egui::RawInput::default();
        input
            .events
            .push(key_event(egui::Key::Escape, egui::Modifiers::NONE));
        let mut output = ctx.run_ui(input, |_| {});
        output.textures_delta.clear();
        let captured = capture_key_event(&ctx);
        assert_eq!(captured, Some(None), "Esc must cancel, not bind Escape");
        // The event was consumed so nothing else acts on it.
        let left = ctx.input(|input| input.events.len());
        assert_eq!(left, 0);

        // Another key is returned as its binding.
        let mut input = egui::RawInput::default();
        input
            .events
            .push(key_event(egui::Key::G, egui::Modifiers::SHIFT));
        let mut output = ctx.run_ui(input, |_| {});
        output.textures_delta.clear();
        assert_eq!(
            capture_key_event(&ctx),
            Some(Some(ShortcutBinding::shift("G")))
        );
    }
}
