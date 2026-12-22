//! Where a dropdown list floats beside its button (Godot's OptionButton popup).
//!
//! - It drops below the button at the button's width.
//! - It flips above when it does not fit below and there is more room above.
//! - It stays inside the safe area, and scrolls when shorter than its rows.
//!
//! Rectangles are `[x, y, width, height]` in logical pixels.

/// One row, at the touch target height.
pub const ROW: f32 = 48.;
/// Between rows.
pub const GAP: f32 = 4.;
/// Around the rows.
pub const PAD: f32 = 4.;
/// From the button to the list.
pub const OFFSET: f32 = 4.;
/// From the safe area's edges.
pub const MARGIN: f32 = 8.;

/// Where the list draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Opens upward because the room below is too short.
    pub above: bool,
    /// Shorter than its rows: the list scrolls.
    pub scroll: bool,
}

/// The list's natural height for `rows` rows.
pub fn content_height(rows: usize) -> f32 {
    rows as f32 * ROW + rows.saturating_sub(1) as f32 * GAP + 2. * PAD
}

/// Places a list `content` tall under `anchor`, flipped above it when it
/// does not fit below and there is more room above, and clamped inside `area`.
pub fn place(anchor: [f32; 4], content: f32, area: [f32; 4]) -> Placement {
    let [ax, ay, aw, ah] = anchor;
    let [left, top, width, height] = area;
    let (min_x, min_y) = (left + MARGIN, top + MARGIN);
    let (max_x, max_y) = ((left + width - MARGIN).max(min_x), (top + height - MARGIN).max(min_y));
    let w = aw.min(max_x - min_x).max(0.);
    let x = ax.min(max_x - w).max(min_x);
    let below = (max_y - (ay + ah + OFFSET)).max(0.);
    let over = (ay - OFFSET - min_y).max(0.);
    let above = content > below && over > below;
    let room = if above { over } else { below };
    // With less than one row of room on either side, cover the button instead.
    let room = if room >= content.min(ROW + 2. * PAD) { room } else { max_y - min_y };
    let h = content.min(room);
    let y = if above { ay - OFFSET - h } else { ay + ah + OFFSET };
    let y = y.min(max_y - h).max(min_y);
    Placement { x, y, w, h, above, scroll: h < content }
}

#[cfg(test)]
mod tests {
    use super::{MARGIN, OFFSET, content_height, place};

    const AREA: [f32; 4] = [0., 0., 400., 800.];

    #[test]
    fn the_list_drops_below_the_button_at_its_width() {
        let p = place([20., 100., 300., 48.], content_height(2), AREA);
        assert_eq!((p.x, p.y, p.w, p.h), (20., 100. + 48. + OFFSET, 300., content_height(2)));
        assert!(!p.above && !p.scroll);
    }

    #[test]
    fn near_the_bottom_it_flips_above_the_button() {
        let p = place([20., 700., 300., 48.], content_height(2), AREA);
        assert!(p.above);
        assert_eq!(p.y + p.h, 700. - OFFSET);
    }

    #[test]
    fn it_clamps_inside_the_safe_area_and_scrolls_when_short() {
        // Wider than the area and past its right edge.
        let p = place([300., 100., 600., 48.], content_height(2), [10., 40., 400., 800.]);
        assert_eq!((p.x, p.w), (10. + MARGIN, 400. - 2. * MARGIN));
        // Little room on either side: the taller side wins and the list scrolls.
        let p = place([20., 100., 300., 48.], content_height(6), [0., 0., 400., 300.]);
        assert!(!p.above && p.scroll);
        assert_eq!(p.y + p.h, 300. - MARGIN);
        // No row fits on either side: the list covers the button inside the area.
        let p = place([20., 30., 300., 240.], content_height(3), [0., 0., 400., 300.]);
        assert!(p.y >= MARGIN && p.y + p.h <= 300. - MARGIN);
    }
}
