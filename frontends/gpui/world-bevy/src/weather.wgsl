// Snowy Hill snow and rain weather overlay.
//
// Snow mirrors `../snowy-hill-world/world/SnowWeather.gd`, `Weather.gd`,
// and `snow.gdshader`:
// - World-anchored particles (`local_coords = false`) wrapped smoothly into the
//   horizon-aligned 36x18x36 m volume 18 m ahead of the camera so camera yaw,
//   pitch, and translation flights produce true 3D perspective parallax.
// - Each flake keeps the volume of the 1/30 s emitter step it spawned in
//   (`EmitterHistory`), so a flying camera leaves older flakes behind.
// - Divergence-free spatially coherent 3D eddy turbulence (`div = 0`) matching
//   `Weather.gd`'s turbulent drift over a 12 s lifetime.
// - Thin-lens circle-of-confusion blur (`0.408248 = 1/sqrt(6)`), energy conservation
//   (`lit^2 / effective^2`), focal-plane cutoff (`depth / focus_distance`), low-energy
//   culling (`blur_px > 11 * lit`), and 4-slice prefiltered mipmapped crystal sampling.
// Rain mirrors `Weather.gd::KINDS["rain"]`.

struct Uniforms {
    // [width, height, time, opacity]
    viewport: vec4<f32>,
    // [r, g, b, mode] (0.0 = rain, 1.0 = snow)
    color_mode: vec4<f32>,
    // [lifetime, vel_min, vel_max, gravity]
    motion: vec4<f32>,
    // [scale_min, scale_max, stretch, spread_rad]
    shape: vec4<f32>,
    // [box_x, box_y, box_z, angular_vel_rad]
    volume: vec4<f32>,
    // [min_flake_px, max_flake_px, turbulence_strength, turbulence_scale]
    detail: vec4<f32>,
    // [eye_x, eye_y, eye_z, proj_y]
    cam_eye_proj: vec4<f32>,
    // [right_x, right_y, right_z, offset_y]
    cam_right_off: vec4<f32>,
    // [up_x, up_y, up_z, offset_z]
    cam_up_off: vec4<f32>,
    // [fwd_x, fwd_y, fwd_z, 0.0]
    cam_fwd: vec4<f32>,
    // [focus_distance, blur_radius, dof_enabled (0/1), particle_count]
    lens: vec4<f32>,
    // [crystal_count, srgb_target (0/1), snow_scale, exposure]
    atlas: vec4<f32>,
    // [step, time into newest step, newest slot, 0] (`EmitterHistory::meta`)
    emitter: vec4<f32>,
    // Emitter step ring: [centre_x, centre_y, centre_z, heading]
    history: array<vec4<f32>, 512>,
}

const EMITTER_HISTORY: u32 = 512u;

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var crystals: texture_2d_array<f32>;
@group(0) @binding(2) var crystal_sampler: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Snow: [radius_px, blur_px, support_px, energy]; Rain: [half_w, 0, half_h, energy]
    @location(1) optics: vec4<f32>,
    // [alpha_factor, angle, crystal_layer, mode]
    @location(2) params: vec4<f32>,
}

fn hash_u32(seed: u32) -> u32 {
    let x = seed * 747796405u + 2891336453u;
    let shift = (x >> 28u) + 4u;
    let word = ((x >> shift) ^ x) * 277803737u;
    return (word >> 22u) ^ word;
}

fn rand01(id: u32, channel: u32) -> f32 {
    let h = hash_u32(id * 1664525u + channel * 1013904223u + 374761393u);
    return f32(h & 0x00ffffffu) * (1.0 / 16777216.0);
}

fn wrap_sym(v: f32, span: f32) -> f32 {
    return fract(v / span + 0.5) * span - 0.5 * span;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let safe = max(c, vec3<f32>(0.0));
    let lo = safe * 12.92;
    let hi = 1.055 * pow(safe, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, safe <= vec3<f32>(0.0031308));
}

fn culled_vertex() -> VertexOut {
    var out: VertexOut;
    out.clip = vec4<f32>(2.0, 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(0.0, 0.0);
    out.optics = vec4<f32>(0.0);
    out.params = vec4<f32>(0.0);
    return out;
}

// Divergence-free, periodic 3D eddy displacement (`div(eddy) == 0`) over the
// `(box_x, box_y, box_z)` volume scaled by `turbulence_scale` (`Weather.gd:139`)
// so neighboring flakes drift in coherent gusts without clumping or seams.
fn snow_eddy(
    p: vec3<f32>,
    box_size: vec3<f32>,
    time: f32,
    strength: f32,
    turb_scale: f32,
    t: f32,
) -> vec3<f32> {
    let env = smoothstep(0.0, 1.5, t);
    let tau = 6.2831853;
    let sf = max(turb_scale, 0.1) * 0.5;
    let k_lo = vec3<f32>(3.0 * tau / box_size.x, 2.0 * tau / box_size.y, 3.0 * tau / box_size.z) * sf;
    let k_hi = vec3<f32>(7.0 * tau / box_size.x, 5.0 * tau / box_size.y, 7.0 * tau / box_size.z) * sf;
    let p_lo = p * k_lo;
    let p_hi = p * k_hi;
    let ex = (sin(p_lo.y + p_lo.z + time * 0.5) * 0.65
        + cos(p_hi.y - p_hi.z + time * 0.85) * 0.35) * strength * 1.35 * env;
    let ey = (sin(p_lo.z - p_lo.x + time * 0.45) * 0.65
        + sin(p_hi.x + p_hi.z - time * 0.7) * 0.35) * strength * 0.45 * env;
    let ez = (cos(p_lo.x - p_lo.y + time * 0.5) * 0.65
        + sin(p_hi.x + p_hi.y + time * 0.8) * 0.35) * strength * 1.35 * env;
    return vec3<f32>(ex, ey, ez);
}

// Pose of the emitter step in which a flake of age `t` spawned, in O(1)
// (`EmitterHistory::pose_at`).
fn emitter_at(t: f32) -> vec4<f32> {
    let back = clamp(ceil((t - u.emitter.y) / u.emitter.x), 0.0, f32(EMITTER_HISTORY - 1u));
    let newest = u32(u.emitter.z + 0.5);
    return u.history[(newest + EMITTER_HISTORY - u32(back)) % EMITTER_HISTORY];
}

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) flake_id_f: f32,
) -> VertexOut {
    let id = u32(flake_id_f + 0.5);
    let is_snow = u.color_mode.w > 0.5;
    let w = max(u.viewport.x, 1.0);
    let h = max(u.viewport.y, 1.0);
    let aspect = w / h;
    let time = u.viewport.z;

    let r0 = rand01(id, 0u);
    let r1 = rand01(id, 1u);
    let r2 = rand01(id, 2u);
    let r3 = rand01(id, 3u);
    let r4 = rand01(id, 4u);
    let r5 = rand01(id, 5u);
    let r6 = rand01(id, 6u);

    let eye = u.cam_eye_proj.xyz;
    let proj_y = u.cam_eye_proj.w;
    let cam_right = u.cam_right_off.xyz;
    let cam_up = u.cam_up_off.xyz;
    let offset_z = u.cam_up_off.w;
    let cam_fwd = u.cam_fwd.xyz;

    let lifetime = max(u.motion.x, 0.05);
    let vel = mix(u.motion.y, u.motion.z, r1);
    let gravity = u.motion.w;
    let age = fract(time / lifetime + r0);
    let t = age * lifetime;

    // The level box this flake spawned in (`SnowWeather.gd:29-32`). At rest
    // every step holds the current box.
    let emitter = emitter_at(t);
    let ahead_xz = vec2<f32>(cos(emitter.w), sin(emitter.w));
    let horiz_right_xz = vec2<f32>(-ahead_xz.y, ahead_xz.x);
    let box_center_xz = emitter.xz;
    let box_center_y = emitter.y;

    let box_x = u.volume.x;
    let box_y = u.volume.y;
    let box_z = u.volume.z;

    let base_x = r3 * box_x;
    let base_y = r4 * box_y;
    let base_z = r2 * box_z;

    let azimuth = r5 * 6.2831853;
    let spread = r6 * u.shape.w;
    let vx0 = sin(spread) * cos(azimuth) * vel;
    let vy0 = -cos(spread) * vel;
    let vz0 = sin(spread) * sin(azimuth) * vel;

    // World-anchored spawn height inside the spawn box, `box_center_y ± box_y/2`
    // (`SnowWeather.gd:32`, `Weather.gd:185`), falling continuously over `lifetime`
    // without artificial Y-wrap dilution.
    let spawn_y = box_center_y + wrap_sym(base_y - box_center_y, box_y);

    // Weather.gd applies gravity without drag. A flake keeps falling below
    // the volume until its lifetime expires, even as the camera moves.
    var p_world = vec3<f32>(
        base_x + vx0 * t,
        spawn_y + vy0 * t + 0.5 * gravity * t * t,
        base_z + vz0 * t,
    );
    if (is_snow) {
        p_world += snow_eddy(p_world, vec3<f32>(box_x, box_y, box_z), time, u.detail.z, u.detail.w, t);
    }
    let d_xz = p_world.xz - box_center_xz;
    let local_x = wrap_sym(dot(d_xz, horiz_right_xz), box_x);
    let local_z = wrap_sym(dot(d_xz, ahead_xz), box_z);
    let rel_xz = box_center_xz - eye.xz + horiz_right_xz * local_x + ahead_xz * local_z;
    let rel_y = p_world.y - eye.y;
    let world_vel = vec3<f32>(vx0, vy0 + gravity * t, vz0);

    // World-space offset from camera eye (`local_coords = false`).
    let rel_cam = vec3<f32>(rel_xz.x, rel_y, rel_xz.y);
    let cam_x = dot(rel_cam, cam_right);
    let cam_y = dot(rel_cam, cam_up);
    let depth = dot(rel_cam, cam_fwd);
    if (depth <= 0.05) {
        return culled_vertex();
    }

    let proj_x = proj_y / aspect;
    let ndc = vec2<f32>((cam_x * proj_x) / depth, (cam_y * proj_y) / depth);

    let world_per_pixel = (2.0 * depth) / (proj_y * h);
    let world_scale = mix(u.shape.x, u.shape.y, rand01(id, 9u));

    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let corner = corners[vertex_index];

    if (is_snow) {
        let dof_enabled = u.lens.z > 0.5;
        let focus_distance = max(u.lens.x, 0.05);
        let blur_radius = max(u.lens.y, 0.0);

        // Exact `snow.gdshader:31-55`.
        let true_px = (world_scale / world_per_pixel) * 0.5;
        var radius_px = max(true_px, u.detail.x * 0.5);
        if (!dof_enabled) {
            radius_px = min(radius_px, u.detail.y * 0.5);
        }
        let blur_px = select(
            0.0,
            abs(1.0 - focus_distance / depth) * blur_radius * 0.408248,
            dof_enabled,
        );
        let effective = max(radius_px, blur_px * 0.25);
        let lit = min(true_px, radius_px);
        let energy = (lit * lit) / max(effective * effective, 1e-8);
        let ratio = blur_px / max(effective, 1e-6);
        let upper = select(select(4.0, 1.0, ratio < 1.0), 0.25, ratio < 0.25);
        let extent = select(1.25 + 3.0 * upper, 1.25 * 1.41421356, ratio == 0.0);
        let support_px = min(effective * extent + 2.0, 600.0);

        var life_alpha = smoothstep(0.0, 0.08, age) * (1.0 - smoothstep(0.75, 1.0, age));
        life_alpha *= smoothstep(0.05, 0.3, depth);
        life_alpha *= 1.0 - smoothstep(1.0, 1.05, depth / focus_distance);

        if (life_alpha <= 0.0 || blur_px > 11.0 * lit || support_px <= 0.0) {
            return culled_vertex();
        }

        let offset_ndc = corner * support_px * vec2<f32>(2.0 / w, 2.0 / h);
        let margin_x = support_px * (2.0 / w);
        let margin_y = support_px * (2.0 / h);
        if (abs(ndc.x) > 1.0 + margin_x || abs(ndc.y) > 1.0 + margin_y) {
            return culled_vertex();
        }

        let init_angle = (rand01(id, 7u) - 0.5) * 6.2831853;
        let spin_speed = (rand01(id, 8u) - 0.5) * 2.0 * u.volume.w;
        let angle = init_angle + spin_speed * t;
        let crystal_count = max(u.atlas.x, 1.0);
        let crystal_idx = min(floor(rand01(id, 10u) * crystal_count), crystal_count - 1.0);
        let crystal_layer = crystal_idx * 4.0;

        var out: VertexOut;
        out.clip = vec4<f32>(ndc + offset_ndc, 0.0, 1.0);
        out.uv = corner;
        out.optics = vec4<f32>(radius_px, blur_px, support_px, energy);
        out.params = vec4<f32>(u.viewport.w * life_alpha, angle, crystal_layer, 1.0);
        return out;
    } else {
        let z_max = offset_z + box_z * 0.5;
        let true_w = (world_scale / world_per_pixel) * 0.5;
        let half_w = clamp(true_w, u.detail.x * 0.5, u.detail.y * 0.5);
        let half_h = clamp(true_w * u.shape.z, 2.5, 48.0);
        let energy = clamp(true_w / max(half_w, 0.001), 0.35, 1.0);
        let depth_fade = smoothstep(0.05, 0.3, depth)
            * (1.0 - smoothstep(z_max - 1.5, z_max, depth));
        let life_fade = smoothstep(0.0, 0.05, age) * (1.0 - smoothstep(0.85, 1.0, age));
        let alpha = clamp(u.viewport.w * energy * depth_fade * life_fade, 0.0, 1.0);
        if (alpha <= 0.001) {
            return culled_vertex();
        }

        let v_cam_x = dot(world_vel, cam_right);
        let v_cam_y = dot(world_vel, cam_up);
        let angle = atan2(v_cam_x, max(-v_cam_y, 0.001));
        let c = cos(angle);
        let s = sin(angle);
        let local_px = corner * vec2<f32>(half_w, half_h);
        let rot_px = vec2<f32>(
            local_px.x * c - local_px.y * s,
            local_px.x * s + local_px.y * c,
        );
        let offset_ndc = rot_px * vec2<f32>(2.0 / w, 2.0 / h);

        var out: VertexOut;
        out.clip = vec4<f32>(ndc + offset_ndc, 0.0, 1.0);
        out.uv = corner;
        out.optics = vec4<f32>(half_w, 0.0, half_h, energy);
        out.params = vec4<f32>(alpha, angle, 0.0, 0.0);
        return out;
    }
}

fn sample_crystal_slice(q: vec2<f32>, radius: f32, layer: i32, blur: f32) -> vec4<f32> {
    let extent = radius * (1.25 + 3.0 * blur);
    let uv = q / (2.0 * extent) + vec2<f32>(0.5, 0.5);
    if (uv.x <= 0.0 || uv.y <= 0.0 || uv.x >= 1.0 || uv.y >= 1.0) {
        return vec4<f32>(0.0);
    }
    // Choose detail from the flake's displayed diameter. Using the smaller
    // motion buffer here would blur the crystal again as the camera moves.
    let lod = max(0.0, log2(64.0 * u.atlas.z / max(2.0 * extent, 0.01)));
    return textureSampleLevel(crystals, crystal_sampler, uv, layer, lod);
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    let is_snow = input.params.w > 0.5;
    if (is_snow) {
        let radius_px = input.optics.x;
        let blur_px = input.optics.y;
        let support_px = input.optics.z;
        let energy = input.optics.w;
        let alpha_factor = input.params.x;
        let angle = input.params.y;
        let base_layer = i32(round(input.params.z));

        // Exact `snow.gdshader:68-86`.
        let q_raw = input.uv * support_px;
        let c = cos(angle);
        let s = sin(angle);
        let q = vec2<f32>(c * q_raw.x - s * q_raw.y, s * q_raw.x + c * q_raw.y);

        let effective = max(radius_px, blur_px * 0.25);
        let ratio = blur_px / max(effective, 1e-6);
        let lo = select(select(1.0, 0.25, ratio < 1.0), 0.0, ratio < 0.25);
        let hi = select(select(4.0, 1.0, ratio < 1.0), 0.25, ratio < 0.25);
        let idx = select(select(2i, 1i, ratio < 1.0), 0i, ratio < 0.25);

        var crystal: vec4<f32>;
        if (ratio <= 0.0) {
            crystal = sample_crystal_slice(q, effective, base_layer, 0.0);
        } else if (ratio >= 4.0) {
            crystal = sample_crystal_slice(q, effective, base_layer + 3i, 4.0);
        } else {
            let a = sample_crystal_slice(q, effective, base_layer + idx, lo);
            let b = sample_crystal_slice(q, effective, base_layer + idx + 1i, hi);
            crystal = mix(a, b, smoothstep(lo, hi, ratio));
        }

        crystal = crystal * energy;
        let out_alpha = clamp(crystal.a * alpha_factor, 0.0, 1.0);
        if (out_alpha <= 0.00001) {
            discard;
        }
        // Godot's linear tone mapper scales the unshaded flake by the
        // world's exposure, like the scenery it blends over.
        let albedo_lin = clamp(
            crystal.rgb / max(crystal.a, 0.00001),
            vec3<f32>(0.0),
            vec3<f32>(1.0),
        ) * u.atlas.w;
        let srgb_target = u.atlas.y > 0.5;
        let rgb = select(linear_to_srgb(albedo_lin), albedo_lin, srgb_target);
        return vec4<f32>(rgb * out_alpha, out_alpha);
    } else {
        let ax = abs(input.uv.x);
        let ay = abs(input.uv.y);
        if (ax >= 1.0 || ay >= 1.0) {
            discard;
        }
        let across = 1.0 - smoothstep(0.15, 1.0, ax);
        // Bottom (-1.0) leads the raindrop; top (+1.0) trails off.
        let along = smoothstep(-1.0, -0.55, input.uv.y)
            * (1.0 - smoothstep(-0.2, 1.0, input.uv.y));
        let alpha = clamp(across * along * input.params.x, 0.0, 1.0);
        if (alpha <= 0.001) {
            discard;
        }
        // `color_mode` is linear; expose it, then encode for the target.
        let rain_lin = u.color_mode.rgb * u.atlas.w;
        let rgb = select(linear_to_srgb(rain_lin), rain_lin, u.atlas.y > 0.5);
        return vec4<f32>(rgb * alpha, alpha);
    }
}
