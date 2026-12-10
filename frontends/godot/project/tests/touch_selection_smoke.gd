extends SceneTree
## The copy pill and handles of a terminal selection made by touch.
## godot --headless --path . --script tests/touch_selection_smoke.gd
var failures := 0

class Host extends RefCounted:
	var pane_focus := "t1"
	var sessions := {}
	func is_terminal_pane(key: String) -> bool: return key == "t1"

class Pane extends Control:
	var texture := Control.new()
	func _init() -> void: add_child(texture)

## A workspace shown 1:1, so screen pixels are the terminal's.
class View extends Control:
	var host := Host.new()
	var panes := {}
	var canvas_root := Control.new()
	func _init() -> void: add_child(canvas_root)
	func canvas_point_at(local: Vector2) -> Vector2: return local
	func view_point(point: Vector2) -> Vector2: return point

## MobilePointer's hooks, with the workspace hit test and pointer routing stubbed.
class Pointer extends "res://scenes/input/MobilePointer.gd":
	var now := 0
	var released := 0
	var touched := 0
	func _accept_start(_position: Vector2) -> bool: return true
	func _drag_scrolls(_position: Vector2) -> bool: return true
	func _scroll_target(_position: Vector2) -> String: return "t1"
	func _pointer(_event: InputEventMouse) -> void: pass
	func _scroll(anchor: Vector2, delta: Vector2, stage: String) -> void: _touch_moved_view = true
	func _touch_released() -> void: released += 1

class Overlay extends CanvasLayer:
	var touched := 0
	func workspace_touched() -> void: touched += 1

func _initialize() -> void:
	var isolated := OS.get_cache_dir().path_join("graffitty-touch-selection-%d" % OS.get_process_id())
	for kind in ["CONFIG", "STATE", "DATA", "CACHE"]:
		OS.set_environment("XDG_%s_HOME" % kind, isolated.path_join(kind.to_lower()))
	run.call_deferred()

func check(ok: bool, message: String) -> void:
	print(("PASS " if ok else "FAIL ") + message)
	if not ok: failures += 1

func settle() -> void:
	await process_frame
	await process_frame

## Press at `from`, drag to `to` and lift, as a long press then drag does.
func select(viewport: SubViewport, from: Vector2, to: Vector2) -> void:
	var press := InputEventMouseButton.new()
	press.button_index = MOUSE_BUTTON_LEFT
	press.pressed = true
	press.position = from
	press.global_position = from
	press.button_mask = MOUSE_BUTTON_MASK_LEFT
	viewport.push_input(press, true)
	var motion := InputEventMouseMotion.new()
	motion.position = to
	motion.global_position = to
	motion.button_mask = MOUSE_BUTTON_MASK_LEFT
	viewport.push_input(motion, true)
	var release := press.duplicate()
	release.pressed = false
	release.position = to
	release.global_position = to
	release.button_mask = 0
	viewport.push_input(release, true)
	await settle()

func run() -> void:
	var viewport := SubViewport.new()
	viewport.size = Vector2i(640, 400)
	viewport.gui_disable_input = false
	root.add_child(viewport)
	var terminal: Control = ClassDB.instantiate("Terminal")
	var copies: Array[String] = []
	terminal.copied.connect(func(value): copies.append(value))
	terminal.remote_mode = true
	terminal.size = Vector2(640, 400)
	viewport.add_child(terminal)
	var view := View.new()
	view.size = Vector2(640, 400)
	view.mouse_filter = Control.MOUSE_FILTER_IGNORE
	root.add_child(view)
	var pane := Pane.new()
	pane.size = view.size
	view.add_child(pane)
	view.panes["t1"] = pane
	view.host.sessions[1] = {"term": terminal, "vp": viewport}
	await settle()
	var lines := PackedStringArray()
	for row in 100: lines.append("line %03d alpha beta gamma" % row)
	terminal.remote_feed_stream(("\r\n".join(lines)).to_utf8_buffer(), 80, 20, false, false)
	viewport.notify_mouse_entered()
	await settle()
	var cell: Vector2 = terminal.get_cell_size()
	var pad := Vector2.ONE * float(terminal.cell_padding)
	var at := func(column: int, row: int) -> Vector2: return pad + (Vector2(column, row) + Vector2(0.5, 0.5)) * cell
	var overlay: CanvasLayer = preload("res://scenes/input/TouchSelection.gd").new()
	overlay.view = view
	root.add_child(overlay)
	await settle()

	check(terminal.touch_selection().is_empty(), "No selection reports no ends")
	overlay.touch_released()
	check(not overlay.is_active() and not overlay.is_pill_shown(), "A tap with no selection shows nothing")

	await select(viewport, at.call(2, 8), at.call(9, 8))
	var selection: Dictionary = terminal.touch_selection()
	check(selection.has("start") and selection.has("end"), "A selection reports both ends: %s" % selection)
	var start: Rect2 = selection.get("start", Rect2())
	var end: Rect2 = selection.get("end", Rect2())
	check(start.size.is_equal_approx(cell) and is_equal_approx(start.position.y, end.position.y), "Each end is one cell on the selected row")
	check(end.position.x - start.position.x >= 6 * cell.x - 0.1, "The ends are the first and last selected cells")

	overlay.touch_released()
	await settle()
	var handles: Array = overlay.handles
	check(overlay.is_active() and overlay.is_pill_shown(), "Lifting after a touch selection shows the copy pill")
	check(handles[0].visible and handles[1].visible, "Both handles show")
	check((handles[0].position + handles[0].tip()).is_equal_approx(Vector2(start.position.x, start.end.y).round()), "The start handle's corner is at the start cell's bottom left")
	check((handles[1].position + handles[1].tip()).is_equal_approx(end.end.round()), "The end handle's corner is at the end cell's bottom right")
	var pill: Button = overlay.pill
	check(pill.position.y + pill.size.y <= start.position.y - overlay.GAP + 1, "The pill floats above the selection")
	check(absf(pill.get_rect().get_center().x - (start.position.x + end.end.x) / 2) <= 1.0, "The pill is centred over a one-row selection")
	check(pill.focus_mode == Control.FOCUS_NONE and pill.is_in_group(&"touch_chrome"), "The pill takes no focus and keeps touches from the terminal")
	check(pill.tooltip_text == "Copy" and pill.get_node_or_null("Face") != null, "The pill shows the copy icon and is named Copy")
	await create_timer(overlay.FADE + 0.1).timeout
	check(is_equal_approx(pill.modulate.a, 1.0), "The pill has faded in")
	overlay.workspace_touched()
	check(pill.visible and pill.mouse_filter == Control.MOUSE_FILTER_IGNORE, "A hiding pill fades out and takes no taps meanwhile")
	await create_timer(overlay.FADE + 0.1).timeout
	check(not pill.visible, "The pill is gone once faded")
	overlay.touch_released()
	await create_timer(overlay.FADE + 0.1).timeout

	# Drag the end handle three cells right.
	var grab: Vector2 = handles[1].get_global_rect().get_center()
	overlay._grab(handles[1], grab, 0)
	check(not overlay.is_pill_shown(), "The pill hides while a handle is dragged")
	overlay._move(grab + Vector2(3 * cell.x, 0))
	selection = terminal.touch_selection()
	check(is_equal_approx(selection.end.position.x - end.position.x, 3 * cell.x), "Dragging the end handle extends the selection")
	check(is_equal_approx(selection.start.position.x, start.position.x), "The start stays put")
	overlay._move(grab + Vector2(-2 * cell.x, 0))
	selection = terminal.touch_selection()
	check(is_equal_approx(selection.end.position.x - end.position.x, -2 * cell.x), "Dragging it back shrinks the selection")
	overlay._move(grab + Vector2(0, cell.y))
	selection = terminal.touch_selection()
	check(is_equal_approx(selection.end.position.y - end.position.y, cell.y), "Dragging it down extends to the next row")
	overlay._release()
	check(overlay.is_pill_shown(), "The pill returns when the handle is let go")
	check((handles[1].position + handles[1].tip()).is_equal_approx(selection.end.end.round()), "The end handle follows its end")

	# Drag the start handle up a row and left a cell.
	selection = terminal.touch_selection()
	grab = handles[0].get_global_rect().get_center()
	overlay._grab(handles[0], grab, 0)
	overlay._move(grab + Vector2(-cell.x, -cell.y))
	var moved: Dictionary = terminal.touch_selection()
	check(moved.start.position.is_equal_approx(selection.start.position + Vector2(-cell.x, -cell.y)), "Dragging the start handle moves the start")
	check(moved.end.position.is_equal_approx(selection.end.position), "The end stays put")
	overlay._release()

	# Held at the top edge, the start handle scrolls into history.
	var before: float = terminal.get_ui_state().scroll_offset
	var fixed: Rect2 = terminal.touch_selection().end
	grab = handles[0].get_global_rect().get_center()
	overlay._grab(handles[0], grab, 0)
	overlay._move(Vector2(grab.x, 2))
	for tick in 4:
		overlay._drag.scrolled = 0
		overlay._update()
	var after: float = terminal.get_ui_state().scroll_offset
	check(after < before, "A start handle held at the top edge scrolls up (%s -> %s)" % [before, after])
	moved = terminal.touch_selection()
	check(not moved.has("end") or moved.end.position.y > fixed.position.y, "The other end stays on its text as the rows scroll")
	check(moved.has("start") and moved.start.position.y < cell.y + pad.y, "The start follows to the top row")
	overlay._release()

	overlay.workspace_touched()
	check(not overlay.is_pill_shown() and overlay.is_active(), "A new touch hides the pill; the handles stay")
	overlay.touch_released()
	var expected: Dictionary = terminal.touch_selection()
	check(overlay.is_pill_shown(), "The next lift over the selection shows it again")
	check(overlay.copy(), "Tapping the pill copies")
	await settle()
	check(copies.size() == 1 and copies[0].contains("alpha"), "The selection reaches the clipboard: %s" % [copies])
	check(terminal.touch_selection().is_empty(), "Copying clears the selection, as Android does")
	check(not overlay.is_active() and not handles[0].visible and not handles[1].visible and not overlay.is_pill_shown(), "Copying hides the pill and the handles")

	# Typing clears the selection, and the handles go with it.
	terminal.scroll_to_position(1000.0)
	await settle()
	await select(viewport, at.call(2, 3), at.call(6, 3))
	overlay.touch_released()
	check(overlay.is_active(), "A second selection shows the handles")
	var key := InputEventKey.new()
	key.keycode = KEY_A
	key.unicode = "a".unicode_at(0)
	key.pressed = true
	terminal.send_key(key)
	overlay._update()
	check(not overlay.is_active() and not handles[0].visible, "Typing clears the selection and hides the handles")

	# Near the top of the terminal, the pill goes below the selection.
	await select(viewport, at.call(2, 0), at.call(6, 0))
	overlay.touch_released()
	selection = terminal.touch_selection()
	check(pill.position.y >= selection.end.end.y + overlay.GAP, "With no room above, the pill goes below the selection and its handles")
	# A selection filling the terminal leaves no room either side.
	await select(viewport, at.call(2, 0), at.call(6, 19))
	overlay.touch_released()
	check(is_equal_approx(pill.position.y, overlay.GAP), "With no room either side, the pill sits inside the top of the terminal")
	overlay.close()
	check(not overlay.is_active(), "Closing hides everything")
	await pointer_hooks()
	print("touch_selection_smoke: %d failure(s)" % failures)
	quit(1 if failures else 0)


func contact(pointer: Node, pressed: bool, at: Vector2, time: int) -> void:
	var event := InputEventScreenTouch.new()
	event.pressed = pressed
	event.position = at
	pointer.now = time
	pointer._input(event)

## A tap's lift checks for a selection; a scroll's lift does not bring the
## pill back; every new workspace touch hides it.
func pointer_hooks() -> void:
	var pointer := Pointer.new()
	pointer.clock_msec = func(): return pointer.now
	pointer.view = Control.new()
	pointer.selection = Overlay.new()
	root.add_child(pointer)
	pointer.set_process_input(false)
	pointer.set_process(false)
	await settle()
	contact(pointer, true, Vector2(100, 100), 0)
	check(pointer.selection.touched == 1, "A new workspace touch hides the pill")
	contact(pointer, false, Vector2(100, 100), 80)
	await settle()
	check(pointer.released == 1, "Lifting a tap checks for a touch selection")
	contact(pointer, true, Vector2(100, 300), 2000)
	var drag := InputEventScreenDrag.new()
	for step in 6:
		drag.position = Vector2(100, 300 - step * 30)
		pointer.now = 2000 + step * 16
		pointer._input(drag)
	contact(pointer, false, drag.position, 2200)
	await settle()
	check(pointer.selection.touched == 2 and pointer.released == 1, "A scroll hides the pill and its lift does not bring it back")
	pointer.selection.free()
	pointer.view.free()
	pointer.free()
