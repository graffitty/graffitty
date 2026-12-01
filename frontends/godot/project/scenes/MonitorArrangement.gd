extends AcceptDialog
var group: Node
var board := Board.new()

func _ready() -> void:
	title = tr("Monitor Extension")
	ok_button_text = tr("Done")
	transient = true
	confirmed.connect(queue_free)
	canceled.connect(queue_free)
	var layout := VBoxContainer.new()
	add_child(layout)
	var snap := CheckBox.new()
	snap.text = tr("Snap monitor edges")
	snap.button_pressed = group.config.get_value(group.profile, "snap", true)
	var hint := Label.new()
	hint.text = tr("Drag displays to arrange them. The white bar marks the main view.")
	hint.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	layout.add_child(hint)
	layout.add_child(snap)
	board.group = group
	board.snap = snap.button_pressed
	board.custom_minimum_size = Vector2(450, 200)
	board.size_flags_vertical = Control.SIZE_EXPAND_FILL
	layout.add_child(board)
	snap.toggled.connect(func(value):
		board.snap = value
		group.config.set_value(group.profile, "snap", value)
		group.config.save(group.path()))
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size.y = 88
	layout.add_child(scroll)
	var grid := GridContainer.new()
	grid.columns = 2
	scroll.add_child(grid)
	for index in group.rectangles:
		var window: Window = group.window_for(index)
		if not window.has_meta(&"list_dock_space"): continue
		for panel: Control in window.get_meta(&"list_dock_space").panels:
			if not is_instance_valid(panel.dialog): continue
			var label := Label.new()
			label.text = tr(panel.dialog.title)
			grid.add_child(label)
			var select := OptionButton.new()
			grid.add_child(select)
			select.accessibility_name = label.text
			for target: int in group.rectangles:
				select.add_item(str(target + 1), target)
			select.select(select.get_item_index(index))
			select.item_selected.connect(func(item):
				if not is_instance_valid(panel):
					select.disabled = true
					return
				if not group.move_panel(panel, group.window_for(select.get_item_id(item))):
					var current: int = group.primary if panel.get_window() == group.owner_window else group.windows.find_key(panel.get_window())
					select.select(select.get_item_index(current)))
	var stop := add_button(tr("Stop extending"), true)
	stop.pressed.connect(group.stop)

class Board extends Control:
	var group: Node
	var snap := true
	var drag := -1
	var start := Vector2.ZERO
	var original := Vector2.ZERO
	var preview_origin := Vector2.ZERO
	var factor := 1.0
	var offset := Vector2.ZERO
	func _draw() -> void:
		if group.rectangles.is_empty(): return
		if drag < 0:
			var extent: Rect2 = group.bounds
			factor = minf((size.x - 64) / extent.size.x, (size.y - 48) / extent.size.y)
			offset = size * 0.5 - extent.get_center() * factor
		for index: int in group.rectangles:
			var rect: Rect2 = group.rectangles[index]
			if index == drag: rect.position = preview_origin
			var preview := Rect2(offset + rect.position * factor, rect.size * factor)
			draw_rect(preview, Color("314b68") if index == group.primary else Color("38404c"))
			draw_rect(preview, Color("adc7e3"), false, 2)
			if index == group.primary:
				draw_line(preview.position, preview.position + Vector2(preview.size.x, 0), Color.WHITE, 5)
			draw_string(ThemeDB.fallback_font, preview.get_center() + Vector2(-12, 6), str(index + 1))
	func _gui_input(event: InputEvent) -> void:
		if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT:
			if event.pressed:
				var point: Vector2 = (event.position - offset) / factor
				for index: int in group.rectangles:
					if index != group.primary and group.rectangles[index].has_point(point):
						drag = index
						start = event.position
						original = group.rectangles[index].position
						preview_origin = original
						break
			elif drag >= 0:
				var rect: Rect2 = group.rectangles[drag]
				rect.position = preview_origin
				var overlaps := false
				for index in group.rectangles:
					if index != drag and rect.intersects(group.rectangles[index]): overlaps = true
				if not overlaps:
					group.config.set_value(group.profile, str(drag), preview_origin)
					group.config.save(group.path())
					group.refresh()
				drag = -1
				queue_redraw()
			accept_event()
		elif event is InputEventMouseMotion and drag >= 0:
			var rect: Rect2 = group.rectangles[drag]
			rect.position = original + (event.position - start) / factor
			if snap: rect.position = snapped_origin(rect, group.rectangles, drag, 8 / factor)
			preview_origin = rect.position.round()
			queue_redraw()
			accept_event()

	static func snapped_origin(rect: Rect2, rectangles: Dictionary, moving: int, distance: float) -> Vector2:
		var best := Vector2(distance, distance)
		var origin := rect.position
		for index in rectangles:
			if index == moving: continue
			var other: Rect2 = rectangles[index]
			for axis in 2:
				var cross := 1 - axis
				if rect.end[cross] < other.position[cross] - distance or rect.position[cross] > other.end[cross] + distance: continue
				for edge in [other.end[axis], other.position[axis] - rect.size[axis], other.position[axis], other.end[axis] - rect.size[axis]]:
					var delta := absf(edge - rect.position[axis])
					if delta < best[axis]:
						best[axis] = delta
						origin[axis] = edge
		return origin
