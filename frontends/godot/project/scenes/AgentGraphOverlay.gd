extends Control
## Screen-space ports and wires on the actual terminal panes; no separate graph window.
var graph: Node:
	set(value):
		if graph == value: return
		if is_instance_valid(graph) and graph.message_transferred.is_connected(_message_transferred):
			graph.message_transferred.disconnect(_message_transferred)
			graph.message_rejected.disconnect(_message_rejected)
			graph.changed.disconnect(_graph_changed)
		graph = value
		pulses.clear()
		queued_routes.clear()
		_sheet_link_indices.clear()
		_reroute_stems_key.clear()
		_reroute_stems.clear()
		if is_instance_valid(graph):
			graph.message_transferred.connect(_message_transferred)
			graph.message_rejected.connect(_message_rejected)
			graph.changed.connect(_graph_changed)
		_graph_changed()
		redraw()
var pulses: Array[Dictionary] = []
var waiting: Dictionary = {}
var queued_routes: Dictionary = {}
var blink_time := 0.0
const BLINK_REDRAW_INTERVAL := 1.0 / 30.0
var _blink_redraw_accum := 0.0
const QueueInspector := preload("res://scenes/GraphQueueInspector.gd")
const Geometry := preload("res://scenes/GraphLinkGeometry.gd")
const Topology := preload("res://scenes/GraphVisualTopology.gd")
var links: Array:
	get:
		var projected: Array = []
		for link in sheet_links: projected.append(_screen_link(link))
		return projected
var _screen_cache := {}
var sheet_links: Array = []
var _sheet_link_indices := {}
var _reroute_stems_key: Array = []
var _reroute_stems: Array = []
var reroute_stem_rebuilds := 0
# Retained routing/paint live on the sheet; screen copies serve input/markers.
var sheet_geometry := false
var sheet_sockets := {}
# Presentation only: real sockets/edges remain available for delivery and editing.
var compact_nodes := {}
# The graph compact_nodes was measured for. Membership never carries over to
# another graph; nodes that left the view lose theirs on the next sync.
var _compact_graph := 0
var compact_bundles := {}
var socket_index := [{}, {}]
var marker_layer := preload("res://scenes/GraphWireLayer.gd").new()
var socket_layer := preload("res://scenes/GraphWireLayer.gd").new()
var ports: Dictionary = {}
var wire_layer := preload("res://scenes/GraphWireLayer.gd").new()
var tools := preload("res://scenes/GraphWorkspaceTools.gd").new()
var editing := false
var port_opacity := 0.0:
	set(value):
		if port_opacity == value: return
		port_opacity = value
		queue_redraw()
		_queue_socket_redraw()
var dragging := ""
var touch_drag := false
var cursor := Vector2.ZERO
var pane_screen_bounds: Dictionary = {}
## Main View's tiles as shown while the docks slide (Cmd+B, sidebar folds):
## a TileSlidePath from WorkspaceLayoutCore.tile_slide, or null at rest.
## Routes stay on the laid-out rects; the wires, ports and markers shown map
## through it, so a slide never reroutes.
var tile_slide: RefCounted = null
# Panes not shown as tiles: key -> FLOATING (moves with the area,
# TileSlidePath.floating) or HELD (shown as given, e.g. a dragged pane).
var _slid_modes := {}
enum { FLOATING = 1, HELD }
var _slid_shift := Vector2.ZERO
var _slid_links := {}
var _slid_geometry := -1
var routing_bounds: Dictionary = {}
var routing_sockets: Dictionary = {}
var edge_hint := PanelContainer.new()
var edge_hint_text := Label.new()
var hover_timer := Timer.new()
var hover_edge := ""
var hover_position := Vector2.ZERO
var queue_inspector: AcceptDialog
const Graph := preload("res://scenes/AgentGraph.gd")
const Ports := preload("res://scenes/GraphPorts.gd")


func _ready() -> void:
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	z_index = 4
	clip_contents = true
	set_process(false)
	wire_layer.overlay = self
	wire_layer.sheet_coordinates = true
	add_child(wire_layer)
	marker_layer.overlay = self
	marker_layer.markers_only = true
	add_child(marker_layer)
	socket_layer.overlay = self
	socket_layer.sockets_only = true
	marker_layer.add_child(socket_layer)
	edge_hint.z_index = 16
	edge_hint.mouse_filter = Control.MOUSE_FILTER_IGNORE
	edge_hint.add_theme_stylebox_override("panel", _box())
	edge_hint_text.mouse_filter = Control.MOUSE_FILTER_IGNORE
	edge_hint_text.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	edge_hint_text.custom_minimum_size.x = 360
	edge_hint.add_child(edge_hint_text)
	add_child(edge_hint)
	edge_hint.hide()
	hover_timer.one_shot = true
	hover_timer.wait_time = 0.5
	hover_timer.timeout.connect(_show_edge_hint)
	add_child(hover_timer)
	visibility_changed.connect(func():
		if not is_visible_in_tree():
			clear_edge_hover()
			if is_instance_valid(queue_inspector): queue_inspector.hide()
		_refresh_waiting()
	)
	var win := get_window()
	if win != null: win.mouse_exited.connect(clear_edge_hover)
	add_child(tools)


var _sync_snapshot: Array = []
var geometry_rebuilds := 0
var _layout_rectangles: Dictionary = {}
var _routing_rectangles: Dictionary = {}
var _layout_project: Callable
var _layout_measure_project: Callable
var _layout_editable := false

func _exit_tree() -> void:
	# Hosts revoke graph nodes after child views have left the tree. Their
	# camera projection is no longer usable during those teardown signals.
	_layout_project = Callable()
	_layout_measure_project = Callable()
	graph = null

func _graph_changed() -> void:
	# Provider detection also creates/removes sockets. Refresh them on the same
	# signal as the status strip, without waiting for another workspace layout pass.
	if is_instance_valid(graph) and _layout_project.is_valid():
		sync(_layout_rectangles, graph.edges.values(), _layout_project, _layout_editable, _routing_rectangles, port_opacity, _layout_measure_project)
		_refresh_waiting()
	else:
		_refresh_waiting()

## Shows Main View's tiles as `slide` maps them; null or an identity shows
## them as laid out. `floating`: the keys of floating panes, which only move
## with the area. `held`: panes shown where sync puts them (a dragged pane).
## Called each frame of a dock slide: the cached routes stay, and only the
## shown wires, ports and markers move. `place` false: a sync follows at
## once and places the ports (WorkspaceView.refresh()).
func set_tile_slide(slide: RefCounted, floating: Array = [], held: Array = [], place := true) -> void:
	if slide != null and slide.is_identity(): slide = null
	if slide == null and tile_slide == null: return
	tile_slide = slide
	_slid_modes.clear()
	if slide != null:
		for key in floating: _slid_modes[key] = FLOATING
		for key in held: _slid_modes[key] = HELD
	_slid_shift = slide.floating(Rect2()).position if slide != null else Vector2.ZERO
	_slid_links.clear()
	_screen_cache.clear()
	if place and _layout_project.is_valid(): _place_ports(_layout_project)
	if is_instance_valid(wire_layer): wire_layer.queue_redraw()
	_queue_socket_redraw()
	if not waiting.is_empty() or not pulses.is_empty() or _drag_markers_drawn:
		_queue_marker_redraw()
	queue_redraw()


## A sheet point among the tiles (a bend, a marker) where the shown tiles put it.
func shown_point(point: Vector2) -> Vector2:
	return tile_slide.point(point) if tile_slide != null else point


## A port's sheet anchor on `node`'s pane, where its shown pane puts it (a
## tile slide); for status strip placement.
func shown_anchor(node: String, anchor: Vector2) -> Vector2:
	return _node_point(node, anchor)


## A point on `node`'s pane (a port) where its shown pane puts it.
func _node_point(node: String, point: Vector2) -> Vector2:
	if tile_slide == null: return point
	match _slid_modes.get(node, 0):
		FLOATING: return point + _slid_shift
		HELD: return point
	return tile_slide.point(point)


## Whether both ends of a route from `source` to `target` show as tiles.
func _tiled_ends(source: String, target: String) -> bool:
	return not _slid_modes.has(source) and not _slid_modes.has(target)


func _shown_points(points: PackedVector2Array) -> PackedVector2Array:
	return tile_slide.points(points) if tile_slide != null else points


## `points` (a route from `source`'s pane to `target`'s) as shown: mapped with
## the tiles, each end lifted onto a floating or held pane's port
## (TileSlidePath.route), so the far end stays.
func _shown_route(points: PackedVector2Array, source: String, target: String) -> PackedVector2Array:
	if points.is_empty() or _tiled_ends(source, target): return _shown_points(points)
	return tile_slide.route(points, _node_point(source, points[0]), _node_point(target, points[-1]))


## A point `distance` along `link`'s route, on the route as shown
## (TileSlidePath.route_at).
func _shown_along(link: Dictionary, distance: float) -> Vector2:
	if tile_slide == null or _tiled_ends(link.source, link.target):
		return shown_point(Geometry.at_distance(link.points, link.lengths, distance))
	var points: PackedVector2Array = link.points
	return tile_slide.route_at(points, _node_point(link.source, points[0]), _node_point(link.target, points[-1]), distance)


## A mark on `link`'s route (an arrival marker), as shown with the route
## (TileSlidePath.route_mark).
func _shown_mark(link: Dictionary, mark: Vector2) -> Vector2:
	if tile_slide == null or _tiled_ends(link.source, link.target): return shown_point(mark)
	var points: PackedVector2Array = link.points
	return tile_slide.route_mark(points, _node_point(link.source, points[0]), _node_point(link.target, points[-1]), mark)


## `link` as the shown tiles put it: the same route, its points mapped.
func _shown_link(link: Dictionary) -> Dictionary:
	if tile_slide == null: return link
	if _slid_geometry != geometry_rebuilds:
		_slid_links.clear()
		_slid_geometry = geometry_rebuilds
	var key := link_key(link)
	if _slid_links.has(key): return _slid_links[key]
	var shown := link.duplicate()
	shown.points = _shown_route(link.points, link.source, link.target)
	shown.first_controls = _shown_route(link.first_controls, link.source, link.target)
	shown.controls = _shown_route(link.controls, link.source, link.target)
	shown.lengths = Geometry.distances(shown.points)
	shown.a = shown.points[0]
	shown.b = shown.points[-1]
	_slid_links[key] = shown
	return shown


## A pane's bounds on screen, as its shown pane.
func _screen_bounds(key: String, rect: Rect2, project: Callable) -> Rect2:
	if tile_slide != null:
		match _slid_modes.get(key, 0):
			FLOATING: rect = tile_slide.floating(rect)
			0: rect = tile_slide.tile(rect)
	var bounds := Rect2(project.call(rect.position), Vector2.ZERO)
	for corner in [rect.end, Vector2(rect.end.x, rect.position.y), Vector2(rect.position.x, rect.end.y)]:
		bounds = bounds.expand(project.call(corner))
	return bounds


## The sockets and pane bounds where the shown panes put them, without a sync.
func _place_ports(project: Callable) -> void:
	for key in pane_screen_bounds:
		if _layout_rectangles.has(key): pane_screen_bounds[key] = _screen_bounds(key, _layout_rectangles[key], project)
	for node in ports:
		for button: Button in ports[node].values():
			if not button.has_meta("sheet_anchor"): continue
			button.position = project.call(_node_point(node, button.get_meta("sheet_anchor"))) + button.get_meta("anchor_offset")
			button.offset_transform_position = button.position - (button.position + Vector2(.5, .5)).floor() if button.is_inside_tree() and button.get_viewport().gui_snap_controls_to_pixels else Vector2.ZERO


func _stable_rects(current: Dictionary, previous: Dictionary) -> Dictionary:
	var result := current.duplicate()
	for key in current:
		if not previous.has(key): continue
		var old: Rect2 = previous[key]
		var rect: Rect2 = current[key]
		if old.position.distance_squared_to(rect.position) < 0.000001 and old.end.distance_squared_to(rect.end) < 0.000001:
			result[key] = old
	return result


func sync(rectangles: Dictionary, edges: Array, project: Callable, editable := false, routing_rectangles: Dictionary = {}, opacity := -1.0, layout_project: Callable = Callable()) -> void:
	# Compare against the last accepted sheet position so slow drags accumulate.
	rectangles = _stable_rects(rectangles, _layout_rectangles)
	routing_rectangles = _stable_rects(routing_rectangles, _routing_rectangles)
	_layout_rectangles = rectangles
	_routing_rectangles = routing_rectangles
	_layout_project = project
	_layout_measure_project = layout_project
	_layout_editable = editable
	var measure_project: Callable = layout_project if layout_project.is_valid() else project
	editing = editable and graph != null
	port_opacity = float(editing) if opacity < 0.0 or graph == null else opacity
	tools.sync()
	# GUI hit testing follows sibling order, not z_index. Resource strips are added
	# dynamically. Only the transparent input targets belong in this layer.
	if editing and get_index() != get_parent().get_child_count() - 1:
		get_parent().move_child(self, -1)
	var graph_id := graph.get_instance_id() if graph != null else 0
	var was_compact := compact_nodes.duplicate() if graph_id != 0 and graph_id == _compact_graph else {}
	_compact_graph = graph_id
	compact_nodes.clear()
	pane_screen_bounds.clear()
	routing_bounds.clear()
	routing_sockets.clear()
	sheet_sockets.clear()
	var touch := preload("res://scenes/input/InteractionProfile.gd").touch_controls()
	var hit_size := 44.0 if touch else 24.0
	var minimum_pitch := 44.0 if touch else 28.0
	var visible_keys: Array = []
	for key in rectangles:
		if graph == null or not graph.nodes.has(key):
			continue
		visible_keys.append(key)
		if not ports.has(key):
			ports[key] = {}
		var rect: Rect2 = rectangles[key]
		pane_screen_bounds[key] = _screen_bounds(key, rect, project)
		var resting: Rect2 = routing_rectangles.get(key, rect)
		routing_bounds[key] = resting
		var expected := {}
		var banks := []
		var row_pitches := []
		var bank_pitches := []
		var resting_heights := []
		# Measure each resting pane edge at the deliberate navigation scale so
		# typing pane zoom and camera tilt never flip compact mode or shift rows.
		for output in [false, true]:
			var declared := Ports.ports(graph.nodes[key], output)
			banks.append(declared)
			var pitch := minimum_pitch
			for descriptor in declared:
				var slot := ("out" if output else "in") + ("/" + str(descriptor.id) if descriptor.id != "" else "")
				expected[slot] = true
				if not ports[key].has(slot): ports[key][slot] = _port(Ports.socket_id(key, str(descriptor.id)), output)
				pitch = maxf(pitch, ports[key][slot].get_combined_minimum_size().ceil().y)
			bank_pitches.append(pitch)
			var edge_x := resting.end.x + 6 if output else resting.position.x - 6
			var top: Vector2 = measure_project.call(Vector2(edge_x, resting.position.y))
			var bottom: Vector2 = measure_project.call(Vector2(edge_x, resting.end.y))
			var resting_height := absf(bottom.y - top.y)
			resting_heights.append(resting_height)
			var row_pitch := Geometry.port_row_pitch(resting.size.y, resting_height, declared.size(), pitch)
			# The core keeps a compact bank compact until it clears its margin.
			if Geometry.port_bank_compact(resting_height, declared.size(), pitch, was_compact.has(key)):
				row_pitch = -1.0
			row_pitches.append(row_pitch)
			if row_pitch < 0: compact_nodes[key] = true
		for output in [false, true]:
			var bank_index := 1 if output else 0
			var declared: Array = banks[bank_index]
			var bank_pitch: float = bank_pitches[bank_index]
			var resting_height: float = resting_heights[bank_index]
			for i in declared.size():
				var descriptor: Dictionary = declared[i]
				var slot := ("out" if output else "in") + ("/" + str(descriptor.id) if descriptor.id != "" else "")
				var button: Button = ports[key][slot]
				var color := Color(descriptor.get("color", "#89ddbd"))
				if button.get_meta("port_color", Color.TRANSPARENT) != color:
					button.set_meta("port_color", color)
					button.queue_redraw()
				button.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED if graph.nodes.get(key, {}).has("manifest") else Node.AUTO_TRANSLATE_MODE_INHERIT
				button.tooltip_text = descriptor.get("name", "")
				var bundle_colors: Array = []
				if compact_nodes.has(key) and i == 0:
					var names := PackedStringArray()
					for port in declared:
						bundle_colors.append(Color(port.get("color", "#89ddbd")))
						names.append(str(port.get("name", "")) if graph.nodes[key].has("manifest") else tr(str(port.get("name", ""))))
					button.tooltip_text = " · ".join(names)
				var stack_pitch := minf(6.0, maxf(0.0, (resting_height - 8.0) / maxf(1.0, bundle_colors.size() - 1)))
				# Respect theme minimums and pixel snapping. Requesting a fractional
				# or undersized height can requeue resized -> sync indefinitely.
				button.size = Vector2(hit_size, maxf(hit_size, 8.0 + stack_pitch * maxf(0.0, bundle_colors.size() - 1))).max(button.get_combined_minimum_size()).ceil()
				if button.get_meta("bundle_colors", []) != bundle_colors or button.get_meta("stack_pitch", -1.0) != stack_pitch:
					button.set_meta("bundle_colors", bundle_colors)
					button.set_meta("stack_pitch", stack_pitch)
					button.queue_redraw()
				var anchor := Vector2(rect.end.x if output else rect.position.x, rect.get_center().y)
				var row_pitch: float = row_pitches[bank_index]
				# Not offset - size / 2 + size / 2: a Control reads its size back from
				# float offsets at its screen position, so that sum rounds with the
				# camera and rebuilt every wire during a slide.
				var socket_offset := Vector2(6 if output else -6, Geometry.port_offset(i, declared.size(), row_pitch, compact_nodes.has(key)))
				button.set_meta("sheet_anchor", anchor + socket_offset)
				button.set_meta("anchor_offset", -button.size * .5)
				var socket_key := ("out:" if output else "in:") + Ports.socket_id(key, str(descriptor.id))
				sheet_sockets[socket_key] = anchor + socket_offset
				button.position = project.call(_node_point(key, anchor + socket_offset)) - button.size * .5
				# Control snaps its paint origin after layout. Restore the fractional
				# remainder only for drawing so socket ink follows the projected wire.
				button.offset_transform_position = button.position - (button.position + Vector2(.5, .5)).floor() if button.is_inside_tree() and button.get_viewport().gui_snap_controls_to_pixels else Vector2.ZERO
				var resting_anchor := Vector2(resting.end.x if output else resting.position.x, resting.get_center().y)
				# Keep the router's canonical endpoints independent of camera zoom
				# and compact port collapse so return-lane assignments never replan.
				# Cached paths deform to the displayed sockets without rerouting.
				var routing_offset := Vector2(socket_offset.x, Geometry.resting_port_offset(i, declared.size(), maxf(28.0, bank_pitch), resting.size.y))
				routing_sockets[socket_key] = resting_anchor + routing_offset
				button.visible = port_opacity > 0.0 and (not compact_nodes.has(key) or i == 0)
				button.mouse_filter = Control.MOUSE_FILTER_IGNORE if not editing or (tools.view != null and tools.view.covered_tile(key)) else Control.MOUSE_FILTER_STOP
		for slot in ports[key].keys():
			if not expected.has(slot):
				ports[key][slot].queue_free()
				ports[key].erase(slot)
	for key in ports.keys():
		if key not in visible_keys:
			for button in ports[key].values(): button.queue_free()
			ports.erase(key)
	socket_index = [{}, {}]
	for node in ports:
		for slot in ports[node]:
			socket_index[1 if slot == "out" or slot.begins_with("out/") else 0][Ports.socket_id(node, Ports.port_id(slot))] = ports[node][slot]
	if not editing or not has_socket(dragging, true):
		dragging = ""
	if not editing: clear_edge_hover()
	# Selection, hover and delivery state affect paint, not wire geometry. Their
	# input/graph signals already request redraws and refresh queue markers.
	# A keyboard focus change has no such signal: repaint the selection glow
	# now, so it moves with the camera instead of after it settles.
	var painted := {}
	if tools.view != null: painted[&"_opacity"] = tools.view.overview_fade
	for key in tools.outlined_panes():
		if rectangles.has(key): painted[key] = rectangles[key]
	if painted != _painted_selection and is_instance_valid(wire_layer):
		_painted_selection = painted
		wire_layer.queue_redraw()
	var colors := {}
	for output in [false, true]:
		for key in sockets(output): colors[("out:" if output else "in:") + key] = socket_color(key, output)
	var edge_sockets := {}
	var edge_rectangles := {}
	for edge in edges:
		var out_key := "out:" + Ports.endpoint(edge, true)
		var in_key := "in:" + Ports.endpoint(edge, false)
		if sheet_sockets.has(out_key): edge_sockets[out_key] = sheet_sockets[out_key]
		if sheet_sockets.has(in_key): edge_sockets[in_key] = sheet_sockets[in_key]
		for endpoint in [edge.from, edge.to]:
			if _layout_rectangles.has(endpoint): edge_rectangles[endpoint] = _layout_rectangles[endpoint]
	var snapshot: Array = [edge_sockets, colors, edge_rectangles, routing_bounds, routing_sockets, edges, tools.visual(), tools.remote_weight, editing, compact_nodes]
	if snapshot == _sync_snapshot:
		_project_links(project)
		_queue_socket_redraw()
		if not waiting.is_empty() or not pulses.is_empty() or _drag_markers_drawn:
			_queue_marker_redraw()
		return
	_sync_snapshot = snapshot.duplicate(true)
	geometry_rebuilds += 1
	sheet_links.clear()
	_sheet_link_indices.clear()
	compact_bundles.clear()
	var bundle_routes := {}
	sheet_geometry = true
	tools.prepare_routes(edges)
	for edge in edges:
		if not has_socket(Ports.endpoint(edge, true), true) or not has_socket(Ports.endpoint(edge, false), false): continue
		var a := port_center(Ports.endpoint(edge, true), true)
		var b := port_center(Ports.endpoint(edge, false), false)
		var key := Ports.edge_key(edge)
		var bundle := str(edge.from) + ">" + str(edge.to) if compact_nodes.has(edge.from) else ""
		if not bundle.is_empty():
			var target_rect: Rect2 = rectangles[edge.to]
			b = Vector2(target_rect.position.x - 6, target_rect.get_center().y)
			if not compact_bundles.has(bundle): compact_bundles[bundle] = []
			compact_bundles[bundle].append(key)
		var routed: Dictionary
		if not bundle.is_empty() and bundle_routes.has(bundle):
			routed = bundle_routes[bundle]
		else:
			routed = tools.route_points(key, a, b)
			if not bundle.is_empty(): bundle_routes[bundle] = routed
		var points: PackedVector2Array = routed.points.duplicate()
		if points.size() >= 2:
			if points[0].distance_squared_to(a) < 0.01: points[0] = a
			if points[-1].distance_squared_to(b) < 0.01: points[-1] = b
		sheet_links.append({"points": points, "revision": edge.get("revision"), "muted": edge.get("muted", false), "first_controls": routed.first, "controls": routed.last, "lengths": Geometry.distances(points), "a": a, "b": b, "both": false, "source": edge.from, "target": edge.to, "key": key, "from_socket": Ports.endpoint(edge, true), "to_socket": Ports.endpoint(edge, false)})
		_sheet_link_indices[key] = sheet_links.size() - 1
	sheet_geometry = false
	_project_links(project)
	_refresh_waiting()
	redraw()


var _projection_snapshot: Array = []
var _painted_selection: Dictionary = {}
var _wire_screen_scale := 1.0
func _project_links(project: Callable) -> void:
	# A deliberate zoom can change the marker scale before the camera moves.
	# Cached screen links hold received marks solved at that scale.
	var snapshot: Array = [[geometry_rebuilds, marker_scale(_layout_scale(project))], project.call(Vector2.ZERO), project.call(Vector2(100, 0)), project.call(Vector2(0, 100)), project.call(Vector2(100, 100))]
	if not _projection_snapshot.is_empty() and snapshot[0] == _projection_snapshot[0]:
		var stable := true
		for i in range(1, snapshot.size()):
			if snapshot[i].distance_squared_to(_projection_snapshot[i]) > 0.000001:
				stable = false
				break
		if stable: return
	_projection_snapshot = snapshot
	_screen_cache.clear()
	# Repaint only stroke widths when zoom changes. Routes stay cached, and
	# translation alone keeps the retained draw commands and ribbon textures.
	var scale_x: float = snapshot[1].distance_to(snapshot[2]) / 100.0
	var scale_y: float = snapshot[1].distance_to(snapshot[3]) / 100.0
	var scale := maxf(0.0001, snappedf(minf(scale_x, scale_y), 0.0001))
	wire_layer.set_wire_zoom(scale)
	var old_width_scale := maxf(1.0, 1.0 / _wire_screen_scale)
	# Retain strokes across nearby zoom samples. Round widths upward in
	# eighth-octave steps to preserve the minimum screen width at every zoom.
	_wire_screen_scale = pow(2.0, floorf(log(scale) / log(2.0) * 8.0) / 8.0) if scale < 1.0 else 1.0
	if (not compact_bundles.is_empty() or not tools.visual().reroutes.is_empty()) and not is_equal_approx(old_width_scale, maxf(1.0, 1.0 / _wire_screen_scale)):
		wire_layer.queue_redraw()
	wire_layer.project_stems(project, tools.segment_dim)
	queue_redraw() # Screen-space reroute handles and preview.


# Project only a picked/animated route. Camera motion itself does not walk all
# sampled points; the renderer transforms the retained sheet geometry instead.
func _screen_link(original: Dictionary) -> Dictionary:
	var key: String = original.key
	if _screen_cache.has(key): return _screen_cache[key]
	var shown := _shown_link(original)
	var link: Dictionary = shown.duplicate()
	var points := PackedVector2Array()
	for point in shown.points: points.append(_layout_project.call(point))
	link.points = points
	var bounds := Rect2(points[0], Vector2.ZERO)
	for point in points: bounds = bounds.expand(point)
	link.screen_bounds = bounds
	link.lengths = Geometry.distances(points)
	for field in ["first_controls", "controls"]:
		var controls := PackedVector2Array()
		for point in shown[field]: controls.append(_layout_project.call(point))
		link[field] = controls
	link.a = points[0]
	link.b = points[-1]
	_screen_cache[key] = link
	return link


func _port(key: String, output: bool) -> Button:
	var button := Button.new()
	button.offset_transform_enabled = true
	button.offset_transform_visual_only = true
	# A small visible socket with a forgiving, invisible hit area.
	button.size = Vector2(44, 44) if preload("res://scenes/input/InteractionProfile.gd").touch_controls() else Vector2(24, 24)
	button.focus_mode = Control.FOCUS_NONE
	button.mouse_default_cursor_shape = Control.CURSOR_CROSS
	for state in ["normal", "hover", "pressed", "focus"]:
		button.add_theme_stylebox_override(state, StyleBoxEmpty.new())
	# The button only handles input. The sheet draws its ink below panes.
	button.tooltip_text = tr("Drag to another terminal's input" if output else "Receive a connection") + " · " + preload("res://scenes/PaneTargets.gd").label(Ports.node_id(key)) + (" / " + Ports.port_id(key) if not Ports.port_id(key).is_empty() else "")
	add_child(button)
	# Theme changes can change the minimum hit area. Geometry sync itself owns
	# button size; listening to resized feeds its layout writes back into sync.
	button.theme_changed.connect(_graph_changed, CONNECT_DEFERRED)
	if output:
		button.gui_input.connect(func(event):
			if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and event.pressed:
				start_connection(key, bool(event.get_meta("direct_touch", false)))
				button.accept_event()
		)
	return button


func start_connection(key: String, touch: bool) -> void:
	dragging = key
	touch_drag = touch
	cursor = port_center(key, true)
	clear_edge_hover()
	redraw()

func nearest_socket(at: Vector2) -> Dictionary:
	var hit := {}
	var distance := INF
	for output in [false, true]:
		for key in sockets(output):
			var button: Button = sockets(output)[key]
			var candidate := at.distance_to(port_center(key, output))
			if button.visible and button.mouse_filter != Control.MOUSE_FILTER_IGNORE and Rect2(button.position, button.size).has_point(at) and candidate < distance:
				distance = candidate
				hit = {"key": key, "output": output}
	return hit


## Preview and drop use the same ordered batch of eligible screen centers.
func snap_socket(at: Vector2, output: bool, exclude_node := "") -> String:
	var keys := PackedStringArray()
	var centers := PackedVector2Array()
	var bank := sockets(output)
	for key in bank:
		var button: Button = bank[key]
		if not button.visible or button.mouse_filter == Control.MOUSE_FILTER_IGNORE: continue
		if not exclude_node.is_empty() and Ports.node_id(key) == exclude_node: continue
		keys.append(key)
		centers.append(port_center(key, output))
	var index: int = Geometry._core().nearest_socket_index(at, centers)
	return keys[index] if index >= 0 else ""


func sockets(output: bool) -> Dictionary:
	return socket_index[1 if output else 0]

func has_socket(key: String, output: bool) -> bool:
	return sockets(output).has(key)

func port_center(key: String, output: bool) -> Vector2:
	if sheet_geometry: return sheet_sockets.get(("out:" if output else "in:") + key, Vector2.INF)
	var button: Button = sockets(output).get(key)
	return button.position + button.size * 0.5 if button != null else Vector2.INF

func socket_color(key: String, output: bool) -> Color:
	var button: Button = sockets(output).get(key)
	return button.get_meta("port_color", Color("89ddbd")) if button != null else Color("89ddbd")

func disconnect_sockets(source: String, target: String) -> void:
	graph.disconnect_nodes(Ports.node_id(source), Ports.node_id(target), Ports.port_id(source), Ports.port_id(target))

static func link_key(link: Dictionary) -> String:
	return str(link.get("key", str(link.source) + ">" + str(link.target)))


func _input(event: InputEvent) -> void:
	if not editing: return
	if touch_drag and not dragging.is_empty() and event is InputEventMouse and not event.get_meta("direct_touch", false): return
	if event is InputEventKey and event.pressed and event.keycode == KEY_ESCAPE and not dragging.is_empty():
		dragging = ""
		clear_edge_hover()
		get_viewport().set_input_as_handled()
	if dragging.is_empty(): return
	if event is InputEventMouse:
		cursor = get_global_transform_with_canvas().affine_inverse() * event.position
		# Let GUI receive the release so the output button relinquishes mouse capture.
		if event is InputEventMouseMotion:
			get_viewport().set_input_as_handled()
		redraw()
		if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed:
			var source := dragging
			dragging = ""
			if tools.view != null and not tools.view.graph_pointer_allowed(event.position):
				touch_drag = false
				return
			touch_drag = false
			var target := snap_socket(cursor, false, Ports.node_id(source))
			if not target.is_empty(): _connect_compact(source, target)


func _choose_port(node: String, output: bool, chosen: Callable) -> void:
	var declared := Ports.ports(graph.nodes.get(node, {}), output)
	if declared.size() == 1:
		chosen.call(Ports.socket_id(node, str(declared[0].id)))
		return
	if declared.is_empty(): return
	var menu := PopupMenu.new()
	add_child(menu)
	for descriptor in declared:
		var label := str(descriptor.get("name", descriptor.id))
		menu.add_item(label if graph.nodes[node].has("manifest") else tr(label))
	menu.index_pressed.connect(func(index): chosen.call(Ports.socket_id(node, str(declared[index].id))))
	menu.popup_hide.connect(menu.queue_free)
	preload("res://scenes/input/PointerPopup.gd").open(menu)


func _connect_compact(source: String, target: String, source_chosen := false, target_chosen := false) -> void:
	if not source_chosen and compact_nodes.has(Ports.node_id(source)):
		_choose_port(Ports.node_id(source), true, func(selected): _connect_compact(selected, target, true, target_chosen))
	elif not target_chosen and compact_nodes.has(Ports.node_id(target)):
		_choose_port(Ports.node_id(target), false, func(selected): _connect_compact(source, selected, true, true))
	else:
		connect_sockets(source, target)


func connect_sockets(source: String, target: String) -> void:
	clear_edge_hover()
	tools.begin_edit()
	var result: Dictionary = graph.connect_nodes({"from": Ports.node_id(source), "to": Ports.node_id(target), "from_port": Ports.port_id(source), "to_port": Ports.port_id(target)})
	tools.finish_edit()
	if result.has("error"): push_warning(str(result.error.message))


func _endpoint_description(edge: Dictionary, output: bool) -> String:
	var node_id: String = edge.from if output else edge.to
	var node: Dictionary = graph.nodes.get(node_id, {})
	var title := str(node.get("title", ""))
	if title.is_empty(): title = str(node.get("manifest", {}).get("name", preload("res://scenes/PaneTargets.gd").label(node_id)))
	var port_id := str(edge.get("from_port" if output else "to_port", ""))
	for port in Ports.ports(node, output):
		if port.id == port_id:
			var name := str(port.get("name", ""))
			if not node.has("manifest"): name = tr(name)
			return title + " · " + (name if not name.is_empty() else port_id)
	return title + (" · " + port_id if not port_id.is_empty() else "")


func edge_tooltip(key: String) -> String:
	var edge: Dictionary = graph.edges.get(key, {})
	if edge.is_empty(): return ""
	var text := _endpoint_description(edge, true) + "\n→ " + _endpoint_description(edge, false)
	var created_revision := int(edge.get("created_revision", 0x7fffffffffffffff))
	var queue: Dictionary = graph.queue_log.snapshot(key, created_revision)
	text += "\n" + tr("%d pending · %d recorded deliveries") % [queue.pending, queue.events.size() + queue.omitted]
	text += "\n" + tr("Click this wire for delivery history · Double-click to add a reroute.")
	if edge.get("muted", false): text += "\n" + tr("Paused")
	if graph.connection_expired(edge):
		text += "\n" + tr("Stopped: stop time reached")
	elif float(edge.get("stop_at", 0.0)) > 0.0:
		var offset := int(Time.get_time_zone_from_system().bias)
		var local := Time.get_datetime_string_from_unix_time(int(edge.stop_at) + offset * 60, true)
		text += "\n" + tr("Stops at %s (local time)") % local
	if not str(edge.get("contains", "")).is_empty(): text += "\n" + tr("Contains: %s") % str(edge.contains)
	if not str(edge.get("outcome", "")).is_empty(): text += "\n" + tr("Outcome: %s") % tr(str(edge.outcome))
	for i in range(graph.receipts.size() - 1, -1, -1):
		var receipt: Dictionary = graph.receipts[i]
		if receipt.get("edge") != key or int(receipt.get("edge_revision", -1)) < created_revision: continue
		var row: Dictionary = graph.queue_log.entries.get(receipt.get("event_id", ""), {})
		text += "\n" + tr("Last delivery: %s") % QueueInspector.status_label(str(row.get("status", receipt.get("status", "unknown"))))
		if not str(receipt.get("message", "")).is_empty(): text += "\n" + str(receipt.message)
		break
	return text


func clear_edge_hover() -> void:
	hover_edge = ""
	hover_timer.stop()
	edge_hint.hide()


func update_edge_hover(at: Vector2, picked: Variant = null) -> void:
	hover_position = at
	if not editing or not is_visible_in_tree() or not dragging.is_empty() or not tools.gesture.is_empty() or not tools.cut.is_empty():
		clear_edge_hover()
		return
	var queued_key := queue_hit(at)
	if not queued_key.is_empty():
		if hover_edge != queued_key:
			clear_edge_hover()
			hover_edge = queued_key
			hover_timer.start()
		elif edge_hint.visible: _show_edge_hint()
		return
	# Ports have their own native tooltips. Never cover them with an edge hint.
	for output in [false, true]:
		for button in sockets(output).values():
			if button.get_rect().has_point(at):
				clear_edge_hover()
				return
	for bounds in pane_screen_bounds.values():
		if bounds.has_point(at):
			clear_edge_hover()
			return
	var hit: Dictionary = tools.hit_wire(at) if picked == null else picked
	var key := "" if hit.is_empty() else link_key(hit)
	if key.is_empty():
		clear_edge_hover()
	elif key != hover_edge:
		clear_edge_hover()
		hover_edge = key
		hover_timer.start()
	elif edge_hint.visible:
		_show_edge_hint()


func _show_edge_hint() -> void:
	if not editing or not is_visible_in_tree() or not is_instance_valid(graph) or not graph.edges.has(hover_edge):
		clear_edge_hover()
		return
	edge_hint_text.text = edge_tooltip(hover_edge)
	edge_hint_text.custom_minimum_size.x = minf(360, maxf(80, size.x - 40))
	edge_hint.reset_size()
	var extent := edge_hint.get_combined_minimum_size()
	edge_hint.position = Vector2(clampf(hover_position.x + 16, 0, maxf(0, size.x - extent.x)), clampf(hover_position.y + 20, 0, maxf(0, size.y - extent.y)))
	edge_hint.show()


func _layout_scale(project: Callable) -> float:
	var measure := _layout_measure_project if _layout_measure_project.is_valid() else project
	if not measure.is_valid(): return 1.0
	var origin: Vector2 = measure.call(Vector2.ZERO)
	var sx: float = origin.distance_to(measure.call(Vector2(100, 0))) / 100.0
	var sy: float = origin.distance_to(measure.call(Vector2(0, 100))) / 100.0
	return maxf(0.0001, minf(sx, sy))


# Sheet-space marks for the current geometry at one navigation scale. Pan
# only reprojects them; zoom or a new geometry solves again on demand.
var _arrival_markers: RefCounted
var _arrival_geometry: Array = []
var _sheet_marks := {}
var marker_solves := 0


## The scale a received mark depends on, as the core applies it: invalid
## scales solve at 1x, and marks are fixed in sheet space from 1x upward.
static func marker_scale(scale: float) -> float:
	return clampf(scale, 0.1, 1.0) if is_finite(scale) and scale > 0.0 else 1.0


func _sheet_arrival_marker(sheet: Dictionary, scale: float) -> Vector2:
	scale = marker_scale(scale)
	var geometry: Array = [geometry_rebuilds, sheet_links.size()]
	if _arrival_markers == null or geometry != _arrival_geometry:
		var paths := {}
		for other in sheet_links: paths[other.key] = other.points
		_arrival_markers = Geometry.arrival_markers(paths)
		_arrival_geometry = geometry
		_sheet_marks.clear()
	var cached: Array = _sheet_marks.get(sheet.key, [])
	if not cached.is_empty() and cached[0] == scale: return cached[1]
	marker_solves += 1
	var mark: Vector2 = _arrival_markers.at_scale(sheet.key, sheet.points, scale)
	_sheet_marks[sheet.key] = [scale, mark]
	return mark


# Cached with the projected route so drawing and queue hit testing agree.
# Solve in unscaled sheet coordinates at the deliberate navigation scale so
# user zoom, perspective tilt, curvature and typing zoom never destabilize lanes.
func _arrival_marker(link: Dictionary) -> Vector2:
	if link.has("arrival_marker"): return link.arrival_marker
	var sheet := _sheet_link(link.source, link.target, link.key)
	if not sheet.is_empty() and _layout_project.is_valid():
		var mark := _sheet_arrival_marker(sheet, _layout_scale(_layout_project))
		link.arrival_marker = _layout_project.call(_shown_mark(sheet, mark))
		return link.arrival_marker
	var paths := {}
	for other in sheet_links:
		paths[other.key] = _screen_link(other).points
	link.arrival_marker = Geometry.arrival_marker(link.key, link.points, paths)
	return link.arrival_marker


func queue_indicator_position(queued: Dictionary) -> Vector2:
	# A wire lifted by a reconnect drag is not drawn, so neither is its queue.
	if tools.preview_detached(queued.key): return Vector2.INF
	var route := _route(queued.source, queued.target, queued.key)
	if route.is_empty() or route.link.revision != queued.revision: return Vector2.INF
	var link: Dictionary = route.link
	if queued.get("received", false) != route.reverse: return _arrival_marker(link)
	var sheet := _sheet_link(queued.source, queued.target, queued.key)
	if not sheet.is_empty() and _layout_project.is_valid():
		var scale := _layout_scale(_layout_project)
		var lengths: PackedFloat32Array = sheet.lengths if sheet.has("lengths") else Geometry.distances(sheet.points)
		var distance: float = minf(12.0 / scale, lengths[-1] * 0.2)
		return _layout_project.call(_shown_along(sheet if sheet.has("lengths") else sheet.merged({"lengths": lengths}), distance))
	var distance: float = minf(12.0, link.lengths[-1] * 0.2)
	return Geometry.at_distance(link.points, link.lengths, distance)


func queue_hit(at: Vector2) -> String:
	var nearest := ""
	var distance := 10.0
	for queued in waiting.values():
		var delta := at.distance_to(queue_indicator_position(queued))
		if delta < distance:
			distance = delta
			nearest = queued.key
	return nearest


func open_queue_inspector(key: String) -> void:
	if not is_instance_valid(graph): return
	clear_edge_hover()
	if not is_instance_valid(queue_inspector):
		queue_inspector = QueueInspector.new()
		add_child(queue_inspector)
	queue_inspector.inspect(graph, key)


static func curve(a: Vector2, b: Vector2) -> PackedVector2Array:
	return Geometry.curve(a, b)


func _sheet_link(source: String, target: String, key: String) -> Dictionary:
	if not key.is_empty():
		var index := int(_sheet_link_indices.get(key, -1))
		if index >= 0 and index < sheet_links.size():
			var candidate: Dictionary = sheet_links[index]
			if candidate.source == source and candidate.target == target and link_key(candidate) == key:
				return candidate
	for link in sheet_links:
		if link.source == source and link.target == target and (key.is_empty() or link_key(link) == key):
			return link
	return {}


func _route(source: String, target: String, key := "") -> Dictionary:
	var link := _sheet_link(source, target, key)
	return {} if link.is_empty() else {"link": _screen_link(link), "reverse": false}


func _message_transferred(source: String, target: String, event_id: String) -> void:
	queued_routes.erase(event_id)
	var key: String = graph.event_edges.get(event_id, source + ">" + target)
	var revision = graph.queue_log.entries.get(event_id, {}).get("edge_revision")
	var link := _sheet_link(source, target, key)
	if not is_visible_in_tree() or link.is_empty() or link.revision != revision: return
	var confirmed: bool = graph.queue_log.entries.get(event_id, {}).get("status") == "received in conversation"
	if confirmed:
		for pulse in pulses:
			if pulse.event_id == event_id:
				pulse.confirmed = true
				return
	# A receipt after its flight finished shows only the checkmark.
	var duration: float = 0.0 if confirmed and graph.arrived_receipts.has(event_id) else graph.pulse_duration(_screen_link(link).lengths[-1])
	pulses.append({"source": source, "target": target, "event_id": event_id, "key": key, "revision": revision, "confirmed": confirmed, "duration": duration, "distance": 0.0, "age": 0.0})
	if pulses.size() > 64: pulses.pop_front()
	set_process(true)
	_blink_redraw_accum = 0.0
	_queue_marker_redraw()


func _message_rejected(source: String, target: String, event_id: String, reason: String) -> void:
	var key: String = graph.event_edges.get(event_id, source + ">" + target)
	var revision = graph.queue_log.entries.get(event_id, {}).get("edge_revision")
	var link := _sheet_link(source, target, key)
	if link.is_empty() or link.revision != revision: link = queued_routes.get(event_id, {})
	queued_routes.erase(event_id)
	if not is_visible_in_tree() or link.is_empty() or link.revision != revision: return
	for pulse in pulses.duplicate():
		if pulse.event_id == event_id:
			if pulse.get("failed", false): return
			pulses.erase(pulse)
	# Preserve the last route so cancelling by disconnect still has a visible result.
	pulses.append({"source": source, "target": target, "event_id": event_id,
		"key": link.key, "distance": 0.0, "age": 0.0, "failed": true, "reason": reason, "link": link,
		"duration": graph.pulse_duration(link.lengths[-1] * _wire_screen_scale)})
	if pulses.size() > 64: pulses.pop_front()
	set_process(true)
	_blink_redraw_accum = 0.0
	_queue_marker_redraw()


func _pulse_route(pulse: Dictionary) -> Dictionary:
	var live := _sheet_link(pulse.source, pulse.target, pulse.key)
	if not pulse.get("failed", false):
		if live.is_empty() or live.revision != pulse.revision: return {}
		return {"link": _screen_link(live), "reverse": false}
	var fallback: Dictionary = pulse.link
	var detached: bool = live.is_empty() or live.revision != fallback.revision
	if not detached: pulse.link = live
	return {"link": pulse.link, "reverse": false, "detached": detached}


func _refresh_waiting() -> void:
	# External disconnects must retire routes before a same-endpoint reconnect,
	# even when both requests arrive between rendered frames.
	waiting.clear()
	if not hover_edge.is_empty(): update_edge_hover(hover_position)
	if is_instance_valid(graph):
		for queue in graph.queues.values():
			for event in queue: _add_waiting(event)
		for row in graph.queue_log.entries.values():
			if row.pending: _add_waiting(row, true)
	set_process(not pulses.is_empty() or not waiting.is_empty())
	_blink_redraw_accum = 0.0
	# A world switch frees the workspace canvas, and the marker layer drawn on
	# it, before this overlay leaves the tree and drops its graph.
	_queue_marker_redraw()


func _add_waiting(event: Dictionary, journal := false) -> void:
	if not is_visible_in_tree(): return
	var key: String = graph.event_edge(event)
	var edge: Dictionary = graph.edges.get(key, {})
	if edge.is_empty(): return
	var marker: Dictionary = graph.waiting_marker(event, edge.revision, _edge_paused(edge), journal)
	if marker.is_empty(): return
	var link := _sheet_link(event.source, event.target, key)
	if link.is_empty() or link.revision != event.edge_revision: return
	queued_routes[event.event_id] = link
	if queued_routes.size() > 256: queued_routes.erase(queued_routes.keys()[0])
	var group: String = key + marker.suffix
	if not waiting.has(group): waiting[group] = {"source": event.source, "target": event.target, "key": key, "revision": link.revision, "ids": {}, "received": marker.received, "failed": marker.failed}
	waiting[group].ids[event.event_id] = true


func _process(dt: float) -> void:
	var profiled_started := Time.get_ticks_usec()
	_process_body(dt)
	preload("res://graffitty/frame_profile.gd").add("AgentGraphOverlay", Time.get_ticks_usec() - profiled_started)


func _is_overlay_visible() -> bool:
	return is_visible_in_tree()


func _process_body(dt: float) -> void:
	blink_time = fmod(blink_time + dt, 1.2)
	var had_pulses := not pulses.is_empty()
	for pulse in pulses.duplicate():
		var route := _pulse_route(pulse)
		if not _is_overlay_visible() or route.is_empty() or not is_instance_valid(graph) or not ports.has(pulse.source) or not ports.has(pulse.target) or (not pulse.get("failed", false) and not graph.edges.has(pulse.get("key", pulse.source + ">" + pulse.target))):
			pulses.erase(pulse)
			continue
		var total: float = route.link.lengths[-1]
		pulse.age += dt
		var frame: Vector4 = graph.pulse_frame(pulse, total)
		pulse.distance = frame.x
		if frame.w > 0.0:
			pulses.erase(pulse)
	set_process(not pulses.is_empty() or not waiting.is_empty())
	if not _is_overlay_visible() or (is_instance_valid(marker_layer) and not marker_layer.visible):
		_blink_redraw_accum = 0.0
		return
	if had_pulses or not pulses.is_empty():
		_blink_redraw_accum = 0.0
		_queue_marker_redraw()
		return
	if waiting.is_empty():
		_blink_redraw_accum = 0.0
		return
	_blink_redraw_accum += dt
	if _blink_redraw_accum >= BLINK_REDRAW_INTERVAL:
		_blink_redraw_accum = fmod(_blink_redraw_accum, BLINK_REDRAW_INTERVAL)
		_queue_marker_redraw()


func _edge_paused(edge: Dictionary) -> bool:
	return edge.get("muted", false) or graph.connection_expired(edge)


func draw_established_links(painter: Node2D) -> void:
	# The first canvas draw can precede workspace graph assignment.
	painter.begin_wires()
	if is_instance_valid(graph):
		sheet_geometry = true
		_draw_sheet_links(painter)
		sheet_geometry = false
	painter.end_wires()
	painter.project_stems(_layout_project, tools.segment_dim)


func _draw_sheet_links(painter: Node2D) -> void:
	if painter.include_selection: tools.draw_selection(painter)
	for link in sheet_links:
		if compact_nodes.has(link.source):
			var bundle := str(link.source) + ">" + str(link.target)
			var members: Array = compact_bundles.get(bundle, [])
			if not members.is_empty() and members[0] == link_key(link):
				_draw_compact_bundle(painter, bundle, _shown_link(link), members)
			continue
		if tools.preview_detached(link_key(link)): continue
		var shown := _shown_link(link)
		var points: PackedVector2Array = shown.points
		var pattern := wire_pattern(graph.edges.get(link_key(link), {}))
		var color := Color("80909e") if pattern == "dotted" else socket_color(link.get("from_socket", link.source), true)
		var width := 2.5 if tools.hovered == link_key(link) else 1.5
		var draw_path: bool = tools.visual().routes.get(link_key(link), []).is_empty()
		var entry: Node2D = painter.wire_entry(link_key(link), [points, color, width, draw_path, pattern], link.source)
		if entry == null: continue
		if draw_path:
			var cubic: PackedVector2Array = shown.controls if shown.first_controls == shown.controls else PackedVector2Array()
			painter.stroke(entry, points, cubic, color, width, pattern)
		var arrow: PackedVector2Array = Geometry.path_arrow(points)
		if not arrow.is_empty():
			# The arrow sits mid-path: it shows once half the wire is drawn
			# (GraphWireLayer.set_connected), in still copies and live entries.
			entry.marker_fraction = 0.5
			entry.polygon(arrow, color)
			entry.marker_fraction = 0.0

	# Automatic links have no shared stems; avoid building that topology at all.
	if tools.visual().reroutes.is_empty():
		_reroute_stems_key.clear()
		_reroute_stems.clear()
		return
	# Draw shared reroute stems once. A stem is muted only when all downstream
	# connections are muted, matching Blender's reroute propagation semantics.
	for segment in _sheet_reroute_stems():
		var seg_edges: Array = segment.edges
		if seg_edges.is_empty(): continue
		var points := _shown_route(segment.points, Ports.node_id(str(segment.from)), Ports.node_id(str(segment.to)))
		var first_edge: Dictionary = graph.edges[seg_edges[0]]
		var paused: bool = seg_edges.all(func(key): return _edge_paused(graph.edges[key]))
		var color := Color("80909e") if paused else socket_color(Ports.endpoint(first_edge, true), true)
		if painter.frozen:
			color.a *= tools.segment_dim(_layout_project.call(points[0]), _layout_project.call(points[-1]))
		var dashed: bool = seg_edges.all(func(key): return wire_pattern(graph.edges[key]) != "solid")
		var width := (2.5 if tools.hovered in seg_edges else 1.5) * maxf(1.0, 1.0 / _wire_screen_scale)
		var entry: Node2D = painter.wire_entry("stem:" + str(segment.from) + ">" + str(segment.to), [points, color, width, dashed, paused], first_edge.from)
		if entry == null: continue
		if painter.frozen:
			painter.stroke(entry, points, PackedVector2Array(), color, width, "dotted" if paused else "dashed" if dashed else "solid")
		else:
			draw_wire(entry, points, color, width, dashed, paused)


func _sheet_reroute_stems() -> Array:
	var visual: Dictionary = tools.visual()
	var reroutes: Dictionary = visual.get("reroutes", {})
	var routes_map: Dictionary = visual.get("routes", {})
	if reroutes.is_empty() or routes_map.is_empty():
		_reroute_stems_key.clear()
		_reroute_stems.clear()
		return _reroute_stems
	var was_sheet := sheet_geometry
	sheet_geometry = true
	var all_rerouted := {}
	var drawn_rerouted := {}
	var route_sig := {}
	var endpoint_sig := {}
	var reroute_sig := {}
	for key in routes_map:
		var handles: Array = routes_map[key]
		if handles.is_empty(): continue
		var edge: Dictionary = graph.edges.get(key, {})
		if edge.is_empty(): continue
		all_rerouted[key] = edge
		route_sig[key] = handles
		var out_sock := Ports.endpoint(edge, true)
		var in_sock := Ports.endpoint(edge, false)
		if has_socket(out_sock, true) and not endpoint_sig.has("out:" + out_sock):
			endpoint_sig["out:" + out_sock] = port_center(out_sock, true)
		if has_socket(in_sock, false) and not endpoint_sig.has("in:" + in_sock):
			endpoint_sig["in:" + in_sock] = port_center(in_sock, false)
		for handle_id in handles:
			if reroutes.has(handle_id) and not reroute_sig.has(handle_id):
				reroute_sig[handle_id] = tools.render_position(handle_id)
		if not compact_nodes.has(edge.from) and not tools.preview_detached(key):
			drawn_rerouted[key] = edge
	sheet_geometry = was_sheet
	if drawn_rerouted.is_empty():
		_reroute_stems_key.clear()
		_reroute_stems.clear()
		return _reroute_stems
	var drawn_keys := drawn_rerouted.keys()
	drawn_keys.sort()
	var key_sig: Array = [drawn_keys, route_sig, endpoint_sig, reroute_sig]
	if key_sig == _reroute_stems_key:
		return _reroute_stems
	_reroute_stems_key = key_sig.duplicate(true)
	reroute_stem_rebuilds += 1

	var all_segments: Array = Topology.segments(visual, all_rerouted)
	var incoming := {}
	var outgoing := {}
	for seg in all_segments:
		var from_id := str(seg.from)
		var to_id := str(seg.to)
		var from_is_rr := reroute_sig.has(from_id)
		var to_is_rr := reroute_sig.has(to_id)
		if not from_is_rr and not to_is_rr: continue
		if not (from_is_rr or endpoint_sig.has("out:" + from_id)): continue
		if not (to_is_rr or endpoint_sig.has("in:" + to_id)): continue
		var a: Vector2 = reroute_sig[from_id] if from_is_rr else endpoint_sig["out:" + from_id]
		var b: Vector2 = reroute_sig[to_id] if to_is_rr else endpoint_sig["in:" + to_id]
		if to_is_rr:
			var prev_in: Vector2 = incoming.get(to_id, Vector2.ZERO)
			incoming[to_id] = prev_in + (b - a).normalized()
		if from_is_rr:
			var prev_out: Vector2 = outgoing.get(from_id, Vector2.ZERO)
			outgoing[from_id] = prev_out + (b - a).normalized()
	var directions := {}
	for handle_id in reroute_sig:
		var inc: Vector2 = incoming.get(handle_id, Vector2.ZERO)
		var out: Vector2 = outgoing.get(handle_id, Vector2.ZERO)
		var direction := inc.normalized() + out.normalized()
		if direction.length_squared() < 0.000001:
			direction = out if out != Vector2.ZERO else inc
		directions[handle_id] = direction.normalized() if direction != Vector2.ZERO else Vector2.RIGHT

	var drawn_segments: Array = all_segments if drawn_rerouted.size() == all_rerouted.size() else Topology.segments(visual, drawn_rerouted)
	var stems: Array = []
	for seg in drawn_segments:
		var from_id := str(seg.from)
		var to_id := str(seg.to)
		var from_is_rr := reroute_sig.has(from_id)
		var to_is_rr := reroute_sig.has(to_id)
		if not from_is_rr and not to_is_rr: continue
		if not (from_is_rr or endpoint_sig.has("out:" + from_id)): continue
		if not (to_is_rr or endpoint_sig.has("in:" + to_id)): continue
		var a: Vector2 = reroute_sig[from_id] if from_is_rr else endpoint_sig["out:" + from_id]
		var b: Vector2 = reroute_sig[to_id] if to_is_rr else endpoint_sig["in:" + to_id]
		var out_dir: Vector2 = directions.get(from_id, Vector2.RIGHT) if from_is_rr else Vector2.RIGHT
		var in_dir: Vector2 = directions.get(to_id, Geometry.arrival_direction(a, b)) if to_is_rr else Geometry.arrival_direction(a, b)
		stems.append({
			"from": from_id,
			"to": to_id,
			"edges": seg.edges,
			"points": Geometry.sample_controls(Geometry.directed_controls(a, b, out_dir, in_dir)),
		})
	_reroute_stems = stems
	return _reroute_stems


func _draw_compact_bundle(painter: Node2D, bundle: String, link: Dictionary, members: Array) -> void:
	var styles: Array = []
	for key in members:
		if tools.preview_detached(key): continue
		var edge: Dictionary = graph.edges.get(key, {})
		var color := socket_color(Ports.endpoint(edge, true), true)
		styles.append([color, wire_pattern(edge)])
	if styles.is_empty(): return
	# Compact bundles carry several colors and must stay readable zoomed out.
	var pattern_scale := maxf(1.0, 0.5 / _wire_screen_scale)
	var width := (10.0 if tools.hovered in members else 8.0) * pattern_scale
	var entry: Node2D = painter.wire_entry("bundle:" + bundle, [link.points, styles, width, pattern_scale], link.source)
	if entry != null: entry.patterned_ribbon(link.points, styles, width, pattern_scale)


var drag_marker_layer: Node2D:
	set(value):
		if drag_marker_layer == value: return
		drag_marker_layer = value
		_drag_markers_drawn = false
		if is_instance_valid(drag_marker_layer) and _has_drag_markers():
			drag_marker_layer.queue_redraw()
var drag_marker_panes := {}:
	set(value):
		drag_marker_panes = value
		if is_instance_valid(drag_marker_layer) and (_drag_markers_drawn or _has_drag_markers()):
			drag_marker_layer.queue_redraw()
var _drag_markers_drawn := false

func _queue_socket_redraw() -> void:
	if is_instance_valid(socket_layer): socket_layer.queue_redraw()

func _has_drag_markers() -> bool:
	if drag_marker_panes.is_empty(): return false
	for queued in waiting.values():
		if drag_marker_panes.has(queued.source): return true
	for pulse in pulses:
		if drag_marker_panes.has(pulse.source): return true
	return false

func _queue_marker_redraw() -> void:
	if is_instance_valid(marker_layer): marker_layer.queue_redraw()
	if is_instance_valid(drag_marker_layer) and (_drag_markers_drawn or _has_drag_markers()):
		drag_marker_layer.queue_redraw()

func draw_sockets(painter: Node2D) -> void:
	if painter == socket_layer and not socket_layer.unproject.is_valid() and is_instance_valid(marker_layer):
		socket_layer.unproject = marker_layer.unproject
	if port_opacity <= 0.0: return
	var tint := Color(1, 1, 1, port_opacity)
	for output in [false, true]:
		for button: Button in sockets(output).values():
			if not button.visible: continue
			var center := button.position + button.size * 0.5
			var colors: Array = button.get_meta("bundle_colors", [])
			if colors.is_empty():
				painter.socket_dot(center, tint * button.get_meta("port_color"))
			var pitch: float = button.get_meta("stack_pitch", 6.0)
			for i in colors.size():
				painter.socket_dot(center + Vector2(0, (i - (colors.size() - 1) * 0.5) * pitch), tint * colors[i])


func draw_markers(painter: Node2D) -> void:
	if not is_instance_valid(graph): return
	var drew_drag := false
	for queued in waiting.values():
		if not drag_marker_panes.is_empty() and (painter == drag_marker_layer) != drag_marker_panes.has(queued.source): continue
		var point := queue_indicator_position(queued)
		if not point.is_finite(): continue
		if painter == drag_marker_layer: drew_drag = true
		if painter.clips_markers():
			var queued_route := _route(queued.source, queued.target, queued.key)
			if queued_route.is_empty(): continue
			var length: float = queued_route.link.lengths[-1]
			painter.marker_fraction = 1.0 if queued.get("received", false) != queued_route.reverse else minf(0.2, 12.0 / maxf(length, 0.001))
		var alpha := 0.35 + 0.65 * (0.5 + 0.5 * cos(blink_time / 1.2 * TAU))
		var indicator := Color(1.0, 0.3, 0.3, alpha) if queued.get("failed", false) else Color(1.0, 0.76, 0.35, alpha)
		if queued.get("received", false):
			painter.circle(point, 4.0, indicator, true, -1.0, true)
			indicator.a *= 0.4
		else:
			painter.circle(point, 6.5, Color("#14212a"), true, -1.0, true)
			painter.polyline(PackedVector2Array([point + Vector2(0, -4), point, point + Vector2(3, 2)]), indicator, 1.5)
		painter.arc(point, 6.5, 0, TAU, 24, indicator, 1.0, true)
	for pulse in pulses:
		if not drag_marker_panes.is_empty() and (painter == drag_marker_layer) != drag_marker_panes.has(pulse.source): continue
		var route := _pulse_route(pulse)
		if route.is_empty(): continue
		if painter == drag_marker_layer: drew_drag = true
		var link: Dictionary = route.link
		var total: float = link.lengths[-1]
		# A camera update can change the wire length between process and draw.
		var frame: Vector4 = graph.pulse_frame(pulse, total)
		if painter.clips_markers():
			var fraction := clampf(frame.x / maxf(total, 0.001), 0.0, 1.0)
			painter.marker_fraction = 1.0 if frame.z > 0.0 else (1.0 - fraction if route.reverse else fraction)
		if frame.z > 0.0:
			var center := _arrival_marker(link)
			var tick := PackedVector2Array([center + Vector2(-5, 0), center + Vector2(-1, 4), center + Vector2(6, -5)])
			var alpha := frame.y
			painter.polyline(tick, Color(Color("#14212a"), alpha), 5.0)
			painter.polyline(tick, Color(Color("#89ddbd"), alpha), 2.5)
			continue
		if pulse.get("failed", false):
			# Sample the same sheet polyline that the wire renderer paints. Even
			# a disconnected route remains on that sheet throughout camera motion.
			var point := _shown_along(link, minf(total, frame.x))
			var alpha := frame.y
			var unit: float = painter.local_width(_layout_project.call(point), 1.0)
			if is_finite(unit): painter.sheet_failure(point, unit, alpha, _shown_route(link.points, link.source, link.target) if route.detached else PackedVector2Array())
			continue
		var output := Ports.port_id(str(pulse.get("key", "")).get_slice(">", 0))
		var spec := {}
		for port in Ports.ports(graph.nodes.get(pulse.source, {}), true):
			if port.id == output: spec = port.get("icon", {})
		var color := socket_color(str(pulse.get("key", "")).get_slice(">", 0), true)
		if not spec.is_empty():
			if frame.x <= total:
				var point := Geometry.at_distance(link.points, link.lengths, total - frame.x if route.reverse else frame.x)
				painter.symbol(point, spec, color)
			continue
		# A small fading trail makes direction clear even on short connections.
		for i in range(3, -1, -1):
			var distance: float = frame.x - i * 7.0
			if distance < 0 or distance > total: continue
			if painter.clips_markers():
				painter.marker_fraction = (total - distance if route.reverse else distance) / maxf(total, 0.001)
			var point := Geometry.at_distance(link.points, link.lengths, total - distance if route.reverse else distance)
			painter.circle(point, 3.2 - i * 0.55, Color(color, 1.0 - i * 0.23), true, -1.0, true)
	if painter == drag_marker_layer: _drag_markers_drawn = drew_drag
	if painter.clips_markers(): painter.marker_fraction = 0.0


func _draw() -> void:
	var profiled_started := Time.get_ticks_usec()
	_draw_body()
	preload("res://graffitty/frame_profile.gd").add("AgentGraphOverlay._draw", Time.get_ticks_usec() - profiled_started)


func _draw_body() -> void:
	tools.draw_overlay()
	if not dragging.is_empty() and has_socket(dragging, true):
		var destination := snap_socket(cursor, false, Ports.node_id(dragging))
		var valid := not destination.is_empty()
		var target := port_center(destination, false) if valid else cursor
		var preview: PackedVector2Array = tools.route_points(dragging + ">" + destination, port_center(dragging, true), target).points
		draw_preview_wire(preview, dragging)
		draw_arc(target, 9, 0, TAU, 24, Color("c5f5e4") if valid else Color("ffd47a"), 2, true)


## Neutral preview: a combined port has not chosen its output yet; the drop asks.
const UNCHOSEN_WIRE := Color("8b949c")


func draw_preview_wire(points: PackedVector2Array, source: String, previous_edge: Dictionary = {}) -> void:
	if previous_edge.is_empty() and compact_nodes.has(Ports.node_id(source)):
		draw_wire(self, points, UNCHOSEN_WIRE, 3, false, false)
		return
	var pattern := wire_pattern(previous_edge, source)
	var color_source := source if has_socket(source, true) else Ports.endpoint(previous_edge, true) if previous_edge.has("from") else ""
	var color := socket_color(color_source, true) if has_socket(color_source, true) else Color("ffd47a")
	if pattern == "dotted": color = Color("80909e")
	draw_wire(self, points, color, 3, pattern == "dashed", pattern == "dotted")


func _box() -> StyleBoxFlat:
	var style := StyleBoxFlat.new()
	style.bg_color = Color("14212a")
	style.border_color = Color("436878")
	style.set_border_width_all(1)
	style.set_corner_radius_all(8)
	style.content_margin_left = 10
	style.content_margin_right = 10
	style.content_margin_top = 8
	style.content_margin_bottom = 8
	return style


func wire_pattern(edge: Dictionary, preview_source := "") -> String:
	# Keep one port lookup for both the preview mode and explicit style.
	var preview := not preview_source.is_empty()
	var node_id := Ports.node_id(preview_source) if preview else str(edge.get("from", ""))
	var id := Ports.port_id(preview_source) if preview else str(edge.get("from_port", ""))
	var declared := Ports.ports(graph.nodes.get(node_id, {}), true)
	var output := Ports.resolve_declared(declared, id)
	var style := ""
	var mode := ""
	for port in declared:
		if port.id == output:
			style = port.get("line_style", "")
			if preview and not output.is_empty(): mode = port.get("mode", "send")
			break
	return Ports._core().wire_pattern(edge, style, mode, float(edge.get("stop_at", 0.0)), Time.get_unix_time_from_system())


func draw_wire(painter: CanvasItem, points: PackedVector2Array, color: Color, width: float, dashed: bool, dotted := false) -> void:
	if points.size() < 2: return
	# Preview coordinates are already on screen; established wires use the
	# canvas adapter. Both paths share the same line-pattern renderer.
	var circle := Callable(painter, "draw_circle" if painter == self else "circle")
	var polyline := Callable(painter, "draw_polyline" if painter == self else "polyline")
	var pattern_scale := 1.0 if painter == self else maxf(1.0, 1.0 / _wire_screen_scale)
	if dotted:
		var lengths := Geometry.distances(points)
		var distance := 0.0
		while distance < lengths[-1]:
			circle.call(Geometry.at_distance(points, lengths, distance), width * 0.65, color, true, -1.0, true)
			distance += 7.0 * pattern_scale
		return
	polyline.call(points, Color(0.08, 0.13, 0.16, color.a), 4.0 * pattern_scale, true)
	if not dashed:
		polyline.call(points, color, width, true)
		return
	# One retained batch, not hundreds of GDScript calls and GPU buffers.
	var segments := Geometry.dashed_segments(points, 10.0 * pattern_scale, 6.0 * pattern_scale)
	# A drag can begin with coincident endpoints. Godot requires a nonempty
	# list of endpoint pairs, even when there is nothing visible to paint yet.
	if segments.size() < 2 or segments.size() % 2 != 0: return
	if painter == self: draw_multiline(segments, color, width, true)
	else: painter.multiline(segments, color, width, true)


func redraw() -> void:
	queue_redraw()
	if is_instance_valid(wire_layer): wire_layer.queue_redraw()
	_queue_socket_redraw()
	_queue_marker_redraw()

func mount_wire_layer(canvas: Control, unproject: Callable) -> void:
	wire_layer.unproject = unproject
	marker_layer.unproject = unproject
	if is_instance_valid(socket_layer): socket_layer.unproject = unproject
	if marker_layer.get_parent() != canvas:
		marker_layer.reparent(canvas, false)
		canvas.move_child(marker_layer, 0)
	if wire_layer.get_parent() != canvas:
		# Geometry is already unprojected into sheet coordinates. Retaining the
		# overlay's global transform adds the title strip's offset a second time.
		wire_layer.reparent(canvas, false)
		canvas.move_child(wire_layer, 0)
	redraw()

func _notification(what: int) -> void:
	var profiled_started := Time.get_ticks_usec()
	_notification_body(what)
	preload("res://graffitty/frame_profile.gd").add("AgentGraphOverlay._notification", Time.get_ticks_usec() - profiled_started)


func _notification_body(what: int) -> void:
	if what == NOTIFICATION_TRANSLATION_CHANGED and is_node_ready():
		if not hover_edge.is_empty(): edge_hint_text.text = edge_tooltip(hover_edge)
