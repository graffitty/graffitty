extends CanvasLayer
## Touch selection handles and floating action pill for text controls
## (`SelectableText`, `TextEdit`, and `LineEdit`).
##
## Matches the terminal's `TouchSelection` chrome while adding field actions:
## - Teardrop accent handles at both ends of the selection, draggable past each
##   other, with edge scrolling.
## - Translucent pill floating clear of the selection and soft keyboard:
##   Copy and Select All on read-only fields; Cut, Copy, Paste, Select All on
##   editable fields (Copy/Cut omitted for masked `LineEdit.secret` fields).
## - Tapping Select All selects the entire field and keeps the pill and handles
##   visible so Copy is immediately reachable.
## - Tapping Copy copies the selection, clears it, and hides the overlay without
##   stealing focus or opening the keyboard.

const Handle := preload("res://scenes/input/TouchSelection.gd").Handle
const Accent := preload("res://scenes/UIAccent.gd")
const CHROME := &"touch_chrome"
const PILL_HEIGHT := 40.0
const GAP := 8.0
const FILL := 0.78
const RADIUS := 11.0
const TARGET := 44.0
const EDGE := 24.0
const SCROLL_MS := 60
const FADE := 0.12
const REST_MS := 150
const HOLD_SEC := 0.45
const TOUCH_SLOP := 12.0

var target: Control
var owner_selectable: Control
var pill := PanelContainer.new()
var row := HBoxContainer.new()
var cut_button := Button.new()
var copy_button := Button.new()
var paste_button := Button.new()
var select_all_button := Button.new()
var _buttons: Array[Button] = []
var _dividers: Array[ColorRect] = []
var handles: Array[Handle] = [Handle.new(false), Handle.new(true)]
var _words: RefCounted
var _pill_wanted := false
var _pill_shown := false
var _pill_fade: Tween
var _paste_only := false
var _near_end := true
var _drag := {}
var _row := 24.0
var _await_rest := false
var _rest_since := 0
var _last_tips := []
var _pill_touch := {}
var _catchers := {}

var _watch_hold := Timer.new()
var _watch_target: Control
var _watch_finger := -1
var _watch_origin := Vector2.ZERO
var _watch_moved := false
var _watch_selected_by_hold := false
var _swallow_emulated_release := false


static func ensure(node: Node) -> CanvasLayer:
	if node == null or not node.is_inside_tree(): return null
	var root := node.get_tree().root
	if root.has_meta(&"touch_text_selection"):
		var existing = root.get_meta(&"touch_text_selection")
		if is_instance_valid(existing): return existing
	var overlay: CanvasLayer = load("res://scenes/input/TouchTextSelection.gd").new()
	root.set_meta(&"touch_text_selection", overlay)
	var host: Node = root.get_node_or_null("TerminalApplication")
	if host != null: host.add_child(overlay)
	else: root.add_child(overlay)
	return overlay


static func current(node: Node) -> CanvasLayer:
	if node == null or not node.is_inside_tree(): return null
	var root := node.get_tree().root
	if not root.has_meta(&"touch_text_selection"): return null
	var existing = root.get_meta(&"touch_text_selection")
	return existing if is_instance_valid(existing) else null


func _init() -> void:
	name = "TouchTextSelection"
	layer = preload("res://scenes/WorkspaceLayers.gd").Order.FLOATING_CONTROLS
	if ClassDB.class_exists(&"TextWords"):
		_words = ClassDB.instantiate(&"TextWords")
	_watch_hold.one_shot = true
	_watch_hold.wait_time = HOLD_SEC
	_watch_hold.timeout.connect(_on_watch_hold)
	add_child(_watch_hold)

	pill.name = "SelectionPill"
	pill.mouse_filter = Control.MOUSE_FILTER_STOP
	pill.focus_mode = Control.FOCUS_NONE
	pill.add_to_group(CHROME)
	var bg := StyleBoxFlat.new()
	bg.bg_color = Color(0.07, 0.09, 0.12, FILL)
	bg.border_color = Color(1, 1, 1, 0.16)
	bg.set_border_width_all(1)
	bg.set_corner_radius_all(int(PILL_HEIGHT / 2))
	bg.shadow_color = Color(0, 0, 0, 0.3)
	bg.shadow_size = 6
	bg.content_margin_left = 4
	bg.content_margin_right = 4
	bg.content_margin_top = 0
	bg.content_margin_bottom = 0
	pill.add_theme_stylebox_override("panel", bg)
	row.add_theme_constant_override("separation", 0)
	row.alignment = BoxContainer.ALIGNMENT_CENTER
	pill.add_child(row)

	var specs := [
		[cut_button, "CutButton", "Cut", cut],
		[copy_button, "CopyButton", "Copy", copy],
		[paste_button, "PasteButton", "Paste", paste],
		[select_all_button, "SelectAllButton", "Select All", select_all],
	]
	for i in specs.size():
		if i > 0:
			var divider := ColorRect.new()
			divider.color = Color(1, 1, 1, 0.14)
			divider.custom_minimum_size = Vector2(1, 18)
			divider.size_flags_vertical = Control.SIZE_SHRINK_CENTER
			divider.mouse_filter = Control.MOUSE_FILTER_IGNORE
			row.add_child(divider)
			_dividers.append(divider)
		var button: Button = specs[i][0]
		button.name = specs[i][1]
		button.set_meta(&"label_key", specs[i][2])
		button.set_meta(&"action", specs[i][3])
		button.focus_mode = Control.FOCUS_NONE
		button.mouse_filter = Control.MOUSE_FILTER_STOP
		button.custom_minimum_size = Vector2(52, PILL_HEIGHT)
		button.add_to_group(CHROME)
		button.add_theme_font_size_override("font_size", 14)
		for color_name in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
			button.add_theme_color_override(color_name, Color("f1f5fb"))
		for state in ["normal", "hover", "pressed", "disabled", "focus"]:
			var style := StyleBoxFlat.new()
			style.bg_color = Color(Accent.ACTIVE, 0.85) if state == "pressed" else (Color(1, 1, 1, 0.1) if state == "hover" else Color.TRANSPARENT)
			style.set_corner_radius_all(int((PILL_HEIGHT - 8) / 2))
			style.content_margin_left = 12
			style.content_margin_right = 12
			style.content_margin_top = 4
			style.content_margin_bottom = 4
			button.add_theme_stylebox_override(state, style)
		button.gui_input.connect(_button_input.bind(button))
		row.add_child(button)
		_buttons.append(button)
	add_child(pill)

	for handle in handles:
		handle.gui_input.connect(_handle_input.bind(handle))
		add_child(handle)

	pill.modulate.a = 0.0
	pill.mouse_filter = Control.MOUSE_FILTER_IGNORE
	pill.hide()
	_hide_all()


var ios_editor: Node


func _ready() -> void:
	if OS.has_feature("ios") and ClassDB.class_exists(&"IosTextEditor"):
		ios_editor = preload("res://scenes/input/IosFormEditing.gd").new()
		add_child(ios_editor)
		ios_editor.set_process(false)
	_apply_labels()
	get_tree().node_added.connect(_on_node_added)
	_watch_existing_windows(get_tree().root)


func _watch_existing_windows(node: Node) -> void:
	if ios_editor: ios_editor.watch(node)
	if node is Window and node != get_viewport():
		_watch_window(node as Window)
	for child in node.get_children(true):
		_watch_existing_windows(child)


func _on_node_added(node: Node) -> void:
	if ios_editor: ios_editor.watch(node)
	if node is Window and node != get_viewport() and not node.name.begins_with("TouchSelectionCatcher_"):
		_watch_window(node as Window)


func _watch_window(win: Window) -> void:
	var cb := _subwindow_input.bind(win)
	if not win.window_input.is_connected(cb):
		win.window_input.connect(cb)


static func _window_to_root(win: Window, local: Vector2) -> Vector2:
	var point := local
	var current: Viewport = win
	while current is Window and (current as Window).is_embedded():
		var w := current as Window
		point = Vector2(w.position) + w.get_final_transform() * point
		current = w.get_parent().get_viewport()
	return point


func _subwindow_input(event: InputEvent, win: Window) -> void:
	if not is_instance_valid(win) or not win.is_embedded() or win.unfocusable: return
	if _process_input(event, win, true):
		win.set_input_as_handled()


func _notification(what: int) -> void:
	if what == NOTIFICATION_TRANSLATION_CHANGED:
		_apply_labels()
		if is_active(): _update()


func _apply_labels() -> void:
	for button in _buttons:
		var key := str(button.get_meta(&"label_key", ""))
		button.text = tr(key)
		button.accessibility_name = button.text
		button.tooltip_text = button.text


func is_active() -> bool:
	return is_instance_valid(target)


func is_pill_shown() -> bool:
	return _pill_shown


## Show handles and the floating pill for `control` (`SelectableText`,
## `TextEdit`, or `LineEdit`). `point` (in root coordinates) places the pill
## near the lifted end.
func present(control: Control, point = null, selectable: Control = null) -> void:
	var resolved := _resolve_target(control, selectable)
	if resolved == null or not _has_selection_on(resolved): return
	target = resolved
	owner_selectable = selectable if is_instance_valid(selectable) else _enclosing_selectable(resolved)
	_paste_only = false
	_drag = {}
	_await_rest = false
	_near_end = true
	if point is Vector2:
		var endpoints := _endpoints()
		var tips: Array = endpoints.get("tips", [null, null])
		if tips[0] != null and (tips[1] == null or point.distance_to(tips[0]) < point.distance_to(tips[1])):
			_near_end = false
	_pill_wanted = true
	set_process(true)
	_update()


## Show the floating pill at the caret for an editable field with no selection
## (e.g. long-pressing an empty field to Paste).
func present_caret(control: Control, point = null) -> void:
	var resolved := _resolve_target(control, null)
	if resolved == null or not _is_editable_control(resolved): return
	target = resolved
	owner_selectable = null
	_paste_only = true
	_drag = {}
	_await_rest = false
	_near_end = true
	_pill_wanted = true
	set_process(true)
	_update()


## A touch began inside `control` (e.g. scrolling `SelectableText`).
func target_touched(control: Control) -> void:
	if not is_active() or target != _resolve_target(control, null): return
	_pill_wanted = false
	_await_rest = false
	_show_pill(false)


## A scroll of `control` lifted; bring the pill back once the selection rests.
func target_released(control: Control) -> void:
	if not is_active() or target != _resolve_target(control, null): return
	_await_rest = true
	_rest_since = Time.get_ticks_msec()


func close() -> void:
	target = null
	owner_selectable = null
	_paste_only = false
	_drag = {}
	_pill_touch = {}
	_pill_wanted = false
	_await_rest = false
	_hide_all()


func _hide_all() -> void:
	_show_pill(false)
	for handle in handles: handle.hide()
	_sync_catchers()
	set_process(false)


func cut() -> bool:
	if not is_active() or not _is_editable_control(target) or _is_secret_control(target) or not _has_selection_on(target):
		return false
	DisplayServer.clipboard_set(_selected_text())
	if target is TextEdit:
		(target as TextEdit).delete_selection()
	elif target is LineEdit:
		var le := target as LineEdit
		var from := le.get_selection_from_column()
		var to := le.get_selection_to_column()
		le.deselect()
		le.delete_text(from, to)
		le.caret_column = from
	close()
	return true


func copy() -> bool:
	if not is_active() or _is_secret_control(target) or not _has_selection_on(target):
		return false
	DisplayServer.clipboard_set(_selected_text())
	if target is TextEdit: (target as TextEdit).deselect()
	elif target is LineEdit: (target as LineEdit).deselect()
	close()
	return true


func paste() -> bool:
	if not is_active() or not _is_editable_control(target):
		return false
	if target is TextEdit: (target as TextEdit).paste()
	elif target is LineEdit: (target as LineEdit).menu_option(LineEdit.MENU_PASTE)
	close()
	return true


func select_all() -> bool:
	if not is_active() or _text_length() == 0:
		return false
	_paste_only = false
	if target is TextEdit: (target as TextEdit).select_all()
	elif target is LineEdit: (target as LineEdit).select_all()
	_pill_wanted = true
	_await_rest = false
	set_process(true)
	_update()
	return true


func _show_pill(shown: bool) -> void:
	if shown == _pill_shown: return
	_pill_shown = shown
	if _pill_fade != null: _pill_fade.kill()
	pill.mouse_filter = Control.MOUSE_FILTER_STOP if shown else Control.MOUSE_FILTER_IGNORE
	for button in _buttons:
		button.mouse_filter = Control.MOUSE_FILTER_STOP if shown else Control.MOUSE_FILTER_IGNORE
	if shown: pill.show()
	var target_alpha := 1.0 if shown else 0.0
	if not is_inside_tree():
		pill.modulate.a = target_alpha
		pill.visible = shown
		_sync_catchers()
		return
	_pill_fade = create_tween()
	_pill_fade.tween_property(pill, "modulate:a", target_alpha, FADE * absf(target_alpha - pill.modulate.a))
	if not shown: _pill_fade.tween_callback(func():
		pill.hide()
		_sync_catchers())
	_sync_catchers()


func _process(_dt: float) -> void:
	_update()


func _update() -> void:
	if not is_instance_valid(target) or not target.is_inside_tree() or not target.is_visible_in_tree():
		close()
		return
	if is_instance_valid(owner_selectable) and owner_selectable.get("native_text") != null:
		close()
		return
	if not _drag.is_empty(): _edge_scroll()
	var has_sel := _has_selection_on(target)
	if not has_sel and not _paste_only:
		close()
		return
	if has_sel: _paste_only = false
	if not _sync_actions():
		close()
		return
	var clip := _visible_clip(target)
	if not clip.has_area():
		for handle in handles: handle.hide()
		_show_pill(false)
		_sync_catchers()
		return
	var endpoints := _endpoints() if has_sel else _caret_endpoints()
	var tips: Array = endpoints.get("tips", [null, null])
	var tops: Array = endpoints.get("tops", [null, null])
	_row = maxf(float(endpoints.get("row_height", _row)), 1.0)
	for end in 2:
		var handle := handles[end]
		if not has_sel or tips[end] == null:
			handle.hide()
			continue
		var tip: Vector2 = tips[end]
		handle.visible = clip.grow(2.0).has_point(tip)
		handle.position = (tip - handle.tip()).round()
	if _await_rest:
		var now := Time.get_ticks_msec()
		if tips != _last_tips: _rest_since = now
		elif now - _rest_since >= REST_MS and (not has_sel or handles[0].visible or handles[1].visible):
			_await_rest = false
			_pill_wanted = true
	_last_tips = tips
	_show_pill(_pill_wanted and _drag.is_empty())
	if _pill_shown: _place_pill(tips, tops, clip, has_sel)
	_sync_catchers()


func _sync_actions() -> bool:
	var editable := _is_editable_control(target)
	var secret := _is_secret_control(target)
	var selected := _has_selection_on(target)
	var has_text := _text_length() > 0
	cut_button.visible = editable and selected and not secret
	copy_button.visible = selected and not secret
	paste_button.visible = editable
	select_all_button.visible = has_text and not _is_all_selected()
	var seen := false
	for i in _buttons.size():
		var visible_now := _buttons[i].visible
		if i > 0:
			_dividers[i - 1].visible = seen and visible_now
		if visible_now: seen = true
	if seen:
		pill.reset_size()
		var min_size := pill.get_combined_minimum_size()
		pill.size = Vector2(maxf(min_size.x, 52.0), PILL_HEIGHT)
	return seen


func _place_pill(tips: Array, tops: Array, clip: Rect2, has_sel: bool) -> void:
	var start_tip = tips[0]
	var end_tip = tips[1]
	var start_top = tops[0]
	var end_top = tops[1]
	var top := clip.position.y if start_top == null else (start_top as Vector2).y
	var bottom := clip.end.y if end_tip == null else (end_tip as Vector2).y
	var center := clip.get_center().x
	var near_end := _near_end
	var near = end_tip if near_end else start_tip
	if near == null: near = start_tip if near_end else end_tip
	if has_sel and start_tip != null and end_tip != null and is_equal_approx((start_tip as Vector2).y, (end_tip as Vector2).y):
		# Single-line selection: center the pill over the selected span.
		center = ((start_tip as Vector2).x + (end_tip as Vector2).x) * 0.5
	elif near != null:
		center = (near as Vector2).x
	var screen := _usable_screen()
	var pill_size := pill.size
	var handle_clearance := (2 * RADIUS + GAP) if has_sel else GAP
	var below := bottom + handle_clearance
	var above := top - GAP - pill_size.y
	var fits_below := below + pill_size.y <= screen.end.y
	var fits_above := above >= screen.position.y
	var y := 0.0
	if not has_sel or not near_end:
		if fits_above: y = above
		elif fits_below: y = below
	else:
		if fits_below: y = below
		elif fits_above: y = above
	if not fits_below and not fits_above:
		y = (maxf(top, clip.position.y) + minf(bottom, clip.end.y) - pill_size.y) * 0.5
	var x := clampf(center - pill_size.x * 0.5, screen.position.x + GAP, maxf(screen.position.x + GAP, screen.end.x - GAP - pill_size.x))
	pill.position = Vector2(x, clampf(y, screen.position.y, maxf(screen.position.y, screen.end.y - pill_size.y))).round()


func _usable_screen() -> Rect2:
	var screen := Rect2(Vector2.ZERO, get_viewport().get_visible_rect().size)
	if DisplayServer.has_feature(DisplayServer.FEATURE_VIRTUAL_KEYBOARD):
		var kb := DisplayServer.virtual_keyboard_get_height()
		if kb > 0:
			var scale_y := maxf(get_viewport().get_final_transform().get_scale().y, 0.001)
			screen.size.y = maxf(64.0, screen.size.y - float(kb) / scale_y)
	return screen


# --- Target introspection & coordinate mapping -------------------------------

static func _resolve_target(control: Control, selectable: Control) -> Control:
	if not is_instance_valid(control): return null
	if control is TextEdit or control is LineEdit: return control
	if "view" in control and control.view is TextEdit: return control.view
	if is_instance_valid(selectable) and "view" in selectable and selectable.view is TextEdit: return selectable.view
	return null


static func _enclosing_selectable(control: Control) -> Control:
	var node := control.get_parent()
	while node != null:
		if node.get_script() == preload("res://scenes/SelectableText.gd"): return node
		node = node.get_parent()
	return null


static func _is_editable_control(control: Control) -> bool:
	if control is TextEdit: return (control as TextEdit).editable
	if control is LineEdit: return (control as LineEdit).editable
	return false


static func _is_secret_control(control: Control) -> bool:
	return control is LineEdit and (control as LineEdit).secret


static func _has_selection_on(control: Control) -> bool:
	if control is TextEdit: return (control as TextEdit).has_selection()
	if control is LineEdit: return (control as LineEdit).has_selection()
	return false


func _selected_text() -> String:
	if target is TextEdit: return (target as TextEdit).get_selected_text()
	if target is LineEdit: return (target as LineEdit).get_selected_text()
	return ""


func _text_length() -> int:
	if target is TextEdit: return (target as TextEdit).text.length()
	if target is LineEdit: return (target as LineEdit).text.length()
	return 0


func _is_all_selected() -> bool:
	if target is TextEdit:
		var te := target as TextEdit
		if not te.has_selection(): return false
		var last := te.get_line_count() - 1
		return te.get_selection_from_line() == 0 and te.get_selection_from_column() == 0 \
			and te.get_selection_to_line() == last and te.get_selection_to_column() == te.get_line(last).length()
	if target is LineEdit:
		var le := target as LineEdit
		return le.has_selection() and le.get_selection_from_column() == 0 and le.get_selection_to_column() == le.text.length()
	return false


static func _root_transform(control: Control) -> Transform2D:
	var transform := control.get_global_transform_with_canvas()
	var viewport := control.get_viewport()
	while viewport is Window and (viewport as Window).is_embedded():
		var window := viewport as Window
		transform = Transform2D(0.0, Vector2(window.position)) * window.get_final_transform() * transform
		viewport = window.get_parent().get_viewport()
	return transform


static func _to_root(control: Control, local: Vector2) -> Vector2:
	return _root_transform(control) * local


static func _from_root(control: Control, root_point: Vector2) -> Vector2:
	return _root_transform(control).affine_inverse() * root_point


static func _mapped_rect(control: Control) -> Rect2:
	var t := _root_transform(control)
	var a := t * Vector2.ZERO
	var b := t * control.size
	return Rect2(a, Vector2.ZERO).expand(b)


func _visible_clip(control: Control) -> Rect2:
	var rect := _mapped_rect(control)
	var node := control.get_parent()
	while node != null:
		if node is Control and (node as Control).clip_contents:
			rect = rect.intersection(_mapped_rect(node as Control))
		elif node is Window and (node as Window).is_embedded():
			var w := node as Window
			var outer := w.get_parent().get_viewport()
			var pos := Vector2(w.position)
			var end := Vector2(w.position + w.size)
			while outer is Window and (outer as Window).is_embedded():
				var ow := outer as Window
				pos = Vector2(ow.position) + ow.get_final_transform() * pos
				end = Vector2(ow.position) + ow.get_final_transform() * end
				outer = ow.get_parent().get_viewport()
			rect = rect.intersection(Rect2(pos, end - pos))
		node = node.get_parent()
	return rect.intersection(Rect2(Vector2.ZERO, get_viewport().get_visible_rect().size))


func _target_in_embedded_window() -> bool:
	if not is_instance_valid(target) or not target.is_inside_tree(): return false
	var viewport := target.get_viewport()
	return viewport is Window and (viewport as Window).is_embedded()


func _endpoints() -> Dictionary:
	if target is TextEdit:
		var te := target as TextEdit
		var row_h := maxf(float(te.get_line_height()), 1.0)
		var start_pos := te.get_pos_at_line_column(te.get_selection_from_line(), te.get_selection_from_column())
		var end_pos := te.get_pos_at_line_column(te.get_selection_to_line(), te.get_selection_to_column())
		var tips: Array = [null, null]
		var tops: Array = [null, null]
		if start_pos != Vector2i(-1, -1):
			tips[0] = _to_root(te, Vector2(start_pos))
			tops[0] = _to_root(te, Vector2(start_pos.x, start_pos.y - row_h))
		if end_pos != Vector2i(-1, -1):
			tips[1] = _to_root(te, Vector2(end_pos))
			tops[1] = _to_root(te, Vector2(end_pos.x, end_pos.y - row_h))
		var scale_y := maxf(_root_transform(te).get_scale().y, 0.001)
		return {"tips": tips, "tops": tops, "row_height": row_h * scale_y}
	if target is LineEdit:
		var le := target as LineEdit
		var metrics := _line_edit_metrics(le)
		var start_x: float = metrics.origin_x + _line_edit_col_x(metrics.line, le.get_selection_from_column())
		var end_x: float = metrics.origin_x + _line_edit_col_x(metrics.line, le.get_selection_to_column())
		var top_y: float = metrics.top_y
		var bottom_y: float = metrics.bottom_y
		var scale_y := maxf(_root_transform(le).get_scale().y, 0.001)
		return {
			"tips": [_to_root(le, Vector2(start_x, bottom_y)), _to_root(le, Vector2(end_x, bottom_y))],
			"tops": [_to_root(le, Vector2(start_x, top_y)), _to_root(le, Vector2(end_x, top_y))],
			"row_height": (bottom_y - top_y) * scale_y,
		}
	return {"tips": [null, null], "tops": [null, null], "row_height": 24.0}


func _caret_endpoints() -> Dictionary:
	if target is TextEdit:
		var te := target as TextEdit
		var row_h := maxf(float(te.get_line_height()), 1.0)
		var pos := te.get_pos_at_line_column(te.get_caret_line(), te.get_caret_column())
		if pos == Vector2i(-1, -1): pos = Vector2i(int(te.size.x * 0.5), int(row_h))
		var tip := _to_root(te, Vector2(pos))
		var top := _to_root(te, Vector2(pos.x, pos.y - row_h))
		var scale_y := maxf(_root_transform(te).get_scale().y, 0.001)
		return {"tips": [tip, tip], "tops": [top, top], "row_height": row_h * scale_y}
	if target is LineEdit:
		var le := target as LineEdit
		var metrics := _line_edit_metrics(le)
		var x: float = metrics.origin_x + _line_edit_col_x(metrics.line, le.caret_column)
		var tip := _to_root(le, Vector2(x, metrics.bottom_y))
		var top := _to_root(le, Vector2(x, metrics.top_y))
		var scale_y := maxf(_root_transform(le).get_scale().y, 0.001)
		return {"tips": [tip, tip], "tops": [top, top], "row_height": (metrics.bottom_y - metrics.top_y) * scale_y}
	return {"tips": [null, null], "tops": [null, null], "row_height": 24.0}


static func _line_edit_display_text(le: LineEdit) -> String:
	if not le.secret: return le.text
	var ch := le.secret_character if not le.secret_character.is_empty() else "•"
	return ch.repeat(le.text.length())


static func _line_edit_metrics(le: LineEdit) -> Dictionary:
	var font := le.get_theme_font("font")
	var font_size := le.get_theme_font_size("font_size")
	var style := le.get_theme_stylebox("normal" if le.editable else "read_only")
	var left := style.get_margin(SIDE_LEFT) if style != null else 4.0
	var right := style.get_margin(SIDE_RIGHT) if style != null else 4.0
	var tl := TextLine.new()
	var display := _line_edit_display_text(le)
	if font != null: tl.add_string(display, font, font_size)
	var line_size := tl.get_size()
	var text_height := line_size.y if line_size.y > 0.0 else (font.get_height(font_size) if font != null else 20.0)
	var available := maxf(le.size.x - left - right, 0.0)
	var origin_x := left
	if le.alignment == HORIZONTAL_ALIGNMENT_CENTER:
		origin_x = left + maxf(0.0, (available - line_size.x) * 0.5)
	elif le.alignment == HORIZONTAL_ALIGNMENT_RIGHT:
		origin_x = left + maxf(0.0, available - line_size.x)
	origin_x += le.get_scroll_offset()
	var top_y := (le.size.y - text_height) * 0.5
	return {"line": tl, "origin_x": origin_x, "top_y": top_y, "bottom_y": top_y + text_height}


static func _line_edit_col_x(tl: TextLine, col: int) -> float:
	if col <= 0: return 0.0
	var ts := TextServerManager.get_primary_interface()
	var carets := ts.shaped_text_get_carets(tl.get_rid(), col)
	var leading: Rect2 = carets.get("leading_rect", Rect2())
	var trailing: Rect2 = carets.get("trailing_rect", Rect2())
	if leading.size != Vector2.ZERO: return leading.position.x
	if trailing.size != Vector2.ZERO: return trailing.position.x
	return tl.get_size().x


static func _line_edit_col_at(le: LineEdit, local_x: float) -> int:
	var metrics := _line_edit_metrics(le)
	var rel := local_x - float(metrics.origin_x)
	if rel <= 0.0: return 0
	var tl: TextLine = metrics.line
	if rel >= tl.get_size().x: return le.text.length()
	return clampi(tl.hit_test(rel), 0, le.text.length())


# --- Embedded-window catchers ------------------------------------------------

func _ensure_catcher(id: String) -> Window:
	if _catchers.has(id) and is_instance_valid(_catchers[id]): return _catchers[id]
	if not is_inside_tree() or not get_viewport().gui_embed_subwindows: return null
	var catcher := Window.new()
	catcher.name = "TouchSelectionCatcher_" + id
	catcher.borderless = true
	catcher.transparent = true
	catcher.transparent_bg = true
	catcher.always_on_top = true
	catcher.unfocusable = true
	catcher.wrap_controls = false
	catcher.min_size = Vector2i.ONE
	catcher.visible = false
	var area := Control.new()
	area.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	area.gui_input.connect(_catcher_input.bind(id, catcher))
	catcher.add_child(area)
	add_child(catcher)
	_catchers[id] = catcher
	return catcher


func _sync_catchers() -> void:
	var embedded := _target_in_embedded_window() and is_inside_tree() and get_viewport().gui_embed_subwindows
	var items := {
		"pill": pill if _pill_shown and pill.visible else null,
		"start": handles[0] if handles[0].visible else null,
		"end": handles[1] if handles[1].visible else null,
	}
	for id in items:
		var control: Control = items[id]
		if not embedded or control == null:
			var existing: Window = _catchers.get(id)
			if is_instance_valid(existing) and existing.visible: existing.hide()
			continue
		var catcher := _ensure_catcher(id)
		if catcher == null: continue
		var rect := control.get_global_rect()
		var pos := Vector2i(rect.position.floor())
		var ext := Vector2i((rect.end.ceil() - rect.position.floor())).max(Vector2i.ONE)
		if catcher.position != pos: catcher.position = pos
		if catcher.size != ext: catcher.size = ext
		if not catcher.visible: catcher.show()


func _catcher_input(event: InputEvent, id: String, catcher: Window) -> void:
	if event is InputEventScreenTouch:
		var root_point: Vector2 = Vector2(catcher.position) + (event as InputEventScreenTouch).position
		if id == "pill":
			if event.pressed:
				var button := _pill_button_at(root_point)
				if button != null: _pill_touch = {"finger": event.index, "button": button}
			elif _pill_touch.get("finger", -1) == event.index:
				var pressed_btn: Button = _pill_touch.button
				_pill_touch = {}
				if not event.canceled and is_instance_valid(pressed_btn) and pressed_btn.visible and pressed_btn.get_global_rect().has_point(root_point):
					_run_button(pressed_btn)
		elif id == "start" or id == "end":
			if event.pressed:
				_grab(handles[1 if id == "end" else 0], root_point, event.index)
			elif _drag.get("finger", -2) == event.index:
				_release()
		catcher.set_input_as_handled()
		return
	if event is InputEventScreenDrag:
		var root_point: Vector2 = Vector2(catcher.position) + (event as InputEventScreenDrag).position
		if _drag.get("finger", -2) == event.index:
			_move(root_point)
		catcher.set_input_as_handled()
		return
	if not (event is InputEventMouse) or event.device == -1: return
	var root_point: Vector2 = Vector2(catcher.position) + (event as InputEventMouse).position
	if id == "pill":
		if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed and not event.canceled:
			var button := _pill_button_at(root_point)
			if button != null: _run_button(button)
	elif id == "start" or id == "end":
		if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and event.pressed:
			_grab(handles[1 if id == "end" else 0], root_point, -1)
		elif event is InputEventMouseMotion and _drag.get("finger", -2) == -1:
			_move(root_point)
		elif event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed and _drag.get("finger", -2) == -1:
			_release()


# --- Input: handles, pill buttons, and global field watching -----------------

func _pill_button_at(root_point: Vector2) -> Button:
	if not _pill_shown or not pill.visible: return null
	for button in _buttons:
		if button.visible and button.get_global_rect().has_point(root_point):
			return button
	return null


func _handle_at(root_point: Vector2) -> Handle:
	for handle in handles:
		if handle.visible and handle.get_global_rect().has_point(root_point):
			return handle
	return null


func _over_overlay(root_point: Vector2) -> bool:
	if _pill_shown and pill.visible and pill.get_global_rect().has_point(root_point): return true
	return _handle_at(root_point) != null


func _run_button(button: Button) -> void:
	var action: Callable = button.get_meta(&"action")
	if action.is_valid(): action.call()


func _button_input(event: InputEvent, button: Button) -> void:
	if event is InputEventScreenTouch or (event is InputEventMouseButton and event.device != -1 and event.button_index == MOUSE_BUTTON_LEFT):
		button.accept_event()
		if not event.pressed and not event.canceled and Rect2(Vector2.ZERO, button.size).has_point(event.position):
			_run_button(button)
	elif event is InputEventMouse or event is InputEventScreenDrag:
		button.accept_event()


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
	if not is_active() or not _drag.is_empty() or not _has_selection_on(target): return
	var state := {
		"end": handle.end,
		"current_end": handle.end,
		"finger": finger,
		"offset": handle.position + handle.tip() - point,
		"point": point,
		"scrolled": 0,
	}
	if target is TextEdit:
		var te := target as TextEdit
		state.anchor_line = te.get_selection_from_line() if handle.end else te.get_selection_to_line()
		state.anchor_col = te.get_selection_from_column() if handle.end else te.get_selection_to_column()
	elif target is LineEdit:
		var le := target as LineEdit
		state.anchor_col = le.get_selection_from_column() if handle.end else le.get_selection_to_column()
	_drag = state
	_show_pill(false)


func _input(event: InputEvent) -> void:
	if _process_input(event, get_viewport(), false):
		get_viewport().set_input_as_handled()


func _event_root_point(event: InputEvent, source_viewport: Viewport, from_subwindow: bool) -> Vector2:
	var pos := Vector2.ZERO
	if event is InputEventScreenTouch: pos = (event as InputEventScreenTouch).position
	elif event is InputEventScreenDrag: pos = (event as InputEventScreenDrag).position
	elif event is InputEventMouse: pos = (event as InputEventMouse).position
	if from_subwindow and source_viewport is Window:
		return _window_to_root(source_viewport as Window, pos)
	return pos


func _process_input(event: InputEvent, source_viewport: Viewport, from_subwindow: bool) -> bool:
	if event is InputEventKey and event.pressed and event.keycode == KEY_ESCAPE and is_active():
		close()
		return false
	var has_pos := event is InputEventScreenTouch or event is InputEventScreenDrag or event is InputEventMouse
	var root_point := _event_root_point(event, source_viewport, from_subwindow) if has_pos else Vector2.ZERO
	# Active handle drag owns its contact until release.
	if not _drag.is_empty():
		var finger: int = _drag.finger
		if finger >= 0 and event is InputEventScreenDrag and event.index == finger \
				or finger < 0 and event is InputEventMouseMotion and event.device != -1:
			_move(root_point)
		elif finger >= 0 and event is InputEventScreenTouch and event.index == finger and not event.pressed \
				or finger < 0 and event is InputEventMouseButton and event.device != -1 and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed:
			_release()
		elif finger >= 0 and event is InputEventMouse and event.device == -1:
			pass
		else:
			return false
		return true

	# Active pill touch (works over embedded dialogs as well as root controls).
	if not _pill_touch.is_empty():
		var p_finger: int = _pill_touch.finger
		if event is InputEventScreenTouch and event.index == p_finger and not event.pressed:
			var pressed_btn: Button = _pill_touch.button
			_pill_touch = {}
			if not event.canceled and is_instance_valid(pressed_btn) and pressed_btn.visible and pressed_btn.get_global_rect().has_point(root_point):
				_run_button(pressed_btn)
			return true
		if event is InputEventScreenDrag and event.index == p_finger:
			return true
		if event is InputEventMouse and event.device == -1:
			return true

	# Swallow the emulated mouse release paired with a hold-selection lift so
	# Godot 4.8's TextEdit does not deselect the word we just selected.
	if _swallow_emulated_release and event is InputEventMouseButton and event.device == -1 and not event.pressed:
		_swallow_emulated_release = false
		return true

	# Swallow emulated mouse on visible overlay controls so embedded windows
	# underneath never receive the tap.
	if is_active() and event is InputEventMouse and event.device == -1 and _over_overlay(root_point):
		return true

	if event is InputEventScreenTouch:
		if event.pressed:
			_swallow_emulated_release = false
			if is_active():
				var handle := _handle_at(root_point)
				if handle != null:
					_grab(handle, root_point, event.index)
					return true
				var button := _pill_button_at(root_point)
				if button != null:
					_pill_touch = {"finger": event.index, "button": button}
					return true
				# Tapping outside the active target closes the overlay (and clears
				# read-only SelectableText selection so it does not linger).
				if not _visible_clip(target).has_point(root_point):
					var read_only_selectable := is_instance_valid(owner_selectable)
					var previous := target
					close()
					if read_only_selectable and is_instance_valid(previous) and previous is TextEdit:
						(previous as TextEdit).deselect()
			_watch_touch_begin(event.index, root_point)
		elif event.index == _watch_finger:
			if _watch_touch_end(event.canceled, root_point):
				return true
		elif is_active() and not _pill_wanted and not _await_rest and _drag.is_empty():
			target_released(target)
	elif event is InputEventScreenDrag and event.index == _watch_finger:
		if not _watch_moved and root_point.distance_to(_watch_origin) > TOUCH_SLOP:
			_watch_moved = true
			_watch_hold.stop()
	return false


func _move(point: Vector2) -> void:
	_drag.point = point
	if not is_active(): return
	var tip: Vector2 = point + _drag.offset
	var local := _from_root(target, tip)
	if target is TextEdit:
		var te := target as TextEdit
		var row_h := maxf(float(te.get_line_height()), 1.0)
		var sample := Vector2(local.x, clampf(local.y - row_h * 0.5, 0.0, maxf(te.size.y - 1.0, 0.0)))
		var cell := te.get_line_column_at_pos(Vector2i(sample))
		var m_line := clampi(cell.y, 0, te.get_line_count() - 1)
		var m_col := clampi(cell.x, 0, te.get_line(m_line).length())
		var a_line: int = _drag.anchor_line
		var a_col: int = _drag.anchor_col
		if m_line == a_line and m_col == a_col:
			var nudge := _step_text_edit(te, m_line, m_col, 1 if _drag.current_end else -1)
			m_line = nudge.y
			m_col = nudge.x
		if m_line < a_line or (m_line == a_line and m_col < a_col):
			te.select(m_line, m_col, a_line, a_col)
			_drag.current_end = false
		elif m_line > a_line or m_col > a_col:
			te.select(a_line, a_col, m_line, m_col)
			_drag.current_end = true
	elif target is LineEdit:
		var le := target as LineEdit
		var m_col := _line_edit_col_at(le, local.x)
		var a_col: int = _drag.anchor_col
		if m_col == a_col:
			var step := 1 if _drag.current_end else -1
			m_col = clampi(a_col + step, 0, le.text.length())
		if m_col < a_col:
			le.select(m_col, a_col)
			le.caret_column = m_col
			_drag.current_end = false
		elif m_col > a_col:
			le.select(a_col, m_col)
			le.caret_column = m_col
			_drag.current_end = true
	_update()


static func _step_text_edit(te: TextEdit, line: int, col: int, delta: int) -> Vector2i:
	if delta > 0:
		if col < te.get_line(line).length(): return Vector2i(col + 1, line)
		if line + 1 < te.get_line_count(): return Vector2i(0, line + 1)
	else:
		if col > 0: return Vector2i(col - 1, line)
		if line > 0: return Vector2i(te.get_line(line - 1).length(), line - 1)
	return Vector2i(col, line)


func _release() -> void:
	_near_end = bool(_drag.get("current_end", _drag.get("end", true)))
	_drag = {}
	_pill_wanted = true
	_update()


func _edge_scroll() -> void:
	var now := Time.get_ticks_msec()
	if now - int(_drag.scrolled) < SCROLL_MS: return
	var tip: Vector2 = _drag.point + _drag.offset
	var clip := _visible_clip(target)
	if target is TextEdit:
		var te := target as TextEdit
		var direction := -1 if tip.y < clip.position.y + _row + EDGE * 0.5 else (1 if tip.y > clip.end.y - EDGE else 0)
		if direction == 0: return
		_drag.scrolled = now
		if is_instance_valid(owner_selectable) and owner_selectable.fit_content:
			var list: Node = owner_selectable._enclosing_list()
			if list != null:
				var bar: ScrollBar = list.get_v_scroll_bar()
				bar.value = clampf(bar.value + direction * te.get_line_height(), 0.0, maxf(bar.max_value - bar.page, 0.0))
		else:
			var bar := te.get_v_scroll_bar()
			te.scroll_vertical = clampf(te.scroll_vertical + direction, 0.0, maxf(bar.max_value - bar.page, 0.0))
		_move(_drag.point)
	elif target is LineEdit:
		var le := target as LineEdit
		var direction := -1 if tip.x < clip.position.x + EDGE else (1 if tip.x > clip.end.x - EDGE else 0)
		if direction == 0: return
		_drag.scrolled = now
		var next_col := clampi(le.caret_column + direction, 0, le.text.length())
		le.caret_column = next_col
		var a_col: int = _drag.anchor_col
		if next_col < a_col:
			le.select(next_col, a_col)
			_drag.current_end = false
		elif next_col > a_col:
			le.select(a_col, next_col)
			_drag.current_end = true


# --- Automatic touch selection for all LineEdit / TextEdit fields ------------

func _watch_touch_begin(finger: int, root_point: Vector2) -> void:
	if _watch_finger != -1: return
	var field := _text_field_at(root_point)
	if field == null: return
	# SelectableText owns its own hold, double-tap and rubber-band scroll.
	if _enclosing_selectable(field) != null: return
	if field is LineEdit and not (field as LineEdit).selecting_enabled: return
	if field is TextEdit and not (field as TextEdit).selecting_enabled: return
	_watch_target = field
	_watch_finger = finger
	_watch_origin = root_point
	_watch_moved = false
	_watch_selected_by_hold = false
	if is_active() and target == field:
		_pill_wanted = false
		_show_pill(false)
	_watch_hold.start()


func _watch_touch_end(canceled: bool, root_point: Vector2) -> bool:
	_watch_hold.stop()
	var field := _watch_target
	var held := _watch_selected_by_hold
	_watch_target = null
	_watch_finger = -1
	_watch_selected_by_hold = false
	if held:
		_swallow_emulated_release = Input.is_emulating_mouse_from_touch()
		return true
	if canceled or not is_instance_valid(field): return false
	# Defer one frame so emulated mouse double-tap / select_all_on_focus settles.
	_check_field_selection.call_deferred(field, root_point)
	return false


func _check_field_selection(field: Control, point: Vector2) -> void:
	if not is_instance_valid(field) or not field.is_inside_tree() or not field.is_visible_in_tree(): return
	if ios_editor and ios_editor.field == field: return
	if _has_selection_on(field):
		present(field, point)


func _on_watch_hold() -> void:
	if _watch_finger == -1 or _watch_moved or not is_instance_valid(_watch_target) or not _watch_target.is_visible_in_tree():
		return
	var field := _watch_target
	if ios_editor and field.editable:
		field.grab_focus()
		ios_editor.present(field)
		ClassDB.class_call_static(&"IosTextEditor", &"show_menu")
		_watch_selected_by_hold = true
		return
	var local := _from_root(field, _watch_origin)
	_watch_selected_by_hold = true
	if field is LineEdit:
		var le := field as LineEdit
		var col := _line_edit_col_at(le, local.x)
		le.grab_focus()
		if le.text.is_empty():
			if le.editable: present_caret(le, _watch_origin)
			return
		var span := _word_span(le.text, col)
		if span.x < span.y:
			le.select(span.x, span.y)
			le.caret_column = span.y
			present(le, _watch_origin)
		elif le.editable:
			le.deselect()
			le.caret_column = col
			present_caret(le, _watch_origin)
	elif field is TextEdit:
		var te := field as TextEdit
		te.grab_focus()
		if te.text.is_empty():
			if te.editable: present_caret(te, _watch_origin)
			return
		var cell := te.get_line_column_at_pos(Vector2i(local))
		var line := clampi(cell.y, 0, te.get_line_count() - 1)
		var content := te.get_line(line)
		var span := _word_span(content, cell.x)
		if span.x < span.y:
			te.select(line, span.x, line, span.y)
			present(te, _watch_origin)
		elif te.editable:
			te.deselect()
			te.set_caret_line(line)
			te.set_caret_column(clampi(cell.x, 0, content.length()))
			present_caret(te, _watch_origin)


func _word_span(content: String, column: int) -> Vector2i:
	if content.is_empty(): return Vector2i(0, 0)
	if _words != null:
		return _words.word_range(content, clampi(column, 0, content.length() - 1))
	var index := clampi(column, 0, content.length() - 1)
	var start := index
	var end := index + 1
	while start > 0 and not content[start - 1].strip_edges().is_empty(): start -= 1
	while end < content.length() and not content[end].strip_edges().is_empty(): end += 1
	return Vector2i(start, end)


## Topmost visible `LineEdit` or `TextEdit` under `root_point` (searching
## embedded windows first, in front-to-back order, then root).
func _text_field_at(root_point: Vector2) -> Control:
	if not is_inside_tree(): return null
	var root := get_tree().root
	var subwindows := root.get_embedded_subwindows()
	for i in range(subwindows.size() - 1, -1, -1):
		var win: Window = subwindows[i]
		if not win.visible or win.unfocusable or win.get_flag(Window.FLAG_MOUSE_PASSTHROUGH): continue
		if not Rect2(Vector2(win.position), Vector2(win.size)).has_point(root_point): continue
		var hit := _find_field_in(win, root_point)
		if hit != null: return hit
		return null
	return _find_field_in(root, root_point)


func _find_field_in(node: Node, root_point: Vector2) -> Control:
	var children := node.get_children()
	for i in range(children.size() - 1, -1, -1):
		var child := children[i]
		if child == self or child is Window: continue
		if child is CanvasItem and not (child as CanvasItem).visible: continue
		if child is Control and (child as Control).clip_contents and not _mapped_rect(child as Control).has_point(root_point):
			continue
		var nested := _find_field_in(child, root_point)
		if nested != null: return nested
		if (child is LineEdit or child is TextEdit) and (child as Control).is_visible_in_tree():
			if _visible_clip(child as Control).has_point(root_point):
				return child as Control
	return null
