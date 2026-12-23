@group(0) @binding(0) var t_level: texture_2d<f32>;
@group(0) @binding(1) var s_level: sampler;

struct MipVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_mip(@builtin(vertex_index) vertex_id: u32) -> MipVarying {
    // One triangle over the whole target.
    let corner = vec2<f32>(f32((vertex_id << 1u) & 2u), f32(vertex_id & 2u));
    var out = MipVarying();
    out.position = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
    return out;
}

// Graffitty Mobile's blur_raster.glsl downsamples and blurs in one pass.
// Offsets are measured in destination pixels, including odd-sized levels.
fn read_backdrop(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t_level, s_level, uv, 0.0);
}

@fragment
fn fs_mip(input: MipVarying) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let dst = max(textureDimensions(t_level, 0) / 2u, vec2<u32>(1u));
    let step = 1.0 / vec2<f32>(dst);
    let x = vec2<f32>(step.x, 0.0);
    let y = vec2<f32>(0.0, step.y);
    let a = x + y;
    let b = x - y;
    let inner = read_backdrop(uv + 0.5 * a) + read_backdrop(uv - 0.5 * a)
              + read_backdrop(uv + 0.5 * b) + read_backdrop(uv - 0.5 * b);
    let axes = read_backdrop(uv + x) + read_backdrop(uv - x)
             + read_backdrop(uv + y) + read_backdrop(uv - y);
    let corners = read_backdrop(uv + a) + read_backdrop(uv - a)
                + read_backdrop(uv + b) + read_backdrop(uv - b);
    return (read_backdrop(uv) + inner) * 0.125 + axes * 0.0625 + corners * 0.03125;
}

// Graffitty Forward+ (desktop): copy.glsl MODE_GAUSSIAN_BLUR without
// MODE_GLOW, the "SIGMA2" kernel. Each level is the 2x2 average at destination
// pixel centres, blurred by a seven-tap Gaussian at destination spacing.
// Graffitty does both axes in one compute pass; here it is separable in two
// raster passes.
const FORWARD_0: f32 = 0.214607;
const FORWARD_1: f32 = 0.189879;
const FORWARD_2: f32 = 0.131514;
const FORWARD_3: f32 = 0.071303;

// Horizontal, from the level above into a scratch level of the destination
// size. A bilinear read at a destination centre is the 2x2 source average.
@fragment
fn fs_mip_forward_h(input: MipVarying) -> @location(0) vec4<f32> {
    let dst = max(textureDimensions(t_level, 0) / 2u, vec2<u32>(1u));
    let x = vec2<f32>(1.0 / f32(dst.x), 0.0);
    let uv = input.uv;
    return read_backdrop(uv) * FORWARD_0
        + (read_backdrop(uv + x) + read_backdrop(uv - x)) * FORWARD_1
        + (read_backdrop(uv + 2.0 * x) + read_backdrop(uv - 2.0 * x)) * FORWARD_2
        + (read_backdrop(uv + 3.0 * x) + read_backdrop(uv - 3.0 * x)) * FORWARD_3;
}

// Vertical, from the scratch level at the same size: adjacent taps share one
// bilinear read (exact on the same grid), as gpui-apple's dock backdrop.
@fragment
fn fs_mip_forward_v(input: MipVarying) -> @location(0) vec4<f32> {
    let height = f32(textureDimensions(t_level, 0).y);
    let inner = FORWARD_0 * 0.5 + FORWARD_1;
    let outer = FORWARD_2 + FORWARD_3;
    let near = vec2<f32>(0.0, FORWARD_1 / inner / height);
    let far = vec2<f32>(0.0, (2.0 + FORWARD_3 / outer) / height);
    let uv = input.uv;
    return (read_backdrop(uv + near) + read_backdrop(uv - near)) * inner
        + (read_backdrop(uv + far) + read_backdrop(uv - far)) * outer;
}
