// Procedural cursor-jump lightning shader (Metal).
// Renders a segmented electrical arc with three forked twigs, linear glow halo,
// and cubic-weighted flash decay.

inline uint arc_pcg(uint key) {
    uint state = key * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

inline float arc_rand01(uint key) {
    return float(arc_pcg(key) & 0x00ffffffu) * (1.0f / 16777216.0f);
}

inline float arc_segment_distance(float2 p, float2 a, float2 b) {
    float2 v = b - a;
    float len2 = dot(v, v);
    float u = (len2 > 1e-8f) ? clamp(dot(p - a, v) / max(len2, 1e-8f), 0.0f, 1.0f) : 0.0f;
    return length(p - (a + v * u));
}

inline float2 arc_vertex(float2 a, float2 b, float2 nrm, float span_len,
        float jaggedness, uint seed_u, float coarse, int index) {
    float t = float(index) * 0.1f;
    float env = 4.0f * t * (1.0f - t);
    float fine = (arc_rand01(seed_u + uint(index) * 97u + 11u) * 2.0f - 1.0f) * 0.75f;
    float offset = clamp(coarse + fine, -1.0f, 1.0f) * env * span_len * jaggedness;
    return mix(a, b, t) + nrm * offset;
}

inline float arc_branch_distance(float2 p, float2 origin, float2 fwd, float2 nrm,
        float span_len, uint seed_u, uint branch_idx) {
    uint base = seed_u ^ (branch_idx * 211u + 307u);
    float side = (arc_rand01(base + 1u) < 0.5f) ? -1.0f : 1.0f;
    float len = span_len * (0.045f + 0.045f * arc_rand01(base + 2u));
    float2 dir = normalize(
        fwd * (0.15f + 0.55f * arc_rand01(base + 3u))
        + nrm * side * (0.65f + 0.35f * arc_rand01(base + 4u))
    );
    float2 tip = origin + dir * len;
    float2 perp = float2(-dir.y, dir.x);
    float bend = (arc_rand01(base + 5u) * 2.0f - 1.0f) * 0.22f * len;
    float2 mid = mix(origin, tip, 0.5f) + perp * bend;
    return min(arc_segment_distance(p, origin, mid), arc_segment_distance(p, mid, tip));
}

// Premultiplied linear RGBA for a cursor lightning arc in y-up terminal pixels.
float4 lightning_ink(float2 px, float2 start_pt, float2 end_pt, float seed, float age,
        float jaggedness, float core_width, float glow_width, float3 core_color, float3 glow_color) {
    uint seed_u = as_type<uint>(seed + 0.0f);
    float2 span = end_pt - start_pt;
    float span_len = length(span);
    float2 fwd = (span_len > 1e-4f) ? (span / max(span_len, 1e-4f)) : float2(1.0f, 0.0f);
    float2 nrm = float2(-fwd.y, fwd.x);
    float coarse = (arc_rand01(seed_u ^ 0x1357u) * 2.0f - 1.0f) * 0.45f;

    float d_main = 1e6f;
    float d_twig = 1e6f;
    float2 prev = start_pt;
    for (int i = 1; i <= 10; i++) {
        float2 cur = (i == 10)
            ? end_pt
            : arc_vertex(start_pt, end_pt, nrm, span_len, jaggedness, seed_u, coarse, i);
        d_main = min(d_main, arc_segment_distance(px, prev, cur));
        if (i == 3 || i == 5 || i == 7) {
            uint branch_idx = uint((i - 3) / 2);
            d_twig = min(d_twig, arc_branch_distance(px, cur, fwd, nrm, span_len, seed_u, branch_idx));
        }
        prev = cur;
    }

    float aa = max(fwidth(d_main), 0.6f);
    float main_core = 1.0f - smoothstep(core_width, core_width + aa, d_main);
    float twig_core = 1.0f - smoothstep(core_width * 0.68f, core_width * 0.68f + aa, d_twig);

    float inv_g2 = 1.0f / max(glow_width * glow_width, 1e-4f);
    float main_glow = exp(-d_main * d_main * inv_g2);
    float twig_glow = exp(-d_twig * d_twig * inv_g2 * 1.8f);

    float remain = clamp(1.0f - age, 0.0f, 1.0f);
    float envelope = remain * remain * (0.45f + 0.55f * remain);
    float shimmer = 0.86f + 0.14f * cos(age * 80.0f + float(seed_u & 255u) * 0.25f);

    float glow_w = clamp(max(main_glow, twig_glow * 0.5f) * envelope * shimmer * 0.7f, 0.0f, 1.0f);
    float core_w = clamp(max(main_core, twig_core * 0.8f) * envelope * shimmer, 0.0f, 1.0f);

    float3 rgb = mix(glow_color * glow_w, core_color, core_w);
    float alpha = core_w + glow_w * (1.0f - core_w);
    return float4(rgb, alpha);
}
