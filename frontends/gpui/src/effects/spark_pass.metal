struct ParticleInstance { float4 motion, shape, tint; };
struct ParticleView { float2 origin, extent; float scale; };
struct ParticleVertex {
    float4 position [[position]];
    float2 uv;
    float4 tint [[flat]], shape [[flat]], needle [[flat]];
};
vertex ParticleVertex spark_vertex(uint corner [[vertex_id]], uint id [[instance_id]],
        device const ParticleInstance* instances [[buffer(0)]], constant ParticleView& view [[buffer(1)]]) {
    const float2 corners[] = {float2(0,0),float2(1,0),float2(0,1),float2(1,1)};
    float2 uv = corners[corner];
    ParticleInstance p = instances[id];
    float blur = floor(p.shape.z) / 64.0;
    float seed = floor(fract(p.shape.z) * 4096.0 + 0.5) / 4096.0;
    float size = max(p.shape.x, 0.5);
    float age = p.shape.y;
    ParticleQuad q = particle_quad(uv, p.motion.zw, size, seed, age, true);
    if (blur > 0.0) {
        float2 centre = uv - float2(0.5);
        float2 streak = spark_streak_vector(p.motion.zw * 0.045 * (0.6 + 0.9 * spark_hash(seed, 0.0)), seed, age);
        float len = length(streak);
        float2 dir = len > 0.0001 ? streak / len : float2(1.0, 0.0);
        float glow = 0.6 + 0.9 * spark_hash(seed, 1.0);
        float pad = size * (2.5 + 1.5 * glow) + 4.0 * blur;
        SparkForm form = spark_form(seed, len * 0.5, 1.0);
        float half_l = (len * 0.5 + pad + max(form.fork_len, form.fork2_len)) / 0.86;
        float half_w = (pad + (abs(form.bend_px) + abs(form.kink_px) + max(form.fork_lat, form.fork2_lat) + size) * 1.6) / 0.86;
        q.offset = dir * (centre.x * 2.0 * half_l - len * 0.5) + float2(-dir.y, dir.x) * (centre.y * 2.0 * half_w);
        q.shape = float4(len * 0.5, half_l, half_w, glow);
        q.needle = float4(size, age, seed, blur);
    }
    float2 xy = view.origin + (p.motion.xy + q.offset * p.shape.w) * view.scale;
    float2 ndc = xy / view.extent * float2(2,-2) + float2(-1,1);
    return {float4(ndc,0,1), uv, p.tint, q.shape, q.needle};
}
fragment float4 spark_fragment(ParticleVertex p [[stage_in]]) {
    return particle_light(p.uv, p.tint, p.shape, p.needle, false);
}
