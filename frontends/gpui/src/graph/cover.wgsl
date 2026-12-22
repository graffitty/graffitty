// `cover`: [panes, alpha kept under them]; `rects`: their device-pixel
// [x0, y0, x1, y1] on this layer (`stroke.rs` `Cover`).
struct Camera { view: vec4f, scale: vec4f, cover: vec4f, rects: array<vec4f, 128> }
@group(0) @binding(0) var<uniform> camera: Camera;

// A tab layer's panes fade over its graph: under them a wire keeps the
// share it shows when the layer fades as one image.
fn covered(p: vec2f) -> f32 {
    let n = min(u32(camera.cover.x), 128u);
    for (var i = 0u; i < n; i++) {
        let r = camera.rects[i];
        if all(p >= r.xy) && all(p < r.zw) { return camera.cover.y; }
    }
    return 1.0;
}
