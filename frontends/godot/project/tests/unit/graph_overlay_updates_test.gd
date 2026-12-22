extends "res://tests/unit/test_case.gd"
const Graph := preload("res://tests/support/ServerGraph.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")

class MoveHost extends Node:
	var workspace_layout := {"active": 7}

class MovePane extends Control:
	var _dragging := false
	var _resizing := false

func test_remote_pane_frames_do_not_accumulate_offsets() -> void:
	var view := preload("res://scenes/WorkspaceView.gd").new()
	var host := MoveHost.new()
	var pane := MovePane.new()
	view.host = host
	view.panes = {"t1": pane}
	view.pane_rects = {"t1": Rect2(400, 200, 200, 100)}
	view._remote_move_tab = 7
	view._remote_move_offsets = {"t1": Vector2(-200, -100)}
	for weight in [1.0, 0.8, 0.5, 0.2, 0.0]:
		view._remote_move_weight = weight
		for repeat in 3:
			view._apply_pane_zoom("t1")
			expect(pane.position.is_equal_approx(Vector2(400, 200) + Vector2(-200, -100) * weight), "Repeated redraws stay on the path to the received position")
	pane._dragging = true
	pane.position = Vector2(650, 350)
	view._apply_pane_zoom("t1")
	expect(pane.position == Vector2(650, 350), "Local dragging retains control of the pane")
	pane.free()
	host.free()
	view.free()

func test_typing_zoom_preserves_route_and_follows_visible_sockets() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	# Tall enough for every port row: this covers routing, not compact bundling.
	var resting := {"t1": Rect2(0, 0, 200, 200), "t2": Rect2(220, 0, 200, 200)}
	overlay.sync(resting, graph.edges.values(), func(p): return p, true, resting)
	var original: PackedVector2Array = overlay.links[0].points.duplicate()
	var previous := original
	for step in range(1, 41):
		var visual := resting.duplicate()
		visual["t1"] = Rect2(0, -step, 200 + step * 4, 200 + step * 2)
		overlay.sync(visual, graph.edges.values(), func(p): return p, true, resting)
		var link: Dictionary = overlay.links[0]
		expect(link.points.size() == original.size(), "Zoom crossing the return-route threshold preserves curve topology")
		expect(link.points[0].is_equal_approx(link.a) and link.points[-1].is_equal_approx(link.b), "Wire stays attached to visible sockets")
		for i in original.size():
			expect(link.points[i].distance_to(previous[i]) < 5.0, "Small zoom steps cannot jump to a detour")
		previous = link.points.duplicate()
	graph.changed.emit()
	expect(overlay.links[0].points == previous, "Graph refresh retains the resting routing geometry")
	overlay.sync(resting, graph.edges.values(), func(p): return p, true, resting)
	expect(overlay.links[0].points == original, "Zoom release restores the exact resting wire")
	var moved := resting.duplicate()
	moved["t1"] = Rect2(500, 0, 200, 200)
	overlay.sync(moved, graph.edges.values(), func(p): return p, true, moved)
	expect(overlay.links[0].points.size() != original.size(), "Actual pane movement can still select a return route")
	parent.free()
	graph.free()

func test_zoom_does_not_reorder_return_lanes_or_move_manual_reroutes() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}, "t3": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	graph.connect_nodes({"from": "t3", "to": "t2", "send": true})
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	# Tall enough for every port row so explicit reroutes are visible rather than compact-bundled.
	var resting := {"t1": Rect2(500, 0, 200, 200), "t2": Rect2(0, 0, 200, 200), "t3": Rect2(500, 220, 200, 200)}
	overlay.sync(resting, graph.edges.values(), func(p): return p, true, resting)
	var untouched: PackedVector2Array = overlay.links[1].points.duplicate()
	var visual := resting.duplicate()
	visual["t1"] = Rect2(500, 0, 400, 500)
	overlay.sync(visual, graph.edges.values(), func(p): return p, true, resting)
	expect(overlay.links[1].points == untouched, "Zooming a peer cannot reorder or displace another return lane")
	var edge: String = graph.edges.keys()[0]
	var anchor := Vector2(350, 350)
	overlay.tools.local_visual = {"routes": {edge: ["reroute:1"]}, "reroutes": {"reroute:1": {"position": anchor}}}
	overlay.sync(visual, graph.edges.values(), func(p): return p, true, resting)
	expect(anchor in overlay.links[0].points, "Explicit reroute remains exactly where the user placed it")
	parent.free()
	graph.free()

func test_crossed_return_wires_do_not_share_a_line() -> void:
	# Each pane sends to the other and both wires return: one input each, so
	# per-input lanes once drew both across runs on the same line.
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	graph.connect_nodes({"from": "t2", "to": "t1", "send": true})
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	var resting := {"t1": Rect2(150, 600, 780, 900), "t2": Rect2(112, 0, 780, 550)}
	overlay.sync(resting, graph.edges.values(), func(p): return p, true, resting)
	var lowest: Array = []
	for link in overlay.links:
		var y := -INF
		for point in link.points: y = maxf(y, point.y)
		lowest.append(y)
	expect(lowest.size() == 2 and absf(lowest[0] - lowest[1]) >= 17.0, "Crossed return wires run across on separate lines")
	expect(overlay.tools.return_lanes.values().has(Vector3i(0, 1, 0)), "The longer return nests outside the shorter one")
	parent.free()
	graph.free()

## The zoom-out report at its threshold, through the real overlay and the native
## core: zoom jitters +-2% around the zoom where a node's port bank stops
## fitting. Its compact state flips at most once, and the router's canonical
## anchors (routing_sockets, sheet space) change at most once, so lanes do not
## replan every frame.
func test_two_percent_zoom_jitter_at_the_compact_threshold_is_stable() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	var rects := {"t1": Rect2(0, 0, 200, 200), "t2": Rect2(400, 0, 200, 200)}
	var at := func(zoom: float) -> void:
		overlay.sync(rects, graph.edges.values(), func(p): return p * zoom, true, rects)
	# The zoom where some node's bank stops fitting, approached from above.
	var key := ""
	var high := 1.0
	var low := 0.02
	at.call(high)
	expect(overlay.compact_nodes.is_empty(), "At 1x every bank fits")
	at.call(low)
	for node in ["t1", "t2"]:
		if overlay.compact_nodes.has(node): key = node
	expect(key != "", "Zoomed far out a multi-port bank collapses")
	if key == "":
		parent.free()
		graph.free()
		return
	for i in 24:
		var mid := (high + low) * 0.5
		at.call(1.0)
		at.call(mid)
		if overlay.compact_nodes.has(key): low = mid
		else: high = mid
	var threshold := (high + low) * 0.5
	var anchor_keys: Array = overlay.routing_sockets.keys().filter(func(k): return str(k).contains(key + "/") or str(k).ends_with(key))
	for start in [threshold * 1.15, threshold * 0.95]:
		at.call(start)
		var compact: bool = overlay.compact_nodes.has(key)
		var anchors := {}
		for k in anchor_keys: anchors[k] = overlay.routing_sockets.get(k)
		var flips := 0
		var anchor_changes := 0
		for frame in 80:
			at.call(threshold * (1.0 + 0.02 * sin(frame * 0.9)))
			var now: bool = overlay.compact_nodes.has(key)
			if now != compact: flips += 1
			compact = now
			var moved := false
			for k in anchor_keys:
				if overlay.routing_sockets.get(k) != anchors[k]: moved = true
				anchors[k] = overlay.routing_sockets.get(k)
			if moved: anchor_changes += 1
		expect(flips <= 1, "Compact state flips at most once under +-2%% jitter (%d)" % flips)
		expect(anchor_changes <= 1, "Route anchors change at most once under +-2%% jitter (%d)" % anchor_changes)
	parent.free()
	graph.free()

## The reported overlap: tiled panes in a row, each sending to its left
## neighbour. Lanes are planned across inputs (ReturnLanePlanner), so
## neighbouring return wires take different lanes and no two return links share
## a horizontal run.
func test_return_wires_into_different_inputs_do_not_share_a_run() -> void:
	var graph := Graph.new()
	var rects := {}
	var nodes := {}
	for i in 6:
		nodes["t%d" % (i + 1)] = {"provider": "codex"}
		rects["t%d" % (i + 1)] = Rect2(i * 170.0, 0, 150, 160)
	graph.nodes = nodes
	for i in range(1, 6): graph.connect_nodes({"from": "t%d" % (i + 1), "to": "t%d" % i, "send": true})
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	overlay.sync(rects, graph.edges.values(), func(p): return p, true, rects)
	var lanes: Array = []
	for link in overlay.sheet_links: lanes.append(overlay.tools.return_lanes.get(link.key, Vector3i(-1, -1, -1)).y)
	expect(lanes.size() == 5 and lanes.all(func(l): return l >= 0), "Five return wires get lanes: %s" % [lanes])
	var shared := 0.0
	var runs := func(points: PackedVector2Array) -> Array:
		var out := []
		for k in range(1, points.size()):
			if absf(points[k].y - points[k - 1].y) < 0.01 and absf(points[k].x - points[k - 1].x) >= 4.0:
				out.append([points[k].y, minf(points[k].x, points[k - 1].x), maxf(points[k].x, points[k - 1].x)])
		return out
	for i in overlay.sheet_links.size():
		for j in range(i + 1, overlay.sheet_links.size()):
			for a in runs.call(overlay.sheet_links[i].points):
				for b in runs.call(overlay.sheet_links[j].points):
					if absf(a[0] - b[0]) < 6.0: shared += maxf(0.0, minf(a[2], b[2]) - maxf(a[1], b[1]))
	expect(shared == 0.0, "No two return links share a horizontal run (%.0f units shared)" % shared)
	parent.free()
	graph.free()

func overlay_for(graph: Node, parent: Node) -> Control:
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	# Tall enough that each port keeps its own socket instead of a compact bundle.
	overlay.sync({"t1": Rect2(0, 0, 200, 200), "t2": Rect2(400, 0, 200, 200)}, graph.edges.values(), func(p): return p, true)
	return overlay

func test_detection_updates_ports_without_another_layout_pass() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "shell"}, "t2": {"provider": "codex"}}
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	var outputs: Array = overlay.sockets(true).keys()
	expect(not outputs.is_empty() and outputs.all(func(id): return str(id).begins_with("t2/")), "Only the known agent has output ports")
	graph.nodes["t1"].provider = "codex"
	graph.changed.emit()
	expect(overlay.has_socket("t1/send", true) and overlay.has_socket("t1/in", false), "Detection creates sockets synchronously with the status notification")
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	expect(overlay.links.size() == 1, "Connection appears without another layout pass")
	graph.nodes["t1"].provider = "shell"
	graph.nodes["t1"].erase("manifest")
	graph.changed.emit()
	expect(not overlay.has_socket("t1/send", true) and overlay.links.is_empty(), "Provider removal also refreshes sockets and geometry immediately")
	parent.free()
	graph.free()

func test_delete_selected_reroute_keeps_delivery_and_supports_undo() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	graph.enqueue("t1", "t2", "pending", "message")
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	var tools = overlay.tools
	var edge: String = graph.edges.keys()[0]
	tools.local_visual = {"routes": {edge: ["reroute:1"]}, "reroutes": {"reroute:1": {"position": Vector2(300, 50)}}}
	tools.selected = {"reroute:1": true}
	tools.delete_visual_selection()
	expect(tools.visual().reroutes.is_empty() and graph.edges.size() == 1 and graph.queues["t2"].size() == 1, "Removing a bend preserves permission and pending delivery")
	tools.undo()
	expect(tools.visual().reroutes.has("reroute:1"), "Undo restores the bend")
	parent.free()
	graph.free()

func test_overlapping_socket_targets_choose_nearest_center() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	var output: Button = overlay.sockets(true)["t1/send"]
	var input: Button = overlay.sockets(false)["t2/in"]
	output.position = Vector2(200, 50)
	input.position = Vector2(208, 50)
	expect(overlay.nearest_socket(output.position + output.size * .5) == {"key": "t1/send", "output": true}, "Output center wins even under a later input hit target")
	expect(overlay.nearest_socket(input.position + input.size * .5) == {"key": "t2/in", "output": false}, "Input center remains selectable in the overlap")
	parent.free()
	graph.free()

func test_wire_snap_uses_nearest_eligible_socket_in_overlapping_rows() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	var parent := Control.new()
	var overlay := overlay_for(graph, parent)
	var send: Button = overlay.sockets(true)["t1/send"]
	var turn: Button = overlay.sockets(true)["t1/turn_completed"]
	var start := Vector2(300, 200)
	send.position = start - send.size * 0.5
	turn.position = start + Vector2(0, 28) - turn.size * 0.5
	var tip := start + Vector2(0, 18)
	expect(overlay.snap_socket(tip, true) == "t1/turn_completed", "Nearest output wins in the overlap")
	expect(overlay.snap_socket(start + Vector2(0, 14), true) == "t1/send", "A tie keeps the first port")
	turn.mouse_filter = Control.MOUSE_FILTER_IGNORE
	expect(overlay.snap_socket(tip, true) == "t1/send", "Covered targets do not shadow enabled sockets")
	expect(overlay.snap_socket(tip, true, "t1") == "", "A new wire cannot return to its own node")
	parent.free()
	graph.free()

func test_remote_reroute_animation_does_not_mutate_shared_positions() -> void:
	var overlay := Overlay.new()
	var tools: Node = overlay.tools
	tools.local_visual = {"routes": {}, "reroutes": {"bend": {"position": Vector2(400, 200)}}}
	tools.tab_id = 7
	tools.remote_tab = 7
	tools.remote_offsets = {"bend": Vector2(-200, -100)}
	tools.remote_weight = 1.0
	expect(tools.render_position("bend") == Vector2(200, 100), "Animation starts at the previously displayed position")
	tools.remote_weight = 0.5
	expect(tools.render_position("bend") == Vector2(300, 150), "Intermediate position is display-only")
	expect(tools.visual().reroutes.bend.position == Vector2(400, 200), "Shared state remains at the committed destination")
	tools.before = {"visual": tools.visual().duplicate(true)}
	expect(tools.render_position("bend") == Vector2(400, 200), "A local drag takes precedence over remote animation")
	overlay.free()

func test_received_dot_and_check_share_a_clickable_spot_before_the_merge() -> void:
	var overlay := Overlay.new()
	overlay._layout_project = func(p): return p
	for x in [-40, -80]:
		var source := "t%d" % (-x)
		var key := source + "/out>t2/in"
		var points := PackedVector2Array([Vector2(x, 100), Vector2(x, 40), Vector2(-40, 40), Vector2.ZERO])
		overlay.sheet_links.append({"source": source, "target": "t2", "key": key, "revision": 1,
			"points": points, "controls": [], "first_controls": []})
		overlay.waiting[key] = {"source": source, "target": "t2", "key": key, "revision": 1, "received": true}
	for link in overlay.sheet_links:
		var dot := overlay.queue_indicator_position(overlay.waiting[link.key])
		expect(dot == overlay._arrival_marker(overlay._screen_link(link)), "The check replaces the received dot in place")
		expect(overlay.queue_hit(dot) == link.key, "Each incoming branch opens its own queue")
		expect(dot.length() > 56.0, "The indicator clears the shared diagonal")
	overlay.free()

func test_received_markers_solve_only_queued_wires_once_per_geometry_and_zoom() -> void:
	var geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var overlay := Overlay.new()
	var paths := {}
	for x in [-40, -80, -120]:
		var source := "t%d" % (-x)
		var key := source + "/out>t2/in"
		var points := PackedVector2Array([Vector2(x, 100), Vector2(x, 40), Vector2(-40, 40), Vector2.ZERO])
		overlay.sheet_links.append({"source": source, "target": "t2", "key": key, "revision": 1,
			"points": points, "controls": [], "first_controls": []})
		paths[key] = points
	var wire := "t40/out>t2/in"
	var queued := {"source": "t40", "target": "t2", "key": wire, "revision": 1, "received": true}
	overlay._layout_project = func(p): return p
	var dot := overlay.queue_indicator_position(queued)
	expect(dot == geometry.arrival_marker_at_scale(wire, paths[wire], paths, 1.0), "Matches the one-off marker")
	overlay.queue_indicator_position(queued)
	expect(overlay.marker_solves == 1, "Blinking reuses the marker and skips wires without a queue")
	overlay._layout_project = func(p): return p + Vector2(30, 5)
	overlay._screen_cache.clear()
	expect(overlay.queue_indicator_position(queued) == dot + Vector2(30, 5), "Pan moves the marker with the sheet")
	expect(overlay.marker_solves == 1, "Pan reprojects without solving")
	overlay._layout_project = func(p): return p * 0.5
	overlay._screen_cache.clear()
	expect(overlay.queue_indicator_position(queued) == geometry.arrival_marker_at_scale(wire, paths[wire], paths, 0.5) * 0.5, "Zoom solves at the new scale")
	expect(overlay._arrival_markers.builds() == 1, "Zoom re-solves the kept plan without rescanning wires")
	overlay.geometry_rebuilds += 1
	overlay._screen_cache.clear()
	overlay.queue_indicator_position(queued)
	expect(overlay.marker_solves == 3, "Zoom and new geometry each solve once")
	# A reconnect drag lifts the wire; its queue hides and stops taking clicks with it.
	overlay.tools.gesture = {"kind": "reconnect", "edge": {"from": "t40", "from_port": "out", "to": "t2", "to_port": "in"}}
	expect(overlay.tools.preview_detached(wire), "Fixture lifts the queued wire")
	expect(not overlay.queue_indicator_position(queued).is_finite(), "A lifted wire shows no queue")
	overlay.waiting[wire] = queued
	expect(overlay.queue_hit(dot) == "", "A lifted wire's queue takes no clicks")
	overlay.tools.gesture = {}
	expect(overlay.queue_indicator_position(queued).is_finite(), "Dropping the drag restores the queue")
	overlay.free()

func _received_fixture() -> Array:
	var overlay := Overlay.new()
	var paths := {}
	for x in [-40, -80, -120]:
		var source := "t%d" % (-x)
		var key := source + "/out>t2/in"
		var points := PackedVector2Array([Vector2(x, 100), Vector2(x, 40), Vector2(-40, 40), Vector2.ZERO])
		overlay.sheet_links.append({"source": source, "target": "t2", "key": key, "revision": 1,
			"points": points, "controls": [], "first_controls": []})
		paths[key] = points
	return [overlay, paths, {"source": "t40", "target": "t2", "key": "t40/out>t2/in", "revision": 1, "received": true}]

func test_zooming_in_past_1x_reuses_the_received_marker() -> void:
	var geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var fixture := _received_fixture()
	var overlay: Node = fixture[0]
	var queued: Dictionary = fixture[2]
	var sheet_mark: Vector2 = geometry.arrival_marker_at_scale(queued.key, fixture[1][queued.key], fixture[1], 1.0)
	for scale in [1.0, 1.2, 1.7, 2.5, 4.6, 6.0]:
		overlay._layout_project = func(p): return p * scale
		overlay._screen_cache.clear()
		expect(overlay.queue_indicator_position(queued).is_equal_approx(sheet_mark * scale), "The 1x sheet mark holds at %.1fx" % scale)
	expect(overlay.marker_solves == 1, "Zooming in above 1x never solves the mark again")
	overlay._layout_project = func(p): return p * 0.5
	overlay._screen_cache.clear()
	overlay.queue_indicator_position(queued)
	expect(overlay.marker_solves == 2, "Zooming out below 1x still solves at the new scale")
	for invalid in [0.0, -1.0, NAN, INF]:
		expect(Overlay.marker_scale(invalid) == 1.0, "Invalid scale %s solves at 1x like the core" % invalid)
	expect(Overlay.marker_scale(0.05) == 0.1, "The core's 0.1x floor is shared")
	overlay.free()

func test_a_zoom_target_change_refreshes_cached_received_markers() -> void:
	var geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var fixture := _received_fixture()
	var overlay: Node = fixture[0]
	var queued: Dictionary = fixture[2]
	var camera := func(p): return p
	overlay._layout_project = camera
	overlay._layout_measure_project = func(p): return p
	overlay._project_links(camera)
	var resting: Vector2 = overlay.queue_indicator_position(queued)
	# The deliberate zoom moves first; the displayed camera follows next frame.
	overlay._layout_measure_project = func(p): return p * 0.5
	overlay._project_links(camera)
	var mark: Vector2 = overlay.queue_indicator_position(queued)
	expect(mark == geometry.arrival_marker_at_scale(queued.key, fixture[1][queued.key], fixture[1], 0.5), "The mark follows the new marker scale")
	expect(mark != resting, "The cached screen link does not keep the old mark")
	overlay.free()

func test_four_feedback_lanes_keep_their_receipts_on_the_vertical_runs() -> void:
	var geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var paths := {}
	var target := Vector2(100, 50)
	for i in 4:
		var source := Vector2(300 + 50 * i, 50)
		var route := geometry.presented_route(source, target, source, target, 250, Vector3i(i, i, i))
		paths[str(i)] = route.points
	var resting := {}
	for key in paths:
		resting[key] = geometry.arrival_marker_at_scale(key, paths[key], paths, 1.0)
	for scale in [0.5, 1.0, 2.0, 4.6]:
		var sheet_marks: Array[Vector2] = []
		var screen_marks: Array[Vector2] = []
		for key in paths:
			var sheet_mark := geometry.arrival_marker_at_scale(key, paths[key], paths, scale)
			var screen_mark := sheet_mark * float(scale)
			var clearance := 40.0 + 18.0 * int(key)
			var bend := Vector2(100.0 - clearance, 50.0 + maxf(56.0, clearance))
			var screen_bend := bend * float(scale)
			expect(is_equal_approx(sheet_mark.x, bend.x) and sheet_mark.y > bend.y,
				"Lane %s stays on its vertical run below the receiving curve at %.1fx" % [key, scale])
			if scale <= 1.0:
				# Zoomed out, the stagger stays within 48 screen points of the curve.
				expect(screen_mark.y <= screen_bend.y + 48.01,
					"Lane %s stays just below the receiving curve on screen at %.1fx" % [key, scale])
			else:
				# Zoomed in, the mark is fixed in sheet space: the 1x anchor, scaled.
				expect(sheet_mark == resting[key] and sheet_mark.y <= bend.y + 48.01,
					"Lane %s keeps its 1x sheet anchor at %.1fx" % [key, scale])
			for other in sheet_marks:
				expect(absf(sheet_mark.x - other.x) >= 17.9, "Lane %s stays on a distinct vertical run at %.1fx" % [key, scale])
			for other in screen_marks:
				expect(screen_mark.distance_to(other) >= 15.9, "The four feedback markers keep separate hit centers at %.1fx" % scale)
			sheet_marks.append(sheet_mark)
			screen_marks.append(screen_mark)
	# Screen-space arrival_marker fallback remains functional at 1x and 0.5x.
	for scale in [1.0, 0.5]:
		var projected := {}
		for key in paths:
			projected[key] = Transform2D.IDENTITY.scaled(Vector2.ONE * scale) * paths[key]
		var marks: Array[Vector2] = []
		for key in projected:
			var mark := geometry.arrival_marker(key, projected[key], projected)
			var clearance := 40.0 + 18.0 * int(key)
			var bend := Vector2(100.0 - clearance, 50.0 + maxf(56.0, clearance)) * float(scale)
			expect(is_equal_approx(mark.x, bend.x) and mark.y > bend.y and mark.y <= bend.y + 48.01, "Screen fallback stays just below the receiving curve")
			for other in marks:
				expect(mark.distance_to(other) >= 16.0, "Screen fallback markers have separate hit centers")
			marks.append(mark)

func test_arrival_marker_zoom_sweep_avoids_flickering_across_four_lanes() -> void:
	var geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var overlay := Overlay.new()
	var target := Vector2(100, 50)
	for i in 4:
		var source := Vector2(300 + 50 * i, 50)
		var key := "t%d/out>t0/in" % (i + 1)
		var route := geometry.presented_route(source, target, source, target, 250, Vector3i(i, i, i))
		overlay.sheet_links.append({
			"source": "t%d" % (i + 1), "target": "t0", "key": key, "revision": 1,
			"points": route.points, "controls": route.last, "first_controls": route.first,
			"lengths": geometry.distances(route.points),
		})
		overlay.waiting[key] = {"source": "t%d" % (i + 1), "target": "t0", "key": key, "revision": 1, "received": true}
	var previous_sheet := {}
	for step in range(5, 51):
		var scale := float(step) / 10.0
		var tilt := 0.04 * sin(float(step) * 0.5)
		var deliberate := func(p: Vector2) -> Vector2: return p * scale
		var tilted := func(p: Vector2) -> Vector2:
			return Vector2(p.x + p.y * tilt, p.y) * scale
		overlay._layout_project = tilted
		overlay._layout_measure_project = deliberate
		overlay._screen_cache.clear()
		var screen_marks: Array[Vector2] = []
		for i in overlay.sheet_links.size():
			var link: Dictionary = overlay.sheet_links[i]
			var key: String = link.key
			var dot := overlay.queue_indicator_position(overlay.waiting[key])
			var screen_link := overlay._screen_link(link)
			var receipt := overlay._arrival_marker(screen_link)
			expect(dot == receipt, "Received dot and receipt tick share the exact marker at %.1fx" % scale)
			expect(overlay.queue_hit(dot) == key, "Queue hit resolves lane %d at %.1fx" % [i, scale])
			# Invert the known tilt+scale transform to verify the underlying sheet point.
			var unscaled_y := dot.y / scale
			var sheet_mark := Vector2(dot.x / scale - unscaled_y * tilt, unscaled_y)
			var clearance := 40.0 + 18.0 * i
			var bend := Vector2(100.0 - clearance, 50.0 + maxf(56.0, clearance))
			expect(absf(sheet_mark.x - bend.x) < 0.02 and sheet_mark.y > bend.y and sheet_mark.y < 250.0 + 18.0 * i,
				"Lane %d stays on its vertical run during zoom sweep at %.1fx" % [i, scale])
			if previous_sheet.has(key):
				var prev: Vector2 = previous_sheet[key]
				expect(absf(sheet_mark.x - prev.x) < 0.02, "Lane %d never flickers horizontally at %.1fx" % [i, scale])
				expect(sheet_mark.y <= prev.y + 0.05, "Lane %d does not oscillate vertically at %.1fx" % [i, scale])
				if scale >= 1.1:
					expect(absf(sheet_mark.y - prev.y) < 2.5, "Lane %d moves smoothly without jumping at %.1fx" % [i, scale])
			previous_sheet[key] = sheet_mark
			for other in screen_marks:
				expect((sheet_mark * scale).distance_to(other) >= 15.9, "Four lanes keep distinct markers at %.1fx" % scale)
			screen_marks.append(sheet_mark * scale)
	# Screen fallback still works when the link is absent from sheet_links.
	var fallback_link: Dictionary = overlay._screen_link(overlay.sheet_links[0]).duplicate()
	fallback_link.key = "detached/out>t0/in"
	fallback_link.erase("arrival_marker")
	var fallback_mark := overlay._arrival_marker(fallback_link)
	expect(fallback_mark.is_finite(), "Screen fallback computes a finite arrival marker for detached screen routes")
	overlay.free()

func test_receipt_uses_the_first_clear_spot_and_never_leaves_the_input_area() -> void:
	var geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var wire := PackedVector2Array([Vector2(-1000, 0), Vector2.ZERO])
	var crossing := PackedVector2Array([Vector2(-19, -80), Vector2(-19, 80)])
	var mark := geometry.arrival_marker("a", wire, {"b": crossing})
	expect(mark.length() >= 35.0 and mark.length() <= 35.5, "Stop at the nearest clear point")
	var bundled := {}
	for i in 30:
		bundled[str(i)] = wire
	mark = geometry.arrival_marker("z", wire, bundled)
	expect(mark.length() <= 144.0, "Even a shared trunk keeps the receipt near the port")

func test_queue_indicators_and_geometry_stay_stable_across_typing_effects() -> void:
	var graph := Graph.new()
	var outputs := []
	for i in 4:
		outputs.append({"id": "out%d" % i, "name": "Out %d" % i, "mode": "send", "color": "#89ddbd", "line_style": "solid"})
	for key in ["t1", "t2", "t3", "t4"]:
		graph.nodes[key] = {"provider": "adapter", "manifest": {"inputs": [{"id": "in"}], "outputs": outputs}}
	graph.connect_nodes({"from": "t1", "to": "t2", "from_port": "out0", "to_port": "in", "send": true})
	graph.connect_nodes({"from": "t2", "to": "t1", "from_port": "out0", "to_port": "in", "send": true})
	var parent := Control.new()
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	# Resting height 90 puts a 4-output node just below the compact threshold (3*28+8 = 92),
	# where 1.1x typing pane zoom would cross into expanded ports if measured visually.
	var resting := {
		"t1": Rect2(0, 0, 200, 90),
		"t2": Rect2(320, 0, 200, 90),
		"t3": Rect2(640, 0, 200, 90),
		"t4": Rect2(960, 0, 200, 90),
	}
	var deliberate := func(p: Vector2): return p
	overlay.sync(resting, graph.edges.values(), deliberate, true, resting, 1.0, deliberate)
	expect(overlay.compact_nodes.has("t1") and overlay.compact_nodes.has("t2"), "Near-threshold resting panes start compact")
	var resting_sockets := overlay.routing_sockets.duplicate(true)
	var forward_key := "t1/out0>t2/in"
	var return_key := "t2/out0>t1/in"
	var forward_rev: int = graph.edges[forward_key].revision
	var return_rev: int = graph.edges[return_key].revision
	var queued_out := {"source": "t1", "target": "t2", "key": forward_key, "revision": forward_rev, "received": false}
	var queued_in := {"source": "t2", "target": "t1", "key": return_key, "revision": return_rev, "received": true}
	var prev_out := overlay.queue_indicator_position(queued_out)
	var prev_in := overlay.queue_indicator_position(queued_in)
	# Simulate typing pane zoom + 3D tilt + typing camera zoom together.
	for step in range(1, 21):
		var t := float(step) / 20.0
		var zoom := 1.0 + 0.15 * t
		var visual := resting.duplicate()
		var r: Rect2 = resting["t1"]
		visual["t1"] = Rect2(r.get_center() - r.size * zoom * 0.5, r.size * zoom)
		var tilted := func(p: Vector2):
			return Vector2(p.x + p.y * (0.08 * t), p.y) * (1.0 + 0.05 * t)
		overlay.sync(visual, graph.edges.values(), tilted, true, resting, 1.0, deliberate)
		expect(overlay.compact_nodes.has("t1") and overlay.compact_nodes.has("t2"), "Typing zoom and tilt never flip compact port mode")
		expect(overlay.routing_sockets == resting_sockets, "Typing effects keep canonical routing sockets stable")
		var cur_out := overlay.queue_indicator_position(queued_out)
		var cur_in := overlay.queue_indicator_position(queued_in)
		expect(cur_out.is_finite() and cur_out.distance_to(prev_out) < 12.0, "Waiting indicator moves smoothly without jumping")
		expect(cur_in.is_finite() and cur_in.distance_to(prev_in) < 12.0, "Received return-lane indicator stays on its lane under tilt and zoom")
		prev_out = cur_out
		prev_in = cur_in
	# Return to rest and verify zooming an unrelated pane does not rebuild wire geometry.
	overlay.sync(resting, graph.edges.values(), deliberate, true, resting, 1.0, deliberate)
	var rebuilds_before: int = overlay.geometry_rebuilds
	var resting_in := overlay.queue_indicator_position(queued_in)
	var unrelated := resting.duplicate()
	unrelated["t4"] = Rect2(950, -5, 220, 100)
	overlay.sync(unrelated, graph.edges.values(), deliberate, true, resting, 1.0, deliberate)
	expect(overlay.geometry_rebuilds == rebuilds_before, "Zooming an unconnected pane does not rebuild graph geometry")
	expect(overlay.queue_indicator_position(queued_in) == resting_in, "Unconnected pane zoom leaves queue indicators untouched")
	parent.free()
	graph.free()

func test_port_bank_compact_holds_through_threshold_jitter_and_never_leaks() -> void:
	var graph := Graph.new()
	var outputs := []
	for i in 4:
		outputs.append({"id": "out%d" % i, "name": "Out %d" % i, "mode": "send", "color": "#89ddbd", "line_style": "solid"})
	graph.nodes["t1"] = {"provider": "adapter", "manifest": {"inputs": [{"id": "in"}], "outputs": outputs}}
	var parent := Control.new()
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	var resting := {"t1": Rect2(0, 0, 200, 100)}
	# Four 28-point output rows fit in 3 * 28 + 8 = 92 screen points; a
	# compact bank expands again only 9.2 points past that.
	var compact_at := func(height: float, rectangles := resting) -> bool:
		var zoom := height / 100.0
		var project := func(p: Vector2) -> Vector2: return p * zoom
		overlay.sync(rectangles, [], project, true, rectangles, 1.0, project)
		return overlay.compact_nodes.has("t1")
	expect(not compact_at.call(93.0), "A bank that fits starts expanded")
	expect(compact_at.call(91.5), "Below the threshold the bank collapses")
	for height in [92.5, 93.5, 95.0, 95.5, 100.0, 101.0]:
		expect(compact_at.call(height), "Jitter at %.1f keeps the compact bank compact" % height)
	expect(not compact_at.call(101.5), "Past the margin the bank expands")
	expect(overlay.ports["t1"]["out/out3"].visible, "Every expanded port shows its own socket")
	for height in [95.5, 94.0, 92.5]:
		expect(not compact_at.call(height), "Jitter at %.1f keeps the expanded bank expanded" % height)
	expect(compact_at.call(91.5), "Below the threshold it collapses again")
	expect(not overlay.ports["t1"]["out/out3"].visible, "A compact bank shows one connector")
	expect(compact_at.call(94.0), "Held compact within the margin")
	compact_at.call(94.0, {})
	expect(not compact_at.call(94.0), "A node that left the view loses its compact membership")
	expect(compact_at.call(91.5) and compact_at.call(94.0), "Held compact again")
	var replacement := Graph.new()
	replacement.nodes["t1"] = graph.nodes["t1"].duplicate(true)
	overlay.graph = replacement
	expect(not compact_at.call(94.0), "A replaced graph starts without the old membership")
	parent.free()
	graph.free()
	replacement.free()

func test_compact_port_toggle_across_zoom_preserves_return_lanes_and_bundles() -> void:
	var graph := Graph.new()
	var outputs := []
	for i in 4:
		outputs.append({"id": "out%d" % i, "name": "Out %d" % i, "mode": "send", "color": "#89ddbd", "line_style": "solid"})
	for key in ["t0", "t1", "t2"]:
		graph.nodes[key] = {"provider": "adapter", "manifest": {"inputs": [{"id": "in"}], "outputs": outputs}}
	graph.connect_nodes({"from": "t2", "to": "t1", "from_port": "out0", "to_port": "in", "send": true})
	graph.connect_nodes({"from": "t2", "to": "t1", "from_port": "out1", "to_port": "in", "send": true})
	graph.connect_nodes({"from": "t2", "to": "t0", "from_port": "out2", "to_port": "in", "send": true})
	graph.connect_nodes({"from": "t2", "to": "t0", "from_port": "out3", "to_port": "in", "send": true})
	var parent := Control.new()
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	# Resting height 90 crosses the 4-output compact threshold (3*28+8 = 92)
	# between 1.0x (compact) and 1.2x (expanded).
	var resting := {
		"t0": Rect2(0, 0, 200, 90),
		"t1": Rect2(260, 0, 200, 90),
		"t2": Rect2(520, 0, 200, 90),
	}
	var expanded_project := func(p: Vector2) -> Vector2: return p * 1.5
	overlay.sync(resting, graph.edges.values(), expanded_project, true, resting, 1.0, expanded_project)
	expect(overlay.compact_nodes.is_empty(), "Nodes are expanded at 1.5x")
	var expected_routing: Dictionary = overlay.routing_sockets.duplicate(true)
	var expected_lanes: Dictionary = overlay.tools.return_lanes.duplicate(true)
	var expected_builds: int = overlay.tools.lane_planner.builds()
	expect(expected_lanes.size() == 4, "All four return wires have planned lanes")
	expect(expected_lanes["t2/out0>t1/in"] != expected_lanes["t2/out1>t1/in"], "Separate outputs plan distinct lanes")
	for zoom in [1.2, 1.0, 0.8, 0.5, 0.8, 1.0, 1.5]:
		var project := func(p: Vector2) -> Vector2: return p * zoom
		overlay.sync(resting, graph.edges.values(), project, true, resting, 1.0, project)
		expect(overlay.routing_sockets == expected_routing, "Routing sockets stay unchanged across compact toggle at %.1fx" % zoom)
		expect(overlay.tools.return_lanes == expected_lanes, "Return lane ordering stays unchanged across compact toggle at %.1fx" % zoom)
		expect(overlay.tools.lane_planner.builds() == expected_builds, "Compact toggle never replans return lanes at %.1fx" % zoom)
		if zoom <= 1.0:
			expect(overlay.compact_nodes.has("t2"), "Node collapses to compact ports at %.1fx" % zoom)
			var center_y: float = resting["t2"].get_center().y
			expect(is_equal_approx(overlay.sheet_sockets["out:t2/out0"].y, center_y)
				and is_equal_approx(overlay.sheet_sockets["out:t2/out1"].y, center_y),
				"Displayed compact sockets stay collapsed to pane center at %.1fx" % zoom)
			expect(overlay.compact_bundles.get("t2>t1", []).size() == 2
				and overlay.compact_bundles.get("t2>t0", []).size() == 2,
				"Compact bundles still group edges per destination at %.1fx" % zoom)
		else:
			expect(overlay.compact_nodes.is_empty() and overlay.compact_bundles.is_empty(),
				"Expanded zoom restores separate displayed ports and unbundles wires at %.1fx" % zoom)
	parent.free()
	graph.free()
