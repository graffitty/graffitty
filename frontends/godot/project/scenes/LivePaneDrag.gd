extends Node2D
## Move only the drawing to the receiving canvas. Input, terminal size and
## ownership stay with the source until the server commits the drop.
var source: Control
var receiver: Control
var rectangles := {}
var carried := {}
var frames := {}
var anchor := ""
var markers: Node2D
var terminals := {}
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const ViewportUpdates := preload("res://scenes/TerminalViewportUpdates.gd")

var source_tab := -1
var wire_origin := Vector2.ZERO
var wire_snapshot := Node2D.new()

## The source tab discards its retained wire entries when another tab opens.
## Preserve its draw commands before the tab hover can replace them.
static func capture_wires(view: Control, keys: Array) -> Array:
	var strokes := []
	for layer in [view.agent_links.wire_layer, view.chromium_links.wire_layer]:
		for entry in layer.get_children():
			if entry.get_meta(&"wire_pane", "") in keys and not entry.commands.is_empty() and not entry.is_queued_for_deletion():
				strokes.append({"commands": entry.commands.duplicate(), "color": entry.modulate, "material": entry.material})
	return strokes

func present(view: Control, target: Control, held: Dictionary, key: String, tab: int, strokes: Array, origin: Vector2) -> void:
	source_tab = tab
	wire_origin = origin
	if wire_snapshot.get_parent() == null:
		add_child(wire_snapshot)
		for stroke in strokes:
			var wire := preload("res://scenes/GraphWireLayer.gd").new()
			wire.frozen = true
			wire.commands = stroke.commands
			wire.modulate = stroke.color
			wire.material = stroke.material
			wire_snapshot.add_child(wire)
	source = view
	anchor = key
	rectangles = held
	if get_parent() == null:
		target.canvas_root.add_child(self)
	elif get_parent() != target.canvas_root:
		reparent(target.canvas_root, false)
	receiver = target
	if not receiver.host.presentation_changed.is_connected(_receiver_activity_changed):
		receiver.host.presentation_changed.connect(_receiver_activity_changed)
	if not is_instance_valid(markers):
		markers = preload("res://scenes/GraphWireLayer.gd").new()
		markers.overlay = source.agent_links
		markers.markers_only = true
		markers.unproject = source.agent_links.marker_layer.unproject
		add_child(markers)
	source.agent_links.drag_marker_layer = markers
	source.agent_links.drag_marker_panes = rectangles
	source.agent_links.marker_layer.queue_redraw()
	# Leave the tiling overlay above the carried panes and their controls.
	z_index = 20
	show()
	_sync()

func _process(_delta: float) -> void:
	if visible: _sync()

func _sync() -> void:
	if not is_instance_valid(source) or not is_instance_valid(receiver): return
	for key in rectangles:
		var pane: Control = source.panes.get(key)
		if not is_instance_valid(pane) or pane.size.x <= 0 or pane.size.y <= 0: continue
		var rect: Rect2 = rectangles[key]
		var mapping := Transform2D.IDENTITY.scaled(rect.size / pane.size)
		mapping.origin = rect.position
		_carry(pane, mapping * pane.get_transform().affine_inverse(), 1)
		if not pane.in_drag_preview:
			pane.in_drag_preview = true
			var pair: Dictionary = source.host.sessions.get(PaneAddress.id(key), {})
			if not pair.is_empty() and not terminals.has(pair.vp):
				terminals[pair.vp] = pair.term
				ViewportUpdates.retain_live(pair.vp)
				ViewportUpdates.set_drag_visible(pair.vp, receiver.host.presentation_active)
				if pair.term.has_signal("frame_changed"): pair.term.frame_changed.connect(_refresh_receiver)
			pane._resize_terminal_preview()
		if pane.video_layer: pane.set_video_layer(false)
		_sync_frame(pane, rect)
		var delta := rect.position - pane.position
		var offset := Transform2D(0.0, delta)
		var strip: Control = source.status_strips.get(key)
		if is_instance_valid(strip): _carry(strip, offset, 2)
		for button: Button in source.agent_links.ports.get(key, {}).values():
			if not button.visible: continue
			var at: Vector2 = button.get_meta("sheet_anchor") + delta
			var local: Vector2 = receiver.view_point(at)
			var unit: Vector2 = receiver.canvas_point_at(local + Vector2.ONE) - receiver.canvas_point_at(local)
			var port := Transform2D.IDENTITY.scaled(unit)
			port.origin = at - button.size * unit * 0.5
			_carry(button, port * button.get_transform().affine_inverse(), 2)
	if not source.panes.has(anchor): return
	var translation := Transform2D(0.0, rectangles[anchor].position - source.panes[anchor].position)
	if not markers.transform.is_equal_approx(translation): markers.transform = translation
	wire_snapshot.visible = source.host.workspace_layout.active != source_tab
	wire_snapshot.position = rectangles[anchor].position - wire_origin
	if wire_snapshot.visible: return
	for layer in [source.agent_links.wire_layer, source.chromium_links.wire_layer]:
		for entry in layer.get_children():
			if rectangles.has(entry.get_meta(&"wire_pane", "")):
				_carry(entry, translation, 0)

## A hidden Control no longer draws its children. Give the receiving canvas
## its own visible controls while sampling the same live terminal or browser.
func _sync_frame(pane: Control, rect: Rect2) -> void:
	var frame: Control = frames.get(pane)
	if pane.is_visible_in_tree():
		if is_instance_valid(frame) and frame.visible:
			frame.hide()
			RenderingServer.canvas_item_set_visible(pane.get_canvas_item(), true)
		return
	if not is_instance_valid(frame):
		frame = pane.still_copy(true)
		frame.z_index = 1
		add_child(frame)
		frames[pane] = frame
	frame.show()
	frame.position = rect.position
	frame.scale = rect.size / pane.size
	var content: TextureRect = frame.get_meta(&"live_content")
	var browser: Node = pane.host.chromiums.get(PaneAddress.id(pane.key))
	if is_instance_valid(browser):
		content.texture = browser.texture if browser.captured_page_id == browser.selected_page_id else null
	else:
		content.texture = pane.texture.texture
	RenderingServer.canvas_item_set_visible(pane.get_canvas_item(), false)

func _carry(item: CanvasItem, mapping: Transform2D, depth: int) -> void:
	var proxy: Node2D = carried.get(item)
	if proxy == null:
		proxy = Node2D.new()
		add_child(proxy)
		proxy.z_index = depth
		carried[item] = proxy
		RenderingServer.canvas_item_set_parent(item.get_canvas_item(), proxy.get_canvas_item())
	if not proxy.transform.is_equal_approx(mapping): proxy.transform = mapping

func _refresh_receiver() -> void:
	if is_instance_valid(receiver): preload("res://scenes/RenderUpdates.gd").prepare(receiver.canvas)

func _receiver_activity_changed() -> void:
	for viewport in terminals:
		if is_instance_valid(viewport): ViewportUpdates.set_drag_visible(viewport, receiver.host.presentation_active)

func _exit_tree() -> void:
	if is_instance_valid(receiver) and receiver.host.presentation_changed.is_connected(_receiver_activity_changed):
		receiver.host.presentation_changed.disconnect(_receiver_activity_changed)
	for viewport in terminals:
		var term: Variant = terminals[viewport]
		if is_instance_valid(term) and term.has_signal("frame_changed") and term.frame_changed.is_connected(_refresh_receiver):
			term.frame_changed.disconnect(_refresh_receiver)
		if is_instance_valid(viewport):
			ViewportUpdates.set_drag_visible(viewport, false)
			ViewportUpdates.release_live(viewport)
	terminals.clear()
	if is_instance_valid(source) and source.agent_links.drag_marker_layer == markers:
		source.agent_links.drag_marker_layer = null
		source.agent_links.drag_marker_panes = {}
		source.agent_links.marker_layer.queue_redraw()
	for item in carried:
		if is_instance_valid(item) and item.is_inside_tree():
			if "in_drag_preview" in item:
				RenderingServer.canvas_item_set_visible(item.get_canvas_item(), item.visible)
				item.in_drag_preview = false
				item._resize_terminal_preview()
			var parent: CanvasItem = item.get_parent() as CanvasItem
			if is_instance_valid(parent):
				RenderingServer.canvas_item_set_parent(item.get_canvas_item(), parent.get_canvas_item())
		carried[item].queue_free()
	carried.clear()
	for frame in frames.values():
		frame.hide()
		frame.queue_free()
	frames.clear()

func finish() -> void:
	hide()
	if get_parent() != null: get_parent().remove_child(self)
	queue_free()
