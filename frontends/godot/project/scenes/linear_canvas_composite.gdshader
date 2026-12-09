shader_type canvas_item;
render_mode unshaded, blend_premul_alpha;
#include "res://scenes/linear_canvas_encode.gdshaderinc"
void fragment() {
 COLOR = linear_canvas_encode(texture(TEXTURE,UV));
}
