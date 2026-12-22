shader_type canvas_item;
// FitReflowTransition's hold: the frame on screen, unchanged, in place of
// the workspace until its reflow is in (fit_capture_fade.gdshader then).
// Beyond the workspace nothing is drawn here; the backdrop beneath shows.
render_mode unshaded, blend_disabled;
uniform sampler2D workspace : repeat_disable, filter_linear;
// Where this rect's UV samples the workspace texture.
uniform vec4 source_rect = vec4(0.0, 0.0, 1.0, 1.0);
// The workspace's bounds in the texture.
uniform vec4 bounds = vec4(0.0, 0.0, 1.0, 1.0);

void fragment() {
	vec2 uv = source_rect.xy + UV * source_rect.zw;
	if (uv.x < bounds.x || uv.y < bounds.y || uv.x >= bounds.x + bounds.z || uv.y >= bounds.y + bounds.w) {
		discard;
	}
	COLOR = textureLod(workspace, uv, 0.0);
}
