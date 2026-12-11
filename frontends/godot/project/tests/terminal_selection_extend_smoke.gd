extends SceneTree
## Shift+click and Shift+drag resize a mouse selection instead of starting anew:
## outside it, the end on that side moves (it grows that way); inside it, the
## end last moved moves (it shrinks from that side); words stay whole.
## godot --headless --path . --script tests/terminal_selection_extend_smoke.gd
var failures := 0
var viewport: SubViewport
var terminal: Control
var cell: Vector2
var pad: Vector2


func _initialize() -> void:
	var isolated := OS.get_cache_dir().path_join("graffitty-selection-extend-%d" % OS.get_process_id())
	for kind in ["CONFIG", "STATE", "DATA", "CACHE"]:
		OS.set_environment("XDG_%s_HOME" % kind, isolated.path_join(kind.to_lower()))
	run.call_deferred()


func check(ok: bool, message: String) -> void:
	print(("PASS " if ok else "FAIL ") + message)
	if not ok: failures += 1


func settle() -> void:
	await process_frame
	await process_frame


func at(column: int, row: int) -> Vector2:
	return pad + (Vector2(column, row) + Vector2(0.5, 0.5)) * cell


func button(position: Vector2, pressed: bool, shift := false) -> void:
	var event := InputEventMouseButton.new()
	event.button_index = MOUSE_BUTTON_LEFT
	event.pressed = pressed
	event.shift_pressed = shift
	event.position = position
	event.global_position = position
	event.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
	viewport.push_input(event, true)


func motion(position: Vector2, shift := false) -> void:
	var event := InputEventMouseMotion.new()
	event.position = position
	event.global_position = position
	event.shift_pressed = shift
	event.button_mask = MOUSE_BUTTON_MASK_LEFT
	viewport.push_input(event, true)


## A press, a drag and a release, apart from any earlier click.
func drag(from: Vector2, to: Vector2, shift := false) -> void:
	await create_timer(0.6).timeout
	button(from, true, shift)
	motion(to, shift)
	button(to, false, shift)
	await settle()


func shift_click(position: Vector2) -> void:
	await create_timer(0.6).timeout
	button(position, true, true)
	button(position, false, true)
	await settle()


## The selection's first and last cells as [column, row] pairs.
func ends() -> Array:
	var selection: Dictionary = terminal.touch_selection()
	if not selection.has("start") or not selection.has("end"): return []
	var cell_of := func(rect: Rect2) -> Vector2i: return Vector2i(((rect.position - pad) / cell).round())
	return [cell_of.call(selection.start), cell_of.call(selection.end)]


func run() -> void:
	viewport = SubViewport.new()
	viewport.size = Vector2i(640, 400)
	viewport.gui_disable_input = false
	root.add_child(viewport)
	terminal = ClassDB.instantiate("Terminal")
	terminal.remote_mode = true
	terminal.size = Vector2(640, 400)
	viewport.add_child(terminal)
	await settle()
	var lines := PackedStringArray()
	for row in 100: lines.append("line %03d alpha beta gamma" % row)
	terminal.remote_feed_stream(("\r\n".join(lines)).to_utf8_buffer(), 80, 20, false, false)
	await settle()
	cell = terminal.get_cell_size()
	pad = Vector2.ONE * float(terminal.cell_padding)
	viewport.notify_mouse_entered()
	await settle()

	# A drag takes a cell once the pointer passes its middle, so it ends at 8.
	await drag(at(2, 8), at(9, 8))
	check(ends() == [Vector2i(2, 8), Vector2i(8, 8)], "A drag selects: %s" % [ends()])
	await shift_click(at(14, 8))
	check(ends() == [Vector2i(2, 8), Vector2i(14, 8)], "Shift+click after it grows the end: %s" % [ends()])
	await shift_click(at(0, 8))
	check(ends() == [Vector2i(0, 8), Vector2i(14, 8)], "Shift+click before it grows the start and keeps the end: %s" % [ends()])
	await shift_click(at(10, 8))
	check(ends() == [Vector2i(10, 8), Vector2i(14, 8)], "Shift+click inside moves the end last moved (the start): %s" % [ends()])

	# Dragged backward, the start is where the drag ended.
	await drag(at(12, 5), at(4, 5))
	check(ends() == [Vector2i(4, 5), Vector2i(11, 5)], "A backward drag selects: %s" % [ends()])
	await shift_click(at(8, 5))
	check(ends() == [Vector2i(8, 5), Vector2i(11, 5)], "Shift+click inside a backward drag moves its start: %s" % [ends()])

	# Shift+drag picks the end at the press, then follows the pointer.
	await drag(at(20, 5), at(22, 6), true)
	check(ends() == [Vector2i(8, 5), Vector2i(22, 6)], "Shift+drag moves the end on the press's side with the pointer: %s" % [ends()])

	# A word selection grows by whole words.
	await create_timer(0.6).timeout
	for click in 2:
		button(at(10, 10), true)
		button(at(10, 10), false)
	await settle()
	check(ends() == [Vector2i(9, 10), Vector2i(13, 10)], "A double-click selects the word: %s" % [ends()])
	await shift_click(at(21, 10))
	check(ends() == [Vector2i(9, 10), Vector2i(24, 10)], "Shift+click grows a word selection to the whole word: %s" % [ends()])

	# Without a selection, Shift+drag selects as a plain drag does.
	terminal.touch_copy_selection()
	await drag(at(3, 12), at(7, 12), true)
	check(ends() == [Vector2i(3, 12), Vector2i(6, 12)], "With no selection, Shift+drag starts one: %s" % [ends()])

	print("terminal_selection_extend_smoke: %d failure(s)" % failures)
	quit(1 if failures else 0)
