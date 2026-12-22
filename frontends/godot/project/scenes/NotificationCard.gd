extends PanelContainer
## Native 2D card inspired by nvim-notify's colored border/title hierarchy.
const DesktopText := preload("res://scenes/DesktopText.gd")
signal dismissed
## Dragged right past the threshold, or flicked right: the overlay flies it off.
signal swiped
const MARGIN := 14.0
## Movement before a press becomes a drag, so a tap on the text stays a tap.
const DRAG_SLOP := 8.0
const COLORS := {"info": Color("7aa2f7"), "success": Color("9ece6a"), "warning": Color("e0af68"), "error": Color("f7768e")}
var entry: Dictionary
var remaining := 0.0
var leaving := false
var animation: Tween
var motion: Tween
## History text selects like a terminal; a toast's text is not selectable.
var body: Control
var title := Label.new()
var count_label: Label
var stamp: Label
var is_history := false
var retry_button: Button
const UploadProgressBar := preload("res://scenes/UploadProgressBar.gd")
var progress_bar: UploadProgressBar
var progress_label: Label
var mark: Mark
var dragging := false
var _press_x := NAN
var _drag_origin := 0.0
var _flick := 0.0
var _last_motion := 0
## The frame of the latest motion event; polling fills only frames without one.
var _motion_frame := -1

class Mark extends Control:
	var tint := Color.WHITE
	var level := "info"
	func _draw() -> void:
		var center := size * 0.5
		draw_arc(center, 8, 0, TAU, 32, tint, 1.7, true)
		if level == "success":
			draw_polyline(PackedVector2Array([center + Vector2(-4, 0), center + Vector2(-1, 3), center + Vector2(4, -3)]), tint, 1.7, true)
		else:
			draw_line(center + Vector2(0, -1), center + Vector2(0, 4), tint, 1.7, true)
			draw_circle(center + Vector2(0, -4), 1, tint)

func configure(value: Dictionary, history := false) -> void:
	entry = value
	is_history = history
	remaining = float(value.timeout)
	mouse_filter = Control.MOUSE_FILTER_STOP
	var accent: Color = COLORS.get(value.level, COLORS.info)
	var style := StyleBoxFlat.new()
	style.bg_color = Color("1a1e29")
	style.border_color = Color(accent, 0.55)
	style.set_border_width_all(1)
	style.border_width_left = 3
	style.set_corner_radius_all(9)
	style.set_content_margin_all(MARGIN)
	style.shadow_color = Color(0, 0, 0, 0.22)
	style.shadow_size = 10
	add_theme_stylebox_override("panel", style)
	var column := VBoxContainer.new()
	column.add_theme_constant_override("separation", 8)
	add_child(column)
	var heading := HBoxContainer.new()
	heading.add_theme_constant_override("separation", 10)
	column.add_child(heading)
	var icon := Mark.new()
	mark = icon
	icon.tint = accent
	icon.level = value.level
	icon.custom_minimum_size = Vector2(22, 22)
	icon.mouse_filter = Control.MOUSE_FILTER_IGNORE
	heading.add_child(icon)
	title.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
	title.add_theme_color_override("font_color", accent)
	title.add_theme_font_size_override("font_size", DesktopText.size(17))
	title.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	title.clip_text = true
	title.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	heading.add_child(title)
	if history:
		if value.has("count"):
			count_label = Label.new()
			heading.add_child(count_label)
		stamp = Label.new()
		stamp.add_theme_color_override("font_color", Color("9aa5bd"))
		stamp.add_theme_font_size_override("font_size", DesktopText.size(12))
		heading.add_child(stamp)
	else:
		var close := Button.new()
		close.text = "×"
		close.accessibility_name = tr("Dismiss")
		close.flat = true
		close.focus_mode = Control.FOCUS_NONE
		close.custom_minimum_size = Vector2(44, 44) if preload("res://scenes/input/InteractionProfile.gd").touch_controls() else Vector2(30, 30)
		close.pressed.connect(func(): dismissed.emit())
		heading.add_child(close)
		heading.resized.connect(_balance_top.bind(heading))
		# A touch on the toast drags the toast; the workspace must not pan too.
		add_to_group(&"touch_chrome")
	if history:
		# The history list scrolls; the text grows to fit inside it.
		body = preload("res://scenes/SelectableText.gd").new()
		body.fit_content = true
		body.set_font_color(Color("cdd6ed"))
		body.view.add_theme_font_size_override("font_size", DesktopText.size(15))
	else:
		var label := RichTextLabel.new()
		label.bbcode_enabled = false
		label.fit_content = true
		label.scroll_active = false
		label.add_theme_color_override("default_color", Color("cdd6ed"))
		label.add_theme_font_size_override("normal_font_size", DesktopText.size(15))
		label.mouse_filter = Control.MOUSE_FILTER_PASS
		body = label
	body.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
	column.add_child(body)
	if value.has("retry"):
		retry_button = Button.new()
		retry_button.text = "Retry"
		retry_button.focus_mode = Control.FOCUS_NONE
		retry_button.pressed.connect(func():
			if not entry.resolved and entry.retry.is_valid(): entry.retry.call())
		column.add_child(retry_button)
	if value.has("progress"):
		progress_bar = UploadProgressBar.new()
		progress_bar.show_percentage = false
		progress_bar.custom_minimum_size.y = 10
		column.add_child(progress_bar)
		progress_label = Label.new()
		progress_label.add_theme_font_size_override("font_size", DesktopText.size(13))
		column.add_child(progress_label)
	refresh()

## The close button's touch target is taller than the title. Let it reach into
## the top padding so the title sits as far from the top as the text from the bottom.
func _balance_top(heading: Control) -> void:
	var natural := maxf(mark.custom_minimum_size.y, title.get_combined_minimum_size().y)
	var top := maxf(2.0, MARGIN - (heading.size.y - natural) * 0.5)
	var style := get_theme_stylebox("panel") as StyleBoxFlat
	if not is_equal_approx(style.content_margin_top, top): style.content_margin_top = top

func _gui_input(event: InputEvent) -> void:
	if is_history or leaving: return
	# Touch arrives as emulated mouse input, so one path serves both.
	if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT:
		if event.pressed:
			_press_x = event.global_position.x
			_drag_origin = position.x
			_flick = 0.0
			_last_motion = Time.get_ticks_msec()
			# Workspace gestures may take the motion events before the GUI does,
			# so the card also reads the pointer every frame until release.
			set_process(true)
		elif not is_nan(_press_x):
			_finish_press()
			accept_event()
	elif event is InputEventMouseMotion and not is_nan(_press_x):
		_motion_frame = Engine.get_process_frames()
		_follow(event.global_position.x)
		if dragging: accept_event()

func _process(_delta: float) -> void:
	if is_nan(_press_x) or leaving:
		set_process(false)
		return
	if not Input.is_mouse_button_pressed(MOUSE_BUTTON_LEFT):
		_finish_press()
		return
	if _motion_frame != Engine.get_process_frames(): _follow(get_global_mouse_position().x)

## Moves the card with the pointer from the first frame past the slop.
func _follow(pointer_x: float) -> void:
	var travel := pointer_x - _press_x
	if not dragging and absf(travel) < DRAG_SLOP: return
	if not dragging:
		dragging = true
		if motion != null: motion.kill()
		if animation != null: animation.kill()
	# Rightward follows the finger; leftward resists like an iOS banner.
	var offset := travel if travel > 0.0 else travel * 0.2
	var target := _drag_origin + offset
	if is_equal_approx(target, position.x): return
	var now := Time.get_ticks_msec()
	_flick = (target - position.x) / maxf(0.001, (now - _last_motion) / 1000.0)
	_last_motion = now
	position.x = target
	modulate.a = 1.0 - 0.6 * clampf(offset / maxf(size.x, 1.0), 0.0, 1.0)

func _finish_press() -> void:
	_press_x = NAN
	set_process(false)
	if dragging:
		dragging = false
		_release_drag()

func _release_drag() -> void:
	var offset := position.x - _drag_origin
	if offset > size.x * 0.35 or (offset > DRAG_SLOP and _flick > 900.0 and Time.get_ticks_msec() - _last_motion < 120):
		swiped.emit()
		return
	if animation != null: animation.kill()
	animation = create_tween().set_parallel(true)
	animation.tween_property(self, "position:x", _drag_origin, 0.22).set_trans(Tween.TRANS_CUBIC).set_ease(Tween.EASE_OUT)
	animation.tween_property(self, "modulate:a", 1.0, 0.22)

func refresh() -> void:
	if retry_button != null: retry_button.visible = not entry.resolved and entry.retry.is_valid()
	if stamp != null: stamp.text = str(entry.time).substr(11)
	if count_label != null:
		count_label.visible = entry.count > 1
		count_label.text = tr("(x%d)") % entry.count
	remaining = float(entry.timeout)
	var accent: Color = COLORS.get(entry.level, COLORS.info)
	(get_theme_stylebox("panel") as StyleBoxFlat).border_color = Color(accent, 0.55)
	title.add_theme_color_override("font_color", accent)
	mark.tint = accent
	mark.level = entry.level
	mark.queue_redraw()
	if progress_bar != null:
		var progress: Dictionary = entry.progress
		var total := maxi(0, int(progress.total))
		var received := clampi(int(progress.received), 0, total)
		var percent := 100.0 if total == 0 and progress.state == "complete" else (100.0 * received / total if total > 0 else 0.0)
		progress_bar.tint = accent
		progress_bar.receiving = progress.state == "receiving"
		progress_bar.value = percent
		progress_label.text = "%s / %s · %d%%" % [String.humanize_size(received), String.humanize_size(total), floori(percent)]
	_refresh_text()

func _refresh_text() -> void:
	var sources: Dictionary = entry.get("localization", {})
	title.text = tr(str(sources.title)) if sources.has("title") else str(entry.title)
	var content := str(entry.body)
	if sources.has("body"):
		content = tr(str(sources.body))
		var args: Array = sources.get("args", [])
		if not args.is_empty(): content = content % args
	if entry.has("faults"):
		var targets := {"recovery": "Session recovery", "layout": "Workspace layout", "checkpoint": "Checkpoints"}
		var lines := PackedStringArray()
		if not content.is_empty(): lines.append(content)
		for key in entry.faults:
			var reason := "Storage quota exceeded" if entry.faults[key] == "quota" else "Storage full"
			lines.append("%s · %s" % [tr(targets[key]), tr(reason)])
		content = "\n".join(lines)
	body.text = content if is_history or content.length() <= 500 else content.left(500) + "…"

func _notification(what: int) -> void:
	if what == NOTIFICATION_TRANSLATION_CHANGED and not entry.is_empty(): _refresh_text()
