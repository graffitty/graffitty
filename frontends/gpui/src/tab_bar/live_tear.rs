//! Live tab tear-off: once a dragged tab would detach, a real workspace
//! window shows it under the pointer. Release keeps that same window and
//! only then moves the tab's session (`session_transfer`). Over a strip, the
//! reorder band, another window or a Sessions panel the window is ordered
//! out; a cancelled or redirected drag closes it.
//!
//! Drop targeting must skip this window (`excluded`), as it is always under
//! the pointer.
use super::*;

/// Platforms where a second window can follow the pointer during a drag.
/// Elsewhere the tab preview chip stands in.
pub(crate) const LIVE: bool = tab_preview::NATIVE;

/// The torn-off window's lifecycle within one drag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    /// The window opens at the next deferral, unless no longer wanted.
    Opening {
        wanted: bool,
    },
    Open {
        shown: bool,
    },
    /// This platform or session refused the window; the chip stands in.
    Failed,
}

/// What a pointer move over a detach spot does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Float {
    Open,
    /// Keep the grabbed point under the pointer, ordering the window in first.
    Follow {
        reveal: bool,
    },
    /// The pending open places the window itself.
    Wait,
    /// Show the chip preview instead.
    Chip,
}

/// What a mouse release does with the torn-off window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Release {
    /// Keep the window and transfer the tab's session into it.
    Commit,
    /// The tab stays, joins or moves elsewhere: close the window.
    Close,
    /// No window is open (yet): the normal detach opens one if it detaches.
    Detach,
}

impl Phase {
    fn float(self) -> (Self, Float) {
        match self {
            Phase::Idle => (Phase::Opening { wanted: true }, Float::Open),
            Phase::Opening { .. } => (Phase::Opening { wanted: true }, Float::Wait),
            Phase::Open { shown } => (
                Phase::Open { shown: true },
                Float::Follow { reveal: !shown },
            ),
            Phase::Failed => (Phase::Failed, Float::Chip),
        }
    }

    /// Returns whether a shown window must be ordered out.
    fn conceal(self) -> (Self, bool) {
        match self {
            Phase::Opening { .. } => (Phase::Opening { wanted: false }, false),
            Phase::Open { shown } => (Phase::Open { shown: false }, shown),
            other => (other, false),
        }
    }

    /// Whether a finished open keeps its window.
    fn opened(self, ok: bool) -> Self {
        match (self, ok) {
            (Phase::Opening { wanted: true }, true) => Phase::Open { shown: true },
            (Phase::Opening { .. }, false) => Phase::Failed,
            (Phase::Opening { wanted: false }, true) => Phase::Idle,
            (other, _) => other,
        }
    }

    fn release(self, detach: bool) -> Release {
        match self {
            Phase::Open { .. } if detach => Release::Commit,
            Phase::Open { .. } => Release::Close,
            _ => Release::Detach,
        }
    }
}

#[derive(Default)]
struct Tear {
    phase: Phase,
    /// Invalidates a deferred open once its drag ends.
    generation: u64,
    tab: Option<u64>,
    source: Option<AnyWindowHandle>,
    window: Option<WindowHandle<Desktop>>,
    /// The pointer's offset inside the window, in points.
    grab: [f64; 2],
}
impl Global for Tear {}

impl Tear {
    fn reset(&mut self) -> Option<WindowHandle<Desktop>> {
        self.phase = Phase::Idle;
        self.generation = self.generation.wrapping_add(1);
        self.tab = None;
        self.source = None;
        self.window.take()
    }
}

/// Whether `handle` is the live tear-off window, which drop targeting and
/// Sessions hit tests skip like the chip preview.
pub(crate) fn excluded(handle: AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<Tear>()
        .and_then(|t| t.window)
        .is_some_and(|w| AnyWindowHandle::from(w) == handle)
}

/// Order the window out while the pointer is somewhere a release would not
/// detach (TabDragPreview's `hide`).
pub(crate) fn conceal(cx: &mut App) {
    let Some(tear) = cx.try_global::<Tear>() else {
        return;
    };
    if tear.phase == Phase::Idle {
        return;
    }
    let tear = cx.global_mut::<Tear>();
    let (phase, order_out) = tear.phase.conceal();
    tear.phase = phase;
    if order_out && let Some(window) = tear.window {
        let _ = window.update(cx, |_, w, _| tab_preview::set_shown(w, false));
    }
}

/// A closed source can no longer receive Escape or the mouse release.
pub(crate) fn source_closed(source: AnyWindowHandle, cx: &mut App) {
    if cx
        .try_global::<Tear>()
        .is_some_and(|t| t.source == Some(source))
    {
        close(cx);
    }
}

/// Close the window: the drag ended without detaching, was cancelled, or
/// moved the tab elsewhere. It never saves its placement.
pub(crate) fn close(cx: &mut App) {
    if !cx
        .try_global::<Tear>()
        .is_some_and(|t| t.phase != Phase::Idle || t.window.is_some())
    {
        return;
    }
    if let Some(window) = cx.global_mut::<Tear>().reset() {
        let _ = window.update(cx, |child, w, _| {
            child.placement = None;
            w.remove_window();
        });
    }
}

/// Whether the source's connection may open a live window during the
/// drag: only a local session, shown as itself (`Desktop::live_tear_allowed`).
fn live_source(remote: bool, own_session: bool) -> bool {
    !remote && own_session
}

impl Desktop {
    /// Whether this drag can tear off into a live window: a local session
    /// shown as itself (not a Sessions hover preview), a tab with siblings
    /// (a lone tab carries its own window).
    ///
    /// Remote sessions keep the chip preview and open their window only on
    /// a committed release. A remote window cannot share the source's
    /// authenticated connection: it signs in again with the password
    /// (`open_remote_sibling`). With Telegram 2FA the server sends a code at
    /// that sign-in, before the client can learn one is needed, and SSH or
    /// password-less servers open a prompt. No sign-in is prompt- and
    /// side-effect-free in advance, so none may start before the release.
    fn live_tear_allowed(&self, drag: &DraggedTab) -> bool {
        LIVE && live_source(
            self.connection.client.is_remote(),
            self.tab_strip
                .session_origin
                .as_deref()
                .is_none_or(|ws| ws == self.workspace),
        ) && drag.empty_slot.is_none()
            && !self.tab_strip.window_drag
            && self.tab_detaches(drag.id)
    }

    /// `detach_tab` opens a window for `tab` (instead of moving this one).
    fn tab_detaches(&self, tab: u64) -> bool {
        let visible = self.visible_tabs();
        self.state.tabs.contains_key(&tab) && visible.len() >= 2 && visible.contains(&tab)
    }

    /// The pointer is where a release detaches `drag`: open the window
    /// under it once, then keep it there. Returns false where the chip
    /// preview must stand in.
    pub(super) fn float_live_tear(
        &mut self,
        drag: &DraggedTab,
        position: Point<Pixels>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.live_tear_allowed(drag) {
            close(cx);
            return false;
        }
        let tear = cx.default_global::<Tear>();
        if tear.tab.is_some_and(|tab| tab != drag.id) {
            // A previous drag's window outlived it.
            close(cx);
        }
        let tear = cx.default_global::<Tear>();
        let (phase, step) = tear.phase.float();
        tear.phase = phase;
        tear.tab = Some(drag.id);
        tear.source = Some(self.host_window);
        let grab = tear.grab;
        match step {
            Float::Chip => false,
            Float::Wait => true,
            Float::Follow { reveal } => {
                let Some(window) = tear.window else {
                    return false;
                };
                let moved = window.update(cx, |_, w, _| {
                    tab_preview::place(w, grab);
                    if reveal {
                        tab_preview::set_shown(w, true);
                    }
                });
                if moved.is_err() {
                    // Closed from outside: the next move opens another.
                    cx.global_mut::<Tear>().reset();
                }
                true
            }
            Float::Open => {
                self.open_live_tear(drag.id, position, win, cx);
                true
            }
        }
    }

    fn open_live_tear(
        &mut self,
        tab: u64,
        position: Point<Pixels>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let units = 1. / win.logical_units_per_point();
        let Some((mut saved, display)) = self.detach_placement(tab, Some(position), None, win, cx)
        else {
            cx.global_mut::<Tear>().phase = Phase::Failed;
            return;
        };
        saved.carried = true;
        let grab = self
            .tab_press
            .as_ref()
            .map_or(point(px(20.), px(0.)), |press| press.detached_grab)
            * units;
        let tear = cx.global_mut::<Tear>();
        tear.grab = [f32::from(grab.x).into(), f32::from(grab.y).into()];
        let generation = tear.generation;
        let workspace = self.workspace.clone();
        let source = cx.weak_entity();
        // A window cannot open while its source window is being updated.
        win.defer(cx, move |_, cx| {
            let current = cx.try_global::<Tear>().is_some_and(|t| {
                t.generation == generation && t.phase == Phase::Opening { wanted: true }
            });
            if !current {
                if cx
                    .try_global::<Tear>()
                    .is_some_and(|t| t.generation == generation)
                {
                    let tear = cx.global_mut::<Tear>();
                    tear.phase = tear.phase.opened(true);
                }
                return;
            }
            // Release the source borrow before the new window paints peer panels.
            let opened = source
                .read_with(cx, |ui, _| {
                    anyhow::ensure!(
                        ui.workspace == workspace && ui.dragging_tab == Some(tab),
                        "Tab drag ended"
                    );
                    ui.prepare_workspace_window(workspace)
                })
                .and_then(|prepared| prepared)
                .and_then(|(connection, settings)| {
                    open_desktop(connection, settings, Some(display), Some(saved), false, cx)
                });
            let tear = cx.global_mut::<Tear>();
            tear.phase = tear.phase.opened(opened.is_ok());
            let grab = tear.grab;
            match opened {
                Ok(window) => {
                    tear.window = Some(window);
                    let _ = window.update(cx, |child, w, cx| {
                        child.tab_strip.tear_tab = Some(tab);
                        cx.notify();
                        tab_preview::pass_pointer(w, true);
                        tab_preview::place(w, grab);
                        tab_preview::set_shown(w, true);
                    });
                }
                Err(error) => eprintln!("Cannot open the torn-off tab window: {error:#}"),
            }
        });
    }

    /// A release where `tab` detaches: keep the live window and move the
    /// tab's session into it. Returns false when no live window is open, so
    /// the normal detach opens one.
    pub(super) fn commit_live_tear(
        &mut self,
        tab: u64,
        detach: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tear) = cx.try_global::<Tear>() else {
            return false;
        };
        if tear.tab != Some(tab) {
            close(cx);
            return false;
        }
        match tear.phase.release(detach) {
            Release::Detach => {
                // Drops a still deferred open before the normal detach opens one.
                close(cx);
                false
            }
            Release::Close => {
                close(cx);
                false
            }
            Release::Commit if !self.tab_detaches(tab) => {
                // The tab left meanwhile, or is the last one: `detach_tab` decides.
                close(cx);
                false
            }
            Release::Commit => {
                let tear = cx.global_mut::<Tear>();
                let grab = tear.grab;
                let Some(window) = tear.reset() else {
                    return false;
                };
                let shown = window.update(cx, |_, w, _| {
                    tab_preview::place(w, grab);
                    tab_preview::set_shown(w, true);
                    tab_preview::pass_pointer(w, false);
                    w.activate_window();
                });
                if shown.is_err() {
                    return false;
                }
                let result = self.finish_tab_detach(tab, window, None, cx);
                if result.is_err() {
                    // The tab stays here; the window must not linger on its session.
                    let _ = window.update(cx, |child, w, _| {
                        child.placement = None;
                        w.remove_window();
                    });
                }
                self.result(result, cx);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Float, Phase, Release, live_source};

    #[test]
    fn remote_sessions_keep_the_preview_until_release() {
        assert!(live_source(false, true));
        // A remote sign-in may send a Telegram code or prompt: never mid-drag.
        assert!(!live_source(true, true));
        // A Sessions hover preview is not the tab's own session.
        assert!(!live_source(false, false));
    }

    #[test]
    fn a_tear_off_opens_one_window_and_then_follows_it() {
        let (phase, step) = Phase::Idle.float();
        assert_eq!(step, Float::Open);
        // Moves before the deferred open do not open a second window.
        let (phase, step) = phase.float();
        assert_eq!(step, Float::Wait);
        let phase = phase.opened(true);
        assert_eq!(phase, Phase::Open { shown: true });
        assert_eq!(
            phase.float(),
            (Phase::Open { shown: true }, Float::Follow { reveal: false })
        );
    }

    #[test]
    fn returning_to_a_strip_or_target_hides_the_same_window_until_it_floats_again() {
        let (hidden, order_out) = Phase::Open { shown: true }.conceal();
        assert!(order_out);
        assert_eq!(hidden, Phase::Open { shown: false });
        // Concealing twice orders out once.
        assert_eq!(hidden.conceal(), (hidden, false));
        assert_eq!(
            hidden.float(),
            (Phase::Open { shown: true }, Float::Follow { reveal: true })
        );
    }

    #[test]
    fn an_open_no_longer_wanted_never_shows() {
        let (pending, _) = Phase::Idle.float();
        let (pending, order_out) = pending.conceal();
        assert!(!order_out);
        assert_eq!(pending.opened(true), Phase::Idle);
        // Floating again before it ran still opens it, once.
        let (pending, step) = pending.float();
        assert_eq!(step, Float::Wait);
        assert_eq!(pending.opened(true), Phase::Open { shown: true });
    }

    #[test]
    fn a_refused_window_falls_back_to_the_chip_for_the_rest_of_the_drag() {
        let failed = Phase::Opening { wanted: true }.opened(false);
        assert_eq!(failed, Phase::Failed);
        assert_eq!(failed.float(), (Phase::Failed, Float::Chip));
        assert_eq!(failed.release(true), Release::Detach);
    }

    #[test]
    fn only_a_detaching_release_keeps_the_window() {
        assert_eq!(Phase::Open { shown: true }.release(true), Release::Commit);
        // Hidden over a target, then released where the tab detaches after all.
        assert_eq!(Phase::Open { shown: false }.release(true), Release::Commit);
        assert_eq!(Phase::Open { shown: true }.release(false), Release::Close);
        // A pending open is dropped; the normal detach opens the window.
        assert_eq!(
            Phase::Opening { wanted: true }.release(true),
            Release::Detach
        );
        assert_eq!(Phase::Idle.release(true), Release::Detach);
    }
}
