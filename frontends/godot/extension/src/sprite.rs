//! Godot adapter for the shared sprite glyphs in `graffitty_terminal_core::sprite`.

use graffitty_terminal_core::sprite::{self, Canvas};
use graffitty_terminal_core::vt::style::Underline;
use godot::classes::RenderingServer;
use godot::prelude::*;

struct Item(Rid);

fn color(c: sprite::Color) -> Color {
    Color::from_rgba(c.r, c.g, c.b, c.a)
}

impl Canvas for Item {
    fn rect(&mut self, [x, y, w, h]: [f32; 4], c: sprite::Color) {
        RenderingServer::singleton().canvas_item_add_rect(self.0, Rect2::new(Vector2::new(x, y), Vector2::new(w, h)), color(c));
    }
    fn polygon(&mut self, points: &[(f32, f32)], c: sprite::Color) {
        let points: PackedVector2Array = points.iter().map(|&(x, y)| Vector2::new(x, y)).collect();
        RenderingServer::singleton().canvas_item_add_polygon(self.0, &points, &PackedColorArray::from([color(c)]));
    }
    fn stroke(&mut self, points: &[(f32, f32)], c: sprite::Color, width: f32) {
        let points: PackedVector2Array = points.iter().map(|&(x, y)| Vector2::new(x, y)).collect();
        RenderingServer::singleton()
            .canvas_item_add_polyline_ex(self.0, &points, &PackedColorArray::from([color(c)]))
            .width(width)
            .antialiased(true)
            .done();
    }
}

fn shared(cell: Rect2, fg: Color) -> (sprite::Cell, sprite::Color) {
    (
        sprite::Cell { x: cell.position.x, y: cell.position.y, w: cell.size.x, h: cell.size.y },
        sprite::Color { r: fg.r, g: fg.g, b: fg.b, a: fg.a },
    )
}

/// Draw `cp` procedurally into `cell`; false means it is not a sprite
/// codepoint and the caller renders it as a font glyph instead.
pub fn draw(canvas: Rid, cell: Rect2, fg: Color, thick: f32, cp: u32) -> bool {
    let (cell, fg) = shared(cell, fg);
    sprite::draw(&mut Item(canvas), cell, fg, thick, cp)
}

/// Text underline in one of the SGR 4:x styles, cell-perfect so neighbors tile.
pub fn underline(canvas: Rid, cell: Rect2, color: Color, thick: f32, y: f32, style: Underline) {
    let (cell, color) = shared(cell, color);
    sprite::underline(&mut Item(canvas), cell, color, thick, y, style)
}
