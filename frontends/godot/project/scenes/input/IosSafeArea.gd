extends RefCounted
## Apply UIKit's safe rectangle, reported in backing pixels, to a full-viewport control.
static func watch(surface: Control) -> void:
	var viewport := surface.get_viewport()
	var update := func():
		if is_instance_valid(surface) and surface.is_inside_tree():
			apply(surface, DisplayServer.get_display_safe_area())
	viewport.size_changed.connect(update)
	surface.tree_exiting.connect(func(): viewport.size_changed.disconnect(update), CONNECT_ONE_SHOT)
	update.call_deferred()


static func apply(surface: Control, pixels: Rect2i) -> void:
	var viewport := surface.get_viewport()
	var bounds := viewport.get_visible_rect()
	var safe := (viewport.get_final_transform().affine_inverse() * Rect2(pixels)).intersection(bounds)
	if not safe.has_area(): return
	surface.offset_left = safe.position.x - bounds.position.x
	surface.offset_top = safe.position.y - bounds.position.y
	surface.offset_right = safe.end.x - bounds.end.x
	surface.offset_bottom = safe.end.y - bounds.end.y
