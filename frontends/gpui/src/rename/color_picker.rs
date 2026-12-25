//! ColorPickerButton for every settings colour: a button filled with
//! the colour opens a picker with the saturation/value square, the hue
//! bar and (unless the field has no alpha) the alpha bar. Picking
//! writes `#rrggbb`, or `#rrggbbaa` when not opaque, into the field.
//! The eyedropper takes a colour from anywhere on the screen.
use super::*;
use std::cell::Cell;

/// The square's side and the bars' thickness.
const SQUARE: f32 = 220.;
const BAR: f32 = 18.;
/// The hue bar's colour stops: red, yellow, green, cyan, blue, magenta, red.
const HUES: [u32; 7] = [0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000];

/// The colour field a picker edits.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Form(usize),
    Effect(EffectField),
    Bell,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Square,
    Hue,
    Alpha,
}

/// An open picker.
pub(super) struct Picker {
    target: Target,
    /// Hue, saturation and value in 0..=1, and alpha.
    hsv: [f32; 3],
    alpha: f32,
    /// ColorPickerButton.edit_alpha.
    edit_alpha: bool,
    at: Point<Pixels>,
    drag: Option<Part>,
    square: Rc<Cell<Bounds<Pixels>>>,
    hue: Rc<Cell<Bounds<Pixels>>>,
    alpha_bar: Rc<Cell<Bounds<Pixels>>>,
    eyedropper: Eyedropper,
    /// The question whether there is an eyedropper, then its open pick.
    /// Closing the picker drops it, and with it a late answer.
    task: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Eyedropper {
    /// This system has none, or has not answered yet.
    Hidden,
    Ready,
    Picking,
    Failed,
}

impl Picker {
    fn text(&self) -> String {
        html(hsv_to_rgb(self.hsv), self.alpha, self.edit_alpha)
    }

    /// Takes a colour from the screen. The alpha stays, unless nothing of the
    /// colour would show.
    fn take(&mut self, color: Rgba) {
        self.hsv = rgb_to_hsv([color.r, color.g, color.b], self.hsv[0]);
        if self.alpha <= 0. {
            self.alpha = 1.;
        }
    }
}

/// HSV (0..=1 each) to RGB (0..=1 each).
fn hsv_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let h = (h.rem_euclid(1.)) * 6.;
    let c = v * s;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// RGB to HSV; a grey keeps `hue`.
fn rgb_to_hsv([r, g, b]: [f32; 3], hue: f32) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= f32::EPSILON {
        hue
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.) / 6.
    } else if max == g {
        ((b - r) / delta + 2.) / 6.
    } else {
        ((r - g) / delta + 4.) / 6.
    };
    let s = if max <= f32::EPSILON { 0. } else { delta / max };
    [h, s, max]
}

/// Color.to_html: `#rrggbb`, with `aa` when not opaque and alpha is edited.
fn html(rgb: [f32; 3], alpha: f32, edit_alpha: bool) -> String {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let [r, g, b] = rgb.map(byte);
    let a = byte(alpha);
    if edit_alpha && a != 255 { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}") }
}

fn fraction(at: Pixels, start: Pixels, length: Pixels) -> f32 {
    (f32::from(at - start) / f32::from(length).max(1.)).clamp(0., 1.)
}

/// The button beside a colour field: the colour over a checkerboard.
pub(super) fn button(id: impl Into<ElementId>, text: &str) -> Stateful<Div> {
    let color = Rgba::try_from(text.trim()).ok();
    div()
        .id(id)
        .flex_none()
        .w(px(44.))
        .h(px(24.))
        .rounded_sm()
        .border_1()
        .border_color(rgb(0x515c6c))
        .overflow_hidden()
        .relative()
        .cursor_pointer()
        .bg(rgb(0xbfbfbf))
        .child(
            div()
                .size_full()
                .flex()
                .flex_wrap()
                .children((0..8).map(|i| div().w(px(11.)).h(px(11.)).when((i + i / 4) % 2 == 0, |d| d.bg(rgb(0xffffff))))),
        )
        .child(div().absolute().inset_0().when_some(color, |d, c| d.bg(c)))
}

impl Desktop {
    /// The text of the colour field `target`: the field being typed in, or
    /// the stored value of another.
    fn color_text(&self, target: Target) -> Option<String> {
        let field = self.editor.as_ref()?;
        Some(match (&field.target, target) {
            (EditTarget::Form(form), Target::Form(index)) if form.active == index => field.text.clone(),
            (EditTarget::Form(form), Target::Form(index)) => form.rows.get(index)?.value.clone(),
            (EditTarget::Effects { active, .. }, Target::Effect(key)) if *active == key => field.text.clone(),
            (EditTarget::Effects { inactive, .. }, Target::Effect(key)) => inactive[key as usize].clone(),
            (EditTarget::Bell { editing_color: true, .. }, Target::Bell) => field.text.clone(),
            (EditTarget::Bell { other, .. }, Target::Bell) => other.clone(),
            _ => return None,
        })
    }

    fn set_color_text(&mut self, target: Target, text: String) {
        let Some(field) = self.editor.as_mut() else { return };
        let slot = match (&mut field.target, target) {
            (EditTarget::Form(form), Target::Form(index)) if form.active == index => &mut field.input.text,
            (EditTarget::Form(form), Target::Form(index)) => match form.rows.get_mut(index) {
                Some(row) => &mut row.value,
                None => return,
            },
            (EditTarget::Effects { active, .. }, Target::Effect(key)) if *active == key => &mut field.input.text,
            (EditTarget::Effects { inactive, .. }, Target::Effect(key)) => &mut inactive[key as usize],
            (EditTarget::Bell { editing_color: true, .. }, Target::Bell) => &mut field.input.text,
            (EditTarget::Bell { other, .. }, Target::Bell) => other,
            _ => return,
        };
        *slot = text;
        field.anchor = field.anchor.min(field.text.len());
        field.caret = field.caret.min(field.text.len());
        while !field.text.is_char_boundary(field.anchor) {
            field.anchor -= 1;
        }
        while !field.text.is_char_boundary(field.caret) {
            field.caret -= 1;
        }
        field.message = None;
    }

    /// ColorPickerButton.pressed: the picker opens on the field's colour.
    pub(super) fn open_color_picker(&mut self, target: Target, edit_alpha: bool, at: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_preedit(win, cx);
        let Some(text) = self.color_text(target) else { return };
        let color = Rgba::try_from(text.trim()).unwrap_or(Rgba { r: 1., g: 1., b: 1., a: 1. });
        let Some(field) = self.editor.as_mut() else { return };
        field.color = Some(Picker {
            target,
            hsv: rgb_to_hsv([color.r, color.g, color.b], 0.),
            alpha: if edit_alpha { color.a } else { 1. },
            edit_alpha,
            at,
            drag: None,
            square: Rc::default(),
            hue: Rc::default(),
            alpha_bar: Rc::default(),
            eyedropper: Eyedropper::Hidden,
            task: None,
        });
        let available = cx.can_pick_screen_color();
        let task = cx.spawn(async move |ui, cx| {
            if available.await {
                let _ = ui.update(cx, |ui, cx| {
                    if let Some(picker) = ui.color_picker() {
                        picker.eyedropper = Eyedropper::Ready;
                    }
                    cx.notify();
                });
            }
        });
        if let Some(picker) = self.color_picker() {
            picker.task = Some(task);
        }
    }

    fn color_picker(&mut self) -> Option<&mut Picker> {
        self.editor.as_mut()?.color.as_mut()
    }

    /// The eyedropper: the system picks from the screen. Cancelling keeps the
    /// colour.
    fn pick_from_screen(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.color_picker().filter(|picker| picker.eyedropper != Eyedropper::Picking) else { return };
        picker.eyedropper = Eyedropper::Picking;
        let answer = cx.pick_screen_color();
        let task = cx.spawn(async move |ui, cx| {
            let answer = answer.await.map_err(anyhow::Error::from).flatten();
            let _ = ui.update(cx, |ui, cx| {
                cx.notify();
                let Some(picker) = ui.color_picker() else { return };
                picker.eyedropper = Eyedropper::Ready;
                match answer {
                    Ok(Some(color)) => {
                        picker.take(color);
                        let (target, text) = (picker.target, picker.text());
                        ui.set_color_text(target, text);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("Eyedropper: {error:#}");
                        picker.eyedropper = Eyedropper::Failed;
                    }
                }
            });
        });
        if let Some(picker) = self.color_picker() {
            picker.task = Some(task);
        }
        cx.notify();
    }

    /// A press or drag at `at` on `part` picks there.
    fn pick(&mut self, part: Part, at: Point<Pixels>) {
        let Some(picker) = self.editor.as_mut().and_then(|f| f.color.as_mut()) else { return };
        picker.drag = Some(part);
        match part {
            Part::Square => {
                let b = picker.square.get();
                picker.hsv[1] = fraction(at.x, b.origin.x, b.size.width);
                picker.hsv[2] = 1. - fraction(at.y, b.origin.y, b.size.height);
            }
            Part::Hue => {
                let b = picker.hue.get();
                picker.hsv[0] = fraction(at.y, b.origin.y, b.size.height).min(0.9999);
            }
            Part::Alpha => {
                let b = picker.alpha_bar.get();
                picker.alpha = fraction(at.x, b.origin.x, b.size.width);
            }
        }
        let (target, text) = (picker.target, picker.text());
        self.set_color_text(target, text);
    }

    /// The open picker, over the dialog.
    pub(super) fn color_picker_popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.editor.as_ref()?.color.as_ref()?;
        let scale = if self.touch.enabled {
            let preferred_h = if picker.edit_alpha { 310. } else { 284. };
            chrome::fit_scale(window.viewport_size(), [SQUARE + BAR + 32., preferred_h])
        } else {
            1.
        };
        let square_side = SQUARE * scale;
        let bar_side = BAR * scale;
        let gap = 8. * scale;
        let [h, s, v] = picker.hsv;
        let pure = rgb_hsv(h);
        let [r, g, b] = hsv_to_rgb(picker.hsv);
        let current = Rgba { r, g, b, a: picker.alpha };
        let track = |cell: &Rc<Cell<Bounds<Pixels>>>| {
            let cell = cell.clone();
            canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().size_full()
        };
        let press = |part: Part| cx.listener(move |ui: &mut Self, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            ui.pick(part, e.position);
            cx.notify();
        });
        let marker = |x: f32, y: f32| {
            let r = 6. * scale;
            div().absolute().left(px(x - r)).top(px(y - r)).size(px(2. * r)).rounded_full().border_2().border_color(gpui::white())
        };
        let square = div()
            .id("color-square")
            .relative()
            .size(px(square_side))
            .bg(pure)
            .child(div().absolute().inset_0().bg(gpui::linear_gradient(90., gpui::linear_color_stop(gpui::white(), 0.), gpui::linear_color_stop(gpui::white().opacity(0.), 1.))))
            .child(div().absolute().inset_0().bg(gpui::linear_gradient(180., gpui::linear_color_stop(gpui::black().opacity(0.), 0.), gpui::linear_color_stop(gpui::black(), 1.))))
            .child(marker(s * square_side, (1. - v) * square_side))
            .child(track(&picker.square))
            .on_mouse_down(MouseButton::Left, press(Part::Square));
        let segment = square_side / 6.;
        let hue = div()
            .id("color-hue")
            .relative()
            .w(px(bar_side))
            .h(px(square_side))
            .flex()
            .flex_col()
            .children(HUES.windows(2).map(|pair| {
                div().w_full().h(px(segment)).bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgb(pair[0]), 0.), gpui::linear_color_stop(rgb(pair[1]), 1.)))
            }))
            .child(div().absolute().left_0().right_0().top(px(h * square_side - 2.)).h(px(4.)).border_1().border_color(gpui::white()))
            .child(track(&picker.hue))
            .on_mouse_down(MouseButton::Left, press(Part::Hue));
        let opaque = Rgba { a: 1., ..current };
        let alpha_w = square_side + bar_side + gap;
        let alpha = picker.edit_alpha.then(|| {
            div()
                .id("color-alpha")
                .relative()
                .w(px(alpha_w))
                .h(px(bar_side))
                .bg(rgb(0xbfbfbf))
                .child(div().absolute().inset_0().bg(gpui::linear_gradient(90., gpui::linear_color_stop(Rgba { a: 0., ..opaque }, 0.), gpui::linear_color_stop(opaque, 1.))))
                .child(div().absolute().top_0().bottom_0().left(px(picker.alpha * alpha_w - 2.)).w(px(4.)).border_1().border_color(gpui::white()))
                .child(track(&picker.alpha_bar))
                .on_mouse_down(MouseButton::Left, press(Part::Alpha))
        });
        let hex = picker.text();
        let eyedropper = (picker.eyedropper != Eyedropper::Hidden).then(|| {
            let label = self.label("Pick a color from the screen");
            let side = if self.touch.enabled { 44. } else { 28. } * scale;
            div()
                .id("color-eyedropper")
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(label.clone()))
                .ml_auto()
                .size(px(side))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x3b4252)))
                .when(picker.eyedropper == Eyedropper::Picking, |d| d.bg(rgb(0x485f84)))
                .child(svg().path("pipette.svg").size(px(16. * scale)).text_color(rgb(0xd8dde6)))
                .tooltip(crate::tab_bar::hint(label))
                .on_click(cx.listener(|ui, _, _, cx| ui.pick_from_screen(cx)))
        });
        let failed = (picker.eyedropper == Eyedropper::Failed).then(|| {
            div().max_w(px(alpha_w)).text_size(px(12. * scale)).text_color(rgb(0xed8796)).child(self.label("Could not pick a color"))
        });
        let ui = cx.entity().downgrade();
        let follow = canvas(|_, _, _| (), move |_, _, window, _| {
            let motion = ui.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = motion.update(cx, |ui, cx| {
                    let Some(part) = ui.editor.as_ref().and_then(|f| f.color.as_ref()).and_then(|p| p.drag) else { return };
                    if e.pressed_button == Some(MouseButton::Left) {
                        ui.pick(part, e.position);
                    } else if let Some(picker) = ui.editor.as_mut().and_then(|f| f.color.as_mut()) {
                        picker.drag = None;
                    }
                    cx.notify();
                });
            });
            let release = ui.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    let _ = release.update(cx, |ui, _| {
                        if let Some(picker) = ui.editor.as_mut().and_then(|f| f.color.as_mut()) {
                            picker.drag = None;
                        }
                    });
                }
            });
        });
        let panel = chrome::panel_scaled(scale)
            .id("color-picker")
            .occlude()
            .flex()
            .flex_col()
            .gap(px(gap))
            .child(div().flex().gap(px(gap)).child(square).child(hue))
            .children(alpha)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(gap))
                    .child(div().size(px(24. * scale)).rounded_sm().border_1().border_color(rgb(0x515c6c)).bg(current))
                    .child(hex)
                    .children(eyedropper),
            )
            .children(failed)
            .child(follow.absolute().size_0());
        let close = cx.listener(|ui: &mut Self, _: &MouseDownEvent, _, cx| {
            if let Some(field) = ui.editor.as_mut() {
                field.color = None;
            }
            cx.stop_propagation();
            cx.notify();
        });
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .child(div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, close))
                    .child(anchored().position(picker.at).snap_to_window_with_margin(px(8.)).child(panel)),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

/// The fully saturated, full-value colour of `hue`.
fn rgb_hsv(hue: f32) -> Rgba {
    let [r, g, b] = hsv_to_rgb([hue, 1., 1.]);
    Rgba { r, g, b, a: 1. }
}

#[cfg(test)]
mod tests {
    use super::{Eyedropper, Picker, Rc, Target, html, hsv_to_rgb, rgb_to_hsv};
    use gpui::rgb;

    #[test]
    fn a_screen_color_keeps_the_alpha_that_shows_it() {
        let picked = |alpha, edit_alpha| {
            let mut picker = Picker {
                target: Target::Bell, hsv: [0.; 3], alpha, edit_alpha, at: Default::default(), drag: None,
                square: Rc::default(), hue: Rc::default(), alpha_bar: Rc::default(), eyedropper: Eyedropper::Ready, task: None,
            };
            picker.take(rgb(0x9db2d6));
            picker.text()
        };
        assert_eq!(picked(1., true), "#9db2d6");
        assert_eq!(picked(128. / 255., true), "#9db2d680");
        assert_eq!(picked(0., true), "#9db2d6", "a transparent color becomes visible");
        assert_eq!(picked(1., false), "#9db2d6");
    }

    #[test]
    fn hsv_round_trips() {
        for rgb in [[1., 0., 0.], [0.2, 0.6, 0.4], [0.5, 0.5, 0.5], [0., 0., 0.], [0.9, 0.1, 0.8]] {
            let back = hsv_to_rgb(rgb_to_hsv(rgb, 0.3));
            for (a, b) in rgb.iter().zip(back) {
                assert!((a - b).abs() < 1e-4, "{rgb:?} -> {back:?}");
            }
        }
        // A grey keeps the hue it had.
        assert_eq!(rgb_to_hsv([0.5, 0.5, 0.5], 0.25)[0], 0.25);
    }

    #[test]
    fn html_writes_alpha_only_when_edited_and_not_opaque() {
        assert_eq!(html([1., 0.5, 0.], 1., true), "#ff8000");
        assert_eq!(html([1., 0.5, 0.], 0.5, true), "#ff800080");
        assert_eq!(html([1., 0.5, 0.], 0.5, false), "#ff8000");
    }
}
