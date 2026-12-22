shader_type canvas_item;
render_mode unshaded;

uniform sampler2D strokes : filter_nearest, repeat_disable;
uniform int curve_count;
uniform float zoom = 1.0;
uniform float connected = 1.0;
varying float path_length;
// Stroke colors arrive as raw sRGB floats. An HDR 2D canvas blends in linear
// light and encodes to sRGB on output, so decode first (GraphWireLayer sets this).
uniform bool linear_output = false;
varying vec4 ink;
varying vec4 coords;

void vertex() {
	path_length = INSTANCE_CUSTOM.x;
	bool linear = VERTEX.x > 1.5;
	int index = INSTANCE_ID + (linear ? curve_count : 0);
	int row = index / 256;
	int col = (index % 256) * 5;
	vec4 ab = texelFetch(strokes, ivec2(col, row), 0);
	vec4 cd = texelFetch(strokes, ivec2(col + 1, row), 0);
	ink = texelFetch(strokes, ivec2(col + 2, row), 0) * COLOR;
	vec4 style = texelFetch(strokes, ivec2(col + 3, row), 0);
	vec4 arc = texelFetch(strokes, ivec2(col + 4, row), 0);
	float side = VERTEX.y * (2.0 * max(1.0, zoom) + 1.0);
	float t = VERTEX.x - (linear ? 2.0 : 0.0);
	float d;
	if (linear) {
		VERTEX = mix(ab.xy, cd.zw, t) + mix(arc.xy, arc.zw, t) * side / zoom;
		d = -style.w * t;
	} else {
		vec2 a = mix(ab.xy, ab.zw, t);
		vec2 b = mix(ab.zw, cd.xy, t);
		vec2 c = mix(cd.xy, cd.zw, t);
		vec2 p = mix(a, b, t);
		vec2 q = mix(b, c, t);
		vec2 v = q - p;
		if (length(v) < 0.00001) { v = cd.zw - ab.xy; }
		VERTEX = mix(p, q, t) + vec2(-v.y, v.x) / max(length(v), 0.00001) * side / zoom;
		float s = t * 5.0;
		d = s < 1.0 ? arc.x * s : s < 2.0 ? mix(arc.x, arc.y, s-1.0) :
			s < 3.0 ? mix(arc.y, arc.z, s-2.0) : s < 4.0 ? mix(arc.z, arc.w, s-3.0) : mix(arc.w, style.w, s-4.0);
	}
	coords = vec4(side, style.z + d, style.x, style.y);
}

vec3 srgb_to_linear(vec3 c) {
	c = max(c, vec3(0.0));
	return mix(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, lessThanEqual(c, vec3(0.04045)));
}

void fragment() {
	if (connected <= 0.0 || (connected < 1.0 && coords.y >= connected * path_length)) { discard; }
	float unit = max(1.0, zoom);
	float across = abs(coords.x);
	// Drop every other repeat at distant zoom levels, keeping retained dots fixed.
	float stride = exp2(max(0.0, ceil(log2(0.5 / zoom))));
	float along = coords.y / stride;
	float pitch = zoom * stride;
	float edge = across - coords.z * unit * 0.5;
	if (coords.w > 1.5) {
		edge = length(vec2(across, (mod(along + 3.5, 7.0) - 3.5) * pitch)) - coords.z * unit * 0.65;
		COLOR = vec4(ink.rgb, ink.a * (1.0 - smoothstep(-0.6, 0.6, edge)));
	} else {
		if (coords.w > 0.5) {
			edge = max(edge, (abs(mod(along + 3.0, 16.0) - 8.0) - 5.0) * pitch);
		}
		COLOR = vec4(mix(ink.rgb, vec3(0.08, 0.13, 0.16), smoothstep(-0.6, 0.6, edge)),
			ink.a * (1.0 - smoothstep(-0.6, 0.6, across - 2.0 * unit)));
	}
#if CURRENT_RENDERER != RENDERER_COMPATIBILITY
	if (linear_output) COLOR.rgb = srgb_to_linear(COLOR.rgb);
#endif
}
