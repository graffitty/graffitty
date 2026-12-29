use super::*;

mod clipboard;
pub(crate) use clipboard::Queue as ClipboardQueue;
mod failure;
mod key;
mod stream_pause;
pub(crate) use stream_pause::Stream;

pub(super) fn modifiers(m: Modifiers) -> u8 {
    u8::from(m.alt) + 2 * u8::from(m.control) + 4 * u8::from(m.platform) + 8 * u8::from(m.shift)
}

/// Text a key press types into the page; `key` is its CDP name.
/// macOS Option types characters (Option+G is ©), while Alt elsewhere is a shortcut.
fn key_text<'a>(k: &'a Keystroke, key: &str, option_types: bool) -> Option<&'a str> {
    let m = k.modifiers;
    if m.control || m.platform || (m.alt && !option_types) {
        return None;
    }
    match key {
        "Enter" => Some("\r"),
        " " => Some(" "),
        _ => k.key_char.as_deref().filter(|text| !text.chars().any(char::is_control)),
    }
}

fn editing_command(k: &Keystroke) -> Option<String> {
    let m = k.modifiers;
    let key = k.key.as_str();
    let primary = if cfg!(target_os = "macos") {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    if primary && !m.alt {
        let command = match (key, m.shift) {
            ("a", false) => Some("selectAll"),
            ("c", false) => Some("copy"),
            ("x", false) => Some("cut"),
            ("v", false) => Some("paste"),
            ("z", false) => Some("undo"),
            ("z", true) => Some("redo"),
            _ => None,
        };
        if let Some(command) = command {
            return Some(command.into());
        }
    }
    if !cfg!(target_os = "macos") || m.alt || m.platform == m.control {
        return None;
    }
    let (command, movement) = if m.platform {
        match key {
            "left" => ("moveToBeginningOfLine", true),
            "right" => ("moveToEndOfLine", true),
            "up" => ("moveToBeginningOfDocument", true),
            "down" => ("moveToEndOfDocument", true),
            "backspace" => ("deleteToBeginningOfLine", false),
            "delete" => ("deleteToEndOfLine", false),
            _ => return None,
        }
    } else {
        match key {
            "a" => ("moveToBeginningOfParagraph", true),
            "e" => ("moveToEndOfParagraph", true),
            "b" => ("moveBackward", true),
            "f" => ("moveForward", true),
            "p" => ("moveUp", true),
            "n" => ("moveDown", true),
            "d" => ("deleteForward", false),
            "h" => ("deleteBackward", false),
            "k" => ("deleteToEndOfParagraph", false),
            "t" => ("transpose", false),
            _ => return None,
        }
    };
    if !m.shift {
        Some(command.into())
    } else if movement {
        Some(format!("{command}AndModifySelection"))
    } else {
        None
    }
}

/// Where a page drawn at `page` shows its `part`.
fn part_bounds(page: Bounds<Pixels>, part: &graffitty_protocol::ChromiumRegion) -> Bounds<Pixels> {
    let (x, y) = (page.size.width / part.page_width.max(1) as f32, page.size.height / part.page_height.max(1) as f32);
    Bounds::new(
        page.origin + point(x * part.x as f32, y * part.y as f32),
        size(x * part.width as f32, y * part.height as f32),
    )
}

/// Computes `(visible_bounds, corner_radii)` for a browser page's `paint_image` where
/// `image_bounds` is the full page rect and `clip` is `(pane_bounds, radius)`.
/// Only corners of `visible_bounds` that meet `pane_bounds`'s corners get
/// rounded (bottom corners under the toolbar), without cropping the top of the page.
pub(crate) fn clip_to_pane(
    image_bounds: Bounds<Pixels>,
    clip: (Bounds<Pixels>, Pixels),
) -> (Bounds<Pixels>, gpui::Corners<Pixels>) {
    let visible = image_bounds.intersect(&clip.0);
    let r = clip.1;
    let touches = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() <= 1.;
    let touches_top = touches(visible.origin.y, clip.0.origin.y);
    let touches_bottom = touches(visible.bottom(), clip.0.bottom());
    let touches_left = touches(visible.origin.x, clip.0.origin.x);
    let touches_right = touches(visible.right(), clip.0.right());
    let corners = gpui::Corners {
        top_left: if touches_top && touches_left { r } else { px(0.) },
        top_right: if touches_top && touches_right { r } else { px(0.) },
        bottom_right: if touches_bottom && touches_right { r } else { px(0.) },
        bottom_left: if touches_bottom && touches_left { r } else { px(0.) },
    };
    (visible, corners)
}

impl Desktop {
    pub(super) fn create_chromium(&mut self, url: Option<&str>, profile: Option<&str>) -> Result<()> {
        let (Some(origin), Some(tab)) = (self.pane, self.tab) else { return Ok(()) };
        let owner = if origin < pane_id::CHROMIUM_BASE {
            origin
        } else if let Some(owner) = self.metadata.get(&origin).and_then(|m| m["owner"].as_u64()) {
            owner
        } else {
            return Ok(());
        };
        let mut params = json!({});
        if let Some(url) = url { params["url"] = json!(url); }
        if let Some(profile) = profile { params["profile"] = json!(profile); }
        #[cfg(target_os = "windows")]
        if !self.connection.client.is_remote()
            && let Some(luid) = self.gpu.adapter_luid()
        {
            params["adapter_luid"] = json!(luid);
        }
        let ticket = self.connection.client.request_async(json!({
            "type":"rpc", "session":owner, "method":"chromium.create", "params":params
        }))?;
        self.chromium_focus_request = Some((ticket, tab, origin));
        self.requests.push((ticket, None));
        Ok(())
    }

    pub(super) fn flush_browser_motion(&mut self, id: u64) -> Result<()> {
        if let Some(motion) = self.browser_motion.remove(&id) {
            self.browser_event(id, "Input.dispatchMouseEvent", motion)?;
        }
        Ok(())
    }

    pub fn browser_event(&mut self, id: u64, method: &str, params: Value) -> Result<()> {
        if !self.can_target_pane(id) {
            return Ok(());
        }
        let owner = self
            .metadata
            .get(&id)
            .and_then(|m| m["owner"].as_u64())
            .ok_or_else(|| anyhow::anyhow!("Missing Chromium owner"))?;
        if !self.can_target_pane(owner) {
            return Ok(());
        }
        self.request(
            json!({"type":"rpc","session":owner,"method":"chromium.input","params":{
            "chromium":pane_id::address(id),"event":{"method":method,"params":params}}}),
        )
    }

    /// Sends committed IME / soft-keyboard text to Chromium via CDP `Input.insertText`.
    pub fn browser_insert_text(&mut self, id: u64, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.flush_browser_motion(id)?;
        self.browser_event(id, "Input.insertText", json!({"text": text}))
    }
    pub fn browser_key(&mut self, id: u64, k: &Keystroke, action: input::KeyAction) -> Result<()> {
        self.flush_browser_motion(id)?;
        let m = k.modifiers;
        let (key, vk) = key::cdp_key(&k.key, k.key_char.as_deref());
        let release = action == input::KeyAction::Release;
        let mut args = json!({"type":if release{"keyUp"}else{"keyDown"},"key":key,
            "windowsVirtualKeyCode":vk,"modifiers":modifiers(m),"autoRepeat":action==input::KeyAction::Repeat});
        if !release {
            if let Some(command) = editing_command(k) {
                args["commands"] = json!([command]);
            }
            if let Some(text) = key_text(k, key, cfg!(target_os = "macos")) {
                args["text"] = json!(text);
            }
        }
        self.browser_input.key(id, &args);
        self.browser_event(id, "Input.dispatchKeyEvent", args)
    }

    /// Registers `ElementInputHandler` on the focused Chromium page surface so
    /// desktop IME and mobile soft keyboards route committed text into
    /// `Desktop`'s `EntityInputHandler` (`Input.insertText`).
    fn browser_page_ime(&self, id: u64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focused = self.pane == Some(id)
            && !self.browser_editing_chrome(id)
            && !self.graph.open
            && !self.palette.open
            && !self.tab_menu.open
            && self.pending_close.is_none()
            && self.editor.is_none()
            && !self.dictation.owns_keyboard();
        if !focused {
            return None;
        }
        let focus = self.focus.clone();
        let entity = cx.entity();
        // Like a terminal, a page leaves a phone's keyboard to its button: the
        // page keeps the focus while links and other buttons are tapped.
        Some(
            canvas(|_, _, _| (), move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity).raises_keyboard(false), cx);
            })
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn browser_surface(
        &self,
        id: u64,
        image: Option<video::Picture>,
        gpu_override: Option<(f32, f32, AnyElement)>,
        origin: Point<Pixels>,
        extent: [f32; 2],
        // From the pane's padding box to the page area's left edge.
        offset: f32,
        // The pane in window coordinates and its corner radius.
        pane: (Bounds<Pixels>, Pixels),
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let failure = self.browser_failure(id, scale, cx);
        let page_ime = self.browser_page_ime(id, cx);
        let state = self.metadata.get(&id).map(|m| &m["state"]).unwrap_or(&Value::Null);
        let stale = suppress_browser_picture(state) || self.browser_failure_reason(id).is_some();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let gpu = if stale {
            None
        } else {
            gpu_override.or_else(|| self.gpu.picture(id, pane))
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let gpu: Option<(f32, f32, AnyElement)> = if stale { None } else { gpu_override };
        // The sharp visible part covers its place in the last whole picture.
        // A local GPU channel always shares the whole page.
        let part = if stale || gpu.is_some() { None } else { self.browser_parts.get(&id).cloned() };
        let part = part.and_then(|picture| Some((picture.part?, picture.image)));
        let Some((width, height, picture)) = gpu.or_else(|| {
            if stale {
                return None;
            }
            image.map(|video::Picture { image, source, bounds, .. }| {
                (
                    source[0].max(1) as f32,
                    source[1].max(1) as f32,
                    canvas(
                        |_, _, _| (),
                        move |rect, _, window, _| {
                            let (visible, corners) = clip_to_pane(rect, pane);
                            if window
                                .paint_image(visible, rect, corners, image.clone(), 0, false)
                                .is_ok()
                            {
                                bounds.set(Some(rect));
                            }
                        },
                    )
                    .size_full()
                    .into_any_element(),
                )
            })
        }).map(|(width, height, picture)| match &part {
            Some((part, _)) => (part.page_width as f32, part.page_height as f32, picture),
            None => (width, height, picture),
        }).or_else(|| {
            let (part, _) = part.as_ref()?;
            Some((part.page_width as f32, part.page_height as f32, div().into_any_element()))
        }) else {
            // A stopped browser (or a tab switch awaiting a frame for the newly
            // selected tab) has no picture: its panel fills the page area.
            return div()
                .absolute()
                .left(px(offset))
                .bottom_0()
                .w(px(extent[0]))
                .h(px(extent[1]))
                .children(self.browser_veil(id))
                .children(failure)
                .children(page_ime);
        };
        let fit = (extent[0].max(1.) / width).min(extent[1].max(1.) / height);
        let left = (extent[0] - width * fit) / 2.;
        let bottom = (extent[1] - height * fit) / 2.;
        // CDP takes CSS pixels. Capture may use a supersampled viewport and the
        // encoded rendition can be smaller than either the capture or the page.
        let render_scale = state["renderScale"]
            .as_f64()
            .filter(|n| *n > 0.)
            .unwrap_or(1.) as f32;
        let css_width = state["previewSize"][0].as_f64().map_or(width, |v| v as f32) / render_scale;
        let css_height = state["previewSize"][1]
            .as_f64()
            .map_or(height, |v| v as f32)
            / render_scale;
        let coords = move |p: Point<Pixels>| {
            (
                ((f32::from(p.x - origin.x) - left) * css_width / (fit * width))
                    .clamp(0., (css_width - 1.).max(0.)),
                ((f32::from(p.y - origin.y) - bottom) * css_height / (fit * height))
                    .clamp(0., (css_height - 1.).max(0.)),
            )
        };
        let mut view = div()
            .absolute()
            .left(px(left + offset))
            .bottom(px(bottom))
            .w(px(width * fit))
            .h(px(height * fit))
            .child(picture)
            .children(part.map(|(part, image)| {
                canvas(
                    |_, _, _| (),
                    move |page, _, window, _| {
                        let rect = part_bounds(page, &part);
                        let (visible, corners) = clip_to_pane(rect, pane);
                        let _ = window.paint_image(visible, rect, corners, image.clone(), 0, false);
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            }))
            .children(self.browser_veil(id))
            .children(failure)
            .children(page_ime)
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, window, cx| {
                let (x, y) = coords(ui.unproject_wall(e.position));
                let (button, buttons) = match e.pressed_button {
                    Some(MouseButton::Left) => ("left", 1),
                    Some(MouseButton::Right) => ("right", 2),
                    Some(MouseButton::Middle) => ("middle", 4),
                    _ => ("none", 0),
                };
                ui.browser_input.pointer(id, (x, y));
                let motion = json!({"type":"mouseMoved","x":x,"y":y,"button":button,
                    "buttons":buttons,"modifiers":modifiers(ui.touch.content_packet(id,e.modifiers,0,0))});
                if ui.browser_motion.insert(id, motion).is_none() {
                    let entity = cx.weak_entity();
                    window.on_next_frame(move |_, cx| {
                        let _ = entity.update(cx, |ui, cx| {
                            let r = ui.flush_browser_motion(id);
                            ui.result(r, cx);
                        });
                    });
                }
            }));
        for (button, name, bit) in [
            (MouseButton::Left, "left", 1),
            (MouseButton::Middle, "middle", 4),
            (MouseButton::Right, "right", 2),
        ] {
            view = view
                .on_mouse_down(
                    button,
                    cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                        let (x, y) = coords(ui.unproject_wall(e.position));
                        if button == MouseButton::Right && ui.begin_right_drag_browser(id, (x, y), e) {
                            cx.stop_propagation();
                            return;
                        }
                        // The page takes focus from the address and find fields.
                        // Left clicks bubble to the pane's `on_mouse_down` (`click_pane` +
                        // `focus.focus`); setting `ui.pane` early would hide the pane switch
                        // from `click_pane`. Middle/right clicks activate the pane directly.
                        if button != MouseButton::Left {
                            ui.click_pane(id, cx);
                            ui.focus.focus(window, cx);
                            // Keep the press from panes behind, but still let it pan the workspace.
                            if ui.on_canvas(e.position, window) && !ui.switching_camera() {
                                ui.pan = Some((button, e.position));
                            }
                            cx.stop_propagation();
                        }
                        ui.address = Default::default();
                        ui.find.focused = None;
                        ui.browser_input.button(id, bit, true, (x, y));
                        let mut event=json!({"type":"mousePressed","x":x,"y":y,"button":name,"buttons":bit,
                                "modifiers":modifiers(ui.touch.content_packet(id,e.modifiers,bit,0)),"clickCount":e.click_count});
                        if matches!(button,MouseButton::Left|MouseButton::Right) {
                            event["contextMenuRequest"]=json!(ui.request_browser_menu(id,e.position,cx));
                        }
                        let r = ui.flush_browser_motion(id).and_then(|_| {
                            ui.browser_event(id,"Input.dispatchMouseEvent",event)
                        });
                        ui.result(r, cx);
                        cx.notify();
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |ui, e: &MouseUpEvent, _, cx| {
                        if ui.is_right_release_handled(e.button) {
                            return;
                        }
                        let (x, y) = coords(ui.unproject_wall(e.position));
                        ui.browser_input.button(id, bit, false, (x, y));
                        let mods=modifiers(ui.touch.content_packet(id,e.modifiers,0,bit));
                        let r =
                            ui.flush_browser_motion(id).and_then(|_| {
                                ui.browser_event(id,"Input.dispatchMouseEvent",
                    json!({"type":"mouseReleased","x":x,"y":y,"button":name,"buttons":0,
                    "modifiers":mods,"clickCount":e.click_count}))
                            });
                        ui.result(r, cx);
                    }),
                )
                // A press the page took ends there wherever it is released.
                // Chromium has no canceled mouse-up: a canceled touch releases
                // outside the viewport, so a second finger taking over for a
                // pinch cannot activate the pressed link (ChromiumSession.remote_input).
                .on_mouse_up_out(
                    button,
                    cx.listener(move |ui, e: &MouseUpEvent, _, cx| {
                        if !ui.browser_input.holds(id, bit) {
                            return;
                        }
                        let canceled = e.position == crate::direct_touch::abandoned();
                        if canceled {
                            ui.browser_motion.remove(&id);
                        }
                        let (x, y) = if canceled { OUTSIDE_PAGE } else { coords(ui.unproject_wall(e.position)) };
                        ui.browser_input.button(id, bit, false, (x, y));
                        let mods=modifiers(ui.touch.content_packet(id,e.modifiers,0,bit));
                        let r = ui.flush_browser_motion(id).and_then(|_| {
                            ui.browser_event(id,"Input.dispatchMouseEvent",
                                json!({"type":"mouseReleased","x":x,"y":y,"button":name,"buttons":0,
                                "modifiers":mods,"clickCount":e.click_count}))
                        });
                        ui.result(r, cx);
                    }),
                );
        }
        view.on_scroll(cx.listener(move|ui,e:&ScrollEvent,_,cx|{
            if framing::zoom_modifier(e) { return; }
            let (x,y)=coords(ui.unproject_wall(e.position));
            let mods=modifiers(ui.touch.wheel_modifiers(id,e.modifiers,true));
            let mut args=json!({"type":"mouseWheel","x":x,"y":y,"modifiers":mods});
            let [dx,dy]=wheel_delta(e,[css_width/(width*fit),css_height/(height*fit)]);
            args["deltaX"]=json!(dx);
            args["deltaY"]=json!(dy);
            // Phases let Chromium stretch only under the fingers and bounce
            // briefly on momentum; unphased scrolling stops at the edge.
            let (finger,momentum)=wheel_phases(e.touch_phase);
            if let Some(finger)=finger { args["phase"]=json!(finger); }
            if let Some(momentum)=momentum { args["momentumPhase"]=json!(momentum); }
            // The rubber band's release velocity comes from event spacing.
            if finger.is_some()||momentum.is_some() { args["eventTime"]=json!(wheel_clock()); }
            let r=ui.flush_browser_motion(id).and_then(|_|ui.browser_event(id,"Input.dispatchMouseEvent",args));
            ui.result(r,cx);
        }))
    }
}

/// Where a canceled press is released: outside the viewport, so no link is clicked.
const OUTSIDE_PAGE: (f32, f32) = (-1., -1.);

/// Canonical non-empty, non-zero page identifier from Chromium chrome-state.
fn page_id_value(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                (i > 0).then(|| i.to_string())
            } else if let Some(u) = n.as_u64() {
                (u > 0).then(|| u.to_string())
            } else {
                None
            }
        }
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty() && trimmed != "0" && trimmed != "-1").then(|| trimmed.to_owned())
        }
        _ => None,
    }
}

/// Whether `state` reports a stopped Chromium host process.
pub(super) fn browser_state_stopped(state: &Value) -> bool {
    state["error"].as_str().is_some_and(|e| !e.is_empty())
}

/// Whether a Chromium metadata state transition should clear cached frames,
/// shared GPU textures, and video decoders.
pub(super) fn should_reset_chromium_media(before: &Value, after: &Value) -> bool {
    let had_error = browser_state_stopped(before);
    let has_error = browser_state_stopped(after);
    let pid_changed = before["pid"].is_number()
        && after["pid"].is_number()
        && before["pid"] != after["pid"];
    has_error || (had_error && !has_error) || pid_changed
}

/// WorkspacePane._refresh_chromium_content: suppress the page texture while
/// `capturedPageId` still belongs to a different tab than `chromiumId`, or
/// while the Chromium host process is stopped.
fn suppress_browser_picture(state: &Value) -> bool {
    stale_tab_frame(state) || browser_state_stopped(state)
}

/// WorkspacePane._refresh_chromium_content: suppress the page texture while
/// `capturedPageId` still belongs to a different tab than `chromiumId`.
fn stale_tab_frame(state: &Value) -> bool {
    match (page_id_value(&state["capturedPageId"]), page_id_value(&state["chromiumId"])) {
        (Some(captured), Some(selected)) => captured != selected,
        _ => false,
    }
}

/// ChromiumSession.remote_input's wheel deltas in CSS pixels: a wheel notch
/// scrolls 80, a trackpad its native pixels unscaled, and a finger on a
/// touchscreen carries the page with it (`css` per window pixel).
fn wheel_delta(e: &ScrollEvent, css: [f32; 2]) -> [f32; 2] {
    match e.delta {
        ScrollDelta::Lines(lines) => [-lines.x * 80., -lines.y * 80.],
        ScrollDelta::Pixels(pixels) if e.source == gpui::ScrollSource::Touch => {
            [-f32::from(pixels.x) * css[0], -f32::from(pixels.y) * css[1]]
        }
        ScrollDelta::Pixels(pixels) => [-f32::from(pixels.x), -f32::from(pixels.y)],
    }
}

/// AppKit's finger and momentum phases, as the Chromium host reads them.
fn wheel_phases(phase: TouchPhase) -> (Option<&'static str>, Option<&'static str>) {
    match phase {
        TouchPhase::Started => (Some("began"), None),
        TouchPhase::Moved => (Some("changed"), None),
        TouchPhase::Ended => (Some("ended"), None),
        TouchPhase::Cancelled => (Some("cancelled"), None),
        TouchPhase::MomentumStarted => (None, Some("began")),
        TouchPhase::MomentumMoved => (None, Some("changed")),
        TouchPhase::MomentumEnded => (None, Some("ended")),
        TouchPhase::Unphased => (None, None),
    }
}

/// Seconds on this client's monotonic clock: the host keeps their spacing.
fn wheel_clock() -> f64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

#[cfg(test)]
mod wheel_tests {
    use super::{wheel_delta, wheel_phases};
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};

    #[test]
    fn wheels_trackpads_and_fingers_scroll_like_reference() {
        let notch = ScrollEvent { delta: ScrollDelta::Lines(point(0., 1.5)), ..Default::default() };
        assert_eq!(wheel_delta(&notch, [2., 2.]), [-0., -120.]);
        let trackpad = ScrollEvent { delta: ScrollDelta::Pixels(point(px(3.), px(-4.))), ..Default::default() };
        assert_eq!(wheel_delta(&trackpad, [2., 2.]), [-3., 4.], "native pixels, unscaled");
        let finger = ScrollEvent { source: ScrollSource::Touch, ..trackpad };
        assert_eq!(wheel_delta(&finger, [2., 0.5]), [-6., 2.]);
        assert_eq!(wheel_phases(TouchPhase::Started), (Some("began"), None));
        assert_eq!(wheel_phases(TouchPhase::MomentumMoved), (None, Some("changed")));
        assert_eq!(wheel_phases(TouchPhase::Unphased), (None, None));
    }

    #[test]
    fn wheel_phases_cover_all_pan_and_momentum_transitions_with_symmetric_deltas() {
        assert_eq!(wheel_phases(TouchPhase::Moved), (Some("changed"), None));
        assert_eq!(wheel_phases(TouchPhase::Ended), (Some("ended"), None));
        assert_eq!(wheel_phases(TouchPhase::Cancelled), (Some("cancelled"), None));
        assert_eq!(wheel_phases(TouchPhase::MomentumStarted), (None, Some("began")));
        assert_eq!(wheel_phases(TouchPhase::MomentumEnded), (None, Some("ended")));

        let down = ScrollEvent {
            delta: ScrollDelta::Pixels(point(px(0.001), px(-4.0))),
            ..Default::default()
        };
        let up = ScrollEvent {
            delta: ScrollDelta::Pixels(point(px(-0.001), px(4.0))),
            ..Default::default()
        };
        assert_eq!(wheel_delta(&down, [2., 2.]), [-0.001, 4.0]);
        assert_eq!(wheel_delta(&up, [2., 2.]), [0.001, -4.0]);
    }

    #[test]
    fn stale_tab_frame_hides_mismatched_captured_page() {
        use serde_json::json;
        assert!(super::stale_tab_frame(&json!({"capturedPageId": 1, "chromiumId": 2})));
        assert!(super::stale_tab_frame(&json!({"capturedPageId": "1", "chromiumId": "2"})));
        assert!(!super::stale_tab_frame(&json!({"capturedPageId": 2, "chromiumId": 2})));
        assert!(!super::stale_tab_frame(&json!({"capturedPageId": 0, "chromiumId": 2})));
        assert!(!super::stale_tab_frame(&json!({"capturedPageId": -1, "chromiumId": 2})));
        assert!(!super::stale_tab_frame(&json!({"chromiumId": 2})));
    }

    #[test]
    fn stopped_chromium_suppresses_picture_and_resets_media_across_lifecycle() {
        use serde_json::{Value, json};

        let stopped = json!({"chromiumId": -1, "error": "exit 9"});
        let running = json!({"capturedPageId": 2, "chromiumId": 2, "pid": 100, "error": ""});
        let restarted = json!({"capturedPageId": 2, "chromiumId": 2, "pid": 200, "error": ""});

        assert!(!super::stale_tab_frame(&stopped));
        assert!(super::suppress_browser_picture(&stopped));
        assert!(!super::suppress_browser_picture(&running));
        assert!(super::suppress_browser_picture(&json!({"capturedPageId": 1, "chromiumId": 2, "error": ""})));

        assert!(super::should_reset_chromium_media(&running, &stopped));
        assert!(super::should_reset_chromium_media(&stopped, &running));
        assert!(super::should_reset_chromium_media(&running, &restarted));
        assert!(super::should_reset_chromium_media(&Value::Null, &stopped));
        assert!(!super::should_reset_chromium_media(&running, &running));
        assert!(!super::should_reset_chromium_media(&Value::Null, &running));
    }

    #[test]
    fn option_characters_type_into_the_page_only_on_macos() {
        use super::{key::cdp_key, key_text};
        use gpui::{Keystroke, Modifiers};

        let text = |key: &str, key_char: Option<&str>, modifiers: Modifiers, macos: bool| {
            let stroke = Keystroke { modifiers, key: key.into(), key_char: key_char.map(Into::into) };
            let (name, _) = cdp_key(&stroke.key, stroke.key_char.as_deref());
            key_text(&stroke, name, macos).map(str::to_owned)
        };
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        for (key, typed) in [("g", "©"), ("l", "@")] {
            assert_eq!(text(key, Some(typed), alt, true).as_deref(), Some(typed));
            assert_eq!(text(key, Some(typed), alt, false), None);
            for chord in [Modifiers { control: true, ..alt }, Modifiers { platform: true, ..alt }] {
                assert_eq!(text(key, Some(typed), chord, true), None);
            }
        }
        // Option+arrow and touch-bar Alt chords carry no text.
        assert_eq!(text("left", None, alt, true), None);
        assert_eq!(text("g", None, alt, true), None);
        assert_eq!(text("tab", Some("\t"), alt, true), None);
        for macos in [false, true] {
            assert_eq!(text("g", Some("g"), Modifiers::default(), macos).as_deref(), Some("g"));
            assert_eq!(text("enter", Some("\n"), Modifiers::default(), macos).as_deref(), Some("\r"));
        }
    }

    #[test]
    fn editing_command_maps_platform_shortcuts_and_preserves_shift_chords() {
        use super::{editing_command, modifiers};
        use gpui::{Keystroke, Modifiers};

        let stroke = |key: &str, mods: Modifiers| Keystroke {
            modifiers: mods,
            key: key.into(),
            key_char: None,
        };
        assert_eq!(modifiers(Modifiers::default()), 0);
        assert_eq!(modifiers(Modifiers { alt: true, ..Modifiers::default() }), 1);
        assert_eq!(modifiers(Modifiers { control: true, ..Modifiers::default() }), 2);
        assert_eq!(modifiers(Modifiers { platform: true, ..Modifiers::default() }), 4);
        assert_eq!(modifiers(Modifiers { shift: true, ..Modifiers::default() }), 8);
        assert_eq!(
            modifiers(Modifiers { alt: true, control: true, platform: true, shift: true, ..Modifiers::default() }),
            15
        );

        let primary = if cfg!(target_os = "macos") {
            Modifiers { platform: true, ..Modifiers::default() }
        } else {
            Modifiers { control: true, ..Modifiers::default() }
        };
        let primary_shift = Modifiers { shift: true, ..primary };

        for (key, mods, expected) in [
            ("a", primary, Some("selectAll")),
            ("c", primary, Some("copy")),
            ("x", primary, Some("cut")),
            ("v", primary, Some("paste")),
            ("z", primary, Some("undo")),
            ("z", primary_shift, Some("redo")),
            // IN-06: shifted shortcuts must not be rewritten to unshifted editing commands.
            ("a", primary_shift, None),
            ("c", primary_shift, None),
            ("v", primary_shift, None),
            ("f", primary_shift, None),
            ("a", Modifiers { alt: true, ..primary }, None),
            ("a", Modifiers { control: true, platform: true, ..Modifiers::default() }, None),
        ] {
            assert_eq!(
                editing_command(&stroke(key, mods)).as_deref(),
                expected,
                "key={key} mods={mods:?}"
            );
        }

        #[cfg(target_os = "macos")]
        {
            let cmd = Modifiers { platform: true, ..Modifiers::default() };
            let cmd_shift = Modifiers { shift: true, ..cmd };
            let ctrl = Modifiers { control: true, ..Modifiers::default() };
            let ctrl_shift = Modifiers { shift: true, ..ctrl };
            let ctrl_alt = Modifiers { alt: true, ..ctrl };
            for (key, mods, expected) in [
                ("left", cmd, Some("moveToBeginningOfLine")),
                ("right", cmd, Some("moveToEndOfLine")),
                ("up", cmd, Some("moveToBeginningOfDocument")),
                ("down", cmd, Some("moveToEndOfDocument")),
                ("left", cmd_shift, Some("moveToBeginningOfLineAndModifySelection")),
                ("right", cmd_shift, Some("moveToEndOfLineAndModifySelection")),
                ("up", cmd_shift, Some("moveToBeginningOfDocumentAndModifySelection")),
                ("down", cmd_shift, Some("moveToEndOfDocumentAndModifySelection")),
                ("backspace", cmd, Some("deleteToBeginningOfLine")),
                ("delete", cmd, Some("deleteToEndOfLine")),
                ("backspace", cmd_shift, None),
                ("delete", cmd_shift, None),
                ("a", ctrl, Some("moveToBeginningOfParagraph")),
                ("e", ctrl, Some("moveToEndOfParagraph")),
                ("a", ctrl_shift, Some("moveToBeginningOfParagraphAndModifySelection")),
                ("a", ctrl_alt, None),
                ("b", ctrl, Some("moveBackward")),
                ("f", ctrl, Some("moveForward")),
                ("p", ctrl, Some("moveUp")),
                ("n", ctrl, Some("moveDown")),
                ("d", ctrl, Some("deleteForward")),
                ("h", ctrl, Some("deleteBackward")),
                ("k", ctrl, Some("deleteToEndOfParagraph")),
                ("t", ctrl, Some("transpose")),
                ("k", ctrl_shift, None),
            ] {
                assert_eq!(
                    editing_command(&stroke(key, mods)).as_deref(),
                    expected,
                    "macOS key={key} mods={mods:?}"
                );
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(
                editing_command(&stroke("a", Modifiers { platform: true, ..Modifiers::default() })),
                None
            );
            assert_eq!(
                editing_command(&stroke("left", Modifiers { control: true, ..Modifiers::default() })),
                None
            );
        }
    }
}

impl Desktop {
    /// The focused pane's address or find field has keyboard focus.
    pub(super) fn text_field_focused(&self) -> bool {
        self.pane.is_some_and(|id| self.browser_editing_chrome(id))
    }
}

#[derive(Default)]
pub struct Address {
    new_page: Option<async_channel::Receiver<u64>>,
    pub(super) pane: Option<u64>,
    pub(super) field: crate::address_field::Field,
    pub(super) history: crate::address_field::History,
    /// Where the in-app Cut/Copy/Paste menu opened.
    pub(super) menu: Option<Point<Pixels>>,
    /// The field's horizontal scroll and its last laid-out text box.
    pub(super) scroll: std::rc::Rc<std::cell::Cell<f32>>,
    pub(super) bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) font_size: std::cell::Cell<Pixels>,
    /// History suggestions under the field: (url, label), the row Up/Down
    /// selected, and the sequence that makes an older answer stale.
    suggestions: Vec<(String, String)>,
    suggestion: Option<usize>,
    query: u64,
}

impl Address {
    /// Whether `query` is still the latest question from pane `id`'s field.
    fn asks(&self, id: u64, query: u64) -> bool {
        self.query == query && self.pane == Some(id)
    }

    /// Lists the answer to `query`, unless the text changed or the field closed since.
    fn answered(&mut self, id: u64, query: u64, rows: impl FnOnce() -> Vec<(String, String)>) -> bool {
        if !self.asks(id, query) {
            return false;
        }
        self.suggestions = rows();
        self.suggestion = None;
        true
    }

    /// Up and Down go around the list; the first press starts at its near end.
    fn step_suggestion(&mut self, forward: bool) {
        let rows = self.suggestions.len();
        if rows == 0 {
            return;
        }
        self.suggestion = Some(match self.suggestion {
            Some(i) if forward => (i + 1) % rows,
            Some(i) => (i + rows - 1) % rows,
            None if forward => 0,
            None => rows - 1,
        });
    }

    fn hide_suggestions(&mut self) {
        self.query += 1;
        self.suggestions.clear();
        self.suggestion = None;
    }
}

#[cfg(test)]
mod address_list_tests {
    use super::Address;

    fn rows(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| (format!("https://example.com/{i}"), format!("Page {i}"))).collect()
    }

    #[test]
    fn an_answer_to_an_older_text_is_ignored() {
        let mut address = Address { pane: Some(1), query: 4, ..Default::default() };
        assert!(!address.answered(1, 3, || rows(2)), "the text changed since");
        assert!(!address.answered(2, 4, || rows(2)), "another pane's field");
        assert!(address.suggestions.is_empty());
        address.suggestion = Some(1);
        assert!(address.answered(1, 4, || rows(2)));
        assert_eq!((address.suggestions.len(), address.suggestion), (2, None));
        // Escape hides the list; an answer still on its way must not reopen it.
        address.hide_suggestions();
        assert!(!address.answered(1, 4, || rows(2)));
        assert!(address.suggestions.is_empty());
        address = Default::default();
        assert!(!address.answered(1, 0, || rows(2)), "the field closed");
    }

    #[test]
    fn up_and_down_go_around_the_list() {
        let mut address = Address { suggestions: rows(3), ..Default::default() };
        let mut walk = |forward| { address.step_suggestion(forward); address.suggestion };
        assert_eq!([true, true, true, true].map(&mut walk), [Some(0), Some(1), Some(2), Some(0)]);
        assert_eq!([false, false].map(&mut walk), [Some(2), Some(1)]);
        address.suggestion = None;
        address.step_suggestion(false);
        assert_eq!(address.suggestion, Some(2), "Up starts at the last row");
        let mut empty = Address::default();
        empty.step_suggestion(true);
        assert_eq!(empty.suggestion, None);
    }
}

/// A pressed Chromium page tab: a drag once the pointer moves 6 pt.
pub struct PageDrag {
    pane: u64,
    page: u64,
    /// The press in unprojected sheet points, the tab's row position then
    /// (sheet points), and the sheet scale and tab width it was laid out at.
    press: Point<Pixels>,
    origin: f32,
    scale: f32,
    tab_width: f32,
    others: usize,
    /// The tab's row position while it is dragged.
    left: Option<f32>,
    /// The dragged tab's slot among the others.
    drop: usize,
    /// The pointer's last unprojected sheet position.
    pointer: Point<Pixels>,
}

/// Outcome of feeding a captured pointer move into a pressed/dragged page tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageDragMove {
    /// Pressed tab has not crossed the 6 pt drag threshold yet.
    Pending,
    /// Dragged tab moved and should repaint and check edge autoscroll.
    Dragging,
    /// Lost release, another button, or closed tab cleared the drag.
    /// `true` when the strip needs a repaint to settle back.
    Canceled(bool),
}

impl PageDrag {
    /// Advances a pressed or dragged page tab on a captured pointer move.
    /// A move without the left button held cancels the drag (lost release or
    /// another button), matching single-window `pane_drag::tracking_move`.
    fn step_move(
        drag: &mut Option<Self>,
        pressed: Option<MouseButton>,
        at: Point<Pixels>,
        live: &[u64],
        tab_width: f32,
        macos: bool,
    ) -> Option<PageDragMove> {
        if drag.is_none() {
            return None;
        }
        if pane_drag::tracking_move(pressed, macos, false) != pane_drag::TrackingMove::Follow {
            return Some(PageDragMove::Canceled(
                drag.take().is_some_and(|drag| drag.left.is_some()),
            ));
        }
        let active = drag.as_mut()?;
        if !active.reconcile(live, tab_width) {
            *drag = None;
            return Some(PageDragMove::Canceled(true));
        }
        active.motion(at);
        Some(if active.left.is_some() {
            PageDragMove::Dragging
        } else {
            PageDragMove::Pending
        })
    }

    /// The pointer moved: past 6 pt the press becomes a drag that follows it.
    fn motion(&mut self, at: Point<Pixels>) {
        self.pointer = at;
        let dx = f32::from(at.x - self.press.x);
        let dy = f32::from(at.y - self.press.y);
        if self.left.is_none() && dx.hypot(dy) <= 6. {
            return;
        }
        let left = self.origin + dx / self.scale;
        self.left = Some(left);
        self.drop = page_drop(left, self.tab_width, self.others, self.drop);
    }

    /// Reconciles an active drag with Chromium's current live tabs and tab
    /// width. Returns `false` if the dragged tab disappeared so callers cancel
    /// instead of sending a stale `tab-move`.
    fn reconcile(&mut self, live: &[u64], tab_width: f32) -> bool {
        if !live.contains(&self.page) {
            return false;
        }
        self.others = live.len().saturating_sub(1);
        if tab_width.is_finite() && tab_width > 0. {
            self.tab_width = tab_width;
        }
        self.drop = self.drop.min(self.others);
        if let Some(left) = self.left {
            self.drop = page_drop(left, self.tab_width, self.others, self.drop);
        }
        true
    }
}

/// Reorders `order` by placing `page` at `drop`, matching `tab-move`.
fn dropped_page_order(order: &[u64], page: u64, drop: usize) -> Vec<u64> {
    let mut next: Vec<u64> = order.iter().copied().filter(|&id| id != page).collect();
    if order.contains(&page) {
        next.insert(drop.min(next.len()), page);
    }
    next
}

/// Holds the order Chromium will report after `tab-move(page, drop)`.
fn hold_dropped_page(
    strip: &mut browser_tabs::PageStrip,
    live: &[u64],
    page: u64,
    drop: usize,
    now: std::time::Instant,
) {
    let base = strip.shown_order(live, now);
    strip.hold(dropped_page_order(&base, page, drop), now);
}

fn page_drag_autoscroll(pointer_x: Pixels, viewport: (f32, f32), scale: f32) -> f32 {
    let x = (f32::from(pointer_x) - viewport.0) / scale;
    browser_tabs::autoscroll_direction(x, viewport.1 / scale)
}

fn field_local_x(at: Point<Pixels>, bounds: Bounds<Pixels>, scroll: f32) -> Pixels {
    at.x - bounds.origin.x + px(scroll)
}

fn pane_editing_address(active_pane: Option<u64>, address_pane: Option<u64>, id: u64) -> bool {
    active_pane == Some(id) && address_pane == Some(id)
}

fn live_page_ids(state: &Value) -> Vec<u64> {
    state["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["id"].as_u64())
        .collect()
}

/// ChromiumTabStrip._placement: the dragged tab's leading edge crossing a
/// neighbour's midpoint moves it past, wherever the tab was grabbed.
pub fn page_drop(left: f32, tab_width: f32, others: usize, gap: usize) -> usize {
    graffitty_scene_core::tab_strip::midpoint_drop_slot(left, 0., others, tab_width, gap)
}

fn page_strip_layout(
    tab_count: usize,
    available_width: f32,
    closing_available: Option<f32>,
) -> graffitty_scene_core::tab_strip::TabStripLayout {
    use graffitty_scene_core::tab_strip::{LayoutInput, NAVIGATION_BUTTON_WIDTH, layout};
    layout(LayoutInput {
        available_width,
        tab_count,
        external_drop_hint: None,
        min_tab_width: 64.,
        max_tab_width: 240.,
        compact_ordinal_width: None,
        touch: false,
        navigation_width: 2. * NAVIGATION_BUTTON_WIDTH,
        closing_available,
    })
}

/// Captures a Chromium tab's displayed caption, icon, and selected state for
/// live drawing and collapsing close-slot retention.
fn page_snapshot_from(
    page: &Value,
    default_title: &str,
    favicon: Option<Arc<Image>>,
) -> browser_tabs::PageSnapshot {
    let caption = page["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(default_title)
        .to_owned();
    let icon = if page["loading"] == true {
        browser_tabs::PageIcon::Loading
    } else if let Some(image) = favicon {
        browser_tabs::PageIcon::Favicon(image)
    } else {
        browser_tabs::PageIcon::Globe
    };
    browser_tabs::PageSnapshot {
        caption,
        icon,
        selected: page["selected"] == true,
    }
}

/// ChromiumChrome.HISTORY_LIMIT: suggestions ranked by Chrome's omnibox.
const HISTORY_LIMIT: u64 = 8;

/// ChromiumChrome._show_suggestions: "title — url", or the URL alone.
fn suggestions(matches: &Value) -> Vec<(String, String)> {
    matches["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let url = entry["url"].as_str()?;
            let title = entry["title"].as_str().unwrap_or_default().trim();
            Some((url.to_owned(), if title.is_empty() { url.to_owned() } else { format!("{title} — {url}") }))
        })
        .collect()
}

impl Desktop {
    fn browser_address_enter(&mut self, id: u64) {
        self.find.focused = None;
        let url = self.pane_meta(id)["state"]["tabs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["selected"] == true)
            .and_then(|t| t["url"].as_str())
            .unwrap_or_default();
        let mut field = crate::address_field::Field::new(url.into());
        field.select_all();
        self.address = Address { pane: Some(id), field, ..Default::default() };
    }

    fn browser_address(&mut self, id: u64) {
        if !self.metadata.contains_key(&id) { return; }
        let editing = self.address_editing(id);
        self.pane = Some(id);
        self.find.focused = None;
        if editing {
            self.address.field.select_all();
            return;
        }
        self.browser_address_enter(id);
    }

    /// ChromiumTabStrip._update_icon: the page's own favicon (a base64 PNG
    /// under 45000 characters), decoded once per change.
    fn favicon(&self, page_id: u64, page: &Value) -> Option<Arc<Image>> {
        use base64::Engine;
        use std::hash::{Hash, Hasher};
        let key = page["favicon"].as_str().filter(|k| !k.is_empty() && k.len() < 45000)?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        let hash = hasher.finish();
        let mut cache = self.favicons.borrow_mut();
        if let Some((known, image)) = cache.get(&page_id)
            && *known == hash
        {
            return Some(image.clone());
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(key).ok()?;
        if !bytes.starts_with(b"\x89PNG") {
            return None;
        }
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
        cache.insert(page_id, (hash, image.clone()));
        Some(image)
    }

    /// Browser commands return a ticket. Consume the worker result so failures
    /// are visible even for commands whose topology appears to have succeeded.
    pub fn browser_command(
        &mut self,
        id: u64,
        action: &str,
        args: Value,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if matches!(action, "tab-new" | "tab-navigate") {
            self.browser_notice.remove(&id);
        }
        // RemoteChromiumSession: grant foreground activation to Chrome's PID
        // before handing off to a native Windows Chrome window.
        #[cfg(target_os = "windows")]
        if action == "chrome-native"
            && let Some(pid) = self
                .metadata
                .get(&id)
                .and_then(|m| m["state"]["pid"].as_u64())
                .and_then(|p| u32::try_from(p).ok())
                .filter(|&p| p > 0)
        {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
            }
        }
        let notice = notice_for(action);
        let new_page = if action == "tab-new" {
            self.find.focused = None;
            let (sender, receiver) = async_channel::bounded(1);
            self.address = Address {
                pane: Some(id),
                new_page: Some(receiver),
                ..Default::default()
            };
            cx.notify();
            Some(sender)
        } else {
            None
        };
        // ChromiumChrome.refresh: a new tab not ready in 10 s gives up, and
        // the address typed for it is dropped with its page channel.
        let timeout = std::time::Duration::from_secs(if action == "tab-new" { 10 } else { 20 });
        self.browser_request(id, action, args, timeout, cx, move |ui, result, cx| {
            let result = result.and_then(|result| {
                if let Some(sender) = &new_page {
                    let page = result["chromiumId"]
                        .as_u64()
                        .ok_or_else(|| anyhow::anyhow!("Missing new Chromium page"))?;
                    let _ = sender.try_send(page);
                }
                Ok(())
            });
            match result {
                Ok(()) => {}
                // ChromiumChrome._notice: a failed navigation or new
                // tab shows on the info line, opened for it.
                Err(e) if let Some(text) = notice(&e) => {
                    ui.browser_notice.insert(id, ui.label(&text));
                    ui.browser_info.insert(id);
                    cx.notify();
                }
                Err(e) => ui.result(Err(e), cx),
            }
        })
    }

    /// `ChromiumSession.request`: start a command, then poll its ticket every
    /// 25 ms until the worker's result (`done` gets its `result`) or `timeout`.
    pub fn browser_request(
        &mut self,
        id: u64,
        action: &str,
        args: Value,
        timeout: std::time::Duration,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value>, &mut Context<Self>) + 'static,
    ) -> Result<()> {
        self.browser_request_tracked(id, action, args, timeout, cx, done, |_, _| {})
            .map(|_| ())
    }

    /// Like [`Self::browser_request`], reporting whether polling started
    /// (`Ok(false)` when targeting `id` or its owner is blocked) and invoking
    /// `on_cancel` if the polled request is abandoned before producing a result.
    #[allow(clippy::too_many_arguments)]
    fn browser_request_tracked(
        &mut self,
        id: u64,
        action: &str,
        args: Value,
        timeout: std::time::Duration,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value>, &mut Context<Self>) + 'static,
        on_cancel: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) -> Result<bool> {
        if !self.can_target_pane(id) {
            return Ok(false);
        }
        let owner = self
            .metadata
            .get(&id)
            .and_then(|m| m["owner"].as_u64())
            .ok_or_else(|| anyhow::anyhow!("Missing Chromium owner"))?;
        if !self.can_target_pane(owner) {
            return Ok(false);
        }
        let target = pane_id::address(id);
        let mut request = self.connection.client.request_async(
            json!({"type":"rpc","session":owner,"method":"chromium.command",
            "params":{"chromium":target,"action":action,"args":args}}),
        )?;
        let generation = self.connection_generation;
        let workspace = self.workspace.clone();
        let mut done = Some(done);
        let mut on_cancel = Some(on_cancel);
        cx.spawn(async move |ui, cx| {
            let started = std::time::Instant::now();
            let mut ticket = None;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(25))
                    .await;
                let status = ui.update(cx, |ui, cx| {
                    if ui.connection_generation != generation
                        || ui.workspace != workspace
                        || !ui.metadata.contains_key(&id)
                        || !ui.metadata.contains_key(&owner)
                        || ui.transferred_panes.contains(&id)
                        || ui.transferred_panes.contains(&owner)
                    {
                        ui.connection.client.cancel_request(request);
                        if let Some(on_cancel) = on_cancel.take() {
                            on_cancel(ui, cx);
                        }
                        return true;
                    }
                    let result = (|| -> Result<Option<Value>> {
                        if started.elapsed() > timeout {
                            ui.connection.client.cancel_request(request);
                            anyhow::bail!("Chromium command timed out");
                        }
                        if !ui.workspace_media_ready() {
                            return Ok(None);
                        }
                        let Some(reply) = ui.connection.client.take_reply(request) else {
                            return Ok(None);
                        };
                        let reply = reply?;
                        if ticket.is_none() {
                            ticket = Some(
                                reply["result"]["ticket"]
                                    .as_u64()
                                    .ok_or_else(|| anyhow::anyhow!("Missing Chromium ticket"))?,
                            );
                        } else if !reply["result"].is_null() {
                            if let Some(error) = reply["result"].get("error") {
                                anyhow::bail!(ChromiumError(error_text(error)));
                            }
                            return Ok(Some(reply["result"]["result"].clone()));
                        }
                        request = ui.connection.client.request_async(
                            json!({"type":"rpc","session":owner,"method":"chromium.result",
                            "params":{"chromium":target,"ticket":ticket}}),
                        )?;
                        Ok(None)
                    })();
                    let finished = match result {
                        Ok(None) => return false,
                        Ok(Some(value)) => Ok(value),
                        Err(e) => Err(e),
                    };
                    if let Some(done) = done.take() {
                        done(ui, finished, cx);
                    }
                    true
                });
                if !matches!(status, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
        Ok(true)
    }

    pub fn browser_zoom(&mut self, id: u64, direction: i32, cx: &mut Context<Self>) -> Result<()> {
        self.browser_command(
            id,
            "cdp",
            json!({"method":"Graffitty.zoom","params":{"direction":direction}}),
            cx,
        )
    }

    fn address_line(&self, scale: f32, window: &Window) -> FieldLine {
        let look = self.field_look(self.address.pane.unwrap_or_default(), crate::browser_field::BrowserField::Address);
        field_line(&self.address.field.text, look, px(FONT_SIZE * scale), true, window)
    }

    fn focus_address_at(
        &mut self,
        id: u64,
        displayed: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.metadata.contains_key(&id) {
            return;
        }
        let editing = self.address_editing(id);
        self.click_pane(id, cx);
        self.focus.focus(window, cx);
        if !editing {
            self.browser_address_enter(id);
            self.address.bounds.set(displayed);
            self.address.field.press(self.address.field.text.len(), 1, false);
        }
    }

    /// The byte under window position `at` in the address being edited.
    fn address_index(&self, at: Point<Pixels>, scale: f32, window: &Window) -> usize {
        let bounds = self.address.bounds.get();
        let x = field_local_x(self.unproject_wall(at), bounds, self.address.scroll.get());
        self.address_line(scale, window).closest_index_for_x(x)
    }

    fn address_text(&self, scale: f32, window: &Window) -> Div {
        let look = self.field_look(self.address.pane.unwrap_or_default(), crate::browser_field::BrowserField::Address);
        let size = px(FONT_SIZE * scale);
        self.address.font_size.set(size);
        look_field_text(&self.address.field, look, &self.address.scroll, &self.address.bounds, size, true, window)
    }

    pub(super) fn address_editing(&self, id: u64) -> bool {
        pane_editing_address(self.pane, self.address.pane, id)
    }

    pub fn browser_editing_chrome(&self, id: u64) -> bool {
        self.address.pane == Some(id) || self.find.has_focus(id)
    }

    pub fn chrome_key(
        &mut self,
        id: u64,
        k: &Keystroke,
        action: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        if !self.metadata.contains_key(&id) { return Ok(false); }
        let cmd = if cfg!(target_os = "macos") {
            k.modifiers.platform
        } else {
            k.modifiers.control
        };
        // TabStrip: Escape cancels a tab drag.
        if k.key == "escape" && self.page_drag.as_ref().is_some_and(|d| d.pane == id && d.left.is_some()) {
            if action == input::KeyAction::Press {
                self.page_drag = None;
                cx.notify();
            }
            return Ok(true);
        }
        if self.find_key(id, k, action, cmd, cx)? {
            return Ok(true);
        }
        let current = self.pane_meta(id)["state"]["chromiumId"].as_u64();
        let command = if k.key == "f5" && !cmd && !k.modifiers.alt {
            Some("tab-reload")
        } else if !cfg!(target_os = "macos") && k.modifiers.alt && !cmd && !k.modifiers.shift {
            match k.key.as_str() {
                "left" => Some("tab-back"),
                "right" => Some("tab-forward"),
                _ => None,
            }
        } else if cmd && !k.modifiers.alt {
            match k.key.as_str() {
                "t" if !k.modifiers.shift => Some("tab-new"),
                "r" => Some("tab-reload"),
                "[" if cfg!(target_os = "macos") && !k.modifiers.shift => Some("tab-back"),
                "]" if cfg!(target_os = "macos") && !k.modifiers.shift => Some("tab-forward"),
                // Shift+W and Shift+T belong to the workspace.
                "w" if !k.modifiers.shift => Some("tab-close"),
                _ => None,
            }
        } else {
            None
        };
        if let Some(command) = command {
            if action == input::KeyAction::Press {
                self.address = Default::default();
                if command == "tab-close" {
                    self.close_browser_tab(id, current, cx)?;
                } else {
                    self.browser_command(id, command, json!({"chromium_id":current}), cx)?;
                }
            }
            return Ok(true);
        }
        if cmd && k.key == "l" && !k.modifiers.alt && !k.modifiers.shift {
            if self.is_browser_presenting(id) {
                return Ok(false);
            }
            if action == input::KeyAction::Press {
                self.browser_address(id);
            }
            return Ok(true);
        }
        if self.address.pane != Some(id) {
            if !self.prefix && cmd && !k.modifiers.alt {
                let direction = match k.key.as_str() {
                    "=" | "+" => Some(1),
                    "-" => Some(-1),
                    "0" => Some(0),
                    _ => None,
                };
                if let Some(direction) = direction {
                    if action != input::KeyAction::Release {
                        self.browser_zoom(id, direction, cx)?;
                    }
                    return Ok(true);
                }
                if editing_command(k).is_some() {
                    self.browser_page_key(id, k, action, cx)?;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if action == input::KeyAction::Release {
            return Ok(true);
        }
        let rows = self.address.suggestions.len();
        match k.key.as_str() {
            // ChromiumChrome.handle_shortcut: Escape closes the list first.
            "escape" if rows > 0 => self.hide_suggestions(),
            "escape" => self.address = Default::default(),
            "down" | "up" if rows > 0 => {
                let forward = k.key == "down";
                self.address.step_suggestion(forward);
            }
            "enter" if let Some(i) = self.address.suggestion => self.accept_suggestion(id, i, cx)?,
            // ChromiumChrome: empty text keeps the field focused.
            "enter" if self.address.field.text.trim().is_empty() => {}
            "enter" => self.submit_address(id, cx)?,
            _ => {
                self.field_key((id, crate::browser_field::BrowserField::Address), k, cx);
            }
        }
        Ok(true)
    }

    /// Finish in window capture even if the page strip is no longer painted.
    pub(super) fn finish_browser_page(&mut self, release: pane_drag::LeftRelease, cx: &mut Context<Self>) {
        let Some(mut drag) = self.page_drag.take() else { return };
        if drag.left.is_none() { return; }
        cx.notify();
        let id = drag.pane;
        if release == pane_drag::LeftRelease::Abandon || !self.pane_rects.contains_key(&pane_id::address(id)) {
            return;
        }
        let live = live_page_ids(&self.pane_meta(id)["state"]);
        let width = browser_tabs::with_strip(self.strip_owner, id, |strip| strip.tab_width);
        if !drag.reconcile(&live, width) { return; }
        let now = std::time::Instant::now();
        browser_tabs::with_strip(self.strip_owner, id, |strip| {
            hold_dropped_page(strip, &live, drag.page, drag.drop, now);
        });
        let result = self.browser_command(id, "tab-move", json!({"chromium_id": drag.page, "index": drag.drop}), cx)
            .and_then(|()| self.browser_command(id, "chrome-state", json!({}), cx));
        self.result(result, cx);
    }

    /// Keep tracking the pressed page when a finger drifts outside the strip.
    pub(super) fn move_browser_page(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(id) = self.page_drag.as_ref().map(|drag| drag.pane) else { return };
        let macos = cfg!(target_os = "macos");
        let (live, width) = if pane_drag::tracking_move(event.pressed_button, macos, false)
            == pane_drag::TrackingMove::Follow
        {
            (
                live_page_ids(&self.pane_meta(id)["state"]),
                browser_tabs::with_strip(self.strip_owner, id, |strip| strip.tab_width),
            )
        } else {
            (Vec::new(), 0.)
        };
        let at = self.unproject_wall(event.position);
        match PageDrag::step_move(
            &mut self.page_drag,
            event.pressed_button,
            at,
            &live,
            width,
            macos,
        ) {
            Some(PageDragMove::Dragging) => {
                self.autoscroll_pages(id, cx);
                cx.notify();
            }
            Some(PageDragMove::Canceled(true)) => cx.notify(),
            Some(PageDragMove::Pending | PageDragMove::Canceled(false)) | None => {}
        }
    }

    /// TabStrip._process_body: while a dragged page tab's pointer is within
    /// 32 pt of either end of the row, the row scrolls that way at 500 pt/s
    /// and the tab keeps choosing its slot.
    fn autoscroll_pages(&mut self, id: u64, cx: &mut Context<Self>) {
        let owner = self.strip_owner;
        if browser_tabs::with_strip(owner, id, |strip| std::mem::replace(&mut strip.autoscrolling, true)) {
            return;
        }
        cx.spawn(async move |ui, cx| {
            let mut last = std::time::Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let now = std::time::Instant::now();
                let dt = now.saturating_duration_since(last).as_secs_f32().min(0.1);
                last = now;
                let more = ui.update(cx, |ui, cx| {
                    let live = live_page_ids(&ui.pane_meta(id)["state"]);
                    let (viewport, limit, tab_width) = browser_tabs::with_strip(owner, id, |strip| {
                        (strip.viewport, strip.limit, strip.tab_width)
                    });
                    let Some(drag) = ui.page_drag.as_mut().filter(|d| d.pane == id && d.left.is_some()) else { return false };
                    if !drag.reconcile(&live, tab_width) {
                        ui.page_drag = None;
                        cx.notify();
                        return false;
                    }
                    let direction = page_drag_autoscroll(drag.pointer.x, viewport, drag.scale);
                    if direction == 0. {
                        return false;
                    }
                    let entry = ui.page_scroll.get_mut().entry(id).or_insert((0., None));
                    let before = entry.0;
                    entry.0 = (before + direction * browser_tabs::AUTOSCROLL_SPEED * dt).clamp(0., limit);
                    // The tab stays under the pointer as the row moves.
                    drag.origin += entry.0 - before;
                    let at = drag.pointer;
                    drag.motion(at);
                    cx.notify();
                    true
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
            let _ = ui.update(cx, |ui, _| {
                if ui.metadata.contains_key(&id) {
                    browser_tabs::with_strip(owner, id, |strip| strip.autoscrolling = false);
                }
            });
        })
        .detach();
    }

    /// Navigate to the typed address; a new tab waits for its page first.
    fn submit_address(&mut self, id: u64, cx: &mut Context<Self>) -> Result<()> {
        let address = std::mem::take(&mut self.address);
        let text = address.field.text.clone();
        if let Some(created) = address.new_page {
            cx.spawn(async move |ui, cx| {
                if let Ok(page) = created.recv().await {
                    let _ = ui.update(cx, |ui, cx| {
                        let result = ui.browser_command(id, "tab-navigate", json!({"text":text,"chromium_id":page}), cx);
                        ui.result(result, cx);
                    });
                }
            })
            .detach();
        } else {
            self.browser_command(id, "tab-navigate", json!({"text":text}), cx)?;
        }
        Ok(())
    }

    /// ChromiumChrome._accept_suggestion: the URL replaces the text and loads.
    fn accept_suggestion(&mut self, id: u64, index: usize, cx: &mut Context<Self>) -> Result<()> {
        let Some((url, _)) = self.address.suggestions.get(index).cloned() else { return Ok(()) };
        self.address.field = crate::address_field::Field::new(url);
        self.submit_address(id, cx)
    }

    fn hide_suggestions(&mut self) {
        self.address.hide_suggestions();
    }

    /// ChromiumChrome._query_history: ask the page's profile 80 ms after the
    /// last edit; typing on or leaving the field makes the answer stale.
    pub(super) fn query_history(&mut self, id: u64, cx: &mut Context<Self>) {
        self.address.query += 1;
        let query = self.address.query;
        cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
            let _ = ui.update(cx, |ui, cx| {
                if !ui.address.asks(id, query) {
                    return;
                }
                let text = ui.address.field.text.clone();
                if text.trim().is_empty() {
                    ui.hide_suggestions();
                    cx.notify();
                    return;
                }
                let request = ui.browser_request(
                    id,
                    "history-query",
                    json!({"text": text, "limit": HISTORY_LIMIT}),
                    std::time::Duration::from_secs(3),
                    cx,
                    move |ui, result, cx| {
                        if ui.address.answered(id, query, || result.map(|r| suggestions(&r)).unwrap_or_default()) {
                            cx.notify();
                        }
                    },
                );
                if request.is_err() {
                    ui.hide_suggestions();
                }
            });
        })
        .detach();
    }

    fn close_browser_tab(
        &mut self,
        id: u64,
        page_id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(state) = self.metadata.get(&id).map(|pane| &pane["state"]) else {
            return Ok(());
        };
        let Some(tabs) = state["tabs"].as_array() else {
            return Ok(());
        };
        let Some(page_id) = page_id.filter(|page| tabs.iter().any(|t| t["id"].as_u64() == Some(*page))) else {
            return Ok(());
        };
        if self.address.pane == Some(id)
            && state["chromiumId"].as_u64() == Some(page_id)
        {
            self.address = Default::default();
        }
        if tabs.len() == 1 {
            self.prompt_close(WorkspaceTarget::Pane(id));
            return Ok(());
        }
        self.browser_command(id, "tab-close", json!({"chromium_id":page_id}), cx)
    }

    fn hold_page_widths_after_close(&self, id: u64, tab_width: f32, touch: bool, cx: &mut Context<Self>) {
        // Closing the sole tab prompts to close the pane instead of collapsing a tab.
        if self.pane_meta(id)["state"]["tabs"].as_array().is_none_or(|tabs| tabs.len() <= 1) {
            return;
        }
        let owner = self.strip_owner;
        let deadline = browser_tabs::with_strip(owner, id, |strip| strip.request_close(tab_width, touch, std::time::Instant::now()));
        if let Some(mut due) = deadline {
            cx.spawn(async move |ui, cx| {
                loop {
                    cx.background_executor().timer(due.saturating_duration_since(std::time::Instant::now())).await;
                    let next = ui.update(cx, |ui, cx| {
                        let live = live_page_ids(&ui.pane_meta(id)["state"]);
                        let dragging = ui.page_drag.as_ref().is_some_and(|drag| {
                            drag.pane == id && drag.left.is_some() && live.contains(&drag.page)
                        });
                        let next = browser_tabs::touch_deadline_elapsed(owner, id, due, dragging, std::time::Instant::now());
                        cx.notify();
                        next
                    });
                    let Ok(Some(next)) = next else { break };
                    due = next;
                }
            }).detach();
        }
    }

    /// ChromiumChrome: a tab strip with the tab-list menu, connected tabs
    /// and a new-tab button, then Back, Forward, Reload, the address field,
    /// Open in Chrome and More options. Sizes are sheet points, scaled with
    /// the pane.
    pub fn browser_bar(&self, id: u64, width: f32, scale: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let owner = self.strip_owner;
        let s = |v: f32| px(v * scale);
        let state = &self.pane_meta(id)["state"];
        let pages = state["tabs"].as_array().map(Vec::as_slice).unwrap_or_default();
        let selected_page = pages.iter().find(|p| p["selected"] == true);
        let density = window.scale_factor() * scale;
        let icon = |kind: &str, alpha: f32, cx: &App| {
            let color = graffitty_mods::Color { a: alpha, ..chrome_ink() };
            mod_panel::svg_icon(&chrome_icon(kind), color, [16., 16.], density.max(1.), false, cx)
                .map(|image| img(image).size(s(16.)).into_any_element())
                .unwrap_or_else(|| div().into_any_element())
        };
        let sheet_width = width / scale;
        // TabStrip: 8 pt margins, the 28 pt menu button and an 8 pt gap before
        // the tabs, then an 8 pt gap and the 28 pt new-tab button.
        let available = (sheet_width - 16. - 36. - 36.).max(0.);
        let now = std::time::Instant::now();
        // TabStrip.commit_drag: a dropped order shows until Chromium reports it.
        let live = live_page_ids(state);
        let shown = browser_tabs::with_strip(owner, id, |strip| strip.shown_order(&live, now));
        // TabStrip._fit & TabStripNavigation.layout: shared width and overflow geometry.
        let closing_available = browser_tabs::with_strip(owner, id, |strip| {
            strip.prepare_close(&shown, now);
            strip.closing_available()
        });
        let strip_layout = page_strip_layout(pages.len(), available, closing_available);
        let tab_width = strip_layout.tab_width;
        let overflow = strip_layout.overflow;
        let viewport = strip_layout.strip_width;
        let slot = strip_layout.stride;
        let content = graffitty_scene_core::tab_strip::settled_content_width(pages.len(), tab_width);
        let selected_id = selected_page.and_then(|p| p["id"].as_u64());
        // TabStrip: dragging shows the others closed up around the drop slot.
        let drag = self
            .page_drag
            .as_ref()
            .filter(|d| d.pane == id && d.left.is_some() && live.contains(&d.page));
        let mut order: Vec<usize> = shown.iter().filter_map(|page| pages.iter().position(|p| p["id"].as_u64() == Some(*page)))
            .filter(|&i| drag.is_none_or(|d| pages[i]["id"].as_u64() != Some(d.page))).collect();
        if let Some(d) = drag
            && let Some(i) = pages.iter().position(|p| p["id"].as_u64() == Some(d.page))
        {
            order.insert(d.drop.min(order.len()), i);
        }
        // Capture each live page's displayed caption, icon, and selected state
        // so collapsing tabs keep drawing them clipped through removal.
        let default_title = self.label("New tab");
        let snapshots: BTreeMap<u64, browser_tabs::PageSnapshot> = pages
            .iter()
            .filter_map(|page| {
                let page_id = page["id"].as_u64()?;
                let favicon = (page["loading"] != true)
                    .then(|| self.favicon(page_id, page))
                    .flatten();
                Some((page_id, page_snapshot_from(page, &default_title, favicon)))
            })
            .collect();
        // TabStrip._process_body: widths and slots tween; the dragged tab
        // follows the pointer.
        let visual: Vec<u64> = order.iter().filter_map(|&i| pages[i]["id"].as_u64()).collect();
        let dragged = drag.map(|d| (d.page, d.left.unwrap_or_default()));
        let (placed, closing, metrics) = browser_tabs::with_strip(owner, id, |strip| {
            let (placed, closing) = strip.layout(
                &visual,
                dragged,
                tab_width,
                |page| snapshots.get(&page).cloned().unwrap_or_default(),
                now,
            );
            let metrics = browser_tabs::animated_metrics(
                &placed,
                &closing,
                drag.map(|d| d.page),
                viewport,
                strip_layout.strip_available,
                content,
            );
            strip.limit = metrics.scroll_limit;
            strip.tab_width = tab_width;
            if strip.active(now) {
                window.request_animation_frame();
            }
            (placed, closing, metrics)
        });
        let animated_viewport = metrics.viewport_width;
        let plus_edge = metrics.plus_edge;
        let scroll_limit = metrics.scroll_limit;
        let scroll = {
            // TabContainer: a newly selected tab scrolls into view, while the
            // animated scroll limit keeps collapsing trailing tabs on screen.
            let mut scrolls = self.page_scroll.borrow_mut();
            let (scroll, seen) = scrolls.entry(id).or_insert((0., None));
            if *seen != selected_id {
                *seen = selected_id;
                if let Some(at) = order.iter().position(|&i| pages[i]["id"].as_u64() == selected_id) {
                    let x = at as f32 * slot;
                    *scroll = graffitty_scene_core::tab_strip::reveal_scroll_offset(
                        *scroll,
                        x,
                        tab_width,
                        animated_viewport,
                        scroll_limit,
                    );
                }
            }
            *scroll = scroll.clamp(0., scroll_limit);
            *scroll
        };
        // A tab's row position (scrolled) and width.
        let tab_place = |index: usize| -> (f32, f32) {
            let page = pages[index]["id"].as_u64();
            placed.iter().find(|p| Some(p.page) == page).map_or((index as f32 * slot - scroll, tab_width), |p| (p.left - scroll, p.width))
        };
        let selected_index = pages.iter().position(|p| p["selected"] == true);
        let selected_place = selected_index.map(&tab_place);
        let tabs_left = 44.;
        let desktop = cx.weak_entity();
        let mut strip = div()
            .id(("page-strip", id))
            .relative()
            .flex_none()
            .w_full()
            .h(s(STRIP_HEIGHT))
            .bg(rgb(TOOLBAR))
            .child(canvas(|_, _, _| (), move |b, _, window, _| {
                let chrome = rgb(STRIP);
                let Some((at, selected_width)) = selected_place else {
                    window.paint_quad(fill(b, chrome));
                    return;
                };
                let left = b.left() + px((tabs_left + at) * scale);
                let tab = Bounds::new(point(left, b.top() + px(8. * scale)), size(px(selected_width * scale), px(34. * scale)));
                let viewport = b.left() + px(tabs_left * scale)..b.left() + px((tabs_left + animated_viewport) * scale);
                tab_frame::paint(b, tab, viewport, chrome, scale, window);
            }).absolute().inset_0())
            .child(
                div()
                    .id(("page-menu", id))
                    .role(Role::Button)
                    .aria_label(self.label("Show all tabs"))
                    // TabStripNavigation: the action name is not expanded.
                    .tooltip(hint(format!("{} (:ShowAllTabs)", self.label("Show all tabs"))))
                    .absolute()
                    .left(s(8.))
                    .top(s(11.))
                    .size(s(28.))
                    .rounded(s(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(gpui::white().opacity(0.10)))
                    // TabActionStyle: 16% white while pressed.
                    .active(|d| d.bg(gpui::white().opacity(0.16)))
                    .when(self.tab_menu.open && self.lists_pages(id), |d| d.bg(gpui::white().opacity(0.16)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, window, cx| {
                        ui.click_pane(id, cx);
                        ui.focus.focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |ui, e: &ClickEvent, window, cx| {
                        if ui.pane != Some(id) {
                            ui.click_pane(id, cx);
                            ui.focus.focus(window, cx);
                        }
                        // TabStripNavigation: the chevron opens the page list below it.
                        let at = e.position();
                        let anchor = Bounds::new(at - point(px(14.), px(14.)), size(px(28.), px(28.)));
                        ui.toggle_page_menu(id, anchor);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(tab_menu::TabIcon::Chevron.element_sized(16. * scale)),
            );
        let mut layer = div()
            .id(("page-tabs", id))
            .absolute()
            .left(s(tabs_left))
            .top_0()
            .w(s(animated_viewport))
            .h_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |b, _, _| {
                        browser_tabs::with_strip(owner, id, |strip| {
                            strip.viewport = (f32::from(b.left()), f32::from(b.size.width));
                        });
                    },
                    move |b, _, window, _| {
                        // TabStrip._input: closing mode ends when the pointer leaves
                        // the strip plus 60×40 pt, or presses outside it.
                        let origin = [f32::from(b.origin.x), f32::from(b.origin.y)];
                        let extent = [f32::from(b.size.width), f32::from(b.size.height)];
                        let pointer = Rc::new(
                            move |position: Option<Point<Pixels>>,
                                  pressed: bool,
                                  window: &mut Window,
                                  cx: &mut App| {
                                if !browser_tabs::in_close_mode(owner, id) {
                                    return;
                                }
                                let _ = desktop.update(cx, |ui, cx| {
                                    let inside = position.is_some_and(|at| {
                                        let pos = ui.unproject_wall(at);
                                        graffitty_scene_core::tab_strip::in_close_area(
                                            [f32::from(pos.x), f32::from(pos.y)],
                                            origin,
                                            extent,
                                            scale,
                                        )
                                    });
                                    let (changed, waiting) =
                                        browser_tabs::with_strip(owner, id, |strip| {
                                            let changed = strip.pointer(
                                                inside,
                                                pressed,
                                                std::time::Instant::now(),
                                            );
                                            (changed, strip.waiting())
                                        });
                                    if changed {
                                        cx.notify();
                                    } else if waiting {
                                        // Count down the 0.3 s before closing mode ends.
                                        window.request_animation_frame();
                                    }
                                });
                            },
                        );
                        let moved = pointer.clone();
                        let pressed = pointer.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                moved(Some(e.position), false, window, cx);
                            }
                        });
                        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                pressed(Some(e.position), true, window, cx);
                            }
                        });
                        window.on_mouse_event(move |_: &MouseExitEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                pointer(None, false, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_scroll(cx.listener(move |ui, e: &ScrollEvent, win, cx| {
                // ScrollContainer: either wheel axis scrolls the row.
                let delta = e.delta.pixel_delta(win.line_height());
                let step = if delta.x.abs() > delta.y.abs() { delta.x } else { delta.y };
                let entry = ui.page_scroll.get_mut().entry(id).or_insert((0., None));
                entry.0 = (entry.0 - f32::from(step) / scale).clamp(0., scroll_limit);
                cx.stop_propagation();
                cx.notify();
            }));
        // Live and closing tabs share one body. Only live tabs get hover and input.
        let tab_body = |snapshot: &browser_tabs::PageSnapshot,
                        visible_width: f32,
                        width: f32,
                        hover: Option<SharedString>,
                        cx: &App| {
            let narrow = width < graffitty_scene_core::tab_strip::CHROMIUM_NARROW_WIDTH;
            let selected = snapshot.selected;
            let tab_icon = match &snapshot.icon {
                browser_tabs::PageIcon::Favicon(image) => img(image.clone()).size(s(16.)).into_any_element(),
                browser_tabs::PageIcon::Loading => icon("reload", 1., cx),
                browser_tabs::PageIcon::Globe => icon("globe", 1., cx),
            };
            div()
                .w(s(width))
                .h(s(34.))
                .overflow_hidden()
                .flex()
                .items_center()
                .when(narrow && !selected, |d| d.justify_center())
                .pl(s(if narrow { 6. } else { 10. }))
                .pr(s(if narrow && !selected { 6. } else { 30. }))
                .gap(s(8.))
                .when_some(hover.filter(|_| !selected), |d, group| d.child(
                    div().absolute().left(s(3.)).right(s(3.)).top(s(2.)).bottom(s(6.)).rounded(s(12.))
                        .group_hover(group, |d| d.bg(gpui::white().opacity(0.07)))))
                .when(visible_width >= 64., |d| d.child(tab_icon))
                .when(!narrow, |d| d.child(
                    div().flex_1().min_w_0().truncate()
                        .font_family(pane_header::TITLE_FONT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(s(FONT_SIZE))
                        .text_color(rgb(if selected { 0xffffff } else { 0xdfdfdf }))
                        .child(snapshot.caption.clone())))
        };
        for slot in &closing {
            if slot.width <= 0. || slot.from_width <= 0. {
                continue;
            }
            // Clip the original body without refitting its contents as the slot shrinks.
            layer = layer.child(
                div()
                    .absolute()
                    .left(s(slot.left - scroll))
                    .top(s(8.))
                    .w(s(slot.width))
                    .h(s(34.))
                    .overflow_hidden()
                    .child(tab_body(&slot.snapshot, slot.width, slot.from_width, None, cx)
                        .when(slot.snapshot.selected, |d| {
                            d.bg(rgb(TOOLBAR)).rounded_tl(s(12.)).rounded_tr(s(12.))
                        })),
            );
        }
        // The dragged tab paints last, over the others.
        let mut painted = order.clone();
        painted.sort_by_key(|&i| drag.is_some_and(|d| pages[i]["id"].as_u64() == Some(d.page)));
        for index in painted {
            let page = &pages[index];
            let Some(page_id) = page["id"].as_u64() else { continue };
            let snapshot = &snapshots[&page_id];
            let selected = snapshot.selected;
            let (left, width) = tab_place(index);
            let close_vis = graffitty_scene_core::tab_strip::chromium_close_visibility(
                width,
                64.,
                selected,
                false,
                self.touch.enabled,
            );
            let shows_close = close_vis.always_visible;
            let mounts_close = close_vis.mounted;
            let group = SharedString::from(format!("page-{id}-{page_id}"));
            let dragged = drag.is_some_and(|d| d.page == page_id);
            let others = pages.len().saturating_sub(1);
            let visual_slot = order.iter().position(|&i| i == index).unwrap_or(index);
            layer = layer.child(
                tab_body(snapshot, width, width, Some(group.clone()), cx)
                    .id(group.clone())
                    .when(dragged, |d| d.occlude())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                        // TabStrip._tab_input: the press selects the tab, so a
                        // dragged tab is the selected one.
                        // Pane activation runs in the parent pane's Left mouse-down
                        // handler (`click_pane` + `focus.focus`); setting `ui.pane`
                        // early would hide the pane switch from `click_pane`.
                        ui.address = Default::default();
                        ui.find.focused = None;
                        let r = ui.browser_command(id, "tab-select", json!({"chromium_id":page_id}), cx);
                        ui.result(r, cx);
                        cx.notify();
                        let at = ui.unproject_wall(e.position);
                        ui.page_drag = Some(PageDrag {
                            pane: id,
                            page: page_id,
                            press: at,
                            origin: left + scroll,
                            scale,
                            tab_width,
                            others,
                            pointer: at,
                            left: None,
                            drop: visual_slot,
                        });
                    }))
                    // ChromiumTabStrip._update_icon: title, then URL.
                    .tooltip(hint(format!("{}\n{}",
                        page["title"].as_str().map_or_else(|| self.label("New tab"), str::to_owned),
                        page["url"].as_str().unwrap_or_default())))
                    .group(group.clone())
                    .absolute()
                    .left(s(left))
                    .top(s(8.))
                    .cursor_pointer()
                    .when(mounts_close, |d| d.child(
                        div()
                            .id(SharedString::from(format!("page-close-{id}-{page_id}")))
                            .role(Role::Button)
                            .aria_label(self.label("Close tab"))
                            .absolute()
                            .right(s(4.))
                            .top(s(5.))
                            .size(s(24.))
                            .rounded(s(12.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|d| d.bg(gpui::white().opacity(0.10)))
                    // TabActionStyle: 16% white while pressed.
                    .active(|d| d.bg(gpui::white().opacity(0.16)))
                            .when(!shows_close, |d| d.opacity(0.).group_hover(group.clone(), |d| d.opacity(1.)))
                            .child(icon("close", 1., cx))
                            // The × is its own button: no select, no drag.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                cx.stop_propagation();
                                ui.hold_page_widths_after_close(id, tab_width, ui.touch.enabled, cx);
                                let result = ui.close_browser_tab(id, Some(page_id), cx);
                                ui.result(result, cx);
                                cx.notify();
                            }))))
                    // TabStrip: a middle press closes the tab, as its × does.
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |ui, _, _, cx| {
                        cx.stop_propagation();
                        ui.hold_page_widths_after_close(id, tab_width, ui.touch.enabled, cx);
                        let result = ui.close_browser_tab(id, Some(page_id), cx);
                        ui.result(result, cx);
                        cx.notify();
                    })),
            );
        }
        strip = strip.child(layer);
        if overflow {
            // TabStripNavigation: ‹ › scroll by 70% of the row, after the + button.
            let at_start = scroll <= 0.;
            let at_end = scroll >= scroll_limit - 1.;
            for (n, (glyph, label, disabled, sign)) in [("‹", "Scroll tabs left", at_start, -1.), ("›", "Scroll tabs right", at_end, 1.)].into_iter().enumerate() {
                strip = strip.child(
                    div()
                        .id(SharedString::from(format!("page-scroll-{id}-{n}")))
                        .role(Role::Button)
                        .aria_label(self.label(label))
                        .tooltip(hint(self.label(label)))
                        .absolute()
                        .left(s(tabs_left + viewport + 36. + n as f32 * 28.))
                        .top_0()
                        .w(s(28.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(s(FONT_SIZE))
                        .text_color(rgb(0xdfdfdf))
                        .when(disabled, |d| d.opacity(0.4))
                        .when(!disabled, |d| {
                            d.cursor_pointer().hover(|d| d.bg(gpui::white().opacity(0.10))).on_click(cx.listener(move |ui, _, _, cx| {
                                let entry = ui.page_scroll.get_mut().entry(id).or_insert((0., None));
                                entry.0 = (entry.0 + sign * viewport * 0.7).clamp(0., scroll_limit);
                                cx.notify();
                            }))
                        })
                        .child(glyph),
                );
            }
        }
        strip = strip.child(
            div()
                .id(("page-new", id))
                .role(Role::Button)
                .aria_label(self.label("New tab"))
                .absolute()
                // TabStrip.place_plus: a 32 pt round action half an action gap
                // after the last tab.
                .left(s(tabs_left + plus_edge - 3. + 5.))
                .top(s(9.))
                .size(s(32.))
                .rounded(s(16.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(gpui::white().opacity(0.10)))
                    // TabActionStyle: 16% white while pressed.
                    .active(|d| d.bg(gpui::white().opacity(0.16)))
                .child(icon("plus", 1., cx))
                .on_click(cx.listener(move |ui, _, window, cx| {
                    if ui.pane != Some(id) {
                        ui.click_pane(id, cx);
                        ui.focus.focus(window, cx);
                    }
                    let r = ui.browser_command(id, "tab-new", json!({}), cx);
                    ui.result(r, cx);
                })),
        );

        let loading = selected_page.is_some_and(|p| p["loading"] == true);
        let can = |field: &str| selected_page.is_some_and(|p| p[field] == true);
        #[cfg(target_os = "windows")]
        let windows_gpu_ready = self.gpu.is_active(id);
        #[cfg(not(target_os = "windows"))]
        let windows_gpu_ready = true;
        let native = show_native_button(
            self.touch.enabled,
            cfg!(any(target_os = "ios", target_os = "android")),
            self.connection.client.is_remote(),
            cfg!(any(target_os = "macos", windows)),
            windows_gpu_ready,
            state,
        );
        let shown = fit_navigation(native, sheet_width);
        let button = |cx: &App, name: &'static str, kind: &str, enabled: bool, visible: bool| {
            // ChromiumChrome._button's accessibility_name.
            let label = match (name, kind) {
                ("back", _) => "Back",
                ("forward", _) => "Forward",
                ("reload", "close") => "Stop loading",
                ("reload", _) => "Reload",
                ("native", _) => "Open all tabs in Chrome",
                ("menu", _) => "More options",
                _ => unreachable!("unknown navigation button"),
            };
            div()
                .id(SharedString::from(format!("{id}-{name}")))
                .role(Role::Button)
                .aria_label(self.label(label))
                .flex_none()
                .when(!visible, |d| d.hidden())
                .size(s(32.))
                .rounded(s(16.))
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(gpui::white().opacity(0.10)))
                    // TabActionStyle: 16% white while pressed.
                    .active(|d| d.bg(gpui::white().opacity(0.16))))
                .child(icon(kind, if enabled { 1. } else { DISABLED_ICON }, cx))
        };
        let entity = cx.entity().downgrade();
        let command = move |action: &'static str| {
            let entity = entity.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                entity.update(cx, |ui, cx| {
                    if ui.pane != Some(id) {
                        ui.click_pane(id, cx);
                        ui.focus.focus(window, cx);
                    }
                    let r = ui.browser_command(id, action, json!({}), cx);
                    ui.result(r, cx);
                }).ok();
            }
        };
        let editing = self.address_editing(id);
        let url = selected_page.and_then(|p| p["url"].as_str()).unwrap_or_default().to_owned();
        let text = if editing { self.address.field.text.clone() } else { url };
        let placeholder = text.is_empty();
        let suggestion_list = (editing && !self.address.suggestions.is_empty()).then(|| {
            // ChromiumChrome.suggestions: an ItemList floating 2 pt below the
            // field, as wide as it, over the page; the field keeps the keys.
            let width = f32::from(self.address.bounds.get().size.width) + 2. * ADDRESS_PADDING * scale;
            let mut list = div()
                .id(("url-suggestions", id))
                .occlude()
                .w(px(width))
                .p(s(6.))
                .flex()
                .flex_col()
                .rounded(s(10.))
                .bg(rgb(0x1b2331))
                .border(s(1.))
                .border_color(rgb(0x3b4350))
                .font_family(pane_header::TITLE_FONT)
                .text_size(s(FONT_SIZE))
                .text_color(rgb(0xe1e7f2));
            for (index, (url, label)) in self.address.suggestions.iter().enumerate() {
                list = list.child(
                    div()
                        .id(("url-suggestion", index))
                        .tooltip(hint(url.clone()))
                        .flex()
                        .items_center()
                        .gap(s(4.))
                        .px(s(4.))
                        .py(s(3.))
                        .rounded(s(4.))
                        .when(self.address.suggestion == Some(index), |d| d.bg(gpui::white().opacity(0.12)))
                        .hover(|d| d.bg(gpui::white().opacity(0.07)))
                        .cursor_pointer()
                        .child(icon("globe", 1., cx))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, _, cx| {
                            cx.stop_propagation();
                            let result = ui.accept_suggestion(id, index, cx);
                            ui.result(result, cx);
                            cx.notify();
                        })),
                );
            }
            div().absolute().left_0().top(s(34.)).child(deferred(anchored().snap_to_window().child(list)).with_priority(2))
        });
        let address_menu = self.field_menu((id, crate::browser_field::BrowserField::Address), cx);
        // The first click is delivered before the focused editor gets a layout.
        // Each rendered pane owns the geometry of its visible URL text.
        let displayed = if editing { self.address.bounds.clone() } else { Default::default() };
        let measured = displayed.clone();
        let left_bounds = displayed.clone();
        let address = div()
            .id(("url", id))
            .relative()
            .children(suggestion_list)
            .children(address_menu)
            .flex_1()
            .min_w(s(100.))
            .h(s(32.))
            .px(s(ADDRESS_PADDING))
            .flex()
            .items_center()
            .rounded(s(14.))
            .bg(rgb(if editing { 0x1b2331 } else { ADDRESS }))
            .when(editing, |d| d.border(s(1.)).border_color(rgb(0x88afff)))
            .cursor_text()
            .font_family(pane_header::TITLE_FONT)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(s(FONT_SIZE))
            .text_color(if placeholder { gpui::Rgba { a: 0.6, ..rgb(0xe1e7f2) } } else { rgb(0xe1e7f2) })
            .child(if editing {
                // The input method types here while the field has focus.
                self.address_text(scale, window)
                    .when(placeholder, |d| d.child(div().absolute().left_0().top_0().child(self.label("Enter URL"))))
                    .child(self.field_input(gpui::TextInputKind::Address, cx))
                    .into_any_element()
            } else {
                div().relative().flex_1().min_w_0().truncate()
                    .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().size_full())
                    .child(if placeholder { self.label("Enter URL") } else { text }).into_any_element()
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                // LineEdit: a click places the caret, two select a word,
                // three everything; only Command-L selects all on entry.
                ui.focus_address_at(id, left_bounds.get(), win, cx);
                let index = ui.address_index(e.position, scale, win);
                ui.address.field.press(index, e.click_count, e.modifiers.shift);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                ui.focus_address_at(id, displayed.get(), win, cx);
                if ui.address.field.selection().is_empty() {
                    let index = ui.address_index(e.position, scale, win);
                    ui.address.field.press(index, 1, false);
                }
                ui.open_field_menu((id, crate::browser_field::BrowserField::Address), e.position, win, cx);
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, win, cx| {
                if e.pressed_button == Some(MouseButton::Left) && ui.address_editing(id) {
                    let index = ui.address_index(e.position, scale, win);
                    ui.address.field.drag_to(index);
                    cx.notify();
                }
            }));
        let nav = div()
            .flex()
            .flex_none()
            .items_center()
            .h(s(NAVIGATION_HEIGHT))
            .px(s(8.))
            .gap(s(4.))
            .bg(rgb(TOOLBAR))
            .child(button(cx, "back", "back", can("can_go_back"), shown[2]).when(can("can_go_back"), |d| d.on_click(command("tab-back"))))
            .child(button(cx, "forward", "forward", can("can_go_forward"), shown[1]).when(can("can_go_forward"), |d| d.on_click(command("tab-forward"))))
            .child(button(cx, "reload", if loading { "close" } else { "reload" }, true, shown[3])
                .on_click(command(if loading { "tab-stop" } else { "tab-reload" })))
            .child(address)
            .when(shown[0], |nav| nav.child(button(cx, "native", "external", true, true)
                .tooltip(hint(self.label("Open all tabs in Chrome")))
                .on_click(command("chrome-native"))))
            .child(button(cx, "menu", "more", true, shown[4])
                .tooltip(hint(format!("{}\n{}", self.label("More options"),
                    self.browser_failure_reason(id).map_or_else(|| self.browser_info_summary(id), str::to_owned))))
                .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, window, cx| {
                    ui.click_pane(id, cx);
                    ui.focus.focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_click(cx.listener(move |ui, e: &ClickEvent, window, cx| {
                    if ui.pane != Some(id) {
                        ui.click_pane(id, cx);
                        ui.focus.focus(window, cx);
                    }
                    let at = e.position();
                    window.prevent_default();
                    ui.open_browser_toolbar_menu(id, point(at.x, at.y + px(14. * scale)), cx);
                    cx.stop_propagation();
                })));
        div().flex().flex_col().flex_none().w_full().child(strip).child(nav)
    }

    /// The line under the address field, `top` px below the pane's top. The pane
    /// draws it after the page: it covers the page without resizing Chromium.
    pub fn browser_info_line(&self, id: u64, top: f32, width: f32, scale: f32, window: &Window) -> Option<Stateful<Div>> {
        if !self.browser_info_open(id) {
            return None;
        }
        let s = |v: f32| px(v * scale);
        let text = self.browser_info_text(id);
        // ChromiumChrome.info autowraps: it grows a line at a time.
        let lines = info_lines(&text, (width - 16. * scale).max(1.), 11. * scale, window);
        Some(div()
            .id(("browser-info", id))
            .absolute()
            .left_0()
            .right_0()
            .top(px(top))
            .h(s(INFO_HEIGHT * lines as f32))
            .bg(rgb(TOOLBAR))
            .px(s(8.))
            .text_size(s(11.))
            .line_height(s(INFO_HEIGHT))
            .text_color(rgb(0xd9e1ef))
            .whitespace_normal()
            .overflow_hidden()
            .child(text))
    }

    /// primary_page_id: the first page this session reported.
    fn browser_primary(&self, id: u64) -> i64 {
        let current = self.pane_meta(id)["state"]["chromiumId"].as_i64().unwrap_or(-1);
        let mut primary = self.browser_primary.borrow_mut();
        if current >= 0 {
            *primary.entry(id).or_insert(current)
        } else {
            primary.get(&id).copied().unwrap_or(-1)
        }
    }

    /// Exposes `stream_pause::browser_paused` to sibling crate modules (e.g. `video.rs`).
    pub(super) fn is_browser_paused(&self, id: u64) -> bool {
        self.browser_paused(id)
    }

    /// ChromiumChrome.refresh: the owner's failure reason, shown verbatim.
    pub(super) fn browser_failure_reason(&self, id: u64) -> Option<&str> {
        self.pane_meta(id)["state"]["error"].as_str().filter(|e| !e.is_empty())
    }

    /// The info line shows while opened, and always over a failure or video error.
    fn browser_info_open(&self, id: u64) -> bool {
        self.browser_info.contains(&id)
            || self.browser_failure_reason(id).is_some()
            || self.video_error(id).is_some()
    }

    /// The info line: a failure reason, else a video error, else a navigation
    /// notice, else the session summary.
    fn browser_info_text(&self, id: u64) -> String {
        if let Some(reason) = self.browser_failure_reason(id) {
            return reason.to_owned();
        }
        if let Some(error) = self.video_error(id) {
            return error.to_owned();
        }
        if let Some(notice) = self.browser_notice.get(&id) {
            return notice.clone();
        }
        self.browser_info_summary(id)
    }

    /// How the page's current picture reached this window, or None before one arrives.
    fn browser_transport(&self, id: u64) -> Option<&'static str> {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if self.gpu.has_frame(id) {
            return Some("GPU");
        }
        self.browsers.get(&id).map(video::Picture::transport)
    }

    /// The info line: presentation, session and agent tab, sandbox state, transport.
    fn browser_info_summary(&self, id: u64) -> String {
        let state = &self.pane_meta(id)["state"];
        let mode = self.label(if state["nativeVisible"] == true { "Native window open" } else { "Embedded" });
        let mut text = self.label("%s · session %d · agent tab %d")
            .replacen("%s", &mode, 1)
            .replacen("%d", &state["sessionId"].as_i64().unwrap_or(-1).to_string(), 1)
            .replacen("%d", &self.browser_primary(id).to_string(), 1);
        if state["chromiumId"].as_i64().is_some_and(|p| p >= 0) && state["sandboxEnabled"] != true {
            text = format!("{text} · {}", self.label("sandbox disabled"));
        }
        if let Some(transport) = self.browser_transport(id) {
            text = format!("{text} · {transport}");
        }
        text
    }

    /// The chrome above the page, in sheet points: strip, navigation row,
    /// and the 2 pt gap before the page (info line overlays the page).
    pub fn browser_chrome_height(&self, _id: u64) -> f32 {
        STRIP_HEIGHT + NAVIGATION_HEIGHT + 2.
    }

}

impl Desktop {
    /// Send the CSS viewport once the page is ready and again after a restart.
    pub(super) fn size_browser_pages(&mut self, extents: &BTreeMap<u64, [f32; 2]>) -> Result<()> {
        if !self.workspace_media_ready() {
            return Ok(());
        }
        for (&id, &extent) in extents {
            let state = self.metadata.get(&id).map(|m| m["state"].clone()).unwrap_or_default();
            let stopped = state["error"].as_str().is_some_and(|e| !e.is_empty());
            if stopped || state["chromiumId"].as_i64().is_none_or(|page| page < 0) {
                self.browser_pages.remove(&id);
                continue;
            }
            if state["nativeVisible"] == true || extent[0] < 64. || extent[1] < 64. { continue; }
            if !self.can_target_pane(id) { continue; }
            let size = self.browser_scale.get(&id).copied().unwrap_or_default().page_size(extent);
            if self.browser_pages.get(&id) == Some(&size) { continue; }
            let Some(owner) = self.metadata.get(&id).and_then(|m| m["owner"].as_u64()) else { continue };
            if !self.can_target_pane(owner) { continue; }
            self.request(json!({"type":"rpc","session":owner,"method":"chromium.command","params":{
                "chromium":pane_id::address(id),"action":"resize","args":{"width":size[0],"height":size[1]}}}))?;
            self.browser_pages.insert(id, size);
        }
        self.browser_pages.retain(|id, _| self.metadata.contains_key(id));
        self.browser_scale.retain(|id, _| self.metadata.contains_key(id));
        Ok(())
    }
}

#[cfg(test)]
mod page_size_tests {
    #[test]
    fn floating_chromium_resize_smoke_extents_preserve_aspect_within_one_percent() {
        let cases = [
            ([900., 650.], [1280, 924]),
            ([360., 800.], [1280, 2844]),
            ([600., 450.], [1280, 960]),
            ([900., 816.], [1280, 1161]),
            ([533., 816.], [1280, 1960]),
        ];
        for (extent, expected) in cases {
            let actual = graffitty_client_core::chromium_presentation::PageScale::default().page_size(extent);
            assert_eq!(actual, expected, "extent {extent:?}");
            let want_aspect = extent[0] / extent[1];
            let got_aspect = actual[0] as f32 / actual[1] as f32;
            assert!(
                (got_aspect - want_aspect).abs() < 0.01,
                "extent {extent:?} aspect {want_aspect} drifted to {got_aspect} ({actual:?})"
            );
        }
    }
}

/// The lines `text` wraps to (Label's AUTOWRAP_WORD_SMART) in `width`.
fn info_lines(text: &str, width: f32, size: f32, window: &Window) -> usize {
    let run = TextRun { len: text.len(), font: window.text_style().font(), color: rgb(0xd9e1ef).into(), background_color: None, underline: None, strikethrough: None };
    window
        .text_system()
        .shape_text(text.to_owned().into(), px(size), &[run], Some(px(width)), None)
        .map_or(1, |lines| lines.iter().map(|line| 1 + line.wrap_boundaries().len()).sum::<usize>().max(1))
}

const STRIP: u32 = 0x20242c;
const TOOLBAR: u32 = 0x3b4350;
const ADDRESS: u32 = 0x161b23;
const STRIP_HEIGHT: f32 = 42.;
const NAVIGATION_HEIGHT: f32 = 40.;
const INFO_HEIGHT: f32 = 16.;
const FONT_SIZE: f32 = 13.;
const FIELD_LINE_RATIO: f32 = 1.4;
const ADDRESS_PADDING: f32 = 6.;
/// The disabled icon modulation over the toolbar, as measured.
const DISABLED_ICON: f32 = 0.41;

/// A tooltip shown after 0.5 s, GPUI's own delay.
pub(super) fn hint(text: String) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    move |_, cx| cx.new(|_| status::Hint(text.clone())).into()
}

fn chrome_ink() -> graffitty_mods::Color {
    graffitty_mods::Color { r: 0xd9 as f32 / 255., g: 0xe1 as f32 / 255., b: 0xef as f32 / 255., a: 1. }
}

/// ChromiumChrome.icon: 16 pt outline icons, 1.4 pt round strokes.
fn chrome_icon(kind: &str) -> String {
    let path = match kind {
        "plus" => r#"<path d="M8 3v10M3 8h10"/>"#,
        "close" => r#"<path d="m4 4 8 8m0-8-8 8"/>"#,
        "back" => r#"<path d="m9 3-5 5 5 5M4 8h9"/>"#,
        "forward" => r#"<path d="m7 3 5 5-5 5M12 8H3"/>"#,
        "reload" => r#"<path d="M13 6a5 5 0 1 0 0 4M13 2v4H9"/>"#,
        "external" => r#"<path d="M9 2h5v5M14 2 7 9M6 3H3v10h10v-3"/>"#,
        "more" => r##"<circle cx="8" cy="3.5" r="1.2" fill="#ffffff" stroke="none"/><circle cx="8" cy="8" r="1.2" fill="#ffffff" stroke="none"/><circle cx="8" cy="12.5" r="1.2" fill="#ffffff" stroke="none"/>"##,
        _ => r#"<circle cx="8" cy="8" r="6"/><ellipse cx="8" cy="8" rx="2.5" ry="6"/><path d="M2 8h12"/>"#,
    };
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="none" stroke="#ffffff" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">{path}</g></svg>"##)
}

/// A Chromium command's own error, as its result reported it.
#[derive(Debug)]
struct ChromiumError(String);

impl std::fmt::Display for ChromiumError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ChromiumError {}

/// ChromiumChrome._navigate: an error's message, else its text.
fn error_text(error: &Value) -> String {
    match error {
        Value::Object(_) => error["message"].as_str().unwrap_or("Chromium could not open the address").to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The info-line notice Graffitty shows for `action` failing with an
/// error: navigation reports its error, a new tab that never became ready
/// asks to try again. Other commands report through the messages panel.
fn notice_for(action: &str) -> impl Fn(&anyhow::Error) -> Option<String> + 'static {
    let action = action.to_owned();
    move |error| match action.as_str() {
        "tab-navigate" => Some(match error.downcast_ref::<ChromiumError>() {
            Some(ChromiumError(text)) => text.clone(),
            None => "Chromium could not open the address".to_owned(),
        }),
        "tab-new" => Some("New tab did not become ready. Please try again.".to_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod notice_tests {
    use super::{ChromiumError, error_text, notice_for};
    use serde_json::json;

    #[test]
    fn failed_navigation_and_new_tabs_show_reference_notices() {
        assert_eq!(error_text(&json!({"message": "Blocked scheme"})), "Blocked scheme");
        assert_eq!(error_text(&json!({})), "Chromium could not open the address");
        assert_eq!(error_text(&json!("Bad URL")), "Bad URL");
        let navigate = notice_for("tab-navigate");
        assert_eq!(navigate(&anyhow::Error::new(ChromiumError("Blocked scheme".into()))).as_deref(), Some("Blocked scheme"));
        assert_eq!(navigate(&anyhow::anyhow!("Chromium command timed out")).as_deref(), Some("Chromium could not open the address"));
        assert_eq!(notice_for("tab-new")(&anyhow::anyhow!("x")).as_deref(), Some("New tab did not become ready. Please try again."));
        assert_eq!(notice_for("tab-close")(&anyhow::anyhow!("x")), None);
    }
}

#[cfg(test)]
mod suggestion_tests {
    use serde_json::json;

    #[test]
    fn history_keeps_the_servers_rank_and_navigation_target_for_same_title_matches() {
        let rows = super::suggestions(&json!({"matches": [
            {"url":"https://example.org/z", "title":"Docs"},
            {"url":"https://example.org/a", "title":"Docs"},
            {"url":"https://example.org/b", "title":"   "}
        ]}));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, "https://example.org/z");
        assert_eq!(rows[1].0, "https://example.org/a");
        assert_eq!(rows[2].1, "https://example.org/b");
    }

    #[test]
    fn suggestions_show_title_then_url_like_reference() {
        let rows = super::suggestions(&json!({"matches": [
            {"url": "https://example.com/", "title": " Example "},
            {"url": "https://bare.example/", "title": ""},
            {"title": "no url"},
        ]}));
        assert_eq!(rows, [
            ("https://example.com/".to_owned(), "Example — https://example.com/".to_owned()),
            ("https://bare.example/".to_owned(), "https://bare.example/".to_owned()),
        ]);
        assert!(super::suggestions(&json!(null)).is_empty());
    }
}

#[cfg(test)]
mod page_drag_tests {
    use super::{PageDrag, PageDragMove, page_drop, page_strip_layout};

    #[test]
    fn a_dragged_tab_passes_a_neighbour_at_its_midpoint() {
        // Tabs 100 wide in 103 slots; three others, dragged from slot 0.
        assert_eq!(page_drop(0., 100., 3, 0), 0);
        assert_eq!(page_drop(52., 100., 3, 0), 0);
        assert_eq!(page_drop(54., 100., 3, 0), 1);
        assert_eq!(page_drop(400., 100., 3, 0), 3);
        assert_eq!(page_drop(-20., 100., 3, 3), 0);
        assert_eq!(page_drop(160., 100., 3, 2), 2);
        assert_eq!(page_drop(150., 100., 3, 2), 1);
    }

    #[test]
    fn overflow_shows_scroll_buttons_at_minimum_width() {
        let fit = page_strip_layout(3, 600., None);
        assert_eq!((fit.strip_width, fit.overflow), (600., false));
        let crowded = page_strip_layout(10, 600., None);
        assert_eq!((crowded.strip_width, crowded.overflow), (544., true));
    }

    #[test]
    fn closing_the_unselected_last_page_keeps_the_strip_scrolled_to_the_right() {
        use crate::browser_tabs::{PageSnapshot, PageStrip, animated_metrics};
        use graffitty_scene_core::tab_strip::{BOUNDS_DURATION, NAVIGATION_BUTTON_WIDTH, settled_content_width};
        use std::time::{Duration, Instant};

        let mut strip = PageStrip::default();
        let available = 200. + 2. * NAVIGATION_BUTTON_WIDTH;
        let ten: Vec<u64> = (1..=10).collect();
        let snapshot = |page: u64| PageSnapshot { selected: page == 9, ..Default::default() };
        let now = Instant::now();
        let layout = page_strip_layout(ten.len(), available, None);
        assert_eq!((layout.tab_width, layout.strip_width), (64., 200.));
        let (placed, closing) = strip.layout(&ten, None, layout.tab_width, snapshot, now);
        let metrics = animated_metrics(&placed, &closing, None, layout.strip_width,
            layout.strip_available, settled_content_width(ten.len(), layout.tab_width));
        let mut scroll = 1000_f32.clamp(0., metrics.scroll_limit);
        assert_eq!(scroll, 467.);

        let close = now + BOUNDS_DURATION;
        assert!(strip.request_close(layout.tab_width, false, close).is_none());
        let nine = &ten[..9];
        for (elapsed, expected) in [(Duration::ZERO, 467.), (BOUNDS_DURATION / 2, 416.75), (BOUNDS_DURATION, 400.)] {
            let at = close + elapsed;
            strip.prepare_close(nine, at);
            assert_eq!(strip.closing_available(), Some(670.));
            let layout = page_strip_layout(nine.len(), available, strip.closing_available());
            let (placed, closing) = strip.layout(nine, None, layout.tab_width, snapshot, at);
            let metrics = animated_metrics(&placed, &closing, None, layout.strip_width,
                layout.strip_available, settled_content_width(nine.len(), layout.tab_width));
            assert_eq!((layout.tab_width, metrics.viewport_width), (64., 200.));
            assert_eq!(closing.is_empty(), elapsed == BOUNDS_DURATION);
            if let Some(slot) = closing.first() {
                assert_eq!(slot.page, 10);
                assert!(!slot.snapshot.selected);
            }
            // Page 9 is already selected, so browser_bar only clamps the existing offset.
            assert_eq!(metrics.scroll_limit, expected);
            scroll = scroll.clamp(0., metrics.scroll_limit);
            assert_eq!(scroll, expected);
            let last = placed.last().unwrap();
            assert_eq!(last.page, 9);
            assert!(last.left >= scroll && last.left + last.width <= scroll + metrics.viewport_width);
        }
    }

    #[test]
    fn narrow_pane_six_to_forty_to_two_tabs_overflow_scroll_reveal_and_restore() {
        use crate::browser_tabs::{PageSnapshot, PageStrip, animated_metrics};
        use graffitty_scene_core::tab_strip::{
            CHROMIUM_NARROW_WIDTH, NAVIGATION_BUTTON_WIDTH, chromium_close_visibility,
            reveal_scroll_offset, settled_content_width,
        };
        use std::time::{Duration, Instant};

        // Mirrors browser_bar() at sheet_width = 550 pt.
        let sheet_width = 550.;
        let tabs_left = 44.;
        let available = sheet_width - 16. - 36. - 36.;

        // 6 tabs compress to fit without overflow arrows; only the selected narrow tab shows Close.
        let six = page_strip_layout(6, available, None);
        assert!(!six.overflow, "6 tabs fit in a 550 pt pane");
        assert!(six.tab_width >= 64. && six.tab_width < CHROMIUM_NARROW_WIDTH, "compressed width: {}", six.tab_width);
        assert!(settled_content_width(6, six.tab_width) <= six.strip_width + 1.);
        let sel_close = chromium_close_visibility(six.tab_width, 64., true, false, false);
        let unsel_close = chromium_close_visibility(six.tab_width, 64., false, true, false);
        assert!(sel_close.always_visible && sel_close.mounted);
        assert!(!unsel_close.visible && !unsel_close.mounted);

        // 40 tabs overflow: scroll arrows fit inside the 550 pt pane, step by 70%, and return to 0.
        let forty = page_strip_layout(40, available, None);
        assert!(forty.overflow, "40 tabs expose overflow scroll arrows");
        let arrows_right = tabs_left + forty.strip_width + 36. + 2. * NAVIGATION_BUTTON_WIDTH;
        assert!(arrows_right <= sheet_width + 1., "overflow controls fit inside pane: {arrows_right}");

        let mut strip = PageStrip::default();
        let t0 = Instant::now();
        let ids_40: Vec<u64> = (1..=40).collect();
        strip.layout(&ids_40, None, forty.tab_width, |_| PageSnapshot::default(), t0);
        let settled = t0 + Duration::from_secs(1);
        let (placed, closing) = strip.layout(&ids_40, None, forty.tab_width, |_| PageSnapshot::default(), settled);
        let content = settled_content_width(ids_40.len(), forty.tab_width);
        let metrics = animated_metrics(&placed, &closing, None, forty.strip_width, forty.strip_available, content);
        assert!(metrics.scroll_limit > 0.);

        let after_next = (0_f32 + metrics.viewport_width * 0.7).clamp(0., metrics.scroll_limit);
        assert!(after_next > 0., "next arrow reveals hidden browser tabs");
        let after_prev = (after_next - metrics.viewport_width * 0.7).clamp(0., metrics.scroll_limit);
        assert_eq!(after_prev, 0., "previous arrow returns to the beginning");

        // Selecting page 40 (index 39) scrolls it completely inside the visible viewport.
        let last_x = 39. * forty.stride;
        let revealed = reveal_scroll_offset(after_prev, last_x, forty.tab_width, metrics.viewport_width, metrics.scroll_limit);
        assert!(last_x >= revealed - 1. && last_x + forty.tab_width <= revealed + metrics.viewport_width + 1.);

        // Closing down to 2 tabs removes overflow arrows and restores full-title width (>= 100 pt).
        let two = page_strip_layout(2, available, None);
        assert!(!two.overflow, "2 tabs remove overflow arrows");
        assert!(two.tab_width >= CHROMIUM_NARROW_WIDTH, "full titles restored: {}", two.tab_width);
    }

    #[test]
    fn page_snapshot_captures_caption_fallback_icon_and_selected_state() {
        use crate::browser_tabs::{PageIcon, PageSnapshot};
        use serde_json::json;
        use std::sync::Arc;

        let favicon = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            b"\x89PNG\r\n\x1a\n".to_vec(),
        ));
        assert_eq!(
            super::page_snapshot_from(
                &json!({"title": "Docs", "selected": true, "loading": false}),
                "New tab",
                Some(favicon.clone()),
            ),
            PageSnapshot {
                caption: "Docs".into(),
                icon: PageIcon::Favicon(favicon.clone()),
                selected: true,
            }
        );
        assert_eq!(
            super::page_snapshot_from(
                &json!({"title": "", "selected": false, "loading": true}),
                "New tab",
                Some(favicon),
            ),
            PageSnapshot {
                caption: "New tab".into(),
                icon: PageIcon::Loading,
                selected: false,
            }
        );
        assert_eq!(
            super::page_snapshot_from(&json!({}), "New tab", None),
            PageSnapshot {
                caption: "New tab".into(),
                icon: PageIcon::Globe,
                selected: false,
            }
        );
    }

    #[test]
    fn shared_chromium_close_visibility_hides_unselected_hit_target_on_touch() {
        let vis = |selected, width, touch| {
            let v = graffitty_scene_core::tab_strip::chromium_close_visibility(
                width, 64., selected, false, touch,
            );
            (v.always_visible, v.mounted)
        };
        assert_eq!(vis(true, 160., false), (true, true));
        assert_eq!(vis(true, 160., true), (true, true));
        assert_eq!(vis(true, 80., false), (true, true));
        assert_eq!(vis(true, 80., true), (true, true));
        assert_eq!(vis(true, 40., false), (false, false));
        assert_eq!(vis(false, 160., false), (false, true));
        assert_eq!(vis(false, 160., true), (false, false));
        assert_eq!(vis(false, 80., false), (false, false));
        assert_eq!(vis(false, 80., true), (false, false));
    }

    #[test]
    fn page_drag_reconcile_cancels_closed_tab_and_updates_remaining_slots() {
        use gpui::{point, px};

        let mut drag = PageDrag {
            pane: 1,
            page: 10,
            press: point(px(10.), px(10.)),
            origin: 0.,
            scale: 1.,
            tab_width: 100.,
            others: 3,
            left: Some(260.),
            drop: 3,
            pointer: point(px(270.), px(10.)),
        };
        // A sibling closing shrinks `others`, updates `tab_width`, and clamps/recomputes `drop`.
        assert!(drag.reconcile(&[10, 20, 30], 140.));
        assert_eq!(drag.others, 2);
        assert_eq!(drag.tab_width, 140.);
        assert_eq!(drag.drop, 2);
        drag.left = Some(180.);
        assert!(drag.reconcile(&[10, 20, 30], 140.));
        assert_eq!(drag.drop, 1);

        // If the dragged tab itself closes mid-drag, reconcile signals cancellation.
        assert!(!drag.reconcile(&[20, 30], 200.));
    }

    #[test]
    fn page_drag_move_cancels_on_lost_release_or_other_button() {
        use gpui::{MouseButton, point, px};

        let make = |left| PageDrag {
            pane: 1,
            page: 10,
            press: point(px(10.), px(10.)),
            origin: 0.,
            scale: 1.,
            tab_width: 100.,
            others: 2,
            left,
            drop: 0,
            pointer: point(px(10.), px(10.)),
        };
        for macos in [false, true] {
            // Lost release during an active drag clears it and requests a repaint to settle.
            let mut drag = Some(make(Some(80.)));
            assert_eq!(
                PageDrag::step_move(&mut drag, None, point(px(90.), px(10.)), &[10, 20, 30], 100., macos),
                Some(PageDragMove::Canceled(true)),
            );
            assert!(drag.is_none());

            // Another button taking over during an active drag cancels it too.
            let mut drag = Some(make(Some(80.)));
            assert_eq!(
                PageDrag::step_move(&mut drag, Some(MouseButton::Right), point(px(90.), px(10.)), &[10, 20, 30], 100., macos),
                Some(PageDragMove::Canceled(true)),
            );
            assert!(drag.is_none());

            // Lost release before crossing the 6 pt threshold clears the press silently.
            let mut drag = Some(make(None));
            assert_eq!(
                PageDrag::step_move(&mut drag, None, point(px(12.), px(10.)), &[10, 20, 30], 100., macos),
                Some(PageDragMove::Canceled(false)),
            );
            assert!(drag.is_none());

            // Normal left drag stays pending within 6 pt, then follows past 6 pt.
            let mut drag = Some(make(None));
            assert_eq!(
                PageDrag::step_move(&mut drag, Some(MouseButton::Left), point(px(12.), px(10.)), &[10, 20, 30], 100., macos),
                Some(PageDragMove::Pending),
            );
            assert_eq!(
                PageDrag::step_move(&mut drag, Some(MouseButton::Left), point(px(70.), px(10.)), &[10, 20, 30], 100., macos),
                Some(PageDragMove::Dragging),
            );
            assert_eq!(drag.as_ref().map(|d| (d.left, d.drop)), Some((Some(60.), 1)));
        }
    }

    #[test]
    fn confirmed_drop_keeps_titles_and_selection_with_the_moved_page() {
        use crate::browser_tabs::PageStrip;
        use serde_json::json;
        use std::{collections::BTreeMap, time::Instant};

        let stale = json!({"tabs": [
            {"id": 1, "title": "A", "selected": true},
            {"id": 2, "title": "B", "selected": false},
            {"id": 3, "title": "C", "selected": false}
        ]});
        let confirmed = json!({"tabs": [stale["tabs"][1], stale["tabs"][2], stale["tabs"][0]]});
        let mut strip = PageStrip::default();
        let now = Instant::now();
        let ids = super::live_page_ids(&stale);
        let snapshots = |state: &serde_json::Value| {
            state["tabs"].as_array().unwrap().iter().map(|page| {
                (page["id"].as_u64().unwrap(), super::page_snapshot_from(page, "New tab", None))
            }).collect::<BTreeMap<_, _>>()
        };
        let initial = snapshots(&stale);
        strip.layout(&ids, None, 100., |page| initial[&page].clone(), now);
        strip.layout(&[2, 3, 1], Some((1, 206.)), 100., |page| initial[&page].clone(), now);
        super::hold_dropped_page(&mut strip, &ids, 1, 2, now);
        for report in [&stale, &confirmed] {
            let order = strip.shown_order(&super::live_page_ids(report), now);
            let current = snapshots(report);
            let (placed, closing) = strip.layout(&order, None, 100., |page| current[&page].clone(), now);
            assert!(closing.is_empty());
            let labels: Vec<_> = placed.iter().map(|slot| {
                let tab = &current[&slot.page];
                (slot.page, tab.caption.as_str(), tab.selected)
            }).collect();
            assert_eq!(labels, [(2, "B", false), (3, "C", false), (1, "A", true)]);
        }
        assert_eq!(strip.shown_order(&ids, now), ids, "confirmation releases the pending order");
    }

    #[test]
    fn page_drag_release_holds_dropped_order_not_stale_painted_order() {
        use crate::browser_tabs::{PageSnapshot, PageStrip};
        use std::time::Instant;

        let mut strip = PageStrip::default();
        let now = Instant::now();
        // Last paint showed tab 1 at slot 1, then a fast move pushed drop to 2 before release.
        strip.layout(&[2, 1, 3], Some((1, 103.)), 100., |_| PageSnapshot::default(), now);
        super::hold_dropped_page(&mut strip, &[1, 2, 3], 1, 2, now);
        assert_eq!(strip.shown_order(&[1, 2, 3], now), [2, 3, 1]);
        // Confirming Chromium's moved order clears the hold immediately instead of masking it.
        assert_eq!(strip.shown_order(&[2, 3, 1], now), [2, 3, 1]);
        assert_eq!(strip.shown_order(&[3, 2, 1], now), [3, 2, 1]);

        // A second drag before Chromium acknowledges the first builds on the pending order.
        super::hold_dropped_page(&mut strip, &[1, 2, 3], 1, 2, now);
        super::hold_dropped_page(&mut strip, &[1, 2, 3], 2, 1, now);
        assert_eq!(strip.shown_order(&[1, 2, 3], now), [3, 2, 1]);
        assert_eq!(strip.shown_order(&[3, 2, 1], now), [3, 2, 1]);
    }

    #[test]
    fn page_drag_release_after_sibling_close_holds_reconciled_drop_order() {
        use crate::browser_tabs::{PageSnapshot, PageStrip};
        use gpui::{point, px};
        use std::time::Instant;

        let mut strip = PageStrip::default();
        let now = Instant::now();
        strip.layout(&[2, 1, 3, 4], Some((1, 260.)), 100., |_| PageSnapshot::default(), now);
        let mut drag = PageDrag {
            pane: 1,
            page: 1,
            press: point(px(10.), px(10.)),
            origin: 0.,
            scale: 1.,
            tab_width: 100.,
            others: 3,
            left: Some(260.),
            drop: 3,
            pointer: point(px(270.), px(10.)),
        };
        let live = [1, 2, 3];
        assert!(drag.reconcile(&live, 140.));
        assert_eq!(drag.drop, 2);
        super::hold_dropped_page(&mut strip, &live, drag.page, drag.drop, now);
        assert_eq!(strip.shown_order(&live, now), [2, 3, 1]);
        assert_eq!(strip.shown_order(&[2, 3, 1], now), [2, 3, 1]);
        assert_eq!(strip.shown_order(&[3, 2, 1], now), [3, 2, 1]);
    }

    #[test]
    fn page_drag_and_address_x_unproject_flat_3d_wall_coordinates() {
        use super::{field_local_x, page_drag_autoscroll};
        use crate::flat_world::Wall;
        use crate::framing::wall_continuous_position;
        use gpui::{Bounds, MouseButton, point, px, size};
        use graffitty_scene_core::glam::Vec2;

        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(1200.), px(800.)));
        let wall = Wall {
            tilt: Vec2::new(0.18, -0.1),
            ..Wall::default()
        };
        let surface = Some((bounds, wall));
        let viewport = (200., 400.);
        let press_sheet = point(px(250.), px(80.));
        let drag_sheet = point(px(330.), px(80.));
        let edge_sheet = point(px(590.), px(80.));

        let press_win = wall.project(bounds, press_sheet).expect("press projects");
        let drag_win = wall.project(bounds, drag_sheet).expect("drag projects");
        let edge_win = wall.project(bounds, edge_sheet).expect("edge projects");
        assert!((f32::from(press_win.x) - f32::from(press_sheet.x)).abs() > 1.);

        let press = wall_continuous_position(surface, press_win);
        let mut drag = Some(PageDrag {
            pane: 1,
            page: 10,
            press,
            origin: 0.,
            scale: 1.,
            tab_width: 100.,
            others: 2,
            left: None,
            drop: 0,
            pointer: press,
        });
        assert_eq!(
            PageDrag::step_move(
                &mut drag,
                Some(MouseButton::Left),
                wall_continuous_position(surface, drag_win),
                &[10, 20, 30],
                100.,
                false,
            ),
            Some(PageDragMove::Dragging),
        );
        let active = drag.as_ref().expect("active drag");
        assert!((active.left.expect("drag left") - 80.).abs() < 0.1);
        assert_eq!(active.drop, 1);

        assert_eq!(
            PageDrag::step_move(
                &mut drag,
                Some(MouseButton::Left),
                wall_continuous_position(surface, edge_win),
                &[10, 20, 30],
                100.,
                false,
            ),
            Some(PageDragMove::Dragging),
        );
        let pointer_x = drag.as_ref().expect("active drag").pointer.x;
        assert_eq!(page_drag_autoscroll(pointer_x, viewport, 1.), 1.);

        let field_bounds = Bounds::new(point(px(240.), px(100.)), size(px(300.), px(24.)));
        let click_sheet = point(px(282.), px(112.));
        let click_win = wall.project(bounds, click_sheet).expect("field click projects");
        let x = field_local_x(wall_continuous_position(surface, click_win), field_bounds, 15.);
        assert!((f32::from(x) - 57.).abs() < 0.1);
        assert_eq!(wall_continuous_position(None, click_sheet), click_sheet);
    }

    #[test]
    fn inactive_pane_address_check_must_not_treat_stale_address_pane_as_editing() {
        use super::pane_editing_address;

        assert!(!pane_editing_address(Some(1), Some(2), 2));
        assert!(pane_editing_address(Some(2), Some(2), 2));
        assert!(!pane_editing_address(Some(2), None, 2));
    }

    #[test]
    fn mobile_and_touch_hide_native_chrome_button_and_navigation_drops_without_info_slot() {
        use serde_json::json;

        let ready = json!({
            "nativeWindowSupported": true,
            "chromiumId": 2,
            "error": ""
        });
        assert!(super::show_native_button(false, false, false, true, true, &ready));
        assert!(!super::show_native_button(true, false, false, true, true, &ready));
        assert!(!super::show_native_button(false, true, false, true, true, &ready));
        assert!(!super::show_native_button(false, false, true, true, true, &ready));
        assert!(!super::show_native_button(false, false, false, false, true, &ready));
        assert!(!super::show_native_button(false, false, false, true, false, &ready));
        assert!(!super::show_native_button(
            false,
            false,
            false,
            true,
            true,
            &json!({"nativeWindowSupported": true, "chromiumId": 2, "error": "boom"}),
        ));
        assert!(!super::show_native_button(
            false,
            false,
            false,
            true,
            true,
            &json!({"nativeWindowSupported": false, "chromiumId": 2, "error": ""}),
        ));
        assert!(!super::show_native_button(
            false,
            false,
            false,
            true,
            true,
            &json!({"nativeWindowSupported": true, "chromiumId": -1, "error": ""}),
        ));
        assert!(super::show_native_button(
            false,
            false,
            false,
            true,
            true,
            &json!({"nativeWindowSupported": true, "chromiumId": 0}),
        ));

        // Wide pane keeps all enabled buttons; mobile/touch omits native even when wide.
        assert_eq!(super::fit_navigation(true, 400.), [true, true, true, true, true]);
        assert_eq!(super::fit_navigation(false, 400.), [false, true, true, true, true]);
        // Narrowing drops native, then forward, back, reload, keeping menu last.
        assert_eq!(super::fit_navigation(true, 260.), [false, true, true, true, true]);
        assert_eq!(super::fit_navigation(false, 224.), [false, false, true, true, true]);
        assert_eq!(super::fit_navigation(false, 188.), [false, false, false, true, true]);
        assert_eq!(super::fit_navigation(false, 152.), [false, false, false, false, true]);
        for native in [false, true] {
            assert_eq!(super::fit_navigation(native, 151.), [false; 5]);
            assert_eq!(super::fit_navigation(native, 152.), [false, false, false, false, true]);
            assert_eq!(super::fit_navigation(native, 188.), [false, false, false, true, true]);
        }
    }

    /// Through the GPUI `PageDrag` adapter across grab points and sheet scales.
    #[test]
    fn page_drag_swaps_at_half_overlap_from_any_grab_point() {
        use gpui::{MouseButton, point, px};

        let live = [10, 20, 30];
        for scale in [1.0_f32, 0.5] {
            for grab in [10.0_f32, 100.0, 190.0] {
                let press = point(px(grab * scale), px(20.));
                let mut drag = Some(PageDrag {
                    pane: 1,
                    page: 10,
                    press,
                    origin: 0.,
                    scale,
                    tab_width: 200.,
                    others: 2,
                    left: None,
                    drop: 0,
                    pointer: press,
                });
                let step = |drag: &mut Option<PageDrag>, x: f32| {
                    let move_state = PageDrag::step_move(
                        drag,
                        Some(MouseButton::Left),
                        point(px(x * scale), px(20.)),
                        &live,
                        200.,
                        false,
                    );
                    assert_eq!(move_state, Some(PageDragMove::Dragging));
                    drag.as_ref().unwrap().drop
                };
                assert_eq!(step(&mut drag, grab + 102.), 0, "below half overlap stays put (grab={grab}, scale={scale})");
                assert_eq!(step(&mut drag, grab + 104.), 1, "half overlap swaps right (grab={grab}, scale={scale})");
                assert_eq!(step(&mut drag, grab + 104.), 1, "stationary drag does not oscillate");
                assert_eq!(step(&mut drag, grab + 99.), 0, "crossing back swaps left");
                assert_eq!(step(&mut drag, grab + 500.), 2, "fast drag crosses multiple tabs");
            }
        }
    }
}

/// Whether the toolbar's "Open all tabs in Chrome" button is shown.
fn show_native_button(
    touch: bool,
    mobile_os: bool,
    remote: bool,
    desktop_native_os: bool,
    gpu_ready: bool,
    state: &Value,
) -> bool {
    !touch
        && !mobile_os
        && !remote
        && desktop_native_os
        && gpu_ready
        && state["nativeWindowSupported"] == true
        && state["chromiumId"].as_i64().is_some_and(|page| page >= 0)
        && state["error"].as_str().is_none_or(str::is_empty)
}

/// _fit_navigation: buttons leave, least needed first, so the address
/// field (at least 100 pt) stays inside a narrow pane.
fn fit_navigation(native: bool, sheet_width: f32) -> [bool; 5] {
    let mut shown = [native, true, true, true, true]; // native, forward, back, reload, menu
    for step in 0..shown.len() {
        let needed = 100. + shown.iter().filter(|v| **v).count() as f32 * 36.;
        if needed <= sheet_width - 16. {
            break;
        }
        shown[step] = false;
    }
    shown
}

/// Paint and candidate positioning share the same scrolled insertion point.
pub(super) fn field_caret(bounds: Bounds<Pixels>, caret: f32, offset: f32) -> Bounds<Pixels> {
    Bounds::new(point(bounds.left() - px(offset) + px(caret), bounds.top()), size(px(1.), bounds.size.height))
}

#[cfg(test)]
mod field_tests {
    use super::{Bounds, field_caret, point, px, size};

    #[test]
    fn the_ime_anchor_preserves_fractional_advances_across_rounded_line_heights() {
        for height in [18., 18.5, 19.] {
            let bounds = Bounds::new(point(px(10.), px(30.)), size(px(150.), px(height)));
            let caret = field_caret(bounds, 215.465, 87.25);
            assert!((caret.left() - px(138.215)).abs() < px(0.001));
            assert_eq!(caret.bottom(), bounds.bottom());
            assert_eq!(field_caret(bounds, 0., -35.).left(), px(45.));
        }
    }
}

/// One line of an edited field as drawn (LineEdit's look applied), its
/// positions in field bytes.
pub(super) struct FieldLine {
    line: ShapedLine,
    map: Vec<(usize, usize)>,
    // In a reversed line the logical start is on the right of its glyph.
    reversed: Vec<(usize, Pixels)>,
}

/// Only use reversed stops when the shaper emitted one descending sequence.
/// A mixed-direction line can have several visual positions for one byte.
fn reversed_stops(line: &ShapedLine) -> Vec<(usize, Pixels)> {
    if line.text.is_ascii() || !line.text.chars().any(|c| c.is_alphabetic() && crate::address_field::strong_rtl(c)) {
        return Vec::new();
    }
    let mut stops = Vec::new();
    let mut next = line.text.len();
    for glyph in line.runs.iter().flat_map(|run| &run.glyphs) {
        if glyph.index > next {
            return Vec::new();
        }
        if glyph.index < next {
            stops.push((next, glyph.position.x));
            next = glyph.index;
        }
    }
    if next != 0 {
        return Vec::new();
    }
    stops.push((0, line.width));
    stops
}

impl FieldLine {
    pub fn x_for_index(&self, byte: usize) -> Pixels {
        let drawn = crate::address_field::drawn_byte(&self.map, byte);
        if self.reversed.is_empty() {
            return self.line.x_for_index(drawn);
        }
        let i = self.reversed.partition_point(|&(at, _)| at > drawn);
        self.reversed[i].1
    }

    pub fn closest_index_for_x(&self, x: Pixels) -> usize {
        let drawn = self.reversed.iter()
            .min_by(|a, b| (a.1 - x).abs().cmp(&(b.1 - x).abs()))
            .map_or_else(|| self.line.closest_index_for_x(x), |&(byte, _)| byte);
        crate::address_field::field_byte(&self.map, drawn)
    }

    pub fn width(&self) -> Pixels {
        self.line.width
    }

    pub fn paint(&self, origin: Point<Pixels>, height: Pixels, window: &mut Window, cx: &mut App) {
        let _ = self.line.paint(origin, height, gpui::TextAlign::Left, None, window, cx);
    }
}

/// One line of an edited field in the chrome's title font.
pub(super) fn field_line(text: &str, look: crate::address_field::Look, size: Pixels, semibold: bool, window: &Window) -> FieldLine {
    let mut style = font(pane_header::TITLE_FONT);
    if semibold {
        style.weight = FontWeight::SEMIBOLD;
    }
    line_with(text, look, style, size, rgb(0xe1e7f2).into(), window)
}

/// [`field_line`] in any font and colour.
pub(super) fn line_with(text: &str, look: crate::address_field::Look, style: Font, size: Pixels, color: Hsla, window: &Window) -> FieldLine {
    let (drawn, map) = crate::address_field::shown(text, look.controls);
    let drawn: SharedString = drawn.into();
    let run = TextRun { len: drawn.len(), font: style, color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(drawn, size, &[run], None);
    FieldLine { reversed: reversed_stops(&line), line, map }
}

/// An edited field (LineEdit): text scrolled to keep the caret in view,
/// the selection in UIAccent.SELECTION and a 1 pt caret.
pub(super) fn field_text(
    field: &crate::address_field::Field,
    scroll: &std::rc::Rc<std::cell::Cell<f32>>,
    bounds: &std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    size: Pixels,
    semibold: bool,
    window: &Window,
) -> Div {
    look_field_text(field, Default::default(), scroll, bounds, size, semibold, window)
}

/// [`field_text`] drawn with `look`: right-aligned when it reads right to
/// left, control characters shown when asked.
pub(super) fn look_field_text(
    field: &crate::address_field::Field,
    look: crate::address_field::Look,
    scroll: &std::rc::Rc<std::cell::Cell<f32>>,
    bounds: &std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    size: Pixels,
    semibold: bool,
    window: &Window,
) -> Div {
    let line = field_line(&field.text, look, size, semibold, window);
    let caret_x = f32::from(line.x_for_index(field.caret));
    let rtl = look.rtl(&field.text);
    let scroll = scroll.clone();
    let bounds = bounds.clone();
    let span = |r: std::ops::Range<usize>| {
        let a = line.x_for_index(r.start);
        let b = line.x_for_index(r.end);
        (a.min(b), a.max(b) - a.min(b))
    };
    let selection = span(field.selection());
    let marked = field.marked.clone().map(span);
    let text_width = f32::from(line.width());
    let shaped = line.line;
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(size * FIELD_LINE_RATIO)
        .line_height(size * FIELD_LINE_RATIO)
        .text_size(size)
        .font_family(pane_header::TITLE_FONT)
        .font_weight(if semibold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
        .overflow_hidden()
        // Resolve the scroll after layout. On first focus the previous width
        // can be zero, and on resize it still belongs to the previous frame.
        .child(canvas(
            move |b, _, _| {
                bounds.set(b);
                let offset = crate::address_field::line_offset(scroll.get(), caret_x, f32::from(b.size.width), text_width, rtl);
                scroll.set(offset);
                px(offset)
            },
            move |b, offset, window, cx| {
                let origin = point(b.left() - offset, b.top());
                let height = b.size.height;
                let (left, width) = selection;
                if width > px(0.) {
                    window.paint_quad(fill(Bounds::new(origin + point(left, px(0.)), gpui::size(width, height)), rgb(0x68408d)));
                }
                let _ = shaped.paint(origin, height, gpui::TextAlign::Left, None, window, cx);
                if let Some((left, width)) = marked {
                    window.paint_quad(fill(Bounds::new(point(origin.x + left, b.bottom() - px(1.)), gpui::size(width, px(1.))), rgb(0xe1e7f2)));
                }
                window.paint_quad(fill(field_caret(b, caret_x, f32::from(offset)), rgb(0xe1e7f2)));
            },
        ).absolute().size_full())
}
