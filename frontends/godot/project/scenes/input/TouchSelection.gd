extends CanvasLayer
## Touch selection in a terminal, as on Android: when a selection made by
## touch ends, a translucent copy pill floats clear of it on the side the
## finger lifted (below after a drag down, above after a drag up; the other
## side when there is no room, its middle when it fills the screen), and
## teardrop handles sit at both ends.
##
## - Tapping the pill copies the selection and clears it. Nothing takes focus,
##   so the keyboard stays as it was and nothing resizes.
## - Dragging a handle moves that end; held at the top or bottom edge, it
##   scrolls. The pill hides during the drag and returns after.
## - A new touch on the workspace hides the pill. After a scroll or pan it
##   returns once the selection rests on screen. A tap or typing clears the
##   selection, which hides the handles too.
##
## MobilePointer creates it, so only touch controls get it; a desktop mouse
## selection is unchanged. The selection itself is the terminal's
## (`Terminal.touch_selection*`).

const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Face := preload("res://scenes/input/TouchFace.gd")
const CHROME := &"touch_chrome"
const PILL := Vector2(52, 40)
## Between the pill and the selected rows.
const GAP := 8.0
## The pill's fill; the text behind it shows through.
const FILL := 0.62
## The handle's drop; its touch target is TARGET square.
const RADIUS := 11.0
const TARGET := 44.0
## A handle this close to the top or bottom edge scrolls a row every SCROLL_MS.
const EDGE := 24.0
const SCROLL_MS := 60
## The pill fades in and out over this long; a fading-out pill takes no taps.
const FADE := 0.12
## After a scroll lifts, the selection must keep still this long (a fling
## included) before the pill returns.
const REST_MS := 150

## The handle drawn at one end: a circle with a square corner pointing at
## the selection's edge, like Android's.
class Handle extends Control:
	## The end's handle (corner top left), else the start's (corner top right).
	var end := false
	var color := preload("res://scenes/UIAccent.gd").ACCENT

	func _init(is_end: bool) -> void:
		end = is_end
		name = "EndHandle" if end else "StartHandle"
		size = Vector2(TARGET, TARGET)
		mouse_filter = Control.MOUSE_FILTER_STOP
		add_to_group(CHROME)

	## Where the corner touches the text, in this control.
	func tip() -> Vector2:
		var left := (TARGET - 2 * RADIUS) / 2
		return Vector2(left + (0.0 if end else 2 * RADIUS), 0)

	func _draw() -> void:
		var left := (TARGET - 2 * RADIUS) / 2
		var center := Vector2(left + RADIUS, RADIUS)
		draw_circle(center, RADIUS, color, true, -1.0, true)
		var corner := Vector2(left if end else left + RADIUS, 0)
		draw_rect(Rect2(corner, Vector2(RADIUS, RADIUS)), color)

## The workspace view (MobilePointer.view).
var view: Control
## The pane whose selection is shown; empty when nothing is.
var key := ""
var pill := Button.new()
var handles: Array[Handle] = [Handle.new(false), Handle.new(true)]
var _pill_wanted := false
var _pill_shown := false
var _pill_fade: Tween
## The pill sits by the end the finger last touched: the end (true) or the start.
var _near_end := true
## A handle being dragged: end, finger (-1 for a mouse), offset from the finger
## to the handle's tip, the finger's last point and the last edge scroll.
var _drag := {}
## A selected row's height on screen.
var _row := 0.0
## A scroll or pan lifted: bring the pill back once the ends stop moving.
var _await_rest := false
var _rest_since := 0
var _last_tips := []


func _init() -> void:
	name = "TouchSelection"
	layer = preload("res://scenes/WorkspaceLayers.gd").Order.WORLD_CHROME
	pill.name = "CopyPill"
	pill.focus_mode = Control.FOCUS_NONE
	pill.tooltip_text = "Copy"
	pill.size = PILL
	pill.custom_minimum_size = PILL
	pill.add_to_group(CHROME)
	for state in ["normal", "hover", "pressed", "disabled"]:
		var style := StyleBoxFlat.new()
		style.bg_color = Color(0.07, 0.09, 0.12, FILL)
		if state == "pressed": style.bg_color = Color(preload("res://scenes/UIAccent.gd").ACTIVE, .9)
		style.border_color = Color(1, 1, 1, 0.16)
		style.set_border_width_all(1)
		style.set_corner_radius_all(int(PILL.y / 2))
		style.shadow_color = Color(0, 0, 0, 0.3)
		style.shadow_size = 6
		pill.add_theme_stylebox_override(state, style)
	pill.gui_input.connect(_pill_input)
	add_child(pill)
	for handle in handles:
		handle.gui_input.connect(_handle_input.bind(handle))
		add_child(handle)
	pill.modulate.a = 0.0
	pill.mouse_filter = Control.MOUSE_FILTER_IGNORE
	pill.hide()
	_hide_all()


func _ready() -> void:
	pill.accessibility_name = tr("Copy")
	Face.attach(pill, {"part": "key", "key": "copy"})


func is_active() -> bool:
	return not key.is_empty()


func is_pill_shown() -> bool:
	return _pill_shown


func _show_pill(shown: bool) -> void:
	if shown == _pill_shown: return
	_pill_shown = shown
	if _pill_fade != null: _pill_fade.kill()
	pill.mouse_filter = Control.MOUSE_FILTER_STOP if shown else Control.MOUSE_FILTER_IGNORE
	if shown: pill.show()
	var target := 1.0 if shown else 0.0
	if not is_inside_tree():
		pill.modulate.a = target
		pill.visible = shown
		return
	_pill_fade = create_tween()
	_pill_fade.tween_property(pill, "modulate:a", target, FADE * absf(target - pill.modulate.a))
	if not shown: _pill_fade.tween_callback(pill.hide)


## A touch selection may have just ended in the focused pane: show the pill
## and handles if it left a selection. `point`, where the finger lifted, puts
## the pill by the nearer end (a drag upward ends at the start).
func touch_released(point = null) -> void:
	if not _drag.is_empty() or not is_instance_valid(view) or view.host == null: return
	var focused = view.host.get("pane_focus")
	if not focused is String or not view.host.has_method("is_terminal_pane") or not view.host.is_terminal_pane(focused): return
	var term := _terminal(focused)
	if term == null or term.touch_selection().is_empty(): return
	key = focused
	_near_end = true
	var pane: Control = view.panes.get(key)
	if point is Vector2 and is_instance_valid(pane):
		var tips := _tips(term, pane, term.touch_selection())
		if tips[0] != null and (tips[1] == null or point.distance_to(tips[0]) < point.distance_to(tips[1])):
			_near_end = false
	_pill_wanted = true
	set_process(true)
	_update()


## A new touch began on the workspace: it may scroll, tap or select anew.
func workspace_touched() -> void:
	_pill_wanted = false
	_await_rest = false
	_show_pill(false)


## A scroll or pan of the workspace lifted; a fling may still be moving it.
func view_released() -> void:
	if not is_active(): return
	_await_rest = true
	_rest_since = Time.get_ticks_msec()


func copy() -> bool:
	var term := _terminal(key)
	var copied: bool = term != null and term.touch_copy_selection()
	close()
	return copied


## Hide everything until the next touch selection; the selection stays.
func close() -> void:
	var term := _terminal(key)
	if term != null and not _drag.is_empty(): term.touch_selection_release()
	key = ""
	_drag = {}
	_pill_wanted = false
	_await_rest = false
	_hide_all()


func _hide_all() -> void:
	_show_pill(false)
	for handle in handles: handle.hide()
	set_process(false)


func _terminal(pane: String) -> Control:
	if pane.is_empty() or not is_instance_valid(view) or view.host == null: return null
	var term = view.host.sessions.get(PaneAddress.id(pane), {}).get("term")
	return term if is_instance_valid(term) and term.has_method("touch_selection") else null


func _process(_dt: float) -> void:
	_update()


func _update() -> void:
	var term := _terminal(key)
	var pane: Control = view.panes.get(key) if is_instance_valid(view) else null
	if term == null or not is_instance_valid(pane) or not pane.is_visible_in_tree():
		close()
		return
	if not _drag.is_empty(): _edge_scroll(term, pane)
	var selection: Dictionary = term.touch_selection()
	if selection.is_empty():
		close()
		return
	var clip := _visible_rect(term, pane)
	var tips := _tips(term, pane, selection)
	for end in 2:
		var handle := handles[end]
		if tips[end] == null:
			handle.hide()
			continue
		var rect: Rect2 = selection.get("end" if end else "start")
		_row = _screen(term, pane, rect.end).y - _screen(term, pane, rect.position).y
		var tip: Vector2 = tips[end]
		handle.visible = clip.grow(1).has_point(tip)
		handle.position = (tip - handle.tip()).round()
	if _await_rest:
		var now := Time.get_ticks_msec()
		if tips != _last_tips: _rest_since = now
		elif now - _rest_since >= REST_MS and (handles[0].visible or handles[1].visible):
			_await_rest = false
			_pill_wanted = true
	_last_tips = tips
	_show_pill(_pill_wanted and _drag.is_empty())
	if _pill_shown: _place_pill(term, pane, selection, clip)


## Where each end's handle points, on screen: the start cell's bottom left
## and the end cell's bottom right; null for an end scrolled out of the rows.
func _tips(term: Control, pane: Control, selection: Dictionary) -> Array:
	var tips := [null, null]
	for end in 2:
		var cell = selection.get("end" if end else "start")
		if cell != null:
			var rect: Rect2 = cell
			tips[end] = _screen(term, pane, rect.end if end else Vector2(rect.position.x, rect.end.y))
	return tips


## Clear of the selected text, on the side of the end the finger last
## touched: below the last row and its handles for the end, above the first
## row for the start. The other side when the screen has no room there; the
## middle of what shows of the selection when neither has, as Android's
## toolbar does. Across, it is centered on that end.
func _place_pill(term: Control, pane: Control, selection: Dictionary, clip: Rect2) -> void:
	var start = selection.get("start")
	var end = selection.get("end")
	# An end scrolled out of the rows is past that edge of the terminal.
	var top := clip.position.y if start == null else _screen(term, pane, (start as Rect2).position).y
	var bottom := clip.end.y if end == null else _screen(term, pane, (end as Rect2).end).y
	var center := clip.get_center().x
	var near = end if _near_end else start
	if near == null: near = start if _near_end else end
	if near != null:
		var rect: Rect2 = near
		center = _screen(term, pane, rect.end if near == end else rect.position).x
	var screen := Rect2(Vector2.ZERO, get_viewport().get_visible_rect().size)
	# The pill may leave the terminal: a short pane still has the screen.
	var below := bottom + 2 * RADIUS + GAP
	var above := top - GAP - PILL.y
	var fits_below := below + PILL.y <= screen.end.y
	var fits_above := above >= screen.position.y
	var y := 0.0
	if near == null or near == end:
		if fits_below: y = below
		elif fits_above: y = above
	else:
		if fits_above: y = above
		elif fits_below: y = below
	if not fits_below and not fits_above:
		y = (maxf(top, clip.position.y) + minf(bottom, clip.end.y) - PILL.y) / 2
	var x := clampf(center - PILL.x / 2, screen.position.x + GAP, screen.end.x - GAP - PILL.x)
	pill.position = Vector2(x, clampf(y, screen.position.y, screen.end.y - PILL.y)).round()


## A point in the terminal's pixels on screen, through its pane and the
## workspace canvas (the inverse of MobilePointer's routing).
func _screen(term: Control, pane: Control, point: Vector2) -> Vector2:
	var texture_point: Vector2 = term.get_transform() * point
	var canvas_point: Vector2 = view.canvas_root.get_global_transform().affine_inverse() * (pane.texture.get_global_transform() * texture_point)
	return view.get_global_transform_with_canvas() * view.view_point(canvas_point)


## The part of the terminal on screen.
func _visible_rect(term: Control, pane: Control) -> Rect2:
	var a := _screen(term, pane, Vector2.ZERO)
	var b := _screen(term, pane, term.size)
	var rect := Rect2(a, Vector2.ZERO).expand(b)
	return rect.intersection(Rect2(Vector2.ZERO, get_viewport().get_visible_rect().size))


## A screen point in the terminal's pixels.
func _terminal_point(term: Control, pane: Control, point: Vector2) -> Vector2:
	var local: Vector2 = view.get_global_transform_with_canvas().affine_inverse() * point
	var canvas_point: Vector2 = view.canvas_point_at(local)
	var texture_point: Vector2 = pane.texture.get_global_transform().affine_inverse() * (view.canvas_root.get_global_transform() * canvas_point)
	return term.get_transform().affine_inverse() * texture_point


func _pill_input(event: InputEvent) -> void:
	# Real touches act; their emulated mouse events are only swallowed.
	if event is InputEventScreenTouch or (event is InputEventMouseButton and event.device != -1 and event.button_index == MOUSE_BUTTON_LEFT):
		pill.accept_event()
		if not event.pressed and not event.canceled and Rect2(Vector2.ZERO, pill.size).has_point(event.position):
			copy()
	elif event is InputEventMouse or event is InputEventScreenDrag:
		pill.accept_event()


func _handle_input(event: InputEvent, handle: Handle) -> void:
	if event is InputEventScreenTouch and event.pressed:
		handle.accept_event()
		_grab(handle, handle.get_global_transform() * event.position, event.index)
	elif event is InputEventMouseButton and event.device != -1 and event.button_index == MOUSE_BUTTON_LEFT and event.pressed:
		handle.accept_event()
		_grab(handle, handle.get_global_transform() * event.position, -1)
	elif event is InputEventMouse or event is InputEventScreenTouch or event is InputEventScreenDrag:
		handle.accept_event()


func _grab(handle: Handle, point: Vector2, finger: int) -> void:
	var term := _terminal(key)
	if term == null or not _drag.is_empty() or not term.touch_selection_grab(handle.end): return
	_drag = {"end": handle.end, "finger": finger, "offset": handle.position + handle.tip() - point,
		"point": point, "scrolled": 0}
	_show_pill(false)


func _input(event: InputEvent) -> void:
	if _drag.is_empty(): return
	var finger: int = _drag.finger
	if finger >= 0 and event is InputEventScreenDrag and event.index == finger \
			or finger < 0 and event is InputEventMouseMotion and event.device != -1:
		_move(event.position)
	elif finger >= 0 and event is InputEventScreenTouch and event.index == finger and not event.pressed \
			or finger < 0 and event is InputEventMouseButton and event.device != -1 and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed:
		_release()
	elif finger >= 0 and event is InputEventMouse and event.device == -1:
		pass
	else:
		return
	get_viewport().set_input_as_handled()


func _move(point: Vector2) -> void:
	_drag.point = point
	var term := _terminal(key)
	var pane: Control = view.panes.get(key)
	if term == null or not is_instance_valid(pane): return
	term.touch_selection_drag(_terminal_point(term, pane, point + _drag.offset), 0)
	_update()


func _release() -> void:
	var term := _terminal(key)
	if term != null: term.touch_selection_release()
	_near_end = _drag.end
	_drag = {}
	_pill_wanted = true
	_update()


## A handle held near the top or bottom edge scrolls a row at a time.
func _edge_scroll(term: Control, pane: Control) -> void:
	var now := Time.get_ticks_msec()
	if now - int(_drag.scrolled) < SCROLL_MS: return
	var tip: Vector2 = _drag.point + _drag.offset
	var clip := _visible_rect(term, pane)
	# Both tips are on a row's bottom edge, and the finger is below its tip.
	var direction := -1 if tip.y < clip.position.y + _row + EDGE / 2 else (1 if tip.y > clip.end.y - EDGE else 0)
	if direction == 0: return
	_drag.scrolled = now
	term.touch_selection_drag(_terminal_point(term, pane, tip), direction)
