extends SceneTree
## Floating touch buttons: relative placement above the keyboard and across a
## folding phone's screens, tap versus drag, persistence, and touches that
## never fall through to the terminal.
##     godot --headless --path . --script tests/floating_buttons_smoke.gd
const Floating := preload("res://scenes/input/FloatingButtons.gd")
const Pointer := preload("res://scenes/input/MobilePointer.gd")
var failures := 0

class FakeHost extends RefCounted:
	pass

## RemoteManager's real keyboard button, recording its toggles and keys.
class KeyboardManager extends "res://scenes/remote/RemoteManager.gd":
	var toggles := 0
	func _toggle_keyboard() -> void: toggles += 1

class Keys extends Control:
	var pressed: Array[int] = []
	func press_key(key: int) -> void: pressed.append(key)

class FakeView extends Control:
	var host := FakeHost.new()
	var tab_bar: Control
	var toolbar: Control
	var monitor: Control
	var agent_links: Object = null
	var panes := {}
	func viewport_content_rect() -> Rect2: return get_viewport_rect()
	func cancel_tile_resize() -> void: pass


func _initialize() -> void:
	run.call_deferred()


func check(ok: bool, message: String) -> void:
	print("[floating] %s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures += 1


func layer(path: String, fresh := true) -> CanvasLayer:
	if fresh: DirAccess.remove_absolute(path)
	var created: CanvasLayer = Floating.new()
	created.preferences_path = path
	created.animate_layout = false
	root.add_child(created)
	return created


func mouse(button: Button, global: Vector2, pressed := true) -> void:
	var event := InputEventMouseButton.new()
	event.button_index = MOUSE_BUTTON_LEFT
	event.pressed = pressed
	event.position = button.get_global_transform().affine_inverse() * global
	button.gui_input.emit(event)


func drag(button: Button, global: Vector2) -> void:
	var event := InputEventMouseMotion.new()
	event.position = button.get_global_transform().affine_inverse() * global
	button.gui_input.emit(event)


func double_hold(buttons: CanvasLayer, button: Button) -> void:
	buttons.cancel_gesture()
	var center := button.get_global_rect().get_center()
	mouse(button, center)
	mouse(button, center, false)
	mouse(button, center)
	buttons._gesture.at -= Floating.HOLD_MS + 1
	buttons._process(0.0)


func run() -> void:
	var reference := Vector2(800, 900)
	var homes := {"left": Rect2(8, 780, 52, 52), "right": Rect2(740, 780, 52, 52), "above": Rect2(740, 716, 52, 52)}
	var full: Dictionary = FloatingButtonLayout.solve(homes, reference, reference, Rect2(8, 8, 784, 884))
	var reduced: Dictionary = FloatingButtonLayout.solve(homes, reference, reference, Rect2(8, 8, 784, 584))
	check(reduced.right - reduced.above == full.right - full.above, "Obstructions translate a nearby group without compressing its spacing")
	var wide: Dictionary = FloatingButtonLayout.solve(homes, reference, Vector2(1200, 900), Rect2(8, 8, 1184, 884))
	check(wide.left == full.left and wide.right.x == full.right.x + 400, "Opposite edge groups spread on wider windows")
	var tiny_bounds := Rect2(8, 8, 170, 150)
	var tiny: Dictionary = FloatingButtonLayout.solve(homes, reference, Vector2(186, 166), tiny_bounds)
	for id in tiny:
		check(tiny_bounds.encloses(Rect2(tiny[id], homes[id].size)), "Small window keeps " + id + " in bounds")
		for other in tiny:
			if id != other: check(not Rect2(tiny[id], homes[id].size).intersects(Rect2(tiny[other], homes[other].size)), "Small window separates " + id + " and " + other)
	check(FloatingButtonLayout.solve(homes, reference, reference, Rect2(8, 8, 784, 884)) == full, "Restoring bounds restores preferences without accumulated movement")
	var path := OS.get_cache_dir().path_join("graffitty-floating-%d.conf" % Time.get_ticks_usec())
	var original := root.size
	root.size = Vector2i(820, 960)
	await process_frame
	var buttons := layer(path)
	var corner := Button.new()
	var middle := Button.new()
	buttons.add("corner", corner, Vector2.ONE)
	buttons.add("middle", middle, Vector2(.5, .5))
	var view := root.get_visible_rect().size
	check(corner.position == view - Vector2(8, 8) - Floating.SIZE, "A bottom-right anchor sits in the corner")
	buttons.set_bottom_inset(300)
	check(corner.position == Vector2(view.x - 8, view.y - 300 - 8) - Floating.SIZE, "Opening the keyboard lifts the button above it")
	check(middle.get_rect().get_center().is_equal_approx(Vector2(view.x / 2, view.y / 2)), "An unobstructed button stays still when available bounds shrink")
	buttons.set_bottom_inset(0)
	root.size = Vector2i(430, 900)
	await process_frame
	view = root.get_visible_rect().size
	check(corner.position == view - Vector2(8, 8) - Floating.SIZE, "A folding screen change keeps the corner")
	check(middle.get_rect().get_center().is_equal_approx(view / 2), "and the relative middle")
	root.size = Vector2i(1200, 900)
	await process_frame
	buttons._save_position("corner", Vector2(800, 600))
	buttons.layout()
	check(corner.position.is_equal_approx(Vector2(800, 600)), "A deliberate move after expansion saves the exact new position")
	check(corner.is_in_group(Floating.CHROME) and corner.focus_mode == Control.FOCUS_NONE, "Buttons are tappable chrome that never take keyboard focus")
	buttons.free()

	buttons = layer(path)
	var calls: Array[String] = []
	var button := Button.new()
	buttons.add("mic", button, Vector2.ONE, func(): calls.append("press"), func(): calls.append("release"), false, func(): calls.append("cancel"))
	var start := button.position
	var center := button.get_global_rect().get_center()
	mouse(button, center)
	drag(button, center + Vector2(4, -4))
	mouse(button, center + Vector2(4, -4), false)
	check(calls == ["press", "release"] and button.position == start, "A small wobble is still a tap")
	calls.clear()
	mouse(button, center)
	drag(button, center + Vector2(-200, -150))
	mouse(button, center + Vector2(-200, -150), false)
	check(calls == ["press", "release"] and button.position == start, "Even an immediate large movement stays a microphone gesture")
	calls.clear()
	double_hold(buttons, button)
	drag(button, center + Vector2(-200, -150))
	mouse(button, center + Vector2(-200, -150), false)
	check(calls == ["press", "release", "press", "cancel"], "Double-tap and hold cancels the first tap's action and consumes the second release")
	check(button.position.is_equal_approx(start + Vector2(-200, -150)), "The button follows the finger")
	double_hold(buttons, button)
	drag(button, Vector2(-5000, -5000))
	mouse(button, Vector2(-5000, -5000), false)
	check(button.position == Vector2(8, 8), "Dragging stops at the edge of the window")
	check(buttons._gesture.is_empty(), "Releasing the drag immediately restores ordinary gestures")
	double_hold(buttons, button)
	drag(button, Vector2(200, 200))
	buttons.cancel_gesture()
	await create_timer(.4).timeout
	check(button.position == Vector2(8, 8), "An interrupted move returns to the last saved position")
	var held := Button.new()
	calls.clear()
	buttons.add("keyboard", held, Vector2(.5, .5), Callable(), func(): calls.append("keyboard"), true)
	var spot := held.position
	mouse(held, held.get_global_rect().get_center())
	buttons._gesture.at -= Floating.HOLD_MS + 1
	buttons._process(0.0)
	drag(held, held.get_global_rect().get_center() + Vector2(60, 0))
	mouse(held, held.get_global_rect().get_center() + Vector2(60, 0), false)
	check(calls.is_empty() and held.position.x > spot.x + 40, "Holding the keyboard unlocks movement without toggling it")
	mouse(held, held.get_global_rect().get_center())
	mouse(held, held.get_global_rect().get_center(), false)
	check(calls == ["keyboard"], "A quick keyboard tap still toggles it")
	calls.clear()
	spot = held.position
	mouse(held, held.get_global_rect().get_center())
	drag(held, held.get_global_rect().get_center() + Vector2(60, 0))
	mouse(held, held.get_global_rect().get_center(), false)
	check(calls.is_empty() and held.position == spot, "A quick swipe neither moves the keyboard nor toggles it")
	buttons.set_swipe("keyboard", func(): calls.append("swipe"))
	mouse(held, held.get_global_rect().get_center())
	drag(held, held.get_global_rect().get_center() + Vector2(0, -90))
	mouse(held, held.get_global_rect().get_center() + Vector2(0, -90), false)
	check(calls == ["swipe"], "A swipe off a button with a swipe action runs it instead of the tap")
	calls.clear()
	var touch := InputEventScreenTouch.new()
	touch.index = 2
	touch.position = button.size / 2
	touch.pressed = true
	button.gui_input.emit(touch)
	var other := InputEventScreenTouch.new()
	other.index = 3
	buttons._input(other)
	check(calls == ["press"], "Another finger cannot release the active microphone gesture")
	touch.pressed = false
	touch.canceled = true
	buttons._input(touch)
	check(calls == ["press", "cancel"] and buttons._gesture.is_empty(), "System cancellation reaches the active recording and clears capture")
	buttons.movement_allowed = func(): return false
	double_hold(buttons, button)
	check(not buttons._gesture.dragging, "A gesture that starts while the microphone is busy cannot reposition it")
	buttons.cancel_gesture()
	buttons.free()
	buttons = layer(path, false)
	var again := Button.new()
	buttons.add("mic", again, Vector2.ONE)
	check(again.position == Vector2(8, 8), "A moved button keeps its place after restart")
	buttons.free()
	DirAccess.remove_absolute(path)

	buttons = layer(path)
	var pill := preload("res://scenes/input/TextSizeButton.gd").new()
	var steps: Array[int] = []
	pill.stepped.connect(func(direction): steps.append(direction))
	buttons.add("text_size", pill, Vector2(.5, 1), Callable(), pill.activate, true, pill.cancel)
	check(pill.size == Vector2(104, 52) and pill.pivot_offset == pill.size / 2, "The text-size pill preserves both full-size tap targets")
	var pill_face: Control = pill.get_node("Face")
	var pill_normal: StyleBox = pill.get_theme_stylebox("normal")
	var pill_pressed: StyleBox = pill.get_theme_stylebox("pressed")
	check(pill_normal.base.bg_color == pill_pressed.base.bg_color, "Text-size pill keeps normal capsule background on press (no full-pill press tint)")
	check(not pill_face.get_meta(&"face_props").has("pressed_half"), "Text-size pill omits pressed_half at rest")
	for entry in [[.25, "minus"], [.75, "plus"]]:
		var fraction: float = entry[0]
		var expected_half: String = entry[1]
		var at: Vector2 = pill.get_global_transform() * Vector2(pill.size.x * fraction, pill.size.y / 2)
		mouse(pill, at)
		check(pill.pressed_half == expected_half and pill_face.get_meta(&"face_props").get("pressed_half") == expected_half and pill_face.last_error().is_empty(),
			"Pressing %s half sets pressed_half without mod errors" % expected_half)
		mouse(pill, at, false)
		check(pill.pressed_half == null and not pill_face.get_meta(&"face_props").has("pressed_half"),
			"Releasing %s half clears pressed_half" % expected_half)
		await create_timer(.36).timeout
	check(steps == [-1, 1], "Left tap shrinks and right tap enlarges")
	steps.clear()
	for index in [0, 1]:
		var contact := InputEventScreenTouch.new()
		contact.index = index
		contact.pressed = true
		contact.position = Vector2(pill.size.x * (.25 if index == 0 else .75), pill.size.y / 2)
		pill.gui_input.emit(contact)
	check(pill.pressed_half == "minus", "A second finger keeps the first finger's pressed_half")
	buttons._finish()
	check(steps == [-1] and pill.pressed_half == null, "A second finger cannot change the first finger's minus/plus target")
	steps.clear()
	var left_target: Vector2 = pill.get_global_transform() * Vector2(pill.size.x * .25, pill.size.y / 2)
	mouse(pill, left_target)
	check(pill.pressed_half == "minus", "Left half marks pressed before dragging")
	drag(pill, left_target + Vector2(80, 0))
	check(pill.pressed_half == null and not pill_face.get_meta(&"face_props").has("pressed_half"), "Sliding past tap slop clears pressed_half immediately")
	mouse(pill, left_target + Vector2(80, 0), false)
	var right_target: Vector2 = pill.get_global_transform() * Vector2(pill.size.x * .75, pill.size.y / 2)
	mouse(pill, right_target)
	mouse(pill, right_target, false)
	check(steps == [1] and pill.pressed_half == null, "A canceled swipe clears the half before the next tap")
	steps.clear()
	mouse(pill, left_target)
	check(pill.pressed_half == "minus", "Left half marks pressed before cancel")
	buttons.cancel_gesture()
	check(pill.pressed_half == null and not pill_face.get_meta(&"face_props").has("pressed_half"), "Canceling gesture clears pressed_half")
	spot = pill.position
	mouse(pill, left_target)
	check(pill.pressed_half == "minus", "Left half marks pressed before hold-to-drag unlocks")
	buttons._gesture.at -= Floating.HOLD_MS + 1
	buttons._process(0.0)
	check(pill.pressed_half == null and not pill_face.get_meta(&"face_props").has("pressed_half"), "Hold-to-drag clears pressed_half when pickup begins")
	drag(pill, pill.get_global_rect().get_center() + Vector2(30, -80))
	mouse(pill, pill.get_global_rect().get_center(), false)
	check(steps.is_empty() and pill.position.distance_to(spot) > 50 and pill.pressed_half == null, "Holding the pill moves it without changing text size")
	var anchor: Vector2 = buttons.entries.text_size.anchor
	buttons.free()
	buttons = layer(path, false)
	pill = preload("res://scenes/input/TextSizeButton.gd").new()
	buttons.add("text_size", pill, Vector2.ZERO)
	check(buttons.entries.text_size.anchor == anchor, "The pill restores its own saved position")
	buttons.free()
	DirAccess.remove_absolute(path)

	var fake := FakeView.new()
	var pointer: Control = Pointer.new()
	pointer.view = fake
	root.add_child(fake)
	root.add_child(pointer)
	var overlay := CanvasLayer.new()
	var chrome := Button.new()
	chrome.position = Vector2(100, 100)
	chrome.size = Vector2(52, 52)
	chrome.add_to_group(Floating.CHROME)
	overlay.add_child(chrome)
	root.add_child(overlay)
	check(not pointer._accept_start(Vector2(120, 120)), "A touch on floating chrome stays with the control")
	check(pointer._accept_start(Vector2(300, 400)), "A touch elsewhere still reaches the workspace")
	chrome.hide()
	check(pointer._accept_start(Vector2(120, 120)), "Hidden chrome does not block the workspace")
	# A floating (undocked) tool panel is non-modal: only its own frame keeps
	# the touch; elsewhere the workspace still pans and pinches.
	var embedded := root.gui_embed_subwindows
	root.gui_embed_subwindows = true
	var panel: Window = preload("res://scenes/DockableWindow.gd").new()
	root.add_child(panel)
	panel.position = Vector2i(200, 200)
	panel.size = Vector2i(200, 150)
	panel.show()
	var title_rect: Rect2 = panel._title_rect()
	var title: float = panel.floating_title_height()
	check(not pointer._accept_start(Vector2(250, 250)), "A floating panel keeps touches on its body")
	check(not pointer._accept_start(title_rect.get_center()), "A floating panel keeps touches on its title")
	check(pointer._accept_start(Vector2(250, 200 - title / 2)), "Above a borderless floating panel, the workspace remains tappable")
	check(pointer._accept_start(Vector2(600, 500)), "Outside a floating panel, the workspace still pans and pinches")
	var modal := Window.new()
	modal.size = Vector2i(100, 100)
	root.add_child(modal)
	modal.show()
	check(not pointer._accept_start(Vector2(600, 500)), "Other windows still block the whole workspace")
	modal.free()
	panel.free()
	root.gui_embed_subwindows = embedded
	overlay.free()
	fake.free()
	pointer.free()
	root.size = original
	keyboard_button()
	print("FLOATING_BUTTONS_%s" % ["PASS" if failures == 0 else "FAIL"])
	quit(0 if failures == 0 else 1)


## RemoteManager.add_keyboard_button: a tap toggles, a still hold moves it,
## and a swipe up rides a SlideTrack that fits it to Enter.
func keyboard_button() -> void:
	const SlideTrack := preload("res://scenes/input/SlideTrack.gd")
	var manager := KeyboardManager.new()
	manager.floating = layer(OS.get_cache_dir().path_join("graffitty-floating-keyboard-%d.conf" % Time.get_ticks_usec()))
	manager.keybar = Keys.new()
	var button := manager.add_keyboard_button()
	var buttons: CanvasLayer = manager.floating
	var start := button.get_global_rect().get_center()
	mouse(button, start)
	mouse(button, start, false)
	check(manager.toggles == 1 and not manager.keyboard_track.visible, "A keyboard tap toggles it and shows no track")
	buttons._last_tap = {}
	var spot := button.position
	mouse(button, start)
	drag(button, start + Vector2(2, -(SlideTrack.SHOW_RISE - 2)))
	check(button.position == spot and not manager.keyboard_track.is_shown(), "A hold's jitter leaves the keyboard still and shows no track")
	buttons._gesture.at -= Floating.HOLD_MS + 1
	buttons._process(0.0)
	check(buttons.is_repositioning(), "A still keyboard hold starts the move")
	drag(button, start + Vector2(-60, -40))
	mouse(button, start + Vector2(-60, -40), false)
	check(manager.toggles == 1 and button.position.x < spot.x - 40, "The hold moves the keyboard without toggling it")
	buttons._last_tap = {}
	start = button.get_global_rect().get_center()
	spot = button.position
	mouse(button, start)
	drag(button, start + Vector2(0, -(SlideTrack.SHOW_RISE + 3)))
	check(manager.keyboard_track.is_shown(), "Rising past 10 px shows the track")
	buttons._gesture.at -= Floating.HOLD_MS + 1
	buttons._process(0.0)
	check(buttons.is_repositioning(), "A rise short of the hold slop still lets the hold move the keyboard")
	check(not manager.keyboard_track.visible and button.position == spot, "Starting the move hides the track and puts the button back: %s vs %s" % [button.position, spot])
	mouse(button, start, false)
	check(manager.toggles == 1 and manager.keybar.pressed.is_empty(), "That move neither toggles nor sends")
	buttons._last_tap = {}
	start = button.get_global_rect().get_center()
	mouse(button, start)
	var drawn := SlideTrack.drawn_rect(button)
	var track: Control = manager.keyboard_track
	drag(button, start + Vector2(0, -40))
	var fits := is_equal_approx(track.global_position.x, drawn.position.x) and is_equal_approx(track.size.x, drawn.size.x)
	check(track.visible and not track.is_armed() and fits, "Halfway the track is neutral, as wide as the drawn button and lined up with it: %s vs %s" % [Rect2(track.global_position, track.size), drawn])
	check(is_equal_approx(track.global_position.y, drawn.position.y - SlideTrack.TRAVEL) and is_equal_approx(track.size.y, drawn.size.y + SlideTrack.TRAVEL), "The track is just the button plus its travel")
	drag(button, start + Vector2(0, -(SlideTrack.TRAVEL + 10)))
	var armed := SlideTrack.drawn_rect(button)
	check(track.is_armed() and is_equal_approx(armed.position.y, track.global_position.y) and is_equal_approx(armed.position.x, track.global_position.x), "At the end the track is purple and the button's top meets its top, over ↵")
	mouse(button, start + Vector2(0, -(SlideTrack.TRAVEL + 10)), false)
	check(manager.keybar.pressed == [KEY_ENTER] and manager.toggles == 1 and not track.visible, "Lifting there sends Enter and hides the track")
	buttons._last_tap = {}
	start = button.get_global_rect().get_center()
	mouse(button, start)
	drag(button, start + Vector2(0, -40))
	mouse(button, start + Vector2(0, -40), false)
	check(manager.keybar.pressed == [KEY_ENTER] and manager.toggles == 1, "Lifting short of the end sends nothing")
	buttons.free()
	manager.keybar.free()
	manager.free()
