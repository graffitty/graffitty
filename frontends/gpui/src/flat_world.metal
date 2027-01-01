#include <metal_stdlib>
using namespace metal;

// Flat 3D's wall (flat_world.rs): each output pixel's ray from the leaned camera
// meets the canvas wall; the saddle and typing wave bend the sheet there and a
// 4-level separable sigma=1.5 Gaussian pyramid blurs it by depth.
struct Wall {
    float4 viewport;      // source texels: x, y, width, height
    float4 rect;          // leaned frustum at unit depth: left, bottom, width, height
    float4 eye;
    float4 right;
    float4 up;
    float4 forward;
    float4 extent;        // wall width, height; output width, height
    float4 sheet;         // canvas zoom, offset / size (x, y), saddle coefficient
    float4 saddle;        // canvas size (logical px), fit, on
    float4 lens;          // focus depth, radius per |1 - focus/depth|, limit, pyramid_ready
    float4 wave_points;   // wave center (xy), cursor (zw) in canvas logical px
    float4 wave_params;   // amplitude, phase, wavelength, falloff
    float4 wave_rings[8]; // x, y, radius, scaled amplitude
    uint4 wave_meta;      // ring_count, linear_light (0 = premul sRGB, 1 = sRGB-encoded premul linear), native page, 0
    float4 content_gloss; // strength, tilt_x (rad), tilt_y (rad), 0.0
};

struct BlurPass {
    float4 region; // source region in texels: x, y, width, height
    float4 axis;   // step_x, step_y, vertical (0 or 1), decode (0 = linear, 1 = premul sRGB, 2 = sRGB-encoded premul linear)
    float4 target; // target width, height, 0, 0
};

vertex float4 wall_vertex(uint corner [[vertex_id]]) {
    float2 uv = float2(corner & 1u, corner >> 1u);
    return float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

static bool inside(float2 uv) {
    return all(uv >= 0.0) && all(uv <= 1.0);
}

static float3 srgb_to_linear(float3 c) {
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

static float3 linear_to_srgb(float3 c) {
    float3 safe = max(c, 0.0);
    return select(1.055 * pow(safe, 1.0 / 2.4) - 0.055, safe * 12.92, safe <= 0.0031308);
}

static float4 premul_srgb_to_linear(float4 c) {
    if (c.a <= 1e-5) {
        return float4(0.0);
    }
    return float4(srgb_to_linear(saturate(c.rgb / c.a)) * c.a, c.a);
}

static float4 premul_linear_to_srgb(float4 c) {
    if (c.a <= 1e-5) {
        return float4(0.0);
    }
    return float4(linear_to_srgb(saturate(c.rgb / c.a)) * c.a, c.a);
}

static float4 decode_source(float4 c, bool linear_light) {
    if (linear_light) {
        return float4(srgb_to_linear(max(c.rgb, 0.0)), c.a);
    }
    return premul_srgb_to_linear(c);
}

static float4 encode_output(float4 c, bool linear_light) {
    if (linear_light) {
        return float4(linear_to_srgb(c.rgb), c.a);
    }
    return premul_linear_to_srgb(c);
}

// Graffitty terminal_sheet_common: additive linear gloss over ink only.
// Unpremultiplied `lit += content_gloss * lean^3 * 0.12 * ink.a`, then premultiplied
// by `ink.a` yields `ink_lin.rgb + 0.12 * content_gloss * lean^3 * ink_lin.a^2`.
static float4 apply_gloss(float4 ink_lin, float2 page_p, constant Wall &wall) {
    float gloss = wall.content_gloss.x;
    if (gloss <= 0.0 || ink_lin.a <= 1e-5) {
        return ink_lin;
    }
    float2 tilt = wall.content_gloss.yz;
    float lean = saturate((page_p.x * tilt.y + page_p.y * tilt.x) * 2.0 + 0.5);
    float add = 0.12 * gloss * lean * lean * lean * ink_lin.a * ink_lin.a;
    return float4(ink_lin.rgb + add, ink_lin.a);
}

static float wave_depth(float2 p, constant Wall &wall) {
    float d = 0.0;
    if (wall.wave_params.x != 0.0) {
        float r = length(p - wall.wave_points.zw);
        d += wall.wave_params.x
            * sin(r * 6.28318530718 / max(wall.wave_params.z, 0.001) - wall.wave_params.y)
            * exp(-r / max(wall.wave_params.w, 1.0));
    }
    uint count = min(wall.wave_meta.x, 8u);
    float band = max(0.25 * wall.wave_params.z, 0.001);
    for (uint i = 0u; i < count; ++i) {
        float4 ring = wall.wave_rings[i];
        float u = (length(p - ring.xy) - ring.z) / band;
        d += ring.w * sin(2.0 * u) * exp(-u * u);
    }
    return d;
}

// TerminalBlur / terminal_blur: separable sigma=1.5 Gaussian.
fragment float4 blur_ink(float4 position [[position]], constant BlurPass &pass [[buffer(0)]],
                         texture2d<float> src [[texture(0)]]) {
    constexpr sampler lin(coord::pixel, filter::linear, address::clamp_to_edge);
    float2 uv = position.xy / max(pass.target.xy, float2(1.0));
    float2 center = pass.region.xy + uv * pass.region.zw;
    float2 low = pass.region.xy + 0.5;
    float2 high = pass.region.xy + pass.region.zw - 0.5;
    auto sample_src = [&](float2 texel) -> float4 {
        float4 c = src.sample(lin, clamp(texel, low, high));
        if (pass.axis.w > 1.5) {
            return float4(srgb_to_linear(max(c.rgb, 0.0)), c.a);
        }
        return pass.axis.w > 0.5 ? premul_srgb_to_linear(c) : c;
    };
    float2 step = pass.axis.xy;
    if (pass.axis.z < 0.5) {
        // Horizontal 9-tap (downsample 2x from previous level).
        float4 sum = sample_src(center) * 0.26656;
        sum += (sample_src(center - step * 1.0) + sample_src(center + step * 1.0)) * 0.21344;
        sum += (sample_src(center - step * 2.0) + sample_src(center + step * 2.0)) * 0.10959;
        sum += (sample_src(center - step * 3.0) + sample_src(center + step * 3.0)) * 0.03607;
        sum += (sample_src(center - step * 4.0) + sample_src(center + step * 4.0)) * 0.00761;
        return sum / 0.99998;
    } else {
        // Vertical 5-tap bilinear-combined Gaussian.
        float4 sum = sample_src(center) * 0.26656;
        sum += (sample_src(center - step * 1.339256) + sample_src(center + step * 1.339256)) * 0.32303;
        sum += (sample_src(center - step * 3.174222) + sample_src(center + step * 3.174222)) * 0.04368;
        return sum / 0.99998;
    }
}

static float4 sample_pyramid(texture2d<float> tex, float2 uv) {
    constexpr sampler norm_lin(coord::normalized, filter::linear, address::clamp_to_edge);
    float2 dim = max(float2(tex.get_width(), tex.get_height()), float2(1.0));
    float2 half_texel = 0.5 / dim;
    return tex.sample(norm_lin, clamp(uv, half_texel, 1.0 - half_texel));
}

// A cubic filter (Mitchell's family, B 0.5, C 0.25) in linear light. Each row
// keeps its light and its width at every phase, so strokes neither pulse nor
// creep as the sheet moves. Blending stored sRGB values dims strokes that lie
// between pixels.
static float4 even_weights(float t) {
    float2 near(t, 1. - t);
    float2 far = near + 1.;
    float2 inner = (near * near * (6. * near - 10.5) + 5.) / 6.;
    float2 outer = (((10.5 - 2. * far) * far - 18.) * far + 10.) / 6.;
    return float4(outer.x, inner.x, inner.y, outer.y);
}

// `srgb_to_linear` within half a color level. It runs 16 times a pixel.
static float3 quick_linear(float3 c) {
    return c * (0.0656617 + c * (0.2111892 + c * (1.6949863 + c * (-1.6638832 + c * 0.6957764))));
}

static float4 even_sample(texture2d<float> canvas, float2 p, float2 low, float2 high, bool linear_light) {
    float2 base = floor(p - 0.5);
    float2 phase = p - 0.5 - base;
    float4 across = even_weights(phase.x), down = even_weights(phase.y);
    float4 sum(0.);
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            float2 at = clamp(base + float2(x - 0.5, y - 0.5), low, high);
            float4 texel = canvas.read(uint2(at));
            float cover = linear_light ? 1. : max(texel.a, 1e-5);
            texel.rgb = quick_linear(saturate(texel.rgb / cover)) * cover;
            sum += texel * across[x] * down[y];
        }
    }
    float alpha = saturate(sum.a);
    return encode_output(float4(clamp(sum.rgb, 0., alpha), alpha), linear_light);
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
static float4 wall_sample(texture2d<float> canvas, float2 p, float2 low, float2 high, float footprint, float lean, bool linear_light) {
    constexpr sampler ink(coord::pixel, filter::linear, address::clamp_to_edge);
    float2 phase = fract(p - 0.5);
    float2 weight = 0.7 * phase * (1.0 - phase);
    float4 center = canvas.sample(ink, p);
    float strength = 1.0 - smoothstep(1.05, 1.4, footprint);
    float even = strength * smoothstep(0.0, 0.012, lean);
    if (strength == 0.0 || (even == 0.0 && max(weight.x, weight.y) < 0.0005)) {
        return center;
    }
    float2 x(1., 0.), y(0., 1.);
    float2 base = p - phase;
    float4 a = canvas.sample(ink, max(low, base));
    float4 b = canvas.sample(ink, clamp(base + x, low, high));
    float4 c = canvas.sample(ink, clamp(base + y, low, high));
    float4 d = canvas.sample(ink, min(high, base + 1.));
    float4 x_pair = canvas.sample(ink, max(low, p - x)) + canvas.sample(ink, min(high, p + x));
    float4 y_pair = canvas.sample(ink, max(low, p - y)) + canvas.sample(ink, min(high, p + y));
    float4 detail_x = mix(a + b, c + d, phase.y) - x_pair;
    float4 detail_y = mix(a + c, b + d, phase.x) - y_pair;
    float4 corrected = center + strength * (weight.x * detail_x + weight.y * detail_y);
    float4 lowest = min(min(a, b), min(c, d));
    float4 highest = max(max(a, b), max(c, d));
    float4 bounded = clamp(corrected, lowest, highest);
    if (even > 0.0) {
        bounded = mix(bounded, even_sample(canvas, p, low, high, linear_light), even);
    }
    // A transparent seam can lower coverage faster than the color.
    // Linear-light layers store already-premultiplied RGB encoded as sRGB.
    if (any(bounded.rgb > bounded.aaa)) {
        float3 limit = linear_light ? linear_to_srgb(bounded.aaa) : bounded.aaa;
        bounded.rgb = min(bounded.rgb, limit);
    }
    return bounded;
}

fragment float4 wall_ink(float4 position [[position]], constant Wall &wall [[buffer(0)]],
                         texture2d<float> canvas [[texture(0)]],
                         texture2d<float> blur1 [[texture(1)]],
                         texture2d<float> blur2 [[texture(2)]],
                         texture2d<float> blur3 [[texture(3)]],
                         texture2d<float> blur4 [[texture(4)]]) {
    float2 s = position.xy / wall.extent.zw;
    float2 t = float2(wall.rect.x + s.x * wall.rect.z, wall.rect.y + (1.0 - s.y) * wall.rect.w);
    float3 ray = wall.forward.xyz + wall.right.xyz * t.x + wall.up.xyz * t.y;
    bool valid = ray.z < -1e-6;
    float depth = valid ? (-wall.eye.z / ray.z) : 1.0;
    float3 hit = wall.eye.xyz + ray * depth;
    float2 uv = float2(hit.x / wall.extent.x + 0.5, 0.5 - hit.y / wall.extent.y);
    float2 page_p = uv * 2.0 - 1.0;
    // The wall's edge, antialiased over one source texel.
    float page_scale = wall.wave_meta.z != 0u ? wall.sheet.x : 1.0;
    float2 edge = min(uv, 1.0 - uv) * wall.viewport.zw * page_scale;
    float cover = valid ? saturate(min(edge.x, edge.y) + 0.5) : 0.0;
    if (cover > 0.0 && wall.saddle.w > 0.0) {
        // Inverse perspective of the saddle depth field about the sheet's
        // centre (SheetMath.saddle_unproject), in sheet space.
        float2 sheet = (uv - wall.sheet.yz) / wall.sheet.x;
        float2 q = (sheet - 0.5) * wall.saddle.xy * float2(1.0, -1.0) * wall.saddle.z;
        float discriminant = 1.0 - 4.0 * wall.sheet.w * q.x * q.y;
        if (discriminant < 0.0) {
            cover = 0.0;
        } else {
            float k = 2.0 / (1.0 + sqrt(discriminant));
            sheet = 0.5 + q * k * float2(1.0, -1.0) / wall.saddle.xy;
            uv = sheet * wall.sheet.x + wall.sheet.yz;
            if (!inside(uv)) {
                cover = 0.0;
            }
        }
    }
    if (cover > 0.0 && (wall.wave_params.x != 0.0 || wall.wave_meta.x > 0u)) {
        // Typing ripple & splashes: 4-iteration fixed-point inverse projection
        // in canvas logical pixels.
        float2 displayed = uv * wall.saddle.xy;
        float2 p = displayed;
        for (int i = 0; i < 4; ++i) {
            p = wall.wave_points.xy + (displayed - wall.wave_points.xy) * (1.0 + wave_depth(p, wall));
        }
        // Waves move the ink within the page. Keep the page and saddle coverage.
        uv = saturate(p / wall.saddle.xy);
    }
    // Derivatives in uniform control flow for footprint-scaled DoF sigma.
    float2 sample_texels = uv * wall.viewport.zw;
    float2 dx = dfdx(sample_texels);
    float2 dy = dfdy(sample_texels);
    float footprint = max(sqrt(0.5 * (dot(dx, dx) + dot(dy, dy))), 1e-4);
    if (cover <= 0.0) {
        return float4(0.0);
    }
    float2 texel = wall.viewport.xy + uv * wall.viewport.zw;
    float2 low = wall.viewport.xy + 0.5;
    float2 high = max(low, wall.viewport.xy + wall.viewport.zw - 0.5);
    bool linear_light = wall.wave_meta.y != 0u;
    float4 color = wall_sample(canvas, clamp(texel, low, high), low, high, footprint, length(wall.content_gloss.yz), linear_light);
    bool has_gloss = wall.content_gloss.x > 0.0;
    float radius = min(wall.lens.z, abs(1.0 - wall.lens.x / max(depth, 0.01)) * wall.lens.y);
    bool do_blur = radius > 0.45 && wall.lens.w > 0.5;
    if (do_blur || has_gloss) {
        float4 lin = decode_source(color, linear_light);
        if (do_blur) {
            float sigma = radius * 0.408248 * footprint * page_scale;
            float s2 = sigma * sigma;
            float4 blurred_lin;
            if (sigma < 3.0) {
                float4 b1 = sample_pyramid(blur1, uv);
                blurred_lin = mix(lin, b1, saturate(s2 / 9.0));
            } else if (sigma < 6.708204) {
                float4 b1 = sample_pyramid(blur1, uv);
                float4 b2 = sample_pyramid(blur2, uv);
                blurred_lin = mix(b1, b2, (s2 - 9.0) / 36.0);
            } else if (sigma < 13.747727) {
                float4 b2 = sample_pyramid(blur2, uv);
                float4 b3 = sample_pyramid(blur3, uv);
                blurred_lin = mix(b2, b3, (s2 - 45.0) / 144.0);
            } else {
                float4 b3 = sample_pyramid(blur3, uv);
                float4 b4 = sample_pyramid(blur4, uv);
                blurred_lin = mix(b3, b4, saturate((s2 - 189.0) / 576.0));
            }
            lin = mix(lin, blurred_lin, smoothstep(0.45, 1.25, radius));
        }
        lin = apply_gloss(lin, page_p, wall);
        return encode_output(lin * cover, linear_light);
    }
    if (linear_light && cover < 1.0) {
        return encode_output(decode_source(color, true) * cover, true);
    }
    return color * cover;
}
