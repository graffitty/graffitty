#include <metal_stdlib>
using namespace metal;

struct Sheet {
    float4 output;
    float2 center, cursor;
    float amplitude, phase, wavelength, falloff;
    float4 rings[8];
    uint count, has_sparks;
};

float depth(float2 p, constant Sheet& sheet) {
    float radius = distance(p, sheet.cursor);
    float z = sheet.amplitude * sin(radius * 6.28318530718 / sheet.wavelength - sheet.phase)
        * exp(-radius / sheet.falloff);
    for (uint i = 0; i < min(sheet.count, 8u); ++i) {
        float4 ring = sheet.rings[i];
        float u = (distance(p, ring.xy) - ring.z) / (0.25 * sheet.wavelength);
        z += ring.w * sin(2.0 * u) * exp(-u * u);
    }
    return z;
}

// Same inverse projection and four refinements as terminal_sheet_common.gdshaderinc.
float3 srgb2linear(float3 v);
float3 linear2srgb(float3 v);

float2 sheet_source(float2 displayed, constant Sheet& sheet) {
    float2 p = displayed;
    if (sheet.amplitude != 0.0 || sheet.count > 0) {
        for (int i = 0; i < 4; ++i)
            p = sheet.center + (displayed - sheet.center) * (1.0 + depth(p, sheet));
    }
    return p;
}

kernel void warp_sheet(texture2d<float, access::sample> source [[texture(0)]],
                       texture2d<float, access::write> output [[texture(1)]],
                       texture2d<float, access::read> sparks [[texture(2)]],
                       constant Sheet& sheet [[buffer(0)]], uint2 pixel [[thread_position_in_grid]]) {
    if (pixel.x >= output.get_width() || pixel.y >= output.get_height()) return;
    float2 displayed = sheet.output.xy + float2(pixel) + 0.5;
    float2 p = sheet_source(displayed, sheet);
    constexpr sampler linear(coord::pixel, filter::linear, address::clamp_to_zero);
    float4 color = source.sample(linear, p);
    if (sheet.has_sparks) {
        float4 light = sparks.read(pixel);
        if (light.a > 0) {
            float alpha = light.a + color.a * (1.0 - light.a);
            float3 base = srgb2linear(color.rgb / max(color.a, 0.00001)) * color.a;
            float3 linear = light.rgb + base * (1.0 - light.a);
            color = float4(linear2srgb(linear / alpha) * alpha, alpha);
        }
    }
    output.write(color, pixel);
}

// Source is the transparent terminal-only backing drawable in premultiplied sRGB.
// Decode each tap before interpolation. Keep premultiplied linear ink in the HDR world texture.
struct ViewportReplay { float4 density; float4 placement; float4 background; float4 saved_source; float4 world_offset; float4 input_map; float4 pane_fill; float4 workspace; };
float4 terminal_tap(texture2d<float, access::read> source, int2 xy, bool hdr) {
    float4 ink = 0;
    if (all(xy >= 0) && all(uint2(xy) < uint2(source.get_width(), source.get_height())))
        ink = source.read(uint2(xy));
    if (hdr) return ink;
    float3 linear = srgb2linear(ink.rgb / max(ink.a, 1e-6)) * ink.a;
    return float4(linear, ink.a);
}

float4 sample_terminal(texture2d<float, access::read> source, float2 point, constant ViewportReplay& u, constant Sheet& sheet) {
    bool hdr = u.saved_source.z > 0;
    float2 texel = (point + (hdr ? -u.saved_source.xy : u.placement.xy)) * u.density.z - .5;
    // Project the world fragment into the terminal before filtering its backing texels.
    if (sheet.amplitude != 0.0 || sheet.count > 0)
        texel = sheet_source(texel + .5, sheet) - .5;
    texel = (texel + .5) * u.input_map.x + u.input_map.yz - .5;
    int2 ij = int2(floor(texel));
    float2 f = fract(texel);
    return mix(mix(terminal_tap(source, ij, hdr), terminal_tap(source, ij + int2(1,0), hdr), f.x),
                    mix(terminal_tap(source, ij + int2(0,1), hdr), terminal_tap(source, ij + 1, hdr), f.x), f.y);
}

float4 workspace_ink(texture2d<float, access::read> source, float2 point,
                     constant ViewportReplay& u, constant Sheet& sheet) {
    float4 ink;
    if (u.saved_source.z > 0 || (u.input_map.w > 0 && sheet.amplitude == 0 && sheet.count == 0)) {
        ink = sample_terminal(source, point, u, sheet);
    } else {
        float2 ws = (point - u.workspace.xy) * u.workspace.zw - .5;
        float2 first = (floor(ws) + .5) / u.workspace.zw + u.workspace.xy;
        float2 step = 1. / u.workspace.zw;
        float2 f = fract(ws);
        ink = mix(mix(sample_terminal(source, first, u, sheet),
                      sample_terminal(source, first + float2(step.x, 0), u, sheet), f.x),
                  mix(sample_terminal(source, first + float2(0, step.y), u, sheet),
                      sample_terminal(source, first + step, u, sheet), f.x), f.y);
    }
    return ink;
}

kernel void terminal_to_world(texture2d<float, access::read> source [[texture(0)]],
                              texture2d<float, access::write> world [[texture(1)]],
                              constant ViewportReplay& u [[buffer(0)]], constant Sheet& sheet [[buffer(1)]],
                              uint2 p [[thread_position_in_grid]]) {
    if (p.x >= world.get_width() || p.y >= world.get_height()) return;
    if (float(p.y) < u.world_offset.z) {
        world.write(u.saved_source.w > 0 ? u.background : float4(0), p);
        return;
    }
    float2 point = (u.world_offset.xy + float2(p) + .5) / u.density.xy;
    float4 ink = workspace_ink(source, point, u, sheet);
    float4 bg = u.saved_source.w > 0 ? u.background : float4(srgb2linear(u.background.rgb), 1);
    world.write(u.saved_source.w > 0 ? ink + bg * (1 - ink.a) : ink, p);
}

float4 terminal_overlay(float4 light, float3 bg) {
    // Recover a premultiplied sRGB overlay from the linear-light composite.
    // Empty terminal cells leave the translucent pane and its contents visible.
    float3 rgb = linear2srgb(light.rgb + srgb2linear(bg) * (1 - light.a));
    float3 delta = rgb - bg;
    float3 needed = delta / select(max(1 - bg, 1e-6), -max(bg, 1e-6), delta < 0);
    float alpha = clamp(max(light.a, max(needed.r, max(needed.g, needed.b))), 0., 1.);
    return float4(max(rgb - bg * (1 - alpha), 0.), alpha);
}

// The output samples exact world texel centers at equal densities. Keep the
// half precision rounding of the intermediate texture without allocating it.
kernel void terminal_to_root(texture2d<float, access::read> source [[texture(0)]],
                             texture2d<float, access::write> output [[texture(1)]],
                             constant ViewportReplay& u [[buffer(0)]], constant Sheet& sheet [[buffer(1)]],
                             uint2 p [[thread_position_in_grid]]) {
    if (p.x >= output.get_width() || p.y >= output.get_height()) return;
    float2 texel = round(u.placement.zw * u.density.z) + float2(p);
    if (texel.y - u.world_offset.y < u.world_offset.z) {
        output.write(float4(0), p);
        return;
    }
    float2 point = (texel + .5) / u.density.xy;
    half4 light = half4(workspace_ink(source, point, u, sheet));
    output.write(terminal_overlay(float4(light), u.background.rgb), p);
}

kernel void world_to_terminal_root(texture2d<float, access::sample> world [[texture(0)]],
                                   texture2d<float, access::write> output [[texture(1)]],
                                   constant ViewportReplay& u [[buffer(0)]], uint2 p [[thread_position_in_grid]]) {
    if (p.x >= output.get_width() || p.y >= output.get_height()) return;
    // Each output device pixel samples its own point, as Godot's flat world
    // presents the terminal at the display's density.
    float2 root = (float2(p) + .5) / u.density.z + u.placement.zw - u.placement.xy;
    constexpr sampler bilinear(coord::pixel, filter::linear, address::clamp_to_edge);
    float4 light = world.sample(bilinear, root * u.density.xy - u.world_offset.xy);
    if (u.saved_source.w > 0) {
        output.write(float4(linear2srgb(light.rgb), 1), p);
        return;
    }
    // Where the root straddles the scissor, ink and pane share foreground
    // coverage. Composite their linear light before encoding the root color.
    float visible = saturate(root.y * u.density.y - u.world_offset.y - u.world_offset.z + .5);
    if (visible < 1.0 && light.a > 0.0) {
        float opacity = u.pane_fill.a;
        float3 backdrop = srgb2linear(u.pane_fill.rgb * opacity);
        float3 pane = backdrop + backdrop * (1.0 - opacity);
        float3 base = mix(backdrop, pane, visible);
        float3 rgb = linear2srgb(light.rgb + base - pane * light.a);
        // GPUI's texture pass adds source alpha to the existing backing alpha.
        float alpha = light.a * (1.0 - opacity) * (1.0 - opacity);
        output.write(float4(max(rgb - linear2srgb(base) * (1.0 - alpha), 0.0), alpha), p);
        return;
    }
    output.write(terminal_overlay(light, u.background.rgb), p);
}
