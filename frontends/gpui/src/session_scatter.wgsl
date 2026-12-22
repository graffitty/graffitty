// session_scatter.metal for wgpu: one flying piece of a session switch.
// See session_scatter::Vertex for the vertex layout.

struct Projection {
    // x_clip = lens.x * w + lens.y * eye.x; y likewise with zw
    lens: vec4<f32>,
    // near, far, linear-light snapshot (1) or display (0)
    range: vec4<f32>,
};

@group(0) @binding(0) var<uniform> projection: Projection;
@group(0) @binding(1) var ink: texture_2d<f32>;
@group(0) @binding(2) var ink_sampler: sampler;

struct Piece {
    @location(0) eye: vec3<f32>,
    @location(1) fade: f32,
    @location(2) uv: vec2<f32>,
    @location(3) chunked: f32,
    @location(4) volume_depth: f32,
    @location(5) bounds: vec4<f32>,
    @location(6) volume_point: vec3<f32>,
    @location(7) face: f32,
    @location(8) volume_ray: vec3<f32>,
};

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) fade: f32,
    @location(2) volume_depth: f32,
    @location(3) volume_point: vec3<f32>,
    @location(4) volume_ray: vec3<f32>,
    @location(5) @interpolate(flat) bounds: vec4<f32>,
    @location(6) @interpolate(flat) face: f32,
    @location(7) @interpolate(flat) chunked: f32,
    // View depth (-eye.z) for session_scatter_dof.wgsl.
    @location(8) view_depth: f32,
};

@vertex
fn piece_vertex(v: Piece) -> Out {
    let w = -v.eye.z;
    let near = projection.range.x;
    let far = projection.range.y;
    let lens = projection.lens;
    var out: Out;
    out.position = vec4<f32>(lens.x * w + lens.y * v.eye.x, lens.z * w + lens.w * v.eye.y,
                             (w - near) * far / (far - near), w);
    out.uv = v.uv;
    out.fade = v.fade;
    out.volume_depth = v.volume_depth;
    out.volume_point = v.volume_point;
    out.volume_ray = v.volume_ray;
    out.bounds = v.bounds;
    out.face = v.face;
    out.chunked = v.chunked;
    out.view_depth = w;
    return out;
}

// cell_shatter.gdshader sample_piece: never borrow a neighbouring run's ink.
// `at` and `bounds` are in texels.
fn sample_piece(at: vec2<f32>, bounds: vec4<f32>, chunked: bool) -> vec4<f32> {
    var uv = at;
    if (chunked) {
        if (any(uv < bounds.xy) || any(uv > bounds.xy + bounds.zw)) {
            return vec4<f32>(0.0);
        }
        let inset = min(vec2<f32>(0.5), bounds.zw * 0.49);
        uv = clamp(uv, bounds.xy + inset, bounds.xy + bounds.zw - inset);
    }
    let size = vec2<f32>(textureDimensions(ink));
    return textureSampleLevel(ink, ink_sampler, uv / size, 0.0);
}

fn face_normal(face: f32) -> vec3<f32> {
    if (face < 0.5) { return vec3<f32>(0.0, 0.0, -1.0); }
    if (face < 1.5) { return vec3<f32>(0.0, 0.0, 1.0); }
    if (face < 2.5) { return vec3<f32>(-1.0, 0.0, 0.0); }
    if (face < 3.5) { return vec3<f32>(1.0, 0.0, 0.0); }
    if (face < 4.5) { return vec3<f32>(0.0, -1.0, 0.0); }
    return vec3<f32>(0.0, 1.0, 0.0);
}

@fragment
fn piece_ink(input: Out) -> @location(0) vec4<f32> {
    return shade_piece(input);
}

// The depth-of-field variant also writes the nearest piece's view depth: the
// last fragment passing the depth test is the nearest.
struct InkDepth {
    @location(0) ink: vec4<f32>,
    @location(1) depth: f32,
};

@fragment
fn piece_ink_dof(input: Out) -> InkDepth {
    var out: InkDepth;
    out.ink = shade_piece(input);
    out.depth = input.view_depth;
    return out;
}

fn shade_piece(input: Out) -> vec4<f32> {
    if (input.fade <= 0.0001) { discard; }
    let chunked = input.chunked > 0.5;
    var color = sample_piece(input.uv, input.bounds, chunked);
    var shade = 1.0;
    if (input.volume_depth > 0.000001) {
        // One entry face per pixel of the convex prism: trace the stroke once.
        let face = face_normal(input.face);
        let ray = input.volume_ray;
        if (dot(ray, face) >= 0.0) { discard; }
        let safe_ray = select(vec3<f32>(-1.0), vec3<f32>(1.0), ray >= vec3<f32>(0.0)) * max(abs(ray), vec3<f32>(0.000001));
        let limits = select((select(vec3<f32>(0.0), vec3<f32>(1.0), ray > vec3<f32>(0.0)) - input.volume_point) / safe_ray, vec3<f32>(1e20), abs(ray) < vec3<f32>(0.000001));
        let distance = max(0.0, min(limits.x, min(limits.y, limits.z)));
        color = vec4<f32>(0.0);
        for (var i = 0; i <= 16; i++) {
            let at = input.volume_point + ray * distance * (f32(i) / 16.0);
            let candidate = sample_piece(input.bounds.xy + clamp(at.xy, vec2<f32>(0.0), vec2<f32>(1.0)) * input.bounds.zw, input.bounds, true);
            if (candidate.a > color.a) {
                color = candidate;
                shade = select(0.55, 1.0, i == 0 && abs(face.z) > 0.5);
            }
            if (color.a >= 0.9) { break; }
        }
    }
    let alpha = color.a * input.fade;
    if (alpha <= 0.0001) { discard; }
    // The capture is premultiplied. A linear-light snapshot stores
    // encode(L * a): scale its light, not its encoded value, which would
    // darken fading pieces by the power 2.4.
    return vec4<f32>(scaled_ink(color.rgb, shade * input.fade), alpha);
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    let c0 = max(c, vec3<f32>(0.0));
    return select(pow((c0 + 0.055) / 1.055, vec3<f32>(2.4)), c0 / 12.92, c0 <= vec3<f32>(0.04045));
}

fn encode(l: vec3<f32>) -> vec3<f32> {
    let l0 = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(l0, vec3<f32>(1.0 / 2.4)) - 0.055, l0 * 12.92, l0 <= vec3<f32>(0.0031308));
}

fn scaled_ink(rgb: vec3<f32>, k: f32) -> vec3<f32> {
    if (projection.range.z > 0.5) { return encode(decode(rgb) * k); }
    return rgb * k;
}
