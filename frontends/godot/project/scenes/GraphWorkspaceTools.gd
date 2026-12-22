# SPDX-License-Identifier: GPL-2.0-or-later
# Blender interaction translations: see docs/developers/automation-and-extensions/blender-node-links.md.
extends Node
## Preview graph edits locally; publish their final geometry through workspace authority.
const Topology := preload("res://scenes/GraphVisualTopology.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const Ports := preload("res://scenes/GraphPorts.gd")
const Geometry := preload("res://scenes/GraphLinkGeometry.gd")
var overlay: Control
var view: Control
var selected: Dictionary = {}
var remote_offsets := {}
var remote_weight := 0.0
var remote_tab := -1
var local_visual := {"routes": {}}
## Shared undo/redo (workspace-core graph_history).
var history: RefCounted = ClassDB.instantiate(&"GraphHistory")
var gesture: Dictionary = {}
var cut := PackedVector2Array()
var before: Dictionary = {}
var tab_id := -1
var hovered := ""
var path_action := "cut"
var undo_key_held := false
var reroute_menu: PopupMenu
var wire_menu: PopupMenu
var wire_menu_key := ""
enum WireAction { INSPECT, PAUSE, REMOVE }
var inspection_click := 0
var camera_tween: Tween
var animate_camera := true
## Selection glow spec (scene-core workspace_outline), read once.
var outline: RefCounted = ClassDB.instantiate("SceneWorkspaceOutline")
var outline_spec: Dictionary = outline.spec()
var glow_width: float = outline_spec.glow_width
var glow_alpha: float = outline_spec.glow_alpha
var selection_glow := StyleBoxFlat.new()

func _ready() -> void:
	selection_glow.draw_center = false
	selection_glow.set_border_width_all(0)
	selection_glow.shadow_color = Color(outline_spec.tint, glow_alpha)
	selection_glow.shadow_size = int(glow_width)
	selection_glow.shadow_offset = Vector2.ZERO
	selection_glow.corner_detail = 12
	overlay = get_parent()

func visual() -> Dictionary:
	if view == null:
		Topology.ensure(local_visual)
		return local_visual
	var group: Dictionary = view.host.workspace_layout.tab(view.host.workspace_layout.active)
	if not group.has("graph_visual"): group["graph_visual"] = {"routes": {}}
	Topology.ensure(group.graph_visual)
	return group.graph_visual

func sync() -> void:
	if view != null and tab_id != view.host.workspace_layout.active:
		tab_id = view.host.workspace_layout.active
		selected.clear()
		gesture.clear()
		cut.clear()
	# Reconnect temporarily removes an edge before transferring its route.
	# Wait for the edit to finish before collecting unreferenced reroutes.
	if before.is_empty() and is_instance_valid(overlay.graph):
		Topology.prune(visual(), overlay.graph.edges)
	for key in selected.keys():
		if not overlay.ports.has(key) and not visual().reroutes.has(key): selected.erase(key)

func selection() -> Array:
	if not selected.is_empty(): return selected.keys()
	if view != null and overlay.ports.has(view.host.pane_focus): return [view.host.pane_focus]
	return []

func _snapshot() -> Dictionary:
	return {"edges": overlay.graph.edges, "visual": visual(), "tab": tab_id, "items": pane_items(), "layout": _layout_snapshot()}

func begin_edit() -> void:
	# The edit mutates the live wires and visual; items and layout are copies.
	before = _snapshot()
	before.edges = overlay.graph.edges.duplicate(true)
	before.visual = visual().duplicate(true)

func _layout_snapshot() -> Dictionary:
	return view.host.workspace_layout.tab(tab_id).get("tree", {}).duplicate(true) if view != null else {}

func finish_edit() -> void:
	if before.is_empty(): return
	Topology.prune(visual(), overlay.graph.edges)
	history.record(before, _snapshot())
	var base: Dictionary = before.visual
	before = {}
	refresh()
	_publish_visual(base)

func _publish_visual(base: Dictionary) -> void:
	if view == null: return
	var group: Dictionary = view.host.workspace_layout.tab(tab_id)
	group["_graph_base"] = base
	view.host.ui_changed.emit()
	group.erase("_graph_base")

## Restore the next step through the shared planner; it refuses edits that
## would overwrite a change made elsewhere. The server still validates the
## published visual against its base revision.
func restore_edit(backwards: bool) -> bool:
	var plan: Dictionary = history.plan(backwards, _snapshot(), overlay.graph.nodes)
	if plan.is_empty(): return false
	if plan.has("warning"):
		push_warning(str(plan.warning))
		return false
	for key in plan.items:
		var item := Layout.find(view.host.workspace_layout.tab(tab_id).tree, key)
		item.clear()
		item.merge(plan.items[key].duplicate(true))
	for edge in plan.connect: overlay.graph.connect_nodes(edge)
	for edge in plan.disconnect: overlay.graph.disconnect_edge(edge)
	if plan.has("layout"):
		view.host.workspace_layout.tab(tab_id).tree = plan.layout.duplicate(true)
	if plan.has("visual"):
		var data := visual()
		data.clear()
		data.merge(plan.visual)
	refresh()
	_publish_visual(plan.base)
	return true

func undo() -> void:
	if restore_edit(true): history.commit(true)

func redo() -> void:
	if restore_edit(false): history.commit(false)

## Undo and redo steps available.
func undo_depth() -> Vector2i:
	return history.depth()

func refresh() -> void:
	if view != null: view.refresh()
	else: overlay.redraw()

func render_position(id: String) -> Vector2:
	var point: Vector2 = visual().reroutes[id].position
	if remote_tab == tab_id and before.is_empty():
		point += Vector2(remote_offsets.get(id, Vector2.ZERO)) * remote_weight
	return point

func to_canvas(point: Vector2) -> Vector2:
	return view.canvas_point_at(point) if view != null else point

func to_screen(point: Vector2) -> Vector2:
	if overlay.sheet_geometry: return point
	if overlay._layout_project.is_valid(): return overlay._layout_project.call(overlay.shown_point(point))
	return view.view_point(point) if view != null else point

var route_cache := {}
## Edge key -> Vector3i(down, across, up) lanes for automatic return wires.
var return_lanes := {}
var route_builds := 0
var lane_planner: RefCounted = ClassDB.instantiate("ReturnLanePlanner")

# Plan return lanes once for all automatic wires, from resting sockets and
# pane bounds, so camera and zoom effects never replan. The shared Rust
# planner keeps runs of different wires apart and reuses its plan under jitter.
func prepare_routes(edges: Array) -> void:
	var live := {}
	var keys := PackedStringArray()
	var sources := PackedVector2Array()
	var targets := PackedVector2Array()
	var bottoms := PackedFloat32Array()
	for edge in edges:
		var key := Ports.edge_key(edge)
		live[key] = true
		var source := Ports.endpoint(edge, true)
		if not overlay.has_socket(source, true) or not visual().routes.get(key, []).is_empty(): continue
		var a := _routing_output(source)
		var b: Vector2 = overlay.routing_sockets.get("in:" + Ports.endpoint(edge, false), Vector2.INF)
		if not a.is_finite() or not b.is_finite(): continue
		var bottom := maxf(a.y, b.y)
		for node in [Ports.node_id(source), Ports.node_id(Ports.endpoint(edge, false))]:
			if overlay.routing_bounds.has(node): bottom = maxf(bottom, overlay.routing_bounds[node].end.y)
		keys.append(key)
		sources.append(a)
		targets.append(b)
		bottoms.append(bottom)
	var planned: PackedInt32Array = lane_planner.plan(keys, sources, targets, bottoms)
	return_lanes.clear()
	for i in keys.size():
		return_lanes[keys[i]] = Vector3i(planned[3 * i], planned[3 * i + 1], planned[3 * i + 2])
	for key in route_cache.keys():
		if not live.has(key): route_cache.erase(key)

func route_points(key: String, a: Vector2, b: Vector2, interaction := false, route_key := "") -> Dictionary:
	if not overlay.sheet_geometry: return _route_points(key, a, b, interaction, route_key)
	var compact: bool = overlay.compact_nodes.has(Ports.node_id(key.get_slice(">", 0)))
	var authored: bool = not compact and not visual().routes.get(key if route_key.is_empty() else route_key, []).is_empty()
	var resting_a: Vector2 = overlay.routing_sockets.get("out:" + key.get_slice(">", 0), a)
	var resting_b: Vector2 = overlay.routing_sockets.get("in:" + key.get_slice(">", 1), b)
	# Return lanes must clear the displayed rectangles. Blending endpoint
	# offsets across a resting return lane tilts it through enlarged panes.
	var display_route := authored or Geometry.is_return_wire(resting_a, resting_b)
	var route_a := a if display_route else resting_a
	var route_b := b if display_route else resting_b
	var bounds: Dictionary = overlay._layout_rectangles if display_route else overlay.routing_bounds
	# Peers affect an automatic route only through its assigned lane.
	var signature: Array = [route_a, route_b, resting_a, resting_b,
		bounds.get(Ports.node_id(key.get_slice(">", 0))),
		bounds.get(Ports.node_id(key.get_slice(">", 1))),
		return_lanes.get(key, Vector3i.ZERO), visual() if authored else {}, remote_weight if authored else 0.0, compact]
	var cached: Dictionary = route_cache.get(key, {})
	if cached.get("signature", []) != signature:
		route_builds += 1
		cached = {"signature": signature.duplicate(true), "route": _route_points(key, route_a, route_b, interaction, route_key)}
		route_cache[key] = cached
	return cached.route if display_route else Geometry.deform_endpoints(cached.route, a - resting_a, b - resting_b)

func _route_points(key: String, a: Vector2, b: Vector2, interaction := false, route_key := "") -> Dictionary:
	var route: Array = visual().routes.get(key if route_key.is_empty() else route_key, [])
	# Compact bundles are a presentation of node-to-node connectivity. Keep
	# authored per-edge reroutes intact, but reveal them only in expanded view.
	if overlay.compact_nodes.has(Ports.node_id(key.get_slice(">", 0))): route = []
	if route.is_empty():
		return _automatic_route(key, a, b)
	var anchors: Array[Vector2] = [a]
	var ids: Array = [key.get_slice(">", 0)]
	for id in route:
		anchors.append(to_screen(render_position(id)))
		ids.append(id)
	anchors.append(b)
	ids.append(key.get_slice(">", 1))
	var points := PackedVector2Array()
	var first := PackedVector2Array()
	var last := PackedVector2Array()
	for i in range(1, anchors.size()):
		last = reroute_controls(str(ids[i - 1]), str(ids[i]), anchors[i - 1], anchors[i])
		if first.is_empty(): first = last
		var segment := Geometry.sample_controls(last)
		points.append_array(segment if points.is_empty() else segment.slice(1))
	return {"points": points, "first": first, "last": last}

func _automatic_route(key: String, a: Vector2, b: Vector2) -> Dictionary:
	var source: Vector2 = overlay.routing_sockets.get("out:" + key.get_slice(">", 0), a) if overlay.sheet_geometry else a
	var target: Vector2 = overlay.routing_sockets.get("in:" + key.get_slice(">", 1), b) if overlay.sheet_geometry else b
	var bottom := maxf(a.y, b.y)
	var lanes := Vector3i.ZERO
	if Geometry.is_return_wire(source, target):
		var bounds: Dictionary = overlay._layout_rectangles if overlay.sheet_geometry else overlay.pane_screen_bounds
		for node in key.split(">"):
			if bounds.has(Ports.node_id(node)):
				bottom = maxf(bottom, bounds[Ports.node_id(node)].end.y)
		lanes = return_lanes.get(key, Vector3i.ZERO)
	return Geometry.presented_route(source, target, a, b, bottom, lanes)

func _routing_output(id: String) -> Vector2:
	return overlay.routing_sockets.get("out:" + id, overlay.port_center(id, true)) if overlay.sheet_geometry else overlay.port_center(id, true)

func socket_position(id: String, output: bool) -> Vector2:
	return to_screen(render_position(id)) if visual().reroutes.has(id) else overlay.port_center(id, output)

func reroute_direction(id: String) -> Vector2:
	var incoming := Vector2.ZERO
	var outgoing := Vector2.ZERO
	var at := socket_position(id, true)
	# Unique shared stems count once, so fan-out does not duplicate the input.
	for segment in Topology.segments(visual(), overlay.graph.edges):
		if segment.to == id: incoming += (at - socket_position(segment.from, true)).normalized()
		if segment.from == id: outgoing += (socket_position(segment.to, false) - at).normalized()
	var direction := incoming.normalized() + outgoing.normalized()
	if direction.length_squared() < 0.000001:
		direction = outgoing if outgoing != Vector2.ZERO else incoming
	return direction.normalized() if direction != Vector2.ZERO else Vector2.RIGHT

func reroute_controls(source: String, target: String, a: Vector2, b: Vector2) -> PackedVector2Array:
	return Geometry.directed_controls(a, b,
		reroute_direction(source) if visual().reroutes.has(source) else Vector2.RIGHT,
		reroute_direction(target) if visual().reroutes.has(target) else Geometry.arrival_direction(a, b))

func hit_wire(point: Vector2, reach := 9.0) -> Dictionary:
	var nearest := reach
	var result := {}
	for link in overlay.links:
		if not link.screen_bounds.grow(nearest).has_point(point): continue
		var path: PackedVector2Array = link.points
		for i in range(1, path.size()):
			var hit := Geometry2D.get_closest_point_to_segment(point, path[i - 1], path[i])
			var distance := point.distance_to(hit)
			if distance < nearest:
				nearest = distance
				result = link
	return result

func add_reroute(link: Dictionary, point: Vector2) -> void:
	var closest := {}
	var best := INF
	for segment in visual_segments():
		if overlay.link_key(link) not in segment.edges: continue
		var points: PackedVector2Array = segment.points
		for i in range(1, points.size()):
			var distance := point.distance_to(Geometry2D.get_closest_point_to_segment(point, points[i - 1], points[i]))
			if distance < best:
				best = distance
				closest = segment
	if closest.is_empty(): return
	begin_edit()
	insert_reroutes([{ "segment": closest, "position": to_canvas(point) }])
	finish_edit()

func insert_reroutes(cuts: Array) -> void:
	selected.clear()
	for id in Topology.insert_reroutes(visual(), overlay.graph.edges, cuts):
		selected[id] = true

var _segments_snapshot: Array = []
var _segments_cache: Array = []

func visual_segments(visible_preview := false, interaction := true) -> Array:
	if not overlay.sheet_geometry:
		overlay.sheet_geometry = true
		var sheet := visual_segments(visible_preview, interaction)
		overlay.sheet_geometry = false
		var screen: Array = []
		for original in sheet:
			var segment: Dictionary = original.duplicate()
			var projected := PackedVector2Array()
			for point in original.points: projected.append(to_screen(point))
			segment.points = projected
			segment.dim = segment_dim(projected[0], projected[-1])
			screen.append(segment)
		return screen
	var result: Array = []
	var edges: Dictionary = overlay.graph.edges.duplicate()
	if visible_preview:
		for key in edges.keys():
			if preview_detached(key): edges.erase(key)
	var positions := {}
	for output in [false, true]:
		for key in overlay.sockets(output): positions[("out:" if output else "in:") + key] = overlay.port_center(key, output)
	for id in visual().reroutes: positions[id] = to_screen(render_position(id))
	var snapshot: Array = [edges, visual(), positions, overlay.routing_bounds, interaction]
	if snapshot == _segments_snapshot: return _segments_cache
	_segments_snapshot = snapshot.duplicate(true)
	for segment in Topology.segments(visual(), edges):
		if not (overlay.has_socket(segment.from, true) or visual().reroutes.has(segment.from)): continue
		if not (overlay.has_socket(segment.to, false) or visual().reroutes.has(segment.to)): continue
		var a: Vector2 = to_screen(render_position(segment.from)) if visual().reroutes.has(segment.from) else overlay.port_center(segment.from, true)
		var b: Vector2 = to_screen(render_position(segment.to)) if visual().reroutes.has(segment.to) else overlay.port_center(segment.to, false)
		segment.dim = 1.0 # Screen-dependent fading is a canvas modulate, not geometry.
		if not visual().reroutes.has(segment.from) and not visual().reroutes.has(segment.to):
			segment.points = route_points(segment.from + ">" + segment.to, a, b, interaction).points
		else:
			segment.points = Geometry.sample_controls(reroute_controls(segment.from, segment.to, a, b))
		result.append(segment)
	_segments_cache = result
	return result

func bounds_for(keys: Array) -> Rect2:
	var bounds := Rect2()
	if view == null: return bounds
	for key in keys:
		var rect := Rect2()
		if view.pane_rects.has(key): rect = view.pane_rects[key]
		elif visual().reroutes.has(key): rect = Rect2(visual().reroutes[key].position - Vector2(5, 5), Vector2(10, 10))
		if rect.has_area(): bounds = rect if not bounds.has_area() else bounds.merge(rect)
	return bounds

func frame_keys(keys: Array) -> void:
	if view == null: return
	var bounds := bounds_for(keys)
	if not bounds.has_area(): return
	# space_node_view_flag: expand the limiting axis, then scale bounds by 1.1.
	var aspect := view.size.x / maxf(view.size.y, 1.0)
	if aspect < bounds.size.x / bounds.size.y:
		bounds = bounds.grow_individual(0, bounds.size.x / aspect / 4.0, 0, bounds.size.x / aspect / 4.0)
	else:
		bounds = bounds.grow_individual(bounds.size.y * aspect / 4.0, 0, bounds.size.y * aspect / 4.0, 0)
	bounds = Rect2(bounds.get_center() - bounds.size * 0.55, bounds.size * 1.1)
	view._cancel_main_magnet()
	view.enter_overview()
	var center := bounds.get_center()
	var zoom := clampf(minf(view.size.x / bounds.size.x, view.size.y / bounds.size.y), 0.05, 6.0)
	if camera_tween != null: camera_tween.kill()
	var start_center: Vector2 = view.navigation_center
	var start_zoom: float = view.navigation_zoom
	if not animate_camera:
		apply_camera(center, zoom)
		return
	camera_tween = create_tween()
	camera_tween.tween_method(func(t: float):
		var smooth := t * t * (3.0 - 2.0 * t)
		apply_camera(start_center.lerp(center, smooth), 1.0 / lerpf(1.0 / start_zoom, 1.0 / zoom, smooth))
	, 0.0, 1.0, maxf(0.001, 0.25 * camera_factor(start_center, start_zoom, center, zoom)))

func apply_camera(center: Vector2, zoom: float) -> void:
	view.navigation_center = center
	view.navigation_zoom = zoom
	view._apply_navigation()
	view.refresh()

func fit_selected() -> void: frame_keys(selection())

func fit_connected() -> void:
	var keys := selection().duplicate()
	var i := 0
	while i < keys.size():
		for edge in overlay.graph.edges.values():
			if edge.from == keys[i] and overlay.ports.has(edge.to) and edge.to not in keys: keys.append(edge.to)
			if edge.to == keys[i] and overlay.ports.has(edge.from) and edge.from not in keys: keys.append(edge.from)
		i += 1
	frame_keys(keys)

func outlined_panes() -> Array:
	if not overlay.editing: return []
	var focus: Variant = view.host.pane_focus if view != null and view.host != null else null
	return outline.outlined_panes(selected, focus if overlay.ports.has(focus) else null)


func draw_selection(painter: Node2D) -> void:
	if view != null and view.overview_fade > 0.0:
		for key in outlined_panes():
			if view.pane_rects.has(key):
				var rect: Rect2 = view.pane_rects[key]
				var pane_scale := 1.0
				if view.panes.has(key):
					var pane: Control = view.panes[key]
					rect = pane.get_transform() * Rect2(Vector2.ZERO, pane.size)
					pane_scale = pane.scale.x
				var radius := 12.0
				if is_instance_valid(view.host.get("world")):
					radius = float(view.host.world.terminal_window.corner_radius)
				# Draw on the sheet with the pane, so perspective and curvature
				# transform its whole outline instead of only two opposite corners.
				selection_glow.set_corner_radius_all(roundi(radius * pane_scale))
				selection_glow.shadow_size = maxi(1, roundi(glow_width * pane_scale))
				selection_glow.shadow_color.a = glow_alpha * view.overview_fade
				painter.sheet_style_box(selection_glow, rect)

func _preview_previous_edge(edge: Dictionary) -> Dictionary:
	return {} if gesture.get("kind") == "new_input" else edge

func draw_overlay() -> void:
	if overlay.port_opacity <= 0.0: return
	var tint := Color(1, 1, 1, overlay.port_opacity)
	for id in visual().reroutes:
		var at := to_screen(render_position(id))
		overlay.draw_circle(at, 5, tint * Color("14212a"))
		overlay.draw_arc(at, 5, 0, TAU, 16, tint * (Color("ffd47a") if selected.has(id) else Color("89ddbd")), 1.5, true)
	if not overlay.editing: return
	if cut.size() > 1: overlay.draw_polyline(cut, Color("ff8585"), 2, true)
	if gesture.get("kind") in ["reconnect", "new_input"]:
		var edges: Array = gesture.get("edges", [gesture.get("edge", {})])
		if gesture.kind == "new_input": edges = [{"from": "", "to": Ports.node_id(gesture.node), "to_port": Ports.port_id(gesture.node)}]
		var exclude := Ports.node_id(gesture.node) if gesture.kind == "new_input" else ""
		var snapped: String = overlay.snap_socket(gesture.at, gesture.end == "from", exclude)
		var target: Vector2 = gesture.at if snapped.is_empty() else overlay.port_center(snapped, gesture.end == "from")
		for edge in edges:
			var a: Vector2 = target if gesture.end == "from" else overlay.port_center(Ports.endpoint(edge, true), true)
			var b: Vector2 = target if gesture.end == "to" else overlay.port_center(Ports.endpoint(edge, false), false)
			var source: String = snapped if gesture.end == "from" else Ports.endpoint(edge, true)
			var destination: String = snapped if gesture.end == "to" else Ports.endpoint(edge, false)
			var route_key: String = Ports.edge_key(edge)
			var preview := route_points(source + ">" + destination, a, b, false, route_key)
			overlay.draw_preview_wire(preview.points, source, _preview_previous_edge(edge))
			overlay.draw_arc(target, 9, 0, TAU, 24, Color("ffd47a"), 1.5, true)

func cut_links() -> void:
	# Freeze the intersection set before mutating topology (Blender operators).
	var cuts: Array = []
	for segment in visual_segments():
		if segment.dim < 0.5: continue
		var intersection: Variant = null
		for i in range(1, mini(cut.size(), 256)):
			for j in range(1, segment.points.size()):
				intersection = Geometry2D.segment_intersects_segment(cut[i - 1], cut[i], segment.points[j - 1], segment.points[j])
				if intersection != null: break
			if intersection != null: break
		if intersection != null: cuts.append({"segment": segment, "position": to_canvas(intersection)})
	if not cuts.is_empty():
		begin_edit()
		if path_action == "reroute": insert_reroutes(cuts)
		else:
			var affected := {}
			for hit in cuts:
				for key in hit.segment.edges: affected[key] = not hit.segment.muted
			for key in affected:
				if not overlay.graph.edges.has(key): continue
				var edge: Dictionary = overlay.graph.edges[key].duplicate()
				if path_action == "mute":
					edge.muted = affected[key]
					overlay.graph.connect_nodes(edge)
				else:
					overlay.graph.disconnect_edge(edge)
					visual().routes.erase(key)
		finish_edit()
	cut.clear()

func reconnect(edge: Dictionary, endpoint: String, node: String, transaction := true, batch_keys: Array = [], route_remap: Dictionary = {}) -> bool:
	var replacement := edge.duplicate()
	replacement[endpoint] = Ports.node_id(node)
	replacement[endpoint + "_port"] = Ports.port_id(node)
	if replacement.from == replacement.to or Ports.edge_key(replacement) == Ports.edge_key(edge): return false
	if overlay.graph.edges.has(Ports.edge_key(replacement)):
		push_warning("That connection already exists.")
		return false
	if transaction: begin_edit()
	var result: Dictionary = overlay.graph.connect_nodes(replacement)
	if result.has("error"):
		before = {}
		return false
	overlay.graph.disconnect_edge(edge)
	var old_key: String = Ports.edge_key(edge)
	if visual().routes.has(old_key):
		var route: Array = visual().routes[old_key].duplicate()
		if endpoint == "from":
			for i in route.size():
				var id: String = route[i]
				var shared_outside_batch := false
				for key in visual().routes:
					if key != old_key and key not in batch_keys and id in visual().routes[key]: shared_outside_batch = true
				if shared_outside_batch:
					if not route_remap.has(id):
						var copy := Topology.allocate()
						visual().reroutes[copy] = visual().reroutes[id].duplicate(true)
						route_remap[id] = copy
					route[i] = route_remap[id]
		visual().routes[Ports.edge_key(replacement)] = route
		visual().routes.erase(old_key)
	if transaction: finish_edit()
	return true

func handle_undo_shortcut(event: InputEvent) -> bool:
	if not event is InputEventKey or event.keycode != KEY_Z:
		return false
	if undo_key_held:
		if not event.pressed: undo_key_held = false
		return true
	var focus := get_viewport().gui_get_focus_owner()
	if focus is LineEdit or focus is TextEdit:
		return false
	# Browser content and canvas editors own keyboard editing even though
	# their focus is inside the workspace's separate viewport.
	if view != null and view.has_text_focus():
		return false
	var command: bool = event.meta_pressed and not event.ctrl_pressed if OS.get_name() == "macOS" else event.ctrl_pressed and not event.meta_pressed
	if not event.pressed or not command or event.alt_pressed:
		return false
	undo_key_held = true
	if not event.echo:
		if event.shift_pressed: redo()
		else: undo()
	return true

func open_reroute_menu(id: String) -> void:
	if not visual().reroutes.has(id): return
	if not selected.has(id): selected = {id: true}
	if not is_instance_valid(reroute_menu):
		reroute_menu = PopupMenu.new()
		reroute_menu.prefer_native_menu = true
		reroute_menu.id_pressed.connect(func(_action): delete_visual_selection.call_deferred())
		add_child(reroute_menu)
	reroute_menu.clear()
	reroute_menu.add_item("Remove reroutes" if selected.keys().filter(func(key): return visual().reroutes.has(key)).size() > 1 else "Remove reroute")
	preload("res://scenes/input/PointerPopup.gd").open(reroute_menu)
	overlay.redraw()

func open_wire_menu(key: String) -> void:
	if not overlay.graph.edges.has(key): return
	wire_menu_key = key
	if not is_instance_valid(wire_menu):
		wire_menu = PopupMenu.new()
		wire_menu.prefer_native_menu = false
		wire_menu.id_pressed.connect(func(action): _wire_action.call_deferred(action))
		add_child(wire_menu)
	wire_menu.clear()
	wire_menu.add_item("Queue Inspector", WireAction.INSPECT)
	var paused: bool = overlay.graph.edges[key].get("muted", false)
	wire_menu.add_item("Resume connection" if paused else "Pause connection", WireAction.PAUSE)
	wire_menu.add_separator()
	var Icons := preload("res://scenes/PaneIcons.gd")
	wire_menu.add_icon_item(Icons.trash(), "Remove connection", WireAction.REMOVE)
	preload("res://scenes/PopupChrome.gd").mark_danger(wire_menu, wire_menu.get_item_index(WireAction.REMOVE))
	preload("res://scenes/input/PointerPopup.gd").open(wire_menu)

func _wire_action(action: int) -> void:
	var key := wire_menu_key
	if not overlay.graph.edges.has(key): return
	if action == WireAction.INSPECT:
		overlay.open_queue_inspector(key)
		return
	# One undo step, matching the Ctrl+Alt mute and Ctrl cut gestures.
	begin_edit()
	var edge: Dictionary = overlay.graph.edges[key].duplicate()
	if action == WireAction.PAUSE:
		edge.muted = not edge.get("muted", false)
		overlay.graph.connect_nodes(edge)
	elif action == WireAction.REMOVE:
		overlay.graph.disconnect_edge(edge)
		visual().routes.erase(key)
	finish_edit()

func _input(event: InputEvent) -> void:
	if (event is InputEventMouseButton or event is InputEventKey) and event.pressed:
		inspection_click += 1
	if handle_undo_shortcut(event):
		get_viewport().set_input_as_handled()
		return
	if not overlay.editing: return
	# Other keyboard input belongs to the terminal; Escape cancels graph gestures.
	if event is InputEventKey and event.pressed and not event.echo:
		if event.keycode == KEY_ESCAPE and (not gesture.is_empty() or not cut.is_empty()):
			if gesture.get("kind") == "waypoint": visual().reroutes[gesture.id].position = gesture.original
			if not before.is_empty():
				var data := visual()
				data.clear()
				data.merge(before.visual.duplicate(true))
			gesture.clear()
			cut.clear()
			before = {}
			refresh()
			get_viewport().set_input_as_handled()
		return
	if not event is InputEventMouse: return
	# GUI has not run yet. An idle graph cannot take clicks or hover from a
	# panel/popup or from outside the clipped workspace, at any camera zoom.
	if view != null and not view.graph_pointer_allowed(event.position) and gesture.get("kind") != "waypoint" and cut.is_empty():
		if gesture.get("kind") == "inspect_wire" or (event is InputEventMouseButton and not event.pressed):
			gesture.clear()
		hovered = ""
		overlay.clear_edge_hover()
		overlay.redraw()
		return
	var at: Vector2 = overlay.get_global_transform_with_canvas().affine_inverse() * event.position
	if event is InputEventMouseMotion:
		if gesture.get("kind") == "inspect_wire":
			if at.distance_to(gesture.at) > 6: gesture.clear()
			return
		if not cut.is_empty():
			if cut.size() < 256: cut.append(at)
		elif gesture.get("kind") == "waypoint":
			visual().reroutes[gesture.id].position = to_canvas(at)
			refresh()
		elif gesture.get("kind") in ["reconnect", "new_input"]: gesture.at = at
		elif gesture.get("kind") == "pick_input": pick_input(at)
		else:
			var hit := hit_wire(at)
			var key: String = "" if hit.is_empty() else overlay.link_key(hit)
			overlay.update_edge_hover(at, hit)
			if key != hovered:
				hovered = key
				overlay.redraw()
			return
		overlay.redraw()
		get_viewport().set_input_as_handled()
		return
	if not event is InputEventMouseButton: return
	overlay.clear_edge_hover()
	if not event.pressed:
		if not cut.is_empty():
			cut_links()
		elif gesture.get("kind") == "inspect_wire":
			_inspect_wire_after_click(gesture.key)
		elif gesture.get("kind") == "reconnect":
			var node: String = overlay.snap_socket(at, gesture.end == "from")
			var edges: Array = gesture.get("edges", [gesture.edge])
			# Validate the complete batch before committing any endpoint changes.
			var valid := true
			for edge in edges:
				if node.is_empty(): continue
				var source: String = node if gesture.end == "from" else Ports.endpoint(edge, true)
				var target: String = node if gesture.end == "to" else Ports.endpoint(edge, false)
				if Ports.node_id(source) == Ports.node_id(target) or (overlay.graph.edges.has(source + ">" + target) and source + ">" + target != Ports.edge_key(edge)): valid = false
			if valid:
				var batch_keys: Array = edges.map(func(edge): return Ports.edge_key(edge))
				var route_remap := {}
				begin_edit()
				for edge in edges:
					if node.is_empty():
						overlay.graph.disconnect_edge(edge)
						visual().routes.erase(Ports.edge_key(edge))
					else: reconnect(edge, gesture.end, node, false, batch_keys, route_remap)
				finish_edit()
			else: push_warning("Cannot reconnect: a destination already exists or would connect to itself.")
		elif gesture.get("kind") == "new_input":
			var source: String = overlay.snap_socket(at, true, Ports.node_id(gesture.node))
			if not source.is_empty(): overlay._connect_compact(source, gesture.node)
		elif gesture.get("kind") == "waypoint":
			finish_edit()
		elif gesture.is_empty(): return
		gesture.clear()
		get_viewport().set_input_as_handled()
		overlay.redraw()
		return
	# Shift+left over terminal content belongs to text selection, including
	# registered graph nodes in overview. Graph selection remains on headers.
	if gesture.is_empty() and cut.is_empty() and not (event.shift_pressed or event.ctrl_pressed or event.alt_pressed or event.meta_pressed):
		if event.button_index == MOUSE_BUTTON_RIGHT:
			for id in visual().reroutes:
				if at.distance_to(to_screen(render_position(id))) < 10:
					open_reroute_menu.call_deferred(id)
					get_viewport().set_input_as_handled()
					return
		var queue_key: String = overlay.queue_hit(at) if event.button_index == MOUSE_BUTTON_LEFT else ""
		# Right-click, or a touch hold (delivered as right-click), offers the
		# wire's actions: the only touch route to pause or remove it.
		if event.button_index == MOUSE_BUTTON_RIGHT and not overlay.pane_screen_bounds.values().any(func(bounds): return bounds.has_point(at)):
			# A fingertip covers far more than a cursor; keep a hold forgiving.
			var wire := hit_wire(at, 24.0 if event.get_meta("direct_touch", false) else 9.0)
			if not wire.is_empty():
				open_wire_menu.call_deferred(overlay.link_key(wire))
				get_viewport().set_input_as_handled()
				return
		if not queue_key.is_empty():
			overlay.open_queue_inspector.call_deferred(queue_key)
			get_viewport().set_input_as_handled()
			return
	if event.button_index == MOUSE_BUTTON_LEFT and event.shift_pressed and view != null and gesture.is_empty():
		var canvas_point := to_canvas(at)
		var pane_key: String = view.window_at(canvas_point)
		var pane: Control = view.panes.get(pane_key)
		if pane != null and view.host.is_terminal_pane(pane_key) and canvas_point.y >= pane.position.y + pane.body.position.y:
			return
	if event.button_index == MOUSE_BUTTON_RIGHT and (event.ctrl_pressed or event.shift_pressed or event.alt_pressed):
		path_action = "mute" if event.ctrl_pressed and event.alt_pressed else ("reroute" if event.shift_pressed else "cut")
		cut = PackedVector2Array([at])
		get_viewport().set_input_as_handled()
		return
	for id in visual().reroutes:
		var point: Vector2 = visual().reroutes[id].position
		if at.distance_to(to_screen(point)) < 10:
			if event.button_index == MOUSE_BUTTON_LEFT:
				if not event.shift_pressed: selected.clear()
				selected[id] = true
				begin_edit()
				gesture = {"kind": "waypoint", "id": id, "original": point}
				get_viewport().set_input_as_handled()
				return
	if event.button_index != MOUSE_BUTTON_LEFT: return
	if gesture.get("kind") == "reconnect":
		# Keep the active reconnect gesture until its release.
		gesture.at = at
		get_viewport().set_input_as_handled()
		return

	# Enlarged touch targets can overlap. The nearest visible socket wins,
	# rather than whichever pane's button was inserted last.
	var socket: Dictionary = overlay.nearest_socket(at)
	if socket.get("output", false) and not (event.ctrl_pressed or event.alt_pressed):
		overlay.start_connection(socket.key, bool(event.get_meta("direct_touch", false)))
		get_viewport().set_input_as_handled()
		return

	for key in overlay.sockets(true):
		if at.distance_to(overlay.port_center(key, true)) < 12 and (event.ctrl_pressed or event.alt_pressed):
			var edges: Array = []
			for edge in overlay.graph.edges.values():
				if Ports.endpoint(edge, true) == key: edges.append(edge.duplicate())
			if not edges.is_empty():
				gesture = {"kind": "reconnect", "edge": edges[0], "edges": edges, "end": "from", "at": at}
				get_viewport().set_input_as_handled()
				return
	for key in overlay.sockets(false):
		if socket.get("key", "") == key and not socket.get("output", true):
			var edges: Array = []
			for edge in overlay.graph.edges.values():
				if Ports.endpoint(edge, false) == key: edges.append(edge.duplicate())
			if edges.size() == 1:
				gesture = {"kind": "reconnect", "edge": edges[0], "end": "to", "at": at}
			elif edges.size() > 1:
				gesture = {"kind": "pick_input", "node": key, "candidates": edges, "picked": {}, "at": at}
				pick_input(at)
			else: gesture = {"kind": "new_input", "node": key, "end": "from", "at": at}
			get_viewport().set_input_as_handled()
			return
	if event.shift_pressed and view != null:
		for key in overlay.ports:
			if view.pane_rects[key].has_point(to_canvas(at)):
				if selected.has(key): selected.erase(key)
				else: selected[key] = true
				get_viewport().set_input_as_handled()
				overlay.redraw()
				return
	if not event.shift_pressed and view != null:
		for key in overlay.ports:
			if view.pane_rects[key].has_point(to_canvas(at)):
				selected.clear()
				overlay.redraw()
				break
	if gesture.is_empty() and not (event.shift_pressed or event.ctrl_pressed or event.alt_pressed or event.meta_pressed) and not overlay.pane_screen_bounds.values().any(func(bounds): return bounds.has_point(at)):
		# The focused pane's resize border is drawn over wires in the gap.
		if view != null and not event.get_meta("direct_touch", false) and not view.resize_window_at(to_canvas(at)).is_empty():
			return
		var link := hit_wire(at)
		if not link.is_empty():
			if event.double_click:
				add_reroute(link, at)
			else:
				gesture = {"kind": "inspect_wire", "key": overlay.link_key(link), "at": at}
			get_viewport().set_input_as_handled()

func _inspect_wire_after_click(key: String) -> void:
	# A second click must add a reroute before a dialog can take mouse focus.
	var serial := inspection_click
	var clicked_tab := tab_id
	await get_tree().create_timer(0.5).timeout
	if serial != inspection_click or tab_id != clicked_tab: return
	if not overlay.editing or not overlay.is_visible_in_tree() or not overlay.graph.edges.has(key): return
	overlay.open_queue_inspector(key)

func pane_items() -> Dictionary:
	var items := {}
	if view != null:
		var tab: Dictionary = view.host.workspace_layout.tab(view.host.workspace_layout.active)
		for key in view.pane_rects: items[key] = Layout.find(tab.tree, key).duplicate(true)
	return items

func delete_visual_selection() -> void:
	begin_edit()
	for key in selection():
		if visual().reroutes.has(key): Topology.remove_reroute(visual(), key)
	selected.clear()
	finish_edit()

func pick_input(at: Vector2) -> void:
	# pick_input_link_by_link_intersect: keep the last candidate across gaps;
	# detach only when the pointer leaves the input socket's hit area.
	for edge in gesture.candidates:
		var points: PackedVector2Array = route_points(Ports.edge_key(edge), overlay.port_center(Ports.endpoint(edge, true), true), overlay.port_center(Ports.endpoint(edge, false), false), true).points
		for i in range(1, points.size()):
			if at.distance_squared_to(Geometry2D.get_closest_point_to_segment(at, points[i - 1], points[i])) < 12.5:
				gesture.picked = edge
	if not gesture.picked.is_empty():
		hovered = Ports.edge_key(gesture.picked)
		if at.distance_to(overlay.port_center(gesture.node, false)) >= 12:
			gesture = {"kind": "reconnect", "edge": gesture.picked, "end": "to", "at": at}

func preview_detached(key: String) -> bool:
	if gesture.get("kind") != "reconnect": return false
	for edge in gesture.get("edges", [gesture.edge]):
		if key == Ports.edge_key(edge): return true
	return false

func camera_factor(a: Vector2, az: float, b: Vector2, bz: float) -> float:
	# view2d_ops.cc smooth_view_rect_to_fac.
	var small: Vector2 = view.size / maxf(az, bz)
	var factor := 2.0 * (1.0 - minf(az, bz) / maxf(az, bz))
	for axis in 2: factor = maxf(factor, absf(a[axis] - b[axis]) / maxf(small[axis], 0.001))
	return minf(factor, 1.0)

func segment_dim(a: Vector2, b: Vector2) -> float:
	# node_link_dim_factor: fade links whose endpoints are both offscreen.
	return Geometry.segment_dim(a, b, overlay.size)
