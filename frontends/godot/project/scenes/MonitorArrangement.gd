extends AcceptDialog
var group: Node
var board := Board.new()

func _ready() -> void:
	title = tr("Monitor Extension")
	ok_button_text = tr("Done")
	transient = true
	unresizable = false
	confirmed.connect(queue_free)
	canceled.connect(queue_free)
	var layout := VBoxContainer.new()
	add_child(layout)
	var snap := CheckBox.new()
	snap.text = tr("Snap monitor edges")
	snap.button_pressed = group.config.get_value(group.profile, "snap", true)
	layout.add_child(snap)
	board.group = group
	board.snap = snap.button_pressed
	board.custom_minimum_size = Vector2(420, 260)
	board.size_flags_vertical = Control.SIZE_EXPAND_FILL
	layout.add_child(board)
	snap.toggled.connect(func(value):
		board.snap = value
		group.config.set_value(group.profile, "snap", value)
		group.config.save(group.path()))
	var stop := add_button(tr("Stop extending"), true)
	stop.pressed.connect(group.stop)

class Board extends Control:
	var group: Node
	var snap := true
	var drag := -1
	var start := Vector2.ZERO
	var original := Vector2.ZERO
	var initial_offsets := {}
	var initial_rectangles := {}
	var initial_offset := Vector2.ZERO
	var factor := 1.0
	var offset := Vector2.ZERO
	func _draw() -> void:
		var rectangles := display_rects()
		if rectangles.is_empty(): return
		if drag < 0:
			var extent: Rect2 = rectangles.values()[0]
			for rect: Rect2 in rectangles.values(): extent = extent.merge(rect)
			factor = minf((size.x - 64) / extent.size.x, (size.y - 48) / extent.size.y)
			offset = size * 0.5 - extent.get_center() * factor
		for index: int in rectangles:
			var rect: Rect2 = rectangles[index]
			var preview := Rect2(offset + rect.position * factor, rect.size * factor)
			draw_rect(preview, Color("38404c"))
			draw_rect(preview, Color("adc7e3"), false, 2)
			draw_string(ThemeDB.fallback_font, preview.get_center() + Vector2(-12, 6), str(index + 1))
	func _gui_input(event: InputEvent) -> void:
		if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT:
			if event.pressed:
				var point: Vector2 = (event.position - offset) / factor
				var rectangles := display_rects()
				var order: Array = rectangles.keys()
				order.reverse()
				for index: int in order:
					if rectangles[index].has_point(point):
						drag = index
						start = event.position
						original = rectangles[index].position
						begin_move()
						initial_rectangles = rectangles.duplicate()
						initial_offset = offset
						break
			elif drag >= 0:
				finish_move()
				drag = -1
				queue_redraw()
			accept_event()
		elif event is InputEventMouseMotion and drag >= 0:
			var rect: Rect2 = initial_rectangles[drag]
			rect.position = original + (event.position - start) / factor
			if snap: rect.position = snapped_origin(rect, initial_rectangles, drag, 8 / factor)
			var travel := (rect.position - original).round()
			move_rect(travel)
			queue_redraw()
			accept_event()

	func display_rects() -> Dictionary:
		return group.rectangles

	func begin_move() -> void:
		initial_offsets = group.placement_offsets.duplicate()

	func finish_move() -> void:
		group.config.set_value(group.profile, "window_offsets", group.placement_offsets.duplicate())
		group.config.save(group.path())

	func move_rect(travel: Vector2) -> void:
		if drag == group.primary:
			# The workspace origin stays at the main window. Move its neighbors relative to it.
			for index in group.windows:
				group.placement_offsets[index] = Vector2(initial_offsets.get(index, Vector2.ZERO)) - travel
			offset = initial_offset + travel * factor
		else:
			group.placement_offsets[drag] = Vector2(initial_offsets.get(drag, Vector2.ZERO)) + travel
		group.refresh()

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
