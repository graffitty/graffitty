// Ink depth of field for the session switch's 3D flight on wgpu: Godot's
// InkDepthOfField.gd as fragment passes. The circle of confusion is
// depth_blur::ink_coc; the bands are depth_blur::ink_bands.
//
// 1. dof_tile: the largest radius per 8×8 tile, so bands skip empty ink.
// 2. dof_x / dof_y per reachable band: each source spreads over the two
//    bands around its radius. Bands of 12 px and up run at half resolution.
// 3. dof_resolve: full + half sums, normalized by coverage.

struct Dof {
    // focus, radius, depth range, linear-light ink (1)
    lens: vec4<f32>,
    // width, height, blur limit, minimum radius: full-resolution pixels
    raster: vec4<f32>,
    // previous, current and next band radius, stride (1 full, 2 half)
    band: vec4<f32>,
    // reach in taps, unused, resolve full sum (1), resolve half sum (1)
    step: vec4<f32>,
    // normalized kernel taps 0..=reach
    taps: array<vec4<f32>, 4>,
};

@group(0) @binding(0) var<uniform> dof: Dof;
// The flight's ink (radius, tile and x passes) or a band's sum.
@group(0) @binding(1) var ink: texture_2d<f32>;
// View depth of the nearest piece, R32Float.
@group(0) @binding(2) var depth: texture_2d<f32>;
@group(0) @binding(3) var tiles: texture_2d<f32>;
@group(0) @binding(4) var half_sum: texture_2d<f32>;
@group(0) @binding(5) var half_sampler: sampler;

const MAX_RADIUS: f32 = 24.0;

@vertex
fn dof_vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    let c0 = max(c, vec3<f32>(0.0));
    return select(pow((c0 + 0.055) / 1.055, vec3<f32>(2.4)), c0 / 12.92, c0 <= vec3<f32>(0.04045));
}

fn encode(l: vec3<f32>) -> vec3<f32> {
    let l0 = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(l0, vec3<f32>(1.0 / 2.4)) - 0.055, l0 * 12.92, l0 <= vec3<f32>(0.0031308));
}

// Premultiplied ink in the light it blurs in: a linear-light capture stores
// encode(L * a).
fn light(c: vec4<f32>) -> vec4<f32> {
    if (dof.lens.w > 0.5) { return vec4<f32>(decode(c.rgb), c.a); }
    return c;
}

// depth_blur::ink_coc. Transparent pixels take no radius.
fn radius(alpha: f32, at: vec2<i32>) -> f32 {
    if (alpha <= 0.000001) { return 0.0; }
    let d = max(textureLoad(depth, at, 0).r, 0.001);
    let blur = abs(1.0 - dof.lens.x / d) * dof.lens.y / max(dof.lens.z, 0.001);
    return min(min(dof.raster.z, MAX_RADIUS), max(dof.raster.w, blur));
}

fn tap(i: i32) -> f32 {
    let row = dof.taps[i / 4];
    return row[i % 4];
}

// This band's share of a source with `r` px: rising from the previous band,
// falling to the next.
fn fraction(r: f32) -> f32 {
    let b = dof.band;
    if (r <= b.y) {
        if (b.y == b.x) { return 1.0; }
        return clamp((r - b.x) / (b.y - b.x), 0.0, 1.0);
    }
    if (b.z == b.y) { return 1.0; }
    return clamp((b.z - r) / (b.z - b.y), 0.0, 1.0);
}

// Whether any tile within this band's reach holds a radius above the previous
// band, i.e. some ink this band receives (InkDepthOfField's tile test).
fn relevant(cell: vec2<i32>, stride: i32, reach: i32, horizontal: bool) -> bool {
    if (dof.band.y <= 0.0) { return true; }
    let size = vec2<i32>(dof.raster.xy);
    let start = (cell / 8) * 8 * stride;
    let margin = reach * stride + stride;
    let lo = max(start - vec2<i32>(margin), vec2<i32>(0)) / 8;
    let hi = min(start + vec2<i32>(8 * stride - 1 + margin), size - 1) / 8;
    // The horizontal pass reads one source row (two at half scale).
    // Both rows share the same tile because the stride divides eight.
    let row = cell.y * stride / 8;
    let first = select(lo.y, row, horizontal);
    let last = select(hi.y, row, horizontal);
    for (var y = first; y <= last; y++) {
        for (var x = lo.x; x <= hi.x; x++) {
            if (textureLoad(tiles, vec2<i32>(x, y), 0).r > dof.band.x) { return true; }
        }
    }
    return false;
}

@fragment
fn dof_tile(@builtin(position) at: vec4<f32>) -> @location(0) f32 {
    let size = vec2<i32>(dof.raster.xy);
    let start = vec2<i32>(at.xy) * 8;
    var top = 0.0;
    for (var y = 0; y < 8; y++) {
        for (var x = 0; x < 8; x++) {
            let p = start + vec2<i32>(x, y);
            if (all(p < size)) { top = max(top, radius(textureLoad(ink, p, 0).a, p)); }
        }
    }
    return top;
}

// Horizontal taps of the flight's ink, each source weighted by this band's
// share of its radius. Half-resolution bands box-filter 2×2 sources.
@fragment
fn dof_x(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let stride = i32(dof.band.w);
    let reach = i32(dof.step.x);
    let size = vec2<i32>(dof.raster.xy);
    let grid = (size + stride - 1) / stride;
    let cell = vec2<i32>(at.xy);
    if (!relevant(cell, stride, reach, true)) { return vec4<f32>(0.0); }
    let share = 1.0 / f32(stride * stride);
    var sum = vec4<f32>(0.0);
    for (var i = -reach; i <= reach; i++) {
        let q = cell + vec2<i32>(i, 0);
        if (q.x < 0 || q.x >= grid.x) { continue; }
        let weight = tap(abs(i)) * share;
        for (var yy = 0; yy < stride; yy++) {
            for (var xx = 0; xx < stride; xx++) {
                let src = min(q * stride + vec2<i32>(xx, yy), size - 1);
                let c = textureLoad(ink, src, 0);
                let f = fraction(radius(c.a, src));
                if (f > 0.0) { sum += light(c) * (weight * f); }
            }
        }
    }
    return sum;
}

// Vertical taps of dof_x's result, added to this resolution's sum.
@fragment
fn dof_y(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let stride = i32(dof.band.w);
    let reach = i32(dof.step.x);
    let size = vec2<i32>(dof.raster.xy);
    let grid = (size + stride - 1) / stride;
    let cell = vec2<i32>(at.xy);
    if (!relevant(cell, stride, reach, false)) { return vec4<f32>(0.0); }
    var sum = vec4<f32>(0.0);
    for (var i = -reach; i <= reach; i++) {
        let q = cell + vec2<i32>(0, i);
        if (q.y < 0 || q.y >= grid.y) { continue; }
        sum += textureLoad(ink, q, 0) * tap(abs(i));
    }
    return sum;
}

@fragment
fn dof_resolve(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    var sum = vec4<f32>(0.0);
    if (dof.step.z > 0.5) { sum = textureLoad(ink, vec2<i32>(at.xy), 0); }
    if (dof.step.w > 0.5) {
        let extent = vec2<f32>(textureDimensions(half_sum));
        sum += textureSampleLevel(half_sum, half_sampler, at.xy / (2.0 * extent), 0.0);
    }
    let out = sum / max(1.0, sum.a);
    if (dof.lens.w > 0.5) { return vec4<f32>(encode(out.rgb), out.a); }
    return out;
}
