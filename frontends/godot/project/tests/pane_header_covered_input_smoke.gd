extends SceneTree
## Headless smoke (`godot --headless --script res://tests/pane_header_covered_input_smoke.gd`):
## a pane covered by an expanded tile has its input disabled, yet its header
## still shows Expand. Real pointer input, routed by the viewport's GUI hit
## test, must reach that Expand (which moves the expansion there), while the
## pane body, the empty header, the title and Close stay blocked (an empty
## part lets the tap through, like the pane) and the expanded tile on top keeps
## priority. Unit cases run before the tree is live, so this is a smoke.
const Header := preload("res://scenes/PaneHeader.tscn")
var failures := 0


func _initialize() -> void:
	call_deferred("run")


func check(ok: bool, message: String) -> bool:
	print("PASS " if ok else "FAIL ", message)
	if not ok: failures += 1
	return ok


class Recorder extends Control:
	var presses := 0
	func _gui_input(event: InputEvent) -> void:
		if event is InputEventMouseButton and event.pressed: presses += 1


var viewport: SubViewport
var engine: RefCounted


## A tap as MobilePointer._dispatch_pointer replays a workspace touch on
## iPad/Android: a motion, then press and release, marked `direct_touch`,
## pushed into the viewport for the GUI hit test.
func _tap(at: Vector2) -> void:
	for pressed in [true, false]:
		var event := InputEventMouseButton.new()
		event.button_index = MOUSE_BUTTON_LEFT
		event.pressed = pressed
		event.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
		event.position = at
		event.global_position = at
		event.set_meta("direct_touch", true)
		if pressed:
			var motion := InputEventMouseMotion.new()
			motion.position = at
			motion.global_position = at
			motion.button_mask = event.button_mask
			motion.set_meta("direct_touch", true)
			viewport.push_input(motion, true)
		viewport.push_input(event, true)


## A raw screen touch, without MobilePointer's replay.
func _touch(at: Vector2) -> void:
	for pressed in [true, false]:
		var touch := InputEventScreenTouch.new()
		touch.index = 0
		touch.pressed = pressed
		touch.position = at
		viewport.push_input(touch, true)


## The PaneHeaderAction requests `header`'s copy asked for since the last call.
func _actions(header: Control) -> Array:
	var actions := []
	for request in engine.take_requests():
		if int(request.copy) == header.view.copy_id() and request.kind == "run" and request.name == "PaneHeaderAction":
			actions.append(str(JSON.parse_string(request.args).action))
	return actions


func _centre(header: Control, part: String) -> Vector2:
	var rect: Rect2 = header.part_rect(part)
	return header.get_global_transform() * rect.get_center()


func run() -> void:
	engine = ClassDB.instantiate("ModHost")
	viewport = SubViewport.new()
	viewport.size = Vector2i(800, 400)
	root.add_child(viewport)
	# The covered pane, as WorkspacePane.set_expansion_blur leaves it.
	var pane := Control.new()
	pane.position = Vector2(20, 40)
	pane.size = Vector2(400, 300)
	viewport.add_child(pane)
	var body := Recorder.new()
	body.mouse_filter = Control.MOUSE_FILTER_STOP
	body.position = Vector2(0, 30)
	body.size = Vector2(400, 270)
	pane.add_child(body)
	var header: Control = Header.instantiate()
	header.size = Vector2(400, 30)
	pane.add_child(header)
	# Under the covered pane: what a tap reaches when the pane lets it through.
	var beneath := Recorder.new()
	beneath.mouse_filter = Control.MOUSE_FILTER_STOP
	beneath.size = Vector2(800, 400)
	viewport.add_child(beneath)
	viewport.move_child(beneath, 0)
	header.configure(true)
	header.set_touch_presentation(true)
	header.set_expansion(true, true, false)
	await process_frame
	await process_frame
	check(header.view.last_error().is_empty(), "The real JavaScript header loads")
	var titles := []
	header.title_input.connect(func(event): titles.append(event))
	var emitted: Array[StringName] = []
	header.action_requested.connect(func(action): emitted.append(action))
	check(header.has_part("close") and header.has_part("split_right"), "An uncovered touch header shows its actions")
	var close_at := _centre(header, "close")
	pane.mouse_behavior_recursive = Control.MOUSE_BEHAVIOR_DISABLED
	header.set_covered(true)
	check(header.has_part("expand"), "A covered header still shows Expand")
	check(not header.has_part("close") and not header.has_part("split_right") and not header.has_part("filetree"),
		"A covered header offers no other action")
	_actions(header)

	var before := beneath.presses
	_tap(_centre(header, "expand"))
	check(emitted == [&"expand"], "A real tap on the covered Expand asks its pane to expand: %s" % [emitted])
	check(beneath.presses == before, "The Expand tap is not passed through")

	# Covered, Expand alone moves to the right edge, where Close was: a tap
	# there acts as Expand, never as Close.
	_tap(close_at)
	check(emitted.all(func(action): return action == &"expand"), "Where Close was, a tap never closes: %s" % [emitted])
	emitted.clear()
	emitted.append(&"expand")
	var through := beneath.presses
	_tap(header.get_global_transform() * header.part_rect("title").get_center())
	check(_actions(header).is_empty() and titles.is_empty(), "The covered title takes no drag or focus")
	check(beneath.presses == through + 1, "An empty part of a covered header lets the tap through, like the pane")
	_tap(body.get_global_rect().get_center())
	check(body.presses == 0, "The covered pane body stays blocked")
	header.activate("close")
	check(emitted == [&"expand"], "Only Expand can act from a covered header")

	# Without MobilePointer, a raw screen touch reaches no Control's click: the
	# app turns workspace touches into the mouse events above. Recorded, not
	# asserted, so the log states which path this smoke proves.
	var raw_before := emitted.size()
	_touch(_centre(header, "expand"))
	print("NOTE raw InputEventScreenTouch on the covered Expand emitted %d action(s); iPad input reaches it as MobilePointer's mouse replay" % (emitted.size() - raw_before))
	emitted.resize(raw_before)

	# The expanded tile is the last child: over the header it keeps the tap.
	var front := Recorder.new()
	front.mouse_filter = Control.MOUSE_FILTER_STOP
	var expand_rect := Rect2(header.get_global_transform() * header.part_rect("expand").position, header.part_rect("expand").size)
	front.position = expand_rect.position - Vector2(4, 4)
	front.size = expand_rect.size + Vector2(8, 8)
	viewport.add_child(front)
	_tap(expand_rect.get_center())
	check(front.presses == 1 and emitted == [&"expand"], "The expanded tile on top keeps priority over the covered Expand")
	front.free()

	# Control: without the override the disabled pane swallows Expand too.
	header.set_covered(false)
	_tap(_centre(header, "expand"))
	check(emitted == [&"expand"] and _actions(header).is_empty(), "Without set_covered the disabled pane blocks Expand (control)")
	viewport.free()
	print("PANE_HEADER_COVERED_%s" % ("PASS" if failures == 0 else "FAIL"))
	quit(0 if failures == 0 else 1)
