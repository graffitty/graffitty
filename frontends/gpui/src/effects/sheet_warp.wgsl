// warp_sheet of sheet.metal for wgpu: the Flat 2D canvas bent by the
// typing ripple and splash rings (Godot terminal_sheet_common.gdshaderinc).
// Positions are window device pixels.

struct Sheet {
    output: vec4<f32>,
    center: vec2<f32>,
    cursor: vec2<f32>,
    // amplitude, phase, wavelength, falloff
    wave: vec4<f32>,
    rings: array<vec4<f32>, 8>,
    // count, has_sparks, linear_light, _pad1
    count: vec4<u32>,
    // Tight snapped spark pass rect in output device pixels: [x, y, width, height].
    spark_rect: vec4<f32>,
    // The cursor bolt's linear pass rect in output device pixels; zero width means none.
    bolt_rect: vec4<f32>,
    // Scenery worlds sheet shade: the page in window device pixels (zero
    // width means none), then corner radius, edge shadow, shadow width, gloss.
    shade_page: vec4<f32>,
    shade: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sheet: Sheet;
@group(0) @binding(1) var layer: texture_2d<f32>;
@group(0) @binding(2) var ink: sampler;
@group(0) @binding(3) var sparks: texture_2d<f32>;
@group(0) @binding(4) var bolt: texture_2d<f32>;

fn srgb2linear(v: vec3<f32>) -> vec3<f32> {
    return select(pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v / 12.92, v < vec3<f32>(0.04045));
}

fn linear2srgb(v: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(max(v, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, v * 12.92, v < vec3<f32>(0.0031308));
}

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

fn depth(p: vec2<f32>) -> f32 {
    let radius = distance(p, sheet.cursor);
    var z = sheet.wave.x * sin(radius * 6.28318530718 / sheet.wave.z - sheet.wave.y) * exp(-radius / sheet.wave.w);
    for (var i = 0u; i < min(sheet.count.x, 8u); i++) {
        let ring = sheet.rings[i];
        let u = (distance(p, ring.xy) - ring.z) / (0.25 * sheet.wave.z);
        z += ring.w * sin(2.0 * u) * exp(-u * u);
    }
    return z;
}

// Same inverse projection and four refinements as terminal_sheet_common.gdshaderinc.
fn sheet_source(displayed: vec2<f32>) -> vec2<f32> {
    var p = displayed;
    if (sheet.wave.x != 0.0 || sheet.count.x > 0u) {
        for (var i = 0; i < 4; i++) {
            p = sheet.center + (displayed - sheet.center) * (1.0 + depth(p));
        }
    }
    return p;
}

fn rounded_box(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Keep the capture encoding across the first and last frames of typing.
// Linear captures premultiply before sRGB encoding, display captures after.
fn decode_ink(color: vec4<f32>) -> vec3<f32> {
    if (sheet.count.z != 0u) {
        return srgb2linear(color.rgb);
    }
    return srgb2linear(clamp(color.rgb / max(color.a, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0))) * color.a;
}

fn encode_ink(rgb: vec3<f32>, alpha: f32) -> vec4<f32> {
    if (sheet.count.z != 0u) {
        return vec4<f32>(linear2srgb(rgb), alpha);
    }
    return vec4<f32>(linear2srgb(rgb / max(alpha, 1e-5)) * alpha, alpha);
}

// terminal_sheet_common.gdshaderinc on the sheet's own ink: the inward edge
// shadow darkens and the content gloss brightens it in linear light, scaled
// by coverage, so transparent gaps over the landscape stay untouched.
fn shade_sheet(color: vec4<f32>, p: vec2<f32>) -> vec4<f32> {
    if (sheet.shade_page.z <= 0.0 || color.a <= 0.0) {
        return color;
    }
    var keep = 1.0;
    if (sheet.shade.y > 0.0) {
        let half_size = sheet.shade_page.zw * 0.5;
        let r = min(sheet.shade.x, min(half_size.x, half_size.y));
        let d = rounded_box(p - sheet.shade_page.xy - half_size, half_size, r);
        let band = clamp(1.0 + d / max(sheet.shade.z, 1.0), 0.0, 1.0);
        keep = 1.0 - clamp(sheet.shade.y, 0.0, 1.0) * band * band;
    }
    if (keep == 1.0 && sheet.shade.w == 0.0) { return color; }
    let lit = decode_ink(color) * keep + vec3<f32>(sheet.shade.w * color.a * color.a);
    return encode_ink(clamp(lit, vec3<f32>(0.0), vec3<f32>(color.a)), color.a);
}

fn over_linear(color: vec4<f32>, light: vec4<f32>) -> vec4<f32> {
    let alpha = clamp(light.a + color.a * (1.0 - light.a), 0.0, 1.0);
    let base = decode_ink(color);
    let linear = max(light.rgb, vec3<f32>(0.0)) + base * (1.0 - light.a);
    return encode_ink(min(linear, vec3<f32>(alpha)), alpha);
}

@fragment
fn layer_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = sheet_source(sheet.output.xy + position.xy);
    let size = vec2<f32>(textureDimensions(layer));
    let sampled = textureSampleLevel(layer, ink, p / size, 0.0);
    // Metal samples with clamp_to_zero: nothing beyond the canvas.
    let edge = clamp(min(p, size - p) + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    var color = shade_sheet(sampled * edge.x * edge.y, p);
    // The bolt belongs to the sheet, so it follows the wave like the terminal ink.
    if (sheet.bolt_rect.z > 0.0) {
        let local = p - sheet.output.xy - sheet.bolt_rect.xy;
        if (local.x > 0.0 && local.y > 0.0 && local.x < sheet.bolt_rect.z && local.y < sheet.bolt_rect.w) {
            let light = textureSampleLevel(bolt, ink, local / sheet.bolt_rect.zw, 0.0);
            if (light.a > 0.0) {
                color = over_linear(color, light);
            }
        }
    }
    if (sheet.count.y != 0u) {
        let local = position.xy - sheet.spark_rect.xy;
        if (local.x > 0.0 && local.y > 0.0 && local.x < sheet.spark_rect.z && local.y < sheet.spark_rect.w) {
            let light = textureSampleLevel(sparks, ink, local / sheet.spark_rect.zw, 0.0);
            if (light.a > 0.0) {
                color = over_linear(color, light);
            }
        }
    }
    return color;
}
