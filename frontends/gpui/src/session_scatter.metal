#include <metal_stdlib>
using namespace metal;

// One vertex of a flying piece; see session_scatter::Vertex.
struct Piece {
    packed_float3 eye;
    float fade;
    float2 uv;
    float chunked;
    float volume_depth;
    float4 bounds;
    packed_float3 volume_point;
    float face;
    packed_float3 volume_ray;
    float pad;
};

struct Projection {
    float4 lens;   // x_clip = lens.x * w + lens.y * eye.x; y likewise with zw
    float4 range;  // near, far, linear-light capture, unused
    // Transition ink lens (session_transition::ink_uniform): focus depth,
    // radius / depth range, CoC limit and shared floor, px. Zero: sharp.
    float4 ink;
};

struct Out {
    float4 position [[position]];
    float2 uv;
    float depth;
    float fade;
    float volume_depth;
    float3 volume_point;
    float3 volume_ray;
    float4 bounds [[flat]];
    float face [[flat]];
    float chunked [[flat]];
};

vertex Out piece_vertex(uint id [[vertex_id]], const device Piece *pieces [[buffer(0)]],
                        constant Projection &p [[buffer(1)]]) {
    Piece v = pieces[id];
    float3 eye = float3(v.eye);
    float w = -eye.z;
    float near = p.range.x, far = p.range.y;
    Out out;
    out.position = float4(p.lens.x * w + p.lens.y * eye.x, p.lens.z * w + p.lens.w * eye.y,
                          (w - near) * far / (far - near), w);
    out.uv = v.uv;
    out.depth = w;
    out.fade = v.fade;
    out.volume_depth = v.volume_depth;
    out.volume_point = float3(v.volume_point);
    out.volume_ray = float3(v.volume_ray);
    out.bounds = v.bounds;
    out.face = v.face;
    out.chunked = v.chunked;
    return out;
}

// cell_shatter.gdshader sample_piece: never borrow a neighbouring run's ink.
static float4 sample_piece(texture2d<float> ink, float2 uv, float4 bounds, bool chunked) {
    constexpr sampler linear(coord::pixel, filter::linear, address::clamp_to_edge);
    if (chunked) {
        if (any(uv < bounds.xy) || any(uv > bounds.xy + bounds.zw)) { return float4(0.0); }
        float2 inset = min(float2(0.5), bounds.zw * 0.49);
        uv = clamp(uv, bounds.xy + inset, bounds.xy + bounds.zw - inset);
    }
    return ink.sample(linear, uv);
}

static float3 face_normal(float face) {
    return face < 0.5 ? float3(0, 0, -1) : (face < 1.5 ? float3(0, 0, 1)
        : (face < 2.5 ? float3(-1, 0, 0) : (face < 3.5 ? float3(1, 0, 0)
        : (face < 4.5 ? float3(0, -1, 0) : float3(0, 1, 0)))));
}

// InkDepthOfField's circle of confusion at view depth `d` (depth_blur::ink_coc).
static float ink_coc(float4 lens, float d) {
    return min(lens.z, max(lens.w, abs(1.0 - lens.x / max(d, 0.001)) * lens.y));
}

fragment float4 piece_ink(Out in [[stage_in]], texture2d<float> ink [[texture(0)]],
                          constant Projection &p [[buffer(1)]]) {
    // Texels per target pixel, before any discard leaves the quad.
    float2 dx = dfdx(in.uv);
    float2 dy = dfdy(in.uv);
    if (in.fade <= 0.0001) { discard_fragment(); }
    bool chunked = in.chunked > 0.5;
    float4 color = sample_piece(ink, in.uv, in.bounds, chunked);
    float shade = 1.0;
    // Flying ink defocuses with its depth (TransitionInk / InkDepthOfField),
    // gathered from the piece's own cut with tab_scatter_2d's 5x5 Gaussian.
    float coc = p.ink.z > 0.0 && in.volume_depth <= 0.000001 ? ink_coc(p.ink, in.depth) : 0.0;
    if (coc > 0.45) {
        constexpr float w[5] = {0.0243540048, 0.2310643640, 0.4891632624, 0.2310643640, 0.0243540048};
        float2 step_x = dx * (0.5 * coc);
        float2 step_y = dy * (0.5 * coc);
        float4 sum = float4(0.0);
        for (int y = -2; y <= 2; ++y) {
            for (int x = -2; x <= 2; ++x) {
                sum += sample_piece(ink, in.uv + step_x * float(x) + step_y * float(y), in.bounds, chunked) * (w[x + 2] * w[y + 2]);
            }
        }
        color = mix(color, sum, smoothstep(0.45, 1.25, coc));
    }
    if (in.volume_depth > 0.000001) {
        // One entry face per pixel of the convex prism: trace the stroke once.
        float3 face = face_normal(in.face);
        if (dot(in.volume_ray, face) >= 0.0) { discard_fragment(); }
        float3 ray = in.volume_ray;
        float3 safe_ray = select(float3(-1.0), float3(1.0), ray >= 0.0) * max(abs(ray), float3(0.000001));
        float3 limits = select((select(float3(0.0), float3(1.0), ray > 0.0) - in.volume_point) / safe_ray, float3(1e20), abs(ray) < float3(0.000001));
        float distance = max(0.0, min(limits.x, min(limits.y, limits.z)));
        color = float4(0.0);
        for (int i = 0; i <= 16; i++) {
            float3 at = in.volume_point + ray * distance * (float(i) / 16.0);
            float4 candidate = sample_piece(ink, in.bounds.xy + clamp(at.xy, 0.0, 1.0) * in.bounds.zw, in.bounds, true);
            if (candidate.a > color.a) {
                color = candidate;
                shade = i == 0 && abs(face.z) > 0.5 ? 1.0 : 0.55;
            }
            if (color.a >= 0.9) { break; }
        }
    }
    float alpha = color.a * in.fade;
    if (alpha <= 0.0001) { discard_fragment(); }
    // The capture is premultiplied; Godot un-premultiplies, shades and blends.
    float gain = shade * in.fade;
    if (p.range.z > 0.5 && gain != 1.0) {
        float3 rgb = color.rgb;
        float3 light = select(pow((rgb + 0.055) / 1.055, 2.4), rgb / 12.92, rgb <= 0.04045) * gain;
        return float4(select(1.055 * pow(light, 1.0 / 2.4) - 0.055, light * 12.92, light <= 0.0031308), alpha);
    }
    return float4(color.rgb * gain, alpha);
}

// The arriving sheet's final layout, scaled about its centre and faded.
struct ZoomOut {
    float4 position [[position]];
    float2 source;
};

vertex ZoomOut zoom_vertex(uint corner [[vertex_id]], constant float4 *quad [[buffer(0)]]) {
    float4 c = quad[corner];
    return {float4(c.xy, 0.0, 1.0), c.zw};
}

// Godot's texture() on the sheet as its own panel: zero off it, clamp-to-edge on
// it. Clamping to the edge texel centres keeps the bilinear footprint off texels
// beside the sheet in the capture (other layers' ink, overflow).
static float4 zoom_sample(texture2d<float> sheet, sampler clamped, float2 p, float2 lo, float2 hi) {
    if (!(all(p >= lo) && all(p <= hi))) return float4(0.0);
    float2 first = lo + 0.5;
    return sheet.sample(clamped, clamp(p, first, max(hi - 0.5, first)));
}

fragment float4 zoom_ink(ZoomOut in [[stage_in]], texture2d<float> sheet [[texture(0)]],
                         constant float4 *quad [[buffer(0)]]) {
    constexpr sampler linear(coord::pixel, filter::linear, address::clamp_to_zero);
    float opacity = quad[4].x;
    float blur = quad[4].y;
    // FrostedGlass uses Godot's rotated sampling grid in one pass.
    if (quad[4].w > 0.0) {
        if (blur <= 0.0) {
            return sheet.sample(linear, in.source) * opacity;
        }
        float backing = max(quad[4].z, 0.001);
        float4 cover = quad[5];
        float2 edge = min(in.position.xy - cover.xy, cover.xy + cover.zw - in.position.xy);
        float coverage = cover.z > 0.0 ? smoothstep(0.0, 1.5 * backing, min(edge.x, edge.y)) : 1.0;
        float4 sharp = sheet.sample(linear, in.source);
        if (coverage <= 0.0) return sharp;
        float2 center = in.source;
        float rim = 0.0;
        if (cover.z > 0.0) {
            float width = clamp(blur * 1.5, 0.001, 24.0);
            float2 bevel = 1.0 - smoothstep(float2(0), float2(width), edge / backing);
            center += sign(cover.xy + cover.zw * 0.5 - in.position.xy) * bevel * min(blur * 0.32, 4.0) * backing;
            rim = (1.0 - smoothstep(0.0, min(width, 2.0), min(edge.x, edge.y) / backing)) * min(blur * 0.01, 0.06);
        }
        float4 sum = 0.0;
        for (int y = -2; y <= 2; ++y) {
            for (int x = -2; x <= 2; ++x) {
                float2 offset = float2(x - 0.45 * y, y + 0.45 * x);
                float4 ink = sheet.sample(linear, center + offset * (0.375 * blur * backing));
                float3 c = ink.rgb / max(ink.a, 0.00001);
                float3 light = c * (c * (0.305306 * c + 0.682171) + 0.012523);
                sum += float4(light, 1.0) * (ink.a * (3 - abs(x)) * (3 - abs(y)));
            }
        }
        float3 tint = quad[6].rgb;
        float transmission = max(1.0 - quad[6].a, 0.0001);
        float3 base = select(pow((tint + 0.055) / 1.055, float3(2.4)), tint / 12.92, tint <= 0.04045);
        float3 light = base + mix(sum.rgb, float3(sum.a), rim) * (opacity / 81.0 * transmission);
        float3 rgb = select(1.055 * pow(light, float3(1.0 / 2.4)) - 0.055, light * 12.92, light <= 0.0031308);
        return mix(sharp, float4((rgb - tint) / transmission, sum.a * opacity / 81.0), coverage);
    }
    // Godot's tab_scatter_2d.gdshader: separable 5x5 Gaussian at physical
    // screen-pixel spacing (dfdx/dfdy * blur), clamped to the sheet's edge texels
    // inside [lo, hi] and zero outside, blended with sharp via smoothstep(0.45, 1.25, blur).
    constexpr sampler clamped(coord::pixel, filter::linear, address::clamp_to_edge);
    float2 lo = quad[0].zw;
    float2 hi = quad[3].zw;
    float2 dx = dfdx(in.source) * blur;
    float2 dy = dfdy(in.source) * blur;
    float4 sharp = zoom_sample(sheet, clamped, in.source, lo, hi);
    if (blur <= 0.45) {
        return sharp * opacity;
    }
    constexpr float w[5] = {0.0243540048, 0.2310643640, 0.4891632624, 0.2310643640, 0.0243540048};
    float4 sum = float4(0.0);
    for (int y = -2; y <= 2; ++y) {
        float2 row_p = in.source + dy * (0.5 * float(y));
        float4 row = float4(0.0);
        for (int x = -2; x <= 2; ++x) {
            row += zoom_sample(sheet, clamped, row_p + dx * (0.5 * float(x)), lo, hi) * w[x + 2];
        }
        sum += row * w[y + 2];
    }
    return mix(sharp, sum, smoothstep(0.45, 1.25, blur)) * opacity;
}
