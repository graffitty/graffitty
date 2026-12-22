shader_type canvas_item;
// Pane content that reaches the pane's corners, such as a Chromium page.
// COLOR already holds the sampled texture; only its coverage changes.
#include "res://scenes/pane_corner_clip.gdshaderinc"

void vertex() {
	pane_position = VERTEX + pane_offset;
}

#include "res://scenes/glass_edge.gdshaderinc"
uniform vec2 tile_glass = vec2(1.0, 0.0);
uniform vec4 tile_cover = vec4(0.0);

void fragment() {
	vec2 uv = UV;
	// Convert pane units to UV before discard. Raster density changes in half steps.
	vec2 tile_unit = fwidth(uv) / max(fwidth(pane_position), vec2(0.000001));
	vec4 ink = COLOR;
	#include "res://scenes/tile_defocus.gdshaderinc"
	COLOR = ink;
	COLOR.a *= pane_corner_coverage();
}
