//! Android views share a surface with the active workspace.
use gpui::{Bounds, Pixels, Point};

/// `bounds` on that surface: left, top, width and height in device pixels.
pub(crate) fn place(bounds: Bounds<Pixels>, origin: Point<Pixels>, scale: f32) -> [i32; 4] {
    let at = bounds.origin + origin;
    [at.x, at.y, bounds.size.width, bounds.size.height].map(|v| (f32::from(v) * scale).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn restore_ring_uses_the_surface_origin_once() {
        let bounds = Bounds::new(point(px(60.), px(55.)), size(px(20.), px(20.)));
        assert_eq!(place(bounds, point(px(8.), px(25.)), 1.5), [102, 120, 30, 30]);
    }
}
