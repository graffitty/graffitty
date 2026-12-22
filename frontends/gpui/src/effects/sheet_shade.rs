//! Workspace sheet shading over the canvas: the inward edge shadow
//! (`effects.sheet.edge_shadow`, `edge_shadow_width`), edge margin
//! (`edge_margin`), rounded corners (`corner_radius`), and tilt-reactive
//! content gloss (`content_gloss`). Mirrors Godot's
//! `terminal_sheet_common.gdshaderinc`, `WorldSettings.gd`, `Flat2DWorld.gd`
//! and `TerminalWorld.gd`.
use super::*;
use graffitty_client_config::config::EffectSheet;

/// Rings the shadow band is drawn in; each is one flat step of the curve.
const RINGS: usize = 32;
/// Grid subdivision for the directional cubic content gloss when Flat 3D tilts.
const GLOSS_COLS: usize = 16;
const GLOSS_ROWS: usize = 12;

/// `terminal_sheet_common.gdshaderinc`: broad sheen tied to Flat 3D tilt.
/// `p` is in `[-1, 1]` across the page; `tilt` is `(tilt.x, tilt.y)` in radians.
fn gloss_alpha(p: [f32; 2], tilt: [f32; 2], content_gloss: f32) -> f32 {
    let lean = ((p[0] * tilt[1] + p[1] * tilt[0]) * 2. + 0.5).clamp(0., 1.);
    lean.powi(3) * 0.12 * content_gloss.max(0.)
}

/// The shadow band's rings from the outer edge inward: (inset, alpha). The shader
/// multiplies the canvas by 1 − shadow·band², band = clamp(1 + d/width) for
/// the signed distance d to the edge; black at that alpha does the same.
fn rings(shadow: f32, width: f32) -> Vec<(f32, f32)> {
    let step = width / RINGS as f32;
    (0..RINGS)
        .map(|k| {
            let band = 1. - (k as f32 + 0.5) / RINGS as f32;
            (k as f32 * step, shadow.clamp(0., 1.) * band * band)
        })
        .filter(|(_, alpha)| *alpha > 0.001)
        .collect()
}

/// Scale a ring's curve alpha by the color's own opacity.
fn ring_alpha(alpha: f32, color: Rgba) -> f32 {
    alpha * color.a.clamp(0., 1.)
}

/// CPU ring fallback storage; empty zero-sized marker on wgpu so no ring
/// `Vec`s are allocated when the fragment shader evaluates the band directly.
enum ShadePlan {
    Wgpu,
    Cpu {
        shadow_rings: Vec<(f32, f32)>,
    },
}

fn shade_plan(wgpu: bool, shadow: f32, width: f32) -> ShadePlan {
    if wgpu {
        ShadePlan::Wgpu
    } else {
        ShadePlan::Cpu {
            shadow_rings: if shadow > 0. { rings(shadow, width) } else { Vec::new() },
        }
    }
}

fn wgpu_gloss_background(gloss: f32, tilt: [f32; 2]) -> Option<gpui::Background> {
    if gloss <= 0. {
        return None;
    }
    if tilt[0].abs() < 1e-6 && tilt[1].abs() < 1e-6 {
        let alpha = gloss_alpha([0., 0.], [0., 0.], gloss);
        return Some(Rgba { r: 1., g: 1., b: 1., a: alpha }.into());
    }
    let peak = (0.12 * gloss).clamp(0., 1.);
    Some(gpui::sheet_gloss_fill(Rgba { r: 1., g: 1., b: 1., a: peak }, tilt))
}

fn wgpu_shadow_background(shadow: f32, width: f32) -> Option<gpui::Background> {
    let alpha = shadow.clamp(0., 1.);
    if alpha <= 0.001 || width <= 0. {
        return None;
    }
    Some(gpui::inward_band_fill(
        Rgba { r: 0., g: 0., b: 0., a: alpha },
        width,
        gpui::InwardBandCurve::Quadratic,
    ))
}

/// Resolved sheet-shade parameters in framebuffer pixels (widths, margins,
/// radius) and weights (shadow, gloss).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ResolvedSheet {
    shadow: f32,
    shadow_width: f32,
    corner_radius: f32,
    edge_margin: f32,
    gloss: f32,
    scenery_padding: f32,
    /// Flat worlds sit over `pane_fill` and paint `edge_margin` strips with
    /// `pane_fill`. Pane-managed scenery worlds (Bistro, personal landscapes) sit over 3D
    /// landscapes with `panel_opacity = 0` (`TerminalWorld.gd:1042`), so they
    /// never paint a `pane_fill` border.
    paint_edge_fill: bool,
}

/// Every world but the flat ones: Bistro and any personal landscape.
fn is_scenery_world(world_path: &str) -> bool {
    !matches!(world_path, "flat-2d" | "flat-3d")
}

/// On Flat 3D wgpu, transparent edge margin, edge shadow, and content gloss all
/// run inside `flat_world.wgsl` before compositing over the backdrop so outer
/// borders stay transparent and gaps stay untouched.
fn wall_pass_shades_ink(world_path: &str, wgpu: bool) -> bool {
    world_path == "flat-3d" && wgpu
}

/// Scenery worlds on wgpu: the workspace canvas pass (`sheet_warp.wgsl`)
/// shades the sheet's own ink, so the landscape in the gaps stays untouched.
fn canvas_pass_shades_scenery(world_path: &str, wgpu: bool) -> bool {
    is_scenery_world(world_path) && wgpu
}

fn resolve_overlay_sheet(
    world_path: &str,
    wgpu: bool,
    effects_sheet: Option<&EffectSheet>,
    scenery_sheet: &world_settings::Sheet,
    shadow_weight: f32,
    gloss_weight: f32,
) -> Option<ResolvedSheet> {
    if wall_pass_shades_ink(world_path, wgpu) || canvas_pass_shades_scenery(world_path, wgpu) {
        return None;
    }
    resolve_sheet(world_path, effects_sheet, scenery_sheet, shadow_weight, gloss_weight)
}

/// Godot's `TerminalWorld._merged_terminal_config` (`5831-5832`) and
/// `set_live_cell_metrics` (`969`): in pane-managed workspaces (`WorkspaceView`
/// and GPUI `Desktop`), `WorkspacePane` applies per-edge `terminal_window.padding`,
/// so legacy `scenery.sheet.padding` is suppressed (`0.0`) rather than
/// double-insetting panes or cropping the scenery. Standalone sheets clamp it
/// to 20% of the shorter edge.
fn effective_sheet_padding(pane_managed: bool, scenery_padding: f32, extent: [f32; 2]) -> f32 {
    if pane_managed {
        return 0.;
    }
    let limit = extent[0].min(extent[1]).max(0.) * 0.2;
    scenery_padding.max(0.).min(limit)
}

fn resolve_sheet(
    world_path: &str,
    effects_sheet: Option<&EffectSheet>,
    scenery_sheet: &world_settings::Sheet,
    shadow_weight: f32,
    gloss_weight: f32,
) -> Option<ResolvedSheet> {
    if matches!(world_path, "flat-2d" | "flat-3d") {
        let sheet = effects_sheet?;
        let shadow = sheet.edge_shadow.unwrap_or(0.) as f32 * shadow_weight;
        let shadow_width = sheet.edge_shadow_width.unwrap_or(48.).max(1.) as f32;
        // Godot forces `corner_radius` and `edge_blur` to 0 on flat worlds
        // (`Flat2DWorld.gd:65-66`, `TerminalWorld.gd:506-508`) and keeps
        // `panel_opacity = 0` (`TerminalWorld.gd:1042`), so flat worlds never
        // feather `pane_fill` over canvas content.
        let corner_radius = 0.;
        // TerminalEffects2D updates shadow uniforms only. Margin and gloss
        // stay at their shader defaults until the 3D sheet is active.
        let (edge_margin, gloss) = if world_path == "flat-3d" {
            (
                sheet.edge_margin.unwrap_or(0.).max(0.) as f32,
                sheet.content_gloss.unwrap_or(0.).max(0.) as f32 * gloss_weight,
            )
        } else {
            (0., 0.)
        };
        if shadow <= 0. && gloss <= 0. && edge_margin <= 0. {
            return None;
        }
        return Some(ResolvedSheet {
            shadow,
            shadow_width,
            corner_radius,
            edge_margin,
            gloss,
            scenery_padding: 0.,
            paint_edge_fill: true,
        });
    }
    if !is_scenery_world(world_path) {
        return None;
    }
    // Godot precedence (`TerminalWorld.gd:504-508`, `WorldSettings.gd:50-52`):
    // `WorldSettings.Sheet` supplies `corner_radius` and `content_gloss`;
    // explicit `[effects.sheet]` options override them. Because pane-managed
    // workspaces set `panel_opacity = 0` (`TerminalWorld.gd:1042`), `edge_blur`
    // does not paint a `pane_fill` frame over the 3D scenery, while
    // `corner_radius` rounds active sheet effects (`edge_shadow`, `content_gloss`)
    // and `edge_margin` insets the page without opaque outer strips.
    let shadow = effects_sheet.and_then(|s| s.edge_shadow).unwrap_or(0.) as f32 * shadow_weight;
    let shadow_width = effects_sheet
        .and_then(|s| s.edge_shadow_width)
        .unwrap_or(48.)
        .max(1.) as f32;
    let corner_radius = effects_sheet
        .and_then(|s| s.corner_radius)
        .map(|v| v as f32)
        .unwrap_or(scenery_sheet.corner_radius)
        .max(0.);
    let edge_margin = effects_sheet
        .and_then(|s| s.edge_margin)
        .unwrap_or(0.)
        .max(0.) as f32;
    let gloss = effects_sheet
        .and_then(|s| s.content_gloss)
        .map(|v| v as f32)
        .unwrap_or(scenery_sheet.content_gloss)
        .max(0.)
        * gloss_weight;
    if shadow <= 0. && gloss <= 0. {
        return None;
    }
    Some(ResolvedSheet {
        shadow,
        shadow_width,
        corner_radius,
        edge_margin,
        gloss,
        scenery_padding: scenery_sheet.padding,
        paint_edge_fill: false,
    })
}

fn inset_page(bounds: Bounds<Pixels>, inset_fb_px: f32, density: f32) -> Bounds<Pixels> {
    if inset_fb_px <= 0. {
        return bounds;
    }
    let margin = px(inset_fb_px / density.max(1.));
    let inset_x = margin.min(bounds.size.width * 0.5);
    let inset_y = margin.min(bounds.size.height * 0.5);
    Bounds::new(
        bounds.origin + point(inset_x, inset_y),
        size(
            (bounds.size.width - inset_x * 2.).max(px(0.)),
            (bounds.size.height - inset_y * 2.).max(px(0.)),
        ),
    )
}

fn clamped_corner_radius(radius_fb_px: f32, page: Bounds<Pixels>, density: f32) -> Pixels {
    px(radius_fb_px.max(0.) / density.max(1.))
        .min(page.size.width * 0.5)
        .min(page.size.height * 0.5)
}

fn paint_gloss_cpu(
    page: Bounds<Pixels>,
    corner_radius: Pixels,
    gloss: f32,
    tilt: [f32; 2],
    window: &mut Window,
) {
    if gloss <= 0. {
        return;
    }
    if tilt[0].abs() < 1e-6 && tilt[1].abs() < 1e-6 {
        let alpha = gloss_alpha([0., 0.], [0., 0.], gloss);
        let bg = Rgba { r: 1., g: 1., b: 1., a: alpha };
        if corner_radius > px(0.) {
            window.paint_quad(quad(
                page,
                corner_radius,
                bg,
                px(0.),
                transparent_black(),
                Default::default(),
            ));
        } else {
            window.paint_quad(fill(page, bg));
        }
        return;
    }
    for row in 0..GLOSS_ROWS {
        let y0 = page.origin.y + page.size.height * (row as f32 / GLOSS_ROWS as f32);
        let y1 = page.origin.y + page.size.height * ((row + 1) as f32 / GLOSS_ROWS as f32);
        let py = ((row as f32 + 0.5) / GLOSS_ROWS as f32) * 2. - 1.;
        for col in 0..GLOSS_COLS {
            let px_coord = ((col as f32 + 0.5) / GLOSS_COLS as f32) * 2. - 1.;
            let alpha = gloss_alpha([px_coord, py], tilt, gloss);
            if alpha <= 0.0005 {
                continue;
            }
            let x0 = page.origin.x + page.size.width * (col as f32 / GLOSS_COLS as f32);
            let x1 = page.origin.x + page.size.width * ((col + 1) as f32 / GLOSS_COLS as f32);
            let tile = Bounds::from_corners(point(x0, y0), point(x1, y1));
            window.paint_quad(fill(tile, Rgba { r: 1., g: 1., b: 1., a: alpha }));
        }
    }
}

fn paint_rings_cpu(
    page: Bounds<Pixels>,
    radius: f32,
    density: f32,
    list: &[(f32, f32)],
    band_width: f32,
    rgb_color: Rgba,
    window: &mut Window,
) {
    let step = band_width / density / RINGS as f32;
    for &(inset, alpha) in list {
        let effective_alpha = ring_alpha(alpha, rgb_color);
        if effective_alpha <= 0.001 {
            continue;
        }
        let inset = px(inset / density);
        let ring = Bounds::new(
            page.origin + point(inset, inset),
            size(page.size.width - inset * 2., page.size.height - inset * 2.),
        );
        if ring.size.width <= px(0.) || ring.size.height <= px(0.) {
            break;
        }
        window.paint_quad(quad(
            ring,
            px((radius / density - f32::from(inset)).max(0.)),
            transparent_black(),
            px(step),
            Rgba { a: effective_alpha, ..rgb_color },
            Default::default(),
        ));
    }
}

/// The scenery sheet shade for the workspace canvas pass. Widths, margin and
/// radius are framebuffer pixels, as in Godot's sheet shader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SceneryShade {
    margin: f32,
    corner_radius: f32,
    shadow: f32,
    shadow_width: f32,
    /// Godot's `content_gloss · lean³ · 0.12` at rest: scenery sheets do not tilt.
    gloss: f32,
}

impl SceneryShade {
    fn new(resolved: ResolvedSheet) -> Self {
        Self {
            margin: resolved.edge_margin,
            corner_radius: resolved.corner_radius,
            shadow: resolved.shadow.clamp(0., 1.),
            shadow_width: resolved.shadow_width.max(1.),
            gloss: gloss_alpha([0., 0.], [0., 0.], resolved.gloss),
        }
    }

    /// `[page, (radius, shadow, width, gloss)]` for `bounds`, in window
    /// device pixels: the page is the canvas inset by the edge margin.
    pub(crate) fn uniforms(&self, bounds: Bounds<Pixels>, backing: f32) -> [[f32; 4]; 2] {
        let page = inset_page(bounds, self.margin, backing);
        [
            [
                f32::from(page.left()) * backing,
                f32::from(page.top()) * backing,
                f32::from(page.size.width) * backing,
                f32::from(page.size.height) * backing,
            ],
            [self.corner_radius, self.shadow, self.shadow_width, self.gloss],
        ]
    }
}

impl Desktop {
    /// Scenery worlds shade their sheet in the workspace canvas pass, or
    /// None when no sheet effect is active (no capture is made then).
    pub(crate) fn scenery_shade(&self) -> Option<SceneryShade> {
        if !canvas_pass_shades_scenery(self.world.path(), WGPU_RENDERER) {
            return None;
        }
        let gate = &self.decorations.gate;
        resolve_sheet(
            self.world.path(),
            self.settings.settings.effects.as_ref().and_then(|e| e.sheet.as_ref()),
            &self.world_settings.scenery.sheet,
            gate.weight("sheet.shadow"),
            gate.weight("sheet.gloss"),
        )
        .map(SceneryShade::new)
    }

    /// The shade over the workspace sheet, or None when no sheet-shade effect is active.
    pub(crate) fn sheet_shade(&self) -> Option<impl IntoElement + use<>> {
        let effects_sheet = self.settings.settings.effects.as_ref().and_then(|e| e.sheet.as_ref());
        let gate = &self.decorations.gate;
        let resolved = resolve_overlay_sheet(
            self.world.path(),
            WGPU_RENDERER,
            effects_sheet,
            &self.world_settings.scenery.sheet,
            gate.weight("sheet.shadow"),
            gate.weight("sheet.gloss"),
        )?;
        let tilt = if self.world.path() == "flat-3d" {
            self.adaptive.tilt().to_array()
        } else {
            [0., 0.]
        };
        // Preserve pane_fill's alpha on flat worlds; scenery worlds sit over 3D
        // landscapes with panel_opacity = 0 so they never paint a pane_fill border.
        let edge_color = if resolved.paint_edge_fill {
            self.pane_fill
        } else {
            Rgba { a: 0., ..self.pane_fill }
        };
        let plan = shade_plan(WGPU_RENDERER, resolved.shadow, resolved.shadow_width);
        Some(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    // The shader's margin, width and radius are framebuffer pixels.
                    let density = window.scale_factor().max(1.);
                    let extent = [
                        f32::from(bounds.size.width) * density,
                        f32::from(bounds.size.height) * density,
                    ];
                    let inset = resolved.edge_margin
                        + effective_sheet_padding(true, resolved.scenery_padding, extent);
                    let page = inset_page(bounds, inset, density);
                    if resolved.paint_edge_fill && inset > 0. && edge_color.a > 0.001 {
                        // Paint the outer paper-margin border around the inset page,
                        // scaled by pane_fill's alpha (skipped when fully transparent).
                        let inset_x = (page.left() - bounds.left()).max(px(0.));
                        let inset_y = (page.top() - bounds.top()).max(px(0.));
                        let top = Bounds::new(bounds.origin, size(bounds.size.width, inset_y));
                        let bottom = Bounds::new(
                            point(bounds.left(), page.bottom()),
                            size(bounds.size.width, (bounds.bottom() - page.bottom()).max(px(0.))),
                        );
                        let left = Bounds::new(
                            point(bounds.left(), page.top()),
                            size(inset_x, page.size.height),
                        );
                        let right = Bounds::new(
                            point(page.right(), page.top()),
                            size((bounds.right() - page.right()).max(px(0.)), page.size.height),
                        );
                        for strip in [top, bottom, left, right] {
                            if !strip.is_empty() {
                                window.paint_quad(fill(strip, edge_color));
                            }
                        }
                    }
                    if page.is_empty() {
                        return;
                    }
                    let corner_radius = clamped_corner_radius(resolved.corner_radius, page, density);
                    match &plan {
                        ShadePlan::Wgpu => {
                            if let Some(bg) = wgpu_gloss_background(resolved.gloss, tilt) {
                                if corner_radius > px(0.) {
                                    window.paint_quad(quad(
                                        page,
                                        corner_radius,
                                        bg,
                                        px(0.),
                                        transparent_black(),
                                        Default::default(),
                                    ));
                                } else {
                                    window.paint_quad(fill(page, bg));
                                }
                            }
                            if let Some(bg) = wgpu_shadow_background(resolved.shadow, resolved.shadow_width) {
                                window.paint_quad(quad(
                                    page,
                                    corner_radius,
                                    bg,
                                    px(0.),
                                    transparent_black(),
                                    Default::default(),
                                ));
                            }
                        }
                        ShadePlan::Cpu { shadow_rings } => {
                            paint_gloss_cpu(page, corner_radius, resolved.gloss, tilt, window);
                            if !shadow_rings.is_empty() {
                                paint_rings_cpu(
                                    page,
                                    resolved.corner_radius,
                                    density,
                                    shadow_rings,
                                    resolved.shadow_width,
                                    Rgba { r: 0., g: 0., b: 0., a: 1. },
                                    window,
                                );
                            }
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

#[cfg(test)]
#[path = "sheet_shade_parity.rs"]
mod parity;

#[cfg(test)]
mod tests {
    use super::{
        Bounds, EffectSheet, Rgba, SceneryShade, ShadePlan, canvas_pass_shades_scenery, clamped_corner_radius, effective_sheet_padding,
        gloss_alpha, inset_page, point, px, resolve_overlay_sheet, resolve_sheet, ring_alpha,
        rings, shade_plan, size, wall_pass_shades_ink, wgpu_gloss_background,
        wgpu_shadow_background, world_settings,
    };

    #[test]
    fn wgpu_plan_skips_cpu_ring_allocations_while_cpu_fallback_keeps_them() {
        assert!(matches!(shade_plan(true, 0.5, 48.), ShadePlan::Wgpu));
        match shade_plan(false, 0.5, 48.) {
            ShadePlan::Cpu { shadow_rings } => {
                assert!(!shadow_rings.is_empty());
            }
            ShadePlan::Wgpu => panic!("expected CPU ring fallback when wgpu is false"),
        }
    }

    #[test]
    fn wgpu_background_builders_preserve_alpha_tilt_and_curves() {
        assert!(wgpu_shadow_background(0.0, 48.).is_none());
        assert!(wgpu_shadow_background(0.5, 0.).is_none());
        let shadow = wgpu_shadow_background(0.5, 48.).unwrap();
        assert_eq!(shadow, gpui::inward_band_fill(Rgba { r: 0., g: 0., b: 0., a: 0.5 }, 48., gpui::InwardBandCurve::Quadratic));

        assert!(wgpu_gloss_background(0., [0.05, 0.08]).is_none());
        let untilted = wgpu_gloss_background(1.0, [0., 0.]).unwrap();
        assert_eq!(untilted.as_solid(), Some(gpui::Hsla::from(Rgba { r: 1., g: 1., b: 1., a: 0.015 })));
        let tilted = wgpu_gloss_background(0.5, [0.05, -0.08]).unwrap();
        assert!(tilted.as_solid().is_none());
        assert_eq!(tilted, gpui::sheet_gloss_fill(Rgba { r: 1., g: 1., b: 1., a: 0.06 }, [0.05, -0.08]));
    }

    #[test]
    fn translucent_pane_fill_scales_ring_alpha() {
        let translucent = Rgba { r: 0.1, g: 0.12, b: 0.15, a: 0.4 };
        let clear = Rgba { r: 0.1, g: 0.12, b: 0.15, a: 0. };
        assert!((ring_alpha(0.8, translucent) - 0.32).abs() < 1e-6);
        assert_eq!(ring_alpha(0.8, clear), 0.);
    }

    #[test]
    fn the_band_darkens_most_at_the_edge() {
        let rings_of = |shadow: f32| rings(shadow, 48.);
        let rings = rings(0.5, 48.);
        assert_eq!(rings[0].0, 0.);
        assert!((rings[0].1 - 0.5 * (1f32 - 0.5 / 32.).powi(2)).abs() < 1e-6);
        assert!(rings.windows(2).all(|pair| pair[0].1 > pair[1].1 && pair[1].0 > pair[0].0));
        assert!(rings.last().unwrap().0 < 48.);
        assert!(rings_of(0.).is_empty());
    }

    #[test]
    fn content_gloss_tracks_tilt_direction_and_matches_flat_rest() {
        // Untilted sheet: lean = 0.5 everywhere -> 0.5^3 * 0.12 = 0.015.
        assert!((gloss_alpha([0., 0.], [0., 0.], 1.) - 0.015).abs() < 1e-6);
        assert!((gloss_alpha([1., -1.], [0., 0.], 1.) - 0.015).abs() < 1e-6);
        // Tilted sheet: positive lean corner brightens sharply, opposite side dims.
        let tilt = [0.05, 0.08];
        let bright = gloss_alpha([1., 1.], tilt, 1.);
        let mid = gloss_alpha([0., 0.], tilt, 1.);
        let dim = gloss_alpha([-1., -1.], tilt, 1.);
        assert!(bright > mid && mid > dim, "{bright} > {mid} > {dim}");
        // Clamped at lean = 1 -> 0.12 * content_gloss.
        assert!((gloss_alpha([1., 1.], [0.5, 0.5], 0.5) - 0.06).abs() < 1e-6);
    }

    #[test]
    fn scenery_sheet_uses_world_corner_radius_and_gloss_without_pane_fill_border() {
        let defaults = world_settings::Sheet::default();
        // Default scenery worlds (gloss = 0, edge_shadow = 0, edge_blur = 32):
        // panel_opacity = 0 in Godot's pane-managed workspace, so no pane_fill
        // border or overlay is painted.
        for world in ["snowy-hill", "bistro"] {
            assert!(resolve_sheet(world, None, &defaults, 1., 1.).is_none(), "{world}");
        }

        // World sheet corner_radius + content_gloss apply without any [effects.sheet].
        let authored = world_settings::Sheet {
            padding: 36.,
            content_gloss: 0.4,
            corner_radius: 26.,
            edge_blur: 32.,
        };
        for world in ["snowy-hill", "bistro"] {
            let resolved = resolve_sheet(world, None, &authored, 1., 0.5).expect(world);
            assert_eq!(resolved.corner_radius, 26.);
            assert!((resolved.gloss - 0.2).abs() < 1e-6);
            assert_eq!(resolved.scenery_padding, 36.);
            assert!(!resolved.paint_edge_fill);
        }

        // [effects.sheet].edge_shadow inherits scenery.sheet.corner_radius unless
        // [effects.sheet].corner_radius explicitly overrides it (Godot precedence).
        let shadow_only = EffectSheet { edge_shadow: Some(0.5), ..EffectSheet::default() };
        let inherited = resolve_sheet("snowy-hill", Some(&shadow_only), &authored, 1., 1.).unwrap();
        assert_eq!(inherited.corner_radius, 26.);
        assert_eq!(inherited.shadow, 0.5);
        assert!(!inherited.paint_edge_fill);

        let override_radius = EffectSheet {
            edge_shadow: Some(0.5),
            corner_radius: Some(10.),
            content_gloss: Some(0.8),
            edge_margin: Some(16.),
            ..EffectSheet::default()
        };
        let overridden = resolve_sheet("bistro", Some(&override_radius), &authored, 1., 1.).unwrap();
        assert_eq!(overridden.corner_radius, 10.);
        assert_eq!(overridden.gloss, 0.8);
        assert_eq!(overridden.edge_margin, 16.);
        assert!(!overridden.paint_edge_fill);
    }

    #[test]
    fn flat_worlds_keep_shadow_but_only_3d_uses_margin_and_gloss() {
        let scenery = world_settings::Sheet {
            padding: 40.,
            content_gloss: 0.9,
            corner_radius: 24.,
            edge_blur: 32.,
        };
        for world in ["flat-2d", "flat-3d"] {
            assert!(resolve_sheet(world, None, &scenery, 1., 1.).is_none(), "{world}");
            let blur_only = EffectSheet {
                edge_blur: Some(32.),
                corner_radius: Some(18.),
                ..EffectSheet::default()
            };
            assert!(resolve_sheet(world, Some(&blur_only), &scenery, 1., 1.).is_none(), "{world}");
            let page = EffectSheet {
                content_gloss: Some(0.8),
                edge_margin: Some(12.),
                ..EffectSheet::default()
            };
            assert_eq!(resolve_sheet(world, Some(&page), &scenery, 1., 1.).is_some(), world == "flat-3d");
            let fx = EffectSheet {
                content_gloss: Some(0.8),
                edge_blur: Some(16.),
                corner_radius: Some(18.),
                edge_margin: Some(12.),
                edge_shadow: Some(0.4),
                ..EffectSheet::default()
            };
            let resolved = resolve_sheet(world, Some(&fx), &scenery, 1., 1.).expect(world);
            assert_eq!(resolved.corner_radius, 0.);
            assert_eq!(resolved.gloss, if world == "flat-3d" { 0.8 } else { 0. });
            assert_eq!(resolved.edge_margin, if world == "flat-3d" { 12. } else { 0. });
            assert_eq!(resolved.shadow, 0.4);
            assert_eq!(resolved.scenery_padding, 0.);
            assert!(resolved.paint_edge_fill);
        }
    }

    #[test]
    fn scenery_padding_matches_godot_pane_managed_suppression_and_standalone_clamp() {
        // Pane-managed workspaces suppress legacy sheet.padding so WorkspacePane's
        // terminal_window.padding is not double-applied (`TerminalWorld.gd:5831-5832`).
        assert_eq!(effective_sheet_padding(true, 24., [1600., 1000.]), 0.);
        assert_eq!(effective_sheet_padding(true, 100., [1600., 1000.]), 0.);

        // Standalone sheets clamp to 20% of the shorter edge (`TerminalWorld.gd:969`).
        assert_eq!(effective_sheet_padding(false, 24., [1600., 1000.]), 24.);
        assert_eq!(effective_sheet_padding(false, 500., [1600., 1000.]), 200.);
        assert_eq!(effective_sheet_padding(false, -10., [1600., 1000.]), 0.);

        // Page inset and corner radius convert framebuffer px to logical px and clamp to half-size.
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(100.), px(60.)));
        let inset = inset_page(bounds, 20., 2.);
        assert_eq!(inset, Bounds::new(point(px(20.), px(30.)), size(px(80.), px(40.))));
        assert_eq!(clamped_corner_radius(18., inset, 2.), px(9.));
        assert_eq!(clamped_corner_radius(100., inset, 2.), px(20.));
    }

    #[test]
    fn flat_3d_wgpu_avoids_a_second_shadow_gloss_and_margin_overlay() {
        assert!(wall_pass_shades_ink("flat-3d", true));
        assert!(!wall_pass_shades_ink("flat-3d", false));
        assert!(!wall_pass_shades_ink("flat-2d", true));
        assert!(!wall_pass_shades_ink("snowy-hill", true));
        assert!(!wall_pass_shades_ink("bistro", true));

        let scenery = world_settings::Sheet::default();
        let margin_only = EffectSheet { edge_margin: Some(25.), ..EffectSheet::default() };
        assert!(resolve_overlay_sheet("flat-3d", true, Some(&margin_only), &scenery, 1., 1.).is_none());
        let metal_margin = resolve_overlay_sheet("flat-3d", false, Some(&margin_only), &scenery, 1., 1.)
            .expect("legacy Metal keeps fallback margin overlay");
        assert_eq!(metal_margin.edge_margin, 25.);

        let all_three = EffectSheet {
            edge_margin: Some(25.),
            content_gloss: Some(0.8),
            edge_shadow: Some(0.4),
            ..EffectSheet::default()
        };
        assert!(resolve_overlay_sheet("flat-3d", true, Some(&all_three), &scenery, 1., 1.).is_none());
        assert!(resolve_overlay_sheet("flat-2d", true, Some(&all_three), &scenery, 1., 1.).is_some());
    }

    #[test]
    fn scenery_on_wgpu_shades_in_the_canvas_pass_instead_of_an_overlay() {
        for world in ["snowy-hill", "bistro"] {
            assert!(canvas_pass_shades_scenery(world, true));
            assert!(!canvas_pass_shades_scenery(world, false));
        }
        assert!(!canvas_pass_shades_scenery("flat-2d", true));
        assert!(!canvas_pass_shades_scenery("flat-3d", true));
        let scenery = world_settings::Sheet::default();
        let shaded = EffectSheet { edge_shadow: Some(0.4), content_gloss: Some(0.8), ..EffectSheet::default() };
        assert!(resolve_overlay_sheet("bistro", true, Some(&shaded), &scenery, 1., 1.).is_none(), "no darkened gaps");
        assert!(resolve_overlay_sheet("bistro", false, Some(&shaded), &scenery, 1., 1.).is_some());
        assert!(resolve_overlay_sheet("flat-2d", true, Some(&shaded), &scenery, 1., 1.).is_some());
    }

    #[test]
    fn scenery_shade_uniforms_place_the_page_in_device_pixels() {
        let scenery = world_settings::Sheet { corner_radius: 12., ..world_settings::Sheet::default() };
        let sheet = EffectSheet { edge_shadow: Some(1.5), edge_margin: Some(20.), content_gloss: Some(1.), ..EffectSheet::default() };
        let resolved = resolve_sheet("snowy-hill", Some(&sheet), &scenery, 1., 1.).unwrap();
        let shade = SceneryShade::new(resolved);
        let bounds = Bounds::new(point(px(10.), px(40.)), size(px(400.), px(300.)));
        let [page, params] = shade.uniforms(bounds, 2.);
        // 20 framebuffer pixels are 10 points at 2x.
        assert_eq!(page, [40., 100., 760., 560.]);
        assert_eq!(params[0], 12.);
        assert_eq!(params[1], 1., "shadow clamps like the shader");
        assert_eq!(params[2], 48.);
        assert_eq!(params[3], gloss_alpha([0., 0.], [0., 0.], 1.));
        assert!((params[3] - 0.015).abs() < 1e-6, "lean 0.5 at rest: 0.5³ · 0.12");
    }
}
