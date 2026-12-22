// Full-resolution separable 5-tap Gaussian blur pass over `region` (horizontal
// then vertical), matching Godot's `tab_scatter_2d.gdshader` normalized 1D
// weights, half-radius physical-pixel spacing and smoothstep(0.45, 1.25,
// depth_blur) ramp against the sharp sample.
//
// Godot draws the sheet as its own quad, so this pass only reads and writes the
// sheet (`clip`): taps outside it read zero, taps inside clamp to its edge
// texels, and output pixels whose own sample is outside it stay transparent.
// The capture texture beside the sheet (overflowing panes, other layers) never
// bleeds in, and no blur halo spreads past a zoomed-out sheet's edge.

struct Params {
    // Source texels mapped onto this pass's output: [x, y, w, h].
    region: vec4<f32>,
    // [output_w, output_h, step_x, step_y] where step is one blur radius in
    // output device pixels along the active axis.
    output: vec4<f32>,
    // [mix_factor, 0, 0, 0] from smoothstep(0.45, 1.25, depth_blur).
    blend: vec4<f32>,
    // The sheet in source texels: [x0, y0, x1, y1].
    clip: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var layer: texture_2d<f32>;
@group(0) @binding(2) var ink: sampler;

const NEAR_WEIGHT: f32 = 0.2310643640;
const FAR_WEIGHT: f32 = 0.0243540048;
const CENTER_WEIGHT: f32 = 1.0 - 2.0 * (NEAR_WEIGHT + FAR_WEIGHT);

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

// `p` in source texels.
fn on_sheet(p: vec2<f32>) -> bool {
    return all(p >= params.clip.xy) && all(p <= params.clip.zw);
}

// Zero off the sheet; on it, bilinear with clamp-to-edge at the sheet's own
// edge texels (a texture sampler would clamp only at the capture's edge).
fn tap(p: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    if (!on_sheet(p)) {
        return vec4<f32>(0.0);
    }
    let q = max(min(p, params.clip.zw - vec2<f32>(0.5)), params.clip.xy + vec2<f32>(0.5));
    return textureSampleLevel(layer, ink, q / size, 0.0);
}

@fragment
fn layer_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(layer));
    let texels = params.region.zw / params.output.xy;
    let p = params.region.xy + position.xy * texels;
    if (!on_sheet(p)) {
        return vec4<f32>(0.0);
    }
    let sharp = tap(p, size);
    let delta = params.output.zw * texels;
    let mix_t = params.blend.x;
    if (mix_t <= 0.0 || dot(delta, delta) <= 1e-10) {
        return sharp;
    }
    let half = 0.5 * delta;
    let reach = abs(delta);
    var sum: vec4<f32>;
    // Every tap's bilinear footprint stays on the sheet: no clamping needed.
    if (all(p - reach >= params.clip.xy + vec2<f32>(0.5)) && all(p + reach <= params.clip.zw - vec2<f32>(0.5))) {
        sum = sharp * CENTER_WEIGHT
            + (textureSampleLevel(layer, ink, (p - half) / size, 0.0)
                + textureSampleLevel(layer, ink, (p + half) / size, 0.0)) * NEAR_WEIGHT
            + (textureSampleLevel(layer, ink, (p - delta) / size, 0.0)
                + textureSampleLevel(layer, ink, (p + delta) / size, 0.0)) * FAR_WEIGHT;
    } else {
        sum = sharp * CENTER_WEIGHT
            + (tap(p - half, size) + tap(p + half, size)) * NEAR_WEIGHT
            + (tap(p - delta, size) + tap(p + delta, size)) * FAR_WEIGHT;
    }
    return mix(sharp, sum, mix_t);
}
