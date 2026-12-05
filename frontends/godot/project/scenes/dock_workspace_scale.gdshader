shader_type canvas_item;
render_mode unshaded, blend_disabled;
uniform sampler2D workspace : repeat_disable, filter_linear;
uniform vec4 source_rect;

void fragment() {
	COLOR = textureLod(workspace, source_rect.xy + UV * source_rect.zw, 0.0);
}
