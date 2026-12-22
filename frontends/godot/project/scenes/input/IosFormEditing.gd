extends Node
## The focused form field uses UIKit for input, selection and the system edit menu.

var field: Control
var last_text := ""
var last_secret := false
var last_layout := []


func _ready() -> void:
	add_to_group(&"ios_form_editors")


func dismiss() -> void:
	if is_instance_valid(field): field.release_focus()


func watch(node: Node) -> void:
	if not (node is LineEdit or node is TextEdit): return
	if not node.virtual_keyboard_enabled: return
	node.virtual_keyboard_enabled = false
	node.focus_entered.connect(present.bind(node), CONNECT_DEFERRED)
	node.focus_exited.connect(_focus_lost.bind(node))
	if node.has_focus(): present.call_deferred(node)


func _focus_lost(node: Control) -> void:
	if field == node: _close()


func _close() -> void:
	ClassDB.class_call_static(&"IosTextEditor", &"close")
	field = null
	last_text = ""
	last_layout.clear()
	set_process(false)


func _exit_tree() -> void:
	if is_instance_valid(field): _close()


func present(node: Control) -> void:
	if not is_instance_valid(node) or not node.is_inside_tree() or not node.has_focus() or not node.editable: return
	if field == node: return
	if is_instance_valid(field): _close()
	field = node
	last_text = field.text
	last_secret = field is LineEdit and field.secret
	var start: int
	var end: int
	if field is LineEdit:
		start = field.get_selection_from_column() if field.has_selection() else field.caret_column
		end = field.get_selection_to_column() if field.has_selection() else start
	else:
		start = _offset(field.get_caret_line(), field.get_caret_column())
		end = start
		if field.has_selection():
			start = _offset(field.get_selection_from_line(), field.get_selection_from_column())
			end = _offset(field.get_selection_to_line(), field.get_selection_to_column())
	ClassDB.class_call_static(&"IosTextEditor", &"open", get_instance_id(), field is TextEdit, true,
			field.virtual_keyboard_type if field is LineEdit else 1, last_secret, last_text,
			field.placeholder_text, start, end, field.max_length if field is LineEdit else 0)
	set_process(true)
	_process(0)


func _offset(line: int, column: int) -> int:
	var offset := column
	for n in line: offset += field.get_line(n).length() + 1
	return offset


func _process(_delta: float) -> void:
	if not is_instance_valid(field) or not field.is_visible_in_tree() or not field.get_window().visible or not field.has_focus() or field.get_last_exclusive_window() != field.get_window():
		_close()
		return
	var secret: bool = field is LineEdit and field.secret
	if last_text != field.text or secret != last_secret:
		last_text = field.text
		last_secret = secret
		ClassDB.class_call_static(&"IosTextEditor", &"set_value", last_text, secret)
	var overlay := get_parent()
	var transform: Transform2D = get_tree().root.get_final_transform() * overlay._root_transform(field)
	var local := Rect2(Vector2.ZERO, field.size)
	if field is LineEdit and field.right_icon:
		local.size.x -= field.right_icon.get_width() + 8
	var frame := transform * local
	var clip := frame.intersection(get_tree().root.get_final_transform() * Rect2(overlay._visible_clip(field)))
	var font := field.get_theme_font_size(&"font_size") * transform.get_scale().y
	var layout := [frame, clip, font, field.get_theme_color(&"font_color").to_rgba32()]
	if layout != last_layout:
		last_layout = layout
		ClassDB.class_call_static(&"IosTextEditor", &"layout", frame, clip, font, layout[3])


func native_event(action: int, value: String, start: int, end: int) -> void:
	if not is_instance_valid(field): return
	var target := field
	last_text = value
	var changed: bool = target.text != value
	if changed: target.text = value
	if target is LineEdit:
		target.caret_column = end
		if start < end: target.select(start, end)
		else: target.deselect()
		if changed: target.text_changed.emit(value)
		if action == 1 and is_instance_valid(target) and target.has_focus():
			var viewport := target.get_viewport()
			for down in [true, false]:
				var enter := InputEventKey.new()
				enter.keycode = KEY_ENTER
				enter.pressed = down
				viewport.push_input(enter)
	else:
		var a := value.left(start).split("\n")
		var b := value.left(end).split("\n")
		target.set_caret_line(b.size() - 1)
		target.set_caret_column(b[-1].length())
		if start < end: target.select(a.size() - 1, a[-1].length(), b.size() - 1, b[-1].length())
		else: target.deselect()
		if changed: target.text_changed.emit()
