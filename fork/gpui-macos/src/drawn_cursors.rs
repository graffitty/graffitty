//! Graffitty: the pointers macOS has no public cursor for, drawn like the
//! standard ones: black with a white edge, sharp at every scale. None of
//! them moves.
use block2::RcBlock;
use gpui::CursorStyle;
use objc2::{AnyThread, class, msg_send, rc::Retained, runtime::Bool};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSCompositingOperation, NSCursor, NSImage, NSLineCapStyle,
    NSLineJoinStyle,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::{cell::RefCell, collections::HashMap};

type At = (f64, f64);

/// The cursor for `Wait`, `Progress`, `Help` or `Move`.
pub(crate) fn drawn_cursor(style: CursorStyle) -> Retained<NSCursor> {
    thread_local!(static DRAWN: RefCell<HashMap<CursorStyle, Retained<NSCursor>>> = RefCell::default());
    DRAWN.with_borrow_mut(|drawn| drawn.entry(style).or_insert_with(|| draw(style)).clone())
}

fn draw(style: CursorStyle) -> Retained<NSCursor> {
    match style {
        CursorStyle::Move => cursor(NSSize::new(24., 24.), NSPoint::new(12., 12.), || {
            fill(&four_arrows((12., 12.)))
        }),
        CursorStyle::Wait => cursor(NSSize::new(20., 26.), NSPoint::new(10., 13.), || {
            fill(&hourglass((3., 3.), (14., 20.)))
        }),
        CursorStyle::Help => beside_arrow(question_mark),
        _ => beside_arrow(|at| fill(&hourglass(at, (9., 13.)))),
    }
}

fn cursor(size: NSSize, hot_spot: NSPoint, paint: impl Fn() + 'static) -> Retained<NSCursor> {
    let handler = RcBlock::new(move |_: NSRect| {
        paint();
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, true, &handler);
    NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, hot_spot)
}

/// The system's arrow with a small sign at its lower right.
fn beside_arrow(sign: impl Fn(At) + 'static) -> Retained<NSCursor> {
    // SAFETY: a class method without arguments. It gives nil, not the promised
    // cursor, before the application runs.
    let arrow: Option<Retained<NSCursor>> = unsafe { msg_send![class!(NSCursor), arrowCursor] };
    let Some(arrow) = arrow else {
        return cursor(NSSize::new(24., 24.), NSPoint::new(12., 12.), move || sign((7., 5.)));
    };
    let (image, hot_spot) = (arrow.image(), arrow.hotSpot());
    let shape = image.size();
    let size = NSSize::new(
        shape.width.max(hot_spot.x + 25.),
        shape.height.max(hot_spot.y + 27.),
    );
    cursor(size, hot_spot, move || {
        // SAFETY: there are no hints, whose type is the only requirement.
        unsafe {
            image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                NSRect::new(NSPoint::ZERO, shape),
                NSRect::ZERO,
                NSCompositingOperation::SourceOver,
                1.,
                true,
                None,
            )
        };
        sign((hot_spot.x + 13., hot_spot.y + 11.));
    })
}

fn polygon(points: impl IntoIterator<Item = At>) -> Retained<NSBezierPath> {
    let path = NSBezierPath::bezierPath();
    for (i, (x, y)) in points.into_iter().enumerate() {
        let point = NSPoint::new(x, y);
        if i == 0 { path.moveToPoint(point) } else { path.lineToPoint(point) }
    }
    path.closePath();
    path
}

fn fill(path: &NSBezierPath) {
    NSColor::whiteColor().setStroke();
    path.setLineWidth(2.5);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    path.stroke();
    NSColor::blackColor().setFill();
    path.fill();
}

fn four_arrows((x, y): At) -> Retained<NSBezierPath> {
    let up = [(-0.9, -0.9), (-0.9, -6.), (-3.5, -6.), (0., -10.), (3.5, -6.), (0.9, -6.)];
    polygon((0..4).flat_map(move |turns| {
        up.map(|point| {
            let (dx, dy) = (0..turns).fold(point, |(dx, dy), _| (-dy, dx));
            (x + dx, y + dy)
        })
    }))
}

fn hourglass((x, y): At, (w, h): At) -> Retained<NSBezierPath> {
    let (bar, waist, side) = (h * 0.12, w * 0.07, w * 0.1);
    let right = [
        (w, 0.),
        (w, bar),
        (w - side, bar),
        (w - side, h * 0.26),
        (w / 2. + waist, h / 2.),
        (w - side, h * 0.74),
        (w - side, h - bar),
        (w, h - bar),
        (w, h),
    ];
    let left = right.into_iter().rev().map(move |(px, py)| (w - px, py));
    polygon(right.into_iter().chain(left).map(move |(px, py)| (x + px, y + py)))
}

fn question_mark((x, y): At) {
    let at = |px: f64, py: f64| NSPoint::new(x + px, y + py);
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(at(0.5, 3.2));
    path.curveToPoint_controlPoint1_controlPoint2(at(4., 0.), at(0.5, 1.2), at(2., 0.));
    path.curveToPoint_controlPoint1_controlPoint2(at(7.5, 3.2), at(6., 0.), at(7.5, 1.3));
    path.curveToPoint_controlPoint1_controlPoint2(at(4., 8.), at(7.5, 5.6), at(4., 5.4));
    path.moveToPoint(at(4., 11.7));
    path.lineToPoint(at(4., 11.8));
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    for (width, color) in [(4.8, NSColor::whiteColor()), (2.3, NSColor::blackColor())] {
        color.setStroke();
        path.setLineWidth(width);
        path.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_cursors_paint_an_image_around_their_hot_spot() {
        for style in [CursorStyle::Wait, CursorStyle::Progress, CursorStyle::Help, CursorStyle::Move] {
            let cursor = drawn_cursor(style);
            let (image, hot_spot) = (cursor.image(), cursor.hotSpot());
            let size = image.size();
            assert!(size.width <= 48. && size.height <= 48., "{style:?} is {size:?}");
            assert!((0. ..size.width).contains(&hot_spot.x) && (0. ..size.height).contains(&hot_spot.y));
            assert!(image.TIFFRepresentation().is_some(), "{style:?} draws");
        }
    }
}
