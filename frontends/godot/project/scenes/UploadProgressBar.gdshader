shader_type canvas_item;
uniform vec2 extent = vec2(300.0, 10.0);
uniform float fraction : hint_range(0.0, 1.0) = 0.0;
uniform vec4 tint : source_color = vec4(0.478, 0.635, 0.969, 1.0);
uniform bool moving = false;

float rounded_box(vec2 p, vec2 dimensions, float radius) {
	vec2 q = abs(p - dimensions * 0.5) - dimensions * 0.5 + radius;
	return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

void fragment() {
	vec2 p = UV * extent;
	float radius = extent.y * 0.5;
	float outer = 1.0 - smoothstep(-0.5, 0.5, rounded_box(p, extent, radius));
	float inset = 1.0 - smoothstep(-0.5, 0.5, rounded_box(p - vec2(1.0), extent - vec2(2.0), max(radius - 1.0, 0.0)));
	vec3 color = mix(vec3(0.227, 0.259, 0.329), vec3(0.09, 0.11, 0.157), inset);
	vec2 filled = vec2(max((extent.x - 2.0) * fraction, 0.0), extent.y - 2.0);
	float coverage = fraction > 0.0 ? 1.0 - smoothstep(-0.5, 0.5, rounded_box(p - vec2(1.0), filled, min(radius - 1.0, filled.x * 0.5))) : 0.0;
	vec3 metal = mix(mix(tint.rgb, vec3(1.0), 0.4), tint.rgb * 0.72, UV.y);
	float brushed = 1.0 - smoothstep(0.25, 0.75, mod(p.x + p.y, 7.0));
	metal = mix(metal, vec3(1.0), brushed * 0.065);
	float highlight = moving ? max(0.0, 1.0 - abs(p.x - (fract(TIME / 4.0) * (filled.x + 64.0) - 32.0)) / 24.0) * 0.09 : 0.0;
	metal = mix(metal, vec3(1.0), highlight);
	color = mix(color, metal, coverage * inset);
	COLOR = vec4(color, outer);
}
