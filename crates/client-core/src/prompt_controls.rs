//! Fit a pair of prompt buttons beside each visible terminal selection handle.
//! Positions and sizes are logical pixels in window space.

pub const BUTTON: f32 = 44.;
const WIDTH: f32 = 2. * BUTTON;
const GAP: f32 = 4.;

type Rect = [f32; 4];

fn overlaps([x, y, w, h]: Rect, [a, b, c, d]: Rect) -> bool {
    x < a + c + GAP && a < x + w + GAP && y < b + d + GAP && b < y + h + GAP
}

/// Prefer the start pair above the text and the end pair below the handles.
/// Try beside the copy button before moving farther from the selected row.
/// Keep every visible handle draggable, even when only one pair fits.
pub fn place(
    tips: [Option<[f32; 2]>; 2],
    [width, height]: [f32; 2],
    top: f32,
    line: f32,
    copy: Rect,
) -> [Option<[f32; 2]>; 2] {
    let mut result = [None; 2];
    if width < WIDTH + 2. * GAP || height < top + BUTTON + GAP {
        return result;
    }
    let handles = [0, 1].map(|i| {
        tips[i].map(|[x, y]| {
            [
                x - if i == 0 { 0.75 } else { 0.25 } * BUTTON,
                y,
                BUTTON,
                BUTTON,
            ]
        })
    });
    for i in 0..2 {
        let Some([x, y]) = tips[i] else { continue };
        let above = y - line - GAP - BUTTON;
        let below = y + BUTTON + GAP;
        let (first, second, step) = if i == 0 {
            (above, below, -BUTTON - GAP)
        } else {
            (below, above, BUTTON + GAP)
        };
        let center = x - WIDTH / 2.;
        let xs = [
            center,
            copy[0] - GAP - WIDTH,
            copy[0] + copy[2] + GAP,
            x - WIDTH - BUTTON,
            x + BUTTON,
        ];
        let ys = [
            first,
            second,
            first + step,
            second - step,
            y,
            top,
            height - BUTTON - GAP,
        ];
        let mut best = f32::INFINITY;
        for b in ys {
            let b = b.clamp(top, height - BUTTON - GAP).round();
            for a in xs {
                let a = a.clamp(GAP, width - WIDTH - GAP).round();
                let pair = [a, b, WIDTH, BUTTON];
                if overlaps(pair, copy)
                    || handles.iter().flatten().any(|&h| overlaps(pair, h))
                    || (i == 1
                        && result[0].is_some_and(|[u, v]| overlaps(pair, [u, v, WIDTH, BUTTON])))
                {
                    continue;
                }
                let cost = (a - center).abs() + (b - first).abs();
                if cost < best {
                    best = cost;
                    result[i] = Some([a, b]);
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_edge_selections_keep_separate_controls() {
        for x in [0., 110., 210.] {
            for y in [60., 200., 415.] {
                let copy = [x, y + 30., 52., 40.];
                let [Some([a, b]), Some([c, d])] = place(
                    [Some([x, y]), Some([x + 18., y])],
                    [240., 460.],
                    48.,
                    20.,
                    copy,
                ) else {
                    panic!("missing buttons at {x}, {y}")
                };
                assert!(!overlaps([a, b, WIDTH, BUTTON], [c, d, WIDTH, BUTTON]));
                for [u, v] in [[a, b], [c, d]] {
                    assert!(u >= 0. && u + WIDTH <= 240. && v >= 48. && v + BUTTON <= 460.);
                    assert!(!overlaps([u, v, WIDTH, BUTTON], copy));
                }
            }
        }
    }

    #[test]
    fn hidden_ends_and_tiny_screens_have_no_controls() {
        let tips = [None, Some([50., 180.])];
        let copy = [24., 210., 52., 40.];
        assert_eq!(place(tips, [78., 600.], 0., 18., copy), [None; 2]);
        assert!(matches!(
            place(tips, [360., 600.], 0., 18., copy),
            [None, Some(_)]
        ));
    }
}
