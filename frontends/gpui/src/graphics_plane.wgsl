// Floating Kitty graphics plane on wgpu (GraphicsPlane.gd).
struct Plane {
    viewport: vec4<f32>,
    // inverse homography columns 0..2 (x, y, z, 0)
    inv_c0: vec4<f32>,
    inv_c1: vec4<f32>,
    inv_c2: vec4<f32>,
    // logical width, height; backing scale; near plane (0: Kitty planes' q.z floor)
    extent: vec4<f32>,
    output_offset: vec4<f32>,
};

@group(0) @binding(0) var<uniform> plane: Plane;
@group(0) @binding(1) var layer: texture_2d<f32>;
@group(0) @binding(2) var ink: sampler;

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

@fragment
fn layer_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let local = position.xy / max(plane.extent.z, 1e-4) + plane.output_offset.xy;
    let q = plane.inv_c0.xyz * local.x + plane.inv_c1.xyz * local.y + plane.inv_c2.xyz;
    // With a near plane, q.z is 1 / depth (world_sheet::sheet_at): behind the
    // eye is negative, nearer than `near` larger than 1 / near.
    let near = plane.extent.w;
    if (select(q.z <= 0.001, !(q.z > 0.0 && q.z * near <= 1.0), near > 0.0)) {
        return vec4<f32>(0.0);
    }
    let p = q.xy / q.z;
    if (p.x < 0.0 || p.y < 0.0 || p.x > plane.extent.x || p.y > plane.extent.y) {
        return vec4<f32>(0.0);
    }
    let texel = plane.viewport.xy + p * plane.extent.z;
    let dim = max(vec2<f32>(textureDimensions(layer)), vec2<f32>(1.0));
    if (any(texel < vec2<f32>(0.0)) || any(texel >= dim)) { return vec4<f32>(0.0); }
    return textureSampleLevel(layer, ink, texel / dim, 0.0);
}
