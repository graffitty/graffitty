//! The mobile screen: one native surface, a stack of GPUI windows on it.

use super::{Gestures, MobileDisplay, TouchStage, back_press, back_taken, backspace, keystrokes_for_text};
use gpui::{
    AnyWindowHandle, Bounds, Capslock, DevicePixels, DispatchEventResult, GpuSpecs, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, Pixels, PlatformDisplay, PlatformInput, Point, PromptButton,
    PromptLevel, RequestFrameOptions, Size, TouchEvent, TouchId, TouchPhase, WindowAppearance, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowControls, point, px, size,
};
use gpui::{PlatformAtlas, PlatformInputHandler, PlatformWindow, Scene};
use futures::channel::oneshot;
use raw_window_handle as rwh;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
    time::Instant,
};

/// What the OS glue provides for the screen: its one native surface and
/// the renderer drawing on it.
pub(crate) trait NativeSurface {
    /// `None` while the OS has taken the surface away.
    fn window_handle(&self) -> Option<rwh::RawWindowHandle>;
    fn display_handle(&self) -> rwh::RawDisplayHandle;
    /// Renders the front window's frame. System bars cover the surface
    /// above and left of `origin` (device pixels): the scene starts there.
    fn draw(&self, scene: &Scene, origin: [u32; 2]);
    /// Renders a filtered layer (see `PlatformWindow::filter_layer`).
    fn filter_layer(&self, scene: &Scene, extent: Option<[u64; 2]>, filter: &mut gpui::LayerFilter<'_>) -> Option<gpui::LayerTexture>;
    /// Filters an already-captured layer texture (see `PlatformWindow::filter_cached_layer`).
    fn filter_cached_layer(&self, source: &gpui::LayerTexture, filter: &mut gpui::LayerFilter<'_>) -> Option<gpui::LayerTexture>;
    /// The renderer's atlas, which outlives surface changes.
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas>;
    fn gpu_specs(&self) -> Option<GpuSpecs>;
    /// Shows or hides the on-screen keyboard.
    fn set_keyboard_visible(&self, visible: bool);
    /// What the focused input takes; called before the keyboard shows and
    /// whenever it changes.
    fn set_keyboard_kind(&self, _kind: gpui::TextInputKind) {}
    /// A short vibration ([`Window::haptic`](crate::Window::haptic)).
    fn haptic(&self, _kind: gpui::Haptic) {}
    /// The front window changed (raise, back, new window or top window close),
    /// invalidating any in-flight OS keyboard editor callbacks from the previous window.
    fn front_window_changed(&self) {}
    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }

}

#[derive(Default)]
struct Callbacks {
    request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    input: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    active_status_change: Option<Box<dyn FnMut(bool)>>,
    resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    should_close: Option<Box<dyn FnMut() -> bool>>,
    close: Option<Box<dyn FnOnce()>>,
    appearance_changed: Option<Box<dyn FnMut()>>,
}

pub(crate) struct WindowShared {
    callbacks: RefCell<Callbacks>,
    input_handler: RefCell<Option<PlatformInputHandler>>,
    title: RefCell<String>,
    /// Render everything on the next frame (the window just became visible).
    force_render: Cell<bool>,
    /// A normal window goes behind the others on Back; dialogs and popups close.
    normal: bool,
    handle: AnyWindowHandle,
}

impl WindowShared {
    /// What its focused text input takes; `None` without one.
    fn input_kind(&self) -> Option<gpui::TextInputKind> {
        self.input_handler.try_borrow().ok()?.as_ref().map(PlatformInputHandler::text_input_kind)
    }

    fn raises_keyboard(&self) -> bool {
        self.input_handler.try_borrow().is_ok_and(|handler| handler.as_ref().is_some_and(PlatformInputHandler::raises_keyboard))
    }
}

struct Screen {
    native: Option<Rc<dyn NativeSurface>>,
    /// The GPUI viewport, in logical pixels.
    size: Size<Pixels>,
    /// The whole drawable surface, in device pixels.
    drawable: Size<DevicePixels>,
    /// The oriented device screen in logical pixels, when the OS glue
    /// reports it (iOS, whose surface ends above the keyboard). Otherwise
    /// the whole drawable surface is the screen (Android's surface ignores
    /// the keyboard).
    screen: Option<Size<Pixels>>,
    scale: f32,
    /// Where the root view starts: below system bars drawn over the surface.
    origin: Point<Pixels>,
    windows: Vec<Weak<WindowShared>>,
    gestures: Gestures,
    pointer: crate::mouse::Mouse,
    contact_positions: std::collections::HashMap<u64, Point<Pixels>>,
    /// What the recognizer still owes for a contact the window took over
    /// mid-touch (a scroll's end), delivered once that touch is handled.
    owed: Vec<PlatformInput>,
    modifiers: Modifiers,
    mouse: Point<Pixels>,
    keyboard_visible: bool,
    /// What the keyboard was last told the focused input takes.
    keyboard_kind: Option<gpui::TextInputKind>,
    /// A tap asked for the keyboard; the frame it causes raises it, once
    /// the input that tap focused is registered.
    raise_keyboard: bool,
    active: bool,
    /// The renderer's glyph and image atlas, which outlives its surfaces:
    /// windows open and paint while the app is in the background.
    atlas: Option<Arc<dyn PlatformAtlas>>,
}

thread_local! {
    static SCREEN: RefCell<Screen> = RefCell::new(Screen {
        native: None,
        size: size(px(390.), px(844.)),
        drawable: size(DevicePixels(1170), DevicePixels(2532)),
        screen: None,
        scale: 3.,
        origin: Point { x: px(0.), y: px(0.) },
        windows: Vec::new(),
        gestures: Gestures::default(),
        pointer: Default::default(),
        contact_positions: Default::default(),
        owed: Vec::new(),
        modifiers: Modifiers::default(),
        mouse: Point::default(),
        keyboard_visible: false,
        keyboard_kind: None,
        raise_keyboard: false,
        active: true,
        atlas: None,
    });
}

fn with_screen<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    SCREEN.with(|screen| f(&mut screen.borrow_mut()))
}

fn top() -> Option<Rc<WindowShared>> {
    with_screen(|screen| {
        screen.windows.retain(|w| w.strong_count() > 0);
        screen.windows.last().and_then(Weak::upgrade)
    })
}

fn all_windows() -> Vec<Rc<WindowShared>> {
    with_screen(|screen| screen.windows.iter().filter_map(Weak::upgrade).collect())
}

/// The windows front to back, as GPUI's `window_stack`: the app keeps a
/// page in front while others open, and slides between them.
pub(crate) fn window_stack() -> Vec<AnyWindowHandle> {
    all_windows().iter().rev().map(|window| window.handle).collect()
}

/// Calls one of a window's callbacks without holding any borrow, so the
/// callback may re-enter the platform.
macro_rules! call {
    ($window:expr, $field:ident, $($arg:expr),*) => {{
        let callback = $window.callbacks.borrow_mut().$field.take();
        callback.map(|mut callback| {
            let result = callback($($arg),*);
            let mut callbacks = $window.callbacks.borrow_mut();
            if callbacks.$field.is_none() {
                callbacks.$field = Some(callback);
            }
            result
        })
    }};
}

/// The OS created or replaced the surface. `size` is the GPUI viewport in
/// logical pixels; `drawable` is the whole surface in device pixels.
pub(crate) fn attach_surface(native: Rc<dyn NativeSurface>, size: Size<Pixels>, drawable: Size<DevicePixels>, scale: f32) {
    let atlas = native.sprite_atlas();
    with_screen(|screen| {
        screen.native = Some(native);
        screen.atlas = Some(atlas);
    });
    resize(size, drawable, scale);
    if let Some(window) = top() {
        window.force_render.set(true);
        schedule_frame();
    }
}

/// Contacts, deferred mouse events and momentum belong to the window where they began.
fn reset_screen_touches(screen: &mut Screen) {
    let mut events = std::mem::take(&mut screen.owed);
    let now = Instant::now();
    for (id, at) in screen.contact_positions.drain() {
        let position = at - screen.origin;
        events.push(PlatformInput::Touch(TouchEvent {
            id: TouchId(id), phase: TouchPhase::Cancelled, position, predicted_position: None,
            force: None, modifiers: screen.modifiers, braking: false,
        }));
        events.extend(screen.gestures.touch(id, TouchStage::Cancelled, position, now, screen.modifiers));
    }
    events.extend(screen.pointer.abandon(screen.modifiers, now));
    screen.gestures.stop_momentum();
    if let Some(end) = screen.gestures.tick(now, screen.modifiers) { events.push(end); }
    screen.gestures = Gestures::default();
    if !events.is_empty() {
        if let Some(owner) = screen.windows.last() {
            CANCELLED_INPUT.with_borrow_mut(|queue| queue.push((owner.clone(), events)));
        }
    }
    screen.raise_keyboard = false;
}

thread_local! {
    static CANCELLED_INPUT: RefCell<Vec<(Weak<WindowShared>, Vec<PlatformInput>)>> = const { RefCell::new(Vec::new()) };
}

// Stack changes can occur inside an input callback. Finish its contacts once that
// callback has returned, before delivering new input, even if another window is on top.
fn deliver_cancelled_input() {
    let pending = CANCELLED_INPUT.with_borrow_mut(std::mem::take);
    for (owner, events) in pending {
        if let Some(owner) = owner.upgrade() {
            for event in events { call!(owner, input, event); }
        }
    }
}

/// The OS took the surface away (the app went to the background); the
/// keyboard closed with it. Frames stop until a new surface arrives.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn detach_surface() {
    with_screen(|screen| {
        reset_screen_touches(screen);
        screen.native = None;
        screen.keyboard_visible = false;
    });
}

pub(crate) fn has_surface() -> bool {
    with_screen(|screen| screen.native.is_some())
}

/// The surface or the visible area changed size.
pub(crate) fn resize(size: Size<Pixels>, drawable: Size<DevicePixels>, scale: f32) {
    let changed = with_screen(|screen| {
        let changed = screen.size != size || screen.scale != scale || screen.drawable != drawable;
        screen.size = size;
        screen.scale = scale;
        screen.drawable = drawable;
        changed
    });
    if changed {
        for window in all_windows() {
            call!(window, resize, size, scale);
            window.force_render.set(true);
            schedule_frame();
        }
    }
}

/// The device screen, oriented, in logical pixels. It never shrinks for the
/// keyboard, so apps can key per-screen layouts on it (foldable cover/inner
/// screens, portrait/landscape; UI-10 in `tests/e2e/controls.md`).
pub(crate) fn display() -> MobileDisplay {
    with_screen(|screen| MobileDisplay {
        bounds: Bounds::new(point(px(0.), px(0.)), screen_size(screen.screen, screen.drawable, screen.scale)),
    })
}

fn screen_size(reported: Option<Size<Pixels>>, drawable: Size<DevicePixels>, scale: f32) -> Size<Pixels> {
    reported.unwrap_or_else(|| {
        let scale = scale.max(f32::EPSILON);
        size(px(drawable.width.0 as f32 / scale), px(drawable.height.0 as f32 / scale))
    })
}

/// The OS glue reports the oriented device screen (logical pixels) when its
/// drawable surface is not the whole screen.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn set_screen_size(size: Size<Pixels>) {
    with_screen(|screen| screen.screen = Some(size));
}

static FRAME_SCHEDULER: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// How the OS glue asks for a frame at the next display refresh. Frames are
/// on demand: GPUI asks when a window is dirty, the screen while it repaints
/// in full or a fling is moving.
pub(crate) fn set_frame_scheduler(schedule: fn()) {
    FRAME_SCHEDULER.get_or_init(|| schedule);
}

pub(crate) fn schedule_frame() {
    if let Some(schedule) = FRAME_SCHEDULER.get() {
        schedule();
    }
}

/// One display refresh: advance momentum and let the top window draw.
pub(crate) fn frame(signal_at: Option<Instant>, signal_source: gpui::FrameRequestSource) {
    deliver_cancelled_input();
    deliver_activations();
    if !has_surface() {
        return;
    }
    for event in with_screen(|screen| std::mem::take(&mut screen.owed)) {
        dispatch(event);
    }
    let momentum = with_screen(|screen| {
        let modifiers = screen.modifiers;
        screen.gestures.tick(Instant::now(), modifiers)
    });
    if let Some(event) = momentum {
        dispatch(event);
    }
    if let Some(window) = top() {
        let force_render = window.force_render.replace(false);
        call!(
            window,
            request_frame,
            RequestFrameOptions { require_presentation: force_render, presentation_can_wait: false, force_render, signal_at, signal_source }
        );
    }
    if with_screen(|screen| screen.gestures.animating()) {
        schedule_frame();
    }
}

/// A touch, in logical pixels relative to the surface (the window starts
/// at the content origin, below the status bar). The top window
/// sees it raw first; a contact it claims never reaches the recognizer.
pub(crate) fn touch(id: u64, stage: TouchStage, position: Point<Pixels>) {
    deliver_cancelled_input();
    // Android can report the first movement beyond drag slop in ACTION_UP.
    // Deliver it while the finger still owns the list, before resolving a tap.
    let last = with_screen(|screen| match stage {
        TouchStage::Began => screen.contact_positions.insert(id, position),
        TouchStage::Moved => screen.contact_positions.get_mut(&id).map(|last| std::mem::replace(last, position)),
        TouchStage::Ended | TouchStage::Cancelled => screen.contact_positions.remove(&id),
    });
    if stage != TouchStage::Began && last.is_none() { return; }
    if stage == TouchStage::Ended && last.is_some_and(|last| last != position) {
        dispatch_touch(id, TouchStage::Moved, position);
    }
    dispatch_touch(id, stage, position);
}

fn dispatch_touch(id: u64, stage: TouchStage, position: Point<Pixels>) {
    let (position, modifiers, braking) = with_screen(|screen| {
        screen.mouse = position - screen.origin;
        (screen.mouse, screen.modifiers, stage == TouchStage::Began && screen.gestures.brakes())
    });
    if let Some(window) = top() {
        let phase = match stage {
            TouchStage::Began => TouchPhase::Started,
            TouchStage::Moved => TouchPhase::Moved,
            TouchStage::Ended => TouchPhase::Ended,
            TouchStage::Cancelled => TouchPhase::Cancelled,
        };
        let raw = PlatformInput::Touch(TouchEvent {
            id: TouchId(id),
            phase,
            position,
            predicted_position: None,
            force: None,
            modifiers,
            braking,
        });
        let claimed = call!(window, input, raw).is_some_and(|result| !result.propagate);
        for event in with_screen(|screen| std::mem::take(&mut screen.owed)) {
            dispatch(event);
        }
        if top().is_none_or(|front| !Rc::ptr_eq(&front, &window)) { return; }
        if claimed {
            if stage == TouchStage::Began { with_screen(|screen| screen.gestures.stop_momentum()); }
            return;
        }
    }
    recognize(id, stage, position, modifiers);
}

/// The window took a contact the recognizer had: it ends without a click.
///
/// The window asks while it is still handling a touch, when it cannot take
/// more input, so the events this produces wait in `owed`.
fn cancel_touch(id: u64) {
    let wake = with_screen(|screen| {
        let (position, modifiers) = (screen.mouse, screen.modifiers);
        let events = screen.gestures.touch(id, TouchStage::Cancelled, position, Instant::now(), modifiers);
        let had = !events.is_empty();
        screen.owed.extend(events);
        had
    });
    if wake {
        schedule_frame();
    }
}

fn recognize(id: u64, stage: TouchStage, position: Point<Pixels>, modifiers: Modifiers) {
    #[cfg(target_os = "android")]
    let time = crate::android::graffitty::touch_time();
    #[cfg(not(target_os = "android"))]
    let time = Instant::now();
    let Some(owner) = top() else { return };
    let events = with_screen(|screen| screen.gestures.touch(id, stage, position, time, modifiers));
    send(&owner, events);
    // A lift that starts a fling: momentum advances once per frame.
    if with_screen(|screen| screen.gestures.animating()) {
        schedule_frame();
    }
}

/// Input from a mouse or trackpad. `events` gets the tracker, the position in
/// the window, the window's size and the modifiers.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn mouse(position: Point<Pixels>, events: impl FnOnce(&mut crate::mouse::Mouse, Point<Pixels>, Size<Pixels>, Modifiers) -> Vec<PlatformInput>) {
    deliver_cancelled_input();
    let Some(owner) = top() else { return };
    let events = with_screen(|screen| {
        screen.mouse = position - screen.origin;
        events(&mut screen.pointer, screen.mouse, screen.size, screen.modifiers)
    });
    send(&owner, events);
}

fn send(owner: &Rc<WindowShared>, events: Vec<PlatformInput>) {
    for event in events {
        let tap = matches!(&event, PlatformInput::MouseUp(e) if e.button == gpui::MouseButton::Left);
        let result = call!(owner, input, event);
        if top().is_none_or(|front| !Rc::ptr_eq(&front, owner)) { break; }
        // Tapping into a text field raises the keyboard, unless the tap's
        // handler prevented that (a button that hides the keyboard). The
        // input the tap focused registers with the frame the tap causes:
        // raising it now would open the previous input's keyboard (a text
        // one for a password) and switch it a moment later.
        if tap && !result.is_some_and(|r| r.default_prevented) {
            with_screen(|screen| screen.raise_keyboard = true);
            if let Some(window) = top() {
                window.force_render.set(true);
                schedule_frame();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComposeAction<'a> {
    ClearPreview,
    InsertText(&'a str),
    ReplaceText(&'a str),
    SetPreview(&'a str),
    PressKey,
}

fn compose_steps<'a>(
    committed: &'a str,
    preview: &'a str,
    has_key: bool,
    plain: bool,
    field: bool,
) -> Vec<ComposeAction<'a>> {
    let mut steps = Vec::with_capacity(4);
    if field {
        if !committed.is_empty() {
            steps.push(ComposeAction::ReplaceText(committed));
        }
        steps.push(ComposeAction::SetPreview(preview));
        if has_key {
            steps.push(ComposeAction::PressKey);
        }
        return steps;
    }
    if !committed.is_empty() || has_key {
        steps.push(ComposeAction::ClearPreview);
    }
    if !committed.is_empty() {
        steps.push(if plain {
            ComposeAction::ReplaceText(committed)
        } else {
            ComposeAction::InsertText(committed)
        });
    }
    if has_key {
        steps.push(ComposeAction::PressKey);
    }
    steps.push(ComposeAction::SetPreview(preview));
    steps
}

fn replace_text(text: &str) {
    if let Some(window) = top() {
        let handler = window.input_handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            handler.replace_text_in_range(None, text);
            window.input_handler.borrow_mut().get_or_insert(handler);
        }
    }
}

fn set_preview(preview: &str) {
    if let Some(window) = top() {
        let handler = window.input_handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            if !preview.is_empty() || handler.marked_text_range().is_some() {
                let end = preview.encode_utf16().count();
                handler.replace_and_mark_text_in_range(None, preview, Some(end..end));
            }
            window.input_handler.borrow_mut().get_or_insert(handler);
        }
    }
}

/// One result of a composing keyboard editor (Android's TerminalIme): text
/// to send now, the composition still being typed, then an optional key
/// (Backspace, Enter, a Ctrl chord). On a terminal, local preedit clears
/// before committed text or a key so `Desktop::key` does not defer Backspace
/// or Enter to the IME, then `preview` is restored afterward.
///
/// `plain`: the text skips key handling and goes straight to the input
/// handler, so app-level sticky modifiers stay for the keyboard shortcut
/// that follows it.
///
/// An ordinary field (not [`TextInputKind::Terminal`](gpui::TextInputKind))
/// takes committed text in place of its marked text and keeps field ordering.
pub(crate) fn compose(committed: &str, preview: &str, pressed: Option<Keystroke>, plain: bool) {
    let field = top().and_then(|w| w.input_kind()).is_some_and(|k| k != gpui::TextInputKind::Terminal);
    let mut pressed = pressed;
    for step in compose_steps(committed, preview, pressed.is_some(), plain, field) {
        match step {
            ComposeAction::ClearPreview => set_preview(""),
            ComposeAction::InsertText(text) => insert_text(text),
            ComposeAction::ReplaceText(text) => replace_text(text),
            ComposeAction::SetPreview(text) => set_preview(text),
            ComposeAction::PressKey => {
                if let Some(keystroke) = pressed.take() {
                    key(keystroke);
                }
            }
        }
    }
}

/// The keyboard closed, or its editor restarted empty. A field keeps the
/// text it was composing, as a native field does; a terminal drops its
/// local preview, which it never sent.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn end_composition() {
    let field = top().and_then(|w| w.input_kind()).is_some_and(|k| k != gpui::TextInputKind::Terminal);
    if !field {
        compose("", "", None, false);
        return;
    }
    if let Some(window) = top() {
        let handler = window.input_handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            handler.unmark_text();
            window.input_handler.borrow_mut().get_or_insert(handler);
        }
    }
}

/// Whether the front window's focused text input currently has marked
/// (composing) text.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn has_marked_text() -> bool {
    let Some(window) = top() else { return false };
    let Some(mut handler) = window.input_handler.borrow_mut().take() else { return false };
    let marked = handler.marked_text_range().is_some();
    window.input_handler.borrow_mut().get_or_insert(handler);
    marked
}

/// Commits any open composition on the front window before a native key event
/// (e.g. hardware keyboard arrow/Enter) reaches it. Returns true if marked
/// text was committed or unmarked.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn finish_composition() -> bool {
    let Some(window) = top() else { return false };
    let field = window.input_kind().is_some_and(|k| k != gpui::TextInputKind::Terminal);
    let Some(mut handler) = window.input_handler.borrow_mut().take() else { return false };
    let committed = if let Some(range) = handler.marked_text_range() {
        if field {
            handler.unmark_text();
        } else {
            let text = handler.text_for_range(range, &mut None).unwrap_or_default();
            if !text.is_empty() {
                handler.replace_text_in_range(None, &text);
            } else {
                handler.unmark_text();
            }
        }
        true
    } else {
        false
    };
    window.input_handler.borrow_mut().get_or_insert(handler);
    committed
}

/// Whether the top window has a focused text input.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn has_input_handler() -> bool {
    top().is_some_and(|window| window.input_handler.borrow().is_some())
}

/// Where the top window's text input draws `range` (UTF-16 offsets into its
/// marked text), relative to the surface: the anchor for the input method's
/// candidate window. `None` while GPUI is mid-update.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn input_bounds(range: std::ops::Range<usize>) -> Option<Bounds<Pixels>> {
    let window = top()?;
    let mut handler = window.input_handler.borrow_mut().take()?;
    let bounds = handler.bounds_for_range(range);
    window.input_handler.borrow_mut().get_or_insert(handler);
    let origin = with_screen(|screen| screen.origin);
    bounds.map(|bounds| Bounds::new(bounds.origin + origin, bounds.size))
}

#[cfg(target_os = "android")]
pub(crate) fn edit_form(text: Option<&str>, selection: std::ops::Range<usize>) {
    let Some(window) = top() else { return };
    let Some(mut handler) = window.input_handler.borrow_mut().take() else { return };
    if let Some(text) = text { handler.replace_text_in_range(Some(0..usize::MAX), text); }
    handler.set_selected_text_range(selection);
    window.input_handler.borrow_mut().get_or_insert(handler);
}

/// Committed text from the on-screen keyboard.
pub(crate) fn insert_text(text: &str) {
    let modifiers = with_screen(|screen| screen.modifiers);
    for keystroke in keystrokes_for_text(text, modifiers) {
        key(keystroke);
    }
}

#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn delete_backward() {
    let modifiers = with_screen(|screen| screen.modifiers);
    key(backspace(modifiers));
}

/// Text an unhandled `KeyDown` may forward to the input handler.
/// Control characters such as Enter (`"\n"`) and Tab (`"\t"`) are keys, never
/// plain text, so an unhandled press before the first scene arrives cannot
/// leak raw LF or Tab into the PTY.
fn key_fallback_text(keystroke: &Keystroke, handled: bool) -> Option<&str> {
    if handled || !keystroke.modifiers.is_subset_of(&Modifiers::shift()) {
        return None;
    }
    keystroke
        .key_char
        .as_deref()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

/// A key press and release, with typed text going to the input handler
/// when no binding handled the key.
pub(crate) fn key(keystroke: Keystroke) {
    let Some(window) = top() else { return };
    let down = PlatformInput::KeyDown(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: keystroke.key_char.is_some() });
    let handled = call!(window, input, down).is_some_and(|result| !result.propagate || result.default_prevented);
    if let Some(text) = key_fallback_text(&keystroke, handled) {
        let handler = window.input_handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            handler.replace_text_in_range(None, text);
            window.input_handler.borrow_mut().get_or_insert(handler);
        }
    }
    call!(window, input, PlatformInput::KeyUp(KeyUpEvent { keystroke }));
}

pub(crate) fn set_modifiers(modifiers: Modifiers) {
    with_screen(|screen| screen.modifiers = modifiers);
}

fn dispatch(event: PlatformInput) -> Option<DispatchEventResult> {
    let window = top()?;
    call!(window, input, event)
}

pub(crate) fn set_active(active: bool) {
    with_screen(|screen| screen.active = active);
    if let Some(window) = top() {
        call!(window, active_status_change, active);
    }
}

pub(crate) fn appearance_changed() {
    for window in all_windows() {
        call!(window, appearance_changed,);
    }
}

pub(crate) fn set_keyboard_visible(visible: bool) {
    if visible {
        sync_keyboard_kind();
    }
    let native = with_screen(|screen| {
        if screen.keyboard_visible == visible {
            return None;
        }
        screen.keyboard_visible = visible;
        screen.native.clone()
    });
    if let Some(native) = native {
        native.set_keyboard_visible(visible);
    }
}

/// Tells the OS what the front window's focused input takes, when that
/// changed (focus moved from a field to a password, or to a terminal).
fn sync_keyboard_kind() {
    let Some(kind) = top().and_then(|w| w.input_kind()) else { return };
    let native = with_screen(|screen| {
        (screen.keyboard_kind != Some(kind)).then(|| {
            screen.keyboard_kind = Some(kind);
            screen.native.clone()
        })
    });
    if let Some(native) = native.flatten() {
        native.set_keyboard_kind(kind);
    }
}

/// Whether the on-screen keyboard is up, as far as the app asked and the
/// OS reported.
fn keyboard_visible() -> bool {
    with_screen(|screen| screen.keyboard_visible)
}

/// The OS hid the keyboard on its own (the user dismissed it).
pub(crate) fn keyboard_hidden() {
    // A keyboard that never came changes no inset, so nothing else would redraw.
    if with_screen(|screen| std::mem::replace(&mut screen.keyboard_visible, false)) {
        for window in all_windows() {
            window.force_render.set(true);
            schedule_frame();
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) fn content_origin() -> Point<Pixels> {
    with_screen(|screen| screen.origin)
}

/// System bars cover the surface above and left of `origin` (logical pixels).
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn set_content_origin(origin: Point<Pixels>) {
    let changed = with_screen(|screen| std::mem::replace(&mut screen.origin, origin) != origin);
    if changed {
        let (size, scale) = with_screen(|screen| (screen.size, screen.scale));
        for window in all_windows() {
            call!(window, resize, size, scale);
            window.force_render.set(true);
            schedule_frame();
        }
    }
}

/// Notifies the OS surface that another window took or vacated the front of
/// the screen so stale editor callbacks (composition, keyboard images) from
/// the outgoing window cannot land on the incoming window.
fn notify_front_window_changed() {
    #[cfg(target_os = "android")]
    if let Some(front) = top() {
        crate::android::a11y::raise_window(Rc::as_ptr(&front) as usize);
    }
    let native = with_screen(|screen| screen.native.clone());
    if let Some(native) = native {
        native.front_window_changed();
    }
}

/// Puts `window` in front of the others.
fn raise(window: &Rc<WindowShared>) {
    let previous = top();
    if previous.as_ref().is_some_and(|top| Rc::ptr_eq(top, window)) {
        return;
    }
    let ptr = Rc::as_ptr(window);
    with_screen(|screen| {
        screen.windows.retain(|w| w.as_ptr() != ptr && w.strong_count() > 0);
        reset_screen_touches(screen);
        screen.windows.push(Rc::downgrade(window));
    });
    notify_front_window_changed();
    window.force_render.set(true);
    schedule_frame();
    if let Some(previous) = previous {
        queue_activation(&previous, false);
    }
    queue_activation(window, true);
}

/// Tells `window` it became (or stopped being) the front one at the next
/// frame. Opening, raising and dropping windows happen inside a GPUI
/// update, which the windows' callbacks cannot re-enter.
fn queue_activation(window: &Rc<WindowShared>, raised: bool) {
    ACTIVATIONS.with(|queue| queue.borrow_mut().push((Rc::downgrade(window), raised)));
}

thread_local! {
    /// Raised and lowered windows still to be told (see [`queue_activation`]).
    static ACTIVATIONS: RefCell<Vec<(Weak<WindowShared>, bool)>> = const { RefCell::new(Vec::new()) };
}

fn deliver_activations() {
    let pending = ACTIVATIONS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    let active = with_screen(|screen| screen.active);
    for (window, raised) in pending {
        if let Some(window) = window.upgrade() {
            call!(window, active_status_change, raised && active);
        }
    }
}

/// Android Back: a dialog or popup closes; a normal window goes behind the
/// others, so Back switches between the app's screens without closing them.
/// A normal window first gets [`gpui::MOBILE_BACK_KEY`]: stopping it
/// (closing its own menu or dialog) keeps it in front.
/// False when nothing is behind the front window.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn back() -> bool {
    let Some(window) = top() else { return false };
    if window.normal && back_taken(call!(window, input, PlatformInput::KeyDown(back_press()))) {
        return true;
    }
    let windows = with_screen(|screen| screen.windows.clone());
    if windows.len() < 2 {
        return false;
    }
    if window.normal {
        let ptr = Rc::as_ptr(&window);
        with_screen(|screen| {
            reset_screen_touches(screen);
            screen.windows.retain(|w| w.as_ptr() != ptr && w.strong_count() > 0);
            screen.windows.insert(0, Rc::downgrade(&window));
        });
        notify_front_window_changed();
        call!(window, active_status_change, false);
        if let Some(front) = top() {
            front.force_render.set(true);
            schedule_frame();
            call!(front, active_status_change, true);
        }
    } else if call!(window, should_close,).unwrap_or(true) {
        let close = window.callbacks.borrow_mut().close.take();
        if let Some(close) = close {
            close();
        }
    }
    true
}

/// A GPUI window on the mobile screen.
pub(crate) struct MobileWindow {
    shared: Rc<WindowShared>,
    #[allow(dead_code)]
    handle: AnyWindowHandle,
}

impl MobileWindow {
    pub(crate) fn new(handle: AnyWindowHandle, normal: bool) -> anyhow::Result<Self> {
        anyhow::ensure!(with_screen(|screen| screen.atlas.is_some()), "The mobile screen has no renderer yet");
        let previous = top();
        let shared = Rc::new(WindowShared {
            callbacks: RefCell::default(),
            input_handler: RefCell::default(),
            title: RefCell::default(),
            force_render: Cell::new(true),
            normal,
            handle,
        });
        with_screen(|screen| {
            reset_screen_touches(screen);
            screen.windows.push(Rc::downgrade(&shared));
        });
        if let Some(previous) = previous {
            notify_front_window_changed();
            queue_activation(&previous, false);
        }
        Ok(Self { shared, handle })
    }

    fn is_top(&self) -> bool {
        top().is_some_and(|top| Rc::ptr_eq(&top, &self.shared))
    }
}

impl Drop for MobileWindow {
    fn drop(&mut self) {
        let was_top = self.is_top();
        let ptr = Rc::as_ptr(&self.shared);
        with_screen(|screen| {
            if was_top { reset_screen_touches(screen); }
            screen.windows.retain(|w| w.as_ptr() != ptr && w.strong_count() > 0);
        });
        #[cfg(target_os = "android")]
        crate::android::a11y::remove_window(ptr as usize);
        if was_top {
            notify_front_window_changed();
        }
        if let Some(window) = top().filter(|_| was_top) {
            window.force_render.set(true);
            schedule_frame();
            queue_activation(&window, true);
        }
    }
}

impl rwh::HasWindowHandle for MobileWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let raw = with_screen(|screen| screen.native.as_ref().and_then(|n| n.window_handle()));
        raw.map(|raw| unsafe { rwh::WindowHandle::borrow_raw(raw) })
            .ok_or(rwh::HandleError::Unavailable)
    }
}

impl rwh::HasDisplayHandle for MobileWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        let raw = with_screen(|screen| screen.native.as_ref().map(|n| n.display_handle()));
        raw.map(|raw| unsafe { rwh::DisplayHandle::borrow_raw(raw) })
            .ok_or(rwh::HandleError::Unavailable)
    }
}

impl PlatformWindow for MobileWindow {
    #[cfg(target_os = "android")]
    fn a11y_init(&self, callbacks: gpui::A11yCallbacks) {
        crate::android::a11y::add_window(Rc::as_ptr(&self.shared) as usize, callbacks);
    }

    #[cfg(target_os = "android")]
    fn a11y_tree_update(&self, update: gpui::accesskit::TreeUpdate) {
        if !self.is_top() {
            return;
        }
        let (origin, drawable, scale) = with_screen(|screen| (screen.origin, screen.drawable, f64::from(screen.scale)));
        // The view starts where the window does, below the status bar.
        let left = |whole: i32, start: gpui::Pixels| f64::from(whole) - f64::from(f32::from(start)) * scale;
        crate::android::a11y::update_front(update, (left(drawable.width.0, origin.x), left(drawable.height.0, origin.y)));
    }

    /// GPUI calls this when a window turns dirty; the OS glue draws at the
    /// next display refresh.
    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        Some(Rc::new(schedule_frame))
    }

    fn schedule_frame(&self) {
        schedule_frame();
    }

    /// Windows behind the front one keep their state but get no frames; GPUI
    /// sees every window as visible so the front one never waits on a
    /// visibility change.
    fn visibility(&self) -> gpui::WindowVisibility {
        gpui::WindowVisibility::Visible
    }

    fn on_visibility_change(&self, _callback: Box<dyn FnMut(gpui::WindowVisibility)>) {}

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn on_display_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn bounds(&self) -> Bounds<Pixels> {
        with_screen(|screen| Bounds::new(point(px(0.), px(0.)), screen.size))
    }

    fn is_maximized(&self) -> bool {
        true
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        with_screen(|screen| screen.size)
    }

    fn resize(&mut self, _size: Size<Pixels>) {}

    fn scale_factor(&self) -> f32 {
        with_screen(|screen| screen.scale)
    }

    fn appearance(&self) -> WindowAppearance {
        with_screen(|screen| screen.native.as_ref().map(|n| n.appearance()))
            .unwrap_or(WindowAppearance::Dark)
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(display()))
    }

    fn mouse_position(&self) -> Point<Pixels> {
        with_screen(|screen| screen.mouse)
    }

    fn modifiers(&self) -> Modifiers {
        with_screen(|screen| screen.modifiers)
    }

    fn capslock(&self) -> Capslock {
        Capslock::default()
    }

    #[cfg(target_os = "android")]
    fn set_native_text_field(&mut self, mut field: Option<gpui::NativeTextField>) {
        if !self.is_top() { return; }
        if let Some(field) = &mut field {
            field.id = format!("{:?}/{}", self.shared.handle.window_id(), field.id);
            let (origin, scale) = with_screen(|s| (s.origin, s.scale));
            field.bounds.origin += origin;
            field.bounds = field.bounds.map(|v| v * scale);
        }
        crate::android::graffitty::set_form_field(field);
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        *self.shared.input_handler.borrow_mut() = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.shared.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        // GPUI renders its own prompt.
        None
    }

    fn activate(&self) {
        raise(&self.shared);
    }

    fn is_active(&self) -> bool {
        self.is_top() && with_screen(|screen| screen.active)
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn set_title(&mut self, title: &str) {
        *self.shared.title.borrow_mut() = title.to_owned();
    }

    fn get_title(&self) -> String {
        self.shared.title.borrow().clone()
    }

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {}

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.shared.callbacks.borrow_mut().request_frame = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.shared.callbacks.borrow_mut().input = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.shared.callbacks.borrow_mut().active_status_change = Some(callback);
    }

    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.shared.callbacks.borrow_mut().resize = Some(callback);
    }

    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.shared.callbacks.borrow_mut().should_close = Some(callback);
    }

    fn on_hit_test_window_control(&self, _callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {}

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.shared.callbacks.borrow_mut().close = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.shared.callbacks.borrow_mut().appearance_changed = Some(callback);
    }

    fn filter_layer(&self, scene: &Scene, extent: Option<[u64; 2]>, filter: &mut gpui::LayerFilter<'_>) -> Option<gpui::LayerTexture> {
        let native = with_screen(|screen| screen.native.clone())?;
        native.filter_layer(scene, extent, filter)
    }

    fn filter_cached_layer(&self, source: &gpui::LayerTexture, filter: &mut gpui::LayerFilter<'_>) -> Option<gpui::LayerTexture> {
        let native = with_screen(|screen| screen.native.clone())?;
        native.filter_cached_layer(source, filter)
    }

    fn draw(&self, scene: &Scene) {
        if !self.is_top() {
            return;
        }
        let target = with_screen(|screen| {
            let origin = [screen.origin.x, screen.origin.y].map(|v| (f32::from(v) * screen.scale).round() as u32);
            screen.native.clone().map(|native| (native, origin))
        });
        if let Some((native, origin)) = target {
            native.draw(scene, origin);
        }
        self.completed_frame();
    }

    fn cancel_touch(&self, id: TouchId) {
        if self.is_top() {
            cancel_touch(id.0);
        }
    }

    fn stop_touch_momentum(&self) {
        if self.is_top() {
            with_screen(|screen| screen.gestures.stop_momentum());
        }
    }

    fn set_soft_keyboard_visible(&self, visible: bool) {
        if self.is_top() {
            set_keyboard_visible(visible);
        }
    }

    fn haptic(&self, kind: gpui::Haptic) {
        if let Some(native) = with_screen(|screen| screen.native.clone()) {
            native.haptic(kind);
        }
    }

    fn is_soft_keyboard_visible(&self) -> bool {
        self.is_top() && keyboard_visible()
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        with_screen(|screen| screen.atlas.clone().expect("mobile windows open once the renderer exists"))
    }

    fn window_controls(&self) -> WindowControls {
        WindowControls { fullscreen: false, maximize: false, minimize: false, window_menu: false }
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        with_screen(|screen| screen.native.as_ref().and_then(|native| native.gpu_specs()))
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {
        #[cfg(target_os = "android")]
        if self.is_top() {
            let (origin, scale) = with_screen(|s| (s.origin, s.scale));
            let mut bounds = _bounds;
            bounds.origin += origin;
            crate::android::graffitty::update_cursor_anchor(bounds.map(|v| v * scale));
        }
    }
}

impl MobileWindow {
    /// After the front window drew a frame.
    fn completed_frame(&self) {
        // A focused text input keeps the keyboard; anything else hides it.
        // A tap's raise waits for this frame, which has the input it focused.
        // A focused terminal is left alone: the app raises the keyboard for
        // taps on the terminal itself, not for taps on menus or buttons.
        if self.is_top() {
            let raise = with_screen(|screen| std::mem::take(&mut screen.raise_keyboard));
            match self.shared.input_kind() {
                None => set_keyboard_visible(false),
                Some(kind) if raise && kind != gpui::TextInputKind::Terminal && self.shared.raises_keyboard() => set_keyboard_visible(true),
                Some(_) => sync_keyboard_kind(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ComposeAction, Keystroke, Modifiers, compose_steps, key_fallback_text};

    #[test]
    fn terminal_compose_clears_preedit_before_key_or_commit_then_restores_preview() {
        assert_eq!(
            compose_steps("", "ᆢ", true, false, false),
            vec![
                ComposeAction::ClearPreview,
                ComposeAction::PressKey,
                ComposeAction::SetPreview("ᆢ"),
            ],
        );
        assert_eq!(
            compose_steps("입", "ㄴ", false, false, false),
            vec![
                ComposeAction::ClearPreview,
                ComposeAction::InsertText("입"),
                ComposeAction::SetPreview("ㄴ"),
            ],
        );
        assert_eq!(
            compose_steps("\n", "", false, false, false),
            vec![
                ComposeAction::ClearPreview,
                ComposeAction::InsertText("\n"),
                ComposeAction::SetPreview(""),
            ],
        );
        assert_eq!(
            compose_steps("한", "", true, true, false),
            vec![
                ComposeAction::ClearPreview,
                ComposeAction::ReplaceText("한"),
                ComposeAction::PressKey,
                ComposeAction::SetPreview(""),
            ],
        );
        assert_eq!(
            compose_steps("", "아", false, false, false),
            vec![ComposeAction::SetPreview("아")],
        );
    }

    #[test]
    fn form_compose_preserves_marked_replacement_before_key() {
        assert_eq!(
            compose_steps("한", "글", true, false, true),
            vec![
                ComposeAction::ReplaceText("한"),
                ComposeAction::SetPreview("글"),
                ComposeAction::PressKey,
            ],
        );
        assert_eq!(
            compose_steps("", "한", true, false, true),
            vec![
                ComposeAction::SetPreview("한"),
                ComposeAction::PressKey,
            ],
        );
    }

    #[test]
    fn unhandled_enter_and_tab_never_fall_back_to_raw_control_text() {
        let enter = Keystroke { modifiers: Modifiers::default(), key: "enter".into(), key_char: Some("\n".into()) };
        let shift_enter = Keystroke { modifiers: Modifiers::shift(), key: "enter".into(), key_char: Some("\n".into()) };
        let shift_tab = Keystroke { modifiers: Modifiers::shift(), key: "tab".into(), key_char: Some("\t".into()) };
        let letter = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };
        let space = Keystroke { modifiers: Modifiers::default(), key: "space".into(), key_char: Some(" ".into()) };
        let ctrl_a = Keystroke { modifiers: Modifiers::control(), key: "a".into(), key_char: Some("a".into()) };
        assert_eq!(key_fallback_text(&enter, false), None);
        assert_eq!(key_fallback_text(&shift_enter, false), None);
        assert_eq!(key_fallback_text(&shift_tab, false), None);
        assert_eq!(key_fallback_text(&letter, false), Some("a"));
        assert_eq!(key_fallback_text(&letter, true), None);
        assert_eq!(key_fallback_text(&space, false), Some(" "));
        assert_eq!(key_fallback_text(&ctrl_a, false), None);
    }
}
