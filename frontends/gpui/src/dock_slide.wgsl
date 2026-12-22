// dock_slide.metal for wgpu: Godot's dock_workspace_scale.gdshader. The final
// main area, stretched into the area the sliding docks leave free; elsewhere
// only the backdrop shows (dock_backdrop.gdshader).

struct SlideRects {
    frame: vec4<f32>,    // the workspace, in window points
    source: vec4<f32>,   // main area at the final insets
    dest: vec4<f32>,     // main area at the moving insets
    backing: vec4<f32>,  // x: device pixels per point
    backdrop: vec4<f32>, // premultiplied fill outside dest, in the workspace's encoding
};

@group(0) @binding(0) var<uniform> rects: SlideRects;
@group(0) @binding(1) var workspace: texture_2d<f32>;
@group(0) @binding(2) var ink: sampler;

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

// Mirrors Scaling::sample_point in dock_slide.rs.
@fragment
fn layer_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let backing = rects.backing.x;
    let p = rects.frame.xy + position.xy / backing;
    let d = rects.dest;
    if (p.x < d.x || p.y < d.y || p.x >= d.x + d.z || p.y >= d.y + d.w) {
        return rects.backdrop;
    }
    let q = rects.source.xy + (p - d.xy) / d.zw * rects.source.zw;
    // A fit's stretch can reach beyond the workspace: nothing is drawn there.
    let f = rects.frame;
    if (q.x < f.x || q.y < f.y || q.x >= f.x + f.z || q.y >= f.y + f.w) {
        return rects.backdrop;
    }
    let size = vec2<f32>(textureDimensions(workspace));
    return textureSampleLevel(workspace, ink, q * backing / size, 0.0);
}
