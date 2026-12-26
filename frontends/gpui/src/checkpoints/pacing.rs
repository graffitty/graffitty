//! Keeps the workspace and the checkpoint dialog from slowing each other down.
//!
//! - Inside a window, the dialog is all that is drawn. News from the server
//!   then redraws it a few times a second.
//! - In its own window, the dialog does not follow the workspace's every
//!   frame, and the workspace gives way while the map moves.
use super::dialog::CheckpointDialog;
use super::*;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// Between two redraws that only news from the workspace asks for.
const NEWS: Duration = Duration::from_millis(250);
/// The workspace's frame interval while the map in the other window moves.
const BEHIND: Duration = Duration::from_millis(100);
/// The map rests, or the dialog's last input is over, after this long.
const REST: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(super) struct Pacing {
    /// A redraw for the server's news is due.
    news: bool,
    /// The workspace gives way until this long after the map's last move.
    behind: bool,
}

/// When the dialog's own window was last drawn and last used.
#[derive(Default)]
pub(super) struct Pace {
    drawn: Cell<Option<Instant>>,
    used: Rc<Cell<Option<Instant>>>,
    due: Cell<bool>,
}

fn within(at: Option<Instant>, time: Duration, now: Instant) -> bool {
    at.is_some_and(|at| now.duration_since(at) < time)
}

impl Pace {
    pub(super) fn draw(&self) {
        self.drawn.set(Some(Instant::now()));
    }

    pub(super) fn use_now(&self) {
        self.used.set(Some(Instant::now()));
    }

    /// How long a change in the workspace waits. Someone who uses the dialog
    /// sees what it does at once.
    fn wait(&self, now: Instant) -> Option<Duration> {
        if within(self.used.get(), REST, now) {
            return None;
        }
        let drawn = self.drawn.get()?;
        NEWS.checked_sub(now.duration_since(drawn)).filter(|wait| !wait.is_zero())
    }

    /// Notes presses, drags and touches anywhere in the dialog.
    pub(super) fn listen(&self, window: &mut Window) {
        let used = self.used.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                used.set(Some(Instant::now()));
            }
        });
        let used = self.used.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                used.set(Some(Instant::now()));
            }
        });
        let used = self.used.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, _| {
            if phase == DispatchPhase::Capture && e.pressed_button.is_some() {
                used.set(Some(Instant::now()));
            }
        });
        let used = self.used.clone();
        window.on_mouse_event(move |_: &TouchEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                used.set(Some(Instant::now()));
            }
        });
    }
}

impl CheckpointDialog {
    /// The workspace changed: perhaps the dialog's state, more often a terminal.
    pub(super) fn workspace_changed(&mut self, cx: &mut Context<Self>) {
        let Some(wait) = self.pace.wait(Instant::now()).filter(|_| self.windowed) else { return cx.notify() };
        if self.pace.due.replace(true) {
            return;
        }
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(wait).await;
            let _ = view.update(cx, |view, cx| {
                view.pace.due.set(false);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Desktop {
    /// The dialog inside this window hides the workspace, which is not drawn.
    pub(crate) fn checkpoint_covers_workspace(&self) -> bool {
        self.checkpoint_embedded() && self.checkpoints.inline.is_some()
    }

    /// The server sent something that changes what is drawn.
    pub(crate) fn redraw_for_news(&mut self, cx: &mut Context<Self>) {
        if !self.checkpoint_covers_workspace() {
            return cx.notify();
        }
        if std::mem::replace(&mut self.checkpoints.pacing.news, true) {
            return;
        }
        cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(NEWS).await;
            let _ = ui.update(cx, |ui, cx| {
                ui.checkpoints.pacing.news = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Slows this workspace's window while the map in the dialog's own window
    /// moves: they share one thread.
    pub(super) fn yield_to_checkpoint_map(&mut self, cx: &mut Context<Self>) {
        if !self.checkpoints.preview.moved_within(REST) || std::mem::replace(&mut self.checkpoints.pacing.behind, true) {
            return;
        }
        let host = self.host_window;
        cx.spawn(async move |ui, cx| {
            let _ = host.update(cx, |_, window, _| {
                let (active, inactive) = window.frame_intervals();
                window.set_frame_intervals(active.max(Some(BEHIND)), inactive.max(Some(BEHIND)));
            });
            loop {
                cx.background_executor().timer(REST).await;
                let moves = ui.update(cx, |ui, _| {
                    let moves = ui.checkpoints.is_open() && ui.checkpoints.preview.moved_within(REST);
                    ui.checkpoints.pacing.behind = moves;
                    moves
                });
                if !matches!(moves, Ok(true)) {
                    break;
                }
            }
            // The settings may have changed meanwhile: they decide, not the old values.
            let _ = host.update(cx, |_, window, cx| {
                let _ = ui.update(cx, |ui, cx| ui.sync_window_settings(window, cx));
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{NEWS, Pace, REST};
    use std::time::{Duration, Instant};

    #[test]
    fn news_waits_unless_the_dialog_is_in_use_or_was_drawn_long_ago() {
        let (pace, now) = (Pace::default(), Instant::now());
        assert_eq!(pace.wait(now), None, "never drawn");
        pace.drawn.set(Some(now));
        assert_eq!(pace.wait(now + Duration::from_millis(50)), Some(NEWS - Duration::from_millis(50)));
        assert_eq!(pace.wait(now + NEWS), None);
        pace.used.set(Some(now));
        assert_eq!(pace.wait(now + Duration::from_millis(50)), None);
        pace.drawn.set(Some(now + REST));
        assert!(pace.wait(now + REST).is_some(), "its use is over");
    }
}
