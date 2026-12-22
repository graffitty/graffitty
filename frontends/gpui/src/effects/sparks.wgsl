// spark_pass.metal for wgpu: Godot's terminal_spark_quad.gdshaderinc and the
// spark branch of terminal_particle_light.gdshaderinc, ported line for line.
// Writes premultiplied linear light, matching Godot's HDR canvas
// (output_srgb = false) and spark_pass.metal.
diagnostic(off, derivative_uniformity);

struct View {
    origin: vec2<f32>,
    extent: vec2<f32>,
    scale: vec4<f32>,
};
@group(0) @binding(0) var<uniform> view: View;

struct Instance {
    @location(0) motion: vec4<f32>,
    @location(1) shape: vec4<f32>,
    @location(2) tint: vec4<f32>,
};

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) needle: vec4<f32>,
};

fn srgb2linear(v: vec3<f32>) -> vec3<f32> {
    return select(pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v / 12.92, v < vec3<f32>(0.04045));
}

fn spark_hash(seed: f32, n: f32) -> f32 {
    return fract(sin(seed * 127.1 + n * 311.7 + 0.5) * 43758.5453);
}

struct SparkForm {
    core_mul: f32,
    bend_px: f32,
    kink_px: f32,
    forked: f32,
    fork_x: f32,
    fork_dir: vec2<f32>,
    fork_len: f32,
    fork_lat: f32,
    fork2ed: f32,
    fork2_x: f32,
    fork2_dir: vec2<f32>,
    fork2_len: f32,
    fork2_lat: f32,
};

fn spark_form(seed: f32, half_len: f32, age: f32) -> SparkForm {
    var f: SparkForm;
    f.core_mul = 0.7 + 0.7 * spark_hash(seed, 2.0);
    let disorder = smoothstep(0.12, 0.90, age);
    let crook = 2.0 * spark_hash(seed, 3.0) - 1.0;
    f.bend_px = crook * min(4.5, 0.24 * half_len) * (0.32 + 0.68 * disorder);
    f.kink_px = (2.0 * spark_hash(seed, 8.0) - 1.0) * min(2.6, 0.14 * half_len) * (0.22 + 0.78 * disorder);
    let fork = spark_hash(seed, 4.0);
    let fork_start = 0.22 + 0.10 * spark_hash(seed, 9.0);
    f.forked = select(0.0, smoothstep(fork_start, fork_start + 0.22, age), fork > 0.58);
    let root = 0.28 + 0.40 * spark_hash(seed, 5.0);
    f.fork_x = -half_len + root * 2.0 * half_len;
    let ang = 0.42 + 0.53 * spark_hash(seed, 10.0);
    let side = select(-1.0, 1.0, crook >= 0.0);
    f.fork_dir = vec2<f32>(-cos(ang), side * sin(ang));
    let fork_full_len = min(4.0 + 7.0 * spark_hash(seed, 11.0), max(2.0, 0.80 * half_len));
    f.fork_len = f.forked * fork_full_len;
    f.fork_lat = abs(f.fork_dir.y) * f.fork_len;
    let fork2 = spark_hash(seed, 12.0);
    let fork2_start = 0.42 + 0.14 * spark_hash(seed, 13.0);
    f.fork2ed = select(0.0, smoothstep(fork2_start, fork2_start + 0.24, age), fork2 > 0.86);
    let root2 = 0.34 + 0.38 * spark_hash(seed, 14.0);
    f.fork2_x = -half_len + root2 * 2.0 * half_len;
    let ang2 = 0.32 + 0.42 * spark_hash(seed, 15.0);
    let side2 = select(side, -side, spark_hash(seed, 16.0) > 0.35);
    f.fork2_dir = vec2<f32>(-cos(ang2), side2 * sin(ang2));
    let fork2_full_len = min(3.0 + 5.0 * spark_hash(seed, 17.0), max(1.5, 0.65 * half_len));
    f.fork2_len = f.fork2ed * fork2_full_len;
    f.fork2_lat = abs(f.fork2_dir.y) * f.fork2_len;
    return f;
}

fn spark_streak_vector(velocity_streak: vec2<f32>, seed: f32, age: f32) -> vec2<f32> {
    let magnitude = length(velocity_streak);
    if (magnitude <= 1e-4) {
        return velocity_streak;
    }
    let young = smoothstep(0.10, 0.38, age);
    let launch_axis = vec2<f32>(0.0, -magnitude);
    let opening = 0.22 + 0.78 * young;
    let axis_cross = launch_axis.x * velocity_streak.y - launch_axis.y * velocity_streak.x;
    let axis_dot = dot(launch_axis, velocity_streak);
    let sweep = opening * atan2(axis_cross, axis_dot);
    let sweep_s = sin(sweep);
    let sweep_c = cos(sweep);
    let axis = vec2<f32>(launch_axis.x * sweep_c - launch_axis.y * sweep_s, launch_axis.x * sweep_s + launch_axis.y * sweep_c);
    let signed_turn = 2.0 * spark_hash(seed, 18.0) - 1.0;
    let rare = smoothstep(0.90, 1.0, spark_hash(seed, 19.0));
    let disorder = smoothstep(0.14, 0.92, age);
    let turn = signed_turn * (0.055 + 0.075 * spark_hash(seed, 20.0) + 0.18 * rare) * (0.45 + 0.75 * disorder);
    let st = sin(turn);
    let ct = cos(turn);
    return vec2<f32>(axis.x * ct - axis.y * st, axis.x * st + axis.y * ct);
}

fn spark_gaussian(distance: f32, width: f32, segment_len: f32, blur: f32) -> f32 {
    if (blur <= 0.0) {
        return exp(-(distance * distance) / (2.0 * width * width));
    }
    let widened = sqrt(width * width + blur * blur);
    let energy = (width / widened) * (segment_len + 2.5066283 * width) / (segment_len + 2.5066283 * widened);
    return exp(-(distance * distance) / (2.0 * widened * widened)) * energy;
}

fn spark_core(distance: f32, radius: f32, aa: f32, segment_len: f32, blur: f32) -> f32 {
    let sharp = 1.0 - smoothstep(-aa, aa * 0.5, distance - radius);
    if (blur <= 0.0) {
        return sharp;
    }
    let t = saturate((aa - radius) / (1.5 * aa));
    let integral = max(radius - aa, 0.0) + 1.5 * aa * (0.5 - t + t * t * t - 0.5 * t * t * t * t);
    let width = max(0.8 * radius, 0.2 * aa);
    let peak = min(1.0, 2.0 * integral / (2.5066283 * width));
    let defocused = peak * spark_gaussian(distance, width, segment_len, blur);
    return mix(sharp, defocused, smoothstep(0.0, width, blur));
}

@vertex
fn spark_vertex(@builtin(vertex_index) corner: u32, p: Instance) -> Varying {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    let blur = floor(p.shape.z) / 64.0;
    let seed = floor(fract(p.shape.z) * 4096.0 + 0.5) / 4096.0;
    let size = max(p.shape.x, 0.5);
    let age = p.shape.y;
    // particle_quad's spark branch (with Flat 3D per-particle DoF blur padding).
    let centre = uv - vec2<f32>(0.5);
    let streak = spark_streak_vector(p.motion.zw * 0.045 * (0.6 + 0.9 * spark_hash(seed, 0.0)), seed, age);
    let len = length(streak);
    let dir = select(vec2<f32>(1.0, 0.0), streak / max(len, 1e-9), len > 0.0001);
    let glow = 0.6 + 0.9 * spark_hash(seed, 1.0);
    let pad = size * (2.5 + 1.5 * glow) + 4.0 * blur;
    let form = spark_form(seed, len * 0.5, 1.0);
    let half_l = (len * 0.5 + pad + max(form.fork_len, form.fork2_len)) / 0.86;
    let half_w = (pad + (abs(form.bend_px) + abs(form.kink_px) + max(form.fork_lat, form.fork2_lat) + size) * 1.6) / 0.86;
    let local = dir * (centre.x * 2.0 * half_l - len * 0.5) + vec2<f32>(-dir.y, dir.x) * (centre.y * 2.0 * half_w);
    let xy = view.origin + (p.motion.xy + local * p.shape.w) * view.scale.x;
    let ndc = xy / view.extent * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    var out: Varying;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    out.tint = p.tint;
    out.shape = vec4<f32>(len * 0.5, half_l, half_w, glow);
    out.needle = vec4<f32>(size, age, seed, blur);
    return out;
}

@fragment
fn spark_fragment(p: Varying) -> @location(0) vec4<f32> {
    let uv = p.uv;
    let tint = p.tint;
    let shape = p.shape;
    let needle = p.needle;
    let half_len = shape.x;
    let glow = shape.w;
    let size = max(needle.x, 0.5);
    let age = saturate(needle.y);
    let blur = needle.w;
    let segment_len = 2.0 * half_len;
    let form = spark_form(needle.z, half_len, age);
    let ax = (uv.x - 0.5) * 2.0 * shape.y;
    let ay_raw = (uv.y - 0.5) * 2.0 * shape.z;
    let s = select(1.0, saturate((ax + half_len) / (2.0 * half_len)), half_len > 1e-3);
    let tail = 1.0 - s;
    let centre = form.bend_px * tail * tail + form.kink_px * sin(6.2831853 * s) * tail;
    let ay = ay_raw - centre;
    let along = clamp(ax, -half_len, half_len);
    let d = length(vec2<f32>(ax - along, ay));
    let rough = 0.82 + 0.18 * (0.5 + 0.5 * sin((4.0 + 3.0 * spark_hash(needle.z, 21.0)) * 6.2831853 * s
        + 6.2831853 * spark_hash(needle.z, 22.0)));
    let r = size * 0.5 * form.core_mul * (0.15 + 0.85 * s * s) * rough;
    let main_sd = d - r;
    let aa = max(fwidth(main_sd), 1e-3);
    var spine = spark_core(d, r, aa, segment_len, blur);

    let breakup = smoothstep(0.38, 0.92, age);
    let gap_blur = blur / max(segment_len, 1.0);
    let aa_s = max(max(fwidth(s), 1e-4), 0.7 * gap_blur);
    let gap1_c = 0.18 + 0.38 * spark_hash(needle.z, 23.0);
    let gap1_w = 0.016 + 0.026 * spark_hash(needle.z, 24.0);
    let gap1 = smoothstep(gap1_w, gap1_w + 2.0 * aa_s, abs(s - gap1_c));
    let gap1_energy = select(1.0, gap1_w / sqrt(gap1_w * gap1_w + gap_blur * gap_blur), blur > 0.0);
    var continuity = 1.0 - breakup * (1.0 - gap1) * gap1_energy * (0.55 + 0.25 * spark_hash(needle.z, 25.0));
    if (spark_hash(needle.z, 26.0) > 0.72) {
        let gap2_c = 0.52 + 0.22 * spark_hash(needle.z, 27.0);
        let gap2_w = 0.012 + 0.020 * spark_hash(needle.z, 28.0);
        let gap2 = smoothstep(gap2_w, gap2_w + 2.0 * aa_s, abs(s - gap2_c));
        let gap2_energy = select(1.0, gap2_w / sqrt(gap2_w * gap2_w + gap_blur * gap_blur), blur > 0.0);
        continuity *= 1.0 - breakup * 0.62 * (1.0 - gap2) * gap2_energy;
    }
    spine *= continuity;

    var fork_core = 0.0;
    var fork_bloom = 0.0;
    if (form.forked > 1e-4) {
        let rel = vec2<f32>(ax - form.fork_x, ay);
        let tp = clamp(dot(rel, form.fork_dir), 0.0, form.fork_len);
        let d2 = length(rel - form.fork_dir * tp);
        let r2 = size * 0.40 * form.core_mul * (1.0 - 0.55 * tp / max(form.fork_len, 1e-3));
        let aa2 = max(fwidth(d2 - r2), 1e-3);
        fork_core = max(fork_core, form.forked * 0.76 * spark_core(d2, r2, aa2, form.fork_len, blur));
        let rb2 = r2 + 0.38 * size;
        fork_bloom = max(fork_bloom, form.forked * 0.42 * spark_gaussian(d2, rb2, form.fork_len, blur));
    }
    if (form.fork2ed > 1e-4) {
        let rel = vec2<f32>(ax - form.fork2_x, ay);
        let tp = clamp(dot(rel, form.fork2_dir), 0.0, form.fork2_len);
        let d2 = length(rel - form.fork2_dir * tp);
        let r2 = size * 0.27 * form.core_mul * (1.0 - 0.60 * tp / max(form.fork2_len, 1e-3));
        let aa2 = max(fwidth(d2 - r2), 1e-3);
        fork_core = max(fork_core, form.fork2ed * 0.62 * spark_core(d2, r2, aa2, form.fork2_len, blur));
        let rb2 = r2 + 0.34 * size;
        fork_bloom = max(fork_bloom, form.fork2ed * 0.34 * spark_gaussian(d2, rb2, form.fork2_len, blur));
    }
    let core = max(spine, fork_core);
    let rb = r + 0.5 * size;
    let old_haze = smoothstep(0.40, 0.85, age);
    let spine_bloom = spark_gaussian(d, rb, segment_len, blur) * (0.55 + 0.45 * continuity) * mix(1.0, 0.65, old_haze);
    let hd = length(vec2<f32>((ax - along) * 0.55, ay));
    let old_halo = mix(1.0, 0.42, old_haze);
    var halo_profile = exp(-hd / (1.4 * size));
    if (blur > 0.0) {
        let hy = 1.4 * size;
        let hx = hy / 0.55;
        let wy = sqrt(hy * hy + blur * blur / 3.0);
        let wx = sqrt(hx * hx + blur * blur / 3.0);
        let energy = (hy / wy) * (segment_len + 3.1415927 * hx) / (segment_len + 3.1415927 * wx);
        halo_profile = exp(-length(vec2<f32>((ax - along) / wx, ay / wy))) * energy;
    }
    let halo = halo_profile * glow * (0.3 + 0.7 * s) * old_halo;
    let edge_uv = abs((uv - 0.5) * 2.0);
    let edge = (1.0 - smoothstep(0.88, 1.0, edge_uv.x)) * (1.0 - smoothstep(0.88, 1.0, edge_uv.y));
    let head = 0.5 + 0.5 * s;
    let lc = core;
    let lb = spine_bloom * 0.55 + fork_bloom;
    let lh = halo * 0.36;
    let light = clamp((lc + lb + lh) * head * tint.a * edge, 0.0, 1.0);
    let tint_lin = srgb2linear(tint.rgb);
    let young = (1.0 - age) * (1.0 - age);
    let core_col = mix(tint_lin, srgb2linear(vec3<f32>(1.0, 0.98, 0.92)), 0.15 * young);
    let col = (core_col * lc + tint_lin * (lb + lh)) / max(lc + lb + lh, 1e-4);
    return vec4<f32>(col * light, light);
}
