//! The dictation microphone button's gesture: hold to talk, tap to latch,
//! slide up to send with Enter, slide left to cancel.
//!
//! Godot (`Dictation.gd`) and GPUI (`touch.rs`) pass their pointer events in
//! and act on the answers. They keep the press state; nothing is mirrored here.

use std::time::Duration;

/// A press held this long sends on release; a shorter tap latches recording.
pub const HOLD: Duration = Duration::from_millis(350);
/// The button's slide travel: this far up sends with Enter, this far left cancels.
pub const SLIDE: f32 = 80.;
/// The desktop status-bar microphone's shorter swipe up: the track and its ↵
/// stay next to the small status-bar icon. Cancel still needs [`SLIDE`].
pub const DESKTOP_SLIDE: f32 = 40.;
/// The ↵ in a floating button's track.
pub const ENTER_ICON: f32 = 20.;
/// The swipe-up track shows once the finger has risen this far, so the
/// jitter of a tap or a hold never shows it.
pub const TRACK_SHOW: f32 = 10.;

/// What a press on the microphone does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// The button takes no press: capture is draining or sent text is unanswered.
    Ignore,
    /// No dictation bar is up: recording starts.
    Record,
    /// The bar is up (recording, a draft or an error): lifting stops and sends.
    Stop,
}

/// A finger lands on the microphone. `shown` is whether the dictation bar is up.
pub fn press(draining: bool, delivering: bool, shown: bool) -> Press {
    if draining || delivering {
        Press::Ignore
    } else if shown {
        Press::Stop
    } else {
        Press::Record
    }
}

/// Plain Enter and Escape presses only. The host consumes repeats and key-up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingKey {
    Pass,
    Insert,
    Cancel,
    DeferEnter,
    Consume,
}

/// Keep the second physical Enter behind the transcript until delivery succeeds.
pub fn recording_key(recording: bool, waiting: bool, dispatched: bool, escape: bool) -> RecordingKey {
    use RecordingKey::*;
    if waiting {
        if !escape { DeferEnter } else if dispatched { Consume } else { Cancel }
    } else if !recording || dispatched {
        Pass
    } else if escape {
        Cancel
    } else {
        Insert
    }
}

/// The swipe-up track drawn for a button `height` px tall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    /// How far up the button rises to send with Enter; the track's extra length.
    pub travel: f32,
    /// The ↵ icon's side.
    pub icon: f32,
}

/// The floating buttons' track, or the desktop status-bar microphone's
/// (`desktop`): shorter, with a ↵ sized to the small icon.
pub fn track(desktop: bool, height: f32) -> Track {
    if desktop {
        Track { travel: DESKTOP_SLIDE, icon: (height * 0.5).clamp(10., 14.) }
    } else {
        Track { travel: SLIDE, icon: ENTER_ICON }
    }
}

/// On a desktop bar too close to the window top, show ↵ in a badge below
/// the button. The same upward pointer distance still arms Enter.
pub fn enter_badge(desktop: bool, button_top: f32) -> bool {
    desktop && button_top < DESKTOP_SLIDE
}

/// Where the held button is, for a finger moved `delta` from where it landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slide {
    /// The finger went more up than sideways (only when swiping up is offered).
    pub upward: bool,
    /// Travel up (when `upward`) or left, never negative.
    pub distance: f32,
    /// The distance that sends (up, the track's travel) or cancels (left, [`SLIDE`]).
    pub reach: f32,
    /// The drawn button's offset: straight up or left, at most `reach`.
    pub offset: [f32; 2],
    /// Lifting now sends with Enter.
    pub enter: bool,
    /// The press is canceled: the recording is discarded.
    pub cancel: bool,
}

impl Slide {
    /// The "< Slide to cancel" hint fades as the button slides either way.
    pub fn hint_alpha(&self) -> f32 {
        1. - (self.distance / self.reach).min(1.)
    }
    /// How far the swipe-up track's button has risen (0 sideways).
    pub fn track_rise(&self) -> f32 {
        if self.upward { self.distance } else { 0. }
    }
    /// The swipe-up track fades while the button slides toward cancel.
    pub fn track_fade(&self) -> f32 {
        if self.upward { 1. } else { self.hint_alpha() }
    }
    /// The finger has risen far enough to show the swipe-up track.
    pub fn shows_track(&self) -> bool {
        self.upward && self.distance > TRACK_SHOW
    }
    /// The held button leaves its place (the desktop's held copy appears)
    /// once the finger has moved [`TRACK_SHOW`] either way, so a quick
    /// press's jitter never flashes it.
    pub fn moves_button(&self) -> bool {
        self.distance > TRACK_SHOW
    }
}

/// The finger moved `delta` (y down) from where it landed. `swipe_up` is
/// false where no track is offered (the desktop toolbar): only left counts.
/// `travel` is the track's ([`Track::travel`]).
pub fn slide(delta: [f32; 2], swipe_up: bool, travel: f32) -> Slide {
    let [dx, dy] = delta;
    let upward = swipe_up && -dy > dx.abs();
    let distance = (if upward { -dy } else { -dx }).max(0.);
    let reach = if upward { travel } else { SLIDE };
    let shown = distance.min(reach);
    Slide {
        upward,
        distance,
        reach,
        offset: if upward { [0., -shown] } else { [-shown, 0.] },
        enter: upward && distance >= travel,
        cancel: !upward && distance >= SLIDE,
    }
}

/// What lifting the microphone does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lift {
    /// A quick first tap: recording continues until the next press.
    Latch,
    /// Stop recording and send the transcript, with Enter when slid up.
    Send { enter: bool },
}

/// The finger lifted after `held`. `stopping` is whether the press was
/// [`Press::Stop`]; `enter` is the last [`Slide::enter`].
pub fn lift(stopping: bool, enter: bool, held: Duration) -> Lift {
    if enter || stopping || held >= HOLD {
        Lift::Send { enter }
    } else {
        Lift::Latch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn slide_m(delta: [f32; 2], swipe_up: bool) -> Slide {
        slide(delta, swipe_up, SLIDE)
    }

    #[test]
    fn enter_stops_once_then_waits_for_text_delivery() {
        use RecordingKey::*;
        assert_eq!(recording_key(false, false, false, false), Pass);
        assert_eq!(recording_key(true, false, false, false), Insert);
        assert_eq!(recording_key(true, false, false, true), Cancel);
        assert_eq!(recording_key(true, true, false, false), DeferEnter);
        assert_eq!(recording_key(true, true, false, true), Cancel);
        assert_eq!(recording_key(false, true, true, false), DeferEnter);
        assert_eq!(recording_key(false, true, true, true), Consume);
    }

    #[test]
    fn a_press_records_stops_or_waits() {
        assert_eq!(press(false, false, false), Press::Record);
        assert_eq!(press(false, false, true), Press::Stop, "A bar showing an error is stopped too");
        assert_eq!(press(true, false, false), Press::Ignore);
        assert_eq!(press(true, false, true), Press::Ignore, "Draining waits");
        assert_eq!(press(false, true, true), Press::Ignore, "Sent text cannot be called back");
    }

    #[test]
    fn a_hold_sends_and_a_quick_tap_latches() {
        assert_eq!(lift(false, false, ms(349)), Lift::Latch);
        assert_eq!(lift(false, false, ms(350)), Lift::Send { enter: false });
        assert_eq!(lift(true, false, ms(10)), Lift::Send { enter: false }, "The second tap stops");
        assert_eq!(lift(false, true, ms(10)), Lift::Send { enter: true }, "Even a quick slide up sends");
    }

    #[test]
    fn sliding_up_arms_enter_and_left_cancels() {
        let short = slide_m([0., -79.], true);
        assert!(short.upward && !short.enter && !short.cancel && short.shows_track());
        assert!(slide_m([5., -80.], true).enter);
        let far = slide_m([0., -200.], true);
        assert_eq!(far.offset, [0., -SLIDE], "The button follows at most 80 px");
        assert_eq!((far.track_rise(), far.track_fade(), far.hint_alpha()), (200., 1., 0.));
        assert!(!slide_m([0., -10.], true).shows_track(), "A tap's jitter shows no track");
        assert!(slide_m([0., -11.], true).shows_track());
        let left = slide_m([-79., 0.], true);
        assert!(!left.cancel && left.offset == [-79., 0.] && left.track_rise() == 0.);
        assert!((left.track_fade() - 1. / 80.).abs() < 1e-6, "Sliding toward cancel fades the track");
        assert!(slide_m([-80., 5.], true).cancel);
        let diagonal = slide_m([-50., -50.], true);
        assert!(!diagonal.upward && diagonal.offset == [-50., 0.], "A tie is sideways");
        let down = slide_m([10., 60.], true);
        assert!(!down.enter && !down.cancel && down.offset == [0., 0.]);
    }

    #[test]
    fn a_quick_press_jitter_never_moves_the_held_button() {
        for (delta, swipe_up) in [([0., -10.], true), ([-10., 0.], true), ([-7., -3.], false), ([30., 2.], true), ([4., 60.], true)] {
            assert!(!slide_m(delta, swipe_up).moves_button(), "{delta:?} is a tap's jitter or no slide");
        }
        for (delta, swipe_up) in [([0., -11.], true), ([-11., 0.], true), ([-11., -40.], false)] {
            assert!(slide_m(delta, swipe_up).moves_button(), "{delta:?} is a slide");
        }
        let desktop = slide([0., -11.], true, DESKTOP_SLIDE);
        assert!(desktop.moves_button() && desktop.shows_track(), "The held copy and its track appear together");
    }

    #[test]
    fn without_a_track_only_left_counts() {
        let up = slide_m([0., -200.], false);
        assert!(!up.upward && !up.enter && !up.cancel && up.offset == [0., 0.]);
        assert!(slide_m([-80., -300.], false).cancel);
    }

    #[test]
    fn the_enter_cue_stays_in_the_window_without_changing_the_gesture() {
        assert!(enter_badge(true, 0.));
        assert!(enter_badge(true, 39.5));
        assert!(!enter_badge(true, 40.));
        assert!(!enter_badge(false, 0.));
        let travel = track(true, 28.).travel;
        assert!(!slide([0., 40.], true, travel).enter);
        assert!(slide([0., -40.], true, travel).enter);
    }

    #[test]
    fn the_desktop_status_mic_has_a_short_track_and_a_small_enter() {
        assert_eq!(track(false, 48.), Track { travel: SLIDE, icon: ENTER_ICON }, "Floating buttons keep their size");
        let desk = track(true, 28.);
        assert_eq!(desk, Track { travel: DESKTOP_SLIDE, icon: 14. });
        assert!(desk.icon < ENTER_ICON && desk.travel < SLIDE);
        assert_eq!(track(true, 16.).icon, 10., "A tiny status bar keeps a readable ↵");
        let short = slide([0., -39.], true, desk.travel);
        assert!(!short.enter && short.shows_track());
        let up = slide([3., -40.], true, desk.travel);
        assert!(up.enter && up.offset == [0., -DESKTOP_SLIDE] && up.hint_alpha() == 0.);
        assert_eq!(slide([0., -200.], true, desk.travel).offset, [0., -DESKTOP_SLIDE], "The button stops on the ↵");
        let left = slide([-40., 0.], true, desk.travel);
        assert!(!left.cancel && (left.hint_alpha() - 0.5).abs() < 1e-6, "Cancel still needs the full slide");
        assert!(!slide([-79., 0.], true, desk.travel).cancel);
        assert!(slide([-80., 0.], true, desk.travel).cancel);
    }
}
