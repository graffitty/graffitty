// Compact bundle ribbons (`ribbon_pass.rs`): retained sheet-space triangles
// rasterized as GPUI rasterizes a LinearLight path
// (`fs_path_rasterization_linear`): premultiplied linear light, written
// through an sRGB view. Round dots are GPUI's LinearLight quads
// (`diagram::disc`): bounds snapped to device pixels, then the rounded box's
// coverage (gpui-wgpu `linear_quad_color`).
// view: sheet origin, logical canvas size. scale: zoom, backing scale, and
// the canvas origin in the window (logical), where GPUI snaps quads.
struct Varying {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
    // A round dot's snapped box in layer pixels and its corner radius in
    // pixels; radius < 0 for path triangles.
    @location(1) @interpolate(flat) box: vec4f,
    @location(2) @interpolate(flat) radius: f32,
}

// gpui `round_half_toward_zero`, as `snap_bounds` rounds.
fn round_half_toward_zero(v: vec2f) -> vec2f {
    return sign(v) * ceil(abs(v) - 0.5);
}

// place: sheet x, y, distance, unused. color: straight sRGB RGBA.
// disc: a round dot's sheet center and radius, w = 1; zero for paths.
// wire.x: the wire's opacity (offscreen dimming times the element opacity).
@vertex fn ribbon(@location(0) place: vec4f, @location(1) color: vec4f, @location(3) disc: vec4f, @location(2) wire: vec4f) -> Varying {
    let zoom = camera.scale.x;
    var screen = (place.xy - camera.view.xy) * zoom;
    var o: Varying;
    o.box = vec4f(0.0);
    o.radius = -1.0;
    if (disc.w > 0.0) {
        let backing = camera.scale.y;
        let window = camera.scale.zw + (disc.xy - camera.view.xy) * zoom;
        let r = disc.z * zoom;
        let lo = round_half_toward_zero((window - r) * backing);
        let hi = max(round_half_toward_zero((window + r) * backing), lo);
        let base = camera.scale.zw * backing;
        o.box = vec4f(lo - base, hi - base);
        o.radius = r * backing;
        screen = (select(lo, hi, place.xy > disc.xy) - base) / backing;
    }
    o.pos = vec4f(screen / camera.view.zw * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    o.color = vec4f(color.rgb, color.a * wire.x);
    return o;
}

// Copied from gpui-wgpu's shaders.wgsl, which LinearLight paths use.
fn srgb_to_linear(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    let lower = srgb / vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

// gpui-wgpu `linear_rounded_sdf`.
fn rounded_sdf(p: vec2f, half_size: vec2f, radius: f32) -> f32 {
    let q = abs(p) - half_size + radius;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

@fragment fn ink(in: Varying) -> @location(0) vec4f {
    var a = in.color.a * covered(in.pos.xy);
    if (in.radius >= 0.0) {
        let half_size = (in.box.zw - in.box.xy) * 0.5;
        let p = in.pos.xy - in.box.xy - half_size;
        let radius = min(in.radius, min(half_size.x, half_size.y));
        a *= saturate(0.5 - rounded_sdf(p, half_size, radius));
        // Untouched pixels keep their stored bytes, as GPUI's quad leaves them.
        if (a <= 0.0) {
            discard;
        }
    }
    return vec4f(srgb_to_linear(in.color.rgb) * a, a);
}
