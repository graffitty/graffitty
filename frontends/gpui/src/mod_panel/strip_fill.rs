//! Filter the card background through the workspace and world pixel grids.
use super::*;

pub(super) fn card(
    rect: Rect,
    radius: f32,
    color: Color,
    scale: f32,
    owner: [f32; 2],
    snapped: [f32; 2],
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let grid = framing::SheetGrid::new(win, scale, owner);
            let source = grid.source;
            let start = [f32::from(bounds.left()), f32::from(bounds.top())];
            #[cfg(debug_assertions)]
            if let Ok(target) = std::env::var("GRAFFITTY_TEST_LABEL_CARD")
                && let Some((x, y)) = target.split_once(',')
                && (start[0] - x.parse::<f32>().unwrap()).abs() < 1.
                && (start[1] - y.parse::<f32>().unwrap()).abs() < 1.
            {
                let dir =
                    std::path::PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
                if std::env::var_os("GRAFFITTY_TEST_CORNER_LAYER").is_some() {
                    std::fs::write(dir.join("card-geometry.json"),json!({"layout":start,"snapped":snapped,"owner":owner,"extent":[rect.w,rect.h],"radius":radius,"source":source,"opacity":color.a}).to_string()).unwrap();
                }
                std::fs::write(dir.join("gpui-label-card.json"), json!(start).to_string()).unwrap();
            }
            let extent = [rect.w, rect.h];
            let origin: [f32; 2] =
                std::array::from_fn(|i| (snapped[i] - owner[i]) * source);
            let mask = |p: [f32; 2]| framing::rounded_coverage(p, origin, extent, radius, source);
            let coverage = |x, y| grid.sample(x, y, mask);
            let left = start[0].floor() as i32 - 2;
            let right = (start[0] + rect.w).ceil() as i32 + 2;
            let margin = radius.ceil() as i32 + 4;
            let top = start[1].floor() as i32 - 2;
            let bottom = (start[1] + rect.h).ceil() as i32 + 2;
            let mut y = top;
            while y < bottom {
                let next_y = if y == top + margin {
                    (bottom - margin).max(y + 1)
                } else {
                    y + 1
                };
                let mut x = left;
                while x < right {
                    // The straight section of each scanline has constant coverage.
                    let end = if x == left + margin {
                        (right - margin).max(x + 1)
                    } else {
                        x + 1
                    };
                    let alpha = coverage(x, y) * color.a;
                    if alpha > 0. {
                        let mut tint = ink(color);
                        tint.a = alpha;
                        win.paint_quad(fill(
                            Bounds::new(
                                point(px(x as f32), px(y as f32)),
                                size(px((end - x) as f32), px((next_y - y) as f32)),
                            ),
                            gpui::linear_light_fill(tint),
                        ));
                    }
                    x = end;
                }
                y = next_y;
            }
        },
    )
    .absolute()
    .left(px(rect.x))
    .top(px(rect.y))
    .w(px(rect.w))
    .h(px(rect.h))
}

/// Replay only the first label through the same workspace/world sampling as the card.
#[cfg(debug_assertions)]
pub(super) fn workspace_label(
    directory: &std::path::Path,
    color: Color,
    zoom: f32,
    card: [f32; 2],
) -> impl IntoElement + use<> {
    static INPUT: std::sync::OnceLock<(Vec<u8>, usize, [f32; 2])> = std::sync::OnceLock::new();
    let (pixels, width, phase) = INPUT.get_or_init(|| {
        let info: Value =
            serde_json::from_slice(&std::fs::read(directory.join("workspace-label.json")).unwrap())
                .unwrap();
        let pixels = std::fs::read(directory.join("workspace-label.alpha8")).unwrap();
        (
            pixels,
            info["size"][0].as_u64().unwrap() as usize,
            std::array::from_fn(|i| info["phase"][i].as_f64().unwrap() as f32),
        )
    });
    canvas(
        |_, _, _| (),
        move |_, _, win, _| {
            let density = win.scale_factor() / zoom;
            let origin = std::array::from_fn(|i| card[i] - phase[i] / density);
            let grid = framing::SheetGrid::new(win, zoom, origin);
            let coverage = |p: [f32; 2]| {
                let (x, y) = (p[0].floor() as isize, p[1].floor() as isize);
                if x < 0 || y < 0 || x as usize >= *width {
                    return 0.;
                }
                pixels
                    .get(y as usize * width + x as usize)
                    .copied()
                    .unwrap_or(0) as f32
                    / 255.
            };
            for y in card[1].floor() as i32..(card[1] + 21.).ceil() as i32 {
                for x in card[0].floor() as i32..(card[0] + 45.).ceil() as i32 {
                    let alpha = grid.sample(x, y, coverage);
                    if alpha > 0. {
                        let mut tint = ink(color);
                        tint.a *= alpha;
                        win.paint_quad(fill(
                            Bounds::new(point(px(x as f32), px(y as f32)), size(px(1.), px(1.))),
                            gpui::linear_light_fill(tint),
                        ));
                    }
                }
            }
        },
    )
    .absolute()
    .size_full()
}
