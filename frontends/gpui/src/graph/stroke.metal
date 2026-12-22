#include <metal_stdlib>
using namespace metal;
struct Varying { float4 pos [[position]]; float4 color, coords; float zoom; };
struct Stroke { float4 ab,cd,color,style,arc; };
struct Camera { float4 view,scale; };
// [panes, alpha kept under them], then their device-pixel [x0, y0, x1, y1]
// on this layer (`stroke.rs` `Cover`).
struct Cover { float4 info; float4 rects[128]; };

vertex Varying strokes(uint id [[vertex_id]], uint instance [[instance_id]],
    device const Stroke *data [[buffer(0)]], constant Camera &camera [[buffer(1)]]) {
    Stroke r = data[instance];
    float t = float(id/2);
    float zoom = camera.scale.x, unit = max(1.0f,zoom);
    float side = (float(id&1)*2.0-1.0)*(2.0*unit+1.0);
    float2 pos, normal;
    float d;
    if (r.style.w < 0.0) {
        pos = mix(r.ab.xy,r.cd.zw,t);
        normal = mix(r.arc.xy,r.arc.zw,t);
        d = -r.style.w*t;
    } else {
        t /= 30.0;
        float2 a = mix(r.ab.xy,r.ab.zw,t), b = mix(r.ab.zw,r.cd.xy,t), c = mix(r.cd.xy,r.cd.zw,t);
        float2 p = mix(a,b,t), q = mix(b,c,t);
        float2 v = length(q-p)<0.00001 ? r.cd.zw-r.ab.xy : q-p;
        pos = mix(p,q,t);
        normal = float2(-v.y,v.x)/max(length(v),0.00001f);
        float s = t*5.0;
        float distances[] = {0.0f,r.arc.x,r.arc.y,r.arc.z,r.arc.w,r.style.w};
        uint i = min(uint(s),4u);
        d = mix(distances[i],distances[i+1],s-float(i));
    }
    float2 screen = (pos-camera.view.xy)*zoom + normal*side;
    float stride = exp2(max(0.0f,ceil(log2(0.5f/zoom))));
    return {float4(screen/camera.view.zw*float2(2,-2)+float2(-1,1),0,1),r.color,
        float4(side,(r.style.z+d)/stride,r.style.x*unit,r.style.y),zoom*stride};
}

fragment float4 ink(Varying in [[stage_in]], constant Cover &cover [[buffer(0)]]) {
    float unit = max(in.zoom,1.0f), x = abs(in.coords.x), y = in.coords.y;
    float edge = x-in.coords.z*0.5, outer = x-2.0*unit;
    float3 rgb = in.color.rgb;
    if (in.coords.w > 1.5) {
        outer = length(float2(x,(fmod(y+3.5f,7.0f)-3.5f)*in.zoom))-in.coords.z*0.65;
    } else {
        if (in.coords.w > 0.5) edge = max(edge,(abs(fmod(y+3.0f,16.0f)-8.0f)-5.0f)*in.zoom);
        rgb = mix(rgb,float3(0.08,0.13,0.16),smoothstep(-0.6f,0.6f,edge));
    }
    float alpha = in.color.a*(1.0-smoothstep(-0.6f,0.6f,outer));
    // A tab layer's panes fade over its graph: under them a wire keeps the
    // share it shows when the layer fades as one image.
    uint n = min(uint(cover.info.x),128u);
    for (uint i = 0; i < n; i++) {
        float4 r = cover.rects[i];
        if (all(in.pos.xy >= r.xy) && all(in.pos.xy < r.zw)) { alpha *= cover.info.y; break; }
    }
    return float4(rgb*alpha,alpha);
}
