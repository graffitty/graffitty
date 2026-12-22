#include <metal_stdlib>
using namespace metal;
// Compiled with the generated scene.h in front (see build_linear_quad_pipeline).
struct QuadFragmentInput {
  uint quad_id [[flat]];
  float4 position [[position]];
  float4 border_color [[flat]];
  float4 background_solid [[flat]];
  float4 background_color0 [[flat]];
  float4 background_color1 [[flat]];
};

static float3 to_linear(float3 c) {
  return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

static float3 to_srgb(float3 c) {
  return select(1.055 * pow(c, 1.0 / 2.4) - 0.055, c * 12.92, c <= 0.0031308);
}

// Signed distance to a rounded rectangle centred at the origin.
static float rounded_sdf(float2 p, float2 half_size, float radius) {
  float2 q = fabs(p) - half_size + radius;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
}

static float corner(float2 p, Corners_ScaledPixels r) {
  return p.x < 0.0 ? (p.y < 0.0 ? r.top_left : r.bottom_left)
                   : (p.y < 0.0 ? r.top_right : r.bottom_right);
}

// The Flat 2D canvas encodes premultiplied linear RGB before presentation.
// A rounded or stroked quad (a pane while it moves) keeps its corners and
// borders like the ordinary quad shader, blended in linear light.
fragment float4 linear_solid_fragment(QuadFragmentInput input [[stage_in]],
                                      constant Quad *quads [[buffer(QuadInputIndex_Quads)]],
                                      float4 dst [[color(0)]]) {
  Quad quad = quads[input.quad_id];
  float2 origin = float2(quad.bounds.origin.x, quad.bounds.origin.y);
  float2 half_size = float2(quad.bounds.size.width, quad.bounds.size.height) * 0.5;
  float2 p = input.position.xy - origin - half_size;
  float radius = min(corner(p, quad.corner_radii), min(half_size.x, half_size.y));
  float outer = saturate(0.5 - rounded_sdf(p, half_size, radius));
  Edges_ScaledPixels b = quad.border_widths;
  float inner = 1.0;
  if (b.top > 0.0 || b.right > 0.0 || b.bottom > 0.0 || b.left > 0.0) {
    float2 shift = float2(b.left - b.right, b.top - b.bottom) * 0.5;
    float2 inner_half = max(half_size - float2(b.left + b.right, b.top + b.bottom) * 0.5, 0.0);
    float inner_radius = max(radius - max(max(b.left, b.right), max(b.top, b.bottom)), 0.0);
    inner = saturate(0.5 - rounded_sdf(p - shift, inner_half, inner_radius));
  }
  float4 fill = input.background_solid;
  float4 stroke = input.border_color;
  float fill_alpha = fill.a * outer;
  float stroke_alpha = stroke.a * outer * (1.0 - inner);
  float3 linear = mix(to_linear(dst.rgb), to_linear(fill.rgb), fill_alpha);
  linear = mix(linear, to_linear(stroke.rgb), stroke_alpha);
  float alpha = dst.a + (1.0 - dst.a) * fill_alpha;
  alpha = alpha + (1.0 - alpha) * stroke_alpha;
  return float4(to_srgb(linear), alpha);
}

struct PathSpriteFragmentInput {
  float4 position [[position]];
  float2 texture_coords;
};

// Composite a linear-light path batch: the intermediate's sRGB view yields
// premultiplied linear RGB, blended over the drawable in linear light.
fragment float4 linear_path_sprite_fragment(PathSpriteFragmentInput input [[stage_in]],
                                            texture2d<float> intermediate [[texture(SpriteInputIndex_AtlasTexture)]],
                                            float4 dst [[color(0)]]) {
  constexpr sampler nearest(mag_filter::nearest, min_filter::nearest);
  float4 path = intermediate.sample(nearest, input.texture_coords);
  float3 linear = path.rgb + to_linear(dst.rgb) * (1.0 - path.a);
  return float4(to_srgb(linear), path.a + dst.a * (1.0 - path.a));
}

struct SurfaceFragmentInput {
  float4 position [[position]];
  float2 texture_position;
  uint surface_id [[flat]];
};

// Composite a filtered layer whose transparent capture holds LinearLight
// primitives (sRGB-encoded premultiplied linear RGB) over the drawable in
// linear light, avoiding the frame-0 session switch color shift.
fragment float4 linear_rgba_surface_fragment(SurfaceFragmentInput input [[stage_in]],
                                             texture2d<float> image [[texture(0)]],
                                             constant float &opacity [[buffer(0)]],
                                             constant SurfaceBounds *surfaces
                                             [[buffer(SurfaceInputIndex_Surfaces)]],
                                             float4 dst [[color(0)]]) {
  constexpr sampler linear_sampler(filter::linear, address::clamp_to_edge);
  SurfaceBounds surface = surfaces[input.surface_id];
  float2 half_size = float2(surface.clip.size.width, surface.clip.size.height) * 0.5;
  float2 p = input.position.xy - float2(surface.clip.origin.x, surface.clip.origin.y) - half_size;
  float radius = min(corner(p, surface.corner_radii), min(half_size.x, half_size.y));
  float cover = opacity * saturate(0.5 - rounded_sdf(p, half_size, radius));
  if (cover <= 0.0) {
    discard_fragment();
  }
  float4 sample = image.sample(linear_sampler, input.texture_position);
  if (sample.a <= 0.0 && all(sample.rgb <= 0.0)) {
    discard_fragment();
  }
  float alpha = sample.a * cover;
  float3 linear = to_linear(sample.rgb) * cover + to_linear(dst.rgb) * (1.0 - alpha);
  return float4(to_srgb(linear), alpha + dst.a * (1.0 - alpha));
}
