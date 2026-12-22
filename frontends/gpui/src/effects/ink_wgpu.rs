//! Sample retained and changing terminal ink with the same workspace grid.
//! The final GPUI layer pass handles the projection without another texture.
//! Phones and tablets project only retained ink. Changing ink, or ink the
//! cache cannot capture, paints directly so no extra offscreen pass runs.
use super::{Paint, ViewportRaster, viewport_raster};
use crate::{mod_panel::Workspace, terminal_cache};
use gpui::*;

const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// Paint only the filter footprint in a separate strip. Stretching the main
/// quad changes interpolation precision across every glyph.
fn left_strip(origin: Point<Pixels>, rate: f32, backing: f32, height: f32) -> Option<(Bounds<Pixels>, [f32; 4])> {
    let edge = f32::from(origin.x);
    let left = super::first_ink_pixel(edge, backing, rate, true);
    let width = edge - left;
    let first_center = (left * backing - 0.5).ceil() + 0.5;
    if width <= 0. || first_center >= edge * backing {
        return None;
    }
    Some((
        Bounds::new(point(px(left), origin.y), size(px(width), px(height / rate))),
        [-width * rate, 0., width * rate, height],
    ))
}

/// Clip mask for projected ink: keeps the pane's left gutter (`clip.left()`)
/// open for left-edge bilinear support while clipping top, right, and bottom
/// to the visible terminal grid.
fn viewport_mask(clip: Bounds<Pixels>, grid: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(point(clip.left(), grid.top()), grid.bottom_right()).intersect(&clip)
}

pub(crate) fn paint_terminal_viewport(
    workspace: Workspace,
    retained: Option<terminal_cache::Ink>,
    bounds: Bounds<Pixels>,
    bg: Rgba,
    _pane_fill: Rgba,
    plain_grid: Option<([u16; 2], [f32; 2])>,
    fx: Paint,
    scale: f32,
    window: &mut Window,
    mut paint: impl FnMut(std::ops::Range<usize>, &Paint, Bounds<Pixels>, f32, &mut Window),
) {
    let paint_clipped = |window: &mut Window,
                         paint: &mut dyn FnMut(
                             std::ops::Range<usize>,
                             &Paint,
                             Bounds<Pixels>,
                             f32,
                             &mut Window,
                         )| {
        let mask = bounds.intersect(&window.content_mask().bounds);
        if !mask.is_empty() {
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                paint(0..usize::MAX, &fx, bounds, scale, window);
            });
        }
    };
    // An iOS departure must project the snapshot through the same colour
    // conversion as the live retained grid, even when it cannot reuse it.
    let direct = MOBILE && !(cfg!(target_os = "ios") && crate::terminal::capturing_foreground());
    if direct && retained.is_none() {
        paint_clipped(window, &mut paint);
        return;
    }
    let Some(ViewportRaster {
        backing,
        clip,
        grid,
        native,
        source_scale,
    }) = viewport_raster(bounds, scale, window)
    else {
        return;
    };
    let mask = viewport_mask(clip, grid);
    let project = |window: &mut Window, texture: LayerTexture, origin: Point<Pixels>, rate: f32| {
        if mask.is_empty() {
            return;
        }
        let layer = texture
            .get::<gpui_wgpu::WgpuLayer>()
            .expect("wgpu ink layer");
        let extent = layer.extent();
        let grid = graffitty_workspace_renderer::ink_grid(
            workspace.raster_origin(),
            workspace.raster_per_window_point(),
            rate,
            [-f32::from(origin.x) * rate, -f32::from(origin.y) * rate],
        )
        .unwrap_or_default();
        let [w, h] = extent.map(|n| n as f32);
        let painted = Bounds::new(origin, size(px(w / rate), px(h / rate)));
        let color = [bg.r, bg.g, bg.b];
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            if origin == bounds.origin && let Some((strip, region)) = left_strip(origin, rate, backing, h)
                && strip.right() > mask.left()
            {
                let edge = gpui_wgpu::WgpuLayer::project_ink(texture.clone(), region, grid, color);
                window.paint_layer_texture(strip, 1., edge.with_snapshot_group(crate::terminal::INK_GROUP));
            }
            let layer = gpui_wgpu::WgpuLayer::project_ink(texture, [0., 0., w, h], grid, color);
            window.paint_layer_texture(painted, 1., layer.with_snapshot_group(crate::terminal::INK_GROUP));
        });
    };
    if let Some(ink) = retained
        && let Some(texture) =
            terminal_cache::capture(ink, native, window, |rows, local, scale, win| {
                paint(rows, &fx, local, scale, win)
            })
    {
        project(window, texture, bounds.origin, native / scale);
        return;
    }
    if direct {
        paint_clipped(window, &mut paint);
        return;
    }

    if let Some((extent, local)) = super::plain_raster(plain_grid, native, backing, scale, source_scale) {
        if let Some(texture) = window.capture_layer(Some(extent), |_, win| {
            win.with_projected_glyph_ink(bounds.origin, backing / source_scale, |win| {
                paint(0..usize::MAX, &fx, local, native / backing, win);
            });
        }) {
            project(window, texture, bounds.origin, source_scale);
        } else {
            paint_clipped(window, &mut paint);
        }
        return;
    }

    // Snap the crop in source texels so moving the viewport keeps glyph phase.
    // Keep a tap outside the visible area for the bilinear sampler.
    let visible = Bounds::from_corners(point(clip.left(), grid.top()), grid.bottom_right());
    if visible.is_empty() {
        return;
    }
    let crop =
        (visible.origin - bounds.origin).map(|v| px((f32::from(v) * source_scale).floor() - 1.));
    let extent = [visible.size.width, visible.size.height]
        .map(|v| (f32::from(v) * source_scale).ceil() as u64 + 3);
    let local = Bounds::new(
        crop.map(|v| -v / backing),
        bounds.size.map(|v| v * (source_scale / backing)),
    );
    let origin = bounds.origin + crop.map(|v| v / source_scale);
    if let Some(texture) = window.capture_layer(Some(extent), |_, win| {
        win.with_content_mask(Some(ContentMask { bounds: local }), |win| {
            win.with_projected_glyph_ink(origin, backing / source_scale, |win| {
                paint(0..usize::MAX, &fx, local, source_scale * scale / backing, win);
            });
        });
    }) {
        project(
            window,
            texture,
            origin,
            source_scale,
        );
    } else {
        paint_clipped(window, &mut paint);
    }
}

#[cfg(test)]
mod tests {
    use super::{left_strip, viewport_mask};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn left_strip_preserves_the_main_grid_and_skips_empty_footprints() {
        let origin = point(px(5.4), px(12.));
        let (bounds, region) = left_strip(origin, 2., 2., 16.).unwrap();
        assert_eq!(bounds.right(), origin.x);
        assert_eq!(region[0] + region[2], 0.);
        assert!(left_strip(point(px(5.1), px(12.)), 2., 2., 16.).is_none());
        // At 2.625x the strip spans [13.125, 13.65), covering pixel 13.
        let (fractional, _) = left_strip(point(px(5.2), px(12.)), 3., 2.625, 16.).unwrap();
        assert_eq!(fractional.left(), px(5.));
        assert_eq!(fractional.right(), px(5.2));
    }

    #[test]
    fn viewport_mask_keeps_left_gutter_and_clips_other_sides() {
        let clip = Bounds::new(point(px(100.), px(20.)), size(px(80.), px(60.)));
        let grid = Bounds::new(point(px(104.), px(30.)), size(px(72.), px(46.)));
        let mask = viewport_mask(clip, grid);
        assert_eq!(mask.left(), px(100.));
        assert_eq!(mask.top(), px(30.));
        assert_eq!(mask.right(), px(176.));
        assert_eq!(mask.bottom(), px(76.));

        // Grid just past clip.right(): mask stays clamped to clip.right().
        let off_right = Bounds::new(point(px(180.2), px(30.)), size(px(40.), px(46.))).intersect(&clip);
        let mask_right = viewport_mask(clip, off_right);
        assert_eq!(mask_right.left(), px(100.));
        assert_eq!(mask_right.right(), px(180.));
    }
}
