//! Android views share a surface with the active workspace. Their parent
//! clips the visible rectangle, leaving the inner text's wrap width intact.
use gpui::{Bounds, Pixels, Point};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct Placement {
    pub clip: [i32; 4],
    pub content: [i32; 4],
}

pub(crate) fn place(
    bounds: Bounds<Pixels>,
    mask: Bounds<Pixels>,
    origin: Point<Pixels>,
    scale: f32,
) -> Placement {
    let pixels = |v: Pixels| (f32::from(v) * scale).round() as i32;
    let clip = mask.intersect(&bounds);
    let at = clip.origin + origin;
    Placement {
        clip: [
            pixels(at.x),
            pixels(at.y),
            pixels(clip.size.width).max(0),
            pixels(clip.size.height).max(0),
        ],
        content: [
            pixels(bounds.origin.x - clip.origin.x),
            pixels(bounds.origin.y - clip.origin.y),
            pixels(bounds.size.width),
            pixels(bounds.size.height),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn lifted_reader_clips_and_keeps_its_wrap_width() {
        let bounds = Bounds::new(point(px(4.), px(8.)), size(px(300.), px(100.)));
        let mask = Bounds::new(point(px(14.), px(28.)), size(px(180.), px(170.)));
        let placement = place(bounds, mask, point(px(5.), px(10.)), 2.);
        assert_eq!(placement.clip, [38, 76, 360, 160]);
        assert_eq!(placement.content, [-20, -40, 600, 200]);
    }

    #[test]
    fn restore_ring_uses_the_surface_origin_once() {
        let bounds = Bounds::new(point(px(60.), px(55.)), size(px(20.), px(20.)));
        assert_eq!(
            place(bounds, bounds, point(px(8.), px(25.)), 1.5).clip,
            [102, 120, 30, 30]
        );
    }
}
