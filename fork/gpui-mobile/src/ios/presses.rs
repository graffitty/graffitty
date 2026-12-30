//! iPad hardware keyboard: UIKit presses on the Metal view and the hidden
//! text view become GPUI key events ([`crate::hardware_keys`] decides which).
//!
//! - `pressesBegan`/`pressesEnded`/`pressesCancelled`: GPUI gets the key's
//!   press and release; a held key repeats. What stays with UIKit goes to
//!   the superclass.
//! - `keyCommands`: Escape and Tab with priority over the system (focus
//!   movement, dismissal), so they reach GPUI too.
//! - The text view's edit actions (Cmd+C/X/V/A, the shortcut bar's Paste)
//!   become those Cmd chords; every other edit action is off.

use super::window::{IosWindow, GPUI_WINDOW_IVAR};
use crate::hardware_keys::{self, Route};
use gpui::{Capslock, KeyUpEvent, Keystroke, ModifiersChangedEvent, PlatformInput};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use std::collections::HashSet;
use std::ffi::{c_void, CStr};
use std::sync::Once;

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    static UIKeyInputEscape: *mut AnyObject;
}

#[link(name = "GameController", kind = "framework")]
unsafe extern "C" {
    static GCKeyboardDidConnectNotification: *mut AnyObject;
    static GCKeyboardDidDisconnectNotification: *mut AnyObject;
}

const UI_KEY_MODIFIER_SHIFT: isize = 1 << 17;
const UI_KEY_MODIFIER_CONTROL: isize = 1 << 18;
const UI_KEY_MODIFIER_ALTERNATE: isize = 1 << 19;

static HARDWARE_KEYBOARD_OBSERVERS_REGISTERED: Once = Once::new();

/// Whether a hardware keyboard is currently connected (`GCKeyboard.coalescedKeyboard != nil`).
pub(super) fn hardware_keyboard_connected() -> bool {
    unsafe {
        let Some(cls) = AnyClass::get(c"GCKeyboard") else {
            return false;
        };
        let keyboard: *mut AnyObject = msg_send![cls, coalescedKeyboard];
        !keyboard.is_null()
    }
}

/// Observe `GCKeyboardDidConnectNotification` / `Disconnect` once so windows
/// can keep the hidden text view first responder while a hardware keyboard is
/// attached (enabling CJK/Hangul IME and Ctrl+Space switching without raising
/// the software keyboard) and release it on disconnect.
pub(super) fn register_hardware_keyboard_observers() {
    HARDWARE_KEYBOARD_OBSERVERS_REGISTERED.call_once(|| unsafe {
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let main_queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];

        fn notify_windows(connected: bool) {
            for window in super::ffi::windows() { window.on_hardware_keyboard_changed(connected); }
        }

        let connect_block = block2::RcBlock::new(move |_notification: *mut AnyObject| {
            log::info!("GPUI iOS: Hardware keyboard connected");
            notify_windows(true);
        });
        let disconnect_block = block2::RcBlock::new(move |_notification: *mut AnyObject| {
            log::info!("GPUI iOS: Hardware keyboard disconnected");
            notify_windows(hardware_keyboard_connected());
        });

        let _: *mut AnyObject = msg_send![center,
            addObserverForName: GCKeyboardDidConnectNotification,
            object: std::ptr::null::<AnyObject>(),
            queue: main_queue,
            usingBlock: &*connect_block
        ];
        let _: *mut AnyObject = msg_send![center,
            addObserverForName: GCKeyboardDidDisconnectNotification,
            object: std::ptr::null::<AnyObject>(),
            queue: main_queue,
            usingBlock: &*disconnect_block
        ];

        // A static terminal may have stopped its display link. UIKit can drop
        // first responder without changing GPUI focus or keyboard attachment.
        let retry = block2::RcBlock::new(move |_timer: *mut AnyObject| {
            if hardware_keyboard_connected() {
                for window in super::ffi::windows() {
                    window.recover_hardware_ime();
                }
            }
        });
        let _: *mut AnyObject = msg_send![class!(NSTimer),
            scheduledTimerWithTimeInterval: 0.5_f64,
            repeats: Bool::YES,
            block: &*retry
        ];

        std::mem::forget(connect_block);
        std::mem::forget(disconnect_block);
    });
}

pub(super) fn reset(window: &IosWindow) {
    *window.presses.borrow_mut() = State::default();
    window.dispatch_input(PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent {
        modifiers: Default::default(),
        capslock: Default::default(),
    }));
}

/// A key GPUI got the press of, repeating while held.
struct Repeat {
    view: usize,
    key: Key,
}

#[derive(Default)]
pub(super) struct State {
    /// Keys whose press went to GPUI: their release does too.
    routed: HashSet<u32>,
    repeat: Option<Repeat>,
    /// Physical HID usages distinguish left and right modifiers.
    held: HashSet<u32>,
}

/// One press's `UIKey`.
#[derive(Clone)]
struct Key {
    code: u32,
    flags: u32,
    typed: Option<String>,
    base: Option<String>,
}

impl Key {
    fn keystroke(&self) -> Option<Keystroke> {
        hardware_keys::keystroke(self.code, self.flags, self.typed.as_deref(), self.base.as_deref())
    }
}

unsafe fn string(ns: *mut AnyObject) -> Option<String> {
    if ns.is_null() {
        return None;
    }
    let utf8: *const std::ffi::c_char = unsafe { msg_send![ns, UTF8String] };
    (!utf8.is_null()).then(|| unsafe { CStr::from_ptr(utf8) }.to_string_lossy().into_owned())
}

unsafe fn key_of(press: *mut AnyObject) -> Option<Key> {
    unsafe {
        let key: *mut AnyObject = msg_send![press, key];
        if key.is_null() {
            return None;
        }
        let code: isize = msg_send![key, keyCode];
        let flags: isize = msg_send![key, modifierFlags];
        let typed: *mut AnyObject = msg_send![key, characters];
        let base: *mut AnyObject = msg_send![key, charactersIgnoringModifiers];
        Some(Key { code: code as u32, flags: flags as u32, typed: string(typed), base: string(base) })
    }
}

#[allow(deprecated)]
unsafe fn window_of(view: *mut AnyObject) -> Option<std::rc::Rc<IosWindow>> {
    let window: *mut c_void = unsafe { *(*view).get_ivar(GPUI_WINDOW_IVAR) };
    super::ffi::lookup(window)
}

/// The text view holds an input method's marked text.
unsafe fn composing(view: *mut AnyObject, text_view: bool) -> bool {
    if !text_view {
        return false;
    }
    let marked: *mut AnyObject = unsafe { msg_send![view, markedTextRange] };
    !marked.is_null()
}

fn modifiers_changed(window: &IosWindow, flags: u32) {
    let held = window.presses.borrow().held.iter().fold(0, |flags, &code| flags | hardware_keys::modifier_flag(code));
    let capslock = Capslock { on: hardware_keys::caps_lock(flags) };
    window.set_capslock(capslock.on);
    window.dispatch_input(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
        modifiers: hardware_keys::modifiers(held),
        capslock,
    }));
}

unsafe fn each_press(presses: *mut AnyObject, mut f: impl FnMut(*mut AnyObject)) {
    unsafe {
        let all: *mut AnyObject = msg_send![presses, allObjects];
        let count: usize = msg_send![all, count];
        for index in 0..count {
            f(msg_send![all, objectAtIndex: index]);
        }
    }
}

fn repeat_sel() -> Sel {
    sel!(gpuiRepeatKey)
}

unsafe fn schedule_repeat(view: *mut AnyObject, delay: f64) {
    unsafe {
        let _: () = msg_send![view, performSelector: repeat_sel(), withObject: std::ptr::null_mut::<AnyObject>(), afterDelay: delay];
    }
}

unsafe fn stop_repeat(window: &IosWindow, view: *mut AnyObject) {
    window.presses.borrow_mut().repeat = None;
    unsafe {
        let _: () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: view, selector: repeat_sel(), object: std::ptr::null_mut::<AnyObject>()];
    }
}

unsafe fn began(this: *mut AnyObject, presses: *mut AnyObject, event: *mut AnyObject, superclass: &AnyClass, text_view: bool) {
    unsafe {
        let window = window_of(this);
        // UITextView and the native form fields are children of the Metal view.
        // Their unhandled presses bubble here before UIKit runs its IME.
        // Consuming them again as raw keys sends individual Korean jamo.
        if !text_view {
            let first: Bool = msg_send![this, isFirstResponder];
            if !first.as_bool() {
                let _: () = msg_send![super(this, superclass), pressesBegan: presses, withEvent: event];
                return;
            }
        }
        let composing = composing(this, text_view);
        let pass: *mut AnyObject = msg_send![class!(NSMutableSet), set];
        each_press(presses, |press| {
            let (Some(window), Some(key)) = (window.as_deref(), key_of(press)) else {
                let _: () = msg_send![pass, addObject: press];
                return;
            };
            window.set_capslock(hardware_keys::caps_lock(key.flags));
            match hardware_keys::route(key.code, key.flags, text_view, composing) {
                Route::Text => {
                    let _: () = msg_send![pass, addObject: press];
                }
                Route::Modifier => {
                    window.presses.borrow_mut().held.insert(key.code);
                    modifiers_changed(window, key.flags);
                    if hardware_keys::forward_modifier(key.code, text_view) {
                        let _: () = msg_send![pass, addObject: press];
                    }
                }
                Route::Key => match key.keystroke() {
                    Some(keystroke) => {
                        if text_view {
                            // Commit any active CJK/Hangul composition ahead of
                            // the hardware key (Ctrl/Cmd chord, arrow, Escape,
                            // Tab) so text precedes the key in order.
                            window.commit_composition();
                        }
                        stop_repeat(window, this);
                        {
                            let mut state = window.presses.borrow_mut();
                            state.routed.insert(key.code);
                            state.repeat = Some(Repeat { view: this as usize, key: key.clone() });
                        }
                        window.hardware_key_down(keystroke, false);
                        schedule_repeat(this, hardware_keys::REPEAT_DELAY);
                        if !text_view { window.take_typing_from_metal_view(); }
                    }
                    None => {
                        let _: () = msg_send![pass, addObject: press];
                    }
                },
            }
        });
        let count: usize = msg_send![pass, count];
        if count > 0 {
            let _: () = msg_send![super(this, superclass), pressesBegan: pass, withEvent: event];
        }
    }
}

/// `pressesEnded` and `pressesCancelled`: GPUI's keys are released.
unsafe fn ended(this: *mut AnyObject, presses: *mut AnyObject, event: *mut AnyObject, superclass: &AnyClass, text_view: bool, cancelled: bool) {
    unsafe {
        let window = window_of(this);
        let first_responder = text_view || {
            let first: Bool = msg_send![this, isFirstResponder];
            first.as_bool()
        };
        let pass: *mut AnyObject = msg_send![class!(NSMutableSet), set];
        each_press(presses, |press| {
            let (Some(window), Some(key)) = (window.as_deref(), key_of(press)) else {
                let _: () = msg_send![pass, addObject: press];
                return;
            };
            window.set_capslock(hardware_keys::caps_lock(key.flags));
            let flag = hardware_keys::modifier_flag(key.code);
            if flag != 0 || key.code == 0x39 {
                let was_held = window.presses.borrow_mut().held.remove(&key.code);
                let (notify, forward) = hardware_keys::ended_modifier_action(
                    key.code,
                    text_view,
                    first_responder,
                    was_held,
                );
                if notify {
                    modifiers_changed(window, key.flags);
                }
                if forward {
                    let _: () = msg_send![pass, addObject: press];
                }
                return;
            }
            if !window.presses.borrow_mut().routed.remove(&key.code) {
                let _: () = msg_send![pass, addObject: press];
                return;
            }
            if window.presses.borrow().repeat.as_ref().is_some_and(|r| r.key.code == key.code) {
                stop_repeat(window, this);
            }
            if let Some(keystroke) = key.keystroke() {
                window.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
            }
        });
        let count: usize = msg_send![pass, count];
        if count > 0 {
            if cancelled {
                let _: () = msg_send![super(this, superclass), pressesCancelled: pass, withEvent: event];
            } else {
                let _: () = msg_send![super(this, superclass), pressesEnded: pass, withEvent: event];
            }
        }
    }
}

/// The held key's next repeat, while its view stays first responder.
unsafe fn repeat(this: *mut AnyObject) {
    unsafe {
        let Some(window) = window_of(this) else { return };
        let key = window.presses.borrow().repeat.as_ref().filter(|r| r.view == this as usize).map(|r| r.key.clone());
        let Some(key) = key else { return };
        let first: Bool = msg_send![this, isFirstResponder];
        let Some(keystroke) = key.keystroke().filter(|_| first.as_bool()) else {
            stop_repeat(&window, this);
            return;
        };
        window.hardware_key_down(keystroke, true);
        schedule_repeat(this, hardware_keys::REPEAT_INTERVAL);
    }
}

/// Escape, Tab, Shift+Tab, and modified Return chords (Shift/Alt/Ctrl+Return),
/// ahead of the system's own use of them (`ios_terminal_ime.m:return_commands`).
unsafe fn key_commands(this: *mut AnyObject, superclass: &AnyClass, text_view: bool) -> *mut AnyObject {
    unsafe {
        if composing(this, text_view) {
            return msg_send![super(this, superclass), keyCommands];
        }
        let tab = super::util::nsstring("\t");
        let ret = super::util::nsstring("\r");
        let commands = [
            (UIKeyInputEscape, 0_isize),
            (tab, 0),
            (tab, UI_KEY_MODIFIER_SHIFT),
            (ret, UI_KEY_MODIFIER_SHIFT),
            (ret, UI_KEY_MODIFIER_ALTERNATE),
            (ret, UI_KEY_MODIFIER_CONTROL),
            (ret, UI_KEY_MODIFIER_SHIFT | UI_KEY_MODIFIER_ALTERNATE),
            (ret, UI_KEY_MODIFIER_SHIFT | UI_KEY_MODIFIER_CONTROL),
        ]
        .map(|(input, flags)| {
            let command: *mut AnyObject = msg_send![class!(UIKeyCommand), keyCommandWithInput: input, modifierFlags: flags, action: sel!(gpuiKeyCommand:)];
            let priority: Bool = msg_send![command, respondsToSelector: sel!(setWantsPriorityOverSystemBehavior:)];
            if priority.as_bool() {
                let _: () = msg_send![command, setWantsPriorityOverSystemBehavior: Bool::YES];
            }
            command
        });
        msg_send![class!(NSArray), arrayWithObjects: commands.as_ptr(), count: commands.len()]
    }
}

/// A key command: its key pressed and released.
unsafe fn key_command(this: *mut AnyObject, command: *mut AnyObject) {
    unsafe {
        let Some(window) = window_of(this) else { return };
        let input: *mut AnyObject = msg_send![command, input];
        let flags: isize = msg_send![command, modifierFlags];
        let input = string(input);
        let code = if input == string(UIKeyInputEscape) {
            0x29
        } else if input.as_deref() == Some("\r") {
            0x28
        } else {
            0x2B
        };
        let Some(keystroke) = hardware_keys::keystroke(code, flags as u32, None, None) else { return };
        window.commit_composition();
        window.hardware_key_down(keystroke.clone(), false);
        window.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
    }
}

macro_rules! press_methods {
    ($decl:expr, $superclass:expr, $text_view:expr) => {{
        unsafe extern "C" fn presses_began(this: *mut AnyObject, _: Sel, presses: *mut AnyObject, event: *mut AnyObject) {
            unsafe { began(this, presses, event, $superclass, $text_view) }
        }
        unsafe extern "C" fn presses_ended(this: *mut AnyObject, _: Sel, presses: *mut AnyObject, event: *mut AnyObject) {
            unsafe { ended(this, presses, event, $superclass, $text_view, false) }
        }
        unsafe extern "C" fn presses_cancelled(this: *mut AnyObject, _: Sel, presses: *mut AnyObject, event: *mut AnyObject) {
            unsafe { ended(this, presses, event, $superclass, $text_view, true) }
        }
        unsafe extern "C" fn commands(this: *mut AnyObject, _: Sel) -> *mut AnyObject {
            unsafe { key_commands(this, $superclass, $text_view) }
        }
        unsafe {
            $decl.add_method(sel!(pressesBegan:withEvent:), presses_began as unsafe extern "C" fn(_, _, _, _));
            $decl.add_method(sel!(pressesEnded:withEvent:), presses_ended as unsafe extern "C" fn(_, _, _, _));
            $decl.add_method(sel!(pressesCancelled:withEvent:), presses_cancelled as unsafe extern "C" fn(_, _, _, _));
            $decl.add_method(sel!(keyCommands), commands as unsafe extern "C" fn(_, _) -> _);
        }
    }};
}

unsafe extern "C" fn repeat_key(this: *mut AnyObject, _: Sel) {
    unsafe { repeat(this) }
}

unsafe extern "C" fn command_key(this: *mut AnyObject, _: Sel, command: *mut AnyObject) {
    unsafe { key_command(this, command) }
}

fn add_common(decl: &mut ClassBuilder) {
    unsafe {
        decl.add_method(repeat_sel(), repeat_key as unsafe extern "C" fn(_, _));
        decl.add_method(sel!(gpuiKeyCommand:), command_key as unsafe extern "C" fn(_, _, _));
    }
}

/// The Metal view: first responder while the keyboard is down, every key
/// goes to GPUI.
pub(super) fn add_metal_view_methods(decl: &mut ClassBuilder) {
    fn superclass() -> &'static AnyClass {
        class!(UIView)
    }
    unsafe extern "C" fn can_become_first_responder(_: *mut AnyObject, _: Sel) -> Bool {
        Bool::YES
    }
    press_methods!(decl, superclass(), false);
    add_common(decl);
    unsafe {
        decl.add_method(sel!(canBecomeFirstResponder), can_become_first_responder as unsafe extern "C" fn(_, _) -> _);
    }
}

/// The hidden text view: typing stays with UIKit, the rest goes to GPUI.
pub(super) fn add_text_view_methods(decl: &mut ClassBuilder) {
    fn superclass() -> &'static AnyClass {
        class!(UITextView)
    }
    unsafe extern "C" fn can_perform_action(this: *mut AnyObject, _: Sel, action: Sel, sender: *mut AnyObject) -> Bool {
        unsafe {
            if composing(this, true) {
                return msg_send![super(this, superclass()), canPerformAction: action, withSender: sender];
            }
        }
        Bool::new(hardware_keys::edit_action_chord(&action.name().to_string_lossy()).is_some())
    }
    unsafe extern "C" fn edit_action(this: *mut AnyObject, action: Sel, _: *mut AnyObject) {
        unsafe {
            let (Some(window), Some(keystroke)) = (window_of(this), hardware_keys::edit_action_chord(&action.name().to_string_lossy())) else {
                return;
            };
            window.commit_composition();
            window.hardware_key_down(keystroke.clone(), false);
            window.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
        }
    }
    press_methods!(decl, superclass(), true);
    add_common(decl);
    unsafe {
        decl.add_method(sel!(canPerformAction:withSender:), can_perform_action as unsafe extern "C" fn(_, _, _, _) -> _);
        for action in [sel!(copy:), sel!(cut:), sel!(paste:), sel!(selectAll:)] {
            decl.add_method(action, edit_action as unsafe extern "C" fn(_, _, _));
        }
    }
}
