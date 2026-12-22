extends "res://tests/unit/test_case.gd"
## While Cmd+B slides the docks, their transition layer stops the pointer for
## the whole dock space. A zoom or pinch over the workspace still reaches the
## view (once, in its pointer's coordinates); clicks, drags, plain scrolls and
## anything over the moving docks stay stopped.
##
## Calls forward_navigation(), everything _gui_input does past its "view is
## visible" guard: this runner shows no window, so nothing here is visible.
## End to end, with that guard: tests/sidebar_toggle_mid_gesture_smoke.gd.
const Transition := preload("res://scenes/DockVisibilityTransition.gd")
## The docks' edges mid-slide: a 200 px left sidebar on its way out.
const VISUAL := Vector4(200, 0, 0, 0)
const OVER_WORKSPACE := Vector2(600, 300)
const OVER_DOCK := Vector2(100, 300)


## WorkspaceView's input surface as the transition uses it.
class FakeView extends Control:
	const PINCH_IDLE_MSEC := 350
	var pointer := Control.new()
	var forwarded: Array[InputEvent] = []
	var _pinch_anchor := Vector2.INF
	var _pinch_last_msec := 0
	var terminal_owns_wheel := false
	func _init() -> void:
		position = Vector2(0, 40) # below the tab bar
		pointer.position = Vector2(5, 0)
		add_child(pointer)
	func _forward_pointer(event: InputEvent, _replay_click := false) -> void:
		forwarded.append(event)
	func _terminal_owns_modified_wheel(_event: InputEvent) -> bool:
		return terminal_owns_wheel


## [transition, view, holder], in one canvas: the transition at its origin,
## the view 40 px lower, the view's pointer 5 px in.
func _slide() -> Array:
	var holder := SubViewport.new()
	holder.size = Vector2i(1000, 640)
	Engine.get_main_loop().root.add_child(holder)
	var view := FakeView.new()
	var slide: Control = Transition.new()
	slide._view = view
	slide._visual = VISUAL
	holder.add_child(view)
	holder.add_child(slide)
	slide.size = Vector2(1000, 600)
	slide.set_process(false)
	var transforms := [slide.get_global_transform_with_canvas().origin, view.get_global_transform_with_canvas().origin, view.pointer.get_transform().origin]
	expect(transforms == [Vector2.ZERO, Vector2(0, 40), Vector2(5, 0)], "Fixture: transition, view and pointer origins are as laid out (%s)" % [transforms])
	expect(slide._main_rect(VISUAL).has_point(OVER_WORKSPACE) and not slide._main_rect(VISUAL).has_point(OVER_DOCK),
		"Fixture: the workspace point is between the moving docks, the dock point is not (%s)" % slide._main_rect(VISUAL))
	return [slide, view, holder]


func _done(nodes: Array) -> void:
	nodes[-1].free()


func _command(event: InputEventWithModifiers) -> InputEventWithModifiers:
	event.meta_pressed = OS.get_name() == "macOS"
	event.ctrl_pressed = not event.meta_pressed
	return event


func _zoom_scroll(at: Vector2, command := true) -> InputEventPanGesture:
	var event := InputEventPanGesture.new()
	event.position = at
	event.delta = Vector2(0, 50)
	return _command(event) if command else event


func test_a_zoom_over_the_workspace_reaches_the_view_once_in_its_pointer_coordinates() -> void:
	var pair := _slide()
	var slide: Control = pair[0]
	var view: FakeView = pair[1]
	expect(slide.forward_navigation(_zoom_scroll(OVER_WORKSPACE)), "A zoom over the workspace is taken, so the layer accepts it")
	var magnify := InputEventMagnifyGesture.new()
	magnify.position = OVER_WORKSPACE
	magnify.factor = 0.9
	slide.forward_navigation(magnify)
	var wheel: InputEventMouseButton = _command(InputEventMouseButton.new())
	wheel.button_index = MOUSE_BUTTON_WHEEL_DOWN
	wheel.pressed = true
	wheel.position = OVER_WORKSPACE
	slide.forward_navigation(wheel)
	expect(view.forwarded.size() == 3, "Cmd+scroll, pinch and Cmd+wheel each reach the view once (%d)" % view.forwarded.size())
	# The transition sits at the viewport origin; the view 40 px lower, its pointer 5 px in.
	var expected := OVER_WORKSPACE - Vector2(5, 40)
	for event in view.forwarded:
		expect(event.position.is_equal_approx(expected), "%s arrives at %s in the pointer's coordinates, not %s" % [event.get_class(), expected, event.position])
	var first: InputEvent = view.forwarded[0] if not view.forwarded.is_empty() else null
	expect(first is InputEventPanGesture and first.delta == Vector2(0, 50), "The gesture is passed on unchanged")
	_done(pair)


func test_a_pinch_s_two_finger_pan_continues() -> void:
	var pair := _slide()
	var slide: Control = pair[0]
	var view: FakeView = pair[1]
	slide.forward_navigation(_zoom_scroll(OVER_WORKSPACE, false))
	expect(view.forwarded.is_empty(), "A plain two-finger scroll is not a pinch: it stays stopped")
	view._pinch_anchor = Vector2(300, 200)
	view._pinch_last_msec = Time.get_ticks_msec()
	slide.forward_navigation(_zoom_scroll(OVER_WORKSPACE, false))
	expect(view.forwarded.size() == 1, "Right after a pinch, its two-finger pan reaches the view")
	_done(pair)


func test_clicks_drags_scrolls_and_the_moving_docks_stay_shielded() -> void:
	var pair := _slide()
	var slide: Control = pair[0]
	var view: FakeView = pair[1]
	for index in [MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT, MOUSE_BUTTON_WHEEL_DOWN]:
		var click := InputEventMouseButton.new()
		click.button_index = index
		click.pressed = true
		click.position = OVER_WORKSPACE
		slide.forward_navigation(click)
	var motion := InputEventMouseMotion.new()
	motion.position = OVER_WORKSPACE
	motion.button_mask = MOUSE_BUTTON_MASK_RIGHT
	slide.forward_navigation(motion)
	expect(view.forwarded.is_empty(), "Clicks, a right-button pan drag and a plain wheel stay stopped (%d passed)" % view.forwarded.size())
	expect(not slide.forward_navigation(_zoom_scroll(OVER_DOCK)), "A zoom over the moving sidebar is not taken")
	expect(view.forwarded.is_empty(), "A zoom over the moving sidebar stays stopped")
	view.terminal_owns_wheel = true
	var wheel: InputEventMouseButton = _command(InputEventMouseButton.new())
	wheel.button_index = MOUSE_BUTTON_WHEEL_UP
	wheel.pressed = true
	wheel.position = OVER_WORKSPACE
	slide.forward_navigation(wheel)
	expect(view.forwarded.is_empty(), "A Cmd+wheel a terminal takes for itself stays stopped")
	_done(pair)


func test_a_captured_frame_keeps_every_gesture_stopped() -> void:
	var pair := _slide()
	var slide: Control = pair[0]
	var view: FakeView = pair[1]
	# A view without live slide framing shows a frozen capture: zooming the
	# live view under it would only show when the capture lets go.
	var capture := ColorRect.new()
	slide.add_child(capture)
	slide._main = capture
	slide.forward_navigation(_zoom_scroll(OVER_WORKSPACE))
	expect(view.forwarded.is_empty(), "Nothing reaches the view behind a capture")
	_done(pair)
