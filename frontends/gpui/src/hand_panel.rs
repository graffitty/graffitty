//! Live camera preview and controls inside the shared dock panel.
use super::*;
use graffitty_hand_tracking::{Bend, Gestures, Hand, Pose, Side, fingertips, model};

/// Default bottom dock height, including its title.
pub(crate) const HEIGHT: f32 = 300.;
const CONTROLS: f32 = 292.;

fn side_by_side(width: f32, height: f32) -> bool {
    width >= CONTROLS + 248. && width >= height * 1.25
}

/// Fingertips arrive thumb to pinky. Each has its own colour and name, so a
/// swapped or misplaced finger shows at once.
// The marks drawn over the hand (finger, side, pose and gesture names, fps) are intentionally not localized: English only.
const FINGER_NAMES: [&str; 5] = ["Thumb", "Index", "Middle", "Ring", "Pinky"];
const FINGER_COLORS: [u32; 5] = [0xff4040, 0xff991a, 0xffe633, 0x4de659, 0xe659ff];
/// Tips that touch are joined in their group's colour (a pinch, a fist).
const GROUP_COLORS: [u32; 3] = [0x33f2ff, 0xffffff, 0x99ff66];
const LEFT_COLOR: u32 = 0x4099ff;
const RIGHT_COLOR: u32 = 0xff4d4d;
/// Shown on the save button, not in the status line, for this long.
const SAVED_NOTICE: std::time::Duration = std::time::Duration::from_secs(3);
const SAVED: &str = "Recording saved";
const NOT_SAVED: &str = "Could not save the recording";

/// One tracked hand as the preview draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HandView {
    pub side: Side,
    /// Thumb … pinky tips, 0..1 over the frame.
    pub tips: [[f32; 2]; 5],
    /// Touch groups: tips that share a non-zero number touch.
    pub groups: [u8; 5],
    pub bends: [Bend; 5],
    pub pose: Option<Pose>,
}

/// A usable frame aspect (width / height); the camera's default otherwise.
fn usable_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0. { aspect } else { 4. / 3. }
}

/// What the preview draws of each hand: fingertips only, as the gestures read them.
pub(crate) fn hand_views(hands: &[Hand], gestures: &Gestures, aspect: f32) -> Vec<HandView> {
    let aspect = usable_aspect(aspect);
    hands
        .iter()
        .map(|hand| {
            let tips = fingertips(hand, aspect);
            HandView {
                side: hand.side,
                tips: tips.points.map(|p| [p[0] / aspect, p[1]]),
                groups: tips.groups,
                bends: std::array::from_fn(|f| tips.bend(f)),
                pose: gestures.pose(hand.side),
            }
        })
        .collect()
}

/// The frame keeps its aspect ratio, centred in `size`: `[x, y, w, h]`.
pub(crate) fn frame_rect(size: [f32; 2], aspect: f32) -> [f32; 4] {
    let aspect = usable_aspect(aspect);
    let [w, h] = size.map(|v| v.max(0.));
    let (mut ew, mut eh) = (h * aspect, h);
    if ew > w {
        (ew, eh) = (w, w / aspect);
    }
    [(w - ew) / 2., (h - eh) / 2., ew, eh]
}

/// A settled pose's overlay mark (English only, see [`FINGER_NAMES`]).
pub(crate) fn pose_text(pose: Pose) -> Option<&'static str> {
    Some(match pose {
        Pose::Open => "Open hand",
        Pose::Fist => "Fist",
        Pose::Point => "Pointing",
        Pose::Two => "Two fingers",
        Pose::ThumbIndex => "Thumb and index extended",
        // The hand model mixes up the index and middle fingers: either one pinches.
        Pose::Pinch => "Pinch (index/middle)",
        Pose::Three => "Three fingers (thumb on pinky)",
        Pose::Other => return None,
    })
}

/// The gesture in progress ([`Gestures::mode`]), as an overlay mark
/// (English only, see [`FINGER_NAMES`]).
pub(crate) fn mode_text(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "pan" => "Panning",
        "move" => "Moving pane",
        "zoom" => "Zooming",
        "resize" => "Resizing pane",
        "scroll" => "Scrolling",
        "font" => "Text size",
        "monitor" => "Multi-Monitor",
        "session" => "Switching session",
        _ => return None,
    })
}

/// What the preview's top line reports, before translation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Line<'a> {
    /// The panel's own message, already translated (an error).
    pub status: &'a str,
    pub camera: bool,
    /// The camera's state while it is not tracking yet ([`camera_text`]).
    pub waiting: Option<&'static str>,
    /// Frames per second while tracking.
    pub fps: Option<f32>,
    pub mode: &'a str,
    pub acting: bool,
}

/// One piece of the top line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Part {
    /// Shown as is.
    Verbatim(String),
    /// A source string to translate.
    Text(&'static str),
    /// An overlay mark, shown in English (see [`FINGER_NAMES`]).
    Mark(&'static str),
    /// Frames per second, an overlay mark.
    Fps(i32),
}

/// The preview's top line: an error, the camera's state until it
/// tracks, then acting · gesture · fps.
pub(crate) fn status_line(line: Line) -> Vec<Part> {
    if !line.status.is_empty() && !is_save_notice(line.status) {
        return vec![Part::Verbatim(line.status.to_owned())];
    }
    if !line.camera {
        return vec![Part::Text("The camera is off.")];
    }
    if let Some(waiting) = line.waiting {
        return vec![Part::Text(waiting)];
    }
    let mut parts = Vec::new();
    if !line.acting {
        parts.push(Part::Text("Not acting on gestures"));
    }
    parts.extend(mode_text(line.mode).map(Part::Mark));
    parts.extend(line.fps.filter(|fps| fps.is_finite()).map(|fps| Part::Fps(fps.max(0.).round() as i32)));
    parts
}

/// How to allow the camera, in each system's own words.
#[cfg(hand_camera)]
const DENIED: &str = if cfg!(target_os = "macos") {
    "Allow camera access in System Settings › Privacy & Security › Camera."
} else if cfg!(target_os = "windows") {
    "Allow camera access in Settings › Privacy & security › Camera."
} else {
    "Camera access is off. Add your user to the video group, then sign in again."
};

/// Why the camera ended, for the status line: an unplugged or busy camera
/// says so, anything else shows its final state.
#[cfg(hand_camera)]
pub(crate) fn failure_text(state: crate::hand_camera::State, error: &str) -> &'static str {
    use crate::hand_camera::{BUSY, DISCONNECTED};
    match error {
        DISCONNECTED => DISCONNECTED,
        BUSY => BUSY,
        _ => camera_text(Some(state), false).unwrap_or("Hand gestures could not start."),
    }
}

/// The camera's state while it is not tracking; `None` once it runs.
/// No camera yet means it is paused in the background or about to start.
#[cfg(hand_camera)]
pub(crate) fn camera_text(state: Option<crate::hand_camera::State>, paused: bool) -> Option<&'static str> {
    use crate::hand_camera::State;
    Some(match state {
        None if paused => "Paused while Graffitty is in the background.",
        None | Some(State::Loading) => "Loading the hand model…",
        Some(State::WaitingPermission) => "Waiting for camera access…",
        Some(State::Running) => return None,
        Some(State::Denied) => DENIED,
        Some(State::NoCamera) => "No camera found.",
        Some(State::Failed) => "Hand gestures could not start.",
    })
}

/// What a download or removal is doing, shown in place of the camera until
/// a checked model is ready.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelCard {
    /// A source string to translate; `%s` takes `value`.
    pub text: &'static str,
    pub value: Option<String>,
    /// Download progress, 0..1.
    pub fraction: Option<f32>,
    /// Why the last attempt failed, as the store reported it.
    pub error: Option<String>,
    pub action: Option<ModelAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelAction {
    Download,
    Retry,
    Cancel,
}

/// The card for `status`; `None` once the model is installed and idle.
pub(crate) fn model_card(status: &model::Status) -> Option<ModelCard> {
    use model::Stage;
    let size = crate::world_downloads::size;
    let card = |text, value, fraction, action| ModelCard { text, value, fraction, error: None, action };
    Some(match status.stage {
        Stage::Idle if status.installed => return None,
        Stage::Idle => ModelCard {
            error: status.error.clone(),
            ..card(
                "Download size: %s",
                status.download_size.map(size),
                None,
                Some(if status.error.is_some() { ModelAction::Retry } else { ModelAction::Download }),
            )
        },
        Stage::Checking => card("Checking the download…", None, None, Some(ModelAction::Cancel)),
        Stage::Downloading => {
            let total = status.total_bytes;
            let (value, fraction) = if total == 0 {
                (size(status.bytes), None)
            } else {
                (format!("{} / {}", size(status.bytes), size(total)), Some((status.bytes as f32 / total as f32).clamp(0., 1.)))
            };
            card("Downloading %s", Some(value), fraction, Some(ModelAction::Cancel))
        }
        Stage::Installing => card("Verifying download…", None, None, None),
        Stage::Removing => card("Removing the hand model…", None, None, None),
    })
}

/// A save result `save_hands` put in `status`, in any language.
fn is_save_notice(status: &str) -> bool {
    let catalog = graffitty_client_core::localization::catalog();
    [SAVED, NOT_SAVED].into_iter().any(|source| {
        status == source
            || catalog.locales.keys().any(|locale| graffitty_client_core::localization::text(locale, source) == status)
    })
}

/// Records that `window` now shows `image` (or none) and returns the
/// images no window shows any more, for the caller to drop from the atlas.
/// Every camera frame is a new image, so each replaced one must go.
fn show_preview<W: PartialEq + Copy, I>(shown: &mut Vec<(W, Arc<I>)>, window: W, image: Option<&Arc<I>>) -> Vec<Arc<I>> {
    if shown.iter().any(|(w, i)| *w == window && image.is_some_and(|image| Arc::ptr_eq(i, image))) {
        return Vec::new();
    }
    let at = shown.iter().position(|(w, _)| *w == window);
    let old = match (at, image) {
        (Some(at), Some(image)) => Some(std::mem::replace(&mut shown[at].1, image.clone())),
        (Some(at), None) => Some(shown.remove(at).1),
        (None, Some(image)) => {
            shown.push((window, image.clone()));
            None
        }
        (None, None) => None,
    };
    old.filter(|old| !shown.iter().any(|(_, i)| Arc::ptr_eq(i, old))).into_iter().collect()
}

thread_local! {
    /// The camera image each window's panel painted last.
    static SHOWN: std::cell::RefCell<Vec<(WindowId, Arc<RenderImage>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Everything the preview paints, translated and resolved before painting.
struct Preview {
    /// The newest camera frame, drawn under the tips while the camera runs.
    image: Option<Arc<RenderImage>>,
    aspect: f32,
    hands: Vec<HandView>,
    fingers: [String; 5],
    /// Each hand's label: side, and its settled pose.
    titles: Vec<String>,
    line: String,
}

fn color(hex: u32, alpha: f32) -> Hsla {
    let [_, r, g, b] = hex.to_be_bytes();
    Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a: alpha }.into()
}

fn disc(center: Point<Pixels>, radius: f32, fill_color: Hsla, window: &mut Window) {
    let r = px(radius);
    let bounds = Bounds::new(center - point(r, r), size(r * 2., r * 2.));
    window.paint_quad(fill(bounds, fill_color).corner_radii(r));
}

fn ring(center: Point<Pixels>, radius: f32, stroke: Hsla, window: &mut Window) {
    let r = px(radius);
    let bounds = Bounds::new(center - point(r, r), size(r * 2., r * 2.));
    window.paint_quad(fill(bounds, transparent_black()).corner_radii(r).border_widths(px(2.)).border_color(stroke));
}

/// Text with a dark outline, its top-left at `origin`.
fn outlined(text: &str, origin: Point<Pixels>, font_size: f32, ink: Hsla, window: &mut Window, cx: &mut App) {
    if text.is_empty() {
        return;
    }
    let font = window.text_style().font();
    let run = |color: Hsla| TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = px(font_size);
    let height = px(font_size * 1.3);
    let shadow = window.text_system().shape_line(text.to_owned().into(), size, &[run(color(0, 0.8))], None);
    for (dx, dy) in [(-1.5, 0.), (1.5, 0.), (0., -1.5), (0., 1.5)] {
        let _ = shadow.paint(origin + point(px(dx), px(dy)), height, gpui::TextAlign::Left, None, window, cx);
    }
    let line = window.text_system().shape_line(text.to_owned().into(), size, &[run(ink)], None);
    let _ = line.paint(origin, height, gpui::TextAlign::Left, None, window, cx);
}

impl Preview {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let [x, y, w, h] = frame_rect([f32::from(bounds.size.width), f32::from(bounds.size.height)], self.aspect);
        let area = Bounds::new(bounds.origin + point(px(x), px(y)), size(px(w), px(h)));
        window.paint_quad(fill(area, color(0, 0.35)));
        let here = window.window_handle().window_id();
        for old in SHOWN.with_borrow_mut(|shown| show_preview(shown, here, self.image.as_ref())) {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
        if let Some(image) = &self.image {
            // HandCameraWindow: the frame keeps its aspect, as the tips do.
            let _ = window.paint_image(area, area, Corners::default(), image.clone(), 0, false);
        }
        let at = |tip: [f32; 2]| area.origin + point(area.size.width * tip[0], area.size.height * tip[1]);
        for (hand, title) in self.hands.iter().zip(&self.titles) {
            let hand_color = color(if hand.side == Side::Left { LEFT_COLOR } else { RIGHT_COLOR }, 1.);
            let group = |g: u8| color(GROUP_COLORS[(g as usize - 1) % GROUP_COLORS.len()], 1.);
            // Touching tips: a thick line between every pair in the same group.
            for a in 0..5 {
                for b in a + 1..5 {
                    if hand.groups[a] != 0 && hand.groups[a] == hand.groups[b] {
                        let mut stroke = PathBuilder::stroke(px(6.));
                        stroke.move_to(at(hand.tips[a]));
                        stroke.line_to(at(hand.tips[b]));
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, Hsla { a: 0.85, ..group(hand.groups[a]) });
                        }
                    }
                }
            }
            let mut middle = point(px(0.), px(0.));
            for f in 0..5 {
                let tip = at(hand.tips[f]);
                middle = middle + point(tip.x / 5., tip.y / 5.);
                if hand.groups[f] != 0 {
                    disc(tip, 9., group(hand.groups[f]), window);
                }
                // Straight: filled; bent: a small dot in a ring; folded: an empty ring.
                disc(tip, 6., color(0, 0.6), window);
                let finger = color(FINGER_COLORS[f], 1.);
                match hand.bends[f] {
                    Bend::Straight => disc(tip, 6., finger, window),
                    Bend::Bent => disc(tip, 3., finger, window),
                    Bend::Folded => {}
                }
                ring(tip, 6., if hand.bends[f] == Bend::Straight { hand_color } else { finger }, window);
                outlined(&self.fingers[f], tip + point(px(8.), px(-18.)), 10., color(0xffffff, 1.), window, cx);
            }
            outlined(title, middle + point(px(-24.), px(20.)), 13., hand_color, window, cx);
        }
        outlined(&self.line, bounds.origin + point(px(8.), px(6.)), 13., color(0xffffff, 1.), window, cx);
    }
}

/// A small text button in the panel's chrome.
fn chrome_button(id: impl Into<ElementId>, text: impl Into<SharedString>, label: String) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(crate::browser::hint(label))
        .cursor_pointer()
        .px(px(6.))
        .h(px(20.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .hover(|s| s.bg(rgba(0xffffff1f)))
        .child(text.into())
}

impl Desktop {
    pub(crate) fn hand_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let h = &self.hands;
        if !h.open {
            return None;
        }
        #[cfg_attr(not(hand_camera), allow(unused_mut))]
        let mut image = None;
        #[cfg_attr(not(hand_camera), allow(unused_mut))]
        let mut line = Line { status: &h.status, camera: h.camera, mode: h.gestures.mode(), acting: h.actions, ..Line::default() };
        #[cfg(hand_camera)]
        {
            let state = h.capture.as_ref().map(|c| c.state());
            let paused = h.background_pause && cx.active_window().is_none();
            line.waiting = camera_text(state, paused);
            line.fps = (state == Some(crate::hand_camera::State::Running)).then_some(h.fps);
            // Only a running camera shows its frame.
            if state == Some(crate::hand_camera::State::Running) {
                image = h.capture.as_ref().and_then(|c| c.preview());
            }
        }
        let label = |source: &str| self.label(source);
        let hands = hand_views(&h.hands, &h.gestures, h.aspect);
        let titles = hands
            .iter()
            .map(|hand| {
                let side = if hand.side == Side::Left { "Left" } else { "Right" };
                match hand.pose.and_then(pose_text) {
                    Some(pose) => format!("{side} · {pose}"),
                    None => side.to_owned(),
                }
            })
            .collect();
        let line = status_line(line)
            .into_iter()
            .map(|part| match part {
                Part::Verbatim(text) => text,
                Part::Text(source) => label(source),
                Part::Mark(mark) => mark.to_owned(),
                Part::Fps(fps) => format!("{fps} fps"),
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let preview = Preview {
            image,
            aspect: h.aspect,
            hands,
            fingers: FINGER_NAMES.map(str::to_owned),
            titles,
            line,
        };
        // No default key: a key appears here only once the user binds one.
        let shortcut = commands::shortcut_text(&self.settings.bindings, graffitty_client_config::bindings::Action::ToggleGestureActions);
        let mut actions_text = label("Act on gestures");
        if !shortcut.is_empty() {
            actions_text = format!("{actions_text} ({shortcut})");
        }
        let switch = |id: &'static str, on: bool, text: String, tip: Option<&str>, toggle: fn(&mut hands::Panel)| {
            let row = rename::chrome::check_row(id, on, text);
            let row = match tip {
                Some(tip) => row.tooltip(crate::browser::hint(label(tip))),
                None => row,
            };
            row.on_click(cx.listener(move |ui: &mut Desktop, _: &ClickEvent, _, cx| {
                toggle(&mut ui.hands);
                ui.hand_changed(cx);
            }))
        };
        let saved = is_save_notice(&h.status).then(|| h.status.clone());
        let save = chrome_button("hand-save-recording", saved.clone().unwrap_or_else(|| label("Save recording")),
            label("Saves the last 30 seconds of hand tracking to help fix a gesture that did not work. Only hand positions, no camera images."))
            .bg(rgba(0xffffff14))
            .on_click(cx.listener(|ui: &mut Desktop, _: &ClickEvent, _, cx| {
                ui.save_hands(cx);
                // The button shows the result for three seconds.
                let shown = ui.hands.status.clone();
                cx.spawn(async move |ui, cx| {
                    cx.background_executor().timer(SAVED_NOTICE).await;
                    let _ = ui.update(cx, |ui, cx| {
                        if ui.hands.status == shown {
                            ui.hands.status.clear();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }));
        let options = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(switch("hand-background-pause", h.background_pause, label("Pause in background"), None, |p| {
                p.background_pause = !p.background_pause
            }));
        let options = options.child(
            div()
                .flex()
                .flex_wrap().gap(px(6.))
                .child(switch("hand-camera", h.camera, label("Camera"),
                    Some("Turns the camera off or on. Tracking and gestures stop with it."), |p| p.camera = !p.camera))
                .child(switch("hand-actions", h.actions, actions_text,
                    Some("When off, gestures are still recognised and shown here but do nothing. Useful to check what the camera sees."),
                    |p| p.actions = !p.actions)),
        );
        // Use the panel's own bounds, including in split docks and detached windows.
        let wide = h.wide_preview;
        let owner = cx.weak_entity();
        let measure = canvas(move |bounds, _, cx| {
            let next = side_by_side(bounds.size.width.into(), bounds.size.height.into());
            if next != wide && bounds.size.width > px(0.) && bounds.size.height > px(0.) {
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |ui, cx| {
                        ui.hands.wide_preview = next;
                        cx.notify();
                    });
                });
            }
        }, |_, _, _, _| {}).absolute().inset_0();
        let model = hands::model_store().map(|store| store.status());
        let card = model.as_ref().and_then(model_card);
        let experimental = div().id("hand-experimental")
            .px(px(6.)).h(px(18.)).flex().flex_none().items_center().rounded(px(9.))
            .bg(rgba(0xe0af6833)).text_color(rgb(0xe0af68))
            .tooltip(crate::browser::hint(label("Experimental: the gestures, the F4 key and the hand model can change.")))
            .child(label("Experimental"));
        let remove = model.as_ref().filter(|m| m.installed && !m.busy()).map(|_| {
            chrome_button("hand-model-remove", label("Remove hand model"), label("Remove hand model"))
                .bg(rgba(0xffffff14)).flex_none()
                .on_click(cx.listener(|ui: &mut Desktop, _: &ClickEvent, _, cx| {
                    // The camera stops first: it reads the model it loaded.
                    ui.hands.camera = false;
                    ui.hand_changed(cx);
                    if let Some(store) = hands::model_store() {
                        store.remove();
                    }
                }))
        });
        let controls = div().id("hand-controls").flex().flex_col().items_start()
            .gap(px(6.)).p(px(6.)).overflow_y_scroll().min_h_0()
            .when_else(wide, |d| d.w(px(CONTROLS)).flex_none(), |d| d.w_full().max_h(gpui::relative(0.5)))
            .child(experimental)
            .children(self.hand_monitor_picker(window, cx)).child(options.flex_none())
.child(save.flex_none()).children(remove);
        #[cfg(hand_camera)]
        let controls = controls.children(self.hand_camera_picker(cx));
        let view = match card {
            Some(card) => self.hand_model_card(card, cx).into_any_element(),
            None => canvas(|_, _, _| (), move |bounds, _, window, cx| preview.paint(bounds, window, cx)).absolute().inset_0().into_any_element(),
        };
        let body = div().id("hand-gestures-content")
            .relative().flex().when(!wide, |d| d.flex_col()).flex_1().min_h_0().min_w_0().overflow_hidden()
            .text_color(rgb(0xe1e7f2)).text_size(px(12.))
            .child(measure)
            .child(div().relative().flex_1().min_h_0().min_w_0().overflow_hidden().child(view))
            .child(controls);
        Some(body.into_any_element())
    }

    /// The model is not ready: what it is, its size, and Download with
    /// progress, Cancel and Retry. Nothing downloads until the user asks.
    fn hand_model_card(&self, card: ModelCard, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = |source: &str| self.label(source);
        let idle = matches!(card.action, Some(ModelAction::Download | ModelAction::Retry));
        let mut column = div().id("hand-model").absolute().inset_0().p(px(10.))
            .flex().flex_col().items_start().gap(px(6.)).overflow_y_scroll();
        if idle {
            column = column
                .child(div().child(label("The hand model is not installed.")))
                // The model's own name and licence, as published.
                .child(div().text_color(rgb(0x9aa5ce)).child("MediaPipe Hand Landmarker · Apache-2.0"));
        }
        if let Some(error) = card.error {
            column = column
                .child(div().text_color(rgb(0xf7768e)).child(label("The hand model could not be downloaded.")))
                .child(div().text_color(rgb(0x9aa5ce)).child(error));
        }
        let text = label(card.text);
        if !text.contains("%s") {
            column = column.child(div().child(text));
        } else if let Some(value) = &card.value {
            column = column.child(div().child(text.replacen("%s", value, 1)));
        }
        if let Some(fraction) = card.fraction {
            column = column.child(
                div().id("hand-model-progress").w_full().max_w(px(240.)).h(px(4.)).rounded(px(2.)).bg(rgba(0xffffff1f))
                    .child(div().h_full().rounded(px(2.)).bg(rgb(0x7aa2f7)).w(gpui::relative(fraction))),
            );
        }
        let Some(action) = card.action else { return column };
        let name = label(match action {
            ModelAction::Download => "Download hand model",
            ModelAction::Retry => "Retry",
            ModelAction::Cancel => "Cancel",
        });
        column.child(
            chrome_button("hand-model-action", name.clone(), name).bg(rgba(0xffffff14)).flex_none()
                .on_click(cx.listener(move |_: &mut Desktop, _: &ClickEvent, _, cx| {
                    if let Some(store) = hands::model_store() {
                        match action {
                            ModelAction::Download | ModelAction::Retry => store.install(),
                            ModelAction::Cancel => store.cancel(),
                        }
                    }
                    cx.notify();
                })),
        )
    }

    /// Automatic and each connected camera, while there are two or more.
    /// The remembered camera is selected while it is connected, else
    /// Automatic. Names are the system's own.
    #[cfg(hand_camera)]
    fn hand_camera_picker(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let h = &self.hands;
        if h.cameras.len() < 2 {
            return None;
        }
        let chosen = hands::camera_choice(&h.cameras, h.camera_id.as_deref());
        let mut column = div().id("hand-camera-picker").flex().flex_col().flex_none().max_w_full().gap(px(2.))
            .role(Role::RadioGroup).aria_label(self.label("Camera"));
        let automatic = (None, self.label("Automatic"), self.label("Uses the built-in camera first, then an external one."));
        let cameras = h.cameras.iter().map(|camera| (Some(camera.id.clone()), camera.name.clone(), camera.name.clone()));
        for (i, (id, name, hint)) in std::iter::once(automatic).chain(cameras).enumerate() {
            let on = chosen == id;
            let button = chrome_button(("hand-camera-choice", i), name, hint)
                .role(Role::RadioButton)
                .aria_toggled(if on { gpui::accesskit::Toggled::True } else { gpui::accesskit::Toggled::False })
                .max_w_full().overflow_hidden().whitespace_nowrap().text_ellipsis()
                .when(on, |b| b.bg(rgba(0x7aa2f759)))
                .on_click(cx.listener(move |ui: &mut Desktop, _: &ClickEvent, _, cx| {
                    ui.hands.choose_camera(id.clone());
                    ui.hand_changed(cx);
                }));
            column = column.child(button);
        }
        Some(column)
    }

    /// Monitor 1, 2, … while windows form a monitor group: the focused
    /// one is selected; choosing one focuses it, and gestures follow the
    /// focused window.
    fn hand_monitor_picker(&self, window: &Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let handles = self.monitor.as_ref().map(|m| m.handles()).unwrap_or_default();
        if handles.len() < 2 {
            return None;
        }
        let focused = cx.active_window().unwrap_or_else(|| window.window_handle()).window_id();
        let selected = monitor_choice(&handles.iter().map(|h| h.window_id()).collect::<Vec<_>>(), focused);
        let template = self.label("Monitor %d");
        let mut row = div().id("hand-monitor-picker").flex().gap(px(2.)).mr(px(8.)).role(Role::RadioGroup).aria_label(self.label("Multi-Monitor"));
        for (i, target) in handles.into_iter().enumerate() {
            let name = template.replace("%d", &(i + 1).to_string());
            let on = selected == Some(i);
            let button = chrome_button(("hand-monitor", i), (i + 1).to_string(), name)
                .role(Role::RadioButton)
                .aria_toggled(if on { gpui::accesskit::Toggled::True } else { gpui::accesskit::Toggled::False })
                .when(on, |b| b.bg(rgba(0x7aa2f759)))
                .on_click(cx.listener(move |_: &mut Desktop, _: &ClickEvent, _, cx| {
                    cx.defer(move |cx| {
                        let _ = target.update(cx, |_, window, _| window.activate_window());
                    });
                }));
            row = row.child(button);
        }
        Some(row)
    }
}

/// The picker's selection: the focused window's place in the group.
fn monitor_choice<T: PartialEq>(windows: &[T], focused: T) -> Option<usize> {
    windows.iter().position(|id| *id == focused)
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;
    use super::*;

    fn hand(side: Side, offset: f32) -> Hand {
        let points = std::array::from_fn(|i| {
            let i = i as f32;
            [0.3 + offset + 0.01 * i, 0.4 + 0.015 * i, 0.]
        });
        Hand { side, points, world: [[0.; 3]; 21], score: 1. }
    }

    #[test]
    fn fingertips_land_on_the_frame_in_its_own_units() {
        let hands = [hand(Side::Left, 0.), hand(Side::Right, 0.2)];
        for aspect in [16. / 9., 4. / 3.] {
            let views = hand_views(&hands, &Gestures::default(), aspect);
            assert_eq!(views.len(), 2);
            for (view, hand) in views.iter().zip(&hands) {
                let tips = fingertips(hand, aspect);
                assert_eq!(view.side, hand.side);
                assert_eq!(view.groups, tips.groups);
                for f in 0..5 {
                    assert!((view.tips[f][0] - tips.points[f][0] / aspect).abs() < 1e-6);
                    assert_eq!(view.tips[f][1], tips.points[f][1]);
                    assert_eq!(view.bends[f], tips.bend(f));
                }
                assert_eq!(view.pose, None, "no settled pose before any update");
            }
        }
        // An unusable aspect falls back instead of dividing by zero.
        for aspect in [0., f32::NAN, -1.] {
            assert!(hand_views(&hands, &Gestures::default(), aspect).iter().all(|v| v.tips.iter().flatten().all(|c| c.is_finite())));
        }
    }

    #[test]
    fn the_frame_keeps_its_aspect_centred_in_the_preview() {
        assert_eq!(frame_rect([400., 150.], 4. / 3.), [100., 0., 200., 150.]);
        assert_eq!(frame_rect([200., 300.], 2.), [0., 100., 200., 100.]);
        assert_eq!(frame_rect([0., 0.], 4. / 3.), [0., 0., 0., 0.]);
        assert_eq!(frame_rect([300., 100.], f32::NAN), frame_rect([300., 100.], 4. / 3.));
    }

    /// Each camera frame is a new image. One a window replaced, or stopped
    /// showing, leaves the atlas, unless another window still shows it.
    #[test]
    fn a_replaced_camera_image_is_dropped_once_no_window_shows_it() {
        let (a, b, c) = (Arc::new(1), Arc::new(2), Arc::new(3));
        let mut shown = Vec::new();
        assert!(show_preview(&mut shown, 1, Some(&a)).is_empty(), "the first frame replaces nothing");
        assert!(show_preview(&mut shown, 1, Some(&a)).is_empty(), "painting it again keeps it");
        let dropped = show_preview(&mut shown, 1, Some(&b));
        assert!(dropped.len() == 1 && Arc::ptr_eq(&dropped[0], &a), "the next frame drops the last");
        // A second window shows the same frame: it stays until neither does.
        assert!(show_preview(&mut shown, 2, Some(&b)).is_empty());
        assert!(show_preview(&mut shown, 1, Some(&c)).is_empty(), "window 2 still shows b");
        let dropped = show_preview(&mut shown, 2, None);
        assert!(dropped.len() == 1 && Arc::ptr_eq(&dropped[0], &b), "the camera stopped: b goes");
        assert!(show_preview(&mut shown, 2, None).is_empty());
        assert_eq!(shown.len(), 1);
        assert!(Arc::ptr_eq(&shown[0].1, &c));
    }

    #[test]
    fn the_status_line_names_the_gesture_and_whether_it_acts() {
        let text = |s: &'static str| Part::Text(s);
        let running = Line { camera: true, acting: true, fps: Some(29.6), ..Line::default() };
        assert_eq!(status_line(Line { status: "No camera found.", mode: "pan", ..running }), [Part::Verbatim("No camera found.".into())]);
        assert_eq!(status_line(Line { camera: false, mode: "pan", ..running }), [text("The camera is off.")]);
        // Until the camera tracks, its state replaces the gesture and fps.
        let waiting = Line { waiting: Some("Waiting for camera access…"), fps: None, mode: "pan", ..running };
        assert_eq!(status_line(waiting), [text("Waiting for camera access…")]);
        assert_eq!(status_line(running), [Part::Fps(30)]);
        assert_eq!(status_line(Line { mode: "zoom", ..running }), [Part::Mark("Zooming"), Part::Fps(30)]);
        // Order: acting · gesture · fps.
        assert_eq!(
            status_line(Line { mode: "move", acting: false, ..running }),
            [text("Not acting on gestures"), Part::Mark("Moving pane"), Part::Fps(30)]
        );
        assert_eq!(status_line(Line { fps: None, ..running }), Vec::<Part>::new());
        assert_eq!(status_line(Line { fps: Some(f32::NAN), ..running }), Vec::<Part>::new());
        // A save result belongs to the save button, in any language.
        let saved = graffitty_client_core::localization::text("ko", SAVED).into_owned();
        assert_eq!(status_line(Line { status: &saved, ..running }), [Part::Fps(30)]);
        assert!(is_save_notice(SAVED) && is_save_notice(NOT_SAVED) && !is_save_notice("No camera found."));
    }

    #[cfg(hand_camera)]
    #[test]
    fn the_camera_state_is_shown_until_it_tracks() {
        use crate::hand_camera::State;
        assert_eq!(camera_text(Some(State::Running), false), None);
        assert_eq!(camera_text(Some(State::Running), true), None);
        assert_eq!(camera_text(None, true), Some("Paused while Graffitty is in the background."));
        assert_eq!(camera_text(None, false), Some("Loading the hand model…"));
        assert_eq!(camera_text(Some(State::Loading), true), Some("Loading the hand model…"));
        assert_eq!(camera_text(Some(State::WaitingPermission), false), Some("Waiting for camera access…"));
        for state in [State::Loading, State::WaitingPermission, State::Denied, State::NoCamera, State::Failed] {
            let source = camera_text(Some(state), false).unwrap();
            assert_ne!(graffitty_client_core::localization::text("ko", source), source, "{state:?}");
        }
    }

    #[cfg(hand_camera)]
    #[test]
    fn an_unplugged_or_busy_camera_says_so() {
        use crate::hand_camera::{BUSY, DISCONNECTED, State};
        assert_eq!(failure_text(State::Failed, DISCONNECTED), DISCONNECTED);
        assert_eq!(failure_text(State::Failed, BUSY), BUSY);
        assert_eq!(failure_text(State::Failed, "driver error 7"), "Hand gestures could not start.");
        assert_eq!(failure_text(State::NoCamera, "No camera found."), "No camera found.");
        assert_eq!(failure_text(State::Denied, "off"), DENIED);
    }

    #[test]
    fn the_monitor_picker_selects_the_focused_window() {
        assert_eq!(monitor_choice(&[3, 7, 9], 7), Some(1));
        assert_eq!(monitor_choice(&[3, 7, 9], 3), Some(0));
        // Focus outside the group: nothing is selected.
        assert_eq!(monitor_choice(&[3, 7, 9], 4), None);
    }

    #[test]
    fn every_pose_and_gesture_has_a_label() {
        for pose in [Pose::Open, Pose::Fist, Pose::Point, Pose::ThumbIndex, Pose::Two, Pose::Pinch, Pose::Three] {
            assert!(pose_text(pose).is_some(), "{pose:?}");
        }
        assert_eq!(pose_text(Pose::Other), None);
        for mode in ["pan", "move", "zoom", "resize", "scroll", "font", "monitor", "session"] {
            assert!(mode_text(mode).is_some(), "{mode}");
        }
        assert_eq!(mode_text(""), None);
    }

    #[test]
    fn camera_uses_the_dock_height_and_stacks_above_narrow_controls() {
        assert!(side_by_side(900., 190.));
        assert!(side_by_side(600., 270.));
        assert!(!side_by_side(320., 640.));
        assert!(!side_by_side(600., 800.));
        let [_, _, _, height] = frame_rect([900. - CONTROLS, 190.], 16. / 9.);
        assert_eq!(height, 190.);
    }

    #[test]
    fn the_model_card_follows_the_download_until_the_model_is_ready() {
        use model::{Stage, Status};
        let mib = 1024 * 1024;
        assert_eq!(model_card(&Status { installed: true, ..Default::default() }), None);
        let fresh = model_card(&Status { download_size: Some(5 * mib), ..Default::default() }).unwrap();
        assert_eq!((fresh.text, fresh.value.as_deref(), fresh.action), ("Download size: %s", Some("5.0 MiB"), Some(ModelAction::Download)));
        // The size is unknown until model.json was read: Download still shows.
        let unknown = model_card(&Status::default()).unwrap();
        assert_eq!((unknown.value, unknown.action), (None, Some(ModelAction::Download)));
        let failed = model_card(&Status { error: Some("timed out".into()), ..Default::default() }).unwrap();
        assert_eq!((failed.error.as_deref(), failed.action), (Some("timed out"), Some(ModelAction::Retry)));
        let half = model_card(&Status { stage: Stage::Downloading, bytes: mib, total_bytes: 2 * mib, ..Default::default() }).unwrap();
        assert_eq!((half.text, half.value.as_deref(), half.fraction, half.action), ("Downloading %s", Some("1.0 MiB / 2.0 MiB"), Some(0.5), Some(ModelAction::Cancel)));
        assert_eq!(model_card(&Status { stage: Stage::Checking, ..Default::default() }).unwrap().action, Some(ModelAction::Cancel));
        for stage in [Stage::Installing, Stage::Removing] {
            // An installed model being replaced or removed shows the job, not the camera.
            assert_eq!(model_card(&Status { installed: true, stage, ..Default::default() }).unwrap().action, None);
        }
    }

    /// Every panel, menu, palette and download string is in the shared
    /// catalog in every language. Overlay marks are English only.
    #[test]
    fn panel_strings_are_translated_and_overlay_marks_are_not() {
        let catalog: serde_json::Value = serde_json::from_str(include_str!("../../../crates/client-core/localization.json")).unwrap();
        let locales: Vec<&String> = catalog["locales"].as_object().unwrap().keys().collect();
        let messages = catalog["messages"].as_object().unwrap();
        let sources = [
            "Hand Gestures", "Hand Gestures (Experimental)", "Experimental",
            "Experimental: the gestures, the F4 key and the hand model can change.",
            "Save recording", SAVED, NOT_SAVED, "Camera", "Act on gestures", "Pause in background", "The camera is off.",
            "Not acting on gestures", "Monitor %d", "Multi-Monitor", "Paused while Graffitty is in the background.",
            "Loading the hand model…", "Waiting for camera access…", "No camera found.", "Hand gestures could not start.",
            "Allow camera access in System Settings › Privacy & Security › Camera.",
            "Allow camera access in Settings › Privacy & security › Camera.", "Camera access is off. Add your user to the video group, then sign in again.",
            "The camera was disconnected.", "Another app is using the camera.",
            "Automatic", "Uses the built-in camera first, then an external one.",
            "The hand model is not installed.", "Download size: %s", "Download hand model", "Checking the download…",
            "Downloading %s", "Verifying download…", "Removing the hand model…", "The hand model could not be downloaded.",
            "Remove hand model", "Retry", "Cancel",
            "Turns the camera off or on. Tracking and gestures stop with it.",
            "When off, gestures are still recognised and shown here but do nothing. Useful to check what the camera sees.",
            "Saves the last 30 seconds of hand tracking to help fix a gesture that did not work. Only hand positions, no camera images.",
        ];
        for source in sources {
            let entry = messages.get(source).unwrap_or_else(|| panic!("{source} is not in the catalog"));
            for locale in &locales {
                assert!(entry[locale.as_str()].as_str().is_some_and(|text| !text.is_empty()), "{source} has no {locale}");
            }
            assert_ne!(graffitty_client_core::localization::text("ko", source), source, "{source}");
        }
        let mut marks: Vec<&str> = FINGER_NAMES.to_vec();
        marks.extend(["pan", "move", "zoom", "resize", "scroll", "font", "session"].map(|m| mode_text(m).unwrap()));
        marks.extend([Pose::Open, Pose::Fist, Pose::Point, Pose::ThumbIndex, Pose::Two, Pose::Pinch, Pose::Three].map(|p| pose_text(p).unwrap()));
        // "Middle" is also the mouse button's name, which is translated.
        for mark in marks.into_iter().filter(|mark| *mark != "Middle") {
            assert!(!messages.contains_key(mark), "{mark} is an overlay mark: keep it English only");
        }
    }
}
