//! Graffitty's Android glue on gpui-mobile.
//!
//! gpui-mobile owns the activity's event loop, the native surface and its
//! wgpu renderer ([`AndroidWindow`]). This module puts Graffitty's mobile
//! screen on that surface (a stack of GPUI windows, [`crate::screen`]),
//! feeds it touches and keys, and drives `GraffittyActivity`: the Graffitty
//! client's composing keyboard editor (TerminalIme), haptics, the clipboard
//! and links.
//!
//! ## Composing keyboard editor
//!
//! `GraffittyActivity.gpuiKeyboard(visible, kind)` opens TerminalIme for the
//! focused input's [`gpui::TextInputKind`]. Its results come back through
//! the `native*` methods registered here, queue in arrival order and are
//! delivered on GPUI's thread by [`poll`]: typed text and composition go to
//! the front window; images, shared modifiers and shared keys go to the
//! app's [`on_android_editor`] receiver.

use super::window::AndroidWindow;
use crate::screen::{self, NativeSurface, TouchStage};
use android_activity::input::{InputEvent, KeyAction, KeyMapChar, Keycode, MetaState, MotionAction, MotionEvent, Source, ToolType, Axis};
use android_activity::{AndroidApp, InputStatus};
use gpui::{DevicePixels, GpuSpecs, Keystroke, Modifiers, PlatformAtlas, Scene, WindowAppearance, point, px, size};
use jni021 as jni;
use parking_lot::Mutex;
use raw_window_handle as rwh;
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};

pub use android_activity;

fn app() -> AndroidApp {
    super::jni::android_app().expect("gpui-mobile initialises the AndroidApp before GPUI runs")
}

static EDITOR: OnceLock<bool> = OnceLock::new();

/// What the activity's composing editor reports that GPUI leaves to the app.
#[derive(Clone, Debug)]
pub enum AndroidEditorEvent {
    /// Image content from the keyboard or the editor's Paste:
    /// `{"image": base64}` or `{"error": text}`.
    Image(String),
    /// A keyboard sharing the app's Ctrl/Alt/Shift connected, toggled one, or left.
    Modifier {
        /// The keyboard connection; commands from any other one are stale.
        session: String,
        /// Acknowledge it in [`publish_android_modifier_state`].
        sequence: i32,
        /// What the keyboard did.
        command: AndroidModifierCommand,
    },
    /// One edge of a key gesture on that keyboard.
    SharedKey {
        /// The keyboard connection.
        session: String,
        /// Acknowledge it in [`publish_android_modifier_state`].
        sequence: i32,
        /// The key, with the keyboard's own modifiers. The same for every edge.
        keystroke: Keystroke,
        /// Press, repeat or release.
        edge: AndroidKeyEdge,
    },
}

/// A shared-modifier keyboard's command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AndroidModifierCommand {
    /// A keyboard connected; publish the current state to it.
    Hello,
    /// Cycle one modifier off, armed, locked: 1 Ctrl, 2 Alt, 4 Shift.
    Cycle(u8),
    /// The keyboard disconnected.
    Bye,
}

/// One edge of a held key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AndroidKeyEdge {
    /// The key went down.
    Press,
    /// The key auto-repeated.
    Repeat,
    /// The key went up (or the gesture was cancelled).
    Release,
}

/// Receives the editor's [`AndroidEditorEvent`]s on GPUI's thread, in order
/// with its typed text. Replaces the previous receiver.
pub fn on_android_editor(callback: impl FnMut(AndroidEditorEvent) + 'static) {
    EDITOR_EVENTS.with(|events| *events.borrow_mut() = Some(Box::new(callback)));
}

/// Runs on GPUI's thread when the window's surface is destroyed
/// (TerminateWindow: background, lock screen, Activity recreation), never on
/// a focus change. The app frees GPU memory only a visible window needs.
/// Replaces the previous receiver.
pub fn on_surface_released(callback: impl FnMut() + 'static) {
    SURFACE_RELEASED.with(|slot| *slot.borrow_mut() = Some(Box::new(callback)));
}

/// Drops the keyboard's open composition, here and in the activity's editor:
/// the input target changed, or a key strip sent the composed text itself.
/// `shortcut`: an armed Ctrl or Alt, so typed letters go out as keys.
pub fn reset_android_keyboard(shortcut: bool) {
    if !editor() || !EDITOR_SHOWN.load(Ordering::Relaxed) {
        return;
    }
    let epoch = next_editor_epoch();
    let reset = with_activity(|env, activity| {
        env.call_method(
            activity,
            "gpuiResetKeyboard",
            "(ZI)V",
            &[jni::objects::JValue::Bool(shortcut.into()), jni::objects::JValue::Int(epoch)],
        )?;
        Ok(())
    });
    if let Err(error) = reset {
        log::error!("Could not reset the keyboard editor: {error}");
    }
    queue(EditorMessage::Clear(epoch));
}

/// Invalidates queued editor callbacks (composition, keyboard images) when the
/// front mobile window changes due to swipe/raise, Back, new window or close.
fn invalidate_front_window_editor() {
    if EDITOR_SHOWN.load(Ordering::Relaxed) && editor() {
        reset_android_keyboard(false);
    } else {
        next_editor_epoch();
    }
}

/// Fade the same native bitmap that covered the first surface presentation.
pub fn launch_opacity(opacity: f32) {
    if let Err(error) = with_activity(|env, activity| {
        env.call_method(activity, "gpuiLaunchOpacity", "(F)V", &[jni::objects::JValue::Float(opacity)])?;
        Ok(())
    }) {
        log::error!("Could not update the launch screen: {error}");
    }
}

/// Whether Android is closing the activity for good.
pub(crate) fn activity_finishing() -> bool {
    with_activity(|env, activity| env.call_method(activity, "isFinishing", "()Z", &[])?.z())
        .inspect_err(|error| log::error!("Could not ask whether the app is closing: {error}"))
        .unwrap_or(false)
}

/// True when the app may record audio. Otherwise asks Android for the
/// microphone and returns false: the user answers, then presses again. A
/// failed call lets capture report.
pub fn request_microphone() -> bool {
    with_activity(|env, activity| env.call_method(activity, "gpuiRequestMicrophone", "()Z", &[])?.z())
        .inspect_err(|error| log::error!("Could not ask for the microphone: {error}"))
        .unwrap_or(true)
}

/// Probes Android's `MediaCodecList(REGULAR_CODECS)` for hardware-accelerated,
/// non-secure, non-tunneled video decoders (AV1, HEVC, H.264), returning
/// `codec=implName` lines.
pub fn probe_video_decoders() -> String {
    super::jni::probe_video_decoders()
}

/// Tells the keyboard `session` the app's Ctrl/Alt/Shift (masks: 1, 2, 4),
/// acknowledging its commands and keys through `acknowledged`.
pub fn publish_android_modifier_state(session: &str, acknowledged: i32, armed: u8, locked: u8) {
    if !editor() {
        return;
    }
    let published = with_activity(|env, activity| {
        let session = env.new_string(session)?;
        let session = env.auto_local(session);
        env.call_method(
            activity,
            "gpuiModifierState",
            "(Ljava/lang/String;III)V",
            &[
                jni::objects::JValue::Object(&session),
                jni::objects::JValue::Int(acknowledged),
                jni::objects::JValue::Int(armed.into()),
                jni::objects::JValue::Int(locked.into()),
            ],
        )?;
        Ok(())
    });
    if let Err(error) = published {
        log::error!("Could not publish the shared modifiers: {error}");
    }
}

thread_local! {
    static EDITOR_EVENTS: RefCell<Option<Box<dyn FnMut(AndroidEditorEvent)>>> = const { RefCell::new(None) };
    static SURFACE_RELEASED: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
}

/// One activity callback, queued from the UI thread in arrival order.
enum EditorMessage {
    OpenFormKeyboard(i32),
    Form { generation: i32, sequence: i32, text: Option<String>, start: usize, end: usize, submit: bool },
    Composed { generation: i32, committed: String, preview: String, key: i32, modifiers: i32, unicode: i32, before_shared_key: bool },
    Image { generation: i32, result: String },
    Modifier { session: String, sequence: i32, operation: String, bit: i32 },
    SharedKey { session: String, sequence: i32, code: i32, meta: i32, unicode: i32, edge: i32 },
    /// The user dismissed the keyboard.
    Hidden(i32),
    /// Confirmed IME hide (independent of editor epoch/shown state) for resume recovery.
    ImeHidden,
    /// The editor dropped its composition; so does the focused input.
    Clear(i32),
    /// Android 13+ Back (OnBackInvokedCallback), after the keyboard had its turn.
    Back,
}

/// The kind the editor opens with (`gpuiKeyboard`'s `kind`).
static EDITOR_KIND: AtomicI32 = AtomicI32::new(0);
/// Monotonic epoch bumped synchronously on every open/close/reset so stale
/// queued IME callbacks cannot resurrect an old composition (AndroidTerminalIme.epoch).
static EDITOR_EPOCH: AtomicI32 = AtomicI32::new(0);
/// Whether GPUI last asked the editor to show.
static EDITOR_SHOWN: AtomicBool = AtomicBool::new(false);

/// Position of the insertion marker relative to the rendering surface, in device pixels.
pub(crate) fn update_cursor_anchor(bounds: gpui::Bounds<gpui::Pixels>) {
    if !EDITOR_SHOWN.load(Ordering::Relaxed) { return; }
    let epoch = EDITOR_EPOCH.load(Ordering::Relaxed);
    let marker = [bounds.origin.x, bounds.origin.y, bounds.size.height].map(f32::from);
    // A stationary cursor should not enqueue UI-thread work on every rendered frame.
    thread_local! {
        static LAST: std::cell::Cell<Option<(i32, i32, [f32; 3])>> = const { std::cell::Cell::new(None) };
    }
    let key = (epoch, FORM_GENERATION.get(), marker);
    if LAST.get() == Some(key) { return; }
    let [x, y, height] = marker;
    use jni::objects::JValue;
    match with_activity(|env, activity| {
        env.call_method(activity, "gpuiCursorAnchor", "(IFFF)V", &[JValue::Int(epoch), JValue::Float(x), JValue::Float(y), JValue::Float(height)])?;
        Ok(())
    }) {
        Ok(()) => LAST.set(Some(key)),
        Err(error) => log::warn!("Could not update the keyboard insertion marker: {error}"),
    }
}

fn next_editor_epoch() -> i32 {
    EDITOR_EPOCH.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

static EDITOR_MESSAGES: Mutex<VecDeque<EditorMessage>> = Mutex::new(VecDeque::new());

fn queue(message: EditorMessage) {
    EDITOR_MESSAGES.lock().push_back(message);
    super::frame_source::wake();
}

fn java_string(env: &mut jni::JNIEnv, value: &jni::objects::JString) -> String {
    env.get_string(value).map(String::from).unwrap_or_default()
}

extern "system" fn native_event(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    generation: jni::sys::jint,
    committed: jni::objects::JString,
    preview: jni::objects::JString,
    key: jni::sys::jint,
    modifiers: jni::sys::jint,
    unicode: jni::sys::jint,
    before_shared_key: jni::sys::jboolean,
) {
    queue(EditorMessage::Composed {
        generation,
        committed: java_string(&mut env, &committed),
        preview: java_string(&mut env, &preview),
        key,
        modifiers,
        unicode,
        before_shared_key: before_shared_key != 0,
    });
}

thread_local! {
    static FORM: RefCell<Option<gpui::NativeTextField>> = const { RefCell::new(None) };
    static FORM_GENERATION: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static FORM_ACK_SENT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static FORM_ACK: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    /// A popup deferred focus during mount or a later keyboard request.
    static FORM_FOCUS_OWED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// After sending a field (`None` when removed): whether it still owes its
/// initial focus, and whether to focus it now. `fresh` is a new editor
/// (`gpuiForm` builds one); `coverage` is `(covered, pointer_covered)`.
///
/// The field's editor is its one input owner from mount to blur: under a
/// toast it takes the keyboard at once, so TerminalIme never carries the
/// field's typing and no hand-off can drop or reorder keys. Only a popup
/// over the whole field defers its focus until the popup closes.
fn form_focus(owed: bool, field: Option<(bool, (bool, bool))>, shown: bool) -> (bool, bool) {
    match field {
        None => (false, false),
        // GraffittyActivity focuses a fresh editor itself unless a popup covers it.
        Some((true, coverage)) => (edits_blocked(Some(coverage)) && shown, false),
        Some((false, coverage)) if edits_blocked(Some(coverage)) => (owed, false),
        Some((false, _)) => (false, owed && shown),
    }
}

/// Java routes non-terminal keyboard requests to the mounted field.
/// A modal defers that request even when the field has already mounted.
fn defer_form_keyboard(visible: bool, kind: i32, coverage: Option<(bool, bool)>) -> bool {
    visible && kind != 2 && edits_blocked(coverage)
}

/// Whether a field (`(covered, pointer_covered)`) refuses keyboard edits:
/// only a popup over the whole field. A toast over part of it
/// (`pointer_covered`) hides the editor but typing goes on.
fn edits_blocked(field: Option<(bool, bool)>) -> bool {
    matches!(field, Some((true, _)))
}

/// The focused field's coverage, `(covered, pointer_covered)`.
fn form_coverage() -> Option<(bool, bool)> {
    FORM.with_borrow(|f| f.as_ref().map(|f| (f.covered, f.pointer_covered)))
}

/// What a `nativeForm` edit may do to the GPUI field.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FormEdit {
    /// Another or no field: ignore it.
    Stale,
    /// The editor sent it before learning a popup covered the field.
    /// Acknowledge it so the next `gpuiForm` restores GPUI's text.
    Covered,
    Apply,
}

fn form_edit(generation: i32, current: i32, field: Option<(bool, bool)>) -> FormEdit {
    match field {
        Some(_) if generation == current => if edits_blocked(field) { FormEdit::Covered } else { FormEdit::Apply },
        _ => FormEdit::Stale,
    }
}

pub(crate) fn set_form_field(field: Option<gpui::NativeTextField>) {
    let field = field.filter(|f| !f.bounds.is_empty());
    let focus = FORM.with_borrow_mut(|current| {
        if *current == field && FORM_ACK_SENT.get() == FORM_ACK.get() { return false; }
        if !editor() { return false; }
        let fresh = current.as_ref().map(|f| &f.id) != field.as_ref().map(|f| &f.id);
        if fresh {
            FORM_GENERATION.set(FORM_GENERATION.get().wrapping_add(1));
            FORM_ACK.set(0);
        }
        let state = field.as_ref().map(|f| {
            let b = f.bounds;
            let kind = match f.kind { gpui::TextInputKind::Password => 1, gpui::TextInputKind::Address => 3, gpui::TextInputKind::Number => 4, _ => 0 };
            serde_json::json!({"x": f32::from(b.origin.x).round() as i32, "y": f32::from(b.origin.y).round() as i32,
                "w": f32::from(b.size.width).round() as i32, "h": f32::from(b.size.height).round() as i32,
                "kind":kind, "masked":f.masked, "covered":f.covered || f.pointer_covered, "blockEdits":f.covered, "hint":f.placeholder, "text":f.text, "start":f.selection.start, "end":f.selection.end})
        }).map_or_else(String::new, |s| s.to_string());
        let sent = with_activity(|env, activity| {
            use jni::objects::JValue;
            let json = env.new_string(state)?;
            env.call_method(activity, "gpuiForm", "(IILjava/lang/String;)V",
                &[JValue::Int(FORM_GENERATION.get()), JValue::Int(FORM_ACK.get()), JValue::Object(&json)])?;
            Ok(())
        });
        if sent.is_err() { return false; }
        let told = field.as_ref().map(|f| (fresh, (f.covered, f.pointer_covered)));
        *current = field;
        FORM_ACK_SENT.set(FORM_ACK.get());
        let (owed, now) = form_focus(FORM_FOCUS_OWED.get(), told, EDITOR_SHOWN.load(Ordering::Relaxed));
        FORM_FOCUS_OWED.set(owed);
        now
    });
    // Queued after gpuiForm's update, so the uncovered editor takes focus.
    // The editor epoch stays: keys TerminalIme sends meanwhile still land.
    if focus { focus_form(FORM_GENERATION.get()); }
}

/// The keyboard moves to field `generation`'s editor if it is still the one
/// open and the keyboard is up (`GraffittyActivity.gpuiFocusForm`).
fn focus_form(generation: i32) {
    let focused = with_activity(|env, activity| {
        env.call_method(activity, "gpuiFocusForm", "(I)V", &[jni::objects::JValue::Int(generation)])?;
        Ok(())
    });
    if let Err(error) = focused {
        log::error!("Could not focus the native field: {error}");
    }
}

fn form_interactive() -> bool {
    FORM.with_borrow(|form| form.as_ref().is_some_and(|field| !field.covered))
}

extern "system" fn native_form(mut env: jni::JNIEnv, _: jni::objects::JClass, generation: i32,
    sequence: i32, text: jni::objects::JString, start: i32, end: i32, submit: jni::sys::jboolean) {
    queue(EditorMessage::Form { generation, sequence, text: (!text.is_null()).then(|| java_string(&mut env, &text)),
        start: start.max(0) as usize, end: end.max(0) as usize, submit: submit != 0 });
}

extern "system" fn native_open_form_keyboard(_: jni::JNIEnv, _: jni::objects::JClass, generation: i32) {
    queue(EditorMessage::OpenFormKeyboard(generation));
}

extern "system" fn native_keyboard_hidden(_env: jni::JNIEnv, _class: jni::objects::JClass, generation: i32) {
    queue(EditorMessage::Hidden(generation));
}

extern "system" fn native_ime_hidden(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    queue(EditorMessage::ImeHidden);
}

extern "system" fn native_trim_memory(_env: jni::JNIEnv, _class: jni::objects::JClass, level: jni::sys::jint) {
    super::jni::request_memory_trim(level);
}

/// TalkBack or another accessibility client connected, or the last one left.
extern "system" fn native_accessibility(_: jni::JNIEnv, _: jni::objects::JClass, connected: jni::sys::jboolean) {
    super::a11y::clients_changed(connected != jni::sys::JNI_FALSE);
}

extern "system" fn native_back(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    queue(EditorMessage::Back);
}

extern "system" fn native_image(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    generation: jni::sys::jint,
    result: jni::objects::JString,
) {
    queue(EditorMessage::Image { generation, result: java_string(&mut env, &result) });
}

extern "system" fn native_modifier_command(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    session: jni::objects::JString,
    sequence: jni::sys::jint,
    operation: jni::objects::JString,
    bit: jni::sys::jint,
) {
    queue(EditorMessage::Modifier {
        session: java_string(&mut env, &session),
        sequence,
        operation: java_string(&mut env, &operation),
        bit,
    });
}

extern "system" fn native_shared_key(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    session: jni::objects::JString,
    sequence: jni::sys::jint,
    code: jni::sys::jint,
    meta: jni::sys::jint,
    unicode: jni::sys::jint,
    edge: jni::sys::jint,
) {
    queue(EditorMessage::SharedKey { session: java_string(&mut env, &session), sequence, code, meta, unicode, edge });
}

fn with_activity<R>(f: impl FnOnce(&mut jni::JNIEnv, &jni::objects::JObject) -> jni::errors::Result<R>) -> jni::errors::Result<R> {
    let app = app();
    // SAFETY: android-activity owns the VM and a global reference to the activity for the app's life.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast())? };
    let mut env = vm.attach_current_thread_permanently()?;
    let activity = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
    // A local frame frees the call's references; a thrown Java exception is
    // cleared here, or the thread's next JNI call would abort the process.
    let result = env.with_local_frame(16, |env| f(env, &activity));
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    result
}

/// Calls a `(Ljava/lang/String;)V` method of the activity
/// (`gpuiOpenUrl`, `gpuiWriteClipboard`).
fn call_activity_string(method: &str, value: &str) {
    let called = with_activity(|env, activity| {
        let value = env.new_string(value)?;
        env.call_method(activity, method, "(Ljava/lang/String;)V", &[jni::objects::JValue::Object(&value)])?;
        Ok(())
    });
    if let Err(error) = called {
        log::error!("Could not call the activity's {method}: {error}");
    }
}

/// The activity's clipboard JSON (`TerminalClipboard.read`): `{"text"}`,
/// `{"image": base64}`, `{"error"}` or `{}`.
fn clipboard_item(json: &str) -> Option<gpui::ClipboardItem> {
    use base64::Engine as _;
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(text) = value["text"].as_str() {
        return Some(gpui::ClipboardItem::new_string(text.to_owned()));
    }
    if let Some(error) = value["error"].as_str() {
        log::warn!("Could not read the clipboard: {error}");
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(value["image"].as_str()?).ok()?;
    let format = image::guess_format(&bytes)
        .ok()
        .and_then(|format| gpui::ImageFormat::from_mime_type(format.to_mime_type()))?;
    Some(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(format, bytes)))
}

/// Whether the activity hosts a composing editor; registers its callbacks once.
fn editor() -> bool {
    *EDITOR.get_or_init(|| {
        let installed = with_activity(|env, activity| {
            let class = env.get_object_class(activity)?;
            if env.get_method_id(&class, "gpuiKeyboard", "(ZII)V").is_err() {
                env.exception_clear()?;
                return Ok(false);
            }
            let native = |name: &str, sig: &str, fn_ptr: *mut std::ffi::c_void| jni::NativeMethod {
                name: name.into(),
                sig: sig.into(),
                fn_ptr,
            };
            env.register_native_methods(
                &class,
                &[
                    native("nativeEvent", "(ILjava/lang/String;Ljava/lang/String;IIIZ)V", native_event as *mut _),
                    native("nativeImage", "(ILjava/lang/String;)V", native_image as *mut _),
                    native(
                        "nativeModifierCommand",
                        "(Ljava/lang/String;ILjava/lang/String;I)V",
                        native_modifier_command as *mut _,
                    ),
                    native("nativeSharedKey", "(Ljava/lang/String;IIIII)V", native_shared_key as *mut _),
                    native("nativeForm", "(IILjava/lang/String;IIZ)V", native_form as *mut _),
                    native("nativeOpenFormKeyboard", "(I)V", native_open_form_keyboard as *mut _),
                    native("nativeKeyboardHidden", "(I)V", native_keyboard_hidden as *mut _),
                    native("nativeImeHidden", "()V", native_ime_hidden as *mut _),
                    native("nativeTrimMemory", "(I)V", native_trim_memory as *mut _),
                    native("nativeBack", "()V", native_back as *mut _),
                    native("nativeAccessibility", "(Z)V", native_accessibility as *mut _),
                ],
            )?;
            Ok(true)
        });
        installed.unwrap_or_else(|error| {
            log::error!("Could not use the activity's keyboard editor: {error}");
            false
        })
    })
}

fn show_editor(visible: bool) -> bool {
    if !editor() {
        return false;
    }
    EDITOR_SHOWN.store(visible, Ordering::Relaxed);
    let kind = EDITOR_KIND.load(Ordering::Relaxed);
    FORM_FOCUS_OWED.set(defer_form_keyboard(visible, kind, form_coverage()));
    let epoch = next_editor_epoch();
    let shown = with_activity(|env, activity| {
        env.call_method(
            activity,
            "gpuiKeyboard",
            "(ZII)V",
            &[
                jni::objects::JValue::Bool(visible.into()),
                jni::objects::JValue::Int(kind),
                jni::objects::JValue::Int(epoch),
            ],
        )?;
        Ok(())
    })
    .inspect_err(|error| log::error!("Could not toggle the keyboard editor: {error}"))
    .is_ok();
    // Opening or closing starts an empty editor: drop the old composition.
    queue(EditorMessage::Clear(epoch));
    shown
}

/// The editor's kind for `kind`; an open editor reopens as it.
fn set_editor_kind(kind: gpui::TextInputKind) {
    let kind = match kind {
        gpui::TextInputKind::Text => 0,
        gpui::TextInputKind::Password => 1,
        gpui::TextInputKind::Terminal => 2,
        gpui::TextInputKind::Address => 3,
        gpui::TextInputKind::Number => 4,
    };
    if EDITOR_KIND.swap(kind, Ordering::Relaxed) != kind && EDITOR_SHOWN.load(Ordering::Relaxed) {
        show_editor(true);
    }
}

fn editor_modifiers(bits: i32) -> Modifiers {
    Modifiers {
        control: bits & 1 != 0,
        alt: bits & 2 != 0,
        shift: bits & 4 != 0,
        platform: bits & 8 != 0,
        function: false,
    }
}

/// Android US-layout ASCII key for a physical key code (A..Z, 0..9, Space, punctuation).
fn physical_key_char(code: i32) -> Option<char> {
    match code {
        29..=54 => Some((b'a' + (code - 29) as u8) as char),
        7..=16 => Some((b'0' + (code - 7) as u8) as char),
        62 => Some(' '),
        55 => Some(','),
        56 => Some('.'),
        68 => Some('`'),
        69 => Some('-'),
        70 => Some('='),
        71 => Some('['),
        72 => Some(']'),
        73 => Some('\\'),
        74 => Some(';'),
        75 => Some('\''),
        76 => Some('/'),
        _ => None,
    }
}

/// A shared key's keystroke. The key names the physical key when it has an
/// ASCII one (`1` for `!`, `q` for Korean `ㅃ`), so a Ctrl or Alt the app adds
/// still makes a terminal chord; the typed character is the key's text.
fn shared_keystroke(code: i32, meta: i32, unicode: i32) -> Option<Keystroke> {
    let modifiers = editor_modifiers(meta & 7);
    if let Some(name) = named_key(Keycode::from(code as u32)) {
        let key_char = match name {
            "enter" => Some("\n".to_owned()),
            "tab" => Some("\t".to_owned()),
            _ => None,
        };
        return Some(Keystroke { modifiers, key: name.into(), key_char });
    }
    let typed = char::from_u32(unicode as u32).filter(|ch| *ch != '\0' && !ch.is_control());
    let Some(physical) = physical_key_char(code) else {
        return typed.filter(char::is_ascii).map(|ch| screen::keystroke_for_char(ch, modifiers));
    };
    let mut keystroke = screen::keystroke_for_char(physical, modifiers);
    if keystroke.key_char.is_some() {
        let shifted = |ch: char| if modifiers.shift { ch.to_ascii_uppercase() } else { ch };
        keystroke.key_char = Some(typed.unwrap_or(shifted(physical)).to_string());
    }
    Some(keystroke)
}

/// The keyboard's closing after the app returns ([`crate::keyboard_recovery`]).
static RECOVERY: Mutex<Option<crate::keyboard_recovery::Recovery>> = Mutex::new(None);

fn with_recovery<R>(f: impl FnOnce(&mut crate::keyboard_recovery::Recovery) -> R) -> R {
    f(RECOVERY.lock().get_or_insert_with(Default::default))
}

/// A pause, resume or focus change of the activity's window.
pub(crate) fn keyboard_lifecycle(event: crate::keyboard_recovery::Lifecycle) {
    with_recovery(|recovery| recovery.event(event, std::time::Instant::now()));
}

/// When the event loop must wake for the next hide.
pub(crate) fn keyboard_recovery_due() -> Option<std::time::Instant> {
    with_recovery(|recovery| recovery.due())
}

/// Applies a hidden notification to resume recovery. `generation: None` is
/// `EditorMessage::ImeHidden`, which ignores `EDITOR_EPOCH` bumps from
/// `show_editor(false)`; `Some(generation)` checks `EDITOR_EPOCH` first.
fn handle_hidden_for_recovery(
    recovery: &mut crate::keyboard_recovery::Recovery,
    generation: Option<i32>,
    current_epoch: i32,
) -> bool {
    if let Some(generation) = generation {
        if generation != current_epoch {
            return false;
        }
    }
    recovery.hidden();
    true
}

/// Hides the keyboard when a retry is due; the event loop calls it every
/// iteration.
pub(crate) fn tick_keyboard_recovery() {
    if !with_recovery(|recovery| recovery.tick(std::time::Instant::now())) {
        return;
    }
    if !show_editor(false) {
        app().hide_soft_input(true);
    }
    EDITOR_SHOWN.store(false, Ordering::Relaxed);
    screen::keyboard_hidden();
    screen::end_composition();
}

/// Whether a queued `EditorMessage::Image` still belongs to the active terminal
/// keyboard session.
fn image_allowed(
    generation: i32,
    current_epoch: i32,
    shown: bool,
    kind: i32,
    coverage: Option<(bool, bool)>,
) -> bool {
    generation == current_epoch && shown && kind == 2 && !edits_blocked(coverage)
}

/// Delivers the editor's results on GPUI's thread; the event loop calls it
/// every iteration.
pub(crate) fn poll() {
    let messages: Vec<EditorMessage> = EDITOR_MESSAGES.lock().drain(..).collect();
    for message in messages {
        let event = match message {
            EditorMessage::Composed { generation, committed, preview, key, modifiers, unicode, before_shared_key } => {
                if generation != EDITOR_EPOCH.load(Ordering::Relaxed) {
                    continue;
                }
                // TerminalIme can carry a field's typing before its editor
                // takes focus; a popup over the field blocks it as blockEdits.
                if edits_blocked(form_coverage()) {
                    continue;
                }
                let modifiers = editor_modifiers(modifiers);
                let pressed = (key != 0).then(|| {
                    let code = Keycode::from(key as u32);
                    match named_key(code) {
                        Some(name) => Some(Keystroke {
                            modifiers,
                            key: name.into(),
                            key_char: match name {
                                "enter" => Some("\n".to_owned()),
                                "tab" => Some("\t".to_owned()),
                                _ => None,
                            },
                        }),
                        None => char::from_u32(unicode as u32)
                            .filter(|ch| *ch != '\0')
                            .map(|ch| screen::keystroke_for_char(ch, modifiers)),
                    }
                });
                screen::compose(&committed, &preview, pressed.flatten(), before_shared_key);
                continue;
            }
            EditorMessage::Form { generation, sequence, text, start, end, submit } => {
                let edit = form_edit(generation, FORM_GENERATION.get(), form_coverage());
                if edit != FormEdit::Stale {
                    FORM_ACK.set(sequence);
                }
                if edit == FormEdit::Apply {
                    screen::edit_form(text.as_deref(), start.min(end)..start.max(end));
                    if submit {
                        screen::key(Keystroke { modifiers: Modifiers::default(), key: "enter".into(), key_char: Some("\n".into()) });
                    }
                }
                continue;
            }
            EditorMessage::OpenFormKeyboard(generation) => {
                if generation == FORM_GENERATION.get() && form_interactive() {
                    screen::set_keyboard_visible(true);
                }
                continue;
            }
            EditorMessage::ImeHidden => {
                with_recovery(|recovery| {
                    handle_hidden_for_recovery(recovery, None, EDITOR_EPOCH.load(Ordering::Relaxed));
                });
                continue;
            }
            EditorMessage::Hidden(generation) => {
                let current_epoch = EDITOR_EPOCH.load(Ordering::Relaxed);
                if !with_recovery(|recovery| {
                    handle_hidden_for_recovery(recovery, Some(generation), current_epoch)
                }) {
                    continue;
                }
                EDITOR_SHOWN.store(false, Ordering::Relaxed);
                FORM_FOCUS_OWED.set(false);
                screen::keyboard_hidden();
                screen::end_composition();
                continue;
            }
            EditorMessage::Clear(generation) => {
                if generation != EDITOR_EPOCH.load(Ordering::Relaxed) { continue; }
                screen::end_composition();
                continue;
            }
            EditorMessage::Back => {
                // API 33+: the Back gesture, button and key. Older Android: KEYCODE_BACK below.
                screen::back();
                continue;
            }
            EditorMessage::Image { generation, result } => {
                if !image_allowed(
                    generation,
                    EDITOR_EPOCH.load(Ordering::Relaxed),
                    EDITOR_SHOWN.load(Ordering::Relaxed),
                    EDITOR_KIND.load(Ordering::Relaxed),
                    form_coverage(),
                ) {
                    continue;
                }
                AndroidEditorEvent::Image(result)
            }
            EditorMessage::Modifier { session, sequence, operation, bit } => {
                let command = match (operation.as_str(), bit) {
                    ("hello", _) => AndroidModifierCommand::Hello,
                    ("cycle", 1 | 2 | 4) => AndroidModifierCommand::Cycle(bit as u8),
                    ("bye", _) => AndroidModifierCommand::Bye,
                    _ => continue,
                };
                AndroidEditorEvent::Modifier { session, sequence, command }
            }
            EditorMessage::SharedKey { session, sequence, code, meta, unicode, edge } => {
                let edge = match edge {
                    1 => AndroidKeyEdge::Press,
                    2 => AndroidKeyEdge::Repeat,
                    3 => AndroidKeyEdge::Release,
                    _ => continue,
                };
                let Some(keystroke) = shared_keystroke(code, meta, unicode) else { continue };
                AndroidEditorEvent::SharedKey { session, sequence, keystroke, edge }
            }
        };
        // Taken out while it runs, so it may replace itself.
        let callback = EDITOR_EVENTS.with(|events| events.borrow_mut().take());
        if let Some(mut callback) = callback {
            callback(event);
            EDITOR_EVENTS.with(|events| {
                events.borrow_mut().get_or_insert(callback);
            });
        }
    }
}

// ── Platform services through GraffittyActivity ─────────────────────────────

/// Opens `url` in the browser or the app that handles it.
pub(crate) fn open_url(url: &str) {
    call_activity_string("gpuiOpenUrl", url);
}

pub(crate) fn write_clipboard(text: &str) {
    call_activity_string("gpuiWriteClipboard", text);
}

pub(crate) fn read_clipboard() -> Option<gpui::ClipboardItem> {
    let json = with_activity(|env, activity| {
        let value = env.call_method(activity, "gpuiReadClipboard", "()Ljava/lang/String;", &[])?.l()?;
        Ok(java_string(env, &jni::objects::JString::from(value)))
    })
    .inspect_err(|error| log::error!("Could not read the clipboard: {error}"))
    .ok()?;
    clipboard_item(&json)
}

/// Reads a single MIME type (or `"."` for space-separated available MIME types)
/// from Android's clipboard for OSC 5522.
pub fn read_clipboard_mime(mime: &str) -> Option<Vec<u8>> {
    with_activity(|env, activity| {
        let jmime = env.new_string(mime)?;
        let value = env
            .call_method(
                activity,
                "gpuiReadClipboardMime",
                "(Ljava/lang/String;)[B",
                &[(&jmime).into()],
            )?
            .l()?;
        if value.is_null() {
            return Ok(None);
        }
        let array = jni::objects::JByteArray::from(value);
        Ok(Some(env.convert_byte_array(array)?))
    })
    .inspect_err(|error| log::error!("Could not read clipboard MIME {mime}: {error}"))
    .ok()
    .flatten()
}

/// Writes one or more MIME entries to Android's clipboard for OSC 5522.
pub fn write_clipboard_rich(data: &std::collections::BTreeMap<String, std::sync::Arc<Vec<u8>>>) -> bool {
    if data.is_empty() {
        return false;
    }
    with_activity(|env, activity| {
        let len = data.len() as jni::sys::jsize;
        let string_class = env.find_class("java/lang/String")?;
        let bytes_class = env.find_class("[B")?;
        let mimes = env.new_object_array(len, string_class, jni::objects::JObject::null())?;
        let payloads = env.new_object_array(len, bytes_class, jni::objects::JObject::null())?;
        for (i, (mime, bytes)) in data.iter().enumerate() {
            let jmime = env.new_string(mime)?;
            let jbytes = env.byte_array_from_slice(bytes)?;
            env.set_object_array_element(&mimes, i as jni::sys::jsize, &jmime)?;
            env.delete_local_ref(jmime)?;
            env.set_object_array_element(&payloads, i as jni::sys::jsize, &jbytes)?;
            env.delete_local_ref(jbytes)?;
        }
        let ok = env
            .call_method(
                activity,
                "gpuiWriteClipboardRich",
                "([Ljava/lang/String;[[B)Z",
                &[(&mimes).into(), (&payloads).into()],
            )?
            .z()?;
        Ok(ok)
    })
    .inspect_err(|error| log::error!("Could not write rich clipboard: {error}"))
    .unwrap_or(false)
}

pub(crate) fn appearance() -> WindowAppearance {
    match app().config().ui_mode_night() {
        ndk::configuration::UiModeNight::No => WindowAppearance::Light,
        _ => WindowAppearance::Dark,
    }
}

// ── The screen on gpui-mobile's surface ─────────────────────────────────────

fn scale(app: &AndroidApp) -> f32 {
    app.config().density().map_or(2., |dpi| dpi as f32 / 160.)
}

/// The GPUI viewport: the content rectangle, which ends where the keyboard
/// or navigation bar begins and starts below the status bar drawn over the
/// surface.
fn geometry(width: i32, height: i32) -> (gpui::Size<gpui::Pixels>, gpui::Size<DevicePixels>, f32) {
    let app = app();
    let scale = scale(&app);
    let content = app.content_rect();
    let valid = content.bottom > content.top;
    let bottom = if valid { content.bottom.min(height) } else { height };
    let top = if valid { content.top.clamp(0, bottom) } else { 0 };
    // Landscape puts the navigation bar (and a cutout) at the sides.
    let horizontal = valid && content.right > content.left;
    let right = if horizontal { content.right.min(width) } else { width };
    let left = if horizontal { content.left.clamp(0, right) } else { 0 };
    screen::set_content_origin(point(px(left as f32 / scale), px(top as f32 / scale)));
    let logical = size(px((right - left) as f32 / scale), px((bottom - top) as f32 / scale));
    (logical, size(DevicePixels(width), DevicePixels(height)), scale)
}

/// gpui-mobile created or re-created the surface: put the screen on it.
pub(crate) fn attach(window: &Arc<AndroidWindow>) {
    // Registers nativeBack before the first frame, so an early Back is not dropped.
    editor();
    super::a11y::attach_windows();
    let physical = window.physical_size();
    let (logical, drawable, scale) = geometry(physical.width.0, physical.height.0);
    screen::attach_surface(Rc::new(AndroidSurface { window: window.clone() }), logical, drawable, scale);
    screen::set_frame_scheduler(super::frame_source::schedule_frame);
    window.on_request_frame(|| {
        let (signal_at, signal_source) = super::frame_source::take_vsync_signal();
        screen::frame(signal_at, signal_source);
    });
    window.on_appearance_changed(|_| screen::appearance_changed());
    window.on_active_status_change(screen::set_active);
    // A re-created surface marks the window active without telling the
    // callback; the resume that follows then sees no change.
    screen::set_active(window.is_active());
}

/// The surface or the content rectangle changed.
pub(crate) fn resize(window: &AndroidWindow) {
    let physical = window.physical_size();
    let (logical, drawable, scale) = geometry(physical.width.0, physical.height.0);
    screen::resize(logical, drawable, scale);
}

/// One event-loop pass over the editor's results and the activity's input.
/// Draining IME events first ensures a touch on an accessory key (e.g. strip
/// arrow) sees the latest composition before committing and resetting it.
pub(crate) fn input(app: &AndroidApp) {
    poll();
    read_input(app);
    poll();
}

pub(crate) fn detach() {
    if !show_editor(false) {
        EDITOR_SHOWN.store(false, Ordering::Relaxed);
    }
    screen::detach_surface();
    // Not borrowed while it runs, so it may register a replacement.
    let released = SURFACE_RELEASED.with(|slot| slot.borrow_mut().take());
    if let Some(mut released) = released {
        released();
        SURFACE_RELEASED.with(|slot| {
            slot.borrow_mut().get_or_insert(released);
        });
    }
}

fn modifiers(meta: MetaState) -> Modifiers {
    Modifiers {
        control: meta.ctrl_on(),
        alt: meta.alt_on(),
        shift: meta.shift_on(),
        platform: meta.meta_on(),
        function: false,
    }
}

/// Effective modifiers after a key event, clearing a released modifier key if
/// its opposite side is not held so stale modifiers never leak into later IME text.
fn modifiers_after_key(code: Keycode, action: KeyAction, meta: MetaState) -> Modifiers {
    let mut mods = modifiers(meta);
    if action == KeyAction::Up {
        match code {
            Keycode::CtrlLeft if !meta.ctrl_right_on() => mods.control = false,
            Keycode::CtrlRight if !meta.ctrl_left_on() => mods.control = false,
            Keycode::AltLeft if !meta.alt_right_on() => mods.alt = false,
            Keycode::AltRight if !meta.alt_left_on() => mods.alt = false,
            Keycode::ShiftLeft if !meta.shift_right_on() => mods.shift = false,
            Keycode::ShiftRight if !meta.shift_left_on() => mods.shift = false,
            Keycode::MetaLeft if !meta.meta_right_on() => mods.platform = false,
            Keycode::MetaRight if !meta.meta_left_on() => mods.platform = false,
            _ => {}
        }
    }
    mods
}

/// Resolves a hardware key's character from its keymap lookup. When Ctrl, Meta
/// or Alt suppresses the mapped character (or returns a control character),
/// falls back to the unmodified keymap character and then the physical key code.
fn hardware_key_char(
    code: Keycode,
    modifiers: Modifiers,
    mapped: Option<KeyMapChar>,
    unmodified: impl FnOnce() -> Option<KeyMapChar>,
) -> Option<char> {
    let usable = |ch: Option<KeyMapChar>| match ch {
        Some(KeyMapChar::Unicode(ch)) if !ch.is_control() => Some(ch),
        _ => None,
    };
    if let Some(ch) = usable(mapped) {
        return Some(ch);
    }
    if modifiers.control || modifiers.platform || modifiers.alt {
        let raw: u32 = code.into();
        return usable(unmodified()).or_else(|| physical_key_char(raw as i32));
    }
    None
}

/// GPUI key names for Android's non-character keys.
fn named_key(code: Keycode) -> Option<&'static str> {
    Some(match code {
        Keycode::Enter | Keycode::NumpadEnter => "enter",
        Keycode::Del => "backspace",
        Keycode::ForwardDel => "delete",
        Keycode::Tab => "tab",
        Keycode::Escape => "escape",
        Keycode::DpadUp => "up",
        Keycode::DpadDown => "down",
        Keycode::DpadLeft => "left",
        Keycode::DpadRight => "right",
        Keycode::MoveHome => "home",
        Keycode::MoveEnd => "end",
        Keycode::PageUp => "pageup",
        Keycode::PageDown => "pagedown",
        Keycode::Insert => "insert",
        Keycode::F1 => "f1",
        Keycode::F2 => "f2",
        Keycode::F3 => "f3",
        Keycode::F4 => "f4",
        Keycode::F5 => "f5",
        Keycode::F6 => "f6",
        Keycode::F7 => "f7",
        Keycode::F8 => "f8",
        Keycode::F9 => "f9",
        Keycode::F10 => "f10",
        Keycode::F11 => "f11",
        Keycode::F12 => "f12",
        _ => return None,
    })
}

thread_local! {
    static MOTION_TIME: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Sampling time of the Android contact being dispatched, including queued moves.
pub fn touch_time() -> std::time::Instant {
    MOTION_TIME.with(|time| time.get()).unwrap_or_else(std::time::Instant::now)
}

fn deliver_touch(id: u64, stage: TouchStage, position: gpui::Point<gpui::Pixels>, time: std::time::Instant) {
    MOTION_TIME.with(|slot| {
        let previous = slot.replace(Some(time));
        screen::touch(id, stage, position);
        slot.set(previous);
    });
}

fn motion_time(nanos: i64) -> std::time::Instant {
    use std::time::{Duration, Instant};
    // Android MotionEvent uses CLOCK_MONOTONIC nanoseconds, including for Up.
    static ORIGIN: std::sync::OnceLock<(i64, Instant)> = std::sync::OnceLock::new();
    let &(base, instant) = ORIGIN.get_or_init(|| {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        let now = Instant::now();
        let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        (if ok == 0 { ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64 } else { nanos }, now)
    });
    let elapsed = Duration::from_nanos(nanos.abs_diff(base));
    if nanos >= base { instant + elapsed } else { instant.checked_sub(elapsed).unwrap_or(instant) }
}

/// A mouse, or a trackpad moving a pointer, without the fingers of a trackpad
/// gesture: those scroll like touches. False: not a mouse event.
fn read_mouse(motion: &MotionEvent<'_>, scale: f32, time: std::time::Instant) -> bool {
    use crate::mouse::{LEFT, scroll};
    // A contact stays what it began as.
    thread_local! {
        static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if motion.source() != Source::Mouse || motion.pointer_count() == 0 {
        return false;
    }
    let pointer = motion.pointer_at_index(0);
    let position = point(px(pointer.x() / scale), px(pointer.y() / scale));
    // Back and Forward also arrive as keys.
    let buttons = motion.button_state().0 & 0b111;
    let action = motion.action();
    match action {
        MotionAction::Down => HELD.set(buttons != 0 || pointer.tool_type() == ToolType::Mouse),
        MotionAction::HoverEnter | MotionAction::HoverMove | MotionAction::HoverExit | MotionAction::Scroll => {}
        _ if !HELD.get() => return false,
        _ => {}
    }
    match action {
        MotionAction::Down if !HELD.get() => return false,
        MotionAction::Scroll => {
            let (x, y) = (pointer.axis_value(Axis::Hscroll), pointer.axis_value(Axis::Vscroll));
            screen::mouse(position, |_, at, _, modifiers| {
                vec![scroll(at, gpui::ScrollDelta::Lines(point(-x, y)), gpui::TouchPhase::Moved, modifiers)]
            });
        }
        MotionAction::HoverExit => screen::mouse(position, |mouse, at, size, modifiers| mouse.leave(at, size, modifiers).into_iter().collect()),
        MotionAction::Cancel => {
            HELD.set(false);
            screen::mouse(position, |mouse, _, _, modifiers| mouse.cancel(modifiers, time));
        }
        _ => {
            let buttons = match action {
                MotionAction::Up => 0,
                MotionAction::Down => if buttons == 0 { LEFT } else { buttons },
                _ => buttons,
            };
            if action == MotionAction::Up {
                HELD.set(false);
            }
            screen::mouse(position, |mouse, at, _, modifiers| {
                if action == MotionAction::Down {
                    mouse.press_begins();
                }
                mouse.update(at, buttons, modifiers, time)
            });
        }
    }
    true
}

/// Reads the activity's touches and keys into the screen.
pub(crate) fn read_input(app: &AndroidApp) {
    let Ok(mut events) = app.input_events_iter() else { return };
    let scale = scale(app);
    // Keep one sample per pointer per 8 ms of Android event time. A slow
    // render can queue an entire flick before we drain input again.
    let mut pending_moves = Vec::new();
    let flush_moves = |moves: &mut Vec<(i64, u64, gpui::Point<gpui::Pixels>)>| {
        moves.sort_by_key(|sample| sample.0);
        for (nanos, id, position) in moves.drain(..) {
            deliver_touch(id, TouchStage::Moved, position, motion_time(nanos));
        }
    };
    loop {
        let more = events.next(|event| match event {
            InputEvent::MotionEvent(motion) => {
                screen::set_modifiers(modifiers(motion.meta_state()));
                let time = motion_time(motion.event_time());
                if read_mouse(motion, scale, time) {
                    return InputStatus::Handled;
                }
                let at = |index: usize| {
                    let pointer = motion.pointer_at_index(index);
                    (pointer.pointer_id() as u64, point(px(pointer.x() / scale), px(pointer.y() / scale)))
                };
                match motion.action() {
                    MotionAction::Down | MotionAction::PointerDown => {
                        flush_moves(&mut pending_moves);
                        let (id, position) = at(motion.pointer_index());
                        deliver_touch(id, TouchStage::Began, position, time);
                    }
                    MotionAction::Up | MotionAction::PointerUp => {
                        flush_moves(&mut pending_moves);
                        let (id, position) = at(motion.pointer_index());
                        deliver_touch(id, TouchStage::Ended, position, time);
                    }
                    MotionAction::Move => {
                        for index in 0..motion.pointer_count() {
                            let (id, position) = at(index);
                            let mut queue = |nanos, position| {
                                let bucket = nanos / 8_000_000;
                                let entry = (nanos, id, position);
                                if let Some(slot) = pending_moves.iter_mut().rev().find(
                                    |(t, pointer, _)| *pointer == id && *t / 8_000_000 == bucket,
                                ) {
                                    *slot = entry;
                                } else {
                                    pending_moves.push(entry);
                                }
                            };
                            for past in motion.pointer_at_index(index).history() {
                                queue(past.event_time(), point(px(past.x() / scale), px(past.y() / scale)));
                            }
                            queue(motion.event_time(), position);
                        }
                    }
                    MotionAction::Cancel => {
                        flush_moves(&mut pending_moves);
                        for index in 0..motion.pointer_count() {
                            let (id, position) = at(index);
                            deliver_touch(id, TouchStage::Cancelled, position, time);
                        }
                    }
                    _ => return InputStatus::Unhandled,
                }
                InputStatus::Handled
            }
            InputEvent::KeyEvent(key) => {
                flush_moves(&mut pending_moves);
                let code = key.key_code();
                let modifiers = modifiers_after_key(code, key.action(), key.meta_state());
                screen::set_modifiers(modifiers);
                if key.action() != KeyAction::Down {
                    return if code == Keycode::Back { InputStatus::Handled } else { InputStatus::Unhandled };
                }
                if code == Keycode::Back {
                    // Like the Graffitty client, Back switches screens or closes a
                    // dialog, and never leaves the app. On API 33+ a Back key
                    // comes here and also as EditorMessage::Back.
                    if AndroidApp::sdk_version() < 33 {
                        screen::back();
                    }
                    return InputStatus::Handled;
                }
                if code == Keycode::Del && EDITOR_SHOWN.load(Ordering::Relaxed) && screen::has_marked_text() {
                    // Let TerminalIme's Editor consume Backspace locally against the open syllable.
                    return InputStatus::Unhandled;
                }
                if let Some(name) = named_key(code) {
                    if screen::finish_composition() {
                        reset_android_keyboard(false);
                    }
                    let key_char = match name {
                        "enter" => Some("\n".to_owned()),
                        "tab" => Some("\t".to_owned()),
                        _ => None,
                    };
                    screen::key(Keystroke { modifiers, key: name.into(), key_char });
                    return InputStatus::Handled;
                }
                let key_map = app.device_key_character_map(key.device_id()).ok();
                let mapped = key_map.as_ref().and_then(|map| map.get(code, key.meta_state()).ok());
                let ch = hardware_key_char(code, modifiers, mapped, || {
                    key_map.as_ref().and_then(|map| map.get(code, MetaState(0)).ok())
                });
                match ch {
                    Some(ch) => {
                        if screen::finish_composition() {
                            reset_android_keyboard(false);
                        }
                        screen::key(screen::keystroke_for_char(ch, modifiers));
                        InputStatus::Handled
                    }
                    None => InputStatus::Unhandled,
                }
            }
            _ => InputStatus::Unhandled,
        });
        if !more {
            break;
        }
    }
    flush_moves(&mut pending_moves);
}


struct AndroidSurface {
    window: Arc<AndroidWindow>,
}

impl NativeSurface for AndroidSurface {
    fn window_handle(&self) -> Option<rwh::RawWindowHandle> {
        self.window.raw_window_handle()
    }

    fn display_handle(&self) -> rwh::RawDisplayHandle {
        rwh::RawDisplayHandle::Android(rwh::AndroidDisplayHandle::new())
    }

    fn draw(&self, scene: &Scene, origin: [u32; 2]) {
        self.window.draw_at(scene, origin);
    }

    fn filter_layer(&self, scene: &Scene, extent: Option<[u64; 2]>, filter: &mut gpui::LayerFilter<'_>) -> Option<gpui::LayerTexture> {
        self.window.filter_layer(scene, extent, filter)
    }

    fn filter_cached_layer(&self, source: &gpui::LayerTexture, filter: &mut gpui::LayerFilter<'_>) -> Option<gpui::LayerTexture> {
        self.window.filter_cached_layer(source, filter)
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.window.sprite_atlas().expect("the screen attaches once the renderer exists")
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.window.gpu_specs()
    }

    fn set_keyboard_kind(&self, kind: gpui::TextInputKind) {
        set_editor_kind(kind);
    }

    fn set_keyboard_visible(&self, visible: bool) {
        if visible {
            // An explicit open wins over closing after a resume.
            with_recovery(|recovery| recovery.opened());
        }
        if show_editor(visible) {
            return;
        }
        if visible {
            app().show_soft_input(true);
        } else {
            app().hide_soft_input(true);
        }
    }

    fn front_window_changed(&self) {
        invalidate_front_window_editor();
    }

    fn haptic(&self, kind: gpui::Haptic) {
        let constant = match kind {
            // HapticFeedbackConstants.LONG_PRESS
            gpui::Haptic::LongPress => 0,
        };
        let done = with_activity(|env, activity| {
            env.call_method(activity, "gpuiHaptic", "(I)V", &[jni::objects::JValue::Int(constant)])?;
            Ok(())
        });
        if let Err(error) = done {
            log::warn!("Could not vibrate: {error}");
        }
    }

    fn appearance(&self) -> WindowAppearance {
        appearance()
    }
}

#[cfg(test)]
mod form_tests {
    use super::*;

    /// An edit the editor sent before a popup covered its field never
    /// reaches GPUI, but is acknowledged so GPUI's text is restored.
    #[test]
    fn covered_form_edits_are_acknowledged_but_not_applied() {
        assert_eq!(form_edit(3, 3, Some((false, false))), FormEdit::Apply);
        assert_eq!(form_edit(3, 3, Some((true, false))), FormEdit::Covered);
        assert_eq!(form_edit(3, 3, Some((true, true))), FormEdit::Covered);
        assert_eq!(form_edit(3, 3, Some((false, true))), FormEdit::Apply, "a toast keeps typing active");
        assert_eq!(form_edit(2, 3, Some((false, false))), FormEdit::Stale, "an older field");
        assert_eq!(form_edit(3, 3, None), FormEdit::Stale, "no field");
    }

    /// TerminalIme's composition follows the same rule as the field's
    /// editor: blocked under a popup, live under a toast or with no field.
    #[test]
    fn only_a_popup_over_the_field_blocks_composed_text() {
        assert!(edits_blocked(Some((true, false))));
        assert!(edits_blocked(Some((true, true))));
        assert!(!edits_blocked(Some((false, true))), "a toast keeps typing active");
        assert!(!edits_blocked(Some((false, false))));
        assert!(!edits_blocked(None), "terminal typing has no field");
    }

    /// A field that mounts under a popup with the keyboard up takes focus
    /// when the popup closes; one that mounts uncovered is focused by the
    /// activity.
    #[test]
    fn a_field_mounted_under_a_popup_takes_focus_when_uncovered() {
        const POPUP: (bool, bool) = (true, true);
        const CLEAR: (bool, bool) = (false, false);
        let (owed, now) = form_focus(false, Some((true, POPUP)), true);
        assert_eq!((owed, now), (true, false));
        assert_eq!(form_focus(owed, Some((false, POPUP)), true), (true, false), "still covered");
        assert_eq!(form_focus(owed, Some((false, CLEAR)), true), (false, true), "focus once uncovered");
        assert_eq!(form_focus(owed, Some((false, (false, true))), true), (false, true), "a toast left: focus too");
        assert_eq!(form_focus(false, Some((false, CLEAR)), true), (false, false), "only once");
        assert_eq!(form_focus(false, Some((true, CLEAR)), true), (false, false), "the activity focuses it");
        assert_eq!(form_focus(false, Some((true, POPUP)), false), (false, false), "no keyboard, no focus owed");
        assert_eq!(form_focus(true, Some((false, CLEAR)), false), (false, false), "the keyboard closed meanwhile");
        assert_eq!(form_focus(true, None, true), (false, false), "removed");
        assert_eq!(form_focus(true, Some((true, CLEAR)), true), (false, false), "a new field replaces the debt");
    }

    #[test]
    fn a_keyboard_request_after_mount_waits_for_the_modal_once() {
        let popup = Some((true, false));
        let clear = Some((false, (false, false)));
        let owed = super::defer_form_keyboard(true, 1, popup);
        assert!(owed);
        assert_eq!(form_focus(owed, clear, true), (false, true));
        assert_eq!(form_focus(false, clear, true), (false, false));
        assert!(!super::defer_form_keyboard(false, 1, popup));
        assert!(!super::defer_form_keyboard(true, 2, popup));
        assert!(!super::defer_form_keyboard(true, 1, Some((false, true))));
    }

    /// r85 #1: a field that mounts under a toast with the keyboard up owns
    /// the keyboard at once (the activity focuses it), so nothing is owed
    /// and no later hand-off from TerminalIme can drop keys.
    #[test]
    fn a_field_mounted_under_a_toast_owns_the_keyboard_at_once() {
        const TOAST: (bool, bool) = (false, true);
        assert_eq!(form_focus(false, Some((true, TOAST)), true), (false, false));
        assert_eq!(form_focus(false, Some((false, (false, false))), true), (false, false), "the toast leaving moves nothing");
        assert!(!edits_blocked(Some(TOAST)), "and its edits apply");
    }

    #[test]
    fn releasing_hardware_modifiers_clears_stale_state() {
        const CTRL: u32 = 0x1000;
        const CTRL_LEFT: u32 = 0x2000;
        const CTRL_RIGHT: u32 = 0x4000;
        const META: u32 = 0x10000;
        const META_LEFT: u32 = 0x20000;
        assert!(!modifiers_after_key(Keycode::CtrlLeft, KeyAction::Up, MetaState(0)).control);
        assert!(!modifiers_after_key(Keycode::CtrlLeft, KeyAction::Up, MetaState(CTRL | CTRL_LEFT)).control);
        assert!(modifiers_after_key(Keycode::CtrlLeft, KeyAction::Up, MetaState(CTRL | CTRL_RIGHT)).control);
        assert!(!modifiers_after_key(Keycode::MetaLeft, KeyAction::Up, MetaState(META | META_LEFT)).platform);
        assert!(modifiers_after_key(Keycode::CtrlLeft, KeyAction::Down, MetaState(CTRL | CTRL_LEFT)).control);
    }

    #[test]
    fn hardware_chords_fall_back_when_keymap_suppresses_char() {
        let ctrl = Modifiers { control: true, ..Modifiers::default() };
        let meta = Modifiers { platform: true, ..Modifiers::default() };
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        assert_eq!(hardware_key_char(Keycode::C, ctrl, Some(KeyMapChar::None), || Some(KeyMapChar::Unicode('c'))), Some('c'));
        assert_eq!(hardware_key_char(Keycode::C, ctrl, Some(KeyMapChar::Unicode('\u{3}')), || None), Some('c'));
        assert_eq!(hardware_key_char(Keycode::W, meta, Some(KeyMapChar::None), || None), Some('w'));
        assert_eq!(hardware_key_char(Keycode::A, alt, Some(KeyMapChar::Unicode('€')), || Some(KeyMapChar::Unicode('a'))), Some('€'));
        assert_eq!(hardware_key_char(Keycode::CtrlLeft, ctrl, Some(KeyMapChar::None), || None), None);
        assert_eq!(hardware_key_char(Keycode::VolumeUp, Modifiers::default(), Some(KeyMapChar::None), || None), None);
    }

    #[test]
    fn ime_hidden_finishes_recovery_even_after_epoch_advances() {
        use crate::keyboard_recovery::{Lifecycle, Recovery};
        let t = std::time::Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Lifecycle::Pause, t);
        recovery.event(Lifecycle::Resume, t);
        recovery.event(Lifecycle::GainedFocus, t);
        assert!(recovery.tick(t));
        assert!(recovery.due().is_some());
        // Stale generation-tagged Hidden after show_editor(false) bumped EDITOR_EPOCH is ignored.
        assert!(!handle_hidden_for_recovery(&mut recovery, Some(1), 2));
        assert!(recovery.due().is_some());
        // Generation-independent ImeHidden finishes recovery after attempt 1 confirms the hide.
        assert!(handle_hidden_for_recovery(&mut recovery, None, 2));
        assert!(recovery.due().is_none());
    }

    #[test]
    fn android_enter_keystroke_retains_shift_without_leaking_to_plain_enter() {
        const KEYCODE_ENTER: i32 = 66;
        const SHIFT_BIT: i32 = 4;
        assert_eq!(named_key(Keycode::from(KEYCODE_ENTER as u32)), Some("enter"));
        assert_eq!(
            editor_modifiers(SHIFT_BIT),
            Modifiers { shift: true, ..Modifiers::default() }
        );
        assert_eq!(editor_modifiers(0), Modifiers::default());
        assert_eq!(
            shared_keystroke(KEYCODE_ENTER, SHIFT_BIT, 0),
            Some(Keystroke {
                modifiers: Modifiers { shift: true, ..Modifiers::default() },
                key: "enter".into(),
                key_char: Some("\n".into()),
            })
        );
        assert_eq!(
            shared_keystroke(KEYCODE_ENTER, 0, 0),
            Some(Keystroke {
                modifiers: Modifiers::default(),
                key: "enter".into(),
                key_char: Some("\n".into()),
            })
        );
    }

    #[test]
    fn stale_hidden_or_blocked_keyboard_images_are_dropped() {
        assert!(image_allowed(5, 5, true, 2, None));
        assert!(image_allowed(5, 5, true, 2, Some((false, true))), "a toast does not block edits");
        assert!(!image_allowed(4, 5, true, 2, None), "pane switch or reset bumped EDITOR_EPOCH");
        assert!(!image_allowed(5, 5, false, 2, None), "keyboard already closed");
        assert!(!image_allowed(5, 5, true, 0, None), "editor switched to a non-terminal field");
        assert!(!image_allowed(5, 5, true, 2, Some((true, false))), "modal popup covers a field");
    }

    #[test]
    fn front_window_change_invalidates_queued_keyboard_images() {
        let outgoing_epoch = EDITOR_EPOCH.load(Ordering::Relaxed);
        assert!(image_allowed(outgoing_epoch, outgoing_epoch, true, 2, None));
        let incoming_epoch = next_editor_epoch();
        assert_ne!(incoming_epoch, outgoing_epoch);
        assert!(
            !image_allowed(outgoing_epoch, incoming_epoch, true, 2, None),
            "queued image from outgoing window must not land on incoming window"
        );
        assert!(image_allowed(incoming_epoch, incoming_epoch, true, 2, None));
    }
}

/// Offset of the app content below the system bars, in logical points.
pub fn content_origin() -> gpui::Point<gpui::Pixels> {
    screen::content_origin()
}

/// Place the restore indicator in surface pixels. Size zero retires its owner.
pub fn restore_spinner(owner: i64, [x, y, size]: [i32; 3]) {
    if let Err(error) = with_activity(|env, activity| {
        env.call_method(activity, "restoreSpinner", "(JIII)V", &[
            jni::objects::JValue::Long(owner),
            jni::objects::JValue::Int(x),
            jni::objects::JValue::Int(y),
            jni::objects::JValue::Int(size),
        ])?;
        Ok(())
    }) {
        log::error!("Could not update the restore spinner: {error}");
    }
}

/// Update a non-editable reader on Android's UI thread.
pub fn selectable_reader(data: &str) {
    call_activity_string("selectableReader", data);
}
