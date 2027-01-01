//! Glyphs drawn as cell-perfect geometry instead of font glyphs: fills, box
//! lines, braille, prompt separators. Fonts do not know the cell box and
//! leave seams; tables and shapes mirror ghostty's sprite font.
//!
//! Drawing happens in pixels relative to the cell origin, through a
//! frontend's [`Canvas`].

use crate::vt::style::Underline;

/// Straight (not premultiplied) RGBA in 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A cell's rectangle in the canvas's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The three primitives a frontend provides, in canvas pixels.
pub trait Canvas {
    /// Fill `[x, y, w, h]`.
    fn rect(&mut self, rect: [f32; 4], color: Color);
    /// Fill a convex or simple polygon, without antialiasing.
    fn polygon(&mut self, points: &[(f32, f32)], color: Color);
    /// Stroke an open polyline, antialiased, with butt caps.
    fn stroke(&mut self, points: &[(f32, f32)], color: Color, width: f32);
}

/// Whether [`draw`] paints `cp` itself instead of leaving it to the font.
pub fn covers(cp: u32) -> bool {
    matches!(cp, 0x2500..=0x259f | 0x1fb00..=0x1fb3b | 0x25e2..=0x25e5 | 0x2800..=0x28ff | 0xe0b0..=0xe0bf)
}

/// Draw `cp` procedurally into `cell`; false means it is not a sprite
/// codepoint and the caller renders it as a font glyph instead. `thick`
/// is the base stroke width (the font's underline thickness).
pub fn draw(canvas: &mut dyn Canvas, cell: Cell, fg: Color, thick: f32, cp: u32) -> bool {
    let (w, h) = (cell.w, cell.h);
    match cp {
        0x2500..=0x257f => draw_box(canvas, cell, None, fg, thick, cp),
        0x2580..=0x259f | 0x1fb00..=0x1fb3b => draw_block(canvas, cell, fg, cp),
        // ◢◣◤◥: solid corner triangles.
        0x25e2 => polygon(canvas, cell, &[(w, 0.0), (w, h), (0.0, h)], fg),
        0x25e3 => polygon(canvas, cell, &[(0.0, 0.0), (w, h), (0.0, h)], fg),
        0x25e4 => polygon(canvas, cell, &[(0.0, 0.0), (w, 0.0), (0.0, h)], fg),
        0x25e5 => polygon(canvas, cell, &[(0.0, 0.0), (w, 0.0), (w, h)], fg),
        0x2800..=0x28ff => draw_braille(canvas, cell, fg, cp),
        0xe0b0..=0xe0bf => draw_powerline(canvas, cell, fg, thick, cp),
        _ => return false,
    }
    true
}

/// Draw a Box Drawing glyph (`U+2500..=U+257F`) with outer edges snapped to
/// `cell` (so adjacent cells join gaplessly on whole pixels) and internal
/// strokes centred at exact `center` (`[cx, cy]` relative to `cell`'s origin)
/// with continuous stroke width `thick`.
pub fn draw_box_aligned(
    canvas: &mut dyn Canvas,
    cell: Cell,
    center: [f32; 2],
    fg: Color,
    thick: f32,
    cp: u32,
) -> bool {
    if !(0x2500..=0x257f).contains(&cp) {
        return false;
    }
    draw_box(canvas, cell, Some(center), fg, thick, cp);
    true
}

/// Text underline in one of the SGR 4:x styles, cell-perfect so neighbors
/// tile. `y` is the top of the single underline in cell pixels. Shapes
/// mirror ghostty's sprite font, clamped inside the cell.
pub fn underline(canvas: &mut dyn Canvas, cell: Cell, color: Color, thick: f32, y: f32, style: Underline) {
    let (w, h) = (cell.w, cell.h);
    match style {
        Underline::None => {}
        Underline::Double => {
            // A line above and below the single position, gap in between.
            let yy = y.min(h - 2.0 * thick).max(thick);
            rect(canvas, cell, 0.0, yy - thick, w, yy, color);
            rect(canvas, cell, 0.0, yy + thick, w, yy + 2.0 * thick, color);
        }
        Underline::Dotted => {
            // Square dots sized like ghostty's, spaced to match their size.
            let d = (1.414 * thick).round().max(1.0);
            let count = (w / (2.0 * d))
                .ceil()
                .min((w / (1.5 * d)).floor())
                .min((w / (d + 1.0)).floor())
                .max(1.0);
            let yy = y.min(h - d);
            let slot = w / count;
            for i in 0..count as usize {
                let x = (slot * (i as f32 + 0.5) - d / 2.0).round();
                rect(canvas, cell, x, yy, x + d, yy + d, color);
            }
        }
        Underline::Dashed => {
            // Thirds: dash, gap, dash. The last dash clips at the cell edge.
            let dash_w = (w / 3.0).floor() + 1.0;
            rect(canvas, cell, 0.0, y, dash_w, y + thick, color);
            rect(
                canvas,
                cell,
                2.0 * dash_w,
                y,
                w.min(3.0 * dash_w),
                y + thick,
                color,
            );
        }
        Underline::Curly => {
            // One wave cycle per cell so neighbors connect, peak at the
            // center, curvature 0.4 like ghostty.
            let a = w / std::f32::consts::PI;
            let top = y.min(h - a - thick).max(0.0);
            let bottom = top + a;
            let (c, r) = (0.5 * w, 0.4);
            let mut points = Vec::with_capacity(17);
            let up = ((0.0, bottom), (c * r, bottom), (c - c * r, top), (c, top));
            let down = ((c, top), (c + c * r, top), (w - c * r, bottom), (w, bottom));
            for i in 0..=8 {
                points.push(cubic(up.0, up.1, up.2, up.3, i as f32 / 8.0));
            }
            for i in 1..=8 {
                points.push(cubic(down.0, down.1, down.2, down.3, i as f32 / 8.0));
            }
            stroke(canvas, cell, &points, color, thick);
        }
        // Single, and any future style, as the plain line.
        _ => rect(canvas, cell, 0.0, y, w, y + thick, color),
    }
}

/// Quadrant bits tl=1, tr=2, bl=4, br=8, indexed from U+2596 (▖▗▘▙▚▛▜▝▞▟).
const QUADS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];

/// Coverage of a uniform shade block, independent of foreground opacity.
pub fn shade_coverage(cp: u32) -> Option<f32> {
    match cp {
        0x2591..=0x2593 => Some(((cp - 0x2590) * 64) as f32 / 255.0),
        _ => None,
    }
}

/// Solid mosaic fills: Block Elements (U+2580..=U+259F) and the sextants
/// of Symbols for Legacy Computing (U+1FB00..=U+1FB3B). All pure rects,
/// boundaries rounded to whole pixels so they tile exactly.
fn draw_block(canvas: &mut dyn Canvas, cell: Cell, fg: Color, cp: u32) {
    let mut alpha = 1.0;
    let mut parts = [[0.0_f32; 4]; 6];
    let mut n = 1;
    match cp {
        // Upper half and eighth.
        0x2580 => parts[0] = [0.0, 0.0, 1.0, 0.5],
        0x2594 => parts[0] = [0.0, 0.0, 1.0, 0.125],
        // Lower blocks rising in eighths up to the full block.
        0x2581..=0x2588 => parts[0] = [0.0, 1.0 - (cp - 0x2580) as f32 / 8.0, 1.0, 1.0],
        // Left blocks shrinking in eighths.
        0x2589..=0x258f => parts[0] = [0.0, 0.0, (0x2590 - cp) as f32 / 8.0, 1.0],
        // Right half and eighth.
        0x2590 => parts[0] = [0.5, 0.0, 1.0, 1.0],
        0x2595 => parts[0] = [0.875, 0.0, 1.0, 1.0],
        // Shades: uniform alpha fills of 0x40/0x80/0xC0.
        0x2591..=0x2593 => {
            alpha = shade_coverage(cp).unwrap();
            parts[0] = [0.0, 0.0, 1.0, 1.0];
        }
        0x2596..=0x259f => {
            let quads = QUADS[(cp - 0x2596) as usize];
            n = 0;
            for (bit, x, y) in [(1, 0.0, 0.0), (2, 0.5, 0.0), (4, 0.0, 0.5), (8, 0.5, 0.5)] {
                if quads & bit != 0 {
                    parts[n] = [x, y, x + 0.5, y + 0.5];
                    n += 1;
                }
            }
        }
        // Sextants: a 2x3 fill grid in the codepoint bits. The encoding
        // skips the patterns that exist elsewhere (empty, ▌, ▐, █).
        0x1fb00..=0x1fb3b => {
            let idx = cp - 0x1fb00;
            let bits = idx + idx / 0x14 + 1;
            n = 0;
            for row in 0..3 {
                for col in 0..2 {
                    if bits & (1 << (row * 2 + col)) != 0 {
                        let (x, y) = (col as f32 * 0.5, row as f32 / 3.0);
                        parts[n] = [x, y, x + 0.5, y + 1.0 / 3.0];
                        n += 1;
                    }
                }
            }
        }
        _ => return,
    }

    let color = Color {
        a: fg.a * alpha,
        ..fg
    };
    for [x0, y0, x1, y1] in &parts[..n] {
        let px = |f: f32, size: f32| (f * size).round();
        rect(
            canvas,
            cell,
            px(*x0, cell.w),
            px(*y0, cell.h),
            px(*x1, cell.w),
            px(*y1, cell.h),
            color,
        );
    }
}

const NONE: u8 = 0;
const LIGHT: u8 = 1;
const HEAVY: u8 = 2;
const DOUBLE: u8 = 3;

/// Per-codepoint spec: 2 bits per arm, up | right<<2 | down<<4 | left<<6.
/// Zeroes are the specials handled before the table (dashes, arcs,
/// diagonals).
///
/// Derived from the upstream table and verified entry by entry; re-derive
/// from there instead of hand-editing.
#[rustfmt::skip]
const LINES: [u8; 128] = [
    68, 136, 17, 34, 0, 0, 0, 0,
    0, 0, 0, 0, 20, 24, 36, 40,
    80, 144, 96, 160, 5, 9, 6, 10,
    65, 129, 66, 130, 21, 25, 22, 37,
    38, 26, 41, 42, 81, 145, 82, 97,
    98, 146, 161, 162, 84, 148, 88, 152,
    100, 164, 104, 168, 69, 133, 73, 137,
    70, 134, 74, 138, 85, 149, 89, 153,
    86, 101, 102, 150, 90, 165, 105, 154,
    169, 166, 106, 170, 0, 0, 0, 0,
    204, 51, 28, 52, 60, 208, 112, 240,
    13, 7, 15, 193, 67, 195, 29, 55,
    63, 209, 115, 243, 220, 116, 252, 205,
    71, 207, 221, 119, 255, 0, 0, 0,
    0, 0, 0, 0, 64, 1, 4, 16,
    128, 2, 8, 32, 72, 33, 132, 18,
];

/// Box Drawing (U+2500..=U+257F): lines from each cell edge to the
/// center, plus dashed, arc and diagonal specials.
fn draw_box(
    canvas: &mut dyn Canvas,
    cell: Cell,
    center: Option<[f32; 2]>,
    fg: Color,
    thick: f32,
    cp: u32,
) {
    let light = if center.is_some() {
        thick.max(1.0)
    } else {
        (thick.round() as i32).max(1) as f32
    };
    let heavy = light * 2.0;
    let spaced = light.max(4.0);
    match cp {
        0x2504 => dash(canvas, cell, center, fg, 3, light, spaced, false),
        0x2505 => dash(canvas, cell, center, fg, 3, heavy, spaced, false),
        0x2506 => dash(canvas, cell, center, fg, 3, light, spaced, true),
        0x2507 => dash(canvas, cell, center, fg, 3, heavy, spaced, true),
        0x2508 => dash(canvas, cell, center, fg, 4, light, spaced, false),
        0x2509 => dash(canvas, cell, center, fg, 4, heavy, spaced, false),
        0x250a => dash(canvas, cell, center, fg, 4, light, spaced, true),
        0x250b => dash(canvas, cell, center, fg, 4, heavy, spaced, true),
        0x254c => dash(canvas, cell, center, fg, 2, light, light, false),
        0x254d => dash(canvas, cell, center, fg, 2, heavy, heavy, false),
        0x254e => dash(canvas, cell, center, fg, 2, light, heavy, true),
        0x254f => dash(canvas, cell, center, fg, 2, heavy, heavy, true),
        // ╭╮╯╰: the sign pair picks which two edges the elbow connects.
        0x256d => arc(canvas, cell, center, fg, light, (1.0, 1.0)),
        0x256e => arc(canvas, cell, center, fg, light, (-1.0, 1.0)),
        0x256f => arc(canvas, cell, center, fg, light, (-1.0, -1.0)),
        0x2570 => arc(canvas, cell, center, fg, light, (1.0, -1.0)),
        0x2571 => diagonal(canvas, cell, fg, light, true),
        0x2572 => diagonal(canvas, cell, fg, light, false),
        0x2573 => {
            diagonal(canvas, cell, fg, light, true);
            diagonal(canvas, cell, fg, light, false);
        }
        _ => lines_char(canvas, cell, center, fg, light, LINES[(cp - 0x2500) as usize]),
    }
}

/// One codepoint of intersecting lines; each arm runs from its edge to a stop
/// chosen so joints meet flush, doubles leaving a gap for arms that pass
/// through.
///
/// Arms overlap at the center, which double-composites faint (translucent)
/// colors there; accepted as niche. Straight-through aligned strokes emit one
/// span so antialiased edges stay uniform across the cell.
fn lines_char(
    canvas: &mut dyn Canvas,
    cell: Cell,
    center: Option<[f32; 2]>,
    fg: Color,
    light: f32,
    spec: u8,
) {
    let heavy = light * 2.0;
    let (up, right) = (spec & 3, (spec >> 2) & 3);
    let (down, left) = ((spec >> 4) & 3, (spec >> 6) & 3);

    let (w, h, h_light_top, h_light_bottom, h_heavy_top, h_heavy_bottom, h_double_top, h_double_bottom,
         v_light_left, v_light_right, v_heavy_left, v_heavy_right, v_double_left, v_double_right) =
        if let Some([cx, cy]) = center {
            let (w, h) = (cell.w, cell.h);
            let h_light_top = (cy - light * 0.5).clamp(0.0, (h - light).max(0.0));
            let h_light_bottom = (h_light_top + light).min(h);
            let h_heavy_top = (cy - light).clamp(0.0, (h - heavy).max(0.0));
            let h_heavy_bottom = (h_heavy_top + heavy).min(h);
            let h_double_top = (h_light_top - light).max(0.0);
            let h_double_bottom = (h_light_bottom + light).min(h);
            let v_light_left = (cx - light * 0.5).clamp(0.0, (w - light).max(0.0));
            let v_light_right = (v_light_left + light).min(w);
            let v_heavy_left = (cx - light).clamp(0.0, (w - heavy).max(0.0));
            let v_heavy_right = (v_heavy_left + heavy).min(w);
            let v_double_left = (v_light_left - light).max(0.0);
            let v_double_right = (v_light_right + light).min(w);
            (w, h, h_light_top, h_light_bottom, h_heavy_top, h_heavy_bottom, h_double_top, h_double_bottom,
             v_light_left, v_light_right, v_heavy_left, v_heavy_right, v_double_left, v_double_right)
        } else {
            let (wi, hi, li) = (cell.w as i32, cell.h as i32, light as i32);
            let hi_heavy = li * 2;
            let h_light_top = ((hi - li) / 2).max(0);
            let h_light_bottom = h_light_top + li;
            let h_heavy_top = ((hi - hi_heavy) / 2).max(0);
            let h_heavy_bottom = h_heavy_top + hi_heavy;
            let h_double_top = (h_light_top - li).max(0);
            let h_double_bottom = h_light_bottom + li;
            let v_light_left = ((wi - li) / 2).max(0);
            let v_light_right = v_light_left + li;
            let v_heavy_left = ((wi - hi_heavy) / 2).max(0);
            let v_heavy_right = v_heavy_left + hi_heavy;
            let v_double_left = (v_light_left - li).max(0);
            let v_double_right = v_light_right + li;
            (wi as f32, hi as f32, h_light_top as f32, h_light_bottom as f32, h_heavy_top as f32,
             h_heavy_bottom as f32, h_double_top as f32, h_double_bottom as f32, v_light_left as f32,
             v_light_right as f32, v_heavy_left as f32, v_heavy_right as f32, v_double_left as f32,
             v_double_right as f32)
        };

    let mut arm = |x0: f32, y0: f32, x1: f32, y1: f32| {
        rect(canvas, cell, x0, y0, x1, y1, fg);
    };

    if center.is_some() {
        if up == NONE && down == NONE && left == right && left != NONE {
            match left {
                LIGHT => arm(0.0, h_light_top, w, h_light_bottom),
                HEAVY => arm(0.0, h_heavy_top, w, h_heavy_bottom),
                DOUBLE => {
                    arm(0.0, h_double_top, w, h_light_top);
                    arm(0.0, h_light_bottom, w, h_double_bottom);
                }
                _ => {}
            }
            return;
        }
        if left == NONE && right == NONE && up == down && up != NONE {
            match up {
                LIGHT => arm(v_light_left, 0.0, v_light_right, h),
                HEAVY => arm(v_heavy_left, 0.0, v_heavy_right, h),
                DOUBLE => {
                    arm(v_double_left, 0.0, v_light_left, h);
                    arm(v_light_right, 0.0, v_double_right, h);
                }
                _ => {}
            }
            return;
        }
    }

    // Where an arm stops: past the crossing stroke for heavy neighbors,
    // at the double outer edge, at the light far side, or short of the
    // center when a lone opposing arm passes through.
    let stop = |a: u8, b: u8, this: u8, other: u8, near: f32, mid: f32, far: f32, dbl: f32| {
        if a == HEAVY || b == HEAVY {
            far
        } else if a != b || this == other {
            if a == DOUBLE || b == DOUBLE { dbl } else { mid }
        } else if a == NONE && b == NONE {
            mid
        } else {
            near
        }
    };
    #[rustfmt::skip]
    let up_bottom = stop(left, right, down, up,
        h_light_top, h_light_bottom, h_heavy_bottom, h_double_bottom);
    #[rustfmt::skip]
    let down_top = stop(left, right, up, down,
        h_light_bottom, h_light_top, h_heavy_top, h_double_top);
    #[rustfmt::skip]
    let left_right = stop(up, down, left, right,
        v_light_left, v_light_right, v_heavy_right, v_double_right);
    #[rustfmt::skip]
    let right_left = stop(up, down, right, left,
        v_light_right, v_light_left, v_heavy_left, v_double_left);

    match up {
        LIGHT => arm(v_light_left, 0.0, v_light_right, up_bottom),
        HEAVY => arm(v_heavy_left, 0.0, v_heavy_right, up_bottom),
        DOUBLE => {
            let lb = if left == DOUBLE {
                h_light_top
            } else {
                up_bottom
            };
            let rb = if right == DOUBLE {
                h_light_top
            } else {
                up_bottom
            };
            arm(v_double_left, 0.0, v_light_left, lb);
            arm(v_light_right, 0.0, v_double_right, rb);
        }
        _ => {}
    }
    match right {
        LIGHT => arm(right_left, h_light_top, w, h_light_bottom),
        HEAVY => arm(right_left, h_heavy_top, w, h_heavy_bottom),
        DOUBLE => {
            let tl = if up == DOUBLE {
                v_light_right
            } else {
                right_left
            };
            let bl = if down == DOUBLE {
                v_light_right
            } else {
                right_left
            };
            arm(tl, h_double_top, w, h_light_top);
            arm(bl, h_light_bottom, w, h_double_bottom);
        }
        _ => {}
    }
    match down {
        LIGHT => arm(v_light_left, down_top, v_light_right, h),
        HEAVY => arm(v_heavy_left, down_top, v_heavy_right, h),
        DOUBLE => {
            let lt = if left == DOUBLE {
                h_light_bottom
            } else {
                down_top
            };
            let rt = if right == DOUBLE {
                h_light_bottom
            } else {
                down_top
            };
            arm(v_double_left, lt, v_light_left, h);
            arm(v_light_right, rt, v_double_right, h);
        }
        _ => {}
    }
    match left {
        LIGHT => arm(0.0, h_light_top, left_right, h_light_bottom),
        HEAVY => arm(0.0, h_heavy_top, left_right, h_heavy_bottom),
        DOUBLE => {
            let tr = if up == DOUBLE {
                v_light_left
            } else {
                left_right
            };
            let br = if down == DOUBLE {
                v_light_left
            } else {
                left_right
            };
            arm(0.0, h_double_top, tr, h_light_top);
            arm(0.0, h_light_bottom, br, h_double_bottom);
        }
        _ => {}
    }
}

/// Dashes sized so the pattern tiles seamlessly cell to cell: one gap per
/// dash, half gaps at the sides horizontally, a full trailing gap
/// vertically; leftover pixels widen dashes, not gaps.
fn dash(
    canvas: &mut dyn Canvas,
    cell: Cell,
    center: Option<[f32; 2]>,
    fg: Color,
    count: i32,
    thick: f32,
    gap: f32,
    vertical: bool,
) {
    let (w, h) = (cell.w as i32, cell.h as i32);
    let dim = if vertical { h } else { w };
    let cross_f = if vertical { cell.w } else { cell.h };
    let (lo, hi) = if let Some([cx, cy]) = center {
        let mid = ((if vertical { cx } else { cy }) - thick * 0.5).clamp(0.0, (cross_f - thick).max(0.0));
        (mid, (mid + thick).min(cross_f))
    } else {
        let cross = if vertical { w } else { h };
        let t = thick as i32;
        let mid = (cross - t) / 2;
        (mid as f32, (mid + t) as f32)
    };
    let mut seg = |from: i32, to: i32| {
        let (a, b) = (from as f32, to as f32);
        if vertical {
            rect(canvas, cell, lo, a, hi, b, fg);
        } else {
            rect(canvas, cell, a, lo, b, hi, fg);
        }
    };
    if dim < 2 * count {
        // No room for the pattern; solid line instead.
        return seg(0, dim);
    }
    let gap = (gap.round() as i32).max(1).min(dim / (2 * count));
    let total_dash = dim - count * gap;
    let dash_len = total_dash / count;
    let mut extra = total_dash % count;

    let mut pos = if vertical { 0 } else { gap / 2 };
    for _ in 0..count {
        let mut end = pos + dash_len;
        if extra > 0 {
            extra -= 1;
            end += 1;
        }
        seg(pos, end);
        pos = end + gap;
    }
}

/// Quarter-turn corner: straight runs from two edges joined by a bezier
/// bend around the center, stroked at light thickness. `dir` is the
/// (x, y) sign of the two edges the arc connects.
fn arc(
    canvas: &mut dyn Canvas,
    cell: Cell,
    center: Option<[f32; 2]>,
    fg: Color,
    light: f32,
    dir: (f32, f32),
) {
    let (w, h) = (cell.w, cell.h);
    let (sx, sy) = dir;
    let (cx, cy) = match center {
        Some([cx, cy]) => (cx, cy),
        None => {
            let li = light as i32;
            let half = li as f32 / 2.0;
            (((cell.w as i32 - li) / 2) as f32 + half, ((cell.h as i32 - li) / 2) as f32 + half)
        }
    };
    let r = w.min(h) / 2.0;
    // Fraction from the center for the bend's control points.
    let s = 0.25;

    let mut points = Vec::with_capacity(12);
    points.push((cx, if sy > 0.0 { h } else { 0.0 }));
    let p0 = (cx, cy + sy * r);
    let c1 = (cx, cy + sy * s * r);
    let c2 = (cx + sx * s * r, cy);
    let p1 = (cx + sx * r, cy);
    for i in 0..=8 {
        points.push(cubic(p0, c1, c2, p1, i as f32 / 8.0));
    }
    points.push((if sx > 0.0 { w } else { 0.0 }, cy));
    stroke(canvas, cell, &points, fg, light);
}

/// Corner-to-corner light line, overshooting slightly along the slope so
/// diagonals in adjacent cells connect. `up` slants like ╱.
fn diagonal(canvas: &mut dyn Canvas, cell: Cell, fg: Color, light: f32, up: bool) {
    let (w, h) = (cell.w, cell.h);
    let sx = (w / h).min(1.0) * 0.5;
    let sy = (h / w).min(1.0) * 0.5;
    let (from, to) = if up {
        ((w + sx, -sy), (-sx, h + sy))
    } else {
        ((-sx, -sy), (w + sx, h + sy))
    };
    stroke(canvas, cell, &[from, to], fg, light);
}

/// Codepoint bit -> (column, row) of the dot it controls.
#[rustfmt::skip]
const DOTS: [(usize, usize); 8] = [
    (0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3),
];

/// Braille (U+2800..=U+28FF): a 2x4 grid of square dots encoded in the
/// codepoint bits. Spare pixels go first to dot size, then margins, then
/// spacing, so dots stay visible at tiny cells.
fn draw_braille(canvas: &mut dyn Canvas, cell: Cell, fg: Color, cp: u32) {
    let (w, h) = (cell.w as i32, cell.h as i32);
    let mut dot = (w / 4).min(h / 8);
    let mut x_spacing = w / 4;
    let mut y_spacing = h / 8;
    let mut x_margin = x_spacing / 2;
    let mut y_margin = y_spacing / 2;
    let mut x_left = w - 2 * x_margin - x_spacing - 2 * dot;
    let mut y_left = h - 2 * y_margin - 3 * y_spacing - 4 * dot;

    if x_left >= 2 && y_left >= 4 && dot == 0 {
        dot += 1;
        x_left -= 2;
        y_left -= 4;
    }
    if x_left >= 2 && x_margin == 0 {
        x_margin = 1;
        x_left -= 2;
    }
    if y_left >= 2 && y_margin == 0 {
        y_margin = 1;
        y_left -= 2;
    }
    if x_left >= 1 {
        x_spacing += 1;
        x_left -= 1;
    }
    if y_left >= 3 {
        y_spacing += 1;
        y_left -= 3;
    }
    if x_left >= 2 {
        x_margin += 1;
        x_left -= 2;
    }
    if y_left >= 2 {
        y_margin += 1;
        y_left -= 2;
    }
    if x_left >= 2 && y_left >= 4 {
        dot += 1;
    }

    let xs = [x_margin, x_margin + dot + x_spacing];
    let mut ys = [y_margin; 4];
    for i in 1..4 {
        ys[i] = ys[i - 1] + dot + y_spacing;
    }

    for (bit, (col, row)) in DOTS.iter().enumerate() {
        if cp & (1 << bit) != 0 {
            let (x, y) = (xs[*col] as f32, ys[*row] as f32);
            rect(canvas, cell, x, y, x + dot as f32, y + dot as f32, fg);
        }
    }
}

/// Powerline (U+E0B0..=U+E0BF): prompt segment glyphs that must butt
/// flush against the neighboring cell.
fn draw_powerline(canvas: &mut dyn Canvas, cell: Cell, fg: Color, thick: f32, cp: u32) {
    let (w, h) = (cell.w, cell.h);
    let light = (thick.round() as i32).max(1);
    match cp {
        // Solid and outlined arrows pointing right/left.
        0xe0b0 => polygon(canvas, cell, &[(0.0, 0.0), (w, h / 2.0), (0.0, h)], fg),
        0xe0b1 => chevron(canvas, cell, fg, light, false),
        0xe0b2 => polygon(canvas, cell, &[(w, 0.0), (0.0, h / 2.0), (w, h)], fg),
        0xe0b3 => chevron(canvas, cell, fg, light, true),
        // Solid and outlined half-discs.
        0xe0b4 => half_disc(canvas, cell, fg, light, false, true),
        0xe0b5 => half_disc(canvas, cell, fg, light, false, false),
        0xe0b6 => half_disc(canvas, cell, fg, light, true, true),
        0xe0b7 => half_disc(canvas, cell, fg, light, true, false),
        // Solid and lined bottom/top corner triangles.
        0xe0b8 => polygon(canvas, cell, &[(0.0, 0.0), (w, h), (0.0, h)], fg),
        0xe0b9 | 0xe0bf => diagonal(canvas, cell, fg, light as f32, false),
        0xe0ba => polygon(canvas, cell, &[(w, 0.0), (w, h), (0.0, h)], fg),
        0xe0bb | 0xe0bd => diagonal(canvas, cell, fg, light as f32, true),
        0xe0bc => polygon(canvas, cell, &[(0.0, 0.0), (w, 0.0), (0.0, h)], fg),
        0xe0be => polygon(canvas, cell, &[(0.0, 0.0), (w, 0.0), (w, h)], fg),
        _ => {}
    }
}

fn chevron(canvas: &mut dyn Canvas, cell: Cell, fg: Color, light: i32, flip: bool) {
    let (w, h) = (cell.w, cell.h);
    let x = |x: f32| if flip { w - x } else { x };
    #[rustfmt::skip]
    let points = [(x(0.0), 0.0), (x(w), h / 2.0), (x(0.0), h)];
    stroke(canvas, cell, &points, fg, light as f32);
}

/// Semicircle bulging right (or left when flipped), circular arcs
/// approximated by the standard two-bezier construction.
fn half_disc(canvas: &mut dyn Canvas, cell: Cell, fg: Color, light: i32, flip: bool, fill: bool) {
    let (w, h) = (cell.w, cell.h);
    let r = w.min(h / 2.0);
    // Coefficient for approximating a circular arc.
    let c = (std::f32::consts::SQRT_2 - 1.0) * 4.0 / 3.0;
    let x = |x: f32| if flip { w - x } else { x };

    let mut points = Vec::with_capacity(20);
    let mut curve = |p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32)| {
        for i in 0..=8 {
            let (px, py) = cubic(p0, c1, c2, p1, i as f32 / 8.0);
            points.push((x(px), py));
        }
    };
    curve((0.0, 0.0), (r * c, 0.0), (r, r - r * c), (r, r));
    curve((r, h - r), (r, h - r + r * c), (r * c, h), (0.0, h));

    if fill {
        polygon(canvas, cell, &points, fg);
    } else {
        stroke(canvas, cell, &points, fg, light as f32);
    }
}

// Canvas helpers shared by the glyph families above.

/// Axis-aligned rect in cell pixels.
fn rect(canvas: &mut dyn Canvas, cell: Cell, x0: f32, y0: f32, x1: f32, y1: f32, color: Color) {
    let (x1, y1) = (reach_edge(x1, cell.w), reach_edge(y1, cell.h));
    canvas.rect([cell.x + x0, cell.y + y0, x1 - x0, y1 - y0], color);
}

/// Layouts above work in whole points, but a pixel-grid cell can be
/// fractional (8.38 pt at 2.625x). A fill ending at the truncated edge, or
/// rounded past it, ends exactly on the real edge: short, `─` breaks between
/// cells; long, translucent shades `░▒▓` overlap and show a light seam.
fn reach_edge(end: f32, size: f32) -> f32 {
    if end >= size.floor() { size } else { end }
}

/// Filled polygon in cell pixels. Edges inside the cell get a thin
/// antialiased outline; edges on the cell boundary stay crisp and keep
/// butting flush against neighbors.
fn polygon(canvas: &mut dyn Canvas, cell: Cell, points: &[(f32, f32)], color: Color) {
    let placed: Vec<(f32, f32)> = points.iter().map(|&(x, y)| (cell.x + x, cell.y + y)).collect();
    canvas.polygon(&placed, color);

    let (w, h) = (cell.w, cell.h);
    let on_boundary = |a: (f32, f32), b: (f32, f32)| {
        (a.0 == b.0 && (a.0 <= 0.0 || a.0 >= w)) || (a.1 == b.1 && (a.1 <= 0.0 || a.1 >= h))
    };
    let mut run: Vec<(f32, f32)> = Vec::with_capacity(points.len() + 1);
    for i in 0..points.len() {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        if on_boundary(a, b) {
            if run.len() > 1 {
                stroke(canvas, cell, &run, color, 1.0);
            }
            run.clear();
        } else {
            if run.is_empty() {
                run.push(a);
            }
            run.push(b);
        }
    }
    if run.len() > 1 {
        stroke(canvas, cell, &run, color, 1.0);
    }
}

/// Stroked open path in cell pixels, butt caps, antialiased.
fn stroke(canvas: &mut dyn Canvas, cell: Cell, points: &[(f32, f32)], color: Color, width: f32) {
    let placed: Vec<(f32, f32)> = points.iter().map(|&(x, y)| (cell.x + x, cell.y + y)).collect();
    canvas.stroke(&placed, color, width);
}

fn cubic(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let f = |a: f32, b: f32, c: f32, d: f32| {
        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
    };
    (f(p0.0, c1.0, c2.0, p1.0), f(p0.1, c1.1, c2.1, p1.1))
}

#[cfg(test)]
mod reach_edge_tests {
    use super::{Canvas, Cell, Color, draw, draw_box_aligned, reach_edge};

    struct Record(Vec<[f32; 4]>);
    impl Canvas for Record {
        fn rect(&mut self, rect: [f32; 4], _: Color) {
            self.0.push(rect);
        }
        fn polygon(&mut self, _: &[(f32, f32)], _: Color) {}
        fn stroke(&mut self, _: &[(f32, f32)], _: Color, _: f32) {}
    }

    #[test]
    fn strokes_reach_a_fractional_cell_edge() {
        assert_eq!(reach_edge(8.0, 8.38), 8.38, "a truncated right edge meets the next cell");
        assert_eq!(reach_edge(8.0, 8.0), 8.0, "whole cells are unchanged");
        assert_eq!(reach_edge(4.0, 8.38), 4.0, "a stroke stopping at the centre stays there");
        assert_eq!(reach_edge(9.0, 8.62), 8.62, "a fill rounded past the edge does not overlap the next cell");
    }

    #[test]
    fn aligned_box_lines_keep_exact_centers_and_gapless_integer_joints() {
        let fg = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        // Fractional cell height 46.25 (e.g. 18.5 pt @ 2.5x strike) with snapped outer edges.
        let ch = 46.25_f32;
        let cw = 21.0_f32;
        let thick = 2.5_f32;
        let mut centers = Vec::new();
        for row in 0..8 {
            let y_exact = row as f32 * ch;
            let top = y_exact.round();
            let bot = (y_exact + ch).round();
            let cell = Cell { x: 0.0, y: top, w: cw, h: bot - top };
            let mut rec = Record(Vec::new());
            assert!(draw_box_aligned(&mut rec, cell, [cw * 0.5, y_exact + ch * 0.5 - top], fg, thick, '─' as u32));
            assert_eq!(rec.0.len(), 1, "straight horizontal line emits one span");
            let [rx, ry, rw, rh] = rec.0[0];
            assert_eq!((rx, rx + rw), (0.0, cw), "horizontal joints stay on exact cell edges");
            assert!((rh - thick).abs() < 1e-5);
            centers.push(ry + rh * 0.5);
            // Vertical bar meets adjacent rows on exact integer top/bottom edges.
            let mut vrec = Record(Vec::new());
            assert!(draw_box_aligned(&mut vrec, cell, [cw * 0.5, y_exact + ch * 0.5 - top], fg, thick, '│' as u32));
            assert_eq!(vrec.0.len(), 1);
            assert_eq!((vrec.0[0][1], vrec.0[0][1] + vrec.0[0][3]), (top, bot));
        }
        for (row, &cy) in centers.iter().enumerate() {
            let expected = (row as f32 + 0.5) * ch;
            assert!((cy - expected).abs() < 1e-4, "row {row}: {cy} vs {expected}");
        }
        // Rest 1x even cell (20x44, thick 2.0) matches integer `draw` bounds exactly.
        let rest_cell = Cell { x: 0.0, y: 0.0, w: 20.0, h: 44.0 };
        let mut a = Record(Vec::new());
        let mut b = Record(Vec::new());
        draw_box_aligned(&mut a, rest_cell, [10.0, 22.0], fg, 2.0, '─' as u32);
        draw(&mut b, rest_cell, fg, 2.0, '─' as u32);
        assert_eq!(a.0[0], [0.0, 21.0, 20.0, 2.0]);
        assert_eq!((b.0[0][1], b.0[0][3]), (21.0, 2.0));
    }
}
