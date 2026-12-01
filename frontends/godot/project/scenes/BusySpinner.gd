extends TextureRect
## A turning loader icon shown while the user has to wait.
## Shares the agent status spinner's icon and phase.
const AgentStatusBadge := preload("res://scenes/AgentStatusBadge.gd")
const AndroidSelectableText := preload("res://scenes/remote/AndroidSelectableText.gd")

## Keep turning while Godot's frame loop is blocked, by handing the turn to a
## native view on Android and iOS (NativeBusySpinner, IosBusySpinner).
##
## Building a workspace holds the frame loop for over a second on a phone,
## which stops a spinner Godot draws. The native view is drawn above every
## Godot control and is not clipped, so only a spinner nothing overlaps or
## scrolls should set this.
var survives_stalls := false
var _android: JavaObject
var _placed: Array = []
## A hide waiting for Godot's next drawn frame.
var _hiding := false


func _init(diameter := 16.0, tint := Color("a7a9b5")) -> void:
	texture = AgentStatusBadge.icon("loader-circle.svg")
	expand_mode = EXPAND_IGNORE_SIZE
	stretch_mode = STRETCH_KEEP_ASPECT_CENTERED
	custom_minimum_size = Vector2(diameter, diameter)
	size_flags_vertical = SIZE_SHRINK_CENTER
	modulate = tint
	mouse_filter = MOUSE_FILTER_IGNORE
	visibility_changed.connect(_sync)
	resized.connect(func(): pivot_offset = size * 0.5)


func _ready() -> void:
	_sync()


func _sync() -> void:
	set_process(visible)
	# Place it now: the stall may begin before this control's next _process.
	_place_native(is_visible_in_tree())


func _process(_delta: float) -> void:
	if is_visible_in_tree():
		rotation = AgentStatusBadge.spinner_angle(Time.get_ticks_usec() / 1_000_000.0)
	_place_native(is_visible_in_tree())


func _place_native(shown: bool) -> void:
	if not survives_stalls or not is_inside_tree(): return
	if not OS.has_feature("android") and not OS.has_feature("ios"): return
	if not shown:
		# Whatever hides this spinner may still hold the frame loop. The screen
		# keeps Godot's last frame until then, so the native view stays on it
		# until Godot has drawn the next one.
		if _placed.is_empty() or _hiding: return
		_hiding = true
		RenderingServer.frame_post_draw.connect(_remove_native, CONNECT_ONE_SHOT)
		return
	if _hiding:
		_hiding = false
		RenderingServer.frame_post_draw.disconnect(_remove_native)
	# The native view covers this control's unrotated square, in surface pixels.
	var transform := AndroidSelectableText.surface_transform(self) * Transform2D(-rotation, pivot_offset) * Transform2D(0.0, -pivot_offset)
	var box := Rect2i(transform * Rect2(Vector2.ZERO, size))
	var side := mini(box.size.x, box.size.y)
	var at := box.position + (box.size - Vector2i(side, side)) / 2
	var state := [at, side]
	if state == _placed: return
	_placed = state
	# Godot's own copy stays invisible while the native one turns.
	self_modulate.a = 0.0
	_send_native(at, side, true)


func _remove_native() -> void:
	_hiding = false
	if _placed.is_empty(): return
	_placed = []
	self_modulate.a = 1.0
	_send_native(Vector2i.ZERO, 0, false)


func _send_native(at: Vector2i, side: int, shown: bool) -> void:
	var tint := AndroidSelectableText._argb(modulate)
	if OS.has_feature("android"):
		if _android == null:
			_android = Engine.get_singleton("JavaClassWrapper").wrap("com.graffitty.ui.NativeBusySpinner") \
				.NativeBusySpinner(Engine.get_singleton("AndroidRuntime").getActivity(), tint, AgentStatusBadge.SPIN_PERIOD_SECONDS)
		_android.update(at.x, at.y, side, rad_to_deg(rotation), shown)
	else:
		ClassDB.class_call_static(&"IosBusySpinner", &"update", get_instance_id(), float(at.x), float(at.y), float(side), rad_to_deg(rotation), tint, AgentStatusBadge.SPIN_PERIOD_SECONDS, shown)


func _exit_tree() -> void:
	if _hiding: RenderingServer.frame_post_draw.disconnect(_remove_native)
	_remove_native()
	if _android != null:
		_android.dispose()
		_android = null
