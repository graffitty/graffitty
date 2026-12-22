#include <metal_stdlib>
using namespace metal;

// Floating Kitty graphics plane (GraphicsPlane.gd): inverse-homography warp
// inside a terminal pane's logical pixel box, preserving native z-order & clip.
struct Plane {
    float4 viewport; // source texels: x, y, width, height
    float4 inv_c0;   // inverse homography column 0 (x, y, z, 0)
    float4 inv_c1;   // inverse homography column 1 (x, y, z, 0)
    float4 inv_c2;   // inverse homography column 2 (x, y, z, 0)
    float4 extent;   // logical width, height; backing scale; near plane (0: q.z floor)
    float4 output_offset;
};

vertex float4 plane_vertex(uint corner [[vertex_id]]) {
    float2 uv = float2(corner & 1u, corner >> 1u);
    return float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

fragment float4 plane_ink(float4 position [[position]], constant Plane &plane [[buffer(0)]],
                          texture2d<float> src [[texture(0)]]) {
    constexpr sampler lin(coord::pixel, filter::linear, address::clamp_to_edge);
    float2 local = position.xy / max(plane.extent.z, 1e-4) + plane.output_offset.xy;
    float3 q = plane.inv_c0.xyz * local.x + plane.inv_c1.xyz * local.y + plane.inv_c2.xyz;
    // With a near plane, q.z is 1 / depth (world_sheet::sheet_at): behind the
    // eye is negative, nearer than `near` larger than 1 / near.
    float near = plane.extent.w;
    if (near > 0.0 ? !(q.z > 0.0 && q.z * near <= 1.0) : q.z <= 0.001) {
        return float4(0.0);
    }
    float2 p = q.xy / q.z;
    if (p.x < 0.0 || p.y < 0.0 || p.x > plane.extent.x || p.y > plane.extent.y) {
        return float4(0.0);
    }
    float2 texel = plane.viewport.xy + p * plane.extent.z;
    if (any(texel < 0.0) || any(texel >= float2(src.get_width(), src.get_height()))) return float4(0.0);
    return src.sample(lin, texel);
}
