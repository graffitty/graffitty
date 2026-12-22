//! What a screen reader sees on iOS: GPUI's AccessKit tree flattened into
//! the elements a `UIAccessibilityElement` container lists, in tree order.
//!
//! - Controls (buttons, tabs, menu rows, check boxes, text fields) and text
//!   become elements. A control's own labels name it (AccessKit's
//!   `Node::label`), so its text children are not listed again; controls
//!   inside it are.
//! - Everything else (the window, groups, dialogs, lists) only holds
//!   elements.
//! - Hidden nodes and nodes without an on-screen box are left out.

use accesskit_consumer::{Node, NodeId, TreeState};
use gpui::accesskit::{Action, Role, Toggled};

/// How UIKit presents an element (its `accessibilityTraits`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Button,
    Link,
    Image,
    Text,
    Heading,
    TextField,
    /// A control UIKit has no trait for (a splitter, a slider).
    Other,
}

/// One element of the container, in the view's points.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub id: NodeId,
    pub target_node: gpui::accesskit::NodeId,
    pub kind: Kind,
    pub label: Option<String>,
    pub value: Option<String>,
    pub hint: Option<String>,
    pub selected: bool,
    pub disabled: bool,
    pub adjustable: bool,
    /// x, y, width, height in points from the view's origin.
    pub frame: [f64; 4],
}

/// `None`: the role only holds other elements.
fn kind(role: Role) -> Option<Kind> {
    Some(match role {
        Role::Button
        | Role::DefaultButton
        | Role::CheckBox
        | Role::Switch
        | Role::RadioButton
        | Role::Tab
        | Role::MenuItem
        | Role::MenuItemCheckBox
        | Role::MenuItemRadio
        | Role::MenuListOption
        | Role::ListBoxOption
        | Role::ComboBox
        | Role::DisclosureTriangle
        | Role::TreeItem => Kind::Button,
        Role::Link => Kind::Link,
        Role::Image => Kind::Image,
        Role::Label | Role::Paragraph | Role::Status | Role::Alert => Kind::Text,
        Role::Heading => Kind::Heading,
        Role::TextInput
        | Role::MultilineTextInput
        | Role::SearchInput
        | Role::PasswordInput
        | Role::EmailInput
        | Role::NumberInput
        | Role::PhoneNumberInput
        | Role::UrlInput
        | Role::EditableComboBox
        | Role::Terminal => Kind::TextField,
        Role::Splitter | Role::Slider | Role::SpinButton | Role::ScrollBar | Role::ColorWell => {
            Kind::Other
        }
        _ => return None,
    })
}

fn is_control(kind: Kind) -> bool {
    !matches!(kind, Kind::Text | Kind::Image | Kind::Heading)
}

/// The elements of `state`'s tree; AccessKit bounds are physical pixels,
/// `scale` turns them into points.
pub(crate) fn items(state: &TreeState, scale: f64) -> Vec<Item> {
    let mut out = Vec::new();
    for child in state.root().children() {
        walk(child, scale, false, &mut out);
    }
    out
}

fn walk(node: Node<'_>, scale: f64, inside_control: bool, out: &mut Vec<Item>) {
    if node.is_hidden() {
        return;
    }
    let kind = kind(node.role());
    let mut inside = inside_control;
    if let Some(kind) = kind {
        // A control's text already names it.
        if !inside_control || is_control(kind) {
            if let Some(item) = item(&node, kind, scale) {
                out.push(item);
            }
        }
        inside |= is_control(kind);
    }
    for child in node.children() {
        walk(child, scale, inside, out);
    }
}

fn item(node: &Node<'_>, kind: Kind, scale: f64) -> Option<Item> {
    let rect = node.bounding_box()?;
    let scale = if scale > 0. { scale } else { 1. };
    let frame = [rect.x0 / scale, rect.y0 / scale, rect.width() / scale, rect.height() / scale];
    if frame[2] <= 0. || frame[3] <= 0. {
        return None;
    }
    let non_empty = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
    let mut label = non_empty(node.label());
    let mut value = match node.role() {
        // VoiceOver must not read a password back.
        Role::PasswordInput => None,
        _ => non_empty(node.value()),
    };
    if node.label_comes_from_value() {
        label = label.or(value.take());
    }
    if label.is_none() && value.is_none() && !is_control(kind) {
        return None;
    }
    Some(Item {
        id: node.id(),
        target_node: node.locate().0,
        kind,
        label,
        value,
        hint: non_empty(node.description()),
        selected: node.is_selected() == Some(true) || node.toggled() == Some(Toggled::True),
        disabled: node.is_disabled(),
        adjustable: node.data().supports_action(Action::Increment)
            || node.data().supports_action(Action::Decrement),
        frame,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit_consumer::Tree;
    use gpui::accesskit::{Node as Data, NodeId as Id, Rect, Tree as TreeData, TreeId, TreeUpdate};

    fn node(role: Role, bounds: [f64; 4], children: &[u64]) -> Data {
        let mut node = Data::new(role);
        node.set_bounds(Rect { x0: bounds[0], y0: bounds[1], x1: bounds[2], y1: bounds[3] });
        node.set_children(children.iter().map(|id| Id(*id)).collect::<Vec<_>>());
        node
    }

    fn tree(nodes: Vec<(u64, Data)>) -> Tree {
        Tree::new(
            TreeUpdate {
                nodes: nodes.into_iter().map(|(id, node)| (Id(id), node)).collect(),
                tree: Some(TreeData::new(Id(0))),
                tree_id: TreeId::ROOT,
                focus: Id(0),
            },
            true,
        )
    }

    #[test]
    fn controls_and_text_become_elements_in_points() {
        let mut button = node(Role::Button, [20., 40., 120., 80.], &[3]);
        button.set_label("Expand menu");
        let mut text = node(Role::Label, [24., 44., 100., 76.], &[]);
        text.set_value("menu");
        let mut caption = node(Role::Label, [0., 100., 200., 140.], &[]);
        caption.set_value("Touch to start");
        let tree = tree(vec![
            (0, node(Role::Window, [0., 0., 400., 400.], &[1])),
            (1, node(Role::GenericContainer, [0., 0., 400., 400.], &[2, 4])),
            (2, button),
            (3, text),
            (4, caption),
        ]);
        let items = items(tree.state(), 2.);
        assert_eq!(items.len(), 2, "the button's own text is not listed again");
        assert_eq!(items[0].kind, Kind::Button);
        assert_eq!(items[0].label.as_deref(), Some("Expand menu"));
        assert_eq!(items[0].frame, [10., 20., 50., 20.]);
        assert_eq!(items[1].kind, Kind::Text);
        assert_eq!(items[1].label.as_deref(), Some("Touch to start"));
        assert_eq!(items[1].value, None);
    }

    #[test]
    fn a_control_inside_a_control_is_listed_and_toggles_select() {
        let mut tab = node(Role::Tab, [0., 0., 200., 40.], &[2]);
        tab.set_label("Shell");
        tab.set_selected(true);
        let mut close = node(Role::Button, [170., 5., 195., 35.], &[]);
        close.set_label("Close");
        let mut check = node(Role::CheckBox, [0., 50., 40., 90.], &[]);
        check.set_toggled(Toggled::True);
        let tree = tree(vec![
            (0, node(Role::Window, [0., 0., 400., 400.], &[1, 3])),
            (1, tab),
            (2, close),
            (3, check),
        ]);
        let items = items(tree.state(), 1.);
        let labels: Vec<_> = items.iter().map(|item| item.label.as_deref()).collect();
        assert_eq!(labels, [Some("Shell"), Some("Close"), None]);
        assert!(items[0].selected && !items[1].selected && items[2].selected);
    }

    #[test]
    fn hidden_empty_and_secret_nodes_are_left_out() {
        let mut hidden = node(Role::Button, [0., 0., 10., 10.], &[]);
        hidden.set_label("Hidden");
        hidden.set_hidden();
        let mut flat = node(Role::Button, [0., 0., 10., 0.], &[]);
        flat.set_label("Flat");
        let blank = node(Role::Label, [0., 20., 10., 30.], &[]);
        let mut password = node(Role::PasswordInput, [0., 40., 100., 60.], &[]);
        password.set_label("Password");
        password.set_value("hunter2");
        let tree = tree(vec![
            (0, node(Role::Window, [0., 0., 400., 400.], &[1, 2, 3, 4])),
            (1, hidden),
            (2, flat),
            (3, blank),
            (4, password),
        ]);
        let items = items(tree.state(), 1.);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, Kind::TextField);
        assert_eq!(items[0].label.as_deref(), Some("Password"));
        assert_eq!(items[0].value, None);
    }

    #[test]
    fn increment_or_decrement_marks_control_adjustable() {
        let mut splitter = node(Role::Splitter, [10., 0., 20., 400.], &[]);
        splitter.set_label("Resize sidebar");
        splitter.add_action(Action::Increment);
        splitter.add_action(Action::Decrement);
        let mut plain = node(Role::Splitter, [30., 0., 40., 400.], &[]);
        plain.set_label("Static divider");
        let tree = tree(vec![
            (0, node(Role::Window, [0., 0., 400., 400.], &[1, 2])),
            (1, splitter),
            (2, plain),
        ]);
        let items = items(tree.state(), 1.);
        assert_eq!(items.len(), 2);
        assert!(items[0].adjustable);
        assert!(!items[1].adjustable);
    }
}
