//! Android keyboard images and SwiftKey's shared Ctrl/Alt/Shift.
//!
//! GPUI hands over what the activity's composing editor reports beyond
//! text (`gpui::on_android_editor`). Each event goes to the front Desktop,
//! as Godot's `AndroidTerminalIme.gd` does for its terminal.
//!
//! - Images upload to the terminal's server, then paste as a path (IN-09).
//! - The keyboard and the touch key strip share one Ctrl/Alt/Shift
//!   selection (`touch::Controls`), published back after every change (IN-08).
//!   The keyboard's own changes never restart its editor
//!   (`Controls::keep_keyboard`); the strip's do (`Desktop::sync_soft_keyboard`).
use super::*;
use gpui::EntityInputHandler;
use gpui_mobile::android::graffitty::{AndroidEditorEvent, AndroidKeyEdge, AndroidModifierCommand};
use crate::touch::PeerCommand;

/// Routes editor events to the front Desktop. Call once at startup.
pub(crate) fn install(cx: &mut App) {
    let app = cx.to_async();
    gpui_mobile::android::graffitty::on_android_editor(move |event| {
        let _ = app.update(|cx| deliver(event, cx));
    });
}

fn deliver(event: AndroidEditorEvent, cx: &mut App) {
    let mut event = Some(event);
    for handle in cx.windows() {
        let _ = handle.update(cx, |root, window, cx| {
            let Ok(desktop) = root.downcast::<Desktop>() else { return };
            if !window.is_window_active() {
                return;
            }
            if let Some(event) = event.take() {
                handle_event(desktop, event, window, cx);
            }
        });
    }
}

fn handle_event(desktop: Entity<Desktop>, event: AndroidEditorEvent, window: &mut Window, cx: &mut App) {
    match event {
        AndroidEditorEvent::Image(result) => desktop.update(cx, |ui, cx| ui.keyboard_image(&result, window, cx)),
        AndroidEditorEvent::Modifier { session, sequence, command } => desktop.update(cx, |ui, cx| {
            let command = match command {
                AndroidModifierCommand::Hello => PeerCommand::Hello,
                AndroidModifierCommand::Cycle(bit) => PeerCommand::Cycle(bit),
                AndroidModifierCommand::Bye => PeerCommand::Bye,
            };
            // TouchKeyBar.cycle_modifier: another pane's one-shots go first.
            ui.touch.sync_pane(ui.pane);
            if ui.touch.peer_command(&session, sequence, command) {
                ui.touch.keep_keyboard();
                ui.publish_shared_modifiers(true);
                cx.notify();
            }
        }),
        AndroidEditorEvent::SharedKey { session, sequence, keystroke, edge } => {
            if !desktop.update(cx, |ui, _| ui.touch.peer_key(&session, sequence)) {
                return;
            }
            // Through the window like any key, so shortcuts, the strip's
            // modifiers and terminal encoding apply; the strip's selection
            // applies even while it is hidden.
            desktop.update(cx, |ui, _| ui.touch.shared_key = true);
            let input = match edge {
                AndroidKeyEdge::Release => PlatformInput::KeyUp(KeyUpEvent { keystroke: keystroke.clone() }),
                _ => PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: edge == AndroidKeyEdge::Repeat,
                    prefer_character_input: false,
                }),
            };
            let result = window.dispatch_event(input, cx);
            let unhandled = result.propagate && !result.default_prevented;
            desktop.update(cx, |ui, cx| {
                // Typed text nothing took goes to the terminal, as the
                // platform does for an ordinary key, using the strip-modified
                // keystroke when app Ctrl/Alt/Shift applied during KeyDown.
                let touched = ui.touch.take_touched_down();
                let effective = effective_shared_key(&keystroke, touched.as_ref());
                if let Some(text) = shared_key_fallback_text(effective, edge, unhandled) {
                    ui.replace_text_in_range(None, text, window, cx);
                }
                ui.touch.shared_key = false;
                ui.touch.keep_keyboard();
                ui.publish_shared_modifiers(true);
                cx.notify();
            });
        }
    }
}

/// Resolves the effective keystroke for an unhandled SwiftKey shared key so
/// strip/shared Ctrl, Alt or one-shot Shift applied in `Desktop::key` is
/// preserved before a pane's first `Event::Scene` arrives.
fn effective_shared_key<'a>(
    keystroke: &'a Keystroke,
    touched: Option<&'a (Option<String>, Keystroke)>,
) -> &'a Keystroke {
    touched
        .filter(|(orig, stroke)| *orig == keystroke.key_char && stroke.key == keystroke.key)
        .map(|(_, stroke)| stroke)
        .unwrap_or(keystroke)
}

/// Text an unhandled SwiftKey shared key may forward to `replace_text_in_range`.
/// Control keys (Enter `"\n"`, Tab `"\t"`) are never forwarded as plain text,
/// preventing raw LF/Tab leaks before a pane's first scene arrives.
fn shared_key_fallback_text(
    keystroke: &Keystroke,
    edge: AndroidKeyEdge,
    unhandled: bool,
) -> Option<&str> {
    if !unhandled
        || edge == AndroidKeyEdge::Release
        || !keystroke.modifiers.is_subset_of(&Modifiers::shift())
    {
        return None;
    }
    keystroke
        .key_char
        .as_deref()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

/// Returns the target terminal pane when the Android soft keyboard is still
/// open and owned by that pane's current connection and session (not a modal,
/// palette, Queue Inspector, open menu, terminal tool, editor, browser, or a
/// freshly switched/reconnected pane awaiting `sync_soft_keyboard`).
fn terminal_image_target(
    expected: &crate::touch::KeyboardTarget,
    keyboard_visible: bool,
    keyboard_target: Option<&crate::touch::KeyboardTarget>,
    can_target_pane: bool,
) -> Option<u64> {
    if !keyboard_visible || !expected.terminal || !can_target_pane {
        return None;
    }
    let pane = expected.pane.filter(|pane| *pane < pane_id::CHROMIUM_BASE)?;
    (keyboard_target == Some(expected)).then_some(pane)
}

impl Desktop {
    /// AndroidTerminalIme._native_image: `{"image": base64}` or `{"error": …}`.
    fn keyboard_image(&mut self, result: &str, window: &Window, cx: &mut Context<Self>) {
        let terminal_active = self.android_terminal_keyboard_active(cx);
        let expected = self.android_keyboard_target(terminal_active);
        let can_target = expected.pane.is_some_and(|pane| self.can_target_pane(pane));
        let Some(pane) = terminal_image_target(
            &expected,
            window.is_soft_keyboard_visible(),
            self.touch.keyboard_target(),
            can_target,
        ) else {
            return;
        };
        match decode_image(result) {
            Ok(Some(bytes)) => self.paste_image(pane, bytes, cx),
            Ok(None) => {}
            Err(error) => {
                log::warn!("Keyboard image: {error:#}");
                self.error_notice("Paste", "Could not paste image", cx);
                cx.notify();
            }
        }
    }

    /// Tells a shared keyboard the strip's Ctrl/Alt/Shift: always after its
    /// own command or key (it waits for the acknowledgment), otherwise when
    /// the selection changed (`force` false, from each render).
    pub(crate) fn publish_shared_modifiers(&mut self, force: bool) {
        if let Some((session, ack, armed, locked)) = self.touch.peer_state(force) {
            gpui_mobile::android::graffitty::publish_android_modifier_state(&session, ack, armed, locked);
        }
    }
}

/// The image bytes, `None` for a result without one, or why it failed.
fn decode_image(result: &str) -> Result<Option<Vec<u8>>> {
    use base64::Engine as _;
    let value: Value = serde_json::from_str(result)?;
    if let Some(error) = value.get("error") {
        anyhow::bail!("{error}");
    }
    let Some(data) = value.get("image").and_then(Value::as_str) else { return Ok(None) };
    anyhow::ensure!(
        data.len() <= graffitty_protocol::file_transfer::MAX_BYTES.div_ceil(3) * 4,
        "Image is too large"
    );
    Ok(Some(base64::engine::general_purpose::STANDARD.decode(data)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_key_fallback_blocks_control_keys_before_first_scene() {
        let enter = Keystroke { modifiers: Modifiers::default(), key: "enter".into(), key_char: Some("\n".into()) };
        let shift_enter = Keystroke { modifiers: Modifiers::shift(), key: "enter".into(), key_char: Some("\n".into()) };
        let shift_tab = Keystroke { modifiers: Modifiers::shift(), key: "tab".into(), key_char: Some("\t".into()) };
        let letter = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };
        assert_eq!(shared_key_fallback_text(&enter, AndroidKeyEdge::Press, true), None);
        assert_eq!(shared_key_fallback_text(&shift_enter, AndroidKeyEdge::Press, true), None);
        assert_eq!(shared_key_fallback_text(&shift_tab, AndroidKeyEdge::Press, true), None);
        assert_eq!(shared_key_fallback_text(&letter, AndroidKeyEdge::Press, true), Some("a"));
        assert_eq!(shared_key_fallback_text(&letter, AndroidKeyEdge::Release, true), None);
        assert_eq!(shared_key_fallback_text(&letter, AndroidKeyEdge::Press, false), None);
    }

    #[test]
    fn shared_key_fallback_applies_strip_modifiers_before_first_scene() {
        let raw_c = Keystroke { modifiers: Modifiers::default(), key: "c".into(), key_char: Some("c".into()) };
        let ctrl_c = Keystroke { modifiers: Modifiers::control(), key: "c".into(), key_char: None };
        let touched_ctrl = (raw_c.key_char.clone(), ctrl_c);
        assert_eq!(
            shared_key_fallback_text(effective_shared_key(&raw_c, Some(&touched_ctrl)), AndroidKeyEdge::Press, true),
            None,
            "strip Ctrl+c must not leak plain 'c' before first scene"
        );
        assert_eq!(
            shared_key_fallback_text(effective_shared_key(&raw_c, Some(&touched_ctrl)), AndroidKeyEdge::Repeat, true),
            None,
            "repeated strip Ctrl+c must not leak plain 'c'"
        );

        let raw_x = Keystroke { modifiers: Modifiers::default(), key: "x".into(), key_char: Some("x".into()) };
        let alt_x = Keystroke {
            modifiers: Modifiers { alt: true, ..Modifiers::default() },
            key: "x".into(),
            key_char: None,
        };
        let touched_alt = (raw_x.key_char.clone(), alt_x);
        assert_eq!(
            shared_key_fallback_text(effective_shared_key(&raw_x, Some(&touched_alt)), AndroidKeyEdge::Press, true),
            None,
            "strip Alt+x must not leak plain 'x'"
        );

        let raw_a = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };
        let shift_a = Keystroke { modifiers: Modifiers::shift(), key: "a".into(), key_char: Some("A".into()) };
        let touched_shift = (raw_a.key_char.clone(), shift_a);
        assert_eq!(
            shared_key_fallback_text(effective_shared_key(&raw_a, Some(&touched_shift)), AndroidKeyEdge::Press, true),
            Some("A"),
            "one-shot Shift+a must emit uppercase 'A' instead of leaking 'a'"
        );

        let raw_kr = Keystroke { modifiers: Modifiers::default(), key: "q".into(), key_char: Some("ㅃ".into()) };
        let shift_kr = Keystroke { modifiers: Modifiers::shift(), key: "q".into(), key_char: Some("ㅃ".into()) };
        let touched_kr = (raw_kr.key_char.clone(), shift_kr);
        assert_eq!(
            shared_key_fallback_text(effective_shared_key(&raw_kr, Some(&touched_kr)), AndroidKeyEdge::Press, true),
            Some("ㅃ")
        );
    }

    #[test]
    fn keyboard_image_requires_live_terminal_ownership() {
        let target = |connection: u64, workspace: &str, pane: Option<u64>, terminal: bool| {
            crate::touch::KeyboardTarget { connection, workspace: workspace.into(), pane, terminal }
        };
        let term = target(1, "main", Some(7), true);
        let other = target(1, "main", Some(8), true);
        let reconnected = target(2, "main", Some(7), true);
        let other_session = target(1, "work", Some(7), true);
        let non_terminal = target(1, "main", Some(7), false);
        let browser = target(1, "main", Some(pane_id::CHROMIUM_BASE), true);
        let empty = target(1, "main", None, true);

        assert_eq!(terminal_image_target(&term, true, Some(&term), true), Some(7));
        assert_eq!(terminal_image_target(&other, true, Some(&term), true), None, "pane switched before render");
        assert_eq!(terminal_image_target(&reconnected, true, Some(&term), true), None, "reconnected with same pane ID");
        assert_eq!(terminal_image_target(&other_session, true, Some(&term), true), None, "session switched with same pane ID");
        assert_eq!(terminal_image_target(&term, true, None, true), None, "window lost focus and cleared target");
        assert_eq!(terminal_image_target(&term, false, Some(&term), true), None, "keyboard hidden");
        assert_eq!(terminal_image_target(&non_terminal, true, Some(&term), true), None, "modal, menu, queue or tool active");
        assert_eq!(terminal_image_target(&term, true, Some(&non_terminal), true), None, "terminal did not own keyboard");
        assert_eq!(terminal_image_target(&term, true, Some(&term), false), None, "pane not targetable");
        assert_eq!(terminal_image_target(&browser, true, Some(&browser), true), None, "browser pane");
        assert_eq!(terminal_image_target(&empty, true, Some(&empty), true), None, "no active pane");
    }
}
