//! Cmd+B probe: what the workspace shows on every frame while the side panels
//! hide and show: with the sidebar folded to its rail and unfolded, in Main
//! View and zoomed out, reversed mid-slide, and zoomed by the user (Cmd+wheel)
//! mid-slide, after which the docks finish over a fixed workspace, and by a
//! Cmd+trackpad scroll burst while a held frame shows. Last, zoomed out a
//! little, Cmd+B, then Cmd+wheel notches into Main View's snap range while
//! the docks still slide (`nav-toggle-snap`: the zoom snaps, the position
//! stays off Main). Then from the docks-shown area, the same input pointed
//! where its zoom lands centred on the Main View the detent snaps to, so it
//! must snap: at the wheel's landing (`nav-toggle-snap-wheel`), and
//! mid-slide on a Cmd+trackpad step (`nav-toggle-snap-pad`). Last, the same
//! two the other way (`nav-show-snap-wheel`, `nav-show-snap-pad`): from Main
//! View with the docks hidden, zoomed out already centred on the Main View
//! the docks will leave, Cmd+B shows them and the same input snaps onto it.
//! Then three that probe what follows a navigated Cmd+B or a snap at once:
//! a trackpad zoom sent right after Cmd+B, before its frame draws
//! (`nav-toggle-pad-early`); Cmd+B while a wheel notch still eases
//! (`nav-toggle-wheel-early`); and a trackpad step that leaves Main View
//! right after its snap drew, before the server's reply to the area that
//! snap laid out is processed (`nav-toggle-snap-leave`). Last, as a user
//! toggles quickly: the sidebar unfolds from its rail and Cmd+B hides the
//! docks once the unfold's slide ends, its area edit still unanswered
//! (`main-fold-hide`).
//!
//! Opt-in (`GRAFFITTY_TEST_DOCK_TOGGLE_REMOTE_OWNER`, the probe's
//! `--remote-owner`): another private client owns the tab's Main area, so
//! this window only letterboxes it. The run waits until this window sees
//! that owner; each row records it (`size_owner`). It makes the four Main
//! View phases, then `REMOTE_RUN`'s: Cmd+B hides the docks and, once the
//! slide lands, a key press while the owner is active (the claim it sends
//! must be refused without the view moving), a Cmd+wheel notch, a drag pan,
//! and last a key press once the owner has been quiet for `REMOTE_QUIET`
//! (the claim is accepted: this window then owns the area).
//!
//! Opt-in (`GRAFFITTY_TEST_DOCK_TOGGLE_TYPING`, the probe's `--typing`):
//! `TYPING_RUN` alone. From Main View at rest, one key press; twice without
//! Cmd+B (the typing camera's own motion, and its repeat), then once with
//! Cmd+B `TYPING_LEAD_MS` after the key, for the docks hiding and again for
//! them showing. Each drawn row records the typing camera relative to Main
//! View as the frame just painted drew it (`typing_camera`: in flat-3d
//! through the recorded wall) and when it drew from the key on the camera's
//! own clock (`typing_ms`; `typing_wall_ms` is the wall clock). With
//! `GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_STEP` each frame advances the camera
//! by exactly one 50 ms step (`typing_fixed_step`); with
//! `GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_NAV` each phase starts zoomed out of
//! Main View (`typing_navigated`). Each row's `typing_camera.hold` is the
//! typing frame hold as the last paint decided it. Last, without waiting
//! for the camera to rest, `typing-fresh-hide` and `typing-fresh-show`:
//! the key, Cmd+B at the same lead, then once the slide has landed a fresh
//! key (`fresh_key` on its row), watched for `FRESH_WATCH_FRAMES` frames.
//!
//! Opt-in (`GRAFFITTY_TEST_DOCK_TOGGLE_FIT_PAN`, the probe's `--fit-pan`,
//! with `--remote-owner`): `FIT_RUN` alone. From Main View zoomed out, Cmd+B
//! on frame 1, Fit to Main View on frame 2 with the docks still sliding,
//! then a drag pan by `REMOTE_PAN` once the fit runs past `FIT_PAN_AT`,
//! which interrupts it (`fit-pan`). `fit-pan-return` then also has the
//! owner go quiet past the server's hold and returns to Main View without a
//! claim of its own: a claim this window sends then is accepted, so the
//! owner client sees any the fit's request left behind. Each row records
//! this window's offer in flight (`offer_ticket`) and the fit (`fit`).
//!
//! Opt-in (`GRAFFITTY_TEST_DOCK_TOGGLE_PANEL_OPEN`, the probe's
//! `--panel-open`): `PANEL_RUN` alone, in Main View then zoomed out. The
//! control: Agents docked and open, Cmd+B hides the docks, Cmd+B shows
//! them. The run: Agents closed by its own menu action (`Action::Agents`)
//! with the docks shown, Cmd+B hides them, then the same menu action opens
//! Agents into the hidden docks (`toggle_panel`), which must show them as
//! the control's Cmd+B does. Each row records Agents (`panel`).
//!
//! Hidden window, no display link: each frame is drawn on demand and read back
//! offscreen (`Offscreen`). `tests/gpui/dock_toggle_probe.py` prints a block of
//! magenta cells at the pane's top-left and measures it in every
//! `{phase}-{frame}.png`; `dock-toggle.json` holds the state behind each frame.
use super::{WorkspaceTrial, pin_resources};
use crate::adaptive::bench_clock;
use crate::dock::SlideStart;
use graffitty_protocol::pane_id;
use gpui::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Frames before each toggle, so the previous phase's motion has stopped.
const SETTLE_FRAMES: u32 = 45;
/// Frames kept after a toggle once nothing moves or waits for the server.
const TAIL_FRAMES: u32 = 12;
/// A toggle still moving after this many frames fails the run.
const PHASE_LIMIT: u32 = 240;
const OVERVIEW_ZOOM: f32 = 0.6;
/// A sidebar narrower than this (logical px, gap included) is its rail.
const WIDE_MIN: f32 = 180.;
/// A reversal waits until the edge has covered this share of its travel,
/// and for a recorded frame with the edge already moving: slow frames
/// (scenery worlds, ~55 ms) pass REVERSE_FROM on the first frame after Cmd+B.
const REVERSE_FROM: f32 = 0.15;
/// `nav-toggle-snap` starts as near this share of Main View's zoom as lets
/// whole notches land in Main's snap range after Cmd+B (`snap_start`).
const SNAP_START_ZOOM: f32 = 0.93;
/// At most this many Cmd+wheel notches to reach Main View's snap range.
const SNAP_NOTCHES_MAX: u32 = 4;
/// The planned landing stays this far inside Main's snap distance.
const SNAP_MARGIN: f32 = 0.02;
/// The centred inputs' pointer keeps this far (logical px) inside the
/// canvas the docks leave on the slide's frame 2.
const SNAP_EDGE: f32 = 40.;
/// `nav-toggle-snap-pad`: Moved steps that stop short of Main's zoom band,
/// then one that lands on Main's zoom.
const PAD_APPROACH: usize = 3;
/// `nav-toggle-snap-leave`: its last step zooms this far out of Main's zoom,
/// clear of the detent's held band.
const SNAP_LEAVE: f32 = 0.12;
/// `nav-toggle-pad-early`: the trackpad zoom sent right after Cmd+B.
const EARLY_PAD_ZOOM: f32 = 1.2;

struct Phase {
    name: &'static str,
    /// The sidebar is unfolded (double-click on its gap) rather than a rail.
    wide: bool,
    /// The camera is zoomed out, off Main View.
    zoomed: bool,
    /// Cmd+B again once the edge is moving: hides, then shows from mid-way.
    reverse: bool,
    /// The docks are hidden before the toggle.
    hidden: bool,
    /// A Cmd+wheel zoom during the toggle.
    gesture: Gesture,
}

#[derive(Clone, Copy, PartialEq)]
enum Gesture {
    None,
    /// Once the edge is moving.
    Slide,
    /// On the frame after Cmd+B, while a resting workspace still holds its image.
    Hold,
    /// Control: the same input on frame 2 with no Cmd+B. If it does not zoom
    /// either, the synthetic input is at fault, not the slide.
    Rest,
    /// `BURST`, a phased Cmd+trackpad scroll, from the frame after Cmd+B,
    /// while a resting workspace still holds its image.
    BurstHold,
    /// Control: `BURST` on the same frames with no Cmd+B.
    BurstRest,
    /// One Cmd+trackpad event per draw, starting halfway through the hide.
    SixSlide,
    SixRest,
    /// Zoomed out by `SNAP_START_ZOOM`, then on the slide's frame 2 the
    /// zoom-in Cmd+wheel notches whose landing is within Main View's snap
    /// distance (`snap_plan`), all before that frame draws.
    Snap,
    /// `Snap` from the docks-shown area (`dock_area`), its notches pointed
    /// where their zoom lands centred on the detent's Main View
    /// (`Detent::anchor`, `snap_steer`): the detent snaps on the wheel's
    /// landing step.
    SnapWheel,
    /// As `SnapWheel`, with a Cmd+trackpad scroll whose last Moved step lands
    /// on Main's zoom (`pad_plan`): the detent snaps on that step, mid-slide.
    /// With `Phase::hidden`, either starts with the docks hidden, already
    /// centred on the Main View Cmd+B's docks leave (`Detent::centred`), and
    /// zooms about the window's centre.
    SnapPad,
    /// `SnapPad` without its Ended step; once the snap's frame has drawn and
    /// before this task yields (the server's reply to the area it laid out
    /// unprocessed), one Moved step out of Main's band and Ended, then that
    /// frame draws at once.
    SnapLeave,
    /// Zoomed out, then a Cmd+trackpad zoom (`EARLY_PAD_ZOOM`) sent right
    /// after Cmd+B, before that frame draws.
    EarlyPad,
    /// Zoomed out, a Cmd+wheel notch on frame 1, then Cmd+B on frame 2
    /// while it still eases.
    EarlyWheel,
    /// `BURST`'s first events right after the Cmd+B frame draws, before this
    /// task yields: that frame drove the new Main area, and the server's
    /// `layout_applied` cannot have been processed yet. The rest follow
    /// from frame 2 as for the others.
    BurstEarly,
    /// No input but Cmd+B: from Main View with the docks shown and the
    /// sidebar a rail (`Phase::wide` false), the sidebar unfolds (`Stage::Fold`)
    /// and Cmd+B hides the docks on the frame after the unfold's slide ends,
    /// whatever the server has answered. Judged as a Main View hide.
    Fold,
    /// `--remote-owner` only, each once the Cmd+B slide has landed: a key
    /// press, as typing sends it (`capture_key_down` → `note_main_activity`),
    /// while the other client that owns the area is active.
    RemoteClaimRefused,
    /// One Cmd+wheel notch at the window's centre.
    RemoteZoom,
    /// A drag pan by `REMOTE_PAN` (`drag_pan`, as a right drag does).
    RemotePan,
    /// The key press once the owner has been quiet for `REMOTE_QUIET`.
    RemoteClaimAccepted,
    /// `--typing` only: from Main View with the typing camera at rest, a key
    /// press on frame 1 and no Cmd+B (the control).
    TypingControl,
    /// As `TypingControl`, then Cmd+B `TYPING_LEAD_MS` after the key on the typing clock.
    TypingToggle,
    /// As `TypingToggle`, then a fresh key `FRESH_QUIET` frames after the
    /// slide lands, which must end the frame hold. Starts without the
    /// camera's rest.
    TypingFresh,
    /// `--fit-pan` only: zoomed out, Cmd+B, Fit to Main View on frame 2,
    /// then a drag pan by `REMOTE_PAN` that interrupts the fit.
    FitPan,
    /// As `FitPan`; once the pan has landed, the owner goes quiet for
    /// `REMOTE_QUIET`, then the view returns to Main View without a claim
    /// and is watched for `FIT_WATCH_FRAMES`.
    FitPanReturn,
    /// `--panel-open` only: no Cmd+B; with the docks hidden and Agents
    /// closed by its menu action, that action again on frame 1.
    PanelOpen,
    /// `--panel-open`'s control: Agents docked and open, the docks hidden,
    /// Cmd+B on frame 1.
    PanelControl,
}

impl Gesture {
    fn burst(self) -> bool {
        matches!(self, Gesture::BurstHold | Gesture::BurstRest | Gesture::BurstEarly)
    }

    /// Sent without Cmd+B first.
    fn at_rest(self) -> bool {
        matches!(self, Gesture::Rest | Gesture::BurstRest | Gesture::SixRest | Gesture::TypingControl | Gesture::TypingToggle | Gesture::TypingFresh)
    }

    /// `--typing`'s key press from Main View at rest.
    fn typing(self) -> bool {
        matches!(self, Gesture::TypingControl | Gesture::TypingToggle | Gesture::TypingFresh)
    }

    fn label(self) -> Option<&'static str> {
        match self {
            Gesture::None => None,
            Gesture::Slide => Some("slide"),
            Gesture::Hold => Some("hold"),
            Gesture::Rest => Some("rest"),
            Gesture::BurstHold => Some("burst-hold"),
            Gesture::BurstRest => Some("burst-rest"),
            Gesture::SixRest => Some("six-rest"),
            Gesture::SixSlide => Some("six-slide"),
            Gesture::BurstEarly => Some("burst-early"),
            Gesture::Snap => Some("snap"),
            Gesture::SnapWheel => Some("snap-wheel"),
            Gesture::SnapPad => Some("snap-pad"),
            Gesture::SnapLeave => Some("snap-leave"),
            Gesture::EarlyPad => Some("early-pad"),
            Gesture::EarlyWheel => Some("early-wheel"),
            Gesture::Fold => Some("fold"),
            Gesture::RemoteClaimRefused => Some("remote-claim-refused"),
            Gesture::RemoteZoom => Some("remote-zoom"),
            Gesture::RemotePan => Some("remote-pan"),
            Gesture::RemoteClaimAccepted => Some("remote-claim-accepted"),
            Gesture::TypingControl => Some("typing-control"),
            Gesture::TypingToggle => Some("typing-toggle"),
            Gesture::TypingFresh => Some("typing-fresh"),
            Gesture::FitPan => Some("fit-pan"),
            Gesture::FitPanReturn => Some("fit-pan-return"),
            Gesture::PanelOpen => Some("panel-open"),
            Gesture::PanelControl => Some("panel-control"),
        }
    }

    /// `--panel-open`'s phases: Agents set up by its menu action.
    fn panel(self) -> bool {
        matches!(self, Gesture::PanelOpen | Gesture::PanelControl)
    }

    /// `--fit-pan`'s interrupted Fit to Main View.
    fn fit(self) -> bool {
        matches!(self, Gesture::FitPan | Gesture::FitPanReturn)
    }

    /// `--remote-owner`'s input once the slide has landed.
    fn remote(self) -> bool {
        matches!(self, Gesture::RemoteClaimRefused | Gesture::RemoteZoom | Gesture::RemotePan | Gesture::RemoteClaimAccepted)
    }

    fn snap(self) -> bool {
        matches!(self, Gesture::Snap | Gesture::SnapWheel | Gesture::SnapPad | Gesture::SnapLeave)
    }

    /// Pointed to land centred on the detent's Main View, so it snaps.
    fn centred(self) -> bool {
        matches!(self, Gesture::SnapWheel | Gesture::SnapPad | Gesture::SnapLeave)
    }

    /// Input right after (or still running at) a navigated Cmd+B.
    fn early(self) -> bool {
        matches!(self, Gesture::EarlyPad | Gesture::EarlyWheel)
    }

    /// The frame Cmd+B goes out on.
    fn press_frame(self) -> u32 {
        if self == Gesture::EarlyWheel { 2 } else { 1 }
    }
}

/// A Cmd+trackpad scroll toward zooming out, as macOS reports two fingers:
/// precise pixel deltas, phased from Started to Ended. Its zoom is the
/// product of each event's (`framing::scroll_zoom`), exp(-0.144) in all.
const BURST: [(TouchPhase, f32); 7] = [
    (TouchPhase::Started, -6.),
    (TouchPhase::Moved, -12.),
    (TouchPhase::Moved, -12.),
    (TouchPhase::Moved, -12.),
    (TouchPhase::Moved, -12.),
    (TouchPhase::Moved, -6.),
    (TouchPhase::Ended, 0.),
];
/// Burst events per frame: a 120 Hz trackpad under a 60 Hz frame.
const BURST_PER_FRAME: usize = 2;

const fn phase(name: &'static str, wide: bool, zoomed: bool, reverse: bool, hidden: bool) -> Phase {
    Phase { name, wide, zoomed, reverse, hidden, gesture: Gesture::None }
}

/// Hides the docks from Main View and zooms mid-way. Starts from Main View
/// with the docks shown, whatever the previous phase left.
const fn gesture(name: &'static str, gesture: Gesture) -> Phase {
    Phase { name, wide: true, zoomed: false, reverse: false, hidden: false, gesture }
}

/// Each phase starts where the previous one left the docks, except the
/// gesture phases, which return to Main View with the docks shown first.
static PHASES: [Phase; 24] = [
    phase("rail-main-hide", false, false, false, false),
    phase("rail-main-show", false, false, false, true),
    phase("main-hide", true, false, false, false),
    phase("main-show", true, false, false, true),
    phase("main-reverse", true, false, true, false),
    phase("overview-hide", true, true, false, false),
    phase("overview-show", true, true, false, true),
    gesture("main-zoom-rest", Gesture::Rest),
    gesture("main-zoom-slide", Gesture::Slide),
    gesture("main-zoom-hold", Gesture::Hold),
    gesture("main-scroll-rest", Gesture::BurstRest),
    gesture("main-scroll-hold", Gesture::BurstHold),
    gesture("main-scroll-early", Gesture::BurstEarly),
    gesture("main-six-rest", Gesture::SixRest),
    gesture("main-six-slide", Gesture::SixSlide),
    // Starts from Main View with the docks shown, then zooms out (zoomed).
    Phase { name: "nav-toggle-snap", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::Snap },
    Phase { name: "nav-toggle-snap-wheel", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::SnapWheel },
    Phase { name: "nav-toggle-snap-pad", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::SnapPad },
    // The other way: from Main View with the docks hidden, Cmd+B shows them.
    Phase { name: "nav-show-snap-wheel", wide: true, zoomed: true, reverse: false, hidden: true, gesture: Gesture::SnapWheel },
    Phase { name: "nav-show-snap-pad", wide: true, zoomed: true, reverse: false, hidden: true, gesture: Gesture::SnapPad },
    // What follows a navigated Cmd+B or a snap at once.
    Phase { name: "nav-toggle-snap-leave", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::SnapLeave },
    Phase { name: "nav-toggle-pad-early", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::EarlyPad },
    Phase { name: "nav-toggle-wheel-early", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::EarlyWheel },
    // Settles with the sidebar a rail, then unfolds it and hides at once.
    Phase { name: "main-fold-hide", wide: false, zoomed: false, reverse: false, hidden: false, gesture: Gesture::Fold },
];

/// `--remote-owner`'s run: the four Main View phases (as `PHASES`), then
/// each remote input after a Cmd+B that hides the docks. The accepted claim
/// goes last: this window owns the area after it.
static REMOTE_RUN: [Phase; 8] = [
    phase("rail-main-hide", false, false, false, false),
    phase("rail-main-show", false, false, false, true),
    phase("main-hide", true, false, false, false),
    phase("main-show", true, false, false, true),
    gesture("remote-claim-refused", Gesture::RemoteClaimRefused),
    gesture("remote-zoom", Gesture::RemoteZoom),
    gesture("remote-pan", Gesture::RemotePan),
    gesture("remote-claim-accepted", Gesture::RemoteClaimAccepted),
];
/// `--typing`'s run: for the docks hiding, then showing, two controls and
/// the key press with Cmd+B; then a fresh key into each direction's hold.
/// Each starts from Main View with the docks as `Phase::hidden` says and,
/// but for `TypingFresh`, the typing camera at rest (`Camera::idle`).
/// `TYPING_RUN`'s phase count.
const TYPING_PHASES: usize = 8;
static TYPING_RUN: [Phase; TYPING_PHASES] = [
    typing("typing-control-hide-1", Gesture::TypingControl, false),
    typing("typing-control-hide-2", Gesture::TypingControl, false),
    typing("typing-main-hide", Gesture::TypingToggle, false),
    typing("typing-control-show-1", Gesture::TypingControl, true),
    typing("typing-control-show-2", Gesture::TypingControl, true),
    typing("typing-main-show", Gesture::TypingToggle, true),
    // Not compared with the controls: a second key restarts the camera.
    typing("typing-fresh-hide", Gesture::TypingFresh, false),
    typing("typing-fresh-show", Gesture::TypingFresh, true),
];
/// `TypingFresh`'s fresh key: once this many frames in a row after a frame
/// showing Cmd+B's slide were not busy (the slide landed, the hold kept a
/// frame drawn). The probe's FRESH_QUIET.
const FRESH_QUIET: u32 = 2;
/// The latest the fresh key may go, on the typing clock from the first:
/// before the camera's default `idle_after` (1.5 s) ends typing, and with
/// it the hold.
const FRESH_BY_MS: f64 = 1300.;
/// Frames watched after the fresh key.
const FRESH_WATCH_FRAMES: u32 = 6;
/// `TypingToggle`'s Cmd+B, on the typing clock from the key (`TypingClock`;
/// Godot's DOCK_SLIDE_TYPE_LEAD_MS). Sent before the first frame drawn once
/// the clock has reached it, so slow frames never send it early in camera
/// time.
const TYPING_LEAD_MS: f64 = 120.;
/// How long each typing phase records from the key on the typing clock: the
/// lead, then 1.5 s. Every phase then covers the same camera time however
/// long its frames take.
const TYPING_RECORD_MS: f64 = 1620.;
/// The longest a typing phase waits for the camera to come to rest first,
/// on the camera's clock from the key: the adaptive projection returns over
/// 2 × its 10 s zoom-in ease. A frame advances that clock at most 50 ms, so
/// slow frames stretch the wait in wall time but not on this clock.
const TYPING_SETTLE: Duration = Duration::from_secs(24);
/// Settle frames in a row that may leave the camera's clock where it was
/// before the wait counts as stalled: a camera that never advances would
/// otherwise wait forever.
const TYPING_STALL_FRAMES: u32 = 30;
/// The slowest frames `--typing` is sized for: 4 camera steps (gptype150's
/// slowest was 191 ms). Each phase then waits at most 4 × its camera time.
const TYPING_SLOW_FRAMES: u32 = 4;
/// `TypingFresh`'s phases, last in `TYPING_RUN`: no rest to wait for.
const TYPING_FRESH_PHASES: usize = 2;
/// `--typing`'s whole run: every phase's settle and record at that pace;
/// for `TypingFresh` its Main View, the docks and twice the record.
const TYPING_RUN_LIMIT: Duration = Duration::from_millis(
    TYPING_SLOW_FRAMES as u64
        * ((TYPING_PHASES - TYPING_FRESH_PHASES) as u64 * (TYPING_SETTLE.as_millis() as u64 + TYPING_RECORD_MS as u64)
            + TYPING_FRESH_PHASES as u64 * 2 * TYPING_RECORD_MS as u64),
);

/// `--fit-pan`'s run (with `--remote-owner`): each starts from Main View
/// with the docks shown, zoomed out by `OVERVIEW_ZOOM`. The return goes last:
/// the owner stays quiet after it.
static FIT_RUN: [Phase; 2] = [
    Phase { name: "fit-pan", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::FitPan },
    Phase { name: "fit-pan-return", wide: true, zoomed: true, reverse: false, hidden: false, gesture: Gesture::FitPanReturn },
];
/// The pan goes out once the fit has sampled this much of its time (half
/// of it), released from any hold.
const FIT_PAN_AT: f32 = graffitty_scene_core::inspection::SECONDS / 2.;
/// Frames `fit-pan-return` records after the return: a claim and the
/// server's reply land well within them.
const FIT_WATCH_FRAMES: u32 = 60;

/// `--panel-open`'s run: each control (Cmd+B shows the docks with Agents
/// in them), then Agents opened into the hidden docks by its menu action;
/// in Main View, then zoomed out.
static PANEL_RUN: [Phase; 4] = [
    Phase { name: "panel-control-main", wide: true, zoomed: false, reverse: false, hidden: true, gesture: Gesture::PanelControl },
    Phase { name: "panel-open-main", wide: true, zoomed: false, reverse: false, hidden: true, gesture: Gesture::PanelOpen },
    Phase { name: "panel-control-nav", wide: true, zoomed: true, reverse: false, hidden: true, gesture: Gesture::PanelControl },
    Phase { name: "panel-open-nav", wide: true, zoomed: true, reverse: false, hidden: true, gesture: Gesture::PanelOpen },
];
/// The Agents panel, as `Action::Agents` toggles it (commands.rs `toggle_panel(0)`).
const AGENTS: usize = 0;

fn panel_open_run() -> bool {
    std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE_PANEL_OPEN").is_some()
}

/// Agents as the docks hold it: open, the side it is docked on (None when
/// floating or closed), and whether the docks are hidden.
fn agents_state(ui: &crate::Desktop) -> Value {
    json!({ "open": ui.docks.panel_open(AGENTS), "side": ui.docks.side_of(AGENTS), "hidden": ui.docks.hidden })
}

fn fit_pan() -> bool {
    std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE_FIT_PAN").is_some()
}

const fn typing(name: &'static str, gesture: Gesture, hidden: bool) -> Phase {
    Phase { name, wide: true, zoomed: false, reverse: false, hidden, gesture }
}

// Capture the backdrop through release, independently of the dock timing run.
fn world_typing_run() -> bool {
    std::env::var_os("GRAFFITTY_TEST_WORLD_TYPING").is_some()
}

fn typing_run() -> bool {
    std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE_TYPING").is_some()
}

/// The most a frame advances the typing camera's clock (`advance_typing`).
const CAMERA_STEP_MS: f64 = 50.;

/// Opt-in (`GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_STEP`, the probe's
/// `--typing-fixed-step`): every typing frame from the key advances the
/// camera by exactly `CAMERA_STEP_MS`. From the key the bench arms the
/// camera's bench clock (`adaptive::bench_clock`): each of this task's draws
/// grants one step, and the frames GPUI draws on its own in between hold the
/// camera still (gptype162: the first control row stepped 64.8 ms, over
/// more than one frame). Each frame still draws at least `TYPING_PACE` after the
/// key or the last draw, so the docks' wall-clock slide keeps the pace of
/// 50 ms frames. Rendering, input and the camera are the app's own. Controls
/// and Cmd+B then sample the same camera steps (`typing_step_ms` records
/// each; `typing_step` whether the draw took it, and the frames held).
fn typing_fixed_step() -> bool {
    std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_STEP").is_some()
}

/// `typing_fixed_step`'s least wall time between typing frames: past the
/// camera's step, with room for the time between the bench's mark and the
/// camera's own reading of the clock.
const TYPING_PACE: Duration = Duration::from_millis(52);

/// Opt-in (`GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_NAV`, the probe's
/// `--typing-navigated`): each typing phase starts from Main View zoomed out
/// by Cmd+wheel notches (at most `TYPING_NAV_NOTCHES`) until the view leaves
/// Main View, the docks as the phase says, and the camera at rest.
fn typing_navigated() -> bool {
    std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_NAV").is_some()
}

const TYPING_NAV_NOTCHES: u32 = 3;

/// `--typing`'s clock from the key, ms (`typing_ms`), and which clock it
/// read (`typing_clock`). While the camera runs ("camera") it is the
/// camera's own, `since_input`: each frame adds its time, at most 50 ms.
/// Once the camera resets itself at rest (`Camera::idle`) its clock reads 0
/// again and nothing it draws moves. This clock then goes on by the same
/// rule ("idle"): each stamp adds the wall time since the last one, at most
/// `CAMERA_STEP_MS`. A phase's rows stay in time order through the landing.
#[derive(Default)]
struct TypingClock {
    /// The last stamp: its clock and wall time from the key, ms.
    last: Option<(f64, f64)>,
}

impl TypingClock {
    /// The clock at the last drawn frame, ms; None before the first.
    fn ms(&self) -> Option<f64> {
        self.last.map(|(ms, _)| ms)
    }

    fn stamp(&mut self, since_input: f64, idle: bool, wall_ms: f64) -> (f64, &'static str) {
        let (ms, clock) = if idle {
            let ms = self.last.map_or(0., |(ms, wall)| ms + (wall_ms - wall).clamp(0., CAMERA_STEP_MS));
            (ms, "idle")
        } else {
            (since_input * 1000., "camera")
        };
        self.last = Some((ms, wall_ms));
        (ms, clock)
    }
}


/// The typing camera relative to Main View, as the frame just painted drew
/// it: its zoom, offset and lean (`adaptive::Camera`), which surface drew
/// (`surface`), and where five fixed points land (`points`), in device px
/// from the canvas's top-left (below the tab bar).
///
/// The points are Main View's canvas corners and centre, `p`. The canvas
/// draws each at `p * zoom + offset`. In flat-2d that is the drawn point. In
/// flat-3d it is then projected through the `Wall` the last paint recorded
/// (`Desktop::flat_surface`) by `Wall::project`, the forward map of
/// pointer hit testing: saddle bend, edge margin, then the residual 3D wall
/// (`surface` "wall") or GPUI's fallback, a lean of the drawn tilt with the
/// live dock shift ("crisp" at zero tilt, else "lean"). The paint's own
/// zoom, offset, bounds and dock shift are used, never recomputed ones.
///
/// Not sampled: the ripple/splash wave and blur, which the shader applies
/// past `Wall::project`. A flat-3d frame whose paint recorded no wall
/// (`surface` "unrecorded") has no points.
///
/// `hold` is the typing frame hold as the last paint decided it
/// (`Camera::frame_hold_diagnostic`): whether it held, the cursor it judged
/// hidden, and the context that paint compared (`context`) with the held
/// frame's (`held`) and the kept one's (`last`). A hold begins or ends
/// between two rows whose `holding` differ.
fn typing_camera(ui: &crate::Desktop, win: &Window) -> Value {
    use graffitty_scene_core::glam::Vec2;
    let size = win.viewport_size();
    let canvas = Vec2::new(f32::from(size.width), f32::from(size.height) - ui.chrome_height()).max(Vec2::ONE);
    let (zoom, offset, tilt) = (ui.adaptive.zoom(), ui.adaptive.offset(), ui.adaptive.tilt());
    let painted = (ui.world.path() == "flat-3d").then(|| ui.flat_surface.get());
    let (surface, points) = typing_points(canvas, zoom, offset, painted, win.scale_factor());
    json!({ "zoom": zoom, "offset": [offset.x, offset.y], "tilt": [tilt.x, tilt.y],
            "weight": ui.adaptive.typing_weight(), "surface": surface, "points": points,
            "hold": ui.adaptive.frame_hold_diagnostic() })
}

/// Main View's canvas corners and centre, as fractions of the canvas.
const TYPING_POINTS: [[f32; 2]; 5] = [[0., 0.], [1., 0.], [0., 1.], [1., 1.], [0.5, 0.5]];

/// `typing_camera`'s surface and points. `painted` is `None` in flat-2d, and
/// in flat-3d the paint's record: its bounds and `Wall`, if it drew one.
fn typing_points(
    canvas: graffitty_scene_core::glam::Vec2,
    zoom: f32,
    offset: graffitty_scene_core::glam::Vec2,
    painted: Option<Option<(Bounds<Pixels>, crate::flat_world::Wall)>>,
    device: f32,
) -> (&'static str, Vec<Value>) {
    use graffitty_scene_core::glam::Vec2;
    let Some(painted) = painted else {
        let points = TYPING_POINTS
            .iter()
            .map(|&[u, v]| {
                let drawn = Vec2::new(u, v) * canvas * zoom + offset;
                json!([drawn.x * device, drawn.y * device])
            })
            .collect();
        return ("flat-2d", points);
    };
    let Some((bounds, wall)) = painted else {
        return ("unrecorded", vec![Value::Null; TYPING_POINTS.len()]);
    };
    let surface = if wall.frame.is_some() {
        "wall"
    } else if wall.tilt == Vec2::ZERO {
        "crisp"
    } else {
        "lean"
    };
    let origin = Vec2::new(f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let size = Vec2::new(f32::from(bounds.size.width), f32::from(bounds.size.height)).max(Vec2::ONE);
    let points = TYPING_POINTS
        .iter()
        .map(|&[u, v]| {
            let canvas_point = origin + Vec2::new(u, v) * size * wall.zoom + wall.offset;
            wall.project(bounds, point(px(canvas_point.x), px(canvas_point.y))).map_or(Value::Null, |drawn| {
                json!([(f32::from(drawn.x) - origin.x) * device, (f32::from(drawn.y) - origin.y) * device])
            })
        })
        .collect();
    (surface, points)
}

/// Written to the evidence directory once `RemoteClaimAccepted` settles:
/// the probe's owner client stops reporting activity.
const REMOTE_QUIET_FILE: &str = "remote-quiet";
/// How long the owner stays quiet before the accepted claim's key press:
/// past the server's 3 s hold (`typing_guard::QUIET`).
const REMOTE_QUIET: Duration = Duration::from_millis(3500);
/// `RemotePan`'s drag, logical px.
const REMOTE_PAN: [f32; 2] = [40., 30.];
/// Drawn frames that must repeat the one before them, unmoved, before a
/// remote input goes out: the input then starts from a view at rest, never
/// from the slide's last step GPUI drew on its own between bench frames.
const REMOTE_STILL: usize = 2;
/// The typing effect group (effects/control.rs `group("typing")`). The
/// probe's remote run turns them off (`effects.disabled`) so a key press
/// leaves the view at rest; each row reports the ones still on
/// (`typing_fx`) and the saddle bend drawn (`curvature`, flat-3d's typing
/// 1.5° otherwise: gpremote4 moved the block 9 px with the pane unmoved).
const TYPING_FX: [&str; 10] = [
    "camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof",
    "sheet.curvature", "sheet.ripple", "sheet.splash", "lighting", "pane_zoom",
];

fn remote_owner() -> bool {
    std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE_REMOTE_OWNER").is_some()
}

/// With `GRAFFITTY_TEST_DOCK_TOGGLE_REMOTE_OWNER`, the run starts once
/// another client owns the tab's Main area as this window sees it (the
/// accepted claim hands it to this window later).
fn remote_ready(ui: &crate::Desktop) -> bool {
    !remote_owner() || ui.tab.is_some_and(|tab| ui.main_size.size_owner(tab) == crate::framing::SizeOwner::Other)
}

/// The last `REMOTE_STILL` rows each drew what the row before them drew
/// (pane and projection within 0.25 px), all in the last row's phase.
fn drawn_still(frames: &[Value]) -> bool {
    let Some(rows) = frames.len().checked_sub(REMOTE_STILL + 1).map(|start| &frames[start..]) else { return false };
    let phase = &rows[REMOTE_STILL]["phase"];
    let drawn = |row: &Value| {
        let shown = &row["drawn"];
        json!({ "pane": shown["panes"].as_object().and_then(|panes| panes.values().next().cloned()),
                "projection": shown["projection"] })
    };
    rows.iter().all(|row| &row["phase"] == phase && row["drawn"].is_object())
        && rows.windows(2).all(|pair| !moved(&drawn(&pair[0]), &drawn(&pair[1])))
}

/// What the view shows now, from `state`: each pane, the projection, the
/// fit and this window's offer in flight. Read either side of an input.
fn shown_pose(ui: &crate::Desktop, win: &Window) -> Value {
    let now = state(ui, win, None);
    json!({ "panes": now["panes"], "projection": now["projection"], "fit": now["fit"],
            "offer_ticket": now["offer_ticket"], "frames_main": now["frames_main"] })
}

/// The phases this run makes, in order.
fn run_phases() -> &'static [Phase] {
    if world_typing_run() {
        &TYPING_RUN[..1]
    } else if typing_run() {
        &TYPING_RUN
    } else if fit_pan() {
        &FIT_RUN
    } else if panel_open_run() {
        &PANEL_RUN
    } else if remote_owner() {
        &REMOTE_RUN
    } else {
        &PHASES[..phase_count()]
    }
}

/// A key press and release, as the platform delivers typing. The probe's
/// fixture turns the PTY's echo off, so the key changes nothing on screen.
fn remote_key(win: &mut Window, cx: &mut App) -> bool {
    let keystroke = Keystroke::parse("z").expect("keystroke");
    let down = win.dispatch_event(
        PlatformInput::KeyDown(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false }),
        cx,
    );
    win.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    down.propagate
}

/// One Cmd+wheel notch toward zooming out at the window's centre, as the
/// platform delivers it (framing::canvas_scroll, then the eased wheel zoom).
/// Zooming out draws the pane's marker toward the centre, clear of the docks,
/// so its whole box measures the zoom.
fn zoom_gesture(win: &Window) -> PlatformInput {
    let size = win.viewport_size();
    PlatformInput::Scroll(ScrollEvent {
        position: point(size.width / 2., size.height / 2.),
        delta: ScrollDelta::Lines(point(0., -1.)),
        modifiers: Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() },
        touch_phase: TouchPhase::Unphased,
        source: ScrollSource::Pointer,
    })
}

/// One Cmd+wheel notch toward zooming in at `at`.
fn snap_notch(at: Point<Pixels>) -> PlatformInput {
    PlatformInput::Scroll(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., 1.)),
        modifiers: Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() },
        touch_phase: TouchPhase::Unphased,
        source: ScrollSource::Pointer,
    })
}

/// One `nav-toggle-snap-pad` step: a phased Cmd+trackpad scroll at `at`.
fn pad_event(at: Point<Pixels>, (touch_phase, dy): (TouchPhase, f32)) -> PlatformInput {
    PlatformInput::Scroll(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        modifiers: Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() },
        touch_phase,
        source: ScrollSource::Pointer,
    })
}

/// `framing::DockFrame::area` (private there): the Main area this window
/// lays out for dock `insets`. After a detent snap the window lays out the
/// area for its current docks (`detent_landing_area`); in the bench it
/// drives Main View, so that area is this for the docks' insets then.
fn dock_area(ui: &crate::Desktop, win: &Window, insets: [f32; 4]) -> [f32; 4] {
    let size = win.viewport_size();
    let (tab_bar, key_strip) = (ui.tab_bar_height(), ui.key_strip_reserve());
    let [left, right, top, bottom] = insets;
    [
        left.round(),
        (top + tab_bar).round(),
        (f32::from(size.width) - left - right).floor(),
        (f32::from(size.height) - tab_bar - key_strip - top - bottom).floor(),
    ]
}

/// The docks' insets as shown, as `DockFrame` measures them.
fn shown_dock_insets(ui: &crate::Desktop, win: &Window) -> [f32; 4] {
    let size = win.viewport_size();
    ui.docks.shown_insets(f32::from(size.width), f32::from(size.height) - ui.tab_bar_height() - ui.key_strip_reserve())
}

/// The insets Main View fits within (`dock_view_insets`) once the docks
/// are `hidden`, or shown.
fn view_insets(ui: &crate::Desktop, win: &Window, hidden: bool) -> [f32; 4] {
    if hidden {
        return [0.; 4];
    }
    let size = win.viewport_size();
    ui.docks.shown_insets(f32::from(size.width), f32::from(size.height) - ui.chrome_height())
}

/// What the detent measures once the docks are `hidden`, or shown
/// (`magnetize_navigation`, `detent_centers`): view centres from the landing
/// area's corner, against Main View's fit over that area.
struct Detent {
    viewport: graffitty_scene_core::glam::Vec2,
    landing: [f32; 4],
    main: (f32, f32, f32),
}

impl Detent {
    fn new(ui: &crate::Desktop, win: &Window, hidden: bool) -> Self {
        let size = win.viewport_size();
        let viewport = graffitty_scene_core::glam::Vec2::new(f32::from(size.width), f32::from(size.height) - ui.chrome_height());
        let landing = dock_area(ui, win, if hidden { [0.; 4] } else { shown_dock_insets(ui, win) });
        let main = ui.fit_projection_with_insets(win, landing, crate::framing::FrameMode::Main, view_insets(ui, win, hidden));
        Self { viewport, landing, main }
    }

    /// The view at `zoom` whose centre is Main View's (`center_to_view`).
    fn centred(&self, zoom: f32) -> (f32, f32, f32) {
        use graffitty_scene_core::{glam::Vec2, main_detent::center_to_view};
        let origin = Vec2::new(self.landing[0], self.landing[1]);
        let (zoom, offset) = center_to_view(self.centre(self.main), zoom, origin, self.viewport);
        (zoom, offset.x, offset.y)
    }

    fn centre(&self, view: (f32, f32, f32)) -> graffitty_scene_core::glam::Vec2 {
        use graffitty_scene_core::glam::Vec2;
        let origin = Vec2::new(self.landing[0], self.landing[1]);
        graffitty_scene_core::main_detent::view_center(view.0, Vec2::new(view.1, view.2), origin, self.viewport)
    }

    /// The detent's entering position band (`DETENT_POSITION_BAND`).
    fn band(&self) -> f32 {
        self.viewport.min_element() * graffitty_scene_core::main_detent::DETENT_POSITION_BAND[0]
    }

    /// The sheet point (px below the tab bar) to zoom `view` about so that,
    /// at `zoom`, its centre is Main View's (`zoom_offset_about`).
    fn anchor(&self, view: (f32, f32, f32), zoom: f32) -> Option<graffitty_scene_core::glam::Vec2> {
        use graffitty_scene_core::glam::Vec2;
        let grow = zoom / view.0;
        if (grow - 1.).abs() < 1e-4 {
            return None;
        }
        let corner = Vec2::new(self.landing[0], self.landing[1]);
        let lands = (self.centre(self.main) - corner) * view.0 * grow;
        Some((self.viewport * 0.5 - Vec2::new(view.1, view.2) * grow - lands) / (1. - grow))
    }

    /// `view` zoomed to `zoom` about sheet point `at`.
    fn zoomed(view: (f32, f32, f32), zoom: f32, at: graffitty_scene_core::glam::Vec2) -> (f32, f32, f32) {
        let grow = zoom / view.0;
        (zoom, at.x + (view.1 - at.x) * grow, at.y + (view.2 - at.y) * grow)
    }
}

/// What the detent (`magnetize_navigation`) compares now: the view's base
/// projection against Main View's fit over the landing area.
fn detent_view(ui: &crate::Desktop, win: &Window) -> Value {
    use graffitty_scene_core::main_detent::DETENT_ZOOM_BAND;
    let Some(area) = ui.tab.and_then(|tab| ui.tab_area(tab)) else { return Value::Null };
    let detent = Detent::new(ui, win, ui.docks.hidden);
    let view = ui.base_projection(win, area);
    let gap = detent.centre(view).distance(detent.centre(detent.main));
    json!({ "view": [view.0, view.1, view.2], "main": [detent.main.0, detent.main.1, detent.main.2],
            "landing": detent.landing, "gap": gap, "band": detent.band(),
            "in_band": (view.0 - detent.main.0).abs() <= DETENT_ZOOM_BAND[0] && gap <= detent.band() })
}

/// Where a centred input lands: the zoom it ends on (a wheel landing within
/// `WHEEL_MAIN_SNAP_ZOOM` of `wheel_target` is re-aimed there), the pointer
/// (sheet px) that centres it on the detent's Main View, and whether that
/// pointer is on the canvas the docks leave (`left`: their shown left edge).
fn centred_landing(detent: &Detent, view: (f32, f32, f32), landing: f32, wheel_target: Option<f32>, left: f32)
    -> (f32, Option<graffitty_scene_core::glam::Vec2>, bool)
{
    use graffitty_scene_core::main_detent::WHEEL_MAIN_SNAP_ZOOM;
    let lands = wheel_target.filter(|target| (landing - target).abs() <= WHEEL_MAIN_SNAP_ZOOM).unwrap_or(landing);
    let at = detent.anchor(view, lands);
    let inside = at.is_some_and(|at| {
        (left + SNAP_EDGE..=detent.viewport.x - SNAP_EDGE).contains(&at.x)
            && (SNAP_EDGE..=detent.viewport.y - SNAP_EDGE).contains(&at.y)
    });
    (lands, at, inside)
}

/// The centred phases' start, steered by the actual fits: from Main View now
/// (`view`, docks shown) zoomed out about the workspace's centre to `start`,
/// whose input (`notches` wheel notches, or the trackpad onto Main's zoom)
/// lands within the detent's zoom band by `SNAP_MARGIN`, the wheel never
/// re-aimed short of it, pointed on the canvas. Of those, the nearest
/// `SNAP_START_ZOOM` of Main View's zoom. (start, notches, landing).
/// `centred`: the start is instead already centred on the detent's Main
/// View (`Detent::centred`), so its input zooms about the window's centre.
fn snap_steer(detent: &Detent, view: (f32, f32, f32), wheel_target: f32, left: f32, wheel: bool, centred: bool)
    -> Option<(f32, u32, f32)>
{
    use graffitty_scene_core::main_detent::{DETENT_ZOOM_BAND, WHEEL_MAIN_SNAP_ZOOM, WHEEL_ZOOM_STEP};
    let (main, target) = (view.0, detent.main.0);
    let half = detent.viewport * 0.5;
    let off = |zoom: f32| zoom < main && main - zoom > DETENT_ZOOM_BAND[1] && (zoom - target).abs() > DETENT_ZOOM_BAND[1];
    let at_start = |start: f32| if centred { detent.centred(start) } else { Detent::zoomed(view, start, half) };
    let reach = DETENT_ZOOM_BAND[0] - SNAP_MARGIN;
    let mut candidates = Vec::new();
    if wheel {
        for notches in 1..=SNAP_NOTCHES_MAX {
            let grow = WHEEL_ZOOM_STEP.powi(notches as i32);
            for step in 0..=8 {
                let landing = target - reach + 2. * reach * step as f32 / 8.;
                let start = landing / grow;
                // No notch before the last comes within the wheel's re-aim.
                let early = (1..notches).any(|k| (start * WHEEL_ZOOM_STEP.powi(k as i32) - wheel_target).abs() <= WHEEL_MAIN_SNAP_ZOOM + 0.01);
                let (lands, _, inside) = centred_landing(detent, at_start(start), landing, Some(wheel_target), left);
                if off(start) && !early && (lands - target).abs() <= reach && inside {
                    candidates.push((start, notches, landing));
                }
            }
        }
    } else {
        for step in 0..120 {
            let start = main - DETENT_ZOOM_BAND[1] - 0.001 - 0.005 * step as f32;
            let (_, _, inside) = centred_landing(detent, at_start(start), target, None, left);
            if start > 0.1 && off(start) && start < target - DETENT_ZOOM_BAND[1] && inside {
                candidates.push((start, 0, target));
            }
        }
    }
    candidates.into_iter().min_by(|a, b| (a.0 / main - SNAP_START_ZOOM).abs().total_cmp(&(b.0 / main - SNAP_START_ZOOM).abs()))
}

/// The centred phases' input on the slide's frame 2, from the view shown:
/// the wheel's notches or the trackpad's steps (`pad_plan`), the pointer
/// that lands it centred on the detent's Main View, and the plan.
fn centred_plan(ui: &crate::Desktop, win: &Window, wheel: bool, notches: u32)
    -> (Vec<Option<(TouchPhase, f32)>>, Point<Pixels>, Value)
{
    use graffitty_scene_core::main_detent::{DETENT_ZOOM_BAND, WHEEL_ZOOM_STEP};
    let size = win.viewport_size();
    let centre = point(size.width / 2., size.height / 2.);
    let Some(area) = ui.tab.and_then(|tab| ui.tab_area(tab)) else {
        return (Vec::new(), centre, json!({ "error": "no tab area" }));
    };
    let detent = Detent::new(ui, win, ui.docks.hidden);
    let view = ui.sheet_projection(win, area);
    let wheel_target = ui.resting_fit_projection(win, area, crate::framing::FrameMode::Main).0;
    let target = detent.main.0;
    let (inputs, landing, mut plan) = if wheel {
        let landing = view.0 * WHEEL_ZOOM_STEP.powi(notches as i32);
        (vec![None; notches as usize], landing,
         json!({ "input": "wheel", "notches": notches, "band": DETENT_ZOOM_BAND[0] }))
    } else {
        let (steps, plan) = pad_plan(view.0, target);
        (steps.into_iter().map(Some).collect(), target, plan)
    };
    let left = shown_dock_insets(ui, win)[0];
    let (lands, at, inside) = centred_landing(&detent, view, landing, wheel.then_some(wheel_target), left);
    let anchor = at.unwrap_or(detent.viewport * 0.5);
    let pointer = point(px(anchor.x), px(anchor.y + ui.tab_bar_height()));
    let landed = Detent::zoomed(view, lands, anchor);
    let gap = detent.centre(landed).distance(detent.centre(detent.main));
    let device = win.scale_factor();
    plan["zoom"] = view.0.into();
    plan["target"] = target.into();
    plan["wheel_target"] = wheel_target.into();
    plan["landing"] = lands.into();
    plan["landing_area"] = json!(detent.landing);
    plan["pointer"] = json!([f32::from(pointer.x), f32::from(pointer.y)]);
    plan["anchor_device"] = json!([f32::from(pointer.x) * device, f32::from(pointer.y) * device]);
    plan["pointer_on_canvas"] = inside.into();
    plan["centre"] = json!({ "gap": gap, "band": detent.band() });
    if wheel {
        plan["in_band"] = ((lands - target).abs() <= DETENT_ZOOM_BAND[0]).into();
    }
    plan["sliding"] = ui.docks.slide.is_some().into();
    plan["slid"] = json!(slid(ui, win));
    plan["hidden"] = ui.docks.hidden.into();
    (inputs, pointer, plan)
}

/// The Cmd+trackpad scroll `nav-toggle-snap-pad` sends from `zoom` to
/// `target`: Started, then `PAD_APPROACH` Moved steps to just outside the
/// detent's zoom band, then one Moved step onto `target`, then Ended. Each
/// step zooms at once (`framing::scroll_zoom`), so the detent can snap on
/// the last Moved one.
fn pad_plan(zoom: f32, target: f32) -> (Vec<(TouchPhase, f32)>, Value) {
    use graffitty_scene_core::main_detent::DETENT_ZOOM_BAND;
    let factor = |touch_phase: TouchPhase, dy: f32| {
        let event = ScrollEvent { delta: ScrollDelta::Pixels(point(px(0.), px(dy))), touch_phase, ..Default::default() };
        crate::framing::scroll_zoom(&event).0
    };
    // Log zoom per pixel of a phased scroll, read off `scroll_zoom` itself.
    let per_px = factor(TouchPhase::Moved, 10.).ln() / 10.;
    let short = ((target - DETENT_ZOOM_BAND[0] - SNAP_MARGIN - 0.01) / zoom).ln();
    let total = (target / zoom).ln();
    let mut steps = vec![(TouchPhase::Started, 0.)];
    steps.extend(std::iter::repeat_n((TouchPhase::Moved, short / PAD_APPROACH as f32 / per_px), PAD_APPROACH));
    steps.push((TouchPhase::Moved, (total - short) / per_px));
    steps.push((TouchPhase::Ended, 0.));
    // Where each step leaves the zoom, by `scroll_zoom`, and where it enters the band.
    let mut at = zoom;
    let zooms: Vec<f32> = steps
        .iter()
        .map(|&(touch_phase, dy)| {
            at *= factor(touch_phase, dy);
            at
        })
        .collect();
    let enters = zooms.iter().position(|z| (z - target).abs() <= DETENT_ZOOM_BAND[0]);
    let plan = json!({ "input": "pad", "band": DETENT_ZOOM_BAND[0],
                       "steps": steps.iter().map(|(phase, dy)| json!({ "phase": format!("{phase:?}"), "dy": dy })).collect::<Vec<_>>(),
                       "zooms": zooms, "enters": enters, "in_band": enters == Some(PAD_APPROACH + 1), "notches": steps.len() });
    (steps, plan)
}

/// Log zoom per pixel of a phased Cmd+trackpad scroll, read off `scroll_zoom`.
fn pad_per_px() -> f32 {
    let event = ScrollEvent { delta: ScrollDelta::Pixels(point(px(0.), px(10.))), touch_phase: TouchPhase::Moved, ..Default::default() };
    crate::framing::scroll_zoom(&event).0.ln() / 10.
}

/// `nav-toggle-pad-early`'s scroll: Started, two Moved steps that zoom by
/// `EARLY_PAD_ZOOM` in all, Ended.
fn early_pad() -> (Vec<Option<(TouchPhase, f32)>>, Value) {
    let dy = EARLY_PAD_ZOOM.ln() / 2. / pad_per_px();
    let steps = [(TouchPhase::Started, 0.), (TouchPhase::Moved, dy), (TouchPhase::Moved, dy), (TouchPhase::Ended, 0.)];
    let plan = json!({ "input": "pad", "factor": EARLY_PAD_ZOOM, "notches": steps.len(),
                       "steps": steps.iter().map(|(phase, dy)| json!({ "phase": format!("{phase:?}"), "dy": dy })).collect::<Vec<_>>() });
    (steps.into_iter().map(Some).collect(), plan)
}

/// Sends `steps` at `at`, a wheel notch for each None, one after another,
/// each as dispatched: whether a handler took it, and the state after it.
fn send_steps(handle: WindowHandle<crate::Desktop>, cx: &mut AsyncApp, steps: Vec<Option<(TouchPhase, f32)>>, at: Point<Pixels>)
    -> Vec<Value>
{
    let mut sent = Vec::new();
    for step in steps {
        let result = cx
            .update_window(handle.into(), |_, win, cx| {
                let input = step.map_or_else(|| snap_notch(at), |step| pad_event(at, step));
                win.dispatch_event(input, cx)
            })
            .unwrap();
        let after = handle
            .update(cx, |ui, win, _| {
                let scale = ui.tab.and_then(|tab| ui.tab_area(tab)).map(|area| ui.sheet_projection(win, area).0);
                json!({ "propagate": result.propagate, "wheel_active": ui.wheel.active(),
                        "frames_main": ui.frames_main(), "scale": scale,
                        "sliding": ui.docks.slide.is_some(), "slid": slid(ui, win),
                        "detent": detent_view(ui, win) })
            })
            .unwrap();
        sent.push(after);
    }
    sent
}

/// The zoom `nav-toggle-snap` starts from, and its notches: zoomed out of
/// `main` (Main View now, docks shown), so that `notches` whole wheel
/// notches land within Main's snap distance of `target` (Main View once
/// Cmd+B hid the docks) by `SNAP_MARGIN`, the notch before short of it, and
/// off both Mains' held detent. Of those, the nearest `SNAP_START_ZOOM` of
/// `main`. None if no count up to `SNAP_NOTCHES_MAX` does.
fn snap_start(main: f32, target: f32) -> Option<(f32, u32)> {
    use graffitty_scene_core::main_detent::{DETENT_ZOOM_BAND, WHEEL_MAIN_SNAP_ZOOM, WHEEL_ZOOM_STEP};
    let off = |zoom: f32, of: f32| (zoom - of).abs() > DETENT_ZOOM_BAND[1];
    let reach = WHEEL_MAIN_SNAP_ZOOM - SNAP_MARGIN;
    (1..=SNAP_NOTCHES_MAX)
        .filter_map(|notches| {
            let grow = WHEEL_ZOOM_STEP.powi(notches as i32);
            let start = (main * SNAP_START_ZOOM).clamp((target - reach) / grow, (target + reach) / grow);
            let short = target - start * grow / WHEEL_ZOOM_STEP > WHEEL_MAIN_SNAP_ZOOM;
            (start < main && off(start, main) && off(start, target) && (notches == 1 || short)).then_some((start, notches))
        })
        .min_by(|a, b| (a.0 / main - SNAP_START_ZOOM).abs().total_cmp(&(b.0 / main - SNAP_START_ZOOM).abs()))
}

/// How many zoom-in notches land within Main View's snap distance
/// (`WheelZoomAccumulator::queue`), from the zoom shown toward Main's zoom
/// where the wheel would land it now (`wheel_zoom`), and the numbers behind it.
fn snap_plan(ui: &crate::Desktop, win: &Window) -> (u32, Value) {
    use graffitty_scene_core::main_detent::{WHEEL_MAIN_SNAP_ZOOM, WHEEL_ZOOM_STEP};
    let Some(area) = ui.tab.and_then(|tab| ui.tab_area(tab)) else {
        return (1, json!({ "notches": 1, "error": "no tab area" }));
    };
    let zoom = ui.sheet_projection(win, area).0;
    let target = ui.resting_fit_projection(win, area, crate::framing::FrameMode::Main).0;
    let landing = |notches: u32| zoom * WHEEL_ZOOM_STEP.powi(notches as i32);
    let notches = (1..=SNAP_NOTCHES_MAX)
        .find(|&n| (landing(n) - target).abs() <= WHEEL_MAIN_SNAP_ZOOM)
        .unwrap_or_else(|| ((target / zoom).ln() / WHEEL_ZOOM_STEP.ln()).round().clamp(1., SNAP_NOTCHES_MAX as f32) as u32);
    let plan = json!({ "input": "wheel", "notches": notches, "zoom": zoom, "target": target, "landing": landing(notches),
                       "band": WHEEL_MAIN_SNAP_ZOOM, "in_band": (landing(notches) - target).abs() <= WHEEL_MAIN_SNAP_ZOOM,
                       "sliding": ui.docks.slide.is_some(), "slid": slid(ui, win), "hidden": ui.docks.hidden });
    (notches, plan)
}

/// Whether the pane or the view moved between two recorded rows.
fn moved(before: &Value, after: &Value) -> bool {
    ["pane", "projection"].iter().any(|key| match (before[key].as_array(), after[key].as_array()) {
        (Some(a), Some(b)) => a.len() != b.len()
            || a.iter().zip(b).any(|(a, b)| (a.as_f64().unwrap_or(0.) - b.as_f64().unwrap_or(0.)).abs() > 0.25),
        (a, b) => a.is_some() != b.is_some(),
    })
}

/// A phased trackpad scroll at the window's centre.
fn burst_event(win: &Window, index: usize, six: bool) -> PlatformInput {
    let size = win.viewport_size();
    let (touch_phase, dy) = if six {
        (if index == 0 { TouchPhase::Started } else { TouchPhase::Moved }, -50.)
    } else {
        BURST[index]
    };
    PlatformInput::Scroll(ScrollEvent {
        position: point(size.width / 2., size.height / 2.),
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        modifiers: Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() },
        touch_phase,
        source: ScrollSource::Pointer,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Wait,
    /// Frames before phase `.0`; the last one is recorded as frame 0.
    Settle(usize, u32),
    /// Phase `.0`, frame `.1` (the toggle runs on frame 1), quiet frames `.2`,
    /// Cmd+B presses so far `.3`.
    Toggle(usize, u32, u32, u32),
    /// `Gesture::Fold`: phase `.0`, frames `.1` since the sidebar began to
    /// unfold; frame 0 is recorded once its slide ends.
    Fold(usize, u32),
    Done,
}

/// The phases this run makes: every one, or the first
/// `GRAFFITTY_TEST_DOCK_TOGGLE_PHASES` (tests/gpui/dock_toggle_probe.py --tui).
fn phase_count() -> usize {
    std::env::var("GRAFFITTY_TEST_DOCK_TOGGLE_PHASES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .map_or(PHASES.len(), |n| n.clamp(1, PHASES.len()))
}

/// Every pane `GRAFFITTY_TEST_PANES` asks for (1 unless set, as Beta's
/// single pane; 2 for the probe's split TUI case) has a frame and a rect.
pub(super) fn ready(ui: &crate::Desktop) -> bool {
    let panes = std::env::var("GRAFFITTY_TEST_PANES").ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(1);
    ui.subscribed.len() == panes
        && ui.subscribed.iter().all(|id| {
            ui.frames.contains_key(&id.0) && ui.pane_rects.contains_key(&pane_id::address(id.0))
        })
}

/// The sidebar the docks hold (left or right) and its shown reservation.
fn sidebar(ui: &crate::Desktop, win: &Window) -> (usize, [f32; 4]) {
    let size = win.viewport_size();
    let shown = ui.docks.shown_insets(f32::from(size.width), f32::from(size.height) - ui.chrome_height());
    (usize::from(shown[1] > shown[0]), shown)
}

/// The share of the sidebar's travel the edge has covered, while it moves.
fn slid(ui: &crate::Desktop, win: &Window) -> Option<f32> {
    let (side, shown) = sidebar(ui, win);
    let SlideStart::At(insets) = ui.docks.slide.as_ref()?.current() else { return None };
    (shown[side] > 0.).then(|| 1. - insets[side] / shown[side])
}

/// The docks' slide has not moved yet and this window's area edit still
/// waits for the server's `layout_applied`.
fn early(ui: &crate::Desktop, win: &Window) -> bool {
    ui.main_size.layout.is_some()
        && ui.docks.slide.as_ref().is_some_and(|slide| match slide.current() {
            SlideStart::At(_) => slid(ui, win).is_some_and(|share| share <= 0.),
            _ => true,
        })
}

pub(super) fn busy(ui: &crate::Desktop) -> bool {
    ui.docks.slide.is_some()
        || ui.docks.freeze.is_some()
        || ui.main_size.layout.is_some()
        || ui.wheel.active()
}

/// The state behind this frame. `pane` is the live projection of the pane in
/// device pixels, before any dock stretch or held image.
/// Adds what the image of the row just recorded showed, read right after
/// its draw (`drawn`): the row itself is read before the draw, and GPUI may
/// render on its own between bench frames, so the next row can be later
/// than this image. Rows that already have it were not drawn just now.
fn note_drawn(handle: WindowHandle<crate::Desktop>, cx: &mut AsyncApp, frames: &mut [Value], toggled: Option<Instant>) {
    let Some(row) = frames.last_mut().filter(|row| row.get("drawn").is_none()) else { return };
    let shown = handle.update(cx, |ui, win, _| state(ui, win, toggled)).unwrap();
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    if world_typing_run() {
        row["scenery_camera"] = handle.update(cx, |ui, _, _| {
            json!(ui.preview.as_ref().and_then(|p| p.borrow().scenery_camera())
                .map(super::world_flight::wall_json))
        }).unwrap();
    }
    row["drawn"] = json!({ "panes": shown["panes"], "held_panes": shown["held_panes"], "wall": shown["wall"],
                           "area": shown["area"], "server_area": shown["server_area"], "size_owner": shown["size_owner"],
                           "projection": shown["projection"], "offer_pending": shown["offer_pending"],
                           "offer_ticket": shown["offer_ticket"], "fit": shown["fit"],
                           "typing_camera": shown["typing_camera"] });
}

pub(super) fn state(ui: &crate::Desktop, win: &Window, toggled: Option<Instant>) -> Value {
    let size = win.viewport_size();
    let (width, height) = (f32::from(size.width), f32::from(size.height) - ui.chrome_height());
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    let projection = area.map(|area| ui.sheet_projection(win, area));
    let device = win.scale_factor();
    // Main View's projection where it rests for the docks' target, as a
    // wheel notch lands on it now (`wheel_zoom`), and the pane there.
    let main_fit = area.map(|area| ui.resting_fit_projection(win, area, crate::framing::FrameMode::Main));
    let place = |(scale, ox, oy): (f32, f32, f32)| {
        ui.subscribed.first().zip(area).map(|(id, area)| {
            let key = pane_id::address(id.0);
            let ([x, y, w, h], _) = ui.displayed_pose(&key, ui.pane_rects[&key], area);
            [ox + (x - area[0]) * scale, ui.tab_bar_height() + oy + (y - area[1]) * scale, w * scale, h * scale]
                .map(|p| p * device)
        })
    };
    let pane = projection.and_then(place);
    let main_pane = main_fit.and_then(place);
    // Every pane as `pane` shows the first: the split TUI case judges each.
    let panes: serde_json::Map<String, Value> = projection
        .zip(area)
        .map(|((scale, ox, oy), area)| {
            ui.subscribed
                .iter()
                .filter_map(|id| {
                    let key = pane_id::address(id.0);
                    let ([x, y, w, h], _) = ui.displayed_pose(&key, *ui.pane_rects.get(&key)?, area);
                    let rect = [ox + (x - area[0]) * scale, ui.tab_bar_height() + oy + (y - area[1]) * scale, w * scale, h * scale]
                        .map(|p| p * device);
                    Some((key, json!(rect)))
                })
                .collect()
        })
        .unwrap_or_default();
    let slide = ui.docks.slide.as_ref().map(|slide| match slide.current() {
        SlideStart::At(insets) => json!(insets),
        start => json!(format!("{start:?}")),
    });
    json!({
        "ms": toggled.map(|at| at.elapsed().as_secs_f64() * 1000.),
        "hidden": ui.docks.hidden,
        "frames_main": ui.frames_main(),
        "slide": slide,
        "holding": ui.docks.slide.as_ref().is_some_and(|slide| slide.holding()),
        "freeze": ui.docks.freeze.as_ref().map(|freeze| freeze.taken()),
        "layout_pending": ui.main_size.layout.is_some(),
        "fit_motion": ui.fit_motion.is_some(),
        "insets": ui.docks.insets(width, height),
        "shown_insets": ui.docks.shown_insets(width, height),
        "area": area,
        "projection": projection.map(|(scale, ox, oy)| [scale, ox, oy]),
        "pane": pane,
        "panes": panes,
        // Panes drawing the content kept as the slide began (`HeldPanes`).
        "held_panes": ui.held_panes.showing().map(|id| format!("t{id}")).collect::<Vec<_>>(),
        // Seconds since the Unix epoch, as the TUI fixture logs its repaints.
        "wall": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0., |t| t.as_secs_f64()),
        "main_fit": main_fit.map(|(scale, ox, oy)| [scale, ox, oy]),
        "main_pane": main_pane,
        "wheel_active": ui.wheel.active(),
        // The tab's area as the server last reported it, and whether this
        // window lays out its own (`MainSize::driven`).
        "server_area": ui.tab.and_then(|tab| ui.state.tabs.get(&tab)).map(|tab| tab.area),
        "driven": ui.main_size.driven.is_some(),
        // This window's area offer awaits the server's reply.
        "offer_pending": ui.main_size.ticket.is_some(),
        // That offer's request id: each offer has its own.
        "offer_ticket": ui.main_size.ticket,
        // The fit running: held for its claim's reflow, and the time it samples.
        "fit": ui.fit_motion.as_ref().map(|fit| json!({ "held": fit.is_held(), "seconds": fit.sampled_seconds() })),
        // Who sizes the tab's Main area, as the server reported it to this
        // window: "self", "other" (this window letterboxes it) or "none".
        "size_owner": ui.tab.map(|tab| match ui.main_size.size_owner(tab) {
            crate::framing::SizeOwner::SelfOwned => "self",
            crate::framing::SizeOwner::Other => "other",
            crate::framing::SizeOwner::None => "none",
        }),
        // The `TYPING_FX` this window still applies.
        "typing_fx": TYPING_FX.iter().filter(|name| ui.effect_allows(name)).collect::<Vec<_>>(),
        // flat-3d's saddle bend now, radians: the wall warps the drawn
        // content without moving `pane`.
        "curvature": ui.flat_curvature(),
        // `--panel-open`: Agents as the docks hold it.
        "panel": if panel_open_run() { agents_state(ui) } else { Value::Null },
        // `--typing`: the typing camera relative to Main View.
        "typing_camera": if typing_run() { typing_camera(ui, win) } else { Value::Null },
        // Each pane's PTY grid, [columns, rows], as its last frame from the server.
        "grids": ui.subscribed.iter().filter_map(|id| {
            ui.frames.get(&id.0).map(|frame| (pane_id::address(id.0), json!([frame.columns, frame.rows])))
        }).collect::<serde_json::Map<String, Value>>(),
        "device": device,
    })
}

/// Writes `dock-toggle.json` with every frame so far; `error` says why the
/// probe stopped early. Saved at each stage change, so a crash keeps the rows.
fn save(dir: &std::path::Path, frames: &[Value], error: Option<&str>) {
    let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
    let phases: Vec<Value> = run_phases()
        .iter()
        .map(|p| {
            let gesture = p.gesture.label();
            json!({ "name": p.name, "wide": p.wide, "zoomed": p.zoomed, "reverse": p.reverse, "hidden": p.hidden,
                    "gesture": gesture })
        })
        .collect();
    let burst: Vec<Value> = BURST.iter().map(|(phase, dy)| json!({ "phase": format!("{phase:?}"), "dy": dy })).collect();
    let record = json!({ "renderer": renderer, "phases": phases, "burst": burst, "frames": frames, "error": error });
    std::fs::write(dir.join("dock-toggle.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

/// Sends `BURST[events]` to the window, each as dispatched: what the frame on
/// screen held, the state before it (`early`), whether it was kept for a held
/// frame, and the zoom after it.
fn send_burst(handle: WindowHandle<crate::Desktop>, cx: &mut AsyncApp, events: std::ops::Range<usize>, six: bool) -> Vec<Value> {
    // Zooms this window keeps for the tab shown, or still replays.
    let pending = |ui: &crate::Desktop, win: &Window| ui.held_zooms.pending_count(win.window_handle().window_id(), ui.tab);
    let mut sent = Vec::new();
    for index in events {
        let before = handle
            .update(cx, |ui, win, _| {
                let slide = ui.docks.slide.as_ref();
                let state = json!({ "layout_pending": ui.main_size.layout.is_some(), "slid": slid(ui, win),
                                    "sliding": slide.is_some(), "early": early(ui, win) });
                (slide.is_some_and(|slide| slide.holding()), ui.docks.freeze.as_ref().map(|f| f.taken()), pending(ui, win), state)
            })
            .unwrap();
        let result = cx
            .update_window(handle.into(), |_, win, cx| {
                let input = burst_event(win, index, six);
                win.dispatch_event(input, cx)
            })
            .unwrap();
        let after = handle
            .update(cx, |ui, win, _| {
                let scale = ui.tab.and_then(|tab| ui.tab_area(tab)).map(|area| ui.sheet_projection(win, area).0);
                json!({ "event": index, "propagate": result.propagate, "holding": before.0, "freeze": before.1,
                        "deferred": pending(ui, win) > before.2, "kept": pending(ui, win), "before": before.3,
                        "frames_main": ui.frames_main(), "scale": scale })
            })
            .unwrap();
        sent.push(after);
    }
    sent
}

/// The run stops as stalled when its stage (phase, frame) stays the same
/// this long: a frame that never draws or a server that never answers.
const STALL_LIMIT: Duration = Duration::from_secs(25);
/// The whole run stops by then, before `dock_toggle_probe.py`'s 240 s cap,
/// so the record is saved with the reason.
const RUN_LIMIT: Duration = Duration::from_secs(225);

/// This run's `RUN_LIMIT`: `--typing` waits on the camera's clock, so its
/// wall time grows with slow frames (`TYPING_RUN_LIMIT`).
fn run_limit() -> Duration {
    if typing_run() { TYPING_RUN_LIMIT } else { RUN_LIMIT }
}

pub(crate) fn run_dock_toggle(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    cx.spawn(async move |cx| {
        // A probe launched behind other apps is App Napped: its 16 ms timer
        // then fires about every 125 ms, and a slide lands in one or two
        // frames. Held until this task ends, however the loop exits.
        let _awake = cx.background_executor().prevent_app_nap("dock toggle probe sampling");
        let started = Instant::now();
        let typing_pixels = typing_fixed_step()
            && std::env::var_os("GRAFFITTY_TEST_TYPING_PIXELS").is_some();
        let mut stage = Stage::Wait;
        // The last time `stage` changed.
        let mut progressed = Instant::now();
        let mut last_stage = stage;
        let mut toggled = None;
        let mut frames: Vec<Value> = Vec::new();
        let mut error: Option<String> = None;
        // The frame whose draw follows this phase's zoom gesture.
        let mut gestured: Option<u32> = None;
        // `BURST` events sent so far this phase.
        let mut burst_sent = 0usize;
        // Rows recorded this phase with the edge part-way: a reversal waits for one.
        let mut moving_rows = 0u32;
        // `BurstEarly`: events to send once this frame has drawn.
        let mut after_draw = 0..0;
        // Snap phases: the inputs to send before this frame draws, where, and why.
        let mut snap: Option<(Vec<Option<(TouchPhase, f32)>>, Point<Pixels>, Value)> = None;
        // Centred snap phases: Cmd+B round trips made to lay the area out for the docks shown.
        let mut reflows = 0u32;
        // `Snap`: the start `snap_start` chose, for the first row.
        let mut steered: Option<Value> = None;
        // Snap phases: the notches `snap_steer` (or `snap_start`) chose.
        let mut snap_notches = 0u32;
        // `SnapLeave`: the steps to send once the snap's frame has drawn, where.
        let mut leave: Option<(Vec<Option<(TouchPhase, f32)>>, Point<Pixels>)> = None;
        // `RemoteClaimAccepted`: when the owner was told to go quiet.
        let mut quiet_since: Option<Instant> = None;
        // Typing phases: when this phase began waiting for the camera to
        // rest; that wait's frames (count, longer than the camera's 50 ms
        // step, the longest in ms, the last); when its key went out.
        let mut rest_since: Option<Instant> = None;
        let mut rest_frames = (0u32, 0u32, 0f64, None::<Instant>);
        // The camera's clock at the last settle frame that advanced it, and
        // the settle frames since.
        let mut rest_clock = (0f64, 0u32);
        // `--typing-navigated`: this phase's notches so far.
        let mut nav_notches = 0u32;
        // `--typing-fixed-step`: when the last typing frame drew, or its key went out.
        let mut paced_from: Option<Instant> = None;
        let mut typed_at: Option<Instant> = None;
        let mut typing_clock = TypingClock::default();
        let mut idle_draws = 0u32;
        // `--fit-pan`: the frame Fit to Main View went out on; when the owner
        // was told to go quiet; the frame the return to Main View went out on.
        let mut fit_frame: Option<u32> = None;
        let mut fit_quiet: Option<Instant> = None;
        let mut fit_return: Option<u32> = None;
        // `TypingFresh`: the frame its fresh key went out on; Cmd+B's frame,
        // whether a later frame showed the slide, and the frames since that
        // were not busy.
        let mut fresh_at: Option<u32> = None;
        let mut fresh_press: Option<u32> = None;
        let mut fresh_slid = false;
        let mut fresh_settled = 0u32;
        // `--panel-open`: the settle's step (0 Agents docked then closed, 1
        // the docks hidden, 2 zoomed out, 3 settled), and Agents' side before
        // it closed.
        let mut panel_step = 0u32;
        let mut panel_side: Option<usize> = None;
        loop {
            let mut inject = false;
            // `--typing-navigated`'s notch, sent before this frame draws.
            let mut nav_now = false;
            let mut burst_now = 0..0;
            let mut six = false;
            // A remote phase's key press, sent before this frame draws.
            let mut key_now = false;
            // `RemotePan`'s drag, sent before this frame draws.
            let mut pan_now = false;
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let current = stage;
            if current != last_stage {
                last_stage = current;
                progressed = Instant::now();
            }
            // The update below then returns `Stage::Done`.
            if progressed.elapsed() >= STALL_LIMIT {
                error = Some(format!("stalled at {current:?}: no progress for {} s", STALL_LIMIT.as_secs()));
            } else if started.elapsed() >= run_limit() {
                error = Some(format!("out of time at {current:?}: {} s in all", run_limit().as_secs()));
            }
            stage = handle
                .update(cx, |ui, win, cx| {
                    if error.is_some() {
                        return Stage::Done;
                    }
                    if !ready(ui) || (current == Stage::Wait && !remote_ready(ui)) {
                        return current;
                    }
                    // Streaming geometry can change the backdrop independently
                    // of typing. Wait for the same readiness as world flights.
                    if typing_pixels && current == Stage::Wait && !super::graph_tab_push::scenery_ready(ui) {
                        return current;
                    }
                    if pin_resources(ui) {
                        cx.notify();
                    }
                    // Read before `record` borrows `frames`.
                    let still = drawn_still(&frames);
                    let mut record = |phase: usize,
                                      frame: u32,
                                      presses: u32,
                                      gestured: Option<u32>,
                                      toggled: Option<Instant>,
                                      ui: &crate::Desktop,
                                      win: &Window,
                                      cx: &mut Context<crate::Desktop>| {
                        let name = format!("{}-{frame:03}", run_phases()[phase].name);
                        let mut entry = state(ui, win, toggled);
                        entry["phase"] = run_phases()[phase].name.into();
                        entry["frame"] = frame.into();
                        entry["presses"] = presses.into();
                        entry["gesture_at"] = gestured.into();
                        // Keep readback out of timing runs. The optional first
                        // control shows scenery before, during and after one key.
                        let capture_key = phase == 0 && typing_pixels;
                        if capture_key {
                            entry["world"] = ui.world.path().into();
                            entry["scenery_ready"] = super::graph_tab_push::scenery_ready(ui).into();
                        }
                        if !run_phases()[phase].gesture.typing() || capture_key {
                            entry["image"] = format!("{name}.png").into();
                            cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{name}.png")));
                        }
                        frames.push(entry);
                    };
                    match current {
                        Stage::Wait => {
                            let size = win.viewport_size();
                            let height = f32::from(size.height) - ui.chrome_height();
                            if ui.docks.shown_insets(f32::from(size.width), height) == [0.; 4] {
                                ui.show_sessions(cx);
                            }
                            if ui.docks.hidden {
                                ui.toggle_docks(cx);
                            }
                            Stage::Settle(0, 0)
                        }
                        Stage::Settle(index, n) => {
                            let phase = &run_phases()[index];
                            if phase.gesture.remote() {
                                // Back to Main View without Fit to Main View's claim,
                                // then Cmd+B to show the docks.
                                if n == 0 && !ui.frames_main() {
                                    if let Err(problem) = ui.fit_view(crate::framing::FrameMode::Main) {
                                        error = Some(format!("{}: Main View: {problem}", phase.name));
                                        return Stage::Done;
                                    }
                                }
                                if n > 0 && ui.docks.hidden != phase.hidden && ui.frames_main() && !busy(ui) {
                                    ui.toggle_docks(cx);
                                    return Stage::Settle(index, 1);
                                }
                                if phase.gesture == Gesture::RemoteClaimAccepted {
                                    let quiet = quiet_since.get_or_insert_with(|| {
                                        let _ = std::fs::write(dir.join(REMOTE_QUIET_FILE), b"");
                                        Instant::now()
                                    });
                                    if quiet.elapsed() < REMOTE_QUIET {
                                        return Stage::Settle(index, n + 1);
                                    }
                                }
                            } else if phase.gesture.fit() {
                                // Only another owner makes every offer this window
                                // sends a claim (`Follow::observe`).
                                if !remote_owner() {
                                    error = Some(format!("{}: --fit-pan needs --remote-owner", phase.name));
                                    return Stage::Done;
                                }
                                // Back to Main View without Fit to Main View's claim,
                                // the docks shown, then zoomed out about the centre.
                                if n == 0 && !ui.frames_main() {
                                    if let Err(problem) = ui.fit_view(crate::framing::FrameMode::Main) {
                                        error = Some(format!("{}: Main View: {problem}", phase.name));
                                        return Stage::Done;
                                    }
                                }
                                if n > 0 && ui.docks.hidden != phase.hidden && ui.frames_main() && !busy(ui) {
                                    ui.toggle_docks(cx);
                                    return Stage::Settle(index, 1);
                                }
                                if n > 0 && ui.docks.hidden == phase.hidden && ui.frames_main() && !busy(ui)
                                    && ui.fit_motion.is_none()
                                {
                                    let size = win.viewport_size();
                                    ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                                    return Stage::Settle(index, 1);
                                }
                                // No offer of this window's in flight as the phase starts.
                                if ui.main_size.ticket.is_some() {
                                    return Stage::Settle(index, n + 1);
                                }
                            } else if phase.gesture.panel() {
                                // Main View without a claim, the docks shown; Agents
                                // docked, then (not for the control) closed by its own
                                // menu action; Cmd+B hides the docks; zoomed out for a
                                // zoomed phase.
                                use graffitty_client_config::bindings::Action;
                                if n == 0 {
                                    panel_step = 0;
                                    if !ui.frames_main()
                                        && let Err(problem) = ui.fit_view(crate::framing::FrameMode::Main)
                                    {
                                        error = Some(format!("{}: Main View: {problem}", phase.name));
                                        return Stage::Done;
                                    }
                                }
                                if n > 0 && panel_step < 3 && !busy(ui) && ui.fit_motion.is_none() {
                                    match panel_step {
                                        0 if ui.docks.hidden => ui.toggle_docks(cx),
                                        0 if ui.docks.side_of(AGENTS).is_none() => {
                                            if ui.docks.panel_open(AGENTS) {
                                                error = Some(format!("{}: Agents floats; this needs a docked panel", phase.name));
                                                return Stage::Done;
                                            }
                                            if let Err(problem) = ui.perform(Action::Agents, cx) {
                                                error = Some(format!("{}: Agents: {problem}", phase.name));
                                                return Stage::Done;
                                            }
                                            if ui.docks.side_of(AGENTS).is_none() {
                                                error = Some(format!("{}: Agents did not dock: {}", phase.name, agents_state(ui)));
                                                return Stage::Done;
                                            }
                                        }
                                        0 if phase.gesture == Gesture::PanelControl => panel_step = 1,
                                        0 => {
                                            panel_side = ui.docks.side_of(AGENTS);
                                            if let Err(problem) = ui.perform(Action::Agents, cx) {
                                                error = Some(format!("{}: Agents: {problem}", phase.name));
                                                return Stage::Done;
                                            }
                                            if ui.docks.panel_open(AGENTS) {
                                                error = Some(format!("{}: Agents did not close: {}", phase.name, agents_state(ui)));
                                                return Stage::Done;
                                            }
                                            panel_step = 1;
                                        }
                                        1 => {
                                            ui.toggle_docks(cx);
                                            panel_step = 2;
                                        }
                                        _ if phase.zoomed && ui.frames_main() => {
                                            let size = win.viewport_size();
                                            ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                                        }
                                        _ => panel_step = 3,
                                    }
                                    return Stage::Settle(index, 1);
                                }
                                if panel_step < 3 {
                                    return Stage::Settle(index, n + 1);
                                }
                            } else if phase.gesture.typing() {
                                // Main View, the docks as the phase starts, then the
                                // typing camera at rest.
                                if n == 0 {
                                    rest_since = Some(Instant::now());
                                    rest_frames = (0, 0, 0., None);
                                    rest_clock = (ui.adaptive.since_input(), 0);
                                    nav_notches = 0;
                                    if !ui.frames_main()
                                        && let Err(problem) = ui.fit_view(crate::framing::FrameMode::Main)
                                    {
                                        error = Some(format!("{}: Main View: {problem}", phase.name));
                                        return Stage::Done;
                                    }
                                }
                                if n > 0 && ui.docks.hidden != phase.hidden && ui.frames_main() && !busy(ui) {
                                    ui.toggle_docks(cx);
                                    return Stage::Settle(index, 1);
                                }
                                // `--typing-navigated`: then out of Main View by
                                // Cmd+wheel notches, each once the last has landed.
                                if typing_navigated() && n > 0 && ui.docks.hidden == phase.hidden {
                                    if ui.wheel.active() || busy(ui) {
                                        cx.notify();
                                        return Stage::Settle(index, n + 1);
                                    }
                                    if ui.frames_main() {
                                        if nav_notches >= TYPING_NAV_NOTCHES {
                                            error = Some(format!(
                                                "{}: still in Main View after {nav_notches} Cmd+wheel notches", phase.name));
                                            return Stage::Done;
                                        }
                                        nav_notches += 1;
                                        nav_now = true;
                                        return Stage::Settle(index, n + 1);
                                    }
                                }
                                // The camera's own rest: it resets itself once the core
                                // projection is at rest, typing is over and the lens is out.
                                if n > 0 && phase.gesture != Gesture::TypingFresh && !ui.adaptive.idle() {
                                    let now = Instant::now();
                                    if let Some(last) = rest_frames.3 {
                                        let ms = (now - last).as_secs_f64() * 1000.;
                                        rest_frames.1 += u32::from(ms > 50.);
                                        rest_frames.2 = rest_frames.2.max(ms);
                                    }
                                    rest_frames.0 += 1;
                                    rest_frames.3 = Some(now);
                                    let wall = rest_since.map_or(Duration::ZERO, |since| since.elapsed());
                                    let camera = ui.adaptive.since_input();
                                    rest_clock = if camera > rest_clock.0 { (camera, 0) } else { (rest_clock.0, rest_clock.1 + 1) };
                                    let why = if camera >= TYPING_SETTLE.as_secs_f64() {
                                        Some("is not at rest")
                                    } else if rest_clock.1 >= TYPING_STALL_FRAMES {
                                        Some("clock stopped")
                                    } else {
                                        None
                                    };
                                    if let Some(why) = why {
                                        error = Some(format!(
                                            "{}: the typing camera {why} {:.1} s from the key on its clock ({:.1} s wall \
                                             waiting, {} frames, {} over 50 ms, longest {:.0} ms): {}",
                                            phase.name, camera, wall.as_secs_f64(), rest_frames.0,
                                            rest_frames.1, rest_frames.2, typing_camera(ui, win)));
                                        return Stage::Done;
                                    }
                                    cx.notify();
                                    return Stage::Settle(index, n + 1);
                                }
                            } else if phase.gesture != Gesture::None {
                                // What Fit to Main View does, then Cmd+B to show the docks.
                                if n == 0 && !ui.frames_main() {
                                    if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx) {
                                        error = Some(format!("{}: Fit to Main View: {problem}", phase.name));
                                        return Stage::Done;
                                    }
                                }
                                if n > 0 && ui.docks.hidden != phase.hidden && ui.frames_main() && !busy(ui) {
                                    ui.toggle_docks(cx);
                                    return Stage::Settle(index, 1);
                                }
                                if n == 0 {
                                    reflows = 0;
                                }
                                // Centred: Main View on the area laid out for the docks
                                // as the phase starts (shown, or hidden); one Cmd+B
                                // round trip in Main View lays it out.
                                let area = ui.tab.and_then(|tab| ui.tab_area(tab));
                                let start_insets = if phase.hidden { [0.; 4] } else { shown_dock_insets(ui, win) };
                                let shown_area = dock_area(ui, win, start_insets);
                                let laid_out = area.is_some_and(|area| area.iter().zip(shown_area).all(|(a, b)| (a - b).abs() <= 0.5));
                                if phase.gesture.centred() && n > 0 && reflows == 0 && !laid_out && ui.docks.hidden == phase.hidden
                                    && ui.frames_main() && !busy(ui) && ui.fit_motion.is_none()
                                {
                                    reflows += 1;
                                    ui.toggle_docks(cx);
                                    return Stage::Settle(index, 1);
                                }
                                // Early phases: zoomed out about the centre, as the overview phases.
                                if phase.gesture.early() && n > 0 && ui.docks.hidden == phase.hidden
                                    && ui.frames_main() && !busy(ui) && ui.fit_motion.is_none()
                                {
                                    let size = win.viewport_size();
                                    ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                                    return Stage::Settle(index, 1);
                                }
                                // Then a little off Main View, as a pinch about the centre does.
                                if phase.gesture.snap() && n > 0 && ui.docks.hidden == phase.hidden
                                    && ui.frames_main() && !busy(ui) && ui.fit_motion.is_none()
                                    && let Some(area) = area
                                {
                                    // Steered by the actual fits: Main View now, and once Cmd+B hid the docks.
                                    let view = ui.sheet_projection(win, area);
                                    let main = view.0;
                                    let size = win.viewport_size();
                                    let mut at = point(size.width / 2., size.height / 2.);
                                    // The pan that centres a show phase's start (`Detent::centred`).
                                    let mut pan = None;
                                    let steer = if phase.gesture.centred() {
                                        // The detent and the wheel's re-aim (`wheel_zoom`) once Cmd+B
                                        // hid the docks, or showed them.
                                        let detent = Detent::new(ui, win, !phase.hidden);
                                        let wheel_target = ui
                                            .fit_projection_with_insets(win, area, crate::framing::FrameMode::Main, view_insets(ui, win, !phase.hidden))
                                            .0;
                                        let left = shown_dock_insets(ui, win)[0];
                                        let wheel = phase.gesture == Gesture::SnapWheel;
                                        let half = detent.viewport * 0.5;
                                        at = point(px(half.x), px(half.y + ui.tab_bar_height()));
                                        snap_steer(&detent, view, wheel_target, left, wheel, phase.hidden).map(|(start, notches, landing)| {
                                            let zoomed = Detent::zoomed(view, start, half);
                                            let begins = if phase.hidden {
                                                let centred = detent.centred(start);
                                                pan = Some((centred.1 - zoomed.1, centred.2 - zoomed.2));
                                                centred
                                            } else {
                                                zoomed
                                            };
                                            let (_, anchor, _) = centred_landing(&detent, begins, landing, wheel.then_some(wheel_target), left);
                                            (start, notches, json!({ "main": main, "target": detent.main.0, "wheel_target": wheel_target,
                                                                     "start": start, "notches": notches, "landing": landing,
                                                                     "anchor": anchor.map(|a| [a.x, a.y]), "area": area,
                                                                     "shown_area": shown_area, "laid_out": laid_out,
                                                                     "landing_area": detent.landing, "reflows": reflows,
                                                                     "pan": pan.map(|(x, y)| [x, y]) }))
                                        })
                                    } else {
                                        let target = ui.fit_projection_with_insets(win, area, crate::framing::FrameMode::Main, [0.; 4]).0;
                                        snap_start(main, target).map(|(start, notches)| {
                                            (start, notches, json!({ "main": main, "target": target, "start": start, "notches": notches }))
                                        })
                                    };
                                    let Some((start, notches, chosen)) = steer else {
                                        error = Some(format!("{}: no start from Main View {view:?} lands in its snap range", phase.name));
                                        return Stage::Done;
                                    };
                                    steered = Some(chosen);
                                    snap_notches = notches;
                                    ui.zoom_workspace(start / main, at, win, cx);
                                    // Then a drag pan centres it, as a right-drag does.
                                    if let Some((x, y)) = pan {
                                        ui.drag_pan(point(px(x), px(y)), win, cx);
                                    }
                                    return Stage::Settle(index, 1);
                                }
                            }
                            if n == 0 {
                                if phase.zoomed && phase.gesture == Gesture::None && ui.frames_main() {
                                    let size = win.viewport_size();
                                    ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                                }
                                // What a double-click on the sidebar's gap does. Not
                                // for `--panel-open`, which keeps the docks as laid out.
                                let (side, shown) = sidebar(ui, win);
                                if !phase.gesture.panel() && phase.wide != (shown[side] >= WIDE_MIN) {
                                    ui.fold_sidebar(side, win, cx);
                                }
                            }
                            if n < SETTLE_FRAMES || busy(ui) {
                                return Stage::Settle(index, n + 1);
                            }
                            let (side, shown) = sidebar(ui, win);
                            // `--typing-navigated` starts each typing phase out of Main View.
                            let zoomed = phase.zoomed || (phase.gesture.typing() && typing_navigated());
                            let problem = if ui.docks.hidden != phase.hidden {
                                Some(format!("starts with hidden = {}", ui.docks.hidden))
                            } else if !phase.gesture.panel() && phase.wide != (shown[side] >= WIDE_MIN) {
                                Some(format!("sidebar {side} is {} wide, wanted wide = {}", shown[side], phase.wide))
                            } else if phase.gesture == Gesture::PanelOpen && ui.docks.panel_open(AGENTS) {
                                Some(format!("Agents is open before its menu action: {}", agents_state(ui)))
                            } else if phase.gesture == Gesture::PanelControl && ui.docks.side_of(AGENTS).is_none() {
                                Some(format!("Agents is not docked for the control: {}", agents_state(ui)))
                            } else if zoomed == ui.frames_main() {
                                Some(format!("frames_main = {}", ui.frames_main()))
                            } else {
                                None
                            };
                            if let Some(problem) = problem {
                                error = Some(format!("{}: {problem}", phase.name));
                                return Stage::Done;
                            }
                            if phase.gesture == Gesture::Fold {
                                // What a double-click on the sidebar's gap does; Cmd+B follows.
                                ui.fold_sidebar(side, win, cx);
                                return Stage::Fold(index, 0);
                            }
                            toggled = None;
                            gestured = None;
                            typed_at = None;
                            fresh_at = None;
                            fresh_press = None;
                            fresh_slid = false;
                            fresh_settled = 0;
                            fit_frame = None;
                            fit_quiet = None;
                            fit_return = None;
                            burst_sent = 0;
                            moving_rows = 0;
                            record(index, 0, 0, gestured, toggled, ui, win, cx);
                            if let (Some(steer), Some(row)) = (steered.take(), frames.last_mut()) {
                                row["snap_start"] = steer;
                            }
                            if phase.gesture == Gesture::PanelOpen
                                && let Some(row) = frames.last_mut()
                            {
                                // Closed by its own menu action, from this side.
                                row["panel_closed_from"] = json!(panel_side);
                            }
                            Stage::Toggle(index, 1, 0, 0)
                        }
                        Stage::Fold(index, n) => {
                            let phase = &run_phases()[index];
                            if n >= PHASE_LIMIT {
                                error = Some(format!("{}: the sidebar still unfolds after {n} frames", phase.name));
                                return Stage::Done;
                            }
                            // Only the unfold's own motion is waited for, not the server.
                            if ui.docks.slide.is_some() || ui.wheel.active() {
                                return Stage::Fold(index, n + 1);
                            }
                            let (side, shown) = sidebar(ui, win);
                            if shown[side] < WIDE_MIN || ui.docks.hidden || !ui.frames_main() {
                                error = Some(format!("{}: after the unfold, sidebar {side} is {} wide, hidden = {}, frames_main = {}",
                                                     phase.name, shown[side], ui.docks.hidden, ui.frames_main()));
                                return Stage::Done;
                            }
                            toggled = None;
                            gestured = None;
                            burst_sent = 0;
                            moving_rows = 0;
                            record(index, 0, 0, gestured, toggled, ui, win, cx);
                            if let Some(row) = frames.last_mut() {
                                row["fold"] = json!({ "frames": n });
                            }
                            Stage::Toggle(index, 1, 0, 0)
                        }
                        Stage::Toggle(index, frame, quiet, mut presses) => {
                            let phase = &run_phases()[index];
                            if frame >= PHASE_LIMIT {
                                error = Some(format!("{} still moving after {frame} frames", phase.name));
                                return Stage::Done;
                            }
                            // What Cmd+B (ToggleSidePanels) does: once, or again
                            // mid-slide for a reversal.
                            let again = phase.reverse
                                && presses == 1
                                && moving_rows > 0
                                && slid(ui, win).is_some_and(|share| (REVERSE_FROM..1.).contains(&share));
                            if phase.gesture == Gesture::PanelOpen {
                                // The menu's Agents, in place of Cmd+B.
                                if frame == 1 && presses == 0 {
                                    if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::Agents, cx) {
                                        error = Some(format!("{}: Agents: {problem}", phase.name));
                                        return Stage::Done;
                                    }
                                    presses += 1;
                                    gestured = Some(frame);
                                }
                            } else if (frame == phase.gesture.press_frame() && !phase.gesture.at_rest()) || again {
                                ui.toggle_docks(cx);
                                presses += 1;
                            }
                            if frame == 1 && toggled.is_none() {
                                toggled = Some(Instant::now());
                            }
                            // `--typing`: the key on frame 1, sent once this row is
                            // read; with Cmd+B, `TYPING_LEAD_MS` after it on the typing clock.
                            let key_frame = if world_typing_run() { 40 } else { 1 };
                            if phase.gesture.typing() && gestured.is_none() && frame == key_frame {
                                gestured = Some(frame);
                                key_now = true;
                            }
                            if matches!(phase.gesture, Gesture::TypingToggle | Gesture::TypingFresh)
                                && presses == 0
                                && typed_at.is_some()
                                && typing_clock.ms().is_some_and(|ms| ms >= TYPING_LEAD_MS)
                            {
                                ui.toggle_docks(cx);
                                presses += 1;
                                if phase.gesture == Gesture::TypingFresh {
                                    fresh_press = Some(frame);
                                }
                            }
                            // `TypingFresh`: a fresh key once the slide has landed,
                            // sent once this row is read: on a frame after Cmd+B's,
                            // a slide seen, then `FRESH_QUIET` frames not busy
                            // (navlive2d200 sent it on Cmd+B's own frame, the
                            // phase's earlier quiet frames counted). Too late to type
                            // into the hold, the phase ends without it.
                            let mut fresh_note: Option<Value> = None;
                            if phase.gesture == Gesture::TypingFresh && fresh_at.is_none()
                                && fresh_press.is_some_and(|at| frame > at)
                            {
                                if busy(ui) {
                                    fresh_slid |= ui.docks.slide.is_some();
                                    fresh_settled = 0;
                                } else if fresh_slid {
                                    fresh_settled += 1;
                                }
                                let ms = typing_clock.ms();
                                if ms.is_some_and(|ms| ms > FRESH_BY_MS) {
                                    fresh_at = Some(frame);
                                    fresh_note = Some(json!({ "sent": false, "typing_ms": ms }));
                                } else if fresh_slid && fresh_settled >= FRESH_QUIET {
                                    fresh_at = Some(frame);
                                    fresh_note = Some(json!({ "sent": true, "typing_ms": ms }));
                                    key_now = true;
                                }
                            }
                            // `--fit-pan`: Fit to Main View on frame 2, the docks still
                            // sliding, then the pan once the fit runs; noted on this row.
                            let mut fit_note: Option<(&str, Value)> = None;
                            if phase.gesture.fit() && frame == 2 && presses == 1 && fit_frame.is_none() {
                                let before = json!({ "offer_ticket": ui.main_size.ticket, "frames_main": ui.frames_main() });
                                if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx) {
                                    error = Some(format!("{}: Fit to Main View: {problem}", phase.name));
                                    return Stage::Done;
                                }
                                fit_frame = Some(frame);
                                fit_note = Some(("fit_request", before));
                            }
                            if phase.gesture.fit()
                                && gestured.is_none()
                                && let Some(at) = fit_frame
                                && frame > at
                            {
                                match ui.fit_motion.as_ref() {
                                    Some(fit) if !fit.is_held() && fit.sampled_seconds() >= FIT_PAN_AT => {
                                        gestured = Some(frame);
                                        pan_now = true;
                                    }
                                    Some(_) => {}
                                    None => {
                                        error = Some(format!("{}: the fit ended (or never ran) before the pan, frame {frame}", phase.name));
                                        return Stage::Done;
                                    }
                                }
                            }
                            // `fit-pan-return`: once the pan has landed with no offer in
                            // flight, the owner goes quiet; past `REMOTE_QUIET` (frames
                            // not recorded), back to Main View without a claim.
                            if phase.gesture == Gesture::FitPanReturn
                                && fit_return.is_none()
                                && gestured.is_some_and(|pan| frame > pan)
                            {
                                let quiet_since = fit_quiet;
                                match quiet_since {
                                    None if !busy(ui) && quiet as usize >= REMOTE_STILL && still && ui.main_size.ticket.is_none() => {
                                        let _ = std::fs::write(dir.join(REMOTE_QUIET_FILE), b"");
                                        fit_quiet = Some(Instant::now());
                                        fit_note = Some(("fit_quiet", json!({ "offer_ticket": ui.main_size.ticket,
                                                                              "frames_main": ui.frames_main() })));
                                    }
                                    Some(since) if since.elapsed() < REMOTE_QUIET => {
                                        cx.notify();
                                        return Stage::Toggle(index, frame, quiet, presses);
                                    }
                                    Some(since) => {
                                        let before = json!({ "offer_ticket": ui.main_size.ticket, "quiet_ms": since.elapsed().as_secs_f64() * 1000. });
                                        if let Err(problem) = ui.fit_view(crate::framing::FrameMode::Main) {
                                            error = Some(format!("{}: Main View: {problem}", phase.name));
                                            return Stage::Done;
                                        }
                                        fit_return = Some(frame);
                                        fit_note = Some(("fit_return", before));
                                    }
                                    None => {}
                                }
                            }
                            // What a Cmd+wheel notch does; sent before this frame draws.
                            let zoom_now = gestured.is_none()
                                && if phase.gesture == Gesture::EarlyWheel {
                                    // Before Cmd+B, which follows on frame 2 mid-ease.
                                    frame == 1 && presses == 0
                                } else {
                                    presses == u32::from(!phase.gesture.at_rest())
                                        && match phase.gesture {
                                            Gesture::None | Gesture::BurstHold | Gesture::BurstRest | Gesture::BurstEarly
                                            | Gesture::SixRest | Gesture::SixSlide
                                            | Gesture::EarlyWheel | Gesture::Fold | Gesture::RemoteClaimRefused
                                            | Gesture::RemoteZoom | Gesture::RemotePan | Gesture::RemoteClaimAccepted
                                            | Gesture::TypingControl | Gesture::TypingToggle | Gesture::TypingFresh
                                            | Gesture::FitPan
                                            | Gesture::FitPanReturn | Gesture::PanelOpen | Gesture::PanelControl => false,
                                            Gesture::Hold | Gesture::Rest | Gesture::Snap | Gesture::SnapWheel | Gesture::SnapPad
                                            | Gesture::SnapLeave => frame == 2,
                                            // Right after Cmd+B, before its frame draws.
                                            Gesture::EarlyPad => frame == 1,
                                            Gesture::Slide => slid(ui, win).is_some_and(|share| (REVERSE_FROM..1.).contains(&share)),
                                        }
                                };
                            if zoom_now {
                                gestured = Some(frame);
                                inject = true;
                                if phase.gesture == Gesture::SnapLeave {
                                    // The pad's steps up to its snap now; its Ended waits behind the leave.
                                    let (mut inputs, at, mut plan) = centred_plan(ui, win, false, snap_notches);
                                    inputs.pop();
                                    let target = plan["target"].as_f64().unwrap_or(1.) as f32;
                                    let dy = ((target - SNAP_LEAVE) / target).ln() / pad_per_px();
                                    plan["notches"] = inputs.len().into();
                                    plan["leave"] = json!({ "dy": dy, "zoom": target - SNAP_LEAVE });
                                    leave = Some((vec![Some((TouchPhase::Moved, dy)), Some((TouchPhase::Ended, 0.))], at));
                                    snap = Some((inputs, at, plan));
                                } else if phase.gesture.centred() {
                                    let (inputs, at, plan) = centred_plan(ui, win, phase.gesture == Gesture::SnapWheel, snap_notches);
                                    snap = Some((inputs, at, plan));
                                } else if phase.gesture.early() {
                                    let size = win.viewport_size();
                                    let at = point(size.width / 2., size.height / 2.);
                                    let zoom = ui.tab.and_then(|tab| ui.tab_area(tab)).map_or(1., |area| ui.sheet_projection(win, area).0);
                                    let (inputs, mut plan) = if phase.gesture == Gesture::EarlyPad {
                                        early_pad()
                                    } else {
                                        use graffitty_scene_core::main_detent::{WHEEL_MAIN_SNAP_ZOOM, WHEEL_ZOOM_STEP};
                                        let main = ui.tab.and_then(|tab| ui.tab_area(tab))
                                            .map_or(1., |area| ui.resting_fit_projection(win, area, crate::framing::FrameMode::Main).0);
                                        (vec![None], json!({ "input": "wheel", "notches": 1, "factor": WHEEL_ZOOM_STEP,
                                                             "reaims": (zoom * WHEEL_ZOOM_STEP - main).abs() <= WHEEL_MAIN_SNAP_ZOOM }))
                                    };
                                    let device = win.scale_factor();
                                    plan["pointer"] = json!([f32::from(at.x), f32::from(at.y)]);
                                    plan["anchor_device"] = json!([f32::from(at.x) * device, f32::from(at.y) * device]);
                                    plan["presses"] = presses.into();
                                    plan["zoom"] = zoom.into();
                                    plan["wheel_active"] = ui.wheel.active().into();
                                    snap = Some((inputs, at, plan));
                                } else if phase.gesture.snap() {
                                    let (notches, plan) = snap_plan(ui, win);
                                    let size = win.viewport_size();
                                    snap = Some((vec![None; notches as usize], point(size.width / 2., size.height / 2.), plan));
                                }
                            }
                            // The early burst's first events go out once the
                            // Cmd+B frame has drawn (below), the rest as usual.
                            if phase.gesture == Gesture::BurstEarly && frame == 1 && burst_sent == 0 {
                                gestured = Some(frame);
                                after_draw = 0..BURST_PER_FRAME;
                                burst_sent = BURST_PER_FRAME;
                            }
                            // Remote phases: the input once Cmd+B's slide has
                            // landed and `REMOTE_STILL` frames drew it at rest.
                            // Every input goes out after this row is read.
                            if phase.gesture.remote()
                                && gestured.is_none()
                                && presses == 1
                                && frame >= 2
                                && !busy(ui)
                                && quiet as usize >= REMOTE_STILL
                                && still
                            {
                                gestured = Some(frame);
                                match phase.gesture {
                                    Gesture::RemoteZoom => inject = true,
                                    Gesture::RemotePan => pan_now = true,
                                    _ => key_now = true,
                                }
                            }
                            if matches!(phase.gesture, Gesture::SixRest | Gesture::SixSlide) && frame >= 2
                                && burst_sent < 6 && (burst_sent > 0 || phase.gesture.at_rest()
                                    || slid(ui, win).is_some_and(|share| (0.5..0.8).contains(&share)))
                            {
                                gestured.get_or_insert(frame);
                                six = true;
                                burst_now = burst_sent..burst_sent + 1;
                                burst_sent += 1;
                            }
                            // The burst, a few events a frame from frame 2 on.
                            if phase.gesture.burst() && frame >= 2 && burst_sent < BURST.len() {
                                gestured.get_or_insert(frame);
                                let end = (burst_sent + BURST_PER_FRAME).min(BURST.len());
                                burst_now = burst_sent..end;
                                burst_sent = end;
                            }
                            record(index, frame, presses, gestured, toggled, ui, win, cx);
                            if let (Some((key, note)), Some(row)) = (fit_note, frames.last_mut()) {
                                row[key] = note;
                            }
                            if let (Some(note), Some(row)) = (fresh_note, frames.last_mut()) {
                                row["fresh_key"] = note;
                            }
                            if presses == 1 && slid(ui, win).is_some_and(|share| share > 0.) {
                                moving_rows += 1;
                            }
                            // After a snap Main View may reflow onto a new area: wait
                            // until the pane and the view stop moving too.
                            let reflowing = (phase.gesture.snap() || phase.gesture.early() || phase.gesture == Gesture::Fold
                                || phase.gesture.remote() || phase.gesture.fit() || phase.gesture.panel())
                                && frames.len() >= 2
                                && moved(&frames[frames.len() - 2], &frames[frames.len() - 1]);
                            let quiet = if busy(ui) || reflowing || (phase.gesture.burst() && burst_sent < BURST.len()) {
                                0
                            } else {
                                quiet + 1
                            };
                            // A typing phase records `TYPING_RECORD_MS` from its key on the typing clock.
                            // `TypingFresh` records until `FRESH_WATCH_FRAMES` after its fresh key.
                            if phase.gesture.typing() {
                                let recording = if world_typing_run() {
                                    idle_draws < 60
                                } else if phase.gesture == Gesture::TypingFresh {
                                    fresh_at.is_none_or(|at| frame < at + FRESH_WATCH_FRAMES)
                                } else {
                                    typing_clock.ms().is_none_or(|ms| ms < TYPING_RECORD_MS)
                                };
                                if typed_at.is_none() || recording || busy(ui) {
                                    return Stage::Toggle(index, frame + 1, quiet, presses);
                                }
                                if matches!(phase.gesture, Gesture::TypingToggle | Gesture::TypingFresh) && presses == 0 {
                                    error = Some(format!("{}: Cmd+B never went out", phase.name));
                                    return Stage::Done;
                                }
                                return if index + 1 < run_phases().len() { Stage::Settle(index + 1, 0) } else { Stage::Done };
                            }
                            // `--fit-pan`: past the pan, and for the return its watch.
                            if phase.gesture.fit()
                                && (gestured.is_none()
                                    || (phase.gesture == Gesture::FitPanReturn
                                        && fit_return.is_none_or(|at| frame < at + FIT_WATCH_FRAMES)))
                            {
                                return Stage::Toggle(index, frame + 1, quiet, presses);
                            }
                            if quiet < TAIL_FRAMES {
                                return Stage::Toggle(index, frame + 1, quiet, presses);
                            }
                            if phase.reverse && presses < 2 {
                                error = Some(format!("{}: the slide ended before it could be reversed", phase.name));
                                return Stage::Done;
                            }
                            if !matches!(phase.gesture, Gesture::None | Gesture::Fold | Gesture::PanelControl) && gestured.is_none() {
                                error = Some(format!("{}: the slide ended before the zoom gesture", phase.name));
                                return Stage::Done;
                            }
                            if index + 1 < run_phases().len() { Stage::Settle(index + 1, 0) } else { Stage::Done }
                        }
                        Stage::Done => Stage::Done,
                    }
                })
                .unwrap();
            if std::mem::discriminant(&current) != std::mem::discriminant(&stage) {
                eprintln!("dock toggle {stage:?}");
                save(&dir, &frames, error.as_deref());
            }
            let sent = send_burst(handle, cx, burst_now, six);
            if !sent.is_empty()
                && let Some(row) = frames.last_mut()
            {
                row["burst"] = sent.into();
            }
            if let Some((inputs, at, plan)) = snap.take() {
                // The notches (None) or trackpad steps one after another, as
                // a fast wheel turn or a swipe sends them.
                let sent = send_steps(handle, cx, inputs, at);
                if let Some(row) = frames.last_mut() {
                    row["snap"] = plan;
                    row["dispatch"] = sent.into();
                }
            } else if key_now {
                if let Stage::Toggle(index, ..) = stage
                    && run_phases()[index].gesture.typing()
                {
                    typed_at = Some(Instant::now());
                    typing_clock = TypingClock::default();
                    // `--typing-fixed-step`: from the key, the camera steps only on this task's draws.
                    bench_clock::arm(typing_fixed_step());
                }
                let propagate = cx.update_window(handle.into(), |_, win, cx| remote_key(win, cx)).unwrap();
                // After the key, which starts the camera's clock.
                paced_from = Some(Instant::now());
                let after = handle
                    .update(cx, |ui, _, _| {
                        json!({ "key": "z", "propagate": propagate, "frames_main": ui.frames_main(),
                                "offer_pending": ui.main_size.ticket.is_some() })
                    })
                    .unwrap();
                if let Some(row) = frames.last_mut() {
                    row["dispatch"] = after;
                }
            } else if pan_now {
                // What a drag does; `detent` before and after shows whether
                // it left Main View's detent band.
                let after = handle
                    .update(cx, |ui, win, cx| {
                        let before = json!({ "detent": detent_view(ui, win), "frames_main": ui.frames_main(),
                                             "shown": shown_pose(ui, win) });
                        ui.drag_pan(point(px(REMOTE_PAN[0]), px(REMOTE_PAN[1])), win, cx);
                        json!({ "pan": REMOTE_PAN, "before": before, "detent": detent_view(ui, win),
                                "frames_main": ui.frames_main(), "offer_pending": ui.main_size.ticket.is_some(),
                                "shown": shown_pose(ui, win) })
                    })
                    .unwrap();
                if let Some(row) = frames.last_mut() {
                    row["dispatch"] = after;
                }
            } else if inject {
                // canvas_scroll stops propagation when it takes a zoom, so
                // `propagate` true means no handler took the event.
                let result = cx
                    .update_window(handle.into(), |_, win, cx| {
                        let input = zoom_gesture(win);
                        win.dispatch_event(input, cx)
                    })
                    .unwrap();
                let after = handle
                    .update(cx, |ui, win, _| {
                        let scale = ui.tab.and_then(|tab| ui.tab_area(tab)).map(|area| ui.sheet_projection(win, area).0);
                        json!({ "propagate": result.propagate, "default_prevented": result.default_prevented,
                                "wheel_active": ui.wheel.active(), "frames_main": ui.frames_main(), "scale": scale })
                    })
                    .unwrap();
                if let Some(row) = frames.last_mut() {
                    row["dispatch"] = after;
                }
            }
            if nav_now {
                cx.update_window(handle.into(), |_, win, cx| {
                    let input = zoom_gesture(win);
                    win.dispatch_event(input, cx)
                })
                .unwrap();
            }
            // `--typing-fixed-step`: hold this typing frame until the camera
            // will advance by exactly its step.
            // By the stage this iteration recorded its row in (`current`): the
            // phase's last row moves `stage` on to the next phase before it draws.
            let typing_now = typed_at.is_some()
                && matches!(current, Stage::Toggle(index, ..) if run_phases()[index].gesture.typing());
            // Outside a typing phase's frames the camera runs on the wall clock.
            if !typing_now {
                bench_clock::arm(false);
            }
            if typing_now && typing_fixed_step() && let Some(from) = paced_from {
                let wait = TYPING_PACE.saturating_sub(from.elapsed());
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
            }
            // Granted in the same call as the draw, so no frame GPUI draws on
            // its own takes it (`bench_clock`, armed at the key).
            let grant = typing_now && typing_fixed_step();
            let unused = cx
                .update_window(handle.into(), |_, win, cx| {
                    if grant {
                        bench_clock::grant();
                    }
                    win.refresh();
                    win.draw(cx).clear(cx);
                    bench_clock::withdraw()
                })
                .unwrap();
            if typing_now {
                paced_from = Some(Instant::now());
            }
            note_drawn(handle, cx, &mut frames, toggled);
            if grant
                && let Some(drawn) = frames.last_mut().map(|row| &mut row["drawn"])
                && drawn.is_object()
                && drawn.get("typing_step").is_none()
            {
                // Whether this draw took its step (not if the camera had
                // already rested), and GPUI's own draws held since the key.
                drawn["typing_step"] = json!({ "taken": !unused, "held_frames": bench_clock::held() });
            }
            // `--typing`: when that image drew from the key, on the camera's
            // clock (the key restarts it; a frame adds at most 50 ms), which
            // runs and judges the camera alike however long frames take.
            // `TypingClock` carries it on once the camera rests.
            if let Some(at) = typed_at
                && let Some(drawn) = frames.last_mut().map(|row| &mut row["drawn"])
                && drawn.is_object()
                && drawn.get("typing_ms").is_none()
            {
                let (camera, idle) = handle.update(cx, |ui, _, _| (ui.adaptive.since_input(), ui.adaptive.idle())).unwrap();
                let wall_ms = at.elapsed().as_secs_f64() * 1000.;
                let before = typing_clock.ms().unwrap_or(0.);
                let (ms, clock) = typing_clock.stamp(camera, idle, wall_ms);
                drawn["typing_ms"] = ms.into();
                // The camera time this frame added: `CAMERA_STEP_MS` each
                // with `--typing-fixed-step`.
                drawn["typing_step_ms"] = (ms - before).into();
                if world_typing_run() {
                    idle_draws = if idle { idle_draws + 1 } else { 0 };
                }
                drawn["typing_clock"] = clock.into();
                drawn["typing_wall_ms"] = wall_ms.into();
            }
            // No await since that draw: replies from the server, its
            // `layout_applied` included, wait until this task yields.
            if let Some((steps, at)) = leave.take()
                && let Stage::Toggle(index, frame, quiet, presses) = stage
            {
                // The snap's frame drew and laid out its area; the server's
                // reply waits. Leave Main View, record and draw that frame now.
                let before = handle
                    .update(cx, |ui, win, _| {
                        let area = ui.tab.and_then(|tab| ui.tab_area(tab));
                        let server = ui.tab.and_then(|tab| ui.state.tabs.get(&tab)).map(|tab| tab.area);
                        json!({ "area": area, "server_area": server, "driven": ui.main_size.driven.is_some(),
                                "layout_pending": ui.main_size.layout.is_some(), "frames_main": ui.frames_main(),
                                "detent": detent_view(ui, win) })
                    })
                    .unwrap();
                let sent = send_steps(handle, cx, steps, at);
                handle
                    .update(cx, |ui, win, cx| {
                        let name = format!("{}-{frame:03}", run_phases()[index].name);
                        let mut entry = state(ui, win, toggled);
                        entry["phase"] = run_phases()[index].name.into();
                        entry["frame"] = frame.into();
                        entry["presses"] = presses.into();
                        entry["gesture_at"] = gestured.into();
                        entry["image"] = format!("{name}.png").into();
                        entry["leave"] = json!({ "before": before, "dispatch": sent });
                        frames.push(entry);
                        cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{name}.png")));
                    })
                    .unwrap();
                stage = Stage::Toggle(index, frame + 1, quiet, presses);
                cx.update_window(handle.into(), |_, win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                })
                .unwrap();
                note_drawn(handle, cx, &mut frames, toggled);
            }
            if !after_draw.is_empty() {
                let shown = handle.update(cx, |ui, win, _| state(ui, win, toggled)).unwrap();
                let sent = send_burst(handle, cx, std::mem::replace(&mut after_draw, 0..0), false);
                if let Some(row) = frames.last_mut() {
                    row["pre_gesture"] = shown;
                    row["burst"] = sent.into();
                }
            }
            if stage == Stage::Done {
                save(&dir, &frames, error.as_deref());
                if let Some(error) = &error {
                    eprintln!("dock toggle FAILED: {error}");
                }
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{CAMERA_STEP_MS, TYPING_POINTS, TypingClock, typing_points};
    use crate::flat_world::Wall;
    use gpui::{Bounds, point, px, size};
    use graffitty_scene_core::adaptive_projection::{
        FLAT_CANVAS_ENTER_PX, FLAT_CANVAS_EXIT_PX, Flat3dTarget, FlatAdaptiveProjection, flat_screen_point,
    };
    use graffitty_scene_core::glam::Vec2;
    use graffitty_scene_core::sheet_projection::flat_base_frame;

    const SIZE: Vec2 = Vec2::new(1600., 958.);
    const DEVICE: f32 = 2.;
    const NEAR: f32 = 0.05;

    fn sampled(points: &[serde_json::Value]) -> Vec<Vec2> {
        points
            .iter()
            .map(|p| {
                let p = p.as_array().expect("a sampled point");
                Vec2::new(p[0].as_f64().unwrap() as f32, p[1].as_f64().unwrap() as f32)
            })
            .collect()
    }

    /// Where the shared projection shows Main View's fixed points, device px.
    fn shown(camera: &FlatAdaptiveProjection, dock_shift: Vec2) -> Vec<Vec2> {
        let frame = camera.displayed_frame(SIZE, dock_shift).unwrap_or_else(|| flat_base_frame(SIZE, dock_shift));
        TYPING_POINTS
            .iter()
            .map(|&[u, v]| flat_screen_point(frame, SIZE, Vec2::new(u, v) * SIZE, NEAR).expect("in front") * DEVICE)
            .collect()
    }

    /// The `Wall` `flat_wall` builds from this pose, as the paint records it.
    fn painted(
        camera: &FlatAdaptiveProjection,
        pose: graffitty_scene_core::adaptive_projection::FlatCanvasPose,
        dock_shift: Vec2,
    ) -> Option<Option<(Bounds<gpui::Pixels>, Wall)>> {
        let wall = Wall {
            tilt: pose.tilt,
            dock_shift,
            frame: camera.wall_frame(SIZE, dock_shift),
            zoom: pose.zoom,
            offset: pose.offset,
            ..Wall::default()
        };
        // Below a 40 px tab bar: the points are relative to the canvas.
        Some(Some((Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y))), wall)))
    }

    fn gap(a: &[Vec2], b: &[Vec2]) -> f32 {
        a.iter().zip(b).map(|(a, b)| a.distance(*b)).fold(0., f32::max)
    }

    /// flat-2d draws each point at `p * zoom + offset`.
    #[test]
    fn flat_2d_samples_the_canvas_pose() {
        let (surface, points) = typing_points(SIZE, 1.5, Vec2::new(-200., -120.), None, DEVICE);
        assert_eq!(surface, "flat-2d");
        assert_eq!(sampled(&points)[3], (SIZE * 1.5 + Vec2::new(-200., -120.)) * DEVICE);
    }

    /// A flat-3d paint that recorded no wall has no points to compare.
    #[test]
    fn an_unrecorded_flat_3d_paint_samples_nothing() {
        let (surface, points) = typing_points(SIZE, 1., Vec2::ZERO, Some(None), DEVICE);
        assert_eq!(surface, "unrecorded");
        assert!(points.iter().all(serde_json::Value::is_null));
    }

    /// Through a lean and its return, with a dock open, the sampled points
    /// are where the shared projection shows the sheet: within
    /// FLAT_CANVAS_ENTER_PX while the residual wall draws and within
    /// FLAT_CANVAS_EXIT_PX once the canvas is crisp (logical px, plus f32
    /// rounding). A second into typing the lean moves them over a pixel, so
    /// the comparison is not of a flat sheet.
    #[test]
    fn flat_3d_samples_the_painted_wall() {
        let dock_shift = Vec2::new(0.15, 0.);
        let rounding = 2. * SIZE.x * f32::EPSILON;
        let mut camera = FlatAdaptiveProjection::default();
        let (mut walls, mut crisps) = (0, 0);
        for frame in 0..60 * 60 {
            let typing = frame < 60 * 5;
            let target = typing.then_some(Flat3dTarget {
                center: SIZE * 0.5,
                zoom: 1.,
                tilt: Vec2::new(0.05, -0.03),
                content_points: &[],
                visible: [0., 0., 1., 1.],
                near: NEAR,
            });
            let pose = camera.project_3d(SIZE, dock_shift, 1., Vec2::ZERO, target, 1. / 60., 10., 1.5, None);
            if camera.is_at_rest() {
                break;
            }
            let (surface, points) = typing_points(SIZE, pose.zoom, pose.offset, painted(&camera, pose, dock_shift), DEVICE);
            let off = gap(&sampled(&points), &shown(&camera, dock_shift)) / DEVICE;
            match surface {
                "wall" => {
                    walls += 1;
                    assert!(off <= FLAT_CANVAS_ENTER_PX + rounding, "frame {frame}: the wall samples {off} px off");
                    if frame == 60 {
                        let rest: Vec<Vec2> = TYPING_POINTS
                            .iter()
                            .map(|&[u, v]| {
                                flat_screen_point(flat_base_frame(SIZE, dock_shift), SIZE, Vec2::new(u, v) * SIZE, NEAR)
                                    .expect("in front")
                                    * DEVICE
                            })
                            .collect();
                        let leaned = gap(&sampled(&points), &rest) / DEVICE;
                        assert!(leaned > 1., "frame {frame}: the lean moves the sheet only {leaned} px");
                    }
                }
                "crisp" => {
                    crisps += 1;
                    assert!(off <= FLAT_CANVAS_EXIT_PX + rounding, "frame {frame}: the crisp canvas samples {off} px off");
                }
                other => panic!("frame {frame}: Flat 3D drew a {other:?} surface"),
            }
        }
        assert!(camera.is_at_rest(), "the lean returns to rest within a minute");
        assert!(walls > 0 && crisps > 0, "both surfaces sampled ({walls} wall, {crisps} crisp frames)");
    }

    /// The camera's clock while it runs; once it resets itself at rest (its
    /// clock back to 0), the wall time between stamps, at most one camera
    /// step each, so the landing stays in order after the motion.
    #[test]
    fn the_typing_clock_runs_on_through_the_camera_reset() {
        let mut clock = TypingClock::default();
        // Binary fractions, so every sum is exact.
        assert_eq!(clock.stamp(0.015625, false, 17.), (15.625, "camera"));
        assert_eq!(clock.stamp(0.0625, false, 120.), (62.5, "camera"));
        // The frame that reset the camera, then a slow one.
        assert_eq!(clock.stamp(0., true, 137.), (79.5, "idle"));
        assert_eq!(clock.stamp(0., true, 237.), (79.5 + CAMERA_STEP_MS, "idle"));
        // A wall clock read out of order adds nothing.
        assert_eq!(clock.stamp(0., true, 230.), (79.5 + CAMERA_STEP_MS, "idle"));
        // A camera at rest before its first stamp starts at the key.
        assert_eq!(TypingClock::default().stamp(0., true, 40.), (0., "idle"));
    }
}
