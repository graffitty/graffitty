// Lightning adapted from Kitty’s custom cursor trail, copyright 2026 Kovid Goyal, GPLv3.
float
hash11(float p) {
    p = fract(p * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

float
segDist(vec2 p, vec2 a, vec2 b) {
    vec2 ab = b - a;
    float t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-7), 0.0, 1.0);
    return length(p - (a + ab * t));
}

// A point on the piecewise-linear bolt.  Endpoints stay fixed; interior nodes
// are displaced perpendicular to the travel direction.
vec2
boltPoint(vec2 a, vec2 b, float t, float seed, float jaggedness) {
    vec2 delta = b - a;
    float boltLength = length(delta);
    vec2 perp = vec2(-delta.y, delta.x) / max(boltLength, 1e-5);
    float node = floor(t * float(12) + 0.5);
    float rnd = hash11(node * 17.17 + seed) * 2.0 - 1.0;
    float fade = sin(3.14159265 * t);
    return mix(a, b, t) + perp * rnd * boltLength * jaggedness * fade;
}

// Minimum distance from p to the main bolt's piecewise-linear path.
float
mainBoltDist(vec2 p, vec2 a, vec2 b, float seed, float jaggedness) {
    float minD = 1e5;
    vec2 prev = a;
    
    for (int i = 1; i <= 12; i++) {
        float t = float(i) / float(12);
        vec2 cur = boltPoint(a, b, t, seed, jaggedness);
        minD = min(minD, segDist(p, prev, cur));
        prev = cur;
    }
    return minD;
}

// Three small forks growing out of alternating points on the main bolt.
float
forkDist(vec2 p, vec2 a, vec2 b, float seed, float jaggedness) {
    float minD = 1e5;
    vec2 delta = b - a;
    float boltLength = length(delta);
    vec2 perp = vec2(-delta.y, delta.x) / max(boltLength, 1e-5);
    vec2 dir = delta / max(boltLength, 1e-5);

    
    for (int i = 0; i < 3; i++) {
        float fi = float(i);
        float t = 0.28 + fi * 0.22;
        vec2 root = boltPoint(a, b, t, seed, jaggedness);
        float side = mix(-1.0, 1.0, step(0.5, hash11(seed + fi * 41.0)));
        float reach = boltLength * (0.055 + 0.035 * hash11(seed + fi * 53.0));
        vec2 along = dir * reach * (hash11(seed + fi * 67.0) - 0.35);
        vec2 tip = root + perp * side * reach + along;
        vec2 elbow = mix(root, tip, 0.52) - perp * side * reach * (0.12 + 0.18 * hash11(seed + fi * 79.0));
        minD = min(minD, segDist(p, root, elbow));
        minD = min(minD, segDist(p, elbow, tip));
    }
    return minD;
}

// Premultiplied linear color for a fragment in the terminal's y-up pixel space.
vec4 lightning_ink(vec2 px, vec2 prevCenter, vec2 curCenter, float seed, float age,
        float jaggedness, float core_width, float glow_width, vec3 core_color, vec3 glow_color) {
    float mainD = mainBoltDist(px, prevCenter, curCenter, seed, jaggedness);
    float forkD = forkDist(px, prevCenter, curCenter, seed, jaggedness);

    float pixel = max(fwidth(mainD), 0.65);
    float core = 1.0 - smoothstep(core_width, core_width + pixel, mainD);
    float forkCore = 1.0 - smoothstep(core_width * 0.72, core_width * 0.72 + pixel, forkD);
    float glow = exp(-mainD * mainD / (glow_width * glow_width));
    float forkGlow = exp(-forkD * forkD / (glow_width * glow_width * 0.55));

    // Flash hard, then rapidly lose the core, leaving only glow.
    float flash = 1.0 - smoothstep(0.0, 1.0, age);
    flash *= flash;
    float flicker = 0.82 + 0.18 * sin(age * 95.0 + seed);
    float glowAmt = max(glow, forkGlow * 0.55) * flash * flicker * 0.72;
    float coreAmt = max(core, forkCore * 0.82) * flash * flicker;

    vec3 rgb = mix(vec3(0.0), glow_color, clamp(glowAmt, 0.0, 1.0));
    rgb = mix(rgb, core_color, clamp(coreAmt, 0.0, 1.0));

    return vec4(rgb, coreAmt + glowAmt * (1.0 - coreAmt));
}
