shader_type canvas_item;
// Replace the already-composited backdrop rather than blending it over itself.
// Only the panel's stylebox uses this material; children remain sharp.
render_mode unshaded, blend_disabled;
uniform sampler2D backdrop : hint_screen_texture, filter_linear_mipmap, repeat_disable;
uniform float radius : hint_range(0.0, 128.0) = 12.0;
uniform float surface_opacity : hint_range(0.0, 1.0) = 0.8;
// Embedded windows paint their own tint in a separate viewport.
uniform bool tint_surface = true;

uniform vec2 panel_size = vec2(0.0);
varying vec2 panel_position;

// Panel glass edge: inward displacement in framebuffer pixels and highlight
// weight, as gpui-wgpu's fs_backdrop and gpui-apple's dock_backdrop_fragment.
// Stronger than glass_edge.gdshaderinc (pane glass). Within half the shorter
// side, so opposite bevels never meet; depth <= 0.425 * width keeps the
// sample position monotonic (no folding).
vec3 panel_glass_edge(vec2 local, vec2 extent, float lens_radius) {
	vec2 edge = min(local, extent - local);
	float width = max(min(min(lens_radius * 2.0, 40.0), 0.5 * min(extent.x, extent.y)), 0.001);
	float depth = min(min(lens_radius * 0.85, 16.0), width * 0.425);
	vec2 bevel = vec2(1.0) - smoothstep(vec2(0.0), vec2(width), edge);
	vec2 bend = sign(extent * 0.5 - local) * bevel * depth;
	float rim = 1.0 - smoothstep(0.0, clamp(lens_radius * 1.5, 0.001, 2.0), min(edge.x, edge.y));
	return vec3(bend, rim * min(lens_radius * 0.01, 0.06));
}

void vertex() {
	panel_position = VERTEX;
}

void fragment() {
	vec4 original = textureLod(backdrop, SCREEN_UV, 0.0);
	// Mipmap filtering gives a bounded-cost low-pass filter on every canvas
	// renderer, including Compatibility. Radius is in framebuffer pixels.
	float lod = log2(max(radius, 1.0));
	vec2 unit = max(fwidth(panel_position), vec2(0.00001));
	vec3 lens = panel_glass_edge(panel_position / unit, panel_size / unit, radius);
	vec4 blurred = textureLod(backdrop, SCREEN_UV + lens.xy * SCREEN_PIXEL_SIZE, lod);
	blurred.rgb = mix(blurred.rgb, vec3(blurred.a), lens.z);
	float coverage = clamp(COLOR.a / max(surface_opacity, 0.0001), 0.0, 1.0);
	// Screen pixels are premultiplied. Preserve their alpha so the main window's
	// compositor can still show/blur the desktop behind translucent content.
	vec4 tinted = vec4(COLOR.rgb * surface_opacity + blurred.rgb * (1.0 - surface_opacity),
		surface_opacity + blurred.a * (1.0 - surface_opacity));
	COLOR = mix(original, tint_surface ? tinted : blurred, coverage);
}
