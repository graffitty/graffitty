// Procedural cursor-jump lightning shader (WGSL for wgpu).
// Matches `cursor_lightning.metal` and writes premultiplied linear light
// (`bolt_fragment_linear`) or, for the pane-local fallback, premultiplied
// sRGB (`bolt_fragment`).
diagnostic(off, derivative_uniformity);

struct Lightning {
    centers: vec4<f32>,
    cursor: vec2<f32>,
    seed: f32,
    age: f32,
    shape: vec4<f32>,
    live_rect: vec4<f32>,
    core: vec4<f32>,
    glow: vec4<f32>,
};
struct BoltView {
    origin: vec2<f32>,
    scale: vec2<f32>,
    extent: vec4<f32>,
};
@group(0) @binding(0) var<uniform> bolt: Lightning;
@group(0) @binding(1) var<uniform> view: BoltView;

struct BoltVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
};

fn srgb2linear(v: vec3<f32>) -> vec3<f32> {
    return select(pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v / 12.92, v < vec3<f32>(0.04045));
}
fn linear2srgb(v: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(max(v, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, v * 12.92, v < vec3<f32>(0.0031308));
}

fn arc_pcg(key: u32) -> u32 {
    let state = key * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn arc_rand01(key: u32) -> f32 {
    return f32(arc_pcg(key) & 0x00ffffffu) * (1.0 / 16777216.0);
}

fn arc_segment_distance(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let v = b - a;
    let len2 = dot(v, v);
    let u = select(0.0, clamp(dot(p - a, v) / max(len2, 1e-8), 0.0, 1.0), len2 > 1e-8);
    return length(p - (a + v * u));
}

fn arc_vertex(a: vec2<f32>, b: vec2<f32>, nrm: vec2<f32>, span_len: f32,
        jaggedness: f32, seed_u: u32, coarse: f32, index: i32) -> vec2<f32> {
    let t = f32(index) * 0.1;
    let env = 4.0 * t * (1.0 - t);
    let fine = (arc_rand01(seed_u + u32(index) * 97u + 11u) * 2.0 - 1.0) * 0.75;
    let offset = clamp(coarse + fine, -1.0, 1.0) * env * span_len * jaggedness;
    return mix(a, b, t) + nrm * offset;
}

fn arc_branch_distance(p: vec2<f32>, origin: vec2<f32>, fwd: vec2<f32>, nrm: vec2<f32>,
        span_len: f32, seed_u: u32, branch_idx: u32) -> f32 {
    let base = seed_u ^ (branch_idx * 211u + 307u);
    let side = select(1.0, -1.0, arc_rand01(base + 1u) < 0.5);
    let len = span_len * (0.045 + 0.045 * arc_rand01(base + 2u));
    let dir = normalize(
        fwd * (0.15 + 0.55 * arc_rand01(base + 3u))
        + nrm * side * (0.65 + 0.35 * arc_rand01(base + 4u))
    );
    let tip = origin + dir * len;
    let perp = vec2<f32>(-dir.y, dir.x);
    let bend = (arc_rand01(base + 5u) * 2.0 - 1.0) * 0.22 * len;
    let mid = mix(origin, tip, 0.5) + perp * bend;
    return min(arc_segment_distance(p, origin, mid), arc_segment_distance(p, mid, tip));
}

fn lightning_ink(px: vec2<f32>, start_pt: vec2<f32>, end_pt: vec2<f32>, seed: f32, age: f32,
        jaggedness: f32, core_width: f32, glow_width: f32, core_color: vec3<f32>, glow_color: vec3<f32>) -> vec4<f32> {
    let seed_u = bitcast<u32>(seed + 0.0);
    let span = end_pt - start_pt;
    let span_len = length(span);
    let fwd = select(vec2<f32>(1.0, 0.0), span / max(span_len, 1e-4), span_len > 1e-4);
    let nrm = vec2<f32>(-fwd.y, fwd.x);
    let coarse = (arc_rand01(seed_u ^ 0x1357u) * 2.0 - 1.0) * 0.45;

    var d_main = 1e6;
    var d_twig = 1e6;
    var prev = start_pt;
    for (var i = 1; i <= 10; i++) {
        var cur = end_pt;
        if (i < 10) {
            cur = arc_vertex(start_pt, end_pt, nrm, span_len, jaggedness, seed_u, coarse, i);
        }
        d_main = min(d_main, arc_segment_distance(px, prev, cur));
        if (i == 3 || i == 5 || i == 7) {
            let branch_idx = u32((i - 3) / 2);
            d_twig = min(d_twig, arc_branch_distance(px, cur, fwd, nrm, span_len, seed_u, branch_idx));
        }
        prev = cur;
    }

    let aa = max(fwidth(d_main), 0.6);
    let main_core = 1.0 - smoothstep(core_width, core_width + aa, d_main);
    let twig_core = 1.0 - smoothstep(core_width * 0.68, core_width * 0.68 + aa, d_twig);

    let inv_g2 = 1.0 / max(glow_width * glow_width, 1e-4);
    let main_glow = exp(-d_main * d_main * inv_g2);
    let twig_glow = exp(-d_twig * d_twig * inv_g2 * 1.8);

    let remain = clamp(1.0 - age, 0.0, 1.0);
    let envelope = remain * remain * (0.45 + 0.55 * remain);
    let shimmer = 0.86 + 0.14 * cos(age * 80.0 + f32(seed_u & 255u) * 0.25);

    let glow_w = clamp(max(main_glow, twig_glow * 0.5) * envelope * shimmer * 0.7, 0.0, 1.0);
    let core_w = clamp(max(main_core, twig_core * 0.8) * envelope * shimmer, 0.0, 1.0);

    let rgb = mix(glow_color * glow_w, core_color, core_w);
    let alpha = core_w + glow_w * (1.0 - core_w);
    return vec4<f32>(rgb, alpha);
}

@vertex
fn bolt_vertex(@builtin(vertex_index) id: u32) -> BoltVarying {
    let a = bolt.centers.xy;
    let b = bolt.centers.zw;
    let margin = distance(a, b) * (bolt.shape.x + 0.1) + bolt.shape.z * 4.0 + 4.0;
    let pad = bolt.cursor * 0.5 + margin;
    let p = mix(min(a, b) - pad, max(a, b) + pad, vec2<f32>(f32(id & 1u), f32(id >> 1u)));
    let ndc = (view.origin + p * view.scale) / view.extent.xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    var out: BoltVarying;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.local = p;
    return out;
}

// Premultiplied linear light with the live-caret and target-cursor masks.
fn bolt_light(input: BoltVarying) -> vec4<f32> {
    // Match the live-caret mask before evaluating the bolt edge derivatives.
    if (all(abs(input.local - bolt.live_rect.xy) <= bolt.live_rect.zw * 0.5)) {
        return vec4<f32>(0.0);
    }
    let flip = vec2<f32>(1.0, -1.0);
    let light = lightning_ink(input.local * flip, bolt.centers.xy * flip, bolt.centers.zw * flip,
        bolt.seed, bolt.age, bolt.shape.x, bolt.shape.y, bolt.shape.z,
        srgb2linear(bolt.core.rgb), srgb2linear(bolt.glow.rgb));
    if (all(abs(input.local - bolt.centers.zw) <= bolt.cursor * 0.5)) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(light.rgb, clamp(light.a, 0.0, 1.0));
}

// Pane-local fallback: premultiplied sRGB for a normal-blended layer.
@fragment
fn bolt_fragment(input: BoltVarying) -> @location(0) vec4<f32> {
    let light = bolt_light(input);
    let straight = min(light.rgb / max(light.a, 1e-5), vec3<f32>(1.0));
    return vec4<f32>(linear2srgb(straight) * light.a, light.a);
}

// Workspace canvas: linear light for `sheet_warp.wgsl`, as Metal's bolt_fragment
// and `use_hdr_2d` canvas blend it.
@fragment
fn bolt_fragment_linear(input: BoltVarying) -> @location(0) vec4<f32> {
    return bolt_light(input);
}
