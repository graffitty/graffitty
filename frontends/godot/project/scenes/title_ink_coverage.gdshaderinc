uniform float content_clip_top = 0.0;
uniform float content_clip_feather = 0.0;
uniform float title_content_alpha : hint_range(0.0, 1.0) = 0.5;

float title_ink_coverage(float y) {
	if (content_clip_top <= 0.0) { return 1.0; }
	float uncovered = content_clip_feather > 0.0
		? smoothstep(content_clip_top, content_clip_top + content_clip_feather, y)
		: step(content_clip_top, y);
	return mix(title_content_alpha, 1.0, uncovered);
}
