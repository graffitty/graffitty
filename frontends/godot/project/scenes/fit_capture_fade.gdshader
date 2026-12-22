shader_type canvas_item;
// FitReflowTransition after its hold: the held frame, scaled uniformly so
// the focused pane stays registered with the live reflowed workspace, which
// shows beneath as this fades out.
render_mode unshaded, blend_mix;
uniform sampler2D workspace : repeat_disable, filter_linear;
// Where this rect's UV samples the held frame.
uniform vec4 source_rect = vec4(0.0, 0.0, 1.0, 1.0);
// The workspace's bounds in the texture; the live workspace shows beyond.
uniform vec4 bounds = vec4(0.0, 0.0, 1.0, 1.0);
uniform float opacity = 1.0;

void fragment() {
	vec2 uv = source_rect.xy + UV * source_rect.zw;
	if (uv.x < bounds.x || uv.y < bounds.y || uv.x >= bounds.x + bounds.z || uv.y >= bounds.y + bounds.w) {
		discard;
	}
	vec4 held = textureLod(workspace, uv, 0.0);
	COLOR = vec4(held.rgb, held.a * opacity);
}
