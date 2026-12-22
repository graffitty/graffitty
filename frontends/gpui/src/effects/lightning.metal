struct Lightning {
    float4 centers;
    float2 cursor;
    float seed, age;
    float4 shape, live_rect, core, glow;
};
struct BoltView { float2 origin, scale, extent; };
struct BoltVertex { float4 position [[position]]; float2 local; };

vertex BoltVertex bolt_vertex(uint id [[vertex_id]], constant Lightning& bolt [[buffer(0)]],
                              constant BoltView& view [[buffer(1)]]) {
    float2 a = bolt.centers.xy, b = bolt.centers.zw;
    float margin = distance(a,b) * (bolt.shape.x + 0.1) + bolt.shape.z * 4.0 + 4.0;
    float2 pad = bolt.cursor * 0.5 + margin;
    float2 p = mix(min(a,b)-pad, max(a,b)+pad, float2(id & 1, id >> 1));
    float2 ndc = (view.origin + p * view.scale) / view.extent * float2(2,-2) + float2(-1,1);
    return {float4(ndc,0,1), p};
}

fragment float4 bolt_fragment(BoltVertex in [[stage_in]], constant Lightning& bolt [[buffer(0)]]) {
    // Match the live-caret mask before evaluating the bolt edge derivatives.
    if (all(abs(in.local - bolt.live_rect.xy) <= bolt.live_rect.zw * 0.5)) return float4(0);
    float2 flip = float2(1,-1);
    float4 light = lightning_ink(in.local * flip, bolt.centers.xy * flip, bolt.centers.zw * flip,
        bolt.seed, bolt.age, bolt.shape.x, bolt.shape.y, bolt.shape.z,
        srgb2linear(bolt.core.rgb), srgb2linear(bolt.glow.rgb));
    bool target = all(abs(in.local - bolt.centers.zw) <= bolt.cursor * 0.5);
    return target ? float4(0) : light;
}
