#include <metal_stdlib>
using namespace metal;

// Godot's dock_workspace_scale.gdshader: the final main area, stretched into
// the area the sliding docks leave free. Elsewhere only the backdrop shows,
// as Godot's dock_backdrop.gdshader draws it: never the live final layout.
struct SlideVertex {
    float4 position [[position]];
};

struct SlideRects {
    float4 frame;   // the workspace, in window points
    float4 source;  // main area at the final insets
    float4 dest;    // main area at the moving insets
    float4 backing; // x: device pixels per point
    float4 backdrop; // premultiplied fill outside dest
};

vertex SlideVertex slide_vertex(uint corner [[vertex_id]]) {
    float2 uv = float2(corner & 1u, corner >> 1u);
    return {float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0)};
}

// Mirrors Scaling::sample_point in dock_slide.rs.
fragment float4 slide_ink(SlideVertex in [[stage_in]], constant SlideRects &rects [[buffer(0)]],
                          texture2d<float> workspace [[texture(0)]]) {
    constexpr sampler ink(coord::pixel, filter::linear, address::clamp_to_edge);
    float backing = rects.backing.x;
    float2 p = rects.frame.xy + in.position.xy / backing;
    float4 d = rects.dest;
    if (p.x < d.x || p.y < d.y || p.x >= d.x + d.z || p.y >= d.y + d.w) {
        return rects.backdrop;
    }
    float2 q = rects.source.xy + (p - d.xy) / d.zw * rects.source.zw;
    // A fit's stretch can reach beyond the workspace: nothing is drawn there.
    float4 f = rects.frame;
    if (q.x < f.x || q.y < f.y || q.x >= f.x + f.z || q.y >= f.y + f.w) {
        return rects.backdrop;
    }
    return workspace.sample(ink, q * backing);
}
