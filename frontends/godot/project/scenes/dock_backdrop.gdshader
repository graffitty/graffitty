shader_type canvas_item;
// The dock slide's backdrop: Flat 2D's world background alone, encoded as the
// world composite encodes it. It replaces the live workspace under it, so a
// dock gap shows exactly what it shows at rest.
render_mode unshaded, blend_disabled;
#include "res://scenes/linear_canvas_encode.gdshaderinc"
void fragment() {
 COLOR = linear_canvas_encode(texture(TEXTURE,UV));
}
