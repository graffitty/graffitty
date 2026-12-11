// Encodes Flat 2D's premultiplied linear HDR canvas for the window. Shared by
// the world composite and the dock slide's backdrop, so both match exactly.
vec3 linear_to_srgb(vec3 c) {
 return mix(1.055 * pow(max(c,vec3(0.0)),vec3(1.0/2.4)) - 0.055,12.92*c,lessThanEqual(c,vec3(0.0031308)));
}

vec4 linear_canvas_encode(vec4 ink) {
#if CURRENT_RENDERER == RENDERER_COMPATIBILITY
 // Compatibility draws 2D in sRGB even into an HDR (use_hdr_2d) viewport.
 return ink;
#else
 // Match the existing 3D tonemapper, which encodes premultiplied RGB.
 return vec4(linear_to_srgb(ink.rgb),ink.a);
#endif
}
