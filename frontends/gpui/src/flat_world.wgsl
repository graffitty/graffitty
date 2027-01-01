// Flat 3D's wall on wgpu (Android, iOS, Linux, Windows): a port of flat_world.metal with
// typing ripple/splash warp and a 4-level separable sigma=1.5 Gaussian DoF pyramid.

struct Wall {
    // Source texels: x, y, width, height.
    viewport: vec4<f32>,
    // The leaned frustum at unit depth: left, bottom, width, height.
    rect: vec4<f32>,
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    // Wall width, height; output width, height.
    extent: vec4<f32>,
    // Canvas zoom, offset / size (x, y), saddle coefficient.
    sheet: vec4<f32>,
    // Canvas size (logical px), fit, on.
    saddle: vec4<f32>,
    // Focus depth, radius per |1 - focus/depth|, limit, pyramid_ready.
    lens: vec4<f32>,
    // Wave center (xy), cursor (zw) in canvas logical px.
    wave_points: vec4<f32>,
    // Amplitude, phase, wavelength, falloff.
    wave_params: vec4<f32>,
    wave_rings: array<vec4<f32>, 8>,
    // [ring_count, linear_light (0 = premul sRGB, 1 = sRGB-encoded premul linear), native page, 0].
    wave_meta: vec4<u32>,
    // Content gloss & rounded-shadow radius: [strength, tilt_x (rad), tilt_y (rad), corner_radius_px].
    content_gloss: vec4<f32>,
    // Edge shadow & transparent inset margin: [shadow_strength, shadow_width_px, margin_u, margin_v].
    edge_shadow: vec4<f32>,
};

@group(0) @binding(0) var<uniform> wall: Wall;
@group(0) @binding(1) var layer: texture_2d<f32>;
@group(0) @binding(2) var blur1: texture_2d<f32>;
@group(0) @binding(3) var blur2: texture_2d<f32>;
@group(0) @binding(4) var blur3: texture_2d<f32>;
@group(0) @binding(5) var blur4: texture_2d<f32>;
@group(0) @binding(6) var ink: sampler;

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

fn inside(uv: vec2<f32>) -> bool {
    return all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let safe = max(c, vec3<f32>(0.0));
    let lo = safe * 12.92;
    let hi = 1.055 * pow(safe, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, safe <= vec3<f32>(0.0031308));
}

fn premul_srgb_to_linear(c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 1e-5) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(srgb_to_linear(clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0))) * c.a, c.a);
}

fn premul_linear_to_srgb(c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 1e-5) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(linear_to_srgb(clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0))) * c.a, c.a);
}

fn decode_source(c: vec4<f32>, linear_light: bool) -> vec4<f32> {
    if (linear_light) {
        return vec4<f32>(srgb_to_linear(max(c.rgb, vec3<f32>(0.0))), c.a);
    }
    return premul_srgb_to_linear(c);
}

fn encode_output(c: vec4<f32>, linear_light: bool) -> vec4<f32> {
    if (linear_light) {
        return vec4<f32>(linear_to_srgb(c.rgb), c.a);
    }
    return premul_linear_to_srgb(c);
}

fn rounded_box(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Graffitty terminal_sheet_common: additive linear gloss over ink only.
// Unpremultiplied `lit += content_gloss * lean^3 * 0.12 * ink.a`, then premultiplied
// by `ink.a` yields `ink_lin.rgb + 0.12 * content_gloss * lean^3 * ink_lin.a^2`.
// Edge shading and defocus use the fitted device-pixel grid. Only the
// sharp reconstruction and the pyramid input use the overscanned grid.
fn page_pixels() -> vec2<f32> {
    return wall.viewport.zw * select(1., wall.sheet.x, wall.wave_meta.z != 0u);
}

fn shade_ink(ink_lin: vec4<f32>, content_p: vec2<f32>) -> vec4<f32> {
    let gloss = wall.content_gloss.x;
    if (ink_lin.a <= 1e-5) {
        return ink_lin;
    }
    let tilt = wall.content_gloss.yz;
    let lean = clamp((content_p.x * tilt.y + content_p.y * tilt.x) * 2.0 + 0.5, 0.0, 1.0);
    let add = 0.12 * gloss * lean * lean * lean * ink_lin.a * ink_lin.a;
    // Graffitty darkens the premultiplied ink before adding gloss.
    // Coverage stays unchanged so the backdrop shows through transparent
    // gaps.
    let margin = max(wall.edge_shadow.zw, vec2<f32>(0.0));
    let page_px = page_pixels() * max(vec2<f32>(1.0) - margin * 2.0, vec2<f32>(1e-4));
    var band: f32;
    if (wall.content_gloss.w > 0.0) {
        let half_size = page_px * 0.5;
        let r = min(wall.content_gloss.w, min(half_size.x, half_size.y));
        let d = rounded_box(content_p * half_size, half_size, r);
        band = clamp(1.0 + d / max(wall.edge_shadow.y, 1.0), 0.0, 1.0);
    } else {
        // Graffitty measures distance from the texture edge at suv = margin + uv *
        // span.
        let inset = margin * page_pixels() + (vec2<f32>(1.0) - abs(content_p)) * 0.5 * page_px;
        band = clamp(1.0 - min(inset.x, inset.y) / max(wall.edge_shadow.y, 1.0), 0.0, 1.0);
    }
    let gain = 1.0 - wall.edge_shadow.x * band * band;
    return vec4<f32>(ink_lin.rgb * gain + vec3<f32>(add), ink_lin.a);
}

fn wave_depth(p: vec2<f32>) -> f32 {
    var d = 0.0;
    if (wall.wave_params.x != 0.0) {
        let r = length(p - wall.wave_points.zw);
        d += wall.wave_params.x
            * sin(r * 6.28318530718 / max(wall.wave_params.z, 0.001) - wall.wave_params.y)
            * exp(-r / max(wall.wave_params.w, 1.0));
    }
    let count = min(wall.wave_meta.x, 8u);
    let band = max(0.25 * wall.wave_params.z, 0.001);
    for (var i = 0u; i < count; i++) {
        let ring = wall.wave_rings[i];
        let u = (length(p - ring.xy) - ring.z) / band;
        d += ring.w * sin(2.0 * u) * exp(-u * u);
    }
    return d;
}

fn sample_texel(texel: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(layer, ink, texel / vec2<f32>(textureDimensions(layer)), 0.0);
}

// A cubic filter (Mitchell's family, B 0.5, C 0.25) in linear light. Each row
// keeps its light and its width at every phase, so strokes neither pulse nor
// creep as the sheet moves. Blending stored sRGB values dims strokes that lie
// between pixels.
fn even_weights(t: f32) -> vec4<f32> {
    let near = vec2<f32>(t, 1. - t);
    let far = near + vec2<f32>(1.);
    let inner = (near * near * (6. * near - 10.5) + 5.) / 6.;
    let outer = (((10.5 - 2. * far) * far - 18.) * far + 10.) / 6.;
    return vec4<f32>(outer.x, inner.x, inner.y, outer.y);
}

// `srgb_to_linear` within half a color level. It runs 16 times a pixel.
fn quick_linear(c: vec3<f32>) -> vec3<f32> {
    return c * (0.0656617 + c * (0.2111892 + c * (1.6949863 + c * (-1.6638832 + c * 0.6957764))));
}

fn even_sample(p: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> vec4<f32> {
    let linear_light = wall.wave_meta.y != 0u;
    let base = floor(p - vec2<f32>(0.5));
    let phase = p - vec2<f32>(0.5) - base;
    let across = even_weights(phase.x);
    let down = even_weights(phase.y);
    var sum = vec4<f32>(0.);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let at = clamp(base + vec2<f32>(f32(x) - 0.5, f32(y) - 0.5), low, high);
            let texel = textureLoad(layer, vec2<i32>(at), 0);
            let cover = select(max(texel.a, 1e-5), 1., linear_light);
            let light = quick_linear(clamp(texel.rgb / cover, vec3<f32>(0.), vec3<f32>(1.))) * cover;
            sum += vec4<f32>(light, texel.a) * across[x] * down[y];
        }
    }
    let alpha = clamp(sum.a, 0., 1.);
    return encode_output(vec4<f32>(clamp(sum.rgb, vec3<f32>(0.), vec3<f32>(alpha)), alpha), linear_light);
}

// Boost thin strokes without shifting their center as the sheet moves.
// Along X, the two neighbors contain the outer pair plus the inner
// pair with reversed weights. Subtracting them from the inner sum
// gives center minus the interpolated outer pair. Do the same for Y.
// Clamp to the enclosing texels to prevent halos.
//
// A leaning sheet puts every row at its own phase, and the phases travel
// as the lean moves. `even` (0 at rest, 1 once leaning) goes over to
// `even_sample`, which treats every phase alike.
fn wall_sample(p: vec2<f32>, low: vec2<f32>, high: vec2<f32>, footprint: f32, lean: f32) -> vec4<f32> {
    let phase = fract(p - vec2<f32>(0.5));
    let weight = 0.7 * phase * (vec2<f32>(1.) - phase);
    let center = sample_texel(p);
    let strength = 1.0 - smoothstep(1.05, 1.4, footprint);
    let even = strength * smoothstep(0.0, 0.012, lean);
    if (strength == 0.0 || (even == 0.0 && max(weight.x, weight.y) < 0.0005)) {
        return center;
    }
    let x = vec2<f32>(1., 0.);
    let y = vec2<f32>(0., 1.);
    let base = p - phase;
    let a = sample_texel(max(low, base));
    let b = sample_texel(clamp(base + x, low, high));
    let c = sample_texel(clamp(base + y, low, high));
    let d = sample_texel(min(high, base + vec2<f32>(1.)));
    let x_pair = sample_texel(max(low, p - x)) + sample_texel(min(high, p + x));
    let y_pair = sample_texel(max(low, p - y)) + sample_texel(min(high, p + y));
    let detail_x = mix(a + b, c + d, phase.y) - x_pair;
    let detail_y = mix(a + c, b + d, phase.x) - y_pair;
    let corrected = center + strength * (weight.x * detail_x + weight.y * detail_y);
    let lowest = min(min(a, b), min(c, d));
    let highest = max(max(a, b), max(c, d));
    var bounded = clamp(corrected, lowest, highest);
    if (even > 0.0) {
        bounded = mix(bounded, even_sample(p, low, high), even);
    }
    // A transparent seam can lower coverage faster than the color.
    // Linear-light layers store already-premultiplied RGB encoded as sRGB.
    if (any(bounded.rgb > bounded.aaa)) {
        var limit = bounded.aaa;
        if (wall.wave_meta.y != 0u) {
            limit = linear_to_srgb(limit);
        }
        return vec4<f32>(min(bounded.rgb, limit), bounded.a);
    }
    return bounded;
}

fn sample_pyramid(tex: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let dim = max(vec2<f32>(textureDimensions(tex)), vec2<f32>(1.0));
    let half_texel = vec2<f32>(0.5) / dim;
    return textureSampleLevel(tex, ink, clamp(uv, half_texel, vec2<f32>(1.0) - half_texel), 0.0);
}

@fragment
fn layer_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let s = position.xy / wall.extent.zw;
    let t = vec2<f32>(wall.rect.x + s.x * wall.rect.z, wall.rect.y + (1.0 - s.y) * wall.rect.w);
    let ray = wall.forward.xyz + wall.right.xyz * t.x + wall.up.xyz * t.y;
    let valid = ray.z < -1e-6;
    let depth = select(1.0, -wall.eye.z / ray.z, valid);
    let hit = wall.eye.xyz + ray * depth;
    let wall_uv = vec2<f32>(hit.x / wall.extent.x + 0.5, 0.5 - hit.y / wall.extent.y);
    // Page rect: symmetric `edge_margin` insets the content, leaving a
    // transparent outer border over the backdrop.
    let margin = max(wall.edge_shadow.zw, vec2<f32>(0.0));
    let span = vec2<f32>(1.0) - margin * 2.0;
    let has_page = span.x > 1e-4 && span.y > 1e-4;
    let safe_span = max(span, vec2<f32>(1e-4));
    var uv = (wall_uv - margin) / safe_span;
    let edge = min(wall_uv - margin, (vec2<f32>(1.0) - margin) - wall_uv) * page_pixels();
    var cover = select(0.0, clamp(min(edge.x, edge.y) + 0.5, 0.0, 1.0), valid && has_page);
    if (cover > 0.0 && wall.saddle.w > 0.0) {
        var sheet = (uv - wall.sheet.yz) / wall.sheet.x;
        let q = (sheet - vec2<f32>(0.5)) * wall.saddle.xy * vec2<f32>(1.0, -1.0) * wall.saddle.z;
        let discriminant = 1.0 - 4.0 * wall.sheet.w * q.x * q.y;
        if (discriminant < 0.0) {
            cover = 0.0;
        } else {
            let k = 2.0 / (1.0 + sqrt(discriminant));
            sheet = vec2<f32>(0.5) + q * k * vec2<f32>(1.0, -1.0) / wall.saddle.xy;
            uv = sheet * wall.sheet.x + wall.sheet.yz;
            if (!inside(uv)) {
                cover = 0.0;
            }
        }
    }
    if (cover > 0.0 && (wall.wave_params.x != 0.0 || wall.wave_meta.x > 0u)) {
        let displayed = uv * wall.saddle.xy;
        var p = displayed;
        for (var i = 0; i < 4; i++) {
            p = wall.wave_points.xy + (displayed - wall.wave_points.xy) * (1.0 + wave_depth(p));
        }
        // Waves move the ink within the page. Keep the page and saddle coverage.
        uv = clamp(p / wall.saddle.xy, vec2<f32>(0.0), vec2<f32>(1.0));
    }
    // Derivatives MUST execute in uniform control flow in WGSL.
    let sample_texels = uv * wall.viewport.zw;
    let dx = dpdx(sample_texels);
    let dy = dpdy(sample_texels);
    let footprint = max(sqrt(0.5 * (dot(dx, dx) + dot(dy, dy))), 1e-4);
    if (cover <= 0.0) {
        return vec4<f32>(0.0);
    }
    // The captured canvas already includes camera zoom and offset. Recover
    // the content coordinate after the inverse bends and waves for gloss.
    let content_p = ((uv - wall.sheet.yz) / wall.sheet.x) * 2.0 - vec2<f32>(1.0);
    let low = wall.viewport.xy + vec2<f32>(0.5);
    let high = max(low, wall.viewport.xy + wall.viewport.zw - vec2<f32>(0.5));
    let texel = clamp(wall.viewport.xy + uv * wall.viewport.zw, low, high);
    let color = wall_sample(texel, low, high, footprint, length(wall.content_gloss.yz));
    let linear_light = wall.wave_meta.y != 0u;
    let has_shading = wall.content_gloss.x > 0.0 || wall.edge_shadow.x > 0.0;
    let radius = min(wall.lens.z, abs(1.0 - wall.lens.x / max(depth, 0.01)) * wall.lens.y);
    if (radius > 0.45 && wall.lens.w > 0.5) {
        let sigma = radius * 0.408248 * footprint * select(1., wall.sheet.x, wall.wave_meta.z != 0u);
        let s2 = sigma * sigma;
        let sharp_lin = decode_source(color, linear_light);
        var blurred_lin = sharp_lin;
        if (sigma < 3.0) {
            let b1 = sample_pyramid(blur1, uv);
            blurred_lin = mix(sharp_lin, b1, clamp(s2 / 9.0, 0.0, 1.0));
        } else if (sigma < 6.708204) {
            let b1 = sample_pyramid(blur1, uv);
            let b2 = sample_pyramid(blur2, uv);
            blurred_lin = mix(b1, b2, (s2 - 9.0) / 36.0);
        } else if (sigma < 13.747727) {
            let b2 = sample_pyramid(blur2, uv);
            let b3 = sample_pyramid(blur3, uv);
            blurred_lin = mix(b2, b3, (s2 - 45.0) / 144.0);
        } else {
            let b3 = sample_pyramid(blur3, uv);
            let b4 = sample_pyramid(blur4, uv);
            blurred_lin = mix(b3, b4, clamp((s2 - 189.0) / 576.0, 0.0, 1.0));
        }
        let mixed_lin = shade_ink(
            mix(sharp_lin, blurred_lin, smoothstep(0.45, 1.25, radius)),
            content_p,
        ) * cover;
        return encode_output(mixed_lin, linear_light);
    }
    if (has_shading) {
        let lit_lin = shade_ink(decode_source(color, linear_light), content_p) * cover;
        return encode_output(lit_lin, linear_light);
    }
    if (linear_light && cover < 1.0) {
        return encode_output(decode_source(color, true) * cover, true);
    }
    return color * cover;
}
