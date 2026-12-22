use super::*;
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "macos")]
use std::ffi::{CString, c_char, c_void};

#[derive(Default)]
pub(crate) struct Probe {
    pub controls: BTreeMap<String, Point<Pixels>>,
    pub executions: usize,
}
impl Global for Probe {}

pub(crate) fn control_bounds(id: String) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, _, cx| {
            cx.global_mut::<Probe>()
                .controls
                .insert(id.clone(), bounds.center());
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(target_os = "macos")]
pub(super) fn step(
    stage: &mut i32,
    ui: &mut Desktop,
    win: &mut Window,
    cx: &mut Context<Desktop>,
) -> Result<bool> {
    unsafe extern "C" {
        fn gft_fixture_input_menu(menu: *const c_char, item: *const c_char) -> bool;
        fn gft_fixture_back(view: *mut c_void, down: bool);
    }
    let Some(id) = ui.pane else { return Ok(false) };
    if !ui.frames.contains_key(&id) {
        return Ok(false);
    }
    let click = |key: &str, w: &mut Window, c: &mut Context<Desktop>| -> Result<()> {
        let p = c
            .global::<Probe>()
            .controls
            .get(key)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("missing rendered control {key}"))?;
        if key != "add-mouse-binding" {
            let rows = ui.lists.get("binding-rows", false).handle().bounds();
            anyhow::ensure!(rows.contains(&p), "{key} at {p:?} is outside the visible binding rows {rows:?}");
        }
        fixture_click(p, MouseButton::Left, w, c)
    };
    let row = || {
        ui.editor
            .as_ref()
            .and_then(|e| e.bindings.as_ref())
            .map(|d| &d.rows)
    };
    let send_text = std::env::args().any(|arg| arg == "--test-send-text");
    let active = || ui.editor.as_ref().and_then(|e| e.bindings.as_ref()).map(|d| d.active);
    let edited = || ui.editor.as_ref().map(|e| e.text.clone()).unwrap_or_default();
    // Types into the edited LineEdit, then optionally presses Enter (Apply).
    let type_text = |text: &'static str, erase: usize, enter: bool, w: &mut Window, c: &mut Context<Desktop>| {
        w.defer(c, move |w, c| {
            for _ in 0..erase {
                w.dispatch_keystroke(Keystroke::parse("backspace").unwrap(), c);
            }
            for ch in text.chars() {
                let mut k = Keystroke::parse("a").unwrap();
                k.key = ch.to_lowercase().to_string();
                k.key_char = Some(ch.to_string());
                w.dispatch_keystroke(k, c);
            }
            if enter {
                w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), c);
            }
        });
    };
    let base = 7;
    match *stage {
        0 => {
            win.activate_window();
            ui.focus.focus(win, cx);
            if send_text {
                ui.connection.client.input(
                    SessionId(id),
                    b"IFS= read -r value; printf 'RECEIVED[%s]\\n' \"$value\"\r",
                )?;
            }
        }
        1 | 8 | 12 => {
            let menu = CString::new(ui.label("Edit"))?;
            let item = CString::new(ui.label("Input Settings…"))?;
            anyhow::ensure!(unsafe { gft_fixture_input_menu(menu.as_ptr(), item.as_ptr()) });
        }
        2 => {
            if row().is_none()
                || !cx
                    .global::<Probe>()
                    .controls
                    .contains_key("add-mouse-binding")
            {
                return Ok(false);
            }
            click("add-mouse-binding", win, cx)?;
        }
        3 => {
            if row().unwrap().len() != base + 1
                || !cx.global::<Probe>().controls.contains_key(&format!("modifiers-{base}"))
            {
                return Ok(false);
            }
            click(&format!("modifiers-{base}"), win, cx)?;
        }
        4 => {
            if active() != Some(mouse_bindings::Slot::Modifiers(base)) {
                return Ok(false);
            }
            type_text("Ctrl+Shift", 0, false, win, cx);
        }
        5 => {
            if edited() != "Ctrl+Shift" {
                return Ok(false);
            }
            if send_text {
                click(&format!("action-{base}"), win, cx)?;
                *stage = 20;
                return Ok(false);
            }
            win.defer(cx, |w, c| {
                w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), c);
            });
        }
        6 => {
            anyhow::ensure!(
                ui.mouse_bindings.len() == base + 1,
                "Apply did not commit row"
            );
            win.defer(cx, |w, c| {
                w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), c);
            });
        }
        7 | 11 | 15 => {
            if row().is_some() {
                return Ok(false);
            }
        }
        9 => {
            let Some(rows) = row() else { return Ok(false) };
            anyhow::ensure!(
                rows.len() == base + 1
                    && rows[base].button == 8
                    && rows[base].action == "search"
                    && rows[base].modifiers == "Ctrl+Shift"
            );
            println!(
                "Reopened: Ctrl+Shift+Back → search, {} bindings",
                rows.len()
            );
            click(&format!("remove-{base}"), win, cx)?;
        }
        10 => {
            if row().unwrap().len() != base {
                return Ok(false);
            }
            win.defer(cx, |w, c| {
                w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), c);
            });
        }
        13 => {
            let Some(rows) = row() else { return Ok(false) };
            anyhow::ensure!(rows.len() == base + 1);
            println!("Cancel preserved binding after draft removal");
        }
        14 => win.defer(cx, |w, c| {
            w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), c);
        }),
        16 | 17 => {
            let down = *stage == 16;
            if !down {
                anyhow::ensure!(
                    ui.mirrors[&id].tools.mode() == Some("search")
                        && cx.global::<Probe>().executions == 1,
                    "press did not open search exactly once"
                );
            }
            let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(win)
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .as_raw()
            else {
                anyhow::bail!("expected AppKit view")
            };
            unsafe { gft_fixture_back(view.ns_view.as_ptr(), down) };
        }
        18 => {
            anyhow::ensure!(
                ui.mirrors[&id].tools.mode() == Some("search")
                    && cx.global::<Probe>().executions == 1
            );
            println!("One Ctrl+Shift+Back press/release: search executions=1");
            return Ok(true);
        }
        20 => {
            if active() != Some(mouse_bindings::Slot::Action(base)) || edited() != "search" {
                return Ok(false);
            }
            type_text("send_text:Audit-42", "search".len(), true, win, cx);
        }
        21 => {
            if ui.mouse_bindings.get(base).is_none_or(|b| b.action != "send_text:Audit-42") {
                return Ok(false);
            }
            anyhow::ensure!(ui.mouse_bindings[base].modifiers == mouse_bindings::CTRL | mouse_bindings::SHIFT);
            win.defer(cx, |w, c| {
                w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), c);
            });
        }
        22 => {}
        23 | 24 => {
            if ui.editor.is_some() {
                return Ok(false);
            }
            anyhow::ensure!(ui.mouse_bindings[base].action == "send_text:Audit-42");
            let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(win)
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .as_raw()
            else {
                anyhow::bail!("expected AppKit")
            };
            unsafe { gft_fixture_back(view.ns_view.as_ptr(), *stage == 23) };
        }
        25 => {
            ui.connection.client.input(SessionId(id), b"\r")?;
        }
        26 => {
            let received = ui.frames[&id]
                .lines
                .iter()
                .map(|r| r.iter().map(|c| c.2.as_str()).collect::<String>())
                .any(|s| s.trim() == "RECEIVED[Audit-42]");
            if !received {
                return Ok(false);
            }
            println!(
                "Applied Ctrl+Shift+Back → send_text:Audit-42; one press/release produced RECEIVED[Audit-42]"
            );
            return Ok(true);
        }
        _ => unreachable!(),
    }
    *stage += 1;
    println!("Mouse binding phase {}", *stage);
    Ok(false)
}
