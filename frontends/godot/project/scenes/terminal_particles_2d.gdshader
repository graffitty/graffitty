shader_type canvas_item;
render_mode unshaded, skip_vertex_transform;
#include "res://scenes/terminal_particle_light.gdshaderinc"
#include "res://scenes/terminal_spark_quad.gdshaderinc"
varying flat vec4 spark_shape;
varying flat vec4 spark_needle;
varying vec4 spark_tint;
void vertex() {
 bool is_spark = INSTANCE_CUSTOM.w > 0.0;
 float seed = floor(INSTANCE_CUSTOM.z * 4096.0 + 0.5) / 4096.0;
 float age = clamp(INSTANCE_CUSTOM.y, 0.0, 1.0);
 float size = max(INSTANCE_CUSTOM.x, 0.5);
 float unit = max(length(MODEL_MATRIX[0].xy), 0.000001);
 vec2 velocity = MODEL_MATRIX[0].xy / unit * INSTANCE_CUSTOM.w;
 ParticleQuad quad = particle_quad(UV, velocity, size, seed, age, is_spark);
 VERTEX = MODEL_MATRIX[3].xy + quad.offset * unit;
 spark_shape = quad.shape;
 spark_needle = quad.needle;
 spark_tint = COLOR;
}
void fragment() {
 // The Flat 2D canvas uses HDR. Compatibility draws its canvas in sRGB.
#if CURRENT_RENDERER == RENDERER_COMPATIBILITY
 const bool output_srgb = true;
#else
 const bool output_srgb = false;
#endif
 vec4 light = particle_light(UV, spark_tint, spark_shape, spark_needle, output_srgb);
 COLOR = vec4(light.rgb / max(light.a, 0.00001), light.a);
}
