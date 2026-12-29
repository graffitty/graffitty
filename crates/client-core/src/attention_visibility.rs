//! Attention uses the visible portion of each pane, in front-to-back order.
type Rect = [f32; 4];

pub fn visible(view: Rect, panes: impl Iterator<Item = (u64, Rect)>) -> Vec<u64> {
    let [vx, vy, w, h] = view;
    let mut result = Vec::new();
    let mut covers = Vec::<Rect>::new();
    let mut pieces = Vec::new();
    let mut next = Vec::new();
    for (id, [x, y, width, height]) in panes {
        // Work in clipped left, top, right, bottom coordinates.
        let rect = [
            x.max(vx),
            y.max(vy),
            (x + width).min(vx + w),
            (y + height).min(vy + h),
        ];
        if rect[0] >= rect[2] || rect[1] >= rect[3] {
            continue;
        }
        pieces.clear();
        pieces.push(rect);
        for &[a, b, c, d] in &covers {
            next.clear();
            for &[l, t, r, u] in &pieces {
                if c <= l || a >= r || d <= t || b >= u {
                    next.push([l, t, r, u]);
                    continue;
                }
                if l < a {
                    next.push([l, t, a, u]);
                }
                if r > c {
                    next.push([c, t, r, u]);
                }
                if t < b {
                    next.push([l.max(a), t, r.min(c), b]);
                }
                if u > d {
                    next.push([l.max(a), d, r.min(c), u]);
                }
            }
            std::mem::swap(&mut pieces, &mut next);
            if pieces.is_empty() {
                break;
            }
        }
        if !pieces.is_empty() {
            result.push(id);
            covers.push(rect);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_covers_hide_a_completion_until_a_sliver_opens() {
        let view = [0., 0., 100., 80.];
        let observed = |width| {
            visible(
                view,
                [
                    (1, [0., 0., width, 80.]),
                    (2, [50., 0., 50., 80.]),
                    (3, [-20., -10., 140., 100.]),
                    (4, [100., 0., 50., 80.]),
                ]
                .into_iter(),
            )
        };
        assert_eq!(observed(50.), [1, 2]);
        assert_eq!(observed(49.), [1, 2, 3]);
        assert_eq!(observed(60.), [1, 2]);
    }
}
