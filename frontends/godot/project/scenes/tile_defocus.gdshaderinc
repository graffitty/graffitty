#ifndef TILE_SOURCE
#define TILE_SOURCE TEXTURE
#endif
// A continuous radius in pane units keeps the blur proportional to the glyphs.
// Stagger the sample rows to avoid sharp copies of horizontal and vertical strokes.
vec2 edge = min(pane_position - tile_cover.xy, tile_cover.xy + tile_cover.zw - pane_position);
float covered = tile_cover.z > 0.0 ? smoothstep(0.0, 1.5, min(edge.x, edge.y)) : 1.0;
if (tile_glass.y > 0.0 && covered > 0.0) {
	vec3 lens = tile_cover.z > 0.0 ? glass_edge(pane_position - tile_cover.xy, tile_cover.zw, tile_glass.y) : vec3(0.0);
	vec2 center = uv + lens.xy * tile_unit;
	vec2 spacing = tile_unit * (0.375 * tile_glass.y);
	vec4 blurred = vec4(0.0);
	for (int y = -2; y <= 2; y++) {
		for (int x = -2; x <= 2; x++) {
			vec2 p = vec2(float(x), float(y));
			vec2 offset = vec2(p.x - 0.45 * p.y, p.y + 0.45 * p.x);
			vec2 weight = vec2(3.0) - abs(p);
			blurred += textureLod(TILE_SOURCE, clamp(center + spacing * offset, vec2(0.0), vec2(1.0)), 0.0) * (weight.x * weight.y);
		}
	}
	blurred.rgb = mix(blurred.rgb, vec3(blurred.a), lens.z);
	ink = mix(ink, blurred * (tile_glass.x / 81.0), covered);
}
