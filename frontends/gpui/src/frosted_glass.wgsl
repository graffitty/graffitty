// Covered panes use the rotated 5x5 kernel from tile_defocus.gdshaderinc.
//
// At radius 0, opacity 1 and no tint this pass returns every texel unchanged,
// so the first filtered frame of Expand or typing depth matches the directly
// painted frame before it, and the glass fades in continuously from there.
//
// The capture holds premultiplied colour in one of two encodings (`output.z`):
// - 0: display colour `c * a`. GPUI composites the result in display space.
// - 1: sRGB-encoded premultiplied linear light `encode(L * a)`, GPUI's
//   linear-light capture. The output keeps that encoding and its tag.
struct Params {
    // Source texels mapped onto this pass's output: [x, y, w, h].
    region: vec4<f32>,
    // Output size in device pixels, the linear-light flag and padding.
    output: vec4<f32>,
    cover: vec4<f32>,
    // Opacity, logical radius and backing scale.
    glass: vec4<f32>,
    // Premultiplied display tint GPUI draws over this layer afterwards.
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var layer: texture_2d<f32>;
@group(0) @binding(2) var ink: sampler;

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    let c0 = max(c, vec3<f32>(0.0));
    return select(pow((c0 + 0.055) / 1.055, vec3<f32>(2.4)), c0 / 12.92, c0 <= vec3<f32>(0.04045));
}

fn encode(l: vec3<f32>) -> vec3<f32> {
    let l0 = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(l0, vec3<f32>(1.0 / 2.4)) - 0.055, l0 * 12.92, l0 <= vec3<f32>(0.0031308));
}

// Cubic sRGB approximation avoids 75 powers per pixel. Only the blur's
// deviation from the centre texel uses it, never the texel itself.
fn approx_decode(c: vec3<f32>) -> vec3<f32> {
    return c * (c * (0.305306 * c + 0.682171) + 0.012523);
}

fn linear_capture() -> bool {
    return params.output.z > 0.5;
}

// Premultiplied linear light of a texel. Averaging light rather than encoded
// values lets a thin bright glyph survive the blur.
fn exact_light(s: vec4<f32>) -> vec3<f32> {
    if (linear_capture()) { return decode(s.rgb); }
    return decode(s.rgb / max(s.a, 0.00001)) * s.a;
}

fn approx_light(s: vec4<f32>) -> vec3<f32> {
    if (linear_capture()) { return approx_decode(s.rgb); }
    return approx_decode(s.rgb / max(s.a, 0.00001)) * s.a;
}

// Display capture only. GPUI later draws the premultiplied display tint `t`
// in display space: final = t + (1 - t.a) * out. Godot composites it in linear
// light. Return the straight colour that makes an opaque glass pixel land on
// Godot's result; the caller premultiplies it, so transparent texels stay 0.
fn under_tint(glass: vec3<f32>) -> vec3<f32> {
    let t = params.tint;
    let transmission = max(1.0 - t.a, 0.0001);
    let tint_light = decode(t.rgb / max(t.a, 0.00001)) * t.a;
    return (encode(tint_light + glass * transmission) - t.rgb) / transmission;
}

@fragment
fn layer_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(layer));
    let texels = params.region.zw / params.output.xy;
    var uv = (params.region.xy + position.xy * texels) / size;
    let backing = max(params.glass.z, 0.001);
    let edge = min(position.xy - params.cover.xy, params.cover.xy + params.cover.zw - position.xy);
    let coverage = select(1.0, smoothstep(0.0, 1.5 * backing, min(edge.x, edge.y)), params.cover.z > 0.0);
    let sharp = textureSampleLevel(layer, ink, uv, 0.0);
    if (coverage <= 0.0) { return sharp; }
    var rim = 0.0;
    let radius = params.glass.y;
    if (radius > 0.0 && params.cover.z > 0.0) {
        let width = clamp(radius * 1.5, 0.001, 24.0);
        let bevel = vec2<f32>(1.0) - smoothstep(vec2<f32>(0.0), vec2<f32>(width), edge / backing);
        uv += sign(params.cover.xy + params.cover.zw * 0.5 - position.xy) * bevel * min(radius * 0.32, 4.0) * backing * texels / size;
        rim = (1.0 - smoothstep(0.0, min(width, 2.0), min(edge.x, edge.y) / backing)) * min(radius * 0.01, 0.06);
    }
    let spacing = 0.375 * radius * backing * texels / size;
    let centre = textureSampleLevel(layer, ink, uv, 0.0);
    var sum = vec4<f32>(0.0);
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let p = vec2<f32>(f32(x), f32(y));
            let offset = p + 0.45 * vec2<f32>(-p.y, p.x);
            let weight = vec2<f32>(3.0) - abs(p);
            let s = textureSampleLevel(layer, ink, uv + spacing * offset, 0.0);
            sum += vec4<f32>(approx_light(s), s.a) * (weight.x * weight.y);
        }
    }
    // Exact centre plus the approximate blur's deviation from it: with every
    // tap on the centre (radius 0) this is the texel's own light.
    let light = max(exact_light(centre) + sum.rgb / 81.0 - approx_light(centre), vec3<f32>(0.0));
    let opacity = params.glass.x;
    let alpha = sum.a / 81.0 * opacity;
    // Premultiplied linear glass. Preserve alpha so graph wires beneath the
    // glass retain their original visibility.
    let glass = mix(light, vec3<f32>(sum.a / 81.0), rim) * opacity;
    var filtered: vec4<f32>;
    if (linear_capture()) {
        // GPUI composites this layer and the linear-light pane fill over it
        // in linear light, as Godot does: no tint compensation.
        filtered = vec4<f32>(encode(glass), alpha);
    } else {
        filtered = vec4<f32>(under_tint(glass / max(alpha, 0.00001)) * alpha, alpha);
    }
    return mix(sharp, filtered, coverage);
}
