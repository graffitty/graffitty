//! Sheet edge blur and content gloss must match Godot's
//! `terminal_sheet_common.gdshaderinc`.
//!
//! - `godot` below is an independent transcription of that shader. Golden
//!   vectors were evaluated in float64 from the shader text, not from GPUI.
//! - `wgpu` transcribes the `InwardBand` (tag 5) and `SheetGloss` (tag 6)
//!   branches of `fork/gpui-wgpu/src/shaders.wgsl` and `sheet_shade`'s draw
//!   order, so a pixel can be composited both ways.
//! - Both sources are pinned by their formula lines. A shader edit fails the
//!   pin until the transcription and goldens follow it.

use super::{
    EffectSheet, Rgba, ShadePlan, gloss_alpha, resolve_sheet, shade_plan, wgpu_gloss_background,
    wgpu_shadow_background, world_settings,
};

const GODOT: &str = include_str!("../../../godot/project/scenes/terminal_sheet_common.gdshaderinc");
const GODOT_FLAT_2D: &str = include_str!("../../../godot/project/scenes/Flat2DWorld.gd");
const GODOT_WORLD: &str = include_str!("../../../godot/project/scenes/TerminalWorld.gd");
const WGSL: &str = include_str!("../../../../fork/gpui-wgpu/src/shaders.wgsl");

/// Formula tolerance; goldens are rounded to 7 places.
const EPS: f32 = 1e-5;
/// Composite tolerance: half an 8-bit step.
const PIXEL: f32 = 0.5 / 255.;

fn squash(source: &str) -> String {
    source.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn assert_pinned(source: &str, name: &str, lines: &[&str]) {
    let source = squash(source);
    for line in lines {
        assert!(
            source.contains(&squash(line)),
            "{name} no longer contains `{line}`: update sheet_shade_parity.rs's transcription and goldens"
        );
    }
}

fn close(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

fn assert_pixel(label: &str, got: [f32; 4], want: [f32; 4]) {
    assert!(
        got.iter().zip(want).all(|(g, w)| close(*g, w, PIXEL)),
        "{label}: GPUI {got:?} vs Godot {want:?}"
    );
}

/// `terminal_sheet_common.gdshaderinc`, workspace canvas, no defocus.
mod godot {
    pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }

    pub fn rounded_box(p: [f32; 2], half: [f32; 2], r: f32) -> f32 {
        let q = [p[0].abs() - half[0] + r, p[1].abs() - half[1] + r];
        q[0].max(0.).hypot(q[1].max(0.)) + q[0].max(q[1]).min(0.) - r
    }

    /// Panel background mask; `d` is in framebuffer pixels, negative inside.
    pub fn mask(d: f32, edge_blur: f32) -> f32 {
        1. - smoothstep(-edge_blur.max(1.5), 0., d)
    }

    pub fn lean(p: [f32; 2], tilt: [f32; 2]) -> f32 {
        ((p[0] * tilt[1] + p[1] * tilt[0]) * 2. + 0.5).clamp(0., 1.)
    }

    pub struct Sheet {
        pub edge_blur: f32,
        pub edge_shadow: f32,
        pub edge_shadow_width: f32,
        pub content_gloss: f32,
        pub panel_opacity: f32,
        pub panel_color: [f32; 3],
        pub ink_gain: f32,
        pub exposure_compensation: f32,
    }

    impl Sheet {
        /// Godot's flat worlds: radius and edge blur are forced to 0
        /// (`TerminalWorld.gd` `backdrop_fill_viewport`, `Flat2DWorld.gd`) and
        /// the panel is never drawn (`panel_opacity = 0` when floating).
        pub fn flat(edge_shadow: f32, content_gloss: f32) -> Self {
            Self {
                edge_blur: 0.,
                edge_shadow,
                edge_shadow_width: 48.,
                content_gloss,
                panel_opacity: 0.,
                panel_color: [0.; 3],
                ink_gain: 1.,
                exposure_compensation: 1.,
            }
        }

        /// Framebuffer result (premultiplied rgb, alpha) of one canvas pixel
        /// `ink` (premultiplied) at edge distance `d` with gloss `lean`.
        pub fn shade(&self, ink: [f32; 4], d: f32, lean: f32) -> [f32; 4] {
            let a = ink[3];
            let mut rgb = [0, 1, 2].map(|i| ink[i] / a.max(1e-4));
            let mask = mask(d, self.edge_blur);
            if self.edge_shadow > 0. {
                let band = (1. + d / self.edge_shadow_width.max(1.)).clamp(0., 1.);
                rgb = rgb.map(|c| c * (1. - self.edge_shadow.clamp(0., 1.) * band * band));
            }
            let lit = rgb.map(|c| c + self.content_gloss * lean.powi(3) * 0.12 * a);
            let background = self.panel_opacity * mask;
            let alpha = a + background * (1. - a);
            let albedo = [0, 1, 2].map(|i| {
                (lit[i] * a * self.ink_gain + self.panel_color[i] * background * (1. - a))
                    / (alpha * self.exposure_compensation).max(1e-4)
            });
            [
                albedo[0] * alpha,
                albedo[1] * alpha,
                albedo[2] * alpha,
                alpha,
            ]
        }
    }
}

/// `shaders.wgsl` tags 5 and 6 plus `Desktop::sheet_shade`'s draw order:
/// gloss over the page, then the shadow band (no edge-blur feathering, matching
/// Godot's disabled flat edge blur and `panel_opacity = 0`).
mod wgpu {
    pub fn inward_band(inward: f32, width: f32, smooth: bool) -> f32 {
        if width <= 0. || inward >= width {
            return 0.;
        }
        let edge = (inward + 0.5).clamp(0., 1.);
        let t = (1. - inward / width).clamp(0., 1.);
        edge * if smooth { t * t * (3. - 2. * t) } else { t * t }
    }

    pub fn sheet_gloss(p: [f32; 2], tilt: [f32; 2], peak: f32) -> f32 {
        let lean = ((p[0] * tilt[1] + p[1] * tilt[0]) * 2. + 0.5).clamp(0., 1.);
        peak * lean * lean * lean
    }

    fn over(dst: [f32; 4], rgb: [f32; 3], alpha: f32) -> [f32; 4] {
        let keep = 1. - alpha;
        [
            rgb[0] * alpha + dst[0] * keep,
            rgb[1] * alpha + dst[1] * keep,
            rgb[2] * alpha + dst[2] * keep,
            alpha + dst[3] * keep,
        ]
    }

    pub struct Shade {
        pub edge_shadow: f32,
        pub edge_shadow_width: f32,
        #[allow(dead_code)]
        pub edge_blur: f32,
        pub content_gloss: f32,
        #[allow(dead_code)]
        pub pane_fill: [f32; 4],
    }

    impl Shade {
        /// Builds the shade pass directly from production `resolve_sheet` logic.
        pub fn from_world(
            world_path: &str,
            effects_sheet: Option<&super::EffectSheet>,
            scenery_sheet: &super::world_settings::Sheet,
            pane_fill: [f32; 4],
        ) -> Self {
            match super::resolve_sheet(world_path, effects_sheet, scenery_sheet, 1., 1.) {
                Some(resolved) => Self {
                    edge_shadow: resolved.shadow,
                    edge_shadow_width: resolved.shadow_width,
                    edge_blur: 0.,
                    content_gloss: resolved.gloss,
                    pane_fill,
                },
                None => Self {
                    edge_shadow: 0.,
                    edge_shadow_width: 48.,
                    edge_blur: 0.,
                    content_gloss: 0.,
                    pane_fill,
                },
            }
        }

        /// One premultiplied canvas pixel `inward` pixels inside the page at
        /// page position `p` in `[-1, 1]`, gated by production background builders.
        pub fn shade(
            &self,
            canvas: [f32; 4],
            inward: f32,
            p: [f32; 2],
            tilt: [f32; 2],
        ) -> [f32; 4] {
            let mut out = canvas;
            if super::wgpu_gloss_background(self.content_gloss, tilt).is_some() {
                out = over(
                    out,
                    [1.; 3],
                    super::gloss_alpha(p, tilt, self.content_gloss),
                );
            }
            if super::wgpu_shadow_background(self.edge_shadow, self.edge_shadow_width).is_some() {
                let shadow = self.edge_shadow.clamp(0., 1.);
                out = over(
                    out,
                    [0.; 3],
                    shadow * inward_band(inward, self.edge_shadow_width, false),
                );
            }
            out
        }
    }
}

#[test]
fn godot_sheet_formulas_are_pinned() {
    assert_pinned(
        GODOT,
        "terminal_sheet_common.gdshaderinc",
        &[
            "vec2 q = abs(p) - half_size + vec2(r);",
            "return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;",
            "mask = 1.0 - smoothstep(-max(edge_blur, 1.5), 0.0, d);",
            "float band = clamp(1.0 + d / max(edge_shadow_width, 1.0), 0.0, 1.0);",
            "ink_rgb *= 1.0 - clamp(edge_shadow, 0.0, 1.0) * band * band;",
            "float lean = clamp((p.x * tilt_rad.y + p.y * tilt_rad.x) * 2.0 + 0.5, 0.0, 1.0);",
            "lit += content_gloss * pow(lean, 3.0) * 0.12 * ink.a;",
            "vec3 ink_premultiplied = lit * ink.a * ink_gain;",
            "float background_alpha = panel_opacity * mask;",
            "float alpha = ink_alpha + background_alpha * (1.0 - ink_alpha);",
            "ALBEDO = (ink_premultiplied + panel_color.rgb * background_alpha * (1.0 - ink_alpha)) \
             / max(alpha * exposure_compensation, 1e-4);",
        ],
    );
    assert_pinned(
        GODOT_FLAT_2D,
        "Flat2DWorld.gd",
        &[
            "fx_cfg.set_option(\"scene.sheet\",\"corner_radius\",0.0)",
            "fx_cfg.set_option(\"scene.sheet\",\"edge_blur\",0.0)",
        ],
    );
    assert_pinned(
        GODOT_WORLD,
        "TerminalWorld.gd",
        &[
            "if backdrop_fill_viewport: fx_cfg.set_option(\"scene.sheet\", \"corner_radius\", 0.0) fx_cfg.set_option(\"scene.sheet\", \"edge_blur\", 0.0)",
            "0.0 if backdrop_fill_viewport or _floating() else background_opacity",
        ],
    );
}

#[test]
fn wgpu_sheet_band_formulas_are_pinned() {
    assert_pinned(
        WGSL,
        "shaders.wgsl",
        &[
            "let edge = clamp(inward + 0.5, 0.0, 1.0);",
            "let t = clamp(1.0 - inward / width, 0.0, 1.0);",
            "let curve = select(t * t, t * t * (3.0 - 2.0 * t), smoothstep_curve);",
            "return blend_color(input.background_solid, edge * curve);",
            "let lean = clamp((p.x * tilt_y + p.y * tilt_x) * 2.0 + 0.5, 0.0, 1.0);",
            "return blend_color(input.background_solid, lean * lean * lean);",
        ],
    );
}

#[test]
fn godot_reference_reproduces_golden_vectors() {
    // mask(d) for d = -50, -32, -16, -1.5, -0.5, 0, 2.
    let distances = [-50., -32., -16., -1.5, -0.5, 0., 2.];
    for (edge_blur, want) in [
        (0., [1., 1., 1., 1., 0.2592593, 0., 0.]),
        (1., [1., 1., 1., 1., 0.2592593, 0., 0.]),
        (32., [1., 1., 0.5, 0.0063858, 0.0007248, 0., 0.]),
    ] {
        for (d, want) in distances.into_iter().zip(want) {
            let got = godot::mask(d, edge_blur);
            assert!(
                close(got, want, EPS),
                "mask({d}, {edge_blur}) = {got}, want {want}"
            );
        }
    }

    for (p, half, r, want) in [
        ([0., 0.], [100., 60.], 0., -60.),
        ([99., 0.], [100., 60.], 0., -1.),
        ([90., 50.], [100., 60.], 0., -10.),
        ([100., 60.], [100., 60.], 20., 8.284271),
        ([95., 55.], [100., 60.], 20., 1.213203),
        ([-110., 0.], [100., 60.], 20., 10.),
    ] {
        let got = godot::rounded_box(p, half, r);
        assert!(
            close(got, want, EPS),
            "rounded_box({p:?}, {half:?}, {r}) = {got}, want {want}"
        );
    }

    for (tilt, p, lean, _) in GLOSS {
        let got = godot::lean(p, tilt);
        assert!(
            close(got, lean, EPS),
            "lean({p:?}, {tilt:?}) = {got}, want {lean}"
        );
    }

    // (ink, d, sheet, lean) -> framebuffer.
    let shadowless = godot::Sheet::flat(0., 1.);
    let scenery = godot::Sheet {
        edge_blur: 32.,
        content_gloss: 0.,
        panel_opacity: 1.,
        panel_color: [0.1, 0.12, 0.15],
        ..godot::Sheet::flat(0., 0.)
    };
    let graded = godot::Sheet {
        ink_gain: 1.2,
        exposure_compensation: 2.,
        ..godot::Sheet::flat(0., 1.)
    };
    let cases: [(&str, &godot::Sheet, [f32; 4], f32, f32, [f32; 4]); 6] = [
        (
            "rest gloss on a glyph",
            &shadowless,
            [0.5, 0.5, 0.5, 1.],
            -200.,
            0.5,
            [0.515, 0.515, 0.515, 1.],
        ),
        (
            "full lean, half coverage",
            &shadowless,
            [0.25, 0.25, 0.25, 0.5],
            -200.,
            1.,
            [0.28, 0.28, 0.28, 0.5],
        ),
        ("gap stays empty", &shadowless, [0.; 4], -200., 1., [0.; 4]),
        (
            "shadow band",
            &godot::Sheet::flat(0.3, 0.),
            [0.5, 0.5, 0.5, 1.],
            -12.,
            0.5,
            [0.415625, 0.415625, 0.415625, 1.],
        ),
        (
            "panel feather",
            &scenery,
            [0.; 4],
            -8.,
            0.5,
            [0.015625, 0.01875, 0.0234375, 0.15625],
        ),
        (
            "gain and exposure",
            &graded,
            [0.5, 0.5, 0.5, 1.],
            -200.,
            1.,
            [0.372, 0.372, 0.372, 1.],
        ),
    ];
    for (label, sheet, ink, d, lean, want) in cases {
        let got = sheet.shade(ink, d, lean);
        assert!(
            got.iter().zip(want).all(|(g, w)| close(*g, w, EPS)),
            "{label}: {got:?}, want {want:?}"
        );
    }
}

/// (tilt, p, lean, Godot gloss term at full coverage and gloss 1).
const GLOSS: [([f32; 2], [f32; 2], f32, f32); 12] = [
    ([0., 0.], [-1., -1.], 0.5, 0.015),
    ([0., 0.], [0., 0.], 0.5, 0.015),
    ([0., 0.], [1., 1.], 0.5, 0.015),
    ([0., 0.], [1., -1.], 0.5, 0.015),
    ([0.05, 0.08], [-1., -1.], 0.24, 0.00165888),
    ([0.05, 0.08], [0., 0.], 0.5, 0.015),
    ([0.05, 0.08], [1., 1.], 0.76, 0.05267712),
    ([0.05, 0.08], [1., -1.], 0.56, 0.02107392),
    ([0.5, 0.5], [-1., -1.], 0., 0.),
    ([0.5, 0.5], [0., 0.], 0.5, 0.015),
    ([0.5, 0.5], [1., 1.], 1., 0.12),
    ([0.5, 0.5], [1., -1.], 0.5, 0.015),
];

#[test]
fn edge_blur_curve_matches_godot_panel_feather() {
    // Ring-centre goldens for edge_blur 32: rings 0, 8, 16 and 31.
    for (k, want) in [
        (0, 0.9992752),
        (8, 0.8258133),
        (16, 0.4765701),
        (31, 0.0007248),
    ] {
        let got = 1. - godot::mask(-(k as f32 + 0.5), 32.);
        assert!(close(got, want, EPS), "ring centre {k}: {got}, want {want}");
    }
    // The wgpu band equals 1 - mask once its 1 px edge antialiasing is full.
    for edge_blur in [0.5, 1., 32.] {
        for inward in [0.5, 1., 1.5, 8., 16., 31.5, 32., 40.] {
            let got = wgpu::inward_band(inward, f32::max(edge_blur, 1.5), true);
            let want = 1. - godot::mask(-inward, edge_blur);
            assert!(
                close(got, want, EPS),
                "band at {inward} of {edge_blur}: {got}, Godot {want}"
            );
        }
    }
}

#[test]
fn content_gloss_matches_godot_on_full_coverage() {
    for (tilt, p, _, want) in GLOSS {
        let got = gloss_alpha(p, tilt, 1.);
        assert!(
            close(got, want, EPS),
            "gloss_alpha({p:?}, {tilt:?}) = {got}, Godot {want}"
        );
        let shaded = wgpu::sheet_gloss(p, tilt, 0.12);
        assert!(
            close(shaded, want, EPS),
            "SheetGloss({p:?}, {tilt:?}) = {shaded}, Godot {want}"
        );
    }
    // The tilted wgpu fill peaks at Godot's lean = 1 term.
    let tilt = [0.05, 0.08];
    let peak = 0.5 * 0.12;
    assert_eq!(
        wgpu_gloss_background(0.5, tilt),
        Some(gpui::sheet_gloss_fill(
            Rgba {
                r: 1.,
                g: 1.,
                b: 1.,
                a: peak
            },
            tilt
        ))
    );
    // Untilted, the solid fill is Godot's lean = 0.5 term.
    let rest = wgpu_gloss_background(1., [0., 0.]).and_then(|fill| fill.as_solid());
    assert_eq!(
        rest,
        Some(gpui::Hsla::from(Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 0.015
        }))
    );
}

/// Gap G1 (closed): Godot's flat worlds force `edge_blur` and `corner_radius`
/// to 0 and draw no panel (`panel_opacity = 0`), so configured edge blur leaves
/// every canvas pixel as it was.
#[test]
fn flat_sheet_edge_blur_leaves_ink_and_gaps_untouched() {
    let scenery = world_settings::Sheet::default();
    let blur_only = EffectSheet {
        edge_blur: Some(32.),
        corner_radius: Some(18.),
        ..EffectSheet::default()
    };
    let godot = godot::Sheet::flat(0., 0.);
    for world in ["flat-2d", "flat-3d"] {
        assert!(
            resolve_sheet(world, Some(&blur_only), &scenery, 1., 1.).is_none(),
            "{world}: edge_blur alone must not activate sheet_shade"
        );
        for pane_fill in [[0.1, 0.12, 0.15, 1.], [0.1, 0.12, 0.15, 0.4]] {
            let gpui = wgpu::Shade::from_world(world, Some(&blur_only), &scenery, pane_fill);
            for ink in [[0.5, 0.5, 0.5, 1.], [0.; 4]] {
                for inward in [0.5, 4., 16., 31.5] {
                    assert_pixel(
                        &format!("{world}, fill {pane_fill:?}, ink {ink:?}, {inward} px in"),
                        gpui.shade(ink, inward, [0., 0.], [0., 0.]),
                        godot.shade(ink, -inward, 0.5),
                    );
                }
            }
        }
    }

    // Even when `edge_shadow` activates `sheet_shade`, `edge_blur` adds no feathering.
    let blur_and_shadow = EffectSheet {
        edge_blur: Some(32.),
        corner_radius: Some(18.),
        edge_shadow: Some(0.3),
        ..EffectSheet::default()
    };
    let godot_shadow = godot::Sheet::flat(0.3, 0.);
    for world in ["flat-2d", "flat-3d"] {
        let resolved = resolve_sheet(world, Some(&blur_and_shadow), &scenery, 1., 1.)
            .expect("edge_shadow activates sheet_shade");
        assert_eq!(resolved.corner_radius, 0.);
        assert_eq!(resolved.shadow, 0.3);
        assert!(matches!(
            shade_plan(false, resolved.shadow, resolved.shadow_width),
            ShadePlan::Cpu { ref shadow_rings } if !shadow_rings.is_empty()
        ));
        for pane_fill in [[0.1, 0.12, 0.15, 1.], [0.1, 0.12, 0.15, 0.4]] {
            let gpui = wgpu::Shade::from_world(world, Some(&blur_and_shadow), &scenery, pane_fill);
            let ink = [0.5, 0.5, 0.5, 1.];
            for inward in [0.5, 4., 16., 31.5] {
                assert_pixel(
                    &format!("{world} + shadow, fill {pane_fill:?}, {inward} px in"),
                    gpui.shade(ink, inward, [0., 0.], [0., 0.]),
                    godot_shadow.shade(ink, -inward, 0.5),
                );
            }
        }
    }
}

#[test]
fn flat_3d_gloss_adds_only_where_ink_covers() {
    assert!(super::wall_pass_shades_ink("flat-3d", true));
    assert_pinned(
        include_str!("../flat_world.wgsl"),
        "flat_world.wgsl",
        &[
            "let lean = clamp((content_p.x * tilt.y + content_p.y * tilt.x) * 2.0 + 0.5, 0.0, 1.0);",
            "let add = 0.12 * gloss * lean * lean * lean * ink_lin.a * ink_lin.a;",
            "return vec4<f32>(ink_lin.rgb * gain + vec3<f32>(add), ink_lin.a);",
        ],
    );
    let godot = godot::Sheet::flat(0., 1.);
    for (tilt, p, lean, _) in GLOSS {
        for a in [0., 0.5, 1.] {
            let ink = [0.5 * a, 0.25 * a, 0.125 * a, a];
            let add = wgpu::sheet_gloss(p, tilt, 0.12) * a * a;
            assert_pixel(
                &format!("flat-3d, alpha {a}, tilt {tilt:?} at {p:?}"),
                [ink[0] + add, ink[1] + add, ink[2] + add, a],
                godot.shade(ink, -200., lean),
            );
        }
    }
}

/// Scenery stays untilted. The shader scales premultiplied gloss by coverage squared.
#[test]
fn scenery_gloss_adds_only_where_ink_covers() {
    let shader = include_str!("sheet_warp.wgsl");
    assert!(shader.contains("sheet.shade.w * color.a * color.a"));
    assert!(shader.contains("encode_ink(clamp(lit, vec3<f32>(0.0), vec3<f32>(color.a)), color.a)"));
    let godot = godot::Sheet::flat(0., 1.);
    let sheet = world_settings::Sheet {
        content_gloss: 1.,
        ..Default::default()
    };
    for world in ["bistro", "snowy-hill"] {
        assert!(super::canvas_pass_shades_scenery(world, true));
        let resolved = resolve_sheet(world, None, &sheet, 1., 1.).unwrap();
        let shade = super::SceneryShade::new(resolved);
        for a in [0., 0.25, 0.5, 1.] {
            let ink = [0.5 * a, 0.3 * a, 0.2 * a, a];
            let lit = |straight: f32| (straight + shade.gloss * a) * a;
            assert_pixel(
                &format!("{world} at coverage {a}"),
                [lit(0.5), lit(0.3), lit(0.2), a],
                godot.shade(ink, -200., 0.5),
            );
        }
    }
}
