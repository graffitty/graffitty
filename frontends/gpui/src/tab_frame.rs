//! Paint the tab opening on the logical grid used by Godot's tab_frame shader.
use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, size};

fn box_distance(x: f32, y: f32, half_width: f32, half_height: f32) -> f32 {
    let dx = x.abs() - half_width;
    let dy = y.abs() - half_height;
    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.)
}

struct Opening {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    radius: f32,
    foot: f32,
}

impl Opening {
    fn distance(&self, x: i32, y: i32) -> f32 {
        let x = x as f32 + 0.5;
        let inset = (x - self.left as f32).min(self.right as f32 - x);
        let y = (y - self.top) as f32 + 0.5;
        let height = (self.bottom - self.top) as f32;
        let radius = if y < height * 0.5 { self.radius } else { 0. };
        let dx = radius - inset;
        let dy = (y - height * 0.5).abs() - height * 0.5 + radius;
        let body = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius;

        let foot = self.foot;
        let clip = box_distance(inset + foot * 0.5, y - height, foot * 0.5, foot);
        let arc = foot - (inset + foot).hypot(y - height + foot);
        let distance = body.min(clip.max(arc));
        if y > height - 1. && inset >= 0. {
            distance.min(-1.)
        } else {
            distance
        }
    }

    fn coverage(&self, x: i32, y: i32) -> f32 {
        let d = self.distance(x, y);
        // Shader fwidth takes differences within aligned 2 × 2 fragment groups.
        let dx = (self.distance(x ^ 1, y) - d).abs();
        let dy = (self.distance(x, y ^ 1) - d).abs();
        let aa = ((dx + dy) * 0.5).max(0.001);
        let t = ((d + aa) / (2. * aa)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

pub(super) fn paint(
    bar: Bounds<Pixels>,
    tab: Bounds<Pixels>,
    viewport: std::ops::Range<Pixels>,
    chrome: Rgba,
    scale: f32,
    window: &mut Window,
) {
    let edge = |v: Pixels| f32::from(v).round() as i32;
    let (start, end) = (edge(bar.left()), edge(bar.right()));
    let (left, right) = (edge(tab.left()), edge(tab.right()));
    let (top, bottom) = (edge(tab.top()), edge(bar.bottom()));
    let half_height = (bottom - top) as f32 * 0.5;
    let radius = (12. * scale).min((right - left) as f32 * 0.5).min(half_height);
    let foot = (10. * scale).min(half_height);
    let opening = Opening {
        left,
        right,
        top,
        bottom,
        radius,
        foot,
    };
    let mut rect = |x: i32, y: i32, r: i32, b: i32, alpha: f32| {
        if x < r && y < b && alpha > 0. {
            let bounds = Bounds::new(
                point(px(x as f32), px(y as f32)),
                size(px((r - x) as f32), px((b - y) as f32)),
            );
            let color = Rgba {
                a: chrome.a * alpha,
                ..chrome
            };
            let background = if alpha == 1. {
                color.into()
            } else {
                gpui::linear_light_fill(color)
            };
            window.paint_quad(fill(bounds, background));
        }
    };

    // Only the corner strips need per-pixel coverage. Merge adjacent equal samples.
    let mid = (left + right) / 2;
    let strips = [
        (
            left - foot.ceil() as i32 - 1,
            mid.min(left + radius.ceil() as i32 + 1),
        ),
        (
            mid.max(right - radius.ceil() as i32 - 1),
            right + foot.ceil() as i32 + 1,
        ),
    ];
    let clip = edge(viewport.start - px(10. * scale))..edge(viewport.end + px(10. * scale));
    let mut cuts = [
        start,
        end,
        clip.start,
        clip.end,
        strips[0].0,
        strips[0].1,
        strips[1].0,
        strips[1].1,
    ];
    cuts.sort_unstable();
    let bar_top = edge(bar.top());
    for pair in cuts.windows(2) {
        let (l, r) = (pair[0].max(start), pair[1].min(end));
        if l >= r {
            continue;
        }
        if !clip.contains(&l) {
            rect(l, bar_top, r, bottom, 1.);
            continue;
        }
        rect(l, bar_top, r, top, 1.);
        if !strips.iter().any(|&(a, b)| a <= l && l < b) {
            if l < left || l >= right {
                rect(l, top, r, bottom, 1.);
            }
            continue;
        }
        for y in top..bottom {
            let mut run = l;
            let mut alpha = 0.;
            for x in l..r {
                let next = opening.coverage(x, y);
                if next != alpha {
                    rect(run, y, x, y + 1, alpha);
                    run = x;
                    alpha = next;
                }
            }
            rect(run, y, r, y + 1, alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Opening, box_distance};

    /// Mirrors `tab_frame_smoke.gd` geometry at 1× scale: selected tab interior,
    /// bottom seam, and both curved feet have zero chrome coverage (world passes
    /// through), while top rounded-corner cutouts, the top inset, non-foot side
    /// borders, and regions outside the feet stay solid (`coverage == 1.0`).
    #[test]
    fn selected_tab_opening_reveals_body_and_curved_feet_while_filling_top_corners_and_outside() {
        let opening = Opening {
            left: 100,
            right: 260,
            top: 8,
            bottom: 40,
            radius: 12.,
            foot: 10.,
        };

        // Interior of the selected tab and bottom seam meeting the workspace.
        for (x, y) in [(120, 13), (180, 24), (180, 39), (100, 39), (259, 39)] {
            assert_eq!(
                opening.coverage(x, y),
                0.,
                "selected tab body/bottom seam at ({x}, {y}) must reveal the underlying world"
            );
        }
        assert!(opening.distance(180, 39) <= -1., "bottom seam clamps to open");

        // Left and right curved feet outside the tab's vertical edges near the bottom.
        for (x, y) in [(97, 39), (262, 39)] {
            assert!(
                opening.distance(x, y) < -1.5,
                "curved foot sample ({x}, {y}) must lie inside opening: d={}",
                opening.distance(x, y)
            );
            assert_eq!(
                opening.coverage(x, y),
                0.,
                "curved foot at ({x}, {y}) must pass through the world"
            );
        }

        // Top rounded-corner cutouts and top titlebar inset remain filled by chrome.
        for (x, y) in [(101, 9), (258, 9), (180, 3)] {
            assert_eq!(
                opening.coverage(x, y),
                1.,
                "frame must fill top inset / rounded corner cutout at ({x}, {y})"
            );
        }

        // Outside the tab above the curved foot and far outside the feet stay solid.
        for (x, y) in [(97, 20), (262, 20), (80, 39), (280, 39)] {
            assert_eq!(
                opening.coverage(x, y),
                1.,
                "strip outside opening at ({x}, {y}) must stay opaque chrome"
            );
        }
    }

    /// Verifies exact horizontal symmetry across the opening, 2× HiDPI scaling,
    /// clamped radius on narrow tabs, and `box_distance` sign contract.
    #[test]
    fn opening_distance_is_horizontally_symmetric_and_scales_cleanly_at_hidpi_and_narrow_widths() {
        assert!(box_distance(0., 0., 5., 10.) < 0.);
        assert_eq!(box_distance(5., 0., 5., 10.), 0.);
        assert!(box_distance(7., 0., 5., 10.) > 0.);

        let opening = Opening {
            left: 100,
            right: 260,
            top: 8,
            bottom: 40,
            radius: 12.,
            foot: 10.,
        };
        for y in opening.top..opening.bottom {
            for x in (opening.left - 15)..=(opening.right + 15) {
                let mirror = opening.left + opening.right - 1 - x;
                let diff = (opening.distance(x, y) - opening.distance(mirror, y)).abs();
                assert!(
                    diff < 1e-4,
                    "asymmetry at ({x}, {y}) vs ({mirror}, {y}): diff={diff}"
                );
            }
        }

        // 2× HiDPI opening: body & curved foot open, rounded corner cutout filled.
        let hidpi = Opening {
            left: 200,
            right: 520,
            top: 16,
            bottom: 80,
            radius: 24.,
            foot: 20.,
        };
        assert_eq!(hidpi.coverage(240, 26), 0.);
        assert_eq!(hidpi.coverage(194, 78), 0.);
        assert_eq!(hidpi.coverage(525, 78), 0.);
        assert_eq!(hidpi.coverage(202, 18), 1.);
        assert_eq!(hidpi.coverage(517, 18), 1.);

        // Narrow tab where radius clamps to `(right - left) * 0.5 = 8.0`.
        let narrow = Opening {
            left: 100,
            right: 116,
            top: 8,
            bottom: 40,
            radius: 8.,
            foot: 10.,
        };
        assert_eq!(narrow.coverage(108, 24), 0.);
        assert_eq!(narrow.coverage(108, 39), 0.);
        assert_eq!(narrow.coverage(100, 8), 1.);
        assert_eq!(narrow.coverage(85, 39), 1.);
    }
}
