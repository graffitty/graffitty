//! Servers a window left behind: still connected, but not shown.
//!
//! A computer's window shows one server at a time. Showing another one keeps
//! the server it leaves here, this computer's included, still connected.
//! Selecting the server again brings the same workspace back without signing
//! in. Phones keep a window per server instead.
use super::*;

/// The desktops kept, oldest first. Each returns to its own `host_window`.
#[derive(Default)]
struct Servers(Vec<Entity<Desktop>>);
impl Global for Servers {}

/// Every kept desktop that can be read now.
pub(crate) fn all(cx: &App) -> impl Iterator<Item = &Desktop> {
    cx.try_global::<Servers>().into_iter().flat_map(|servers| &servers.0).filter_map(|desktop| desktop.try_read(cx))
}

/// The kept desktop of the server `group` (`Desktop::session_group`),
/// connected or reconnecting.
pub(crate) fn find(group: &str, cx: &App) -> Option<Entity<Desktop>> {
    cx.try_global::<Servers>()?.0.iter()
        .find(|desktop| desktop.try_read(cx).is_some_and(|ui| ui.session_group() == group))
        .cloned()
}

/// [`find`], behind `window` only.
pub(crate) fn find_behind(window: AnyWindowHandle, group: &str, cx: &App) -> Option<Entity<Desktop>> {
    cx.try_global::<Servers>()?.0.iter()
        .find(|desktop| desktop.try_read(cx).is_some_and(|ui| ui.host_window == window && ui.session_group() == group))
        .cloned()
}

/// The kept desktops themselves, oldest first.
pub(crate) fn entities(cx: &App) -> Vec<Entity<Desktop>> {
    cx.try_global::<Servers>().map(|servers| servers.0.clone()).unwrap_or_default()
}

/// The kept desktop of the server at `descriptor`.
pub(crate) fn at(descriptor: &std::path::Path, cx: &App) -> Option<Entity<Desktop>> {
    entities(cx).into_iter().find(|desktop| desktop.try_read(cx).is_some_and(|ui| ui.connection.descriptor == descriptor))
}

/// The entity ID of a kept desktop.
pub(crate) fn entity_of(ui: &Desktop, cx: &App) -> Option<u64> {
    cx.try_global::<Servers>()?.0.iter()
        .find(|desktop| desktop.try_read(cx).is_some_and(|kept| std::ptr::eq(kept, ui)))
        .map(|desktop| desktop.entity_id().as_u64())
}

/// The kept desktop with this entity ID, which its palette rows carry.
pub(crate) fn by_entity(entity: u64, cx: &App) -> Option<Entity<Desktop>> {
    cx.try_global::<Servers>()?.0.iter().find(|desktop| desktop.entity_id().as_u64() == entity).cloned()
}

/// Whether `url` is connected behind a window.
pub(crate) fn connected(url: &str, cx: &App) -> bool {
    all(cx).any(|ui| ui.remote_url.as_deref() == Some(url) && !ui.messages.server_lost())
}

/// Ends the kept connection to `url`: the user disconnected it, or a window
/// signed in to that server again.
pub(crate) fn forget(url: &str, cx: &mut App) {
    if let Some(desktop) = find(url, cx) {
        remove(desktop.entity_id(), cx);
    }
}

fn remove(id: gpui::EntityId, cx: &mut App) {
    // Releasing a desktop updates globals: drop it after the list is free.
    let dropped = cx.default_global::<Servers>().0.extract_if(.., |desktop| desktop.entity_id() == id).collect::<Vec<_>>();
    drop(dropped);
    cx.refresh_windows();
}

/// A closed window takes the servers behind it along.
pub(super) fn window_closed(cx: &mut App) {
    let open: Vec<_> = cx.windows().iter().map(|window| window.window_id()).collect();
    let closed: Vec<_> = cx.try_global::<Servers>().into_iter().flat_map(|servers| &servers.0)
        .filter(|desktop| desktop.try_read(cx).is_some_and(|ui| !open.contains(&ui.host_window.window_id())))
        .map(Entity::entity_id)
        .collect();
    for id in closed {
        remove(id, cx);
    }
}

/// Shows another desktop in `window` with `show`. The one shown until now
/// stays connected, and hands over what belongs to the window: the owned
/// local server and the view of this computer.
pub(super) fn swap_root(window: WindowHandle<Desktop>, show: impl FnOnce(&mut Window, &mut App), cx: &mut App) -> Result<()> {
    let (home_view, owner, kept, left, flight) = window.update(cx, |previous, window, cx| {
        let flight = previous.leave_for_server();
        let left = previous.session_group().to_owned();
        let home_view = previous.leave_home(window);
        previous.prepare_monitor_close(cx);
        let owner = previous.connection.take_owner().or_else(|| previous.parked_server.take());
        let kept = previous.stays_connected(cx).then(|| {
            previous.go_to_background(window, cx);
            cx.entity()
        });
        if kept.is_none() {
            previous.sync_saved_views(window, cx, true);
        }
        show(window, cx);
        window.refresh();
        (home_view, owner, kept, left, flight)
    })?;
    // The window has one desktop per server: a new one replaces the kept one.
    let shown = window.read(cx).map(|ui| ui.session_group().to_owned())?;
    if let Some(replaced) = find_behind(window.into(), &shown, cx) {
        remove(replaced.entity_id(), cx);
    }
    if let Some(kept) = kept.filter(|_| left != shown) {
        cx.default_global::<Servers>().0.push(kept);
    }
    let _ = window.update(cx, |next, _, cx| {
        next.arrive(home_view);
        // Signing in to the same server again keeps the same content.
        if let Some(flight) = flight.filter(|_| left != shown) {
            let servers = next.session_list_rows(cx);
            let place = |group: &str| servers.as_array().into_iter().flatten().position(|server| server["id"] == group);
            next.arrive_from_server(flight, place(&shown) < place(&left));
        }
        if let Some(owner) = owner.and_then(|owner| next.connection.adopt_owner(owner)) {
            next.parked_server = Some(owner);
        }
    });
    Ok(())
}

/// Keeps a new desktop behind `window`. The one shown stays as it is, with
/// its keyboard focus, dialogs and dictation.
pub(super) fn add(
    window: WindowHandle<Desktop>,
    build: impl FnOnce(&mut Window, &mut Context<Desktop>) -> Desktop,
    cx: &mut App,
) -> Result<()> {
    let desktop = window.update(cx, |_, window, cx| {
        let focused = window.focused(cx);
        let desktop = cx.new(|cx| build(window, cx));
        desktop.update(cx, |ui, cx| ui.let_go_of_window(window, cx));
        // Building took the window's close button and keyboard.
        close::watch_close(window, cx);
        match focused {
            Some(focused) => focused.focus(window, cx),
            None => window.blur(cx),
        }
        desktop
    })?;
    cx.default_global::<Servers>().0.push(desktop);
    Ok(())
}

/// Brings a kept desktop back to its window, then runs `then` there.
pub(crate) fn present(
    desktop: Entity<Desktop>,
    then: impl FnOnce(&mut Desktop, &mut Window, &mut Context<Desktop>) -> Result<()>,
    cx: &mut App,
) {
    let id = desktop.entity_id();
    let Some(window) = desktop.read(cx).host_window.downcast::<Desktop>() else { return };
    let Ok(home) = window.read(cx).map(Desktop::return_point) else { return };
    cx.default_global::<Servers>().0.retain(|kept| kept.entity_id() != id);
    let shown = swap_root(window, |window, cx| window.show_root(desktop, cx), cx);
    if let Err(error) = shown {
        eprintln!("Could not show the server again: {error:#}");
        return;
    }
    let _ = window.update(cx, |ui, window, cx| {
        ui.local_return = home;
        ui.return_from_background(window, cx);
        window.activate_window();
        let result = then(ui, window, cx);
        ui.result(result, cx);
        cx.notify();
    });
}

impl Desktop {
    /// Whether leaving this desktop's window keeps its server connected.
    fn stays_connected(&self, cx: &App) -> bool {
        let remote = self.connection.client.is_remote();
        (!remote || self.remote_url.is_some())
            && !self.disconnecting
            && self.monitor.is_none()
            && (!self.messages.server_lost() || self.reconnecting)
            // Another window on the server keeps it connected. Each window
            // returns to its own view of this computer, though.
            && !(remote && self.other_desktops(cx).iter().any(|(_, other)| other.remote_url == self.remote_url))
    }

    /// Saves what the window showed, then lets go of it.
    fn go_to_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_saved_views(window, cx, true);
        self.save_docks(cx);
        self.let_go_of_window(window, cx);
    }

    /// The window's panels, dialogs, held input and videos.
    fn let_go_of_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.background_server = true;
        self.report_terminal_focus(false);
        #[cfg(target_os = "macos")]
        { self.pinch_monitor = None; }
        self.cancel_direct_touch(window, cx);
        self.cancel_drag_on_blur(cx);
        let released = self.cancel_terminal_pointer();
        self.result(released, cx);
        self.cancel_dock_drag(cx);
        self.pan = None;
        self.prefix = false;
        self.key_bindings.cancel();
        self.held.clear();
        self.ime_held.clear();
        self.terminal_presses.clear();
        self.tab_menu.open = false;
        self.close_palette();
        leave_dictation(self, window, cx);
        self.close_all_overlays(cx);
        self.docks.close_windows(cx);
        let dialogs = [
            self.servers.take().map(AnyWindowHandle::from),
            self.remote_access.window.take().map(AnyWindowHandle::from),
            self.monitor_dialog.take().map(AnyWindowHandle::from),
        ];
        cx.defer(move |cx| {
            for dialog in dialogs.into_iter().flatten() {
                let _ = dialog.update(cx, |_, window, _| window.remove_window());
            }
        });
        self.stream_background = true;
        let acks = self.release_all_video();
        let sent = self.send_video_acks(acks).and_then(|()| self.select(self.tab));
        self.result(sent, cx);
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        if let Some(scene) = &self.preview {
            scene.borrow_mut().release_inactive_gpu();
        }
    }

    fn return_from_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.background_server = false;
        #[cfg(target_os = "macos")]
        { self.pinch_monitor = framing::listen_for_pinch(window, cx); }
        close::watch_close(window, cx);
        // The world and the window's limits are this desktop's again.
        self.sync_background = true;
        self.sync_window = true;
        // The panels moved while another server was shown.
        if let Some(docks) = placement::saved_docks(cx) {
            self.restore_docks(&docks, window, cx);
        }
        self.focus.focus(window, cx);
        self.stream_background = false;
        let sent = self.select(self.tab);
        self.result(sent, cx);
        self.sync_active_view_menu(window, cx);
    }

    /// The server ended this kept connection for good: nothing to show.
    pub(super) fn leave_background(&mut self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        cx.defer(move |cx| remove(id, cx));
    }

    /// Whether this desktop is on the screen, in the active window.
    pub(super) fn looked_at(&self, cx: &App) -> bool {
        !self.background_server && cx.active_window() == Some(self.host_window)
    }
}
