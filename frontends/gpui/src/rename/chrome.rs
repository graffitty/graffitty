//! DialogTheme and DialogActionLayout for in-window dialogs: one panel,
//! title, button and action row for every dialog.
use gpui::{BoxShadow, Div, ElementId, InteractiveElement, ParentElement, Pixels, Point, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, div, hsla, point, px, rgb};

/// UIAccent.ACCENT: the focus ring.
const ACCENT: u32 = 0xc6a0f6;

/// ResponsiveDialogs.fit_in_rect: scale an oversized embedded dialog down so
/// its whole form stays inside the usable viewport (after the 12/32/12/12 pt
/// backdrop margins) instead of clipping or scrolling off-screen.
pub(crate) fn fit_scale(viewport: Size<Pixels>, min_size: [f32; 2]) -> f32 {
    let avail_w = (f32::from(viewport.width) - 24.).max(1.);
    let avail_h = (f32::from(viewport.height) - 44.).max(1.);
    (avail_w / min_size[0].max(1.)).min(avail_h / min_size[1].max(1.)).clamp(0.45, 1.)
}

/// The frame's padding at full size.
const PADDING: f32 = 12.;

/// Widens a scrolling list in [`panel_scaled`] into the frame's right padding.
/// Its rows keep their width, and its scroll bar runs beside them.
pub(crate) fn beside_bar<E: Styled>(list: E, factor: f32) -> E {
    let gutter = px(PADDING * factor.clamp(0.45, 1.) - 1.);
    list.mr(-gutter).pr(gutter)
}

/// DialogTheme's embedded frame: #242830, radius 18, a #414853 border and a
/// 12 pt shadow 5 pt down; labels #d8dde6.
/// Scale the frame with [`fit_scale`].
pub(crate) fn panel_scaled(factor: f32) -> Div {
    let f = factor.clamp(0.45, 1.);
    div()
        .rounded(px(18. * f))
        .border_1()
        .border_color(rgb(0x414853))
        .bg(rgb(0x242830))
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.35),
            offset: point(px(0.), px(5. * f)),
            blur_radius: px(12. * f),
            spread_radius: px(0.),
            inset: false,
        }])
        .p(px(PADDING * f))
        .text_size(px(20. * f))
        .text_color(rgb(0xd8dde6))
}

/// The dialog's title: #edf0f5, centred.
pub(crate) fn title(text: impl Into<SharedString>) -> Div {
    div().flex().justify_center().text_color(rgb(0xedf0f5)).child(text.into())
}

/// DialogTheme's Button: at least 104×42, radius 10, #343b46 with lighter
/// hover and darker press, a #515c6c border and #eef2f8 text; disabled
/// #292e36 with #838c99 text. `focused` draws the 2 pt accent ring.
pub(crate) fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, focused: bool) -> Stateful<Div> {
    button_face_scaled(id, enabled, focused, 1., None).child(label.into())
}

/// [`button`] scaled by `factor` (<= 1.0) for [`fit_scale`].
pub(crate) fn button_scaled(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, focused: bool, factor: f32) -> Stateful<Div> {
    let label = label.into();
    button_face_scaled(id, enabled, focused, factor, None)
        .aria_label(label.clone())
        .child(label)
}

/// A button face for text or icons, with an optional action colour.
pub(crate) fn button_face_scaled(id: impl Into<ElementId>, enabled: bool, focused: bool, factor: f32, color: Option<u32>) -> Stateful<Div> {
    let f = factor.clamp(0.45, 1.);
    let face = div()
        .id(id)
        .role(gpui::Role::Button)
        .min_w(px(104. * f))
        .h(px(42. * f))
        .px(px(14. * f))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .rounded(px(10. * f))
        .border_1()
        .border_color(rgb(0x515c6c));
    let face = if enabled {
        let (base, hover, pressed, text) = if let Some(color) = color {
            let base = gpui::Hsla::from(rgb(color));
            (base, base.blend(gpui::white().opacity(0.12)), base.blend(gpui::black().opacity(0.15)), gpui::white())
        } else {
            (rgb(0x343b46).into(), rgb(0x424c5b).into(), rgb(0x2a313c).into(), rgb(0xeef2f8).into())
        };
        face.cursor_pointer()
            .bg(base)
            .text_color(text)
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
    } else {
        face.bg(rgb(0x292e36)).text_color(rgb(0x838c99))
    };
    // The focus box: 2 pt, radius 11, expanded 2 pt beyond the button.
    if focused {
        face.shadow(vec![BoxShadow {
            color: rgb(ACCENT).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }])
    } else {
        face
    }
}

/// DialogActionLayout: the buttons together at the right edge, wrapping by
/// button with 8 pt gaps.
pub(crate) fn actions() -> Div {
    div().flex().flex_wrap().justify_end().gap(px(8.))
}

/// ResponsiveDialogs.fit: a dialog stays 12 pt from the sides, 32 pt from
/// the top and 12 pt from the bottom of the usable window, centred there.
pub(crate) fn backdrop() -> Div {
    div().absolute().inset_0().pt(px(32.)).px(px(12.)).pb(px(12.)).flex().items_center().justify_center()
}

/// UIAccent's text selection fill, its selected text and the caret.
pub(crate) const SELECTION: u32 = 0x68408d;
pub(crate) const SELECTED_TEXT: u32 = 0xfaf5ff;
pub(crate) const CARET: u32 = ACCENT;

/// UIAccent's CheckBox: an unchecked box is a 12 pt #9aa9b9 outline with
/// radius 2 in a 16 pt cell; a checked one is accent with its check.
pub(crate) fn check(checked: bool) -> Div {
    let face = div().size(px(12.)).rounded(px(2.)).flex().items_center().justify_center();
    let face = if checked {
        face.bg(rgb(ACCENT)).child(gpui::svg().path("check.svg").size(px(10.)).text_color(rgb(0x242830)))
    } else {
        face.border_2().border_color(rgb(0x9aa9b9))
    };
    div().size(px(16.)).flex_none().flex().items_center().justify_center().child(face)
}

/// UIAccent's radio: a 12 pt #9aa9b9 ring in a 16 pt cell; a chosen one is
/// an accent ring around an accent dot.
pub(crate) fn radio(checked: bool) -> Div {
    let ring = div().size(px(12.)).rounded_full().border_2().flex().items_center().justify_center();
    let ring = if checked {
        ring.border_color(rgb(ACCENT)).child(div().size(px(4.)).rounded_full().bg(rgb(ACCENT)))
    } else {
        ring.border_color(rgb(0x9aa9b9))
    };
    div().size(px(16.)).flex_none().flex().items_center().justify_center().child(ring)
}

/// A check box and its label, 8 pt apart (DialogTheme's h_separation).
pub(crate) fn check_row(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::CheckBox)
        .aria_toggled(if checked {
            gpui::accesskit::Toggled::True
        } else {
            gpui::accesskit::Toggled::False
        })
        .aria_label(label.clone())
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(check(checked))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::{actions, backdrop, button, button_face_scaled, button_scaled, check, check_row, fit_scale, panel_scaled};
    use gpui::{AbsoluteLength, BoxShadow, DefiniteLength, Display, Fill, FlexWrap, Hsla, JustifyContent, Length, Styled, WhiteSpace, point, px, rgb, size, white};

    #[test]
    fn oversized_dialogs_scale_to_fit_usable_viewport() {
        assert_eq!(fit_scale(size(px(1200.), px(800.)), [680., 560.]), 1.);
        // Phone portrait: 390x844 usable width is 366, so a 680 pt form scales down.
        let portrait = fit_scale(size(px(390.), px(844.)), [680., 560.]);
        assert!((portrait - 366. / 680.).abs() < 1e-4);
        // Phone landscape with IME open: usable height drives the scale.
        let landscape = fit_scale(size(px(800.), px(300.)), [460., 360.]);
        assert!((landscape - 256. / 360.).abs() < 1e-4);
    }

    /// Dialog panel corners, minimum button height and radius, keyboard-focus
    /// accent ring, and checkbox separation without button padding leaking
    /// into checkbox rows.
    #[test]
    fn dialog_chrome_matches_theme_metrics_focus_ring_and_checkbox_separation() {
        let mut panel = panel_scaled(1.0);
        let panel_style = panel.style();
        assert_eq!(panel_style.corner_radii.top_left, Some(AbsoluteLength::Pixels(px(18.))));
        assert_eq!(panel_style.corner_radii.bottom_left, Some(AbsoluteLength::Pixels(px(18.))));
        assert_eq!(panel_style.background, Some(Fill::from(rgb(0x242830))));
        assert_eq!(panel_style.border_color, Some(Hsla::from(rgb(0x414853))));
        let panel_shadows = panel_style.box_shadow.as_ref().expect("panel shadow");
        assert_eq!(panel_shadows.len(), 1);
        assert_eq!(panel_shadows[0].offset, point(px(0.), px(5.)));
        assert_eq!(panel_shadows[0].blur_radius, px(12.));

        let mut clamped = panel_scaled(0.2);
        assert_eq!(
            clamped.style().corner_radii.bottom_left,
            Some(AbsoluteLength::Pixels(px(18. * 0.45))),
            "factor clamps at 0.45",
        );

        let mut unfocused = button("ok", "Close chromium", true, false);
        let unfocused_style = unfocused.style();
        assert_eq!(unfocused_style.corner_radii.top_left, Some(AbsoluteLength::Pixels(px(10.))));
        assert_eq!(unfocused_style.size.height, Some(Length::from(px(42.))));
        assert_eq!(unfocused_style.min_size.width, Some(Length::from(px(104.))));
        assert_eq!(unfocused_style.background, Some(Fill::from(rgb(0x343b46))));
        assert_eq!(unfocused_style.border_color, Some(Hsla::from(rgb(0x515c6c))));
        assert!(unfocused_style.box_shadow.is_none());

        let mut focused = button("ok", "Close chromium", true, true);
        let focus_shadows = focused.style().box_shadow.as_ref().expect("focus ring");
        assert_eq!(
            focus_shadows.as_slice(),
            [BoxShadow {
                color: rgb(super::ACCENT).into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: false,
            }]
            .as_slice()
        );

        let mut disabled = button("ok", "Close chromium", false, false);
        assert_eq!(disabled.style().background, Some(Fill::from(rgb(0x292e36))));

        let mut half = button_scaled("ok", "Close chromium", true, false, 0.5);
        let half_style = half.style();
        assert_eq!(half_style.corner_radii.top_left, Some(AbsoluteLength::Pixels(px(5.))));
        assert_eq!(half_style.size.height, Some(Length::from(px(21.))));
        assert_eq!(half_style.min_size.width, Some(Length::from(px(52.))));

        let mut row = check_row("chk", true, "Option");
        let row_style = row.style();
        assert_eq!(row_style.gap.width, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(8.)))));
        assert_eq!(row_style.padding.left, None);
        assert_eq!(row_style.padding.right, None);
        assert_eq!(row_style.padding.top, None);
        assert_eq!(row_style.padding.bottom, None);

        let mut box_cell = check(false);
        assert_eq!(box_cell.style().size.width, Some(Length::from(px(16.))));
        assert_eq!(box_cell.style().size.height, Some(Length::from(px(16.))));

        let mut action_row = actions();
        assert_eq!(action_row.style().gap.width, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(8.)))));

        let mut overlay = backdrop();
        let overlay_style = overlay.style();
        assert_eq!(overlay_style.padding.top, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(32.)))));
        assert_eq!(overlay_style.padding.left, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(12.)))));
        assert_eq!(overlay_style.padding.right, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(12.)))));
        assert_eq!(overlay_style.padding.bottom, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(12.)))));
    }

    /// Action row and button chrome invariants: buttons wrap whole-button
    /// right-aligned with 8 pt gaps, keep `whitespace_nowrap` + 14 pt
    /// horizontal padding + 42 pt height at scale 1.0, and preserve semantic
    /// action colours and focus rings.
    #[test]
    fn action_row_wraps_right_aligned_and_semantic_buttons_keep_nowrap_and_focus_ring() {
        let mut action_row = actions();
        let row_style = action_row.style();
        assert_eq!(row_style.display, Some(Display::Flex));
        assert_eq!(row_style.flex_wrap, Some(FlexWrap::Wrap));
        assert_eq!(row_style.justify_content, Some(JustifyContent::End));
        assert_eq!(row_style.gap.width, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(8.)))));
        assert_eq!(row_style.gap.height, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(8.)))));

        let mut cancel = button_face_scaled("cancel-close", true, true, 1.0, None);
        let cancel_style = cancel.style();
        assert_eq!(cancel_style.text.white_space, Some(WhiteSpace::Nowrap));
        assert_eq!(cancel_style.padding.left, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(14.)))));
        assert_eq!(cancel_style.padding.right, Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(14.)))));
        assert_eq!(cancel_style.min_size.width, Some(Length::from(px(104.))));
        assert_eq!(cancel_style.size.height, Some(Length::from(px(42.))));
        assert_eq!(cancel_style.box_shadow.as_ref().map(Vec::len), Some(1));

        // Semantic action colours (green Detach and danger Kill Server / Close).
        for (id, color) in [("confirm-close", 0x287346_u32), ("kill-server", 0xff625c_u32)] {
            let mut btn = button_face_scaled(id, true, true, 1.0, Some(color));
            let style = btn.style();
            assert_eq!(style.background, Some(Fill::from(Hsla::from(rgb(color)))));
            assert_eq!(style.text.color, Some(white()));
            assert_eq!(style.text.white_space, Some(WhiteSpace::Nowrap));
            assert_eq!(style.box_shadow.as_ref().map(Vec::len), Some(1));
        }
    }
}


#[derive(Default, Clone, Debug)]
pub(super) struct DialogPlacement {
    pub offset: Point<Pixels>,
    pub grab: Option<Point<Pixels>>,
    pub measured: std::rc::Rc<std::cell::Cell<Size<Pixels>>>,
}

impl DialogPlacement {
    pub fn bounded(&self, viewport: Size<Pixels>) -> Point<Pixels> {
        let panel = self.measured.get();
        let x = ((viewport.width - panel.width) * 0.5 - px(12.)).max(px(0.));
        let y = ((viewport.height - panel.height) * 0.5 - px(22.)).max(px(0.));
        point(self.offset.x.clamp(-x, x), self.offset.y.clamp(-y, y))
    }
}

#[core::prelude::v1::test]
fn moved_dialog_stays_reachable_on_resize() {
    let placement = DialogPlacement { offset: point(px(800.), px(-200.)), ..Default::default() };
    placement.measured.set(gpui::size(px(600.), px(300.)));
    assert_eq!(placement.bounded(gpui::size(px(800.), px(500.))), point(px(88.), px(-78.)));
    assert_eq!(placement.bounded(gpui::size(px(400.), px(300.))), Point::default());
}
