extends "res://tests/unit/test_case.gd"
## A Cmd+B or fit capture renders the pixels the window draws, no more: at
## twice them, the hold drew it back 2:1 and softened every glyph and border
## edge (DockVisibilityTransition.drawn_pixels()). Tiny viewports, no tree.

const Transition := preload("res://scenes/DockVisibilityTransition.gd")


func viewport(pixels: Vector2i, canvas := Vector2i.ZERO) -> SubViewport:
	var shown := SubViewport.new()
	shown.disable_3d = true
	shown.size = pixels
	if canvas != Vector2i.ZERO:
		shown.size_2d_override = canvas
		shown.size_2d_override_stretch = true
	return shown


func test_a_capture_has_the_pixels_drawn() -> void:
	var cases := [
		# [pixels drawn, canvas size (none: 1x), why]
		[Vector2i(30, 14), Vector2i.ZERO, "1x"],
		[Vector2i(30, 14), Vector2i(15, 7), "a 2x (high DPI) stretch"],
		[Vector2i(45, 21), Vector2i(15, 7), "a 3x stretch"],
		[Vector2i(15, 7), Vector2i(22, 10), "a fractional canvas_items stretch below 1x"],
		[Vector2i(31, 14), Vector2i(15, 7), "an odd width, not a whole multiple"],
	]
	for case in cases:
		var shown := viewport(case[0], case[1])
		var drawn := Transition.drawn_pixels(shown)
		expect(drawn == case[0], "%s: the capture is %s, the viewport draws %s" % [case[2], drawn, case[0]])
		shown.free()


func test_a_resized_window_captures_its_new_pixels() -> void:
	var shown := viewport(Vector2i(30, 14), Vector2i(15, 7))
	expect(Transition.drawn_pixels(shown) == Vector2i(30, 14), "before the resize")
	shown.size = Vector2i(40, 20)
	shown.size_2d_override = Vector2i(20, 10)
	expect(Transition.drawn_pixels(shown) == Vector2i(40, 20), "after it: %s" % Transition.drawn_pixels(shown))
	shown.free()
