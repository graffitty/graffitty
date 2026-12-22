//! Shared arrival-zoom and tab-transition depth blur math (`scene-core`).
//!
//! Single source of truth for Godot's `tab_scatter_2d.gdshader` /
//! `TabTransition2D.gd` depth blur kernel, ramp, zoom-region mapping and
//! separable pass parameters, shared by both GPUI Metal and GPUI wgpu.
//!
//! Pure Rust (no GPU, GPUI or Godot dependencies).

/// Minimum blur radius (physical device pixels) where depth blur activates
/// (`tab_scatter_2d.gdshader:25`).
pub const DEPTH_BLUR_MIN: f32 = 0.45;

/// Blur radius (physical device pixels) where the smoothstep blend reaches 1.0
/// (`tab_scatter_2d.gdshader:51`).
pub const DEPTH_BLUR_FULL: f32 = 1.25;

/// Peak depth blur radius (physical device pixels) at transition phase 1.0
/// (`TabTransition2D.gd:304`).
pub const DEPTH_BLUR_MAX: f32 = 6.0;

/// Exact normalized 1D weights for Godot's 5-tap Gaussian at half-radius
/// spacing: `exp(-3.0 * (k * 0.5)^2)` for `k in -2..=2`
/// (`tab_scatter_2d.gdshader:14-16`).
pub const NEAR_WEIGHT: f32 = 0.2310643640;
pub const FAR_WEIGHT: f32 = 0.0243540048;
pub const CENTER_WEIGHT: f32 = 1.0 - 2.0 * (NEAR_WEIGHT + FAR_WEIGHT);
pub const GAUSSIAN_5_WEIGHTS: [f32; 5] = [
    FAR_WEIGHT,
    NEAR_WEIGHT,
    CENTER_WEIGHT,
    NEAR_WEIGHT,
    FAR_WEIGHT,
];

/// Standard Hermite smoothstep `[edge0, edge1]`.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if !x.is_finite() || edge1 <= edge0 {
        return 0.0;
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Whether `blur` (physical device pixels) activates the depth blur filter.
pub fn depth_blur_active(blur: f32) -> bool {
    blur.is_finite() && blur > DEPTH_BLUR_MIN
}

/// Godot's `smoothstep(0.45, 1.25, depth_blur)` blend factor between sharp
/// source and blurred result (`tab_scatter_2d.gdshader:51`).
pub fn depth_blur_mix(blur: f32) -> f32 {
    if !depth_blur_active(blur) {
        return 0.0;
    }
    smoothstep(DEPTH_BLUR_MIN, DEPTH_BLUR_FULL, blur)
}

/// Transition depth blur radius (physical device pixels) for a transition
/// phase in `[0, 1]` (`TabTransition2D.gd:304`).
pub fn depth_blur_radius(phase: f32, dof_enabled: bool) -> f32 {
    if !dof_enabled || !phase.is_finite() {
        return 0.0;
    }
    DEPTH_BLUR_MAX * phase.clamp(0.0, 1.0)
}

/// Source texture region `[x, y, w, h]` in device pixels that, when stretched
/// over `bounds_logical`, magnifies by `ratio` about `center_logical` (relative
/// to `bounds_logical.xy`, matching `ArrivalZoom::place`).
pub fn zoom_source_region(
    bounds_logical: [f32; 4],
    center_logical: [f32; 2],
    ratio: f32,
    backing: f32,
) -> [f32; 4] {
    let [bx, by, bw, bh] = bounds_logical;
    let [cx, cy] = center_logical;
    let ratio = ratio.max(1e-3);
    let backing = backing.max(1e-3);
    [
        (bx + cx * (1.0 - 1.0 / ratio)) * backing,
        (by + cy * (1.0 - 1.0 / ratio)) * backing,
        (bw / ratio) * backing,
        (bh / ratio) * backing,
    ]
}

/// Half-open integer scissor rectangle `[x0, y0, x1, y1]` in output device pixels
/// (`0 <= x0 <= x1 <= out_w`, `0 <= y0 <= y1 <= out_h`).
pub type RasterRect = [u32; 4];

/// Full-resolution 2-pass separable Gaussian blur parameters matching Godot's
/// `tab_scatter_2d.gdshader` (`dFdx(UV) * depth_blur` physical screen pixels
/// and `mix(sharp, sum, smoothstep(0.45, 1.25, depth_blur))`).
///
/// Each pass uniform block is [`PassUniforms`] (64 bytes, 16-byte aligned):
/// - `[0]`: `region` (`[x, y, w, h]` in source texels)
/// - `[1]`: `output` (`[out_w, out_h, step_x, step_y]` in output device px)
/// - `[2]`: `blend` (`[mix_factor, 0.0, 0.0, 0.0]`)
/// - `[3]`: `clip` (`[x0, y0, x1, y1]` in source texels): the sheet. Taps
///   outside it read zero, taps inside clamp to its edge texels, and output
///   pixels whose own sample falls outside it stay transparent. Godot draws
///   each panel as its own quad, so nothing beside the sheet (another layer's
///   ink in the capture) can bleed in and no blur halo spreads past its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthBlurPlan {
    pub pass_size: [u32; 2],
    pub radius: f32,
    pub mix: f32,
    pub horiz: PassUniforms,
    pub vert: PassUniforms,
    pub horiz_raster: RasterRect,
    pub vert_raster: RasterRect,
}

/// One `layer_blur.wgsl` pass: `[region, output, blend, clip]`.
pub type PassUniforms = [[f32; 4]; 4];

/// `[x, y, w, h]` as the `[x0, y0, x1, y1]` clip row.
fn clip_of([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    [x, y, x + w, y + h]
}

/// Conservative integer pixel range `[start, end)` along one axis containing
/// every fragment center `x + 0.5` whose mapped sample `region_origin +
/// (x + 0.5) * (region_extent / out_len)` can land on `[clip_min, clip_max]`.
///
/// A ±1 px safety margin guarantees exact edge ties under GPU f32 rounding are
/// always rasterized and decided by `layer_blur.wgsl`'s own `on_sheet(p)`.
fn visible_axis(
    region_origin: f32,
    region_extent: f32,
    out_len: u32,
    clip_min: f32,
    clip_max: f32,
) -> [u32; 2] {
    if out_len == 0 || !region_extent.is_finite() || region_extent <= 0.0 {
        return [0, out_len];
    }
    let texel = region_extent / out_len as f32;
    if !texel.is_finite() || texel <= 0.0 {
        return [0, out_len];
    }
    let lo = ((clip_min - region_origin) / texel - 0.5).floor() - 1.0;
    let hi = ((clip_max - region_origin) / texel - 0.5).ceil() + 2.0;
    if !lo.is_finite() || !hi.is_finite() {
        return [0, out_len];
    }
    let start = lo.clamp(0.0, out_len as f32) as u32;
    let end = hi.clamp(start as f32, out_len as f32) as u32;
    [start, end]
}

/// Visible destination scissor rectangle `[x0, y0, x1, y1]` in output device
/// pixels where `region` overlaps `source_bounds`.
pub fn visible_raster_rect(
    source_bounds: [f32; 4],
    region: [f32; 4],
    output_size: [u32; 2],
) -> RasterRect {
    let [out_w, out_h] = output_size.map(|v| v.max(1));
    let [sx0, sy0, sx1, sy1] = clip_of(source_bounds);
    let [x0, x1] = visible_axis(region[0], region[2], out_w, sx0, sx1);
    let [y0, y1] = visible_axis(region[1], region[3], out_h, sy0, sy1);
    if x0 >= x1 || y0 >= y1 {
        return [0, 0, 0, 0];
    }
    [x0, y0, x1, y1]
}

/// Whether the zoomed `region` reaches past `source_bounds` (any zoom out,
/// `ratio < 1`): a plain crop would then show capture texels beside the sheet.
pub fn region_overflows(source_bounds: [f32; 4], region: [f32; 4]) -> bool {
    const SLACK: f32 = 1e-3;
    let [sx0, sy0, sx1, sy1] = clip_of(source_bounds);
    let [rx0, ry0, rx1, ry1] = clip_of(region);
    rx0 < sx0 - SLACK || ry0 < sy0 - SLACK || rx1 > sx1 + SLACK || ry1 > sy1 + SLACK
}

/// One unblurred pass of `region` clipped to `source_bounds`, for frames whose
/// blur is below the 0.45 px threshold but whose region overflows the sheet.
pub fn sharp_pass(source_bounds: [f32; 4], region: [f32; 4], output_size: [u32; 2]) -> PassUniforms {
    let [w, h] = output_size.map(|v| v.max(1) as f32);
    [region, [w, h, 0.0, 0.0], [0.0; 4], clip_of(source_bounds)]
}

impl DepthBlurPlan {
    /// Builds a full-resolution separable plan for `region` (zoomed source
    /// texels `[zx, zy, zw, zh]`) drawn from workspace `source_bounds`
    /// (`[bx, by, bw, bh]` in source device texels) into `output_size`
    /// (physical device pixels) at `blur_device_px` (physical device pixels on
    /// screen, matching Godot's `depth_blur`).
    ///
    /// Pass 1 zooms + blurs horizontally while preserving source rows 1:1
    /// (`source_bounds.y..source_bounds.y + source_bounds.h`). Pass 2 zooms +
    /// blurs vertically from those unshrunk rows, eliminating vertical
    /// pre-downsampling loss at `ratio < 1` and viewport-edge clipping at
    /// `ratio > 1`.
    ///
    /// Returns `None` when `blur_device_px <= 0.45`: the caller crops, or runs
    /// [`sharp_pass`] when [`region_overflows`].
    pub fn new(
        source_bounds: [f32; 4],
        region: [f32; 4],
        output_size: [u32; 2],
        blur_device_px: f32,
    ) -> Option<Self> {
        if !depth_blur_active(blur_device_px) {
            return None;
        }
        let pass_size = output_size.map(|v| v.max(1));
        let [w, h] = [pass_size[0] as f32, pass_size[1] as f32];
        let mix = depth_blur_mix(blur_device_px);
        let clip = clip_of(source_bounds);
        let horiz = [
            [region[0], source_bounds[1], region[2], source_bounds[3]],
            [w, h, blur_device_px, 0.0],
            [mix, 0.0, 0.0, 0.0],
            clip,
        ];
        let sy = h / source_bounds[3].max(1e-3);
        let vert_region = [0.0, (region[1] - source_bounds[1]) * sy, w, region[3] * sy];
        // The temp holds exactly the sheet's rows (columns beside the sheet
        // are already transparent), so its own extent is the clip.
        let vert = [
            vert_region,
            [w, h, 0.0, blur_device_px],
            [mix, 0.0, 0.0, 0.0],
            [0.0, 0.0, w, h],
        ];
        let [vx0, vx1] = visible_axis(region[0], region[2], pass_size[0], clip[0], clip[2]);
        let [vy0, vy1] = visible_axis(vert_region[1], vert_region[3], pass_size[1], 0.0, h);
        let (horiz_raster, vert_raster) = if vx0 >= vx1 || vy0 >= vy1 {
            ([0, 0, 0, 0], [0, 0, 0, 0])
        } else {
            let vert_tex_y = vert_region[3] / h;
            let [hy0, hy1] = if vert_tex_y.is_finite() && vert_tex_y > 0.0 {
                let vert_reach = blur_device_px * vert_tex_y;
                let min_ty = vert_region[1] + (vy0 as f32 + 0.5) * vert_tex_y - vert_reach;
                let max_ty = vert_region[1] + ((vy1 - 1) as f32 + 0.5) * vert_tex_y + vert_reach;
                let lo = ((min_ty.max(0.0) - 0.5).floor() - 1.0).clamp(0.0, h) as u32;
                let hi = ((max_ty.min(h) - 0.5).ceil() + 2.0).clamp(lo as f32, h) as u32;
                [lo, hi]
            } else {
                [0, pass_size[1]]
            };
            ([vx0, hy0, vx1, hy1], [vx0, vy0, vx1, vy1])
        };
        Some(Self {
            pass_size,
            radius: blur_device_px,
            mix,
            horiz,
            vert,
            horiz_raster,
            vert_raster,
        })
    }
}

/// Largest per-pixel ink circle of confusion, pixels (`InkDepthOfField.gd`
/// `MAX_RADIUS`).
pub const INK_MAX_RADIUS: f32 = 24.0;

/// Separable band radii, pixels; bands from [`INK_FIRST_WIDE_BAND`] filter at
/// half resolution (`InkDepthOfField.gd` `BAND_RADII`).
pub const INK_BAND_RADII: [f32; 5] = [0.0, 3.0, 6.0, 12.0, 24.0];
pub const INK_FIRST_WIDE_BAND: usize = 3;

/// One flying transition group's lens (`InkDepthOfField.set_lens`). Units:
/// view depth for `focus` and `depth_range`, pixels for the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InkLens {
    pub focus: f32,
    pub radius: f32,
    pub depth_range: f32,
    pub limit: f32,
    pub minimum: f32,
}

impl InkLens {
    /// This lens on a raster `scale` times the screen's pixels, such as a
    /// capped mobile flight target stretched back to the screen. Godot's
    /// TransitionInk blurs at native size, so the pixel terms shrink with
    /// the raster and the on-screen blur stays put:
    /// `ink_coc(lens.at_raster_scale(s), d) == s * ink_coc(lens, d)`.
    /// A native or larger raster keeps the lens.
    pub fn at_raster_scale(self, scale: f32) -> Self {
        if !(scale > 0.0 && scale < 1.0) {
            return self;
        }
        Self {
            radius: self.radius * scale,
            limit: self.limit.min(INK_MAX_RADIUS) * scale,
            minimum: self.minimum * scale,
            ..self
        }
    }
}

/// `TransitionInk.departure_lens`: staggered glyph flight needs a deeper
/// range than the typing lens and a shared, smooth defocus. Returns
/// `(depth_range, minimum radius)`; phase zero keeps the captured lens.
pub fn departure_lens(depth_range: f32, radius: f32, phase: f32) -> (f32, f32) {
    let open = smoothstep(0.0, 0.04, phase);
    let range = depth_range + (depth_range.max(0.4) - depth_range) * open;
    (range, radius * smoothstep(0.0, 0.18, phase))
}

/// What the typing lens left on a departing capture (`departing_lens` and
/// `departing_radius`): its focus, radius and depth range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepartingLens {
    pub focus: f32,
    pub radius: f32,
    pub depth_range: f32,
}

/// `TransitionInk` lens choice for one flying group at `phase` (its largest
/// `fly`). `depth_mode` marks an arriving Fly Away panel; `departing` is the
/// typing lens a mid-typing departure carries, so its blur never snaps.
pub fn transition_lens(
    dof_enabled: bool,
    focus: f32,
    radius: f32,
    depth_range: f32,
    limit: f32,
    phase: f32,
    depth_mode: bool,
    departing: Option<DepartingLens>,
) -> InkLens {
    if !dof_enabled {
        return InkLens { focus, radius: 0.0, depth_range, limit: 0.0, minimum: 0.0 };
    }
    if let Some(d) = departing.filter(|d| d.radius > 0.0) {
        return InkLens { focus: d.focus, radius: d.radius, depth_range: d.depth_range, limit, minimum: 0.0 };
    }
    let (depth_range, minimum) = if depth_mode {
        (depth_range, phase * DEPTH_BLUR_MAX)
    } else {
        departure_lens(depth_range, radius, phase)
    };
    InkLens { focus, radius, depth_range, limit, minimum }
}

/// The ink circle of confusion, pixels, at view depth `depth` (the radius
/// pass of `InkDepthOfField.gd`). Zero-alpha pixels take none.
pub fn ink_coc(lens: InkLens, depth: f32) -> f32 {
    let d = depth.max(0.001);
    let coc = (1.0 - lens.focus / d).abs() * lens.radius / lens.depth_range.max(0.001);
    lens.minimum.max(coc).min(lens.limit.min(INK_MAX_RADIUS))
}

/// The `[first, last]` bands a lens can reach (`InkDepthOfField._render_callback`):
/// only bands adjacent to its radius range run, so a uniform radius between
/// 3 and 6 px costs two bands, and a lens with no reach runs only the sharp one.
pub fn ink_bands(lens: InkLens) -> (usize, usize) {
    let top = lens.limit.min(INK_BAND_RADII[INK_BAND_RADII.len() - 1]);
    let lower = lens.minimum.clamp(0.0, top.max(0.0));
    let upper = if lens.radius > 0.0 { top } else { lower };
    let (mut first, mut last) = (0, INK_BAND_RADII.len() - 1);
    while first < last && INK_BAND_RADII[first + 1] <= lower {
        first += 1;
    }
    while last > first && INK_BAND_RADII[last - 1] >= upper {
        last -= 1;
    }
    (first, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn departure_lens_opens_the_range_and_eases_in_a_shared_blur() {
        assert_eq!(departure_lens(0.05, 8.0, 0.0), (0.05, 0.0), "phase zero keeps the captured lens");
        let (range, blur) = departure_lens(0.05, 8.0, 0.02);
        assert!((range - (0.05 + 0.35 * 0.5)).abs() < 1e-6, "{range}");
        assert!(blur > 0.0 && blur < 8.0 * 0.1);
        let (range, blur) = departure_lens(0.05, 8.0, 0.5);
        assert!((range - 0.4).abs() < 1e-6 && blur == 8.0, "{range} {blur}");
        // A deeper lens than the flight range keeps its own.
        assert_eq!(departure_lens(0.9, 8.0, 1.0), (0.9, 8.0));
    }

    #[test]
    fn transition_lens_follows_godots_choice() {
        let off = transition_lens(false, 10.0, 8.0, 0.05, 24.0, 0.5, false, None);
        assert_eq!((off.radius, off.limit, off.minimum), (0.0, 0.0, 0.0));
        assert_eq!(ink_coc(off, 0.5), 0.0, "no blur with camera.dof off");
        let carried = DepartingLens { focus: 9.0, radius: 5.0, depth_range: 0.07 };
        let lens = transition_lens(true, 10.0, 8.0, 0.05, 24.0, 0.5, false, Some(carried));
        assert_eq!(lens, InkLens { focus: 9.0, radius: 5.0, depth_range: 0.07, limit: 24.0, minimum: 0.0 });
        assert_eq!(ink_coc(lens, 9.0), 0.0, "the carried focus plane stays sharp");
        let unused = DepartingLens { radius: 0.0, ..carried };
        let fly = transition_lens(true, 10.0, 8.0, 0.05, 24.0, 0.5, false, Some(unused));
        assert_eq!((fly.depth_range, fly.minimum), departure_lens(0.05, 8.0, 0.5));
        let arrival = transition_lens(true, 10.0, 8.0, 0.05, 24.0, 0.5, true, None);
        assert_eq!((arrival.depth_range, arrival.minimum), (0.05, 3.0));
    }

    #[test]
    fn ink_coc_grows_toward_the_camera_within_the_limit() {
        let lens = InkLens { focus: 10.0, radius: 8.0, depth_range: 0.4, limit: 24.0, minimum: 2.0 };
        assert_eq!(ink_coc(lens, 10.0), 2.0, "the shared envelope floors the focus plane");
        assert_eq!(ink_coc(lens, 9.5), 2.0, "a 1.05 px focus spread stays under the floor");
        assert!((ink_coc(lens, 5.0) - 20.0).abs() < 1e-4, "|1 - 10/5| * 8 / 0.4");
        assert_eq!(ink_coc(lens, 0.05), 24.0, "near the camera clamps at the limit");
        assert_eq!(ink_coc(InkLens { limit: 40.0, ..lens }, 0.0), INK_MAX_RADIUS);
        assert_eq!(ink_coc(InkLens { limit: 6.0, ..lens }, 0.05), 6.0);
    }

    /// A capped raster keeps Godot's native on-screen blur: every CoC,
    /// floor and clamp included, scales with the raster.
    #[test]
    fn a_scaled_raster_keeps_the_on_screen_blur() {
        let lens = InkLens { focus: 10.0, radius: 8.0, depth_range: 0.4, limit: 24.0, minimum: 2.0 };
        for scale in [0.85, 0.58, 0.25] {
            for lens in [lens, InkLens { limit: 40.0, ..lens }, InkLens { minimum: 0.0, limit: 6.0, ..lens }] {
                let raster = lens.at_raster_scale(scale);
                assert_eq!((raster.focus, raster.depth_range), (lens.focus, lens.depth_range));
                for depth in [10.0, 9.5, 5.0, 0.05] {
                    let (got, want) = (ink_coc(raster, depth), scale * ink_coc(lens, depth));
                    assert!((got - want).abs() < 1e-4, "{scale} {lens:?} at {depth}: {got} != {want}");
                }
            }
        }
        for scale in [1.0, 1.5, 0.0, f32::NAN] {
            assert_eq!(lens.at_raster_scale(scale), lens, "{scale} keeps the lens");
        }
        // 1440x3120 capped to 0.58: a uniform 6 px floor is 3.5 raster px,
        // which blends the 3 and 6 px bands.
        let floor = InkLens { radius: 0.0, minimum: 6.0, ..lens };
        assert_eq!(ink_bands(floor), (2, 2));
        assert_eq!(ink_bands(floor.at_raster_scale(0.58)), (1, 2));
    }

    #[test]
    fn ink_bands_run_only_the_reachable_bands() {
        let lens = |radius, limit, minimum| InkLens { focus: 1.0, radius, depth_range: 0.4, limit, minimum };
        assert_eq!(ink_bands(lens(0.0, 0.0, 0.0)), (0, 0), "no reach: the sharp band only");
        assert_eq!(ink_bands(lens(0.0, 24.0, 4.5)), (1, 2), "a uniform 4.5 px blends 3 and 6 px");
        assert_eq!(ink_bands(lens(8.0, 24.0, 0.0)), (0, 4));
        assert_eq!(ink_bands(lens(8.0, 6.0, 0.0)), (0, 2), "the limit drops the wide bands");
        assert_eq!(ink_bands(lens(8.0, 24.0, 12.0)), (3, 4), "a wide floor skips full-res bands");
    }

    fn sample_2d(grid: &[f32], w: usize, h: usize, px: f32, py: f32) -> f32 {
        if px < 0.0 || py < 0.0 || px > w as f32 || py > h as f32 {
            return 0.0;
        }
        let fx = px - 0.5;
        let fy = py - 0.5;
        let x0 = fx.floor() as isize;
        let y0 = fy.floor() as isize;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let get = |ix: isize, iy: isize| -> f32 {
            let cx = ix.clamp(0, w as isize - 1) as usize;
            let cy = iy.clamp(0, h as isize - 1) as usize;
            grid[cy * w + cx]
        };
        let top = get(x0, y0) * (1.0 - tx) + get(x0 + 1, y0) * tx;
        let bot = get(x0, y0 + 1) * (1.0 - tx) + get(x0 + 1, y0 + 1) * tx;
        top * (1.0 - ty) + bot * ty
    }

    /// Exact CPU mirror of Godot `tab_scatter_2d.gdshader` 5x5 blur + mix for
    /// one panel texture `src`. Godot shades only fragments on the panel's own
    /// quad; everything beside it stays transparent.
    fn godot_reference_2d(
        src: &[f32],
        src_size: [usize; 2],
        region: [f32; 4],
        out_size: [usize; 2],
        blur: f32,
    ) -> Vec<f32> {
        let [sw, sh] = src_size;
        let [ow, oh] = out_size;
        let tex_x = region[2] / ow as f32;
        let tex_y = region[3] / oh as f32;
        let mix_t = depth_blur_mix(blur);
        let mut out = vec![0.0; ow * oh];
        for y in 0..oh {
            for x in 0..ow {
                let px = region[0] + (x as f32 + 0.5) * tex_x;
                let py = region[1] + (y as f32 + 0.5) * tex_y;
                if px < 0.0 || py < 0.0 || px > sw as f32 || py > sh as f32 {
                    continue;
                }
                let sharp = sample_2d(src, sw, sh, px, py);
                if mix_t <= 0.0 {
                    out[y * ow + x] = sharp;
                    continue;
                }
                let mut sum = 0.0;
                for (ky, &wy) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                    let oy = (ky as f32 - 2.0) * 0.5 * blur * tex_y;
                    for (kx, &wx) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                        let ox = (kx as f32 - 2.0) * 0.5 * blur * tex_x;
                        sum += wx * wy * sample_2d(src, sw, sh, px + ox, py + oy);
                    }
                }
                out[y * ow + x] = sharp * (1.0 - mix_t) + sum * mix_t;
            }
        }
        out
    }

    /// `layer_blur.wgsl` `tap`: zero outside `clip`, clamped to its edge texels inside.
    fn tap(src: &[f32], sw: usize, sh: usize, clip: [f32; 4], px: f32, py: f32) -> f32 {
        if px < clip[0] || py < clip[1] || px > clip[2] || py > clip[3] {
            return 0.0;
        }
        let qx = px.min(clip[2] - 0.5).max(clip[0] + 0.5);
        let qy = py.min(clip[3] - 0.5).max(clip[1] + 0.5);
        sample_2d(src, sw, sh, qx, qy)
    }

    /// Exact CPU mirror of `layer_blur.wgsl` using `DepthBlurPlan`, restricted
    /// to the scissor rectangle `[x0, y0, x1, y1]`.
    fn run_separable_pass(
        src: &[f32],
        src_size: [usize; 2],
        u: PassUniforms,
        scissor: Option<RasterRect>,
    ) -> Vec<f32> {
        let [sw, sh] = src_size;
        let region = u[0];
        let clip = u[3];
        let ow = u[1][0] as usize;
        let oh = u[1][1] as usize;
        let step_x = u[1][2];
        let step_y = u[1][3];
        let mix_t = u[2][0];
        let tex_x = region[2] / ow as f32;
        let tex_y = region[3] / oh as f32;
        let dx = step_x * tex_x;
        let dy = step_y * tex_y;
        let mut out = vec![0.0; ow * oh];
        let [x0, y0, x1, y1] = scissor.map_or([0, 0, ow, oh], |r| r.map(|v| v as usize));
        for y in y0..y1.min(oh) {
            for x in x0..x1.min(ow) {
                let px = region[0] + (x as f32 + 0.5) * tex_x;
                let py = region[1] + (y as f32 + 0.5) * tex_y;
                if px < clip[0] || py < clip[1] || px > clip[2] || py > clip[3] {
                    continue;
                }
                let sharp = tap(src, sw, sh, clip, px, py);
                let mut sum = 0.0;
                for (k, &w) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                    let s = (k as f32 - 2.0) * 0.5;
                    sum += w * tap(src, sw, sh, clip, px + dx * s, py + dy * s);
                }
                out[y * ow + x] = sharp * (1.0 - mix_t) + sum * mix_t;
            }
        }
        out
    }

    fn separable_plan_2d(
        src: &[f32],
        src_size: [usize; 2],
        source_bounds: [f32; 4],
        region: [f32; 4],
        out_size: [usize; 2],
        blur: f32,
    ) -> Vec<f32> {
        let out_u32 = [out_size[0] as u32, out_size[1] as u32];
        let Some(plan) = DepthBlurPlan::new(source_bounds, region, out_u32, blur) else {
            let sharp = sharp_pass(source_bounds, region, out_u32);
            let scissor = visible_raster_rect(source_bounds, region, out_u32);
            return run_separable_pass(src, src_size, sharp, Some(scissor));
        };
        let temp = run_separable_pass(src, src_size, plan.horiz, Some(plan.horiz_raster));
        run_separable_pass(
            &temp,
            [plan.pass_size[0] as usize, plan.pass_size[1] as usize],
            plan.vert,
            Some(plan.vert_raster),
        )
    }

    fn edge_width_10_90(row: &[f32]) -> f32 {
        let crossing = |target: f32| -> f32 {
            for i in 0..row.len() - 1 {
                if row[i] <= target && row[i + 1] >= target {
                    let denom = (row[i + 1] - row[i]).max(1e-12);
                    return i as f32 + 0.5 + (target - row[i]) / denom;
                }
            }
            f32::NAN
        };
        crossing(0.9) - crossing(0.1)
    }

    #[test]
    fn gaussian_weights_match_godot_tab_scatter_2d() {
        let raw: [f64; 5] = [-1.0_f64, -0.5, 0.0, 0.5, 1.0].map(|u| (-3.0 * u * u).exp());
        let total: f64 = raw.iter().sum();
        for (got, want) in GAUSSIAN_5_WEIGHTS.iter().zip(raw.map(|v| (v / total) as f32)) {
            assert!((got - want).abs() < 1e-7, "{got} vs {want}");
        }
        let sum: f32 = GAUSSIAN_5_WEIGHTS.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6);
    }

    #[test]
    fn depth_blur_threshold_ramp_and_radius_match_godot() {
        assert!(!depth_blur_active(0.0));
        assert!(!depth_blur_active(0.45));
        assert!(depth_blur_active(0.46));
        assert_eq!(depth_blur_mix(0.45), 0.0);
        assert!((depth_blur_mix(0.85) - 0.5).abs() < 1e-6);
        assert_eq!(depth_blur_mix(1.25), 1.0);
        assert_eq!(depth_blur_mix(6.0), 1.0);
        assert_eq!(depth_blur_radius(0.5, false), 0.0);
        assert_eq!(depth_blur_radius(0.5, true), 3.0);
        assert_eq!(depth_blur_radius(1.0, true), 6.0);
        assert!(DepthBlurPlan::new([0., 0., 100., 100.], [0., 0., 100., 100.], [100, 100], 0.45).is_none());
    }

    #[test]
    fn zoom_source_region_inverts_arrival_zoom_about_center() {
        let bounds = [10.0, 38.0, 800.0, 600.0];
        let center = [400.0, 300.0];
        let backing = 2.0;
        for ratio in [0.5_f32, 0.75, 1.0, 1.5] {
            let r = zoom_source_region(bounds, center, ratio, backing);
            // Center of output (world local `center`) must map back to `bounds.xy + center`.
            let u = center[0] / bounds[2];
            let v = center[1] / bounds[3];
            let sx = (r[0] + u * r[2]) / backing;
            let sy = (r[1] + v * r[3]) / backing;
            assert!((sx - (bounds[0] + center[0])).abs() < 1e-4);
            assert!((sy - (bounds[1] + center[1])).abs() < 1e-4);
            // Screen-space derivative = 1 / ratio texels per screen device px.
            assert!(((r[2] / (bounds[2] * backing)) - 1.0 / ratio).abs() < 1e-5);
        }
    }

    #[test]
    fn separable_plan_matches_godot_edge_width_across_radii_ratios_and_phases() {
        let w = 128usize;
        let h = 32usize;
        for edge_x in [64usize, 65usize] {
            let mut src = vec![0.0_f32; w * h];
            for y in 0..h {
                for x in edge_x..w {
                    src[y * w + x] = 1.0;
                }
            }
            let bounds = [0., 0., w as f32, h as f32];
            for ratio in [0.5_f32, 0.75, 1.0, 1.5] {
                let region = zoom_source_region(bounds, [w as f32 * 0.5, h as f32 * 0.5], ratio, 1.0);
                for blur in [0.5_f32, 0.85, 1.25, 2.0, 6.0, 12.0] {
                    let g = godot_reference_2d(&src, [w, h], region, [w, h], blur);
                    let s = separable_plan_2d(&src, [w, h], bounds, region, [w, h], blur);
                    let mid = h / 2;
                    let g_row = &g[mid * w..(mid + 1) * w];
                    let s_row = &s[mid * w..(mid + 1) * w];
                    let dw = (edge_width_10_90(s_row) - edge_width_10_90(g_row)).abs();
                    let max_e = g_row
                        .iter()
                        .zip(s_row)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0_f32, f32::max);
                    assert!(
                        dw < 1e-4,
                        "edge_x={edge_x} ratio={ratio} blur={blur}: width delta {dw} px"
                    );
                    assert!(
                        max_e < 1e-5,
                        "edge_x={edge_x} ratio={ratio} blur={blur}: max err {max_e}"
                    );
                }
            }
        }
    }

    #[test]
    fn separable_plan_matches_godot_on_2d_box_corner_and_boundary() {
        let w = 64usize;
        let h = 64usize;
        let mut src = vec![0.0_f32; w * h];
        for y in 24..h {
            for x in 24..w {
                src[y * w + x] = 1.0;
            }
        }
        let bounds = [0.0, 0.0, w as f32, h as f32];
        for ratio in [0.5_f32, 1.0, 1.5] {
            let region = zoom_source_region(bounds, [w as f32 * 0.5, h as f32 * 0.5], ratio, 1.0);
            for blur in [0.65_f32, 0.85, 1.05, 1.25, 2.0, 6.0, 12.0] {
                let g = godot_reference_2d(&src, [w, h], region, [w, h], blur);
                let s = separable_plan_2d(&src, [w, h], bounds, region, [w, h], blur);
                let max_e = g.iter().zip(&s).map(|(a, b)| (a - b).abs()).fold(0.0_f32, f32::max);
                if blur >= DEPTH_BLUR_FULL {
                    assert!(max_e < 1e-5, "ratio={ratio} blur={blur}: expected exact 2D match, got {max_e}");
                } else {
                    // During the 3-frame 0.45..1.25 ramp, per-pass mix stays <= 2.5/255 on 2D corners.
                    assert!(
                        max_e * 255.0 <= 2.5,
                        "ratio={ratio} blur={blur}: 2D corner ramp err {:.2}/255",
                        max_e * 255.0
                    );
                }
            }
        }
        // Boundary transparency (clamp-to-zero outside [0,1]): bottom-right corner fades cleanly.
        let g_edge = godot_reference_2d(&src, [w, h], bounds, [w, h], 6.0);
        let s_edge = separable_plan_2d(&src, [w, h], bounds, bounds, [w, h], 6.0);
        let corner_diff = (g_edge[w * h - 1] - s_edge[w * h - 1]).abs();
        assert!(corner_diff < 1e-5, "boundary clamp-to-zero diff {corner_diff}");
    }

    /// A capture texture with the sheet at `bounds` and `poison` everywhere
    /// else (another layer's ink, overflow, chrome). The sheet is an L of ink
    /// whose arms touch its right and bottom edges, so clipping is visible.
    fn poisoned_capture(size: [usize; 2], bounds: [usize; 4], poison: f32) -> (Vec<f32>, Vec<f32>) {
        let [w, h] = size;
        let [bx, by, bw, bh] = bounds;
        let ink = |x: usize, y: usize| if x >= bw / 2 || y >= bh * 2 / 3 { 1.0 } else { 0.1 };
        let mut capture = vec![poison; w * h];
        let mut panel = vec![0.0; bw * bh];
        for y in 0..bh {
            for x in 0..bw {
                capture[(by + y) * w + bx + x] = ink(x, y);
                panel[y * bw + x] = ink(x, y);
            }
        }
        (capture, panel)
    }

    #[test]
    fn offset_sheet_ignores_poison_beside_it_and_matches_the_godot_panel() {
        let size = [160usize, 96];
        let sheet = [24usize, 16, 96, 48];
        let bounds = sheet.map(|v| v as f32);
        let local = [0.0, 0.0, bounds[2], bounds[3]];
        let out = [sheet[2], sheet[3]];
        let (bright, panel) = poisoned_capture(size, sheet, 1.0);
        let (dark, _) = poisoned_capture(size, sheet, 0.0);
        // Centres with every tap at least 0.07 texel from the sheet edge.
        for center in [[40.0_f32, 20.0], [12.04, 8.04]] {
            for ratio in [0.5_f32, 0.75, 1.0, 1.5] {
                let region = zoom_source_region(bounds, center, ratio, 1.0);
                let panel_region = zoom_source_region(local, center, ratio, 1.0);
                for blur in [0.3_f32, 0.6, 0.85, 1.25, 2.0, 6.0, 12.0] {
                    let a = separable_plan_2d(&bright, size, bounds, region, out, blur);
                    let b = separable_plan_2d(&dark, size, bounds, region, out, blur);
                    assert_eq!(a, b, "center={center:?} ratio={ratio} blur={blur}: poison beside the sheet leaked");
                    let g = godot_reference_2d(&panel, out, panel_region, out, blur);
                    // Every sample and tap must sit clear of the sheet edge: an exact tie
                    // rounds differently in panel and capture coordinates (by 1 ulp), so
                    // the comparison would test float rounding, not the kernel. Ties are
                    // covered by `ties_on_the_sheet_edge_read_the_edge_texel`.
                    let (tex_x, tex_y) = (panel_region[2] / out[0] as f32, panel_region[3] / out[1] as f32);
                    let mut clearance = f32::INFINITY;
                    for i in 0..g.len() {
                        let px = panel_region[0] + ((i % out[0]) as f32 + 0.5) * tex_x;
                        let py = panel_region[1] + ((i / out[0]) as f32 + 0.5) * tex_y;
                        for s in [-1.0_f32, -0.5, 0.0, 0.5, 1.0] {
                            let reach = if depth_blur_active(blur) { s * blur } else { 0.0 };
                            let (x, y) = (px + reach * tex_x, py + reach * tex_y);
                            clearance = clearance.min(x.abs()).min((x - local[2]).abs()).min(y.abs()).min((y - local[3]).abs());
                        }
                    }
                    assert!(clearance > 1e-3, "center={center:?} ratio={ratio} blur={blur}: a tap ties with the sheet edge");
                    let max_e = g.iter().zip(&a).map(|(g, a)| (g - a).abs()).fold(0.0_f32, f32::max);
                    let limit = if depth_blur_active(blur) && blur < DEPTH_BLUR_FULL { 2.5 / 255.0 } else { 1e-5 };
                    assert!(
                        max_e <= limit,
                        "center={center:?} ratio={ratio} blur={blur}: {:.3}/255 from the Godot panel",
                        max_e * 255.0
                    );
                }
            }
        }
    }

    #[test]
    fn zoomed_out_sheet_draws_nothing_beside_itself() {
        let size = [160usize, 96];
        let sheet = [24usize, 16, 96, 48];
        let bounds = sheet.map(|v| v as f32);
        let out = [sheet[2], sheet[3]];
        let (capture, _) = poisoned_capture(size, sheet, 1.0);
        for ratio in [0.5_f32, 0.75] {
            let region = zoom_source_region(bounds, [48.0, 24.0], ratio, 1.0);
            assert!(region_overflows(bounds, region));
            for blur in [0.0_f32, 0.85, 6.0, 12.0] {
                let image = separable_plan_2d(&capture, size, bounds, region, out, blur);
                let (mut beside, mut on_sheet) = (0, 0);
                for y in 0..out[1] {
                    for x in 0..out[0] {
                        let px = region[0] + (x as f32 + 0.5) * region[2] / out[0] as f32;
                        let py = region[1] + (y as f32 + 0.5) * region[3] / out[1] as f32;
                        let inside = px >= bounds[0] && py >= bounds[1]
                            && px <= bounds[0] + bounds[2] && py <= bounds[1] + bounds[3];
                        let v = image[y * out[0] + x];
                        if inside { on_sheet += usize::from(v > 0.0) } else { beside += usize::from(v != 0.0) }
                    }
                }
                assert_eq!(beside, 0, "ratio={ratio} blur={blur}: blur halo or capture texels beside the sheet");
                assert!(on_sheet > 0, "ratio={ratio} blur={blur}: the sheet drew nothing");
            }
        }
    }

    #[test]
    fn only_zooming_out_overflows_the_sheet() {
        let bounds = [24.0, 16.0, 96.0, 48.0];
        for (ratio, overflows) in [(0.5_f32, true), (0.99, true), (1.0, false), (1.5, false), (2.0, false)] {
            let region = zoom_source_region([24.0, 16.0, 96.0, 48.0], [48.0, 24.0], ratio, 1.0);
            assert_eq!(region_overflows(bounds, region), overflows, "ratio={ratio}");
        }
        let sharp = sharp_pass(bounds, [0.0, 0.0, 192.0, 96.0], [96, 48]);
        assert_eq!(sharp[2][0], 0.0, "the sharp pass never mixes in blur");
        assert_eq!(sharp[3], [24.0, 16.0, 120.0, 64.0]);
    }

    /// Godot keeps a tap exactly on its panel's edge (`lessThanEqual(uv, 1.0)`)
    /// and reads the edge texel there; the passes do the same at the sheet edge
    /// and read zero just past it, whatever the capture holds beside the sheet.
    #[test]
    fn ties_on_the_sheet_edge_read_the_edge_texel() {
        let size = [160usize, 96];
        let sheet = [24usize, 16, 96, 48];
        let clip = clip_of(sheet.map(|v| v as f32));
        let (capture, panel) = poisoned_capture(size, sheet, 0.5);
        let [w, h] = size;
        let edge = |x: usize, y: usize| panel[y * sheet[2] + x];
        for (x, y, want) in [
            (clip[0], 30.5, edge(0, 14)),
            (clip[2], 30.5, edge(95, 14)),
            (60.5, clip[1], edge(36, 0)),
            (60.5, clip[3], edge(36, 47)),
            (clip[0], clip[1], edge(0, 0)),
            (clip[2], clip[3], edge(95, 47)),
        ] {
            assert_eq!(tap(&capture, w, h, clip, x, y), want, "tie at ({x}, {y})");
            assert_eq!(godot_tap(&panel, sheet[2], sheet[3], x - clip[0], y - clip[1]), want, "Godot tie at ({x}, {y})");
        }
        for (x, y) in [(clip[0] - 1e-3, 30.5), (clip[2] + 1e-3, 30.5), (60.5, clip[1] - 1e-3), (60.5, clip[3] + 1e-3)] {
            assert_eq!(tap(&capture, w, h, clip, x, y), 0.0, "just past the edge at ({x}, {y})");
        }
    }

    /// Godot's panel reference with every geometrically tied sample and tap (within
    /// `TIE` of the panel edge) decided one way: `include` reads the edge texel,
    /// otherwise it reads zero (a tied pixel stays transparent). Ink is never
    /// negative, so any mix of tie outcomes lies between the two.
    fn godot_tie_bound_2d(panel: &[f32], size: [usize; 2], region: [f32; 4], blur: f32, include: bool) -> Vec<f32> {
        const TIE: f32 = 1e-3;
        let [w, h] = size;
        let (wf, hf) = (w as f32, h as f32);
        let tied = |v: f32, edge: f32| (v - edge).abs() <= TIE || v.abs() <= TIE;
        let read = |x: f32, y: f32| -> f32 {
            if tied(x, wf) || tied(y, hf) {
                if !include || x < -TIE || y < -TIE || x > wf + TIE || y > hf + TIE {
                    return 0.0;
                }
                return sample_2d(panel, w, h, x.clamp(0.0, wf), y.clamp(0.0, hf));
            }
            sample_2d(panel, w, h, x, y)
        };
        let (tex_x, tex_y) = (region[2] / wf, region[3] / hf);
        let mix_t = depth_blur_mix(blur);
        let mut out = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let px = region[0] + (x as f32 + 0.5) * tex_x;
                let py = region[1] + (y as f32 + 0.5) * tex_y;
                let on_edge = tied(px, wf) || tied(py, hf);
                if px < -TIE || py < -TIE || px > wf + TIE || py > hf + TIE || (on_edge && !include) {
                    continue;
                }
                let mut sum = 0.0;
                for (ky, &wy) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                    let oy = (ky as f32 - 2.0) * 0.5 * blur * tex_y;
                    for (kx, &wx) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                        let ox = (kx as f32 - 2.0) * 0.5 * blur * tex_x;
                        sum += wx * wy * read(px + ox, py + oy);
                    }
                }
                out[y * w + x] = read(px, py) * (1.0 - mix_t) + sum * mix_t;
            }
        }
        out
    }

    /// The anchor that first exposed ties: at [20, 10] samples and taps land
    /// exactly on the sheet edge (ratio 0.75 blur 0.3 ties a pixel's own sample,
    /// blur 6 ties a tap). Exact Godot parity is not claimed there: panel and
    /// capture frames round a tie by 1 ulp apiece. Required instead: the result
    /// ignores what lies beside the sheet, and stays between Godot with every tie
    /// read as zero and Godot with every tie read as the edge texel.
    #[test]
    fn tied_anchor_ignores_poison_and_stays_within_the_tie_bounds() {
        let size = [160usize, 96];
        let sheet = [24usize, 16, 96, 48];
        let bounds = sheet.map(|v| v as f32);
        let local = [0.0, 0.0, bounds[2], bounds[3]];
        let out = [sheet[2], sheet[3]];
        let (bright, panel) = poisoned_capture(size, sheet, 1.0);
        let (dark, _) = poisoned_capture(size, sheet, 0.0);
        let center = [20.0_f32, 10.0];
        let mut tied_cases = Vec::new();
        for ratio in [0.5_f32, 0.75, 1.0, 1.5] {
            let region = zoom_source_region(bounds, center, ratio, 1.0);
            let panel_region = zoom_source_region(local, center, ratio, 1.0);
            for blur in [0.3_f32, 0.6, 0.85, 1.25, 2.0, 6.0, 12.0] {
                let case = format!("center={center:?} ratio={ratio} blur={blur}");
                let a = separable_plan_2d(&bright, size, bounds, region, out, blur);
                let b = separable_plan_2d(&dark, size, bounds, region, out, blur);
                assert_eq!(a, b, "{case}: poison beside the sheet leaked");
                let lo = godot_tie_bound_2d(&panel, out, panel_region, blur, false);
                let hi = godot_tie_bound_2d(&panel, out, panel_region, blur, true);
                if lo != hi {
                    tied_cases.push((ratio, blur));
                }
                let limit = if depth_blur_active(blur) && blur < DEPTH_BLUR_FULL { 2.5 / 255.0 } else { 1e-5 };
                for (i, &v) in a.iter().enumerate() {
                    assert!(lo[i] <= hi[i], "{case}: tie bounds inverted at pixel {i}");
                    assert!(
                        v >= lo[i] - limit && v <= hi[i] + limit,
                        "{case}: pixel {i} = {:.3}/255 outside the tie bounds [{:.3}, {:.3}]/255",
                        v * 255.0,
                        lo[i] * 255.0,
                        hi[i] * 255.0
                    );
                }
            }
        }
        // The regression must still exercise the ties that failed.
        for case in [(0.75, 0.3), (0.75, 6.0)] {
            assert!(tied_cases.contains(&case), "{case:?} no longer ties: {tied_cases:?}");
        }
    }

    /// `tab_scatter_2d.gdshader`'s tap on one panel texture: inclusive bounds.
    fn godot_tap(panel: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
        sample_2d(panel, w, h, x, y)
    }

    #[test]
    fn scissor_rects_shrink_work_and_match_fullscreen_bit_for_bit() {
        for (size, sheet) in [
            ([160usize, 96], [24usize, 16, 96, 48]),
            ([173usize, 89], [19usize, 13, 127, 49]),
        ] {
            let bounds = sheet.map(|v| v as f32);
            let out = [sheet[2] as u32, sheet[3] as u32];
            let (capture, _) = poisoned_capture(size, sheet, 1.0);
            for (center, ratio, blur) in [
                ([48.0_f32, 24.0], 0.5_f32, 6.0_f32),
                ([20.0, 10.0], 0.75, 6.0),
                ([20.0, 10.0], 0.75, 0.3),
                ([12.04, 8.04], 0.72, 0.85),
                ([-20.0, -8.0], 0.5, 6.0),
                ([48.0, 24.0], 1.5, 6.0),
            ] {
                let region = zoom_source_region(bounds, center, ratio, 1.0);
                let (full_out, sc_out) = match DepthBlurPlan::new(bounds, region, out, blur) {
                    Some(plan) => {
                        let full_temp = run_separable_pass(&capture, size, plan.horiz, None);
                        let full_out = run_separable_pass(&full_temp, [out[0] as usize, out[1] as usize], plan.vert, None);
                        let sc_temp = run_separable_pass(&capture, size, plan.horiz, Some(plan.horiz_raster));
                        let sc_out = run_separable_pass(&sc_temp, [out[0] as usize, out[1] as usize], plan.vert, Some(plan.vert_raster));
                        if ratio < 1.0 {
                            let h_area = (plan.horiz_raster[2] - plan.horiz_raster[0]) * (plan.horiz_raster[3] - plan.horiz_raster[1]);
                            let v_area = (plan.vert_raster[2] - plan.vert_raster[0]) * (plan.vert_raster[3] - plan.vert_raster[1]);
                            assert!(h_area < out[0] * out[1] && v_area < h_area);
                        } else if ratio > 1.0 {
                            assert!(plan.horiz_raster[3] - plan.horiz_raster[1] < out[1]);
                        }
                        (full_out, sc_out)
                    }
                    None => {
                        let sharp = sharp_pass(bounds, region, out);
                        let scissor = visible_raster_rect(bounds, region, out);
                        assert!((scissor[2] - scissor[0]) * (scissor[3] - scissor[1]) < out[0] * out[1]);
                        (
                            run_separable_pass(&capture, size, sharp, None),
                            run_separable_pass(&capture, size, sharp, Some(scissor)),
                        )
                    }
                };
                assert_eq!(sc_out, full_out, "size={size:?} center={center:?} ratio={ratio} blur={blur}");
            }
            // Disjoint region outside source_bounds produces empty scissor and all-zero output.
            let disjoint = [bounds[0] - 500.0, bounds[1] - 500.0, bounds[2], bounds[3]];
            assert_eq!(visible_raster_rect(bounds, disjoint, out), [0, 0, 0, 0]);
            let plan = DepthBlurPlan::new(bounds, disjoint, out, 6.0).unwrap();
            assert_eq!(plan.horiz_raster, [0, 0, 0, 0]);
            assert_eq!(plan.vert_raster, [0, 0, 0, 0]);
            let full_temp = run_separable_pass(&capture, size, plan.horiz, None);
            let full_out = run_separable_pass(&full_temp, [out[0] as usize, out[1] as usize], plan.vert, None);
            assert!(full_out.iter().all(|&v| v == 0.0));
        }
    }
}
