extends Button
## One movable pill with two tap targets. FloatingButtons owns the gesture,
## so holding/dragging never fires a size change on release.
signal stepped(direction: int)
const Face := preload("res://scenes/input/TouchFace.gd")
var direction := 1
var pressed_half: Variant = null
var _pressed := false


func _init() -> void:
	name = "TextSizeButton"
	custom_minimum_size = Vector2(104, 52)
	tooltip_text = "Text size · hold to move"
	# Only the pressed half shows a circular purple fill; the capsule stays normal.
	set_meta(&"half_press_feedback", true)
	# The − | + glyphs are this control's face in the touch-controls mod.
	Face.attach(self, {"part": "button", "button": "text_size", "width": custom_minimum_size.x, "height": custom_minimum_size.y})
	resized.connect(func(): Face.update(self, {"width": size.x, "height": size.y}))
	# Standalone presses outside FloatingButtons still track and clear their half.
	gui_input.connect(func(event: InputEvent):
		if is_in_group(&"touch_chrome"): return
		if event is InputEventScreenTouch:
			if event.pressed: press_at(event.position)
			else: cancel()
		elif event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and event.device != -1:
			if event.pressed: press_at(event.position)
			else: cancel())


func press_at(local_position: Vector2) -> void:
	if _pressed: return
	_pressed = true
	direction = -1 if local_position.x < size.x / 2.0 else 1
	_set_pressed_half("minus" if direction < 0 else "plus")


func activate() -> void:
	_pressed = false
	_set_pressed_half(null)
	stepped.emit(direction)


func cancel() -> void:
	_pressed = false
	_set_pressed_half(null)


func _set_pressed_half(half: Variant) -> void:
	if pressed_half == half: return
	pressed_half = half
	Face.update(self, {"pressed_half": half})
