extends "res://scenes/TabStrip.gd"

var _narrow_width: float = _tab_strip_core.chromium_narrow_width()


## Chromium metadata adapter; dragging, layout and controls are shared.
func _init() -> void:
	tab_theme_type = "ChromiumTab"
	connected_tabs = true
	connected_text_outline = false
	maximum_tab_width = 240.0
	minimum_tab_width = 64.0
	layout_changed.connect(_sync_scroll_extent)


## Preserve the native scroll range until the closing tab and its gap collapse.
## Navigation owns the plus button. Inline strips still need its extra width.
func _sync_scroll_extent() -> void:
	if plus.get_parent() == row: return
	var samples := PackedVector2Array()
	if _resizing_tabs:
		for id in ids:
			samples.append(Vector2(buttons[id].size.x, 0.0))
		for view: Control in _closing_tabs:
			var elapsed := _bounds_animations[view].elapsed if _bounds_animations.has(view) else 0.0
			samples.append(Vector2(view.size.x, elapsed))
	var limit: float = _tab_strip_core.chromium_scroll_limit(ids.size(), _tab_width, size.x, samples)
	row.custom_minimum_size.x = size.x + limit


func _fit_button(button: Button, width: float, height: float) -> void:
	# Chromium's Tab::UpdateIconVisibility prioritizes the active close button;
	# narrow inactive tabs retain their favicon. Overflow and dragging stay in
	# the same TabStrip/TabStripNavigation used by workspace tabs.
	var narrow := width < _narrow_width
	button.text = "" if narrow else str(button.get_meta("title", ""))
	button.icon_alignment = HORIZONTAL_ALIGNMENT_CENTER if narrow and not button.button_pressed else HORIZONTAL_ALIGNMENT_LEFT
	var left := 6.0 if narrow else 10.0
	var right := 6.0 if narrow and not button.button_pressed else (30.0 if narrow or button.get_meta("close_reserved", true) else 10.0)
	for state in ["normal", "hover", "pressed", "hover_pressed", "disabled"]:
		var style: StyleBox = button.get_theme_stylebox(state)
		if style.content_margin_left != left or style.content_margin_right != right:
			style = style.duplicate()
			style.content_margin_left = left
			style.content_margin_right = right
			button.add_theme_stylebox_override(state, style)
	super._fit_button(button, width, height)


func _update_close_visibility(button: Button, pointer_over := false) -> void:
	if not is_instance_valid(button) or button.is_queued_for_deletion() or button.get_meta("closing", false):
		return
	var close: Button = button.get_node("Close")
	var hovered := pointer_over or button.is_hovered() or close.is_hovered()
	var touch := preload("res://scenes/input/InteractionProfile.gd").touch_controls()
	var has_item := int(button.get_meta("item", {}).get("id", 0)) >= -1
	var visible: bool = has_item and _tab_strip_core.chromium_close_visible(
		button.size.x,
		minimum_tab_width,
		button.button_pressed,
		hovered,
		touch,
	)
	close.visible = visible
	if button.size.x >= _narrow_width and visible != button.get_meta("close_reserved", true):
		button.set_meta("close_reserved", visible)
		_apply_title_margins(button, false)


## Chromium tabs only reorder: their leading edge crosses the neighbour's
## midpoint, regardless of where inside the tab the pointer grabbed it.
func _placement(x: float, others: Array, gap: int) -> Dictionary:
	var index: int = _tab_strip_core.midpoint_drop_slot(x, _grab_offset, others.size(), _tab_width, gap)
	return { "index": index, "hover": -1 }


func _update_icon(button: Button, page: Dictionary) -> void:
	var id := int(page.id)
	button.tooltip_text = str(page.get("title", tr("New tab"))) + "\n" + str(page.get("url", ""))
	var key := "loading" if page.get("loading", false) else str(page.get("favicon", ""))
	if _icon_keys.get(id, "!") == key:
		return
	_icon_keys[id] = key
	if icon_factory.is_valid():
		button.icon = icon_factory.call("reload" if key == "loading" else "globe")
	if not key.is_empty() and key != "loading" and key.length() < 45000:
		var image := Image.new()
		if image.load_png_from_buffer(Marshalls.base64_to_raw(key)) == OK:
			image.resize(32, 32, Image.INTERPOLATE_LANCZOS)
			button.icon = ImageTexture.create_from_image(image)
