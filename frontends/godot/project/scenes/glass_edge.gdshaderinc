// Signed inward displacement in local units and premultiplied highlight weight.
// Smoothly combine the two axes at corners to avoid a diagonal seam.
vec3 glass_edge(vec2 local, vec2 extent, float lens_radius) {
    vec2 edge = min(local, extent - local);
    float width = clamp(lens_radius * 1.5, 0.001, 24.0);
    vec2 bevel = vec2(1.0) - smoothstep(vec2(0.0), vec2(width), edge);
    vec2 bend = sign(extent * 0.5 - local) * bevel * min(lens_radius * 0.32, 4.0);
    float rim = 1.0 - smoothstep(0.0, min(width, 2.0), min(edge.x, edge.y));
    return vec3(bend, rim * min(lens_radius * 0.01, 0.06));
}
