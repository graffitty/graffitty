// lightning.metal for wgpu: Godot's cursor_lightning.gdshaderinc (adapted
// from Kitty's cursor trail, copyright 2026 Kovid Goyal, GPLv3), ported line
// for line. Writes premultiplied linear light (`bolt_fragment_linear`) or,
// for the pane-local fallback, premultiplied sRGB (`bolt_fragment`).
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

fn hash11(seed: f32) -> f32 {
    var p = fract(seed * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

fn seg_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-7), 0.0, 1.0);
    return length(p - (a + ab * t));
}

fn bolt_point(a: vec2<f32>, b: vec2<f32>, t: f32, seed: f32, jaggedness: f32) -> vec2<f32> {
    let delta = b - a;
    let bolt_length = length(delta);
    let perp = vec2<f32>(-delta.y, delta.x) / max(bolt_length, 1e-5);
    let node = floor(t * 12.0 + 0.5);
    let rnd = hash11(node * 17.17 + seed) * 2.0 - 1.0;
    let fade = sin(3.14159265 * t);
    return mix(a, b, t) + perp * rnd * bolt_length * jaggedness * fade;
}

fn main_bolt_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, seed: f32, jaggedness: f32) -> f32 {
    var min_d = 1e5;
    var prev = a;
    for (var i = 1; i <= 12; i++) {
        let cur = bolt_point(a, b, f32(i) / 12.0, seed, jaggedness);
        min_d = min(min_d, seg_dist(p, prev, cur));
        prev = cur;
    }
    return min_d;
}

fn fork_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, seed: f32, jaggedness: f32) -> f32 {
    var min_d = 1e5;
    let delta = b - a;
    let bolt_length = length(delta);
    let perp = vec2<f32>(-delta.y, delta.x) / max(bolt_length, 1e-5);
    let dir = delta / max(bolt_length, 1e-5);
    for (var i = 0; i < 3; i++) {
        let fi = f32(i);
        let root = bolt_point(a, b, 0.28 + fi * 0.22, seed, jaggedness);
        let side = mix(-1.0, 1.0, step(0.5, hash11(seed + fi * 41.0)));
        let reach = bolt_length * (0.055 + 0.035 * hash11(seed + fi * 53.0));
        let along = dir * reach * (hash11(seed + fi * 67.0) - 0.35);
        let tip = root + perp * side * reach + along;
        let elbow = mix(root, tip, vec2<f32>(0.52)) - perp * side * reach * (0.12 + 0.18 * hash11(seed + fi * 79.0));
        min_d = min(min_d, seg_dist(p, root, elbow));
        min_d = min(min_d, seg_dist(p, elbow, tip));
    }
    return min_d;
}

fn lightning_ink(px: vec2<f32>, prev_center: vec2<f32>, cur_center: vec2<f32>, seed: f32, age: f32,
        jaggedness: f32, core_width: f32, glow_width: f32, core_color: vec3<f32>, glow_color: vec3<f32>) -> vec4<f32> {
    let main_d = main_bolt_dist(px, prev_center, cur_center, seed, jaggedness);
    let fork_d = fork_dist(px, prev_center, cur_center, seed, jaggedness);
    let pixel = max(fwidth(main_d), 0.65);
    let core = 1.0 - smoothstep(core_width, core_width + pixel, main_d);
    let fork_core = 1.0 - smoothstep(core_width * 0.72, core_width * 0.72 + pixel, fork_d);
    let glow = exp(-main_d * main_d / (glow_width * glow_width));
    let fork_glow = exp(-fork_d * fork_d / (glow_width * glow_width * 0.55));
    var flash = 1.0 - smoothstep(0.0, 1.0, age);
    flash *= flash;
    let flicker = 0.82 + 0.18 * sin(age * 95.0 + seed);
    let glow_amt = max(glow, fork_glow * 0.55) * flash * flicker * 0.72;
    let core_amt = max(core, fork_core * 0.82) * flash * flicker;
    var rgb = mix(vec3<f32>(0.0), glow_color, clamp(glow_amt, 0.0, 1.0));
    rgb = mix(rgb, core_color, clamp(core_amt, 0.0, 1.0));
    return vec4<f32>(rgb, core_amt + glow_amt * (1.0 - core_amt));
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
// and Godot's `use_hdr_2d` canvas blend it.
@fragment
fn bolt_fragment_linear(input: BoltVarying) -> @location(0) vec4<f32> {
    return bolt_light(input);
}
