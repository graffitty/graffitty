extends "res://tests/unit/test_case.gd"

const WireLayer := preload("res://scenes/GraphWireLayer.gd")

class ObservedOverlay extends "res://scenes/AgentGraphOverlay.gd":
	var marker_redraws := 0
	var socket_redraws := 0
	var drag_redraws := 0
	var socket_draw_calls := 0

	func _is_overlay_visible() -> bool:
		return visible

	func _queue_socket_redraw() -> void:
		if is_instance_valid(socket_layer):
			socket_redraws += 1
		super._queue_socket_redraw()

	func _queue_marker_redraw() -> void:
		if is_instance_valid(marker_layer):
			marker_redraws += 1
		if is_instance_valid(drag_marker_layer) and (_drag_markers_drawn or _has_drag_markers()):
			drag_redraws += 1
		super._queue_marker_redraw()

	func draw_sockets(painter: Node2D) -> void:
		socket_draw_calls += 1
		super.draw_sockets(painter)

func _make_graph(edges_list: Array) -> Node:
	var g := preload("res://scenes/AgentGraph.gd").new()
	for node_id in ["t1", "t2", "t3", "t4"]:
		g.nodes[node_id] = {"provider": "codex"}
	for spec in edges_list:
		var edge: Dictionary = spec
		var key := "%s/%s>%s/%s" % [edge.from, edge.from_port, edge.to, edge.to_port]
		g.edges[key] = edge
	return g

func _mount_overlay(g: Node, rects: Dictionary, editable := true) -> Array:
	var host := Control.new()
	var overlay := ObservedOverlay.new()
	overlay.size = Vector2(1200, 800)
	host.add_child(overlay)
	# Unit tests run outside the scene tree, so initialize children explicitly.
	overlay._ready()
	overlay.tools._ready()
	overlay.graph = g
	overlay.sync(rects, g.edges.values(), func(p): return p, editable, rects)
	return [host, overlay]

func _teardown(host: Node, g: Node) -> void:
	if is_instance_valid(host):
		if host.get_parent() != null:
			host.get_parent().remove_child(host)
		host.free()
	if is_instance_valid(g):
		g.free()

func test_blink_preserves_animation_throttles_redraws_and_skips_sockets_and_idle_drag_layer() -> void:
	var g := _make_graph([
		{"from": "t1", "from_port": "send", "to": "t2", "to_port": "in", "revision": 1, "created_revision": 1, "send": true},
	])
	var rects := {"t1": Rect2(0, 0, 200, 200), "t2": Rect2(400, 0, 200, 200), "t3": Rect2(0, 260, 200, 200)}
	var pair := _mount_overlay(g, rects, true)
	var host: Control = pair[0]
	var overlay: ObservedOverlay = pair[1]

	expect(overlay.socket_layer.get_parent() == overlay.marker_layer and overlay.socket_layer.sockets_only,
		"Sockets render on a dedicated child layer under marker_layer")

	# Activate one queued marker on t1 -> t2.
	overlay.waiting["t1/send>t2/in"] = {
		"source": "t1", "target": "t2", "key": "t1/send>t2/in",
		"revision": 1, "ids": {"e1": true}, "received": false, "failed": false,
	}
	overlay.set_process(true)
	overlay.marker_redraws = 0
	overlay.socket_redraws = 0
	overlay.drag_redraws = 0
	overlay.socket_draw_calls = 0

	# 12 frames at 120 Hz (0.10 s): blink_time advances every frame, redraws throttle to ~30 Hz, sockets never redraw.
	for _i in 12:
		overlay._process_body(1.0 / 120.0)
	expect(is_equal_approx(overlay.blink_time, 0.1), "Blink phase advances continuously every frame")
	expect(overlay.marker_redraws >= 2 and overlay.marker_redraws <= 4,
		"Waiting-only blink throttles marker redraws instead of repainting every 120 Hz frame (got %d)" % overlay.marker_redraws)
	expect(overlay.socket_redraws == 0, "Blinking markers never schedule socket_layer redraws")

	# Drawing marker_layer directly never invokes draw_sockets.
	overlay.marker_layer.frozen = true
	overlay.draw_markers(overlay.marker_layer)
	overlay.marker_layer.frozen = false
	overlay.marker_layer.commands.clear()
	expect(overlay.socket_draw_calls == 0, "draw_markers does not redraw socket buttons")

	# Dragging an unrelated pane does not redraw drag_marker_layer during blink.
	var drag_layer := WireLayer.new()
	drag_layer.overlay = overlay
	drag_layer.markers_only = true
	host.add_child(drag_layer)
	overlay.drag_marker_layer = drag_layer
	overlay.drag_marker_panes = {"t3": rects["t3"]}
	overlay.drag_redraws = 0
	for _i in 6:
		overlay._process_body(1.0 / 60.0)
	expect(overlay.drag_redraws == 0, "Blink skips drag_marker_layer when carried panes have no markers")

	# Carrying the queued source pane redraws drag_marker_layer on blink.
	overlay.drag_marker_panes = {"t1": rects["t1"]}
	overlay.drag_redraws = 0
	for _i in 6:
		overlay._process_body(1.0 / 60.0)
	expect(overlay.drag_redraws >= 2, "Blink redraws drag_marker_layer when a carried pane has active markers")
	overlay.drag_marker_layer = null
	overlay.drag_marker_panes = {}

	# Active pulse animates at full native frame rate (every tick).
	overlay.pulses.append({
		"source": "t1", "target": "t2", "event_id": "p1", "key": "t1/send>t2/in",
		"revision": 1, "confirmed": false, "duration": 1.0, "distance": 0.0, "age": 0.0,
	})
	overlay.marker_redraws = 0
	for _i in 4:
		overlay._process_body(1.0 / 120.0)
	expect(overlay.marker_redraws == 4, "Active pulses still redraw every frame at full rate")
	overlay.pulses.clear()

	# Hiding marker_layer hides child socket_layer and suppresses blink redraws.
	overlay.marker_layer.visible = false
	expect(overlay.socket_layer.get_parent() == overlay.marker_layer and not overlay.marker_layer.visible,
		"Hiding marker_layer hides child socket_layer")
	overlay.marker_redraws = 0
	for _i in 6:
		overlay._process_body(1.0 / 30.0)
	expect(overlay.marker_redraws == 0, "Hidden marker_layer does not queue blink redraws")
	overlay.marker_layer.visible = true

	# Changing port_opacity redraws sockets without forcing animated marker redraws.
	overlay.marker_redraws = 0
	overlay.socket_redraws = 0
	overlay.port_opacity = 0.5
	expect(overlay.socket_redraws == 1 and overlay.marker_redraws == 0,
		"Port opacity fades repaint only socket_layer")

	_teardown(host, g)

func test_sheet_reroute_stems_skip_visual_segments_and_invalidate_accurately() -> void:
	var edge_specs: Array = [
		{"from": "t1", "from_port": "send", "to": "t2", "to_port": "in", "revision": 1, "created_revision": 1, "send": true},
		{"from": "t1", "from_port": "send", "to": "t3", "to_port": "in", "revision": 1, "created_revision": 1, "send": true},
		{"from": "t2", "from_port": "send", "to": "t4", "to_port": "in", "revision": 1, "created_revision": 1, "send": true},
		{"from": "t3", "from_port": "send", "to": "t4", "to_port": "in", "revision": 1, "created_revision": 1, "send": true},
	]
	var g := _make_graph(edge_specs)
	var rects := {
		"t1": Rect2(0, 0, 200, 200),
		"t2": Rect2(500, 0, 200, 200),
		"t3": Rect2(500, 260, 200, 200),
		"t4": Rect2(950, 120, 200, 200),
	}
	var pair := _mount_overlay(g, rects, true)
	var host: Control = pair[0]
	var overlay: ObservedOverlay = pair[1]

	var rr_pos := Vector2(320, 140)
	overlay.tools.local_visual = {
		"routes": {
			"t1/send>t2/in": ["rr1"],
			"t1/send>t3/in": ["rr1"],
		},
		"reroutes": {"rr1": {"position": rr_pos}},
	}
	overlay.sync(rects, g.edges.values(), func(p): return p, true, rects)
	overlay.wire_layer.include_selection = false
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay.reroute_stem_rebuilds == 1 and overlay._reroute_stems.size() == 3,
		"Rerouted fan-out builds 3 shared stems on first draw")
	expect(overlay.tools._segments_snapshot.is_empty(),
		"draw_established_links does not invoke tools.visual_segments")

	# Verify stem geometry matches tools.visual_segments(true, false) for the same reroute handles.
	var expected_by_id := {}
	overlay.sheet_geometry = true
	for seg in overlay.tools.visual_segments(true, false):
		if seg.from == "rr1" or seg.to == "rr1":
			expected_by_id[str(seg.from) + ">" + str(seg.to)] = seg.points
	overlay.sheet_geometry = false
	for stem in overlay._reroute_stems:
		var sid := str(stem.from) + ">" + str(stem.to)
		var exp_pts: PackedVector2Array = expected_by_id.get(sid, PackedVector2Array())
		expect(exp_pts.size() == stem.points.size() and not exp_pts.is_empty(),
			"Stem %s matches visual_segments sample count" % sid)
		if exp_pts.size() == stem.points.size() and not exp_pts.is_empty():
			expect(stem.points[0].is_equal_approx(exp_pts[0]) and stem.points[-1].is_equal_approx(exp_pts[-1]),
				"Stem %s endpoints match visual_segments" % sid)
			var mid := exp_pts.size() >> 1
			expect(stem.points[mid].distance_to(exp_pts[mid]) < 0.01,
				"Stem %s curve midpoint matches visual_segments" % sid)

	# Non-geometry updates (hover, mute, unrelated pane move) do not rebuild stems.
	overlay.tools.hovered = "t1/send>t2/in"
	overlay.draw_established_links(overlay.wire_layer)
	g.edges["t1/send>t2/in"].muted = true
	overlay.draw_established_links(overlay.wire_layer)
	var moved_unrelated := rects.duplicate()
	moved_unrelated["t4"] = Rect2(1020, 180, 200, 200)
	overlay.sync(moved_unrelated, g.edges.values(), func(p): return p, true, moved_unrelated)
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay.reroute_stem_rebuilds == 1,
		"Hover, mute, and unrelated pane moves reuse reroute stems without rebuilding (rebuilds=%d)" % overlay.reroute_stem_rebuilds)

	# Moving the reroute handle invalidates and updates stem geometry immediately.
	var moved_rr := Vector2(360, 180)
	overlay.tools.local_visual.reroutes["rr1"].position = moved_rr
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay.reroute_stem_rebuilds == 2, "Moving a reroute handle invalidates cached stems")
	var shared_stem: Dictionary = overlay._reroute_stems.filter(func(s): return s.to == "rr1")[0]
	expect(shared_stem.points[-1].is_equal_approx(moved_rr), "Rebuilt stem lands on moved reroute handle")

	# Moving a connected pane invalidates and updates stem endpoints.
	var moved_source := moved_unrelated.duplicate()
	moved_source["t1"] = Rect2(30, 40, 200, 200)
	overlay.sync(moved_source, g.edges.values(), func(p): return p, true, moved_source)
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay.reroute_stem_rebuilds == 3, "Moving a connected pane invalidates cached stems")

	# Collapsing the source node to compact hides its reroute stems; expanding restores them.
	overlay.compact_nodes["t1"] = true
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay._reroute_stems.is_empty(), "Compact source nodes suppress their reroute stems")
	overlay.compact_nodes.clear()
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay._reroute_stems.size() == 3, "Expanding source node restores its reroute stems")

	# Removing reroutes clears cached stems cleanly.
	overlay.tools.local_visual = {"routes": {}, "reroutes": {}}
	overlay.draw_established_links(overlay.wire_layer)
	expect(overlay._reroute_stems.is_empty(), "Clearing reroutes clears cached stems")

	_teardown(host, g)

func test_wire_layer_circle_and_arc_preserve_local_origin_and_perspective() -> void:
	var uniform := WireLayer.new()
	uniform.frozen = true
	uniform.unproject = func(p: Vector2) -> Vector2: return p * 2.0 + Vector2(10.0, 20.0)
	uniform.circle(Vector2(50.0, 60.0), 4.0, Color.WHITE)
	uniform.arc(Vector2(50.0, 60.0), 6.5, 0.0, TAU, 24, Color.WHITE, 1.0)
	expect(uniform.commands.size() == 4, "Circle keeps 3-command local-origin polygon and arc emits a polyline")
	if uniform.commands.size() == 4:
		expect(uniform.commands[0][0] == &"draw_set_transform" and uniform.commands[1][0] == &"draw_colored_polygon" and uniform.commands[2][0] == &"draw_set_transform",
			"Precomputed unit circle preserves local-origin transform and polygon draw")
		var origin: Vector2 = uniform.commands[0][1][0]
		var vertices: PackedVector2Array = uniform.commands[1][1][0]
		expect(vertices.size() == 32 and vertices[0] == Vector2.ZERO and origin.is_equal_approx(Vector2(118.0, 140.0)),
			"Circle vertices start at local origin and unproject cleanly")
		expect(uniform.commands[3][0] == &"draw_polyline" and uniform.commands[3][1][0].size() == 24,
			"Arc emits a 24-point polyline")
	uniform.free()

	var tilted := WireLayer.new()
	tilted.frozen = true
	tilted.unproject = func(p: Vector2) -> Vector2: return Vector2(p.x, p.y * 0.5)
	tilted.circle(Vector2(50.0, 60.0), 4.0, Color.WHITE)
	tilted.arc(Vector2(50.0, 60.0), 6.5, 0.0, TAU, 24, Color.WHITE, 1.0)
	var methods: Array = tilted.commands.map(func(c): return c[0])
	expect(&"draw_colored_polygon" in methods and &"draw_polyline" in methods,
		"Foreshortened perspective preserves elliptical polygon and polyline geometry")
	tilted.free()

func test_sheet_link_index_stays_accurate_on_direct_mutation() -> void:
	var g := _make_graph([
		{"from": "t1", "from_port": "send", "to": "t2", "to_port": "in", "revision": 1, "created_revision": 1, "send": true},
	])
	var rects := {"t1": Rect2(0, 0, 200, 200), "t2": Rect2(400, 0, 200, 200)}
	var pair := _mount_overlay(g, rects, true)
	var host: Control = pair[0]
	var overlay: ObservedOverlay = pair[1]

	var found := overlay._sheet_link("t1", "t2", "t1/send>t2/in")
	expect(not found.is_empty() and found.key == "t1/send>t2/in", "Indexed lookup resolves synced link")

	# Direct mutation of sheet_links (as unit fixtures do) still resolves cleanly.
	overlay.sheet_links = [{
		"source": "t2", "target": "t1", "key": "t2/send>t1/in", "revision": 2,
		"points": PackedVector2Array([Vector2.ZERO, Vector2(100, 0)]),
		"lengths": PackedFloat32Array([0.0, 100.0]),
	}]
	expect(overlay._sheet_link("t1", "t2", "t1/send>t2/in").is_empty(), "Stale index never returns wrong link after direct replacement")
	expect(overlay._sheet_link("t2", "t1", "t2/send>t1/in").revision == 2, "Fallback scan finds directly inserted link")

	_teardown(host, g)
