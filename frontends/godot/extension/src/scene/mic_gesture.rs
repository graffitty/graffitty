//! Godot bindings for the dictation microphone's gesture
//! (`graffitty_scene_core::mic_gesture`). `Dictation.gd` keeps the press.
use super::*;
use graffitty_scene_core::mic_gesture::{self, Lift, Press};
use std::time::Duration;

#[derive(GodotClass)]
#[class(base=RefCounted, no_init)]
struct MicGesture {
    base: Base<RefCounted>,
}

#[godot_api]
impl MicGesture {
    /// A finger lands on the microphone: `"ignore"` while draining or
    /// delivering, `"stop"` while the bar is `shown`, otherwise `"record"`.
    #[func]
    fn press(draining: bool, delivering: bool, shown: bool) -> GString {
        GString::from(match mic_gesture::press(draining, delivering, shown) {
            Press::Ignore => "ignore",
            Press::Record => "record",
            Press::Stop => "stop",
        })
    }

    #[func]
    fn recording_key(recording: bool, waiting: bool, dispatched: bool, escape: bool) -> GString {
        use mic_gesture::RecordingKey::*;
        GString::from(match mic_gesture::recording_key(recording, waiting, dispatched, escape) {
            Pass => "pass",
            Insert => "insert",
            Cancel => "cancel",
            DeferEnter => "defer_enter",
            Consume => "consume",
        })
    }

    /// The swipe-up track for a button `height` px tall: `travel` (up to
    /// Enter) and the ↵ `icon` side. The desktop status-bar microphone's is
    /// shorter, with a smaller ↵.
    #[func]
    fn track(desktop: bool, height: f32, top: f32) -> VarDictionary {
        let track = mic_gesture::track(desktop, height);
        let mut out = VarDictionary::new();
        out.set("travel", track.travel);
        out.set("icon", track.icon);
        out.set("badge", mic_gesture::enter_badge(desktop, top));
        out
    }

    /// The finger moved `delta` from where it landed; `swipe_up` where the
    /// slide track is offered, `travel` its [`Self::track`] travel.
    /// `offset` is the drawn button's offset.
    #[func]
    fn slide(delta: Vector2, swipe_up: bool, travel: f32) -> VarDictionary {
        let slid = mic_gesture::slide([delta.x, delta.y], swipe_up, travel);
        let mut out = VarDictionary::new();
        out.set("upward", slid.upward);
        out.set("distance", slid.distance);
        out.set("offset", Vector2::new(slid.offset[0], slid.offset[1]));
        out.set("enter", slid.enter);
        out.set("cancel", slid.cancel);
        out.set("moves_button", slid.moves_button());
        out.set("hint_alpha", slid.hint_alpha());
        out.set("track_rise", slid.track_rise());
        out.set("track_fade", slid.track_fade());
        out
    }

    /// The finger lifted after `held_ms`: `stop` sends (with `enter`);
    /// otherwise a quick tap keeps recording.
    #[func]
    fn lift(stopping: bool, enter: bool, held_ms: i64) -> VarDictionary {
        let lifted = mic_gesture::lift(stopping, enter, Duration::from_millis(held_ms.max(0) as u64));
        let mut out = VarDictionary::new();
        out.set("stop", lifted != Lift::Latch);
        out.set("enter", lifted == Lift::Send { enter: true });
        out
    }
}
