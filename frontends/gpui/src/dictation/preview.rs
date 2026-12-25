//! DictationBar and DictationPreview: the transcript card above the floating
//! microphone (UI-06S).
//!
//! - Up to four wrapped lines, then it scrolls with a scrollbar.
//! - New words follow the end. Scrolling away pauses following; coming back
//!   to the end resumes it once the finger, fling or scrollbar lets go.
//! - Layout changes (new words, a new width) never count as user scrolling.
//! - Finger and trackpad scrolling stretch at both ends (`crate::elastic`).
use super::*;
use graffitty_scene_core::scroll::scroll_thumb;
use std::cell::{Cell, RefCell};

/// The preview's scroll list, kept across renders.
const KEY: &str = "dictation-preview";
pub(super) const LINE: f32 = 22.;
/// DictationBar._fit_preview: one to four lines plus 16 px.
const LINES: f32 = 4.;
const PAD: f32 = 8.;
/// The default scrollbar width and shortest thumb.
const BAR_WIDTH: f32 = 8.;
const MIN_THUMB: f64 = 20.;

/// DictationPreview's sticky end and scrollbar drag.
pub(super) struct Preview {
    list: crate::elastic::ElasticList,
    /// `follow_end`: new words keep the last line in view.
    follow: Cell<bool>,
    /// The offset seen last frame; a change since then is a scroll.
    seen: Cell<f32>,
    pinned: Cell<Option<f32>>,
    /// A scrollbar drag: the pointer's y and the offset at the press.
    drag: Cell<Option<(f32, f32)>>,
    /// The transcript's last laid-out text: taps and the caret map through it.
    layout: RefCell<Option<TextLayout>>,
}

impl Default for Preview {
    fn default() -> Self {
        Self { list: Default::default(), follow: Cell::new(true), seen: Cell::new(0.), pinned: Cell::new(None), drag: Cell::new(None), layout: RefCell::new(None) }
    }
}

impl Preview {
    /// Where the caret at byte `index` is drawn, in window coordinates.
    pub(super) fn caret_at(&self, index: usize) -> Option<Point<Pixels>> {
        self.layout.borrow().as_ref()?.position_for_index(index)
    }

    /// DictationPreview.reset: a fresh recording follows from the top.
    pub(super) fn reset(&self) {
        self.follow.set(true);
        self.seen.set(0.);
        self.pinned.set(None);
        self.drag.set(None);
        let list = &self.list;
        list.handle().set_offset(Point::default());
        list.handle().set_overscroll(Point::default());
    }

    /// One frame of DictationPreview._restore: whether to pin the end now.
    ///
    /// - A moved offset is the user's (or our pin's) scroll: follow again
    ///   only at the end, within a pixel.
    /// - An unmoved offset keeps the decision, so words arriving under a
    ///   still finger do not change it.
    /// - `busy` (finger, fling, spring-back, scrollbar drag) never pins.
    fn follow_end(&self, offset: f32, max: f32, busy: bool) -> bool {
        // A second line can wrap before the previous automatic scroll
        // appears. Reaching that old bottom is not a scroll away by the user.
        let pinned = self.pinned.take().is_some_and(|y| (offset - y).abs() <= 1.);
        if (busy || !pinned) && (offset - self.seen.get()).abs() > 0.5 {
            self.follow.set(max - offset <= 1.);
        }
        self.seen.set(offset);
        let follow = self.follow.get() && !busy;
        self.pinned.set(follow.then_some(max));
        follow
    }
}

/// ScrollBar's thumb drag: the offset moves by the pointer's travel over
/// the track left beside the thumb, in proportion to the range.
fn drag_offset(at_press: f32, travel: f32, track: f32, thumb: f32, range: f32) -> f32 {
    (at_press + travel / (track - thumb).max(1.) * range).clamp(0., range.max(0.))
}

impl Desktop {
    /// DictationBar: the transcript, its status line and ×, `bottom`
    /// px above the window's bottom edge. None while there is nothing to show.
    pub(crate) fn dictation_bar(&self, bottom: f32, win: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = &self.dictation;
        if !d.shown() {
            return None;
        }
        let view = f32::from(win.viewport_size().width);
        let width = (view - 24.).clamp(0., 720.);
        let list = &d.preview.list;
        let handle = list.handle().clone();
        let offset = -f32::from(handle.offset().y);
        let max = f32::from(handle.max_offset().y);
        let dragging = d.preview.drag.get().is_some();
        if d.preview.follow_end(offset, max, list.active() || dragging) {
            handle.scroll_to_bottom();
        }
        let empty = d.draft.text.is_empty();
        let text = self.dictation_text(empty, cx);
        let scroll = div()
            .id(KEY)
            .max_h(px(LINES * LINE + 2. * PAD))
            .overflow_y_scroll()
            .elastic_y(list)
            .py(px(PAD))
            .pr(px(BAR_WIDTH + 4.))
            .text_size(px(16.))
            .line_height(px(LINE))
            .text_color(if empty { rgba(0xffffff66) } else { rgba(0xffffffed) })
            .whitespace_normal()
            .child(text);
        // Outside the scrolled text, which would clip the handles.
        let touch = (!empty && d.editable())
            .then(|| self.draft_touch_layer(crate::touch_field::Draft::Dictation, d.preview.layout.borrow().clone().expect("just drawn"), cx))
            .flatten();
        let mut preview = div().relative().child(scroll).children(touch);
        if max > 0.5 {
            preview = preview.child(self.preview_scroll_bar(&handle, offset, max, dragging, cx));
        }
        let mut column = div().flex_1().min_w_0().flex().flex_col().child(preview);
        if !d.status.is_empty() {
            column = column.child(div().text_size(px(14.)).text_color(rgb(0xff8b98)).whitespace_normal().child(d.status.clone()));
        }
        let notice = if d.reconnecting() { Some(RECONNECTING) } else { d.preview_waiting.then_some(WAIT_MESSAGE) };
        if let Some(notice) = notice.filter(|_| d.status.is_empty()) {
            column = column.child(div().text_size(px(14.)).text_color(rgb(0xffd184)).whitespace_normal().child(self.label(notice)));
        }
        if let Some(confirmed) = &d.confirmed_target_label
            && d.status.is_empty()
            && !d.recording()
            && !d.delivering()
        {
            column = column.child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(0x8fd3ff))
                    .whitespace_normal()
                    .child(self.label("Destination: %s").replacen("%s", confirmed, 1)),
            );
        }
        if d.recovery_shown() {
            column = column.child(self.dictation_recovery_controls(cx));
        }
        let cancel = div()
            .id("cancel-dictation")
            .cursor_pointer()
            .size(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(24.))
            .child("×")
            .tooltip(crate::browser::hint(self.label("Cancel")))
            .on_click(cx.listener(|ui, _, _, cx| ui.cancel_dictation(cx)));
        let bar = div()
            .flex_shrink_0()
            .occlude()
            .bg(rgba(0x0f141ce6))
            .border_1()
            .border_color(rgba(0xffffff1f))
            .rounded(px(18.))
            .p(px(10.))
            .flex()
            .gap(px(8.))
            .items_start()
            .child(column)
            .child(cancel)
            .on_mouse_down_out(cx.listener(|ui, _, _, cx| ui.blur_dictation(cx)))
            .when(d.bar_focused(), |bar| bar.child(self.field_input(gpui::TextInputKind::Text, cx)));
        // DictationBar._layout_bar: its bottom `bottom` px up, its top at
        // least 8 px down; a taller bar runs past its bottom instead.
        Some(
            div()
                .absolute()
                .top(px(8.))
                .bottom_0()
                .left(px((view - width) / 2.))
                .w(px(width))
                .flex()
                .flex_col()
                .child(div().flex_1())
                .child(bar)
                .child(div().h(px(bottom)).flex_shrink(1.))
                .children(self.dictation_menu(cx))
                .into_any_element(),
        )
    }

    /// Draft recovery bar: copy draft, choose a live destination pane, and
    /// explicitly confirm before retargeting (never auto-sends).
    fn dictation_recovery_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.dictation;
        let can_retarget = d.target_problem.is_some_and(TargetProblem::can_retarget)
            && !self.messages.server_lost();
        let pill = |id: &'static str, label: String, accent: bool| {
            let (bg, border, hover_bg) = if accent {
                (rgba(0x5a8cff38), rgba(0x88b0ff99), rgba(0x5a8cff55))
            } else {
                (rgba(0xffffff14), rgba(0xffffff29), rgba(0xffffff24))
            };
            div()
                .id(id)
                .cursor_pointer()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(bg)
                .border_1()
                .border_color(border)
                .hover(move |style| style.bg(hover_bg))
                .text_size(px(13.))
                .text_color(rgba(0xffffffed))
                .child(label)
        };
        let copy_label = if d.draft_copied {
            self.label("Draft copied")
        } else {
            self.label("Copy draft")
        };
        let mut actions = div()
            .pt(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(pill("dictation-copy-draft", copy_label, false).on_click(cx.listener(
                |ui, _, _, cx| {
                    ui.copy_dictation_draft(cx);
                    cx.stop_propagation();
                },
            )));
        if can_retarget {
            actions = actions.child(
                pill("dictation-choose-target", self.label("Choose destination…"), false).on_click(
                    cx.listener(|ui, _, _, cx| {
                        ui.toggle_dictation_retarget_picker(cx);
                        cx.stop_propagation();
                    }),
                ),
            );
        }
        if d.confirmed_target_label.is_some() && d.target_problem.is_none() {
            actions = actions.child(
                pill("dictation-send-draft", self.label("Send"), true).on_click(cx.listener(
                    |ui, _, _, cx| {
                        ui.send_dictation_draft(cx);
                        cx.stop_propagation();
                    },
                )),
            );
        }
        let mut container = div().flex().flex_col().child(actions);
        if can_retarget && let Some(choice) = &d.pending_retarget {
            let confirm_row = div()
                .mt(px(6.))
                .p(px(8.))
                .rounded(px(10.))
                .bg(rgba(0xffffff0f))
                .border_1()
                .border_color(rgba(0xffffff24))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.))
                        .text_color(rgba(0xffffffeb))
                        .whitespace_normal()
                        .child(self.label("Selected: %s").replacen("%s", &choice.label, 1)),
                )
                .child(
                    pill("dictation-confirm-target", self.label("Confirm destination"), true)
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.confirm_dictation_retarget(cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    pill("dictation-cancel-retarget", self.label("Cancel"), false).on_click(
                        cx.listener(|ui, _, _, cx| {
                            ui.cancel_dictation_retarget(cx);
                            cx.stop_propagation();
                        }),
                    ),
                );
            container = container.child(confirm_row);
        }
        if can_retarget && d.retarget_picker_open {
            let candidates = self.dictation_target_candidates();
            let mut list = div()
                .id("dictation-target-list")
                .mt(px(6.))
                .max_h(px(150.))
                .overflow_y_scroll()
                .p(px(4.))
                .rounded(px(10.))
                .bg(rgba(0x090d14f0))
                .border_1()
                .border_color(rgba(0xffffff24))
                .flex()
                .flex_col()
                .gap(px(2.));
            if candidates.is_empty() {
                list = list.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(13.))
                        .text_color(rgba(0xffffff8c))
                        .child(self.label("No available panes in this workspace.")),
                );
            } else {
                for (index, candidate) in candidates.into_iter().enumerate() {
                    let selected = d.pending_retarget.as_ref().is_some_and(|p| {
                        p.pane == candidate.pane && p.workspace == candidate.workspace
                    });
                    let row_bg = if selected { rgba(0x5a8cff33) } else { rgba(0x00000000) };
                    let label = candidate.label.clone();
                    list = list.child(
                        div()
                            .id(("dictation-target-option", index))
                            .cursor_pointer()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(row_bg)
                            .hover(|style| style.bg(rgba(0xffffff1a)))
                            .text_size(px(13.))
                            .text_color(rgba(0xffffffed))
                            .min_w_0()
                            .truncate()
                            .child(label)
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                ui.select_dictation_retarget(candidate.clone(), cx);
                                cx.stop_propagation();
                            })),
                    );
                }
            }
            container = container.child(list);
        }
        container.into_any_element()
    }

    /// The transcript, or "Listening…" while empty. Once editable it takes
    /// taps, drags and the editing menu, and shows the caret and selection
    /// while focused ([`super::edit`]).
    fn dictation_text(&self, empty: bool, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.dictation;
        let focused = d.bar_focused();
        let field = &d.draft;
        let styled = if empty {
            StyledText::new(self.label("Listening…"))
        } else {
            let highlight = match (&field.marked, field.selection()) {
                _ if !focused => None,
                (Some(marked), _) => Some((
                    marked.clone(),
                    HighlightStyle {
                        underline: Some(UnderlineStyle { thickness: px(1.), color: Some(rgba(0xffffffed).into()), wavy: false }),
                        ..Default::default()
                    },
                )),
                (None, selected) if !selected.is_empty() => {
                    Some((selected, HighlightStyle { background_color: Some(rgba(0x5a8cff73).into()), ..Default::default() }))
                }
                _ => None,
            };
            StyledText::new(field.text.clone()).with_highlights(highlight)
        };
        let layout = styled.layout().clone();
        d.preview.layout.replace(Some(layout.clone()));
        let index = move |at: Point<Pixels>| if empty { 0 } else { layout.index_for_position(at).unwrap_or_else(|i| i) };
        let caret = focused.then(|| {
            let layout = styled.layout().clone();
            let at = if empty { 0 } else { field.caret };
            canvas(|_, _, _| (), move |_, _, window, _| {
                if let Some(origin) = layout.position_for_index(at) {
                    window.paint_quad(fill(Bounds::new(origin, size(px(2.), px(LINE))), rgba(0xffffffed)));
                }
            })
            .absolute()
            .size_full()
        });
        let text = div().id("dictation-text").relative().child(styled).children(caret);
        if !d.editable() {
            return text.into_any_element();
        }
        let (press, menu, drag) = (index.clone(), index.clone(), index);
        text.cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                ui.focus_dictation(press(e.position), e.click_count, e.modifiers.shift, win, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                ui.open_dictation_menu(menu(e.position), e.position, win, cx);
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) && ui.dictation.bar_focused() {
                    ui.dictation.draft.drag_to(drag(e.position));
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// The preview's scrollbar: a capsule whose thumb shortens with the pull
    /// (GE-12). Dragging it scrolls and pauses following until the release.
    fn preview_scroll_bar(&self, handle: &ScrollHandle, offset: f32, max: f32, dragging: bool, cx: &mut Context<Self>) -> AnyElement {
        let page = f64::from(handle.bounds().size.height);
        let stretch = f64::from(handle.overscroll().y);
        let (start, length) = scroll_thumb(page, f64::from(offset), f64::from(max), page, stretch, MIN_THUMB);
        let ui = cx.weak_entity();
        // The drag follows the pointer anywhere in the window.
        let capture = canvas(|_, _, _| (), move |_, _, window, _| {
            let motion = ui.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = motion.update(cx, |ui, cx| ui.drag_preview(f32::from(e.position.y), cx));
                }
            });
            let release = ui.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    let _ = release.update(cx, |ui, cx| {
                        if ui.dictation.preview.drag.take().is_some() {
                            cx.notify();
                        }
                    });
                }
            });
        });
        div()
            .id("dictation-preview-bar")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(BAR_WIDTH))
            .occlude()
            .child(
                div()
                    .absolute()
                    .top(px(start as f32))
                    .h(px(length as f32))
                    .left(px(1.5))
                    .w(px(BAR_WIDTH - 3.))
                    .rounded(px((BAR_WIDTH - 3.) / 2.))
                    .bg(if dragging { rgba(0xc4c4c4c0) } else { rgba(0x9e9e9e8c) }),
            )
            .when(dragging, |bar| bar.child(capture.absolute().size_0()))
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                ui.dictation.preview.drag.set(Some((f32::from(e.position.y), offset)));
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }

    fn drag_preview(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some((pressed, at)) = self.dictation.preview.drag.get() else { return };
        let handle = self.dictation.preview.list.handle().clone();
        let max = f32::from(handle.max_offset().y);
        let page = f32::from(handle.bounds().size.height);
        let (_, thumb) = scroll_thumb(f64::from(page), f64::from(at), f64::from(max), f64::from(page), 0., MIN_THUMB);
        let to = drag_offset(at, y - pressed, page, thumb as f32, max);
        handle.set_offset(point(px(0.), px(-to)));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Preview, drag_offset};

    #[test]
    fn fast_wrapping_keeps_following_the_previous_bottom() {
        let preview = Preview::default();
        for line in 0..80 {
            let y = line as f32 * 22.;
            assert!(preview.follow_end(y, y + 22., false));
        }
        assert!(!preview.follow_end(800., 1800., true));
        assert!(!preview.follow_end(800., 1822., false));
    }

    #[test]
    fn new_words_follow_the_end_until_the_user_scrolls_away() {
        let preview = Preview::default();
        // Following: every frame pins the end, also as the range grows.
        assert!(preview.follow_end(0., 0., false));
        assert!(preview.follow_end(0., 40., false));
        assert!(preview.follow_end(40., 40., false));
        // A finger or fling never pins, even while following.
        assert!(!preview.follow_end(40., 60., true));
        // Scrolled up: words arriving later keep the reviewed position.
        assert!(!preview.follow_end(10., 60., true));
        assert!(!preview.follow_end(10., 60., false));
        assert!(!preview.follow_end(10., 90., false));
        // Back at the end: following resumes once the gesture lets go.
        assert!(!preview.follow_end(90., 90., true));
        assert!(preview.follow_end(90., 90., false));
        assert!(preview.follow_end(90., 130., false));
    }

    #[test]
    fn a_still_finger_at_the_end_is_not_moved_or_unfollowed() {
        let preview = Preview::default();
        assert!(preview.follow_end(50., 50., false));
        // The transcript grows under a held finger: no pin, no decision change.
        assert!(!preview.follow_end(50., 80., true));
        assert!(preview.follow_end(50., 80., false));
    }

    #[test]
    fn reset_follows_again() {
        let preview = Preview::default();
        preview.follow_end(0., 100., false);
        assert!(!preview.follow_end(20., 100., false));
        preview.reset();
        assert!(preview.follow_end(0., 100., false));
    }

    #[test]
    fn corrections_during_a_scrollbar_drag_preserve_review_until_a_fresh_recording() {
        let preview = Preview::default();
        assert!(preview.follow_end(0., 200., false));
        assert!(preview.follow_end(200., 200., false));
        let review = drag_offset(200., -40., 100., 20., 200.);
        for max in [200., 280., 180., 240.] {
            assert!(!preview.follow_end(review, max, true));
            assert!(!preview.follow.get());
            assert_eq!(preview.pinned.get(), None);
        }
        assert!(!preview.follow_end(review, 240., false));
        assert!(!preview.follow_end(review, 280., false));
        preview.reset();
        assert!(preview.follow_end(0., 280., false));
    }

    #[test]
    fn scrollbar_drag_moves_by_travel_over_the_free_track() {
        // 40 px of travel over 80 px of free track moves half the range.
        assert_eq!(drag_offset(10., 40., 100., 20., 200.), 110.);
        assert_eq!(drag_offset(10., -500., 100., 20., 200.), 0.);
        assert_eq!(drag_offset(10., 500., 100., 20., 200.), 200.);
    }
}
