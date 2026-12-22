//! VoiceOver on iOS: GPUI's AccessKit tree becomes the Metal view's
//! `UIAccessibilityElement`s ([`crate::a11y_elements`] picks them).
//!
//! - UIKit asks the view for `accessibilityElements` only while an
//!   accessibility client runs (VoiceOver, Switch Control, XCUITest). The
//!   first ask turns GPUI's tree on (`A11yCallbacks::activation`); GPUI then
//!   pushes a tree with every frame ([`A11y::update`]).
//! - When the list of elements changes, UIKit is told
//!   (`UIAccessibilityLayoutChangedNotification`) and asks again.
//! - VoiceOver and Switch Control both off: GPUI stops building the tree.
//! - Double-tap: the elements leave `accessibilityActivate` to UIKit, which
//!   taps their centre, so GPUI's touch controls (strip keys, floating
//!   buttons) get a real touch, not only a synthetic click.

use super::cg_types::ObjcCGRect;
use super::window::{IosWindow, GPUI_WINDOW_IVAR};
use crate::a11y_elements::{self, Item, Kind};
use accesskit_consumer::{Node, NodeId, Tree, TreeChangeHandler};
use gpui::accesskit::{Action, ActionRequest, TreeId, TreeUpdate};
use gpui::{A11yCallbacks};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, CStr};
use std::ptr;
use std::sync::Once;

const ELEMENT_CLASS_NAME: &CStr = c"GpuiAccessibilityElement";
const ELEMENT_NODE_ID_IVAR: &CStr = c"gpui_node_id";
const ELEMENT_VIEW_IVAR: &CStr = c"gpui_view_ptr";
static ELEMENT_CLASS_REGISTERED: Once = Once::new();

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    static UIAccessibilityTraitButton: u64;
    static UIAccessibilityTraitLink: u64;
    static UIAccessibilityTraitImage: u64;
    static UIAccessibilityTraitStaticText: u64;
    static UIAccessibilityTraitHeader: u64;
    static UIAccessibilityTraitSelected: u64;
    static UIAccessibilityTraitNotEnabled: u64;
    static UIAccessibilityTraitAdjustable: u64;
    static UIAccessibilityLayoutChangedNotification: u32;
    static UIAccessibilityVoiceOverStatusDidChangeNotification: *mut AnyObject;
    static UIAccessibilitySwitchControlStatusDidChangeNotification: *mut AnyObject;
    fn UIAccessibilityPostNotification(notification: u32, argument: *mut AnyObject);
    fn UIAccessibilityIsVoiceOverRunning() -> Bool;
    fn UIAccessibilityIsSwitchControlRunning() -> Bool;
}

fn element_class() -> &'static AnyClass {
    ELEMENT_CLASS_REGISTERED.call_once(|| {
        if AnyClass::get(ELEMENT_CLASS_NAME).is_some() {
            return;
        }
        let superclass = class!(UIAccessibilityElement);
        let mut decl = ClassBuilder::new(ELEMENT_CLASS_NAME, superclass)
            .expect("Failed to create GpuiAccessibilityElement class");
        decl.add_ivar::<u64>(ELEMENT_NODE_ID_IVAR);
        decl.add_ivar::<*mut c_void>(ELEMENT_VIEW_IVAR);

        unsafe extern "C" fn did_become_focused(this: *mut AnyObject, _: Sel) {
            dispatch_element_action(this, Action::Focus);
        }
        unsafe extern "C" fn increment(this: *mut AnyObject, _: Sel) {
            dispatch_element_action(this, Action::Increment);
        }
        unsafe extern "C" fn decrement(this: *mut AnyObject, _: Sel) {
            dispatch_element_action(this, Action::Decrement);
        }

        unsafe {
            decl.add_method(
                sel!(accessibilityElementDidBecomeFocused),
                did_become_focused as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(accessibilityIncrement),
                increment as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(accessibilityDecrement),
                decrement as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
        }
        decl.register();
    });
    AnyClass::get(ELEMENT_CLASS_NAME).expect("GpuiAccessibilityElement class not registered")
}

unsafe fn dispatch_element_action(this: *mut AnyObject, action: Action) {
    #[allow(deprecated)]
    let view: *mut c_void = *(*this).get_ivar("gpui_view_ptr");
    if view.is_null() {
        return;
    }
    #[allow(deprecated)]
    let node_id: u64 = *(*this).get_ivar("gpui_node_id");
    if let Some(window) = window_of(view as *mut AnyObject) {
        window.a11y_action(action, gpui::accesskit::NodeId(node_id));
    }
}

unsafe fn detach_element(element: *mut AnyObject) {
    #[allow(deprecated)]
    {
        *(*element).get_mut_ivar::<*mut c_void>("gpui_view_ptr") = ptr::null_mut();
    }
}

struct Ignore;

impl TreeChangeHandler for Ignore {
    fn node_added(&mut self, _: &Node) {}
    fn node_updated(&mut self, _: &Node, _: &Node) {}
    fn focus_moved(&mut self, _: Option<&Node>, _: Option<&Node>) {}
    fn node_removed(&mut self, _: &Node) {}
}

/// One window's accessibility container.
#[derive(Default)]
pub(crate) struct A11y {
    callbacks: Option<A11yCallbacks>,
    /// GPUI builds the tree: between its activation and deactivation.
    building: bool,
    tree: Option<Tree>,
    /// Retained `UIAccessibilityElement`s and what they were last given.
    elements: HashMap<NodeId, (*mut AnyObject, Item)>,
    order: Vec<NodeId>,
    /// The focused AccessKit node last announced to VoiceOver.
    focused: Option<NodeId>,
    /// The retained `NSArray` UIKit reads; null before the first tree.
    array: Option<ptr::NonNull<AnyObject>>,
}

pub(super) struct LayoutChange(Option<Retained<AnyObject>>);

impl LayoutChange {
    pub(super) fn announce(self) {
        let target = self.0.as_deref().map_or(ptr::null_mut(), |element| element as *const AnyObject as *mut AnyObject);
        unsafe { UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, target); }
    }
}

impl Drop for A11y {
    fn drop(&mut self) {
        self.clear();
    }
}

impl A11y {
    pub(crate) fn init(&mut self, callbacks: A11yCallbacks, view: *mut AnyObject) {
        self.callbacks = Some(callbacks);
        if view.is_null() {
            return;
        }
        unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            for name in [
                UIAccessibilityVoiceOverStatusDidChangeNotification,
                UIAccessibilitySwitchControlStatusDidChangeNotification,
            ] {
                let _: () = msg_send![center, addObserver: view, selector: sel!(gpuiAccessibilityStatusChanged:), name: name, object: ptr::null_mut::<AnyObject>()];
            }
        }
    }

    /// GPUI's tree for this frame.
    pub(super) fn update(&mut self, update: TreeUpdate, view: *mut AnyObject, scale: f64) -> Option<LayoutChange> {
        if !self.building {
            return None;
        }
        match self.tree.as_mut() {
            Some(tree) => tree.update_and_process_changes(update, &mut Ignore),
            // Only a whole tree can start one.
            None if update.tree.is_some() => self.tree = Some(Tree::new(update, true)),
            None => return None,
        }
        self.sync(view, scale)
    }

    /// `accessibilityElements`: turns GPUI's tree on at the first ask.
    fn elements(&mut self, view: *mut AnyObject, scale: f64) -> (*mut AnyObject, Option<LayoutChange>) {
        let mut change = None;
        if !self.building {
            if let Some(callbacks) = self.callbacks.as_ref() {
                self.building = true;
                if let Some(initial) = (callbacks.activation)() {
                    change = self.update(initial, view, scale);
                }
            }
        }
        let array = match self.array {
            Some(array) => unsafe {
                let array: *mut AnyObject = msg_send![array.as_ptr(), retain];
                msg_send![array, autorelease]
            },
            None => ptr::null_mut(),
        };
        (array, change)
    }

    /// No client left: GPUI stops building the tree.
    fn deactivate(&mut self) {
        if !std::mem::take(&mut self.building) {
            return;
        }
        if let Some(callbacks) = self.callbacks.as_ref() {
            (callbacks.deactivation)();
        }
        self.tree = None;
        self.clear();
    }

    pub(super) fn clear(&mut self) {
        unsafe {
            for (element, _) in self.elements.values() {
                detach_element(*element);
                let _: () = msg_send![*element, release];
            }
            if let Some(array) = self.array.take() {
                let _: () = msg_send![array.as_ptr(), release];
            }
        }
        self.elements.clear();
        self.order.clear();
        self.focused = None;
    }

    fn perform_action(&mut self, action: Action, target_node: gpui::accesskit::NodeId) {
        if !self.building {
            return;
        }
        if action == Action::Focus {
            self.focused = self
                .elements
                .iter()
                .find(|(_, (_, item))| item.target_node == target_node)
                .map(|(id, _)| *id);
        }
        if let Some(callbacks) = self.callbacks.as_ref() {
            (callbacks.action)(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            });
        }
    }

    fn sync(&mut self, view: *mut AnyObject, scale: f64) -> Option<LayoutChange> {
        let tree = self.tree.as_ref()?;
        let items = a11y_elements::items(tree.state(), scale);
        let order: Vec<NodeId> = items.iter().map(|item| item.id).collect();
        let present: HashSet<NodeId> = order.iter().copied().collect();
        let cls = element_class();
        unsafe {
            self.elements.retain(|id, (element, _)| {
                let keep = present.contains(id);
                if !keep {
                    detach_element(*element);
                    let _: () = msg_send![*element, release];
                }
                keep
            });
            for item in items {
                match self.elements.get_mut(&item.id) {
                    Some((element, shown)) => {
                        if *shown != item {
                            apply(*element, &item);
                            *shown = item;
                        }
                    }
                    None => {
                        let element: *mut AnyObject = msg_send![cls, alloc];
                        let element: *mut AnyObject = msg_send![element, initWithAccessibilityContainer: view];
                        if element.is_null() {
                            continue;
                        }
                        #[allow(deprecated)]
                        {
                            *(*element).get_mut_ivar::<u64>("gpui_node_id") = item.target_node.0;
                            *(*element).get_mut_ivar::<*mut c_void>("gpui_view_ptr") =
                                view as *mut c_void;
                        }
                        apply(element, &item);
                        self.elements.insert(item.id, (element, item));
                    }
                }
            }
            let focused = tree.state().focus_id().filter(|id| self.elements.contains_key(id));
            let layout_changed = order != self.order || self.array.is_none();
            let focus_changed = focused != self.focused;
            if !layout_changed && !focus_changed {
                return None;
            }
            if layout_changed {
                let objects: Vec<*mut AnyObject> =
                    order.iter().filter_map(|id| self.elements.get(id).map(|(element, _)| *element)).collect();
                let array: *mut AnyObject =
                    msg_send![class!(NSArray), arrayWithObjects: objects.as_ptr(), count: objects.len()];
                let array: *mut AnyObject = msg_send![array, retain];
                if let Some(old) = std::mem::replace(&mut self.array, ptr::NonNull::new(array)) {
                    let _: () = msg_send![old.as_ptr(), release];
                }
                self.order = order;
            }
            self.focused = focused;
            let focus_arg = if focus_changed {
                focused
                    .and_then(|id| self.elements.get(&id).map(|(element, _)| *element))
                    .unwrap_or(ptr::null_mut())
            } else {
                ptr::null_mut()
            };
            Some(LayoutChange(Retained::retain(focus_arg)))
        }
    }
}

unsafe fn text(text: &Option<String>) -> *mut AnyObject {
    match text {
        Some(text) => super::util::nsstring(text),
        None => ptr::null_mut(),
    }
}

unsafe fn apply(element: *mut AnyObject, item: &Item) {
    let mut traits = match item.kind {
        Kind::Button => UIAccessibilityTraitButton,
        Kind::Link => UIAccessibilityTraitLink,
        Kind::Image => UIAccessibilityTraitImage,
        Kind::Text => UIAccessibilityTraitStaticText,
        Kind::Heading => UIAccessibilityTraitHeader,
        Kind::TextField | Kind::Other => 0,
    };
    if item.selected {
        traits |= UIAccessibilityTraitSelected;
    }
    if item.disabled {
        traits |= UIAccessibilityTraitNotEnabled;
    }
    if item.adjustable {
        traits |= UIAccessibilityTraitAdjustable;
    }
    let [x, y, width, height] = item.frame;
    let _: () = msg_send![element, setIsAccessibilityElement: Bool::YES];
    let _: () = msg_send![element, setAccessibilityLabel: text(&item.label)];
    let _: () = msg_send![element, setAccessibilityValue: text(&item.value)];
    let _: () = msg_send![element, setAccessibilityHint: text(&item.hint)];
    let _: () = msg_send![element, setAccessibilityTraits: traits];
    let _: () = msg_send![element, setAccessibilityFrameInContainerSpace: ObjcCGRect { x, y, width, height }];
}

unsafe fn window_of(view: *mut AnyObject) -> Option<std::rc::Rc<IosWindow>> {
    #[allow(deprecated)]
    let window: *mut c_void = *(*view).get_ivar(GPUI_WINDOW_IVAR);
    super::ffi::lookup(window)
}

/// The Metal view as an accessibility container.
pub(super) fn add_metal_view_methods(decl: &mut ClassBuilder) {
    unsafe extern "C" fn accessibility_elements(this: *mut AnyObject, _: Sel) -> *mut AnyObject {
        let elements = window_of(this).map_or(ptr::null_mut(), |window| window.accessibility_elements(this));
        let field = super::window::gpui_form_current(this);
        if field.is_null() { return elements; }
        let covered: Bool = msg_send![field, accessibilityElementsHidden];
        if covered.as_bool() { return elements; }
        let controls: *mut AnyObject = msg_send![class!(NSMutableArray), arrayWithObject: field];
        if !elements.is_null() {
            let _: () = msg_send![controls, addObjectsFromArray: elements];
        }
        controls
    }
    unsafe extern "C" fn status_changed(this: *mut AnyObject, _: Sel, _: *mut AnyObject) {
        if UIAccessibilityIsVoiceOverRunning().as_bool() || UIAccessibilityIsSwitchControlRunning().as_bool() {
            return;
        }
        if let Some(window) = window_of(this) {
            window.a11y_deactivate();
        }
    }
    unsafe extern "C" fn is_accessibility_element(_: *mut AnyObject, _: Sel) -> Bool {
        Bool::NO
    }
    unsafe {
        decl.add_method(
            sel!(accessibilityElements),
            accessibility_elements as unsafe extern "C" fn(*mut AnyObject, Sel) -> *mut AnyObject,
        );
        decl.add_method(
            sel!(isAccessibilityElement),
            is_accessibility_element as unsafe extern "C" fn(*mut AnyObject, Sel) -> Bool,
        );
        decl.add_method(
            sel!(gpuiAccessibilityStatusChanged:),
            status_changed as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
        );
    }
}

impl IosWindow {
    fn accessibility_elements(&self, view: *mut AnyObject) -> *mut AnyObject {
        let scale = self.scale_factor() as f64;
        let (elements, change) = match self.a11y.try_borrow_mut() {
            Ok(mut a11y) => a11y.elements(view, scale),
            Err(_) => return ptr::null_mut(),
        };
        if let Some(change) = change { change.announce(); }
        elements
    }

    fn a11y_deactivate(&self) {
        if let Ok(mut a11y) = self.a11y.try_borrow_mut() {
            a11y.deactivate();
        }
    }

    fn a11y_action(&self, action: Action, target_node: gpui::accesskit::NodeId) {
        if let Ok(mut a11y) = self.a11y.try_borrow_mut() {
            a11y.perform_action(action, target_node);
        }
    }
}
