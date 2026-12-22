shader_type canvas_item;
render_mode unshaded;

// CanvasGroup isolates the strip from the terminal and graph beneath it.
uniform sampler2D card : hint_screen_texture, repeat_disable, filter_linear;
uniform float amount = 0.0;

void fragment() {
	vec2 dx = vec2(SCREEN_PIXEL_SIZE.x, 0.0) * amount;
	vec2 dy = vec2(0.0, SCREEN_PIXEL_SIZE.y) * amount;
	vec4 color = 0.6 * texture(card, SCREEN_UV);
	color += 0.1 * (texture(card, SCREEN_UV + dx) + texture(card, SCREEN_UV - dx));
	color += 0.1 * (texture(card, SCREEN_UV + dy) + texture(card, SCREEN_UV - dy));
	if (color.a > 0.0001) color.rgb /= color.a;
	COLOR = color * vec4(vec3(1.0 - 0.28 * amount), 1.0 - 0.20 * amount);
}
