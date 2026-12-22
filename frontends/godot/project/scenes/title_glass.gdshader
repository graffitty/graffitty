shader_type canvas_item;
render_mode unshaded, blend_premul_alpha;

#include "res://scenes/glass_edge.gdshaderinc"
uniform sampler2D title_ink : hint_screen_texture, repeat_disable, filter_linear;
uniform vec2 tile_glass = vec2(1.0, 0.0);
uniform vec4 tile_cover = vec4(0.0);
uniform vec4 title_pose = vec4(0.0, 0.0, 1.0, 1.0);
varying vec2 pane_position;

void vertex() {
	pane_position = title_pose.xy + VERTEX * title_pose.zw;
}

void fragment() {
	vec2 uv = SCREEN_UV;
	vec2 tile_unit = SCREEN_PIXEL_SIZE / max(fwidth(pane_position), vec2(0.000001));
	vec4 ink = textureLod(title_ink, uv, 0.0);
	#define TILE_SOURCE title_ink
	#include "res://scenes/tile_defocus.gdshaderinc"
	COLOR = ink;
}
