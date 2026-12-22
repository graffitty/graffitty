struct Varying {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
    @location(1) coords: vec4f,
    @location(2) pitch: f32,
}
@vertex fn strokes(@builtin(vertex_index) id: u32,
    @location(0) ab: vec4f, @location(1) cd: vec4f, @location(2) color: vec4f,
    @location(3) style: vec4f, @location(4) arc: vec4f) -> Varying {
    var t = f32(id / 2u);
    let zoom = camera.scale.x;
    let unit = max(1.0,zoom);
    let side = (f32(id & 1u)*2.0-1.0) * (2.0*unit+1.0);
    var pos: vec2f;
    var normal: vec2f;
    var d: f32;
    if style.w < 0.0 {
        pos = mix(ab.xy,cd.zw,t);
        normal = mix(arc.xy,arc.zw,t);
        d = -style.w*t;
    } else {
        t /= 30.0;
        let a = mix(ab.xy, ab.zw, t);
        let b = mix(ab.zw, cd.xy, t);
        let c = mix(cd.xy, cd.zw, t);
        let p = mix(a,b,t);
        let q = mix(b,c,t);
        let v = select(q-p,cd.zw-ab.xy,length(q-p)<0.00001);
        pos = mix(p,q,t);
        normal = vec2f(-v.y,v.x)/max(length(v),0.00001);
        let s = t*5.0;
        let distances = array<f32,6>(0.0, arc.x, arc.y, arc.z, arc.w, style.w);
        let i = min(u32(s),4u);
        d = mix(distances[i],distances[i+1u],s-f32(i));
    }
    let screen = (pos-camera.view.xy)*zoom + normal*side;
    let stride = exp2(max(0.0,ceil(log2(0.5/zoom))));
    var o: Varying;
    o.pos = vec4f(screen/camera.view.zw*vec2f(2,-2)+vec2f(-1,1),0,1);
    o.color = color;
    o.coords = vec4f(side,(style.z+d)/stride,style.x*unit,style.y);
    o.pitch = zoom*stride;
    return o;
}

@fragment fn ink(in: Varying) -> @location(0) vec4f {
    let unit = max(1.0,camera.scale.x);
    let x = abs(in.coords.x);
    let y = in.coords.y;
    var edge = x-in.coords.z*0.5;
    var rgb = in.color.rgb;
    var outer = x-2.0*unit;
    if in.coords.w > 1.5 {
        outer = length(vec2f(x,((y+3.5)%7.0-3.5)*in.pitch))-in.coords.z*0.65;
    } else {
        if in.coords.w > 0.5 { edge = max(edge,(abs((y+3.0)%16.0-8.0)-5.0)*in.pitch); }
        rgb = mix(rgb,vec3f(0.08,0.13,0.16),smoothstep(-0.6,0.6,edge));
    }
    let alpha = in.color.a*(1.0-smoothstep(-0.6,0.6,outer))*covered(in.pos.xy);
    return vec4f(rgb*alpha,alpha);
}
