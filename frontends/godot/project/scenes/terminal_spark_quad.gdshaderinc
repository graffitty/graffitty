// Shared Flat canvas geometry, in particle-local pixels.
struct ParticleQuad {
 vec2 offset;
 vec4 shape;
 vec4 needle;
};
ParticleQuad particle_quad(vec2 uv, vec2 velocity, float size, float seed, float age, bool is_spark) {
 ParticleQuad form2;
 vec2 centre = uv - vec2(0.5);
 vec2 local;
 if (is_spark) {
  vec2 streak = spark_streak_vector(velocity * 0.045 * (0.6 + 0.9 * spark_hash(seed, 0.0)), seed, age);
  float len = length(streak);
  vec2 dir = len > 0.0001 ? streak / len : vec2(1.0, 0.0);
  float glow = 0.6 + 0.9 * spark_hash(seed, 1.0);
  float pad = size * (2.5 + 1.5 * glow);
  SparkForm form = spark_form(seed, len * 0.5, 1.0);
  float half_l = (len * 0.5 + pad + max(form.fork_len, form.fork2_len)) / 0.86;
  float half_w = (pad + (abs(form.bend_px) + abs(form.kink_px) + max(form.fork_lat, form.fork2_lat) + size) * 1.6) / 0.86;
  local = dir * (centre.x * 2.0 * half_l - len * 0.5) + vec2(-dir.y, dir.x) * (centre.y * 2.0 * half_w);
  form2.shape = vec4(len * 0.5, half_l, half_w, glow);
 } else {
  local = centre * size;
  form2.shape = vec4(0.0, 0.0, size, 0.0);
 }
 form2.needle = vec4(size, age, seed, 0.0);
 form2.offset = local;
 return form2;
}
