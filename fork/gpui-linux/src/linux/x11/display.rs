use anyhow::Context as _;
use std::{
    cell::RefCell,
    rc::Rc,
};
use uuid::Uuid;
use x11rb::{
    connection::Connection as _,
    protocol::{
        randr::ConnectionExt as _,
        xproto::{AtomEnum, ConnectionExt as _},
    },
    xcb_ffi::XCBConnection,
};

use gpui::{Bounds, DisplayId, Pixels, PlatformDisplay, point, px, size};

/// One monitor of the X screen, or the whole screen when RandR names none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct X11Display {
    /// The monitor's RandR name, which stays while others come and go.
    id: u64,
    bounds: Bounds<Pixels>,
    /// `bounds` without the desktop's panels.
    usable: Bounds<Pixels>,
    uuid: Uuid,
    primary: bool,
}

/// The connected monitors, shared by the client and its windows. Read again
/// only when RandR reports a change: a window asks for its display often.
#[derive(Clone)]
pub(crate) struct X11Displays(Rc<RefCell<Vec<Rc<X11Display>>>>);

/// Device pixels of the X screen as points.
fn area([x, y, w, h]: [f32; 4], scale: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x / scale), px(y / scale)), size(px(w / scale), px(h / scale)))
}

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> f32 {
    let shared = a.intersect(&b).size;
    f32::from(shared.width).max(0.) * f32::from(shared.height).max(0.)
}

impl X11Displays {
    pub(crate) fn new(xcb: &XCBConnection, scale: f32, screen: usize) -> anyhow::Result<Self> {
        Ok(Self(Rc::new(RefCell::new(read(xcb, scale, screen)?))))
    }

    /// Reads the monitors again. Returns whether any of them changed.
    pub(crate) fn refresh(&self, xcb: &XCBConnection, scale: f32, screen: usize) -> anyhow::Result<bool> {
        let current = read(xcb, scale, screen)?;
        let changed = *self.0.borrow() != current;
        *self.0.borrow_mut() = current;
        Ok(changed)
    }

    pub(crate) fn all(&self) -> Vec<Rc<X11Display>> {
        self.0.borrow().clone()
    }

    pub(crate) fn primary(&self) -> Option<Rc<X11Display>> {
        let displays = self.0.borrow();
        displays.iter().find(|display| display.primary).or(displays.first()).cloned()
    }

    /// The monitor that shows most of `window`. One left outside every
    /// monitor has none, so the app brings it back to the primary one.
    pub(crate) fn of(&self, window: Bounds<Pixels>) -> Option<Rc<X11Display>> {
        most_of(&self.0.borrow(), window)
    }
}

fn most_of(displays: &[Rc<X11Display>], window: Bounds<Pixels>) -> Option<Rc<X11Display>> {
    displays
        .iter()
        .map(|display| (overlap(display.bounds, window), display))
        .filter(|(shared, _)| *shared > 0.)
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, display)| display.clone())
}

fn read(xcb: &XCBConnection, scale: f32, screen: usize) -> anyhow::Result<Vec<Rc<X11Display>>> {
    let root = xcb.setup().roots.get(screen).with_context(|| format!("No screen found with index {screen}"))?.root;
    let work = work_area(xcb, root).map(|rect| area(rect, scale));
    let usable = |bounds: Bounds<Pixels>| work.map(|work| bounds.intersect(&work)).filter(|b| b.size.width > px(0.) && b.size.height > px(0.)).unwrap_or(bounds);
    let monitors = xcb.randr_get_monitors(root, true).ok().and_then(|cookie| cookie.reply().ok()).map(|reply| reply.monitors).unwrap_or_default();
    let mut displays = Vec::new();
    for monitor in monitors.iter().filter(|m| m.width > 0 && m.height > 0) {
        let name = xcb.get_atom_name(monitor.name)?.reply()?.name;
        let bounds = area([monitor.x.into(), monitor.y.into(), monitor.width.into(), monitor.height.into()], scale);
        displays.push(Rc::new(X11Display {
            id: monitor.name.into(),
            bounds,
            usable: usable(bounds),
            uuid: Uuid::new_v5(&Uuid::NAMESPACE_DNS, &name),
            primary: monitor.primary,
        }));
    }
    if displays.is_empty() {
        let whole = xcb.get_geometry(root)?.reply()?;
        let bounds = area([0., 0., whole.width.into(), whole.height.into()], scale);
        displays.push(Rc::new(X11Display { id: screen as u64, bounds, usable: usable(bounds), uuid: Uuid::nil(), primary: true }));
    }
    Ok(displays)
}

/// `_NET_WORKAREA` of the first desktop, in device pixels.
fn work_area(xcb: &XCBConnection, root: u32) -> Option<[f32; 4]> {
    let atom = xcb.intern_atom(true, b"_NET_WORKAREA").ok()?.reply().ok()?.atom;
    let reply = xcb.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?;
    let values: Vec<f32> = reply.value32()?.map(|value| value as f32).collect();
    values.try_into().ok()
}

impl PlatformDisplay for X11Display {
    fn refresh_interval(&self) -> Option<std::time::Duration> {
        None
    }

    fn id(&self) -> DisplayId {
        DisplayId::new(self.id)
    }

    fn uuid(&self) -> anyhow::Result<Uuid> {
        Ok(self.uuid)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    fn visible_bounds(&self) -> Bounds<Pixels> {
        self.usable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u64, rect: [f32; 4]) -> Rc<X11Display> {
        let bounds = area(rect, 1.);
        Rc::new(X11Display { id, bounds, usable: bounds, uuid: Uuid::nil(), primary: id == 1 })
    }

    #[test]
    fn a_window_belongs_to_the_monitor_that_shows_most_of_it() {
        let both = [display(1, [0., 0., 1920., 1080.]), display(2, [1920., 0., 2560., 1440.])];
        let on = |rect| most_of(&both, area(rect, 1.)).map(|d| d.id);
        assert_eq!(on([100., 100., 800., 600.]), Some(1));
        assert_eq!(on([1700., 100., 800., 600.]), Some(2));
        // Its monitor was unplugged.
        assert_eq!(on([5000., 100., 800., 600.]), None);
    }
}
