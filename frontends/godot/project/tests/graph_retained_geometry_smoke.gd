extends SceneTree

const PaneAddress := preload("res://scenes/PaneAddress.gd")
## Geometry invariants, not machine-dependent FPS thresholds.
const Graph := preload("res://tests/support/ServerGraph.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")
var failures := 0
func _initialize() -> void: call_deferred("run")
func check(ok: bool, label: String) -> void:
	print("PASS " if ok else "FAIL ", label)
	if not ok: failures += 1
func settle() -> void:
	for i in 4: await process_frame
func run() -> void:
	var graph := Graph.new()
	root.add_child(graph)
	graph.set_process(false)
	var canvas := Control.new()
	root.add_child(canvas)
	var rectangles := {}
	for i in 14:
		var key := PaneAddress.key(i)
		graph.nodes[key] = {"provider": "adapter", "manifest": {"inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "send", "line_style": "dashed"}]}}
		rectangles[key] = Rect2(100 + (i % 4) * 200, 100 + (i / 4) * 150, 120, 100)
	for i in 14:
		for step in [1, 3, 5]: graph.connect_nodes({"from": PaneAddress.key(i), "to": PaneAddress.key(((i + step) % 14)), "send": true})
	var overlay := Overlay.new()
	canvas.add_child(overlay)
	overlay.graph = graph
	overlay.sync(rectangles, graph.edges.values(), func(p): return p, true)
	await settle()
	check(overlay.sheet_links.size() == 42, "Large graph has 42 retained routes")
	var builds: int = overlay.tools.route_builds
	var draws: int = overlay.wire_layer.draw_count
	var geometry: int = overlay.geometry_rebuilds
	var original: Array = overlay.sheet_links.duplicate(true)
	var started := Time.get_ticks_usec()
	for i in 20:
		var transform := Transform2D(0.01 * i, Vector2(20 + i, 30))
		overlay.sync(rectangles, graph.edges.values(), func(p): return transform * p, true)
	print("BENCH camera sync %.3fms" % [(Time.get_ticks_usec() - started) / 20000.0])
	await settle()
	check(overlay.geometry_rebuilds == geometry and overlay.tools.route_builds == builds, "Camera movement never rebuilds geometry or routes")
	check(overlay.sheet_links == original, "Camera movement preserves authored sheet geometry")
	check(overlay.wire_layer.draw_count == draws, "Camera movement does not repaint retained wires")
	var event: Dictionary = graph.enqueue("t0", "t1", "queued", "message")
	check(event.has("result") and overlay.waiting.size() == 1, "Fixture really has a queued message")
	await settle()
	draws = overlay.wire_layer.draw_count
	var marker_draws: int = overlay.marker_layer.draw_count
	await create_timer(0.15).timeout
	check(overlay.wire_layer.draw_count == draws, "Blinking a queue marker never repaints wires")
	check(overlay.marker_layer.draw_count > marker_draws or DisplayServer.get_name() == "headless", "Only animated marker layer repaints")
	builds = overlay.tools.route_builds
	var wire_draws: int = overlay.wire_layer.wire_draw_count()
	rectangles["t0"].position += Vector2(10, 5)
	overlay.sync(rectangles, graph.edges.values(), func(p): return p, true)
	var rebuilt: int = overlay.tools.route_builds - builds
	check(rebuilt > 0 and rebuilt < 42, "Dragging one pane rebuilds only dependent routes (%d/42)" % rebuilt)
	await settle()
	var repainted: int = overlay.wire_layer.wire_draw_count() - wire_draws
	check(repainted > 0 and repainted < 42, "Dragging one pane repaints only changed wire canvases (%d/42)" % repainted)
	for link in overlay.links:
		check(link.points[0].is_equal_approx(overlay.port_center(link.from_socket, true)), "Wire endpoint matches its socket")
	# Force the displayed sockets past one another in both directions.
	overlay.sheet_geometry = true
	var left := Vector2(80, 50)
	var right := Vector2(160, 90)
	overlay.routing_sockets = {"out:t0/out": right, "in:t1/in": left}
	var back: Dictionary = overlay.tools.route_points("t0/out>t1/in", left, right)
	check(back.first != back.last and back.points[0] == left and back.points[-1] == right, "Zoom retains the return lane when sockets cross")
	overlay.routing_sockets = {"out:t0/out": left, "in:t1/in": right}
	var forward: Dictionary = overlay.tools.route_points("t0/out>t1/in", right, left)
	check(forward.points[0] == right and forward.points[-1] == left and forward.points[forward.points.size() / 2].y < 150, "Zoom retains the forward path when sockets cross")
	await check_fan_out()
	await check_fan_in()
	canvas.free()
	graph.free()
	quit(1 if failures else 0)


func check_fan_out() -> void:
	var graph := Graph.new()
	root.add_child(graph)
	graph.set_process(false)
	var rects := {}
	for i in 31:
		var key := PaneAddress.key(i)
		graph.nodes[key] = {"provider": "adapter", "manifest": {"inputs": [{"id": "in"}],
			"outputs": [{"id": "out", "mode": "send", "line_style": "dashed"}]}}
		rects[key] = Rect2(100 if i == 0 else 800, i * 120, 120, 100)
	for i in range(1, 31):
		graph.connect_nodes({"from": "t0", "to": PaneAddress.key(i), "send": true})
	var overlay := Overlay.new()
	root.add_child(overlay)
	overlay.graph = graph
	var edges := graph.edges.values()
	overlay.sync(rects, edges, func(p): return p, true)
	await settle()
	check(overlay.sheet_links.size() == 30, "One output feeds thirty inputs")
	check(overlay.wire_layer._batches.size() == 1, "One source uses one GPU batch")
	var routes: int = overlay.tools.route_builds
	var draws: int = overlay.wire_layer.wire_draw_count()
	for i in 40:
		var zoom := .95 - i * .01
		overlay.sync(rects, edges, func(p): return p * zoom, true)
		await process_frame
	await settle()
	var snapshot: Node2D = overlay.wire_layer.still_copy(false, true)
	check(snapshot._batches.size() == 1, "Transition retains the GPU wire batch")
	var batch: Node2D = snapshot._batches.get("snapshot")
	if batch != null:
		var instances := 0
		for command in batch.commands: instances += command[1][0].instance_count
		check(instances == 30, "All thirty curves survive the switch")
		check(is_equal_approx(batch.material.get_shader_parameter("zoom"), overlay.wire_layer._zoom), "Transition keeps live wire zoom")
	snapshot.free()
	var paints: int = overlay.wire_layer.wire_draw_count() - draws
	check(overlay.tools.route_builds == routes and paints == 0, "40 zoom frames reuse wires (%d repaints)" % paints)
	var point: Vector2 = overlay.links[0].points[5]
	check(not overlay.tools.hit_wire(point).is_empty(), "A visible wire remains selectable after zoom")
	var geometry: int = overlay.geometry_rebuilds
	draws = overlay.wire_layer.wire_draw_count()
	var cache: int = overlay._screen_cache.size()
	rects.t0.position.x += .0001
	overlay.sync(rects, edges, func(p): return p * .560001, true)
	await settle()
	check(geometry == overlay.geometry_rebuilds and draws == overlay.wire_layer.wire_draw_count(), "Subpixel noise preserves retained geometry")
	check(cache == 30 and overlay._screen_cache.size() == cache, "Projection noise preserves hit paths")
	for i in 20:
		rects.t0.position.x += .0001
		overlay.sync(rects, edges, func(p): return p * .56, true)
	check(overlay.geometry_rebuilds > geometry, "Small intentional moves accumulate")
	for snap in [true, false]:
		root.gui_snap_controls_to_pixels = snap
		var shift := Vector2(.375, .625)
		overlay.sync(rects, edges, func(p): return p + shift, true)
		var button: Button = overlay.sockets(true).values()[0]
		var origin := (button.position + Vector2(.5, .5)).floor() if snap else button.position
		var ink := origin + button.offset_transform_position + button.size * .5
		var anchor: Vector2 = button.get_meta("sheet_anchor")
		check(ink.distance_to(anchor + shift) < .001, "Socket ink stays on its projected endpoint with snapping %s" % snap)
	overlay.free()
	graph.free()


func check_fan_in() -> void:
	var graph := Graph.new()
	root.add_child(graph)
	graph.set_process(false)
	var rects := {}
	for i in 31:
		var key := PaneAddress.key(i)
		graph.nodes[key] = {"provider": "adapter", "manifest": {"inputs": [{"id": "in"}],
			"outputs": [{"id": "out", "mode": "send", "line_style": "dashed"}]}}
		rects[key] = Rect2(100 if i == 0 else 800, i * 120, 120, 100)
	for i in range(1, 31):
		graph.connect_nodes({"from": PaneAddress.key(i), "to": "t0", "send": true})
	var overlay := Overlay.new()
	root.add_child(overlay)
	overlay.graph = graph
	var edges := graph.edges.values()
	overlay.sync(rects, edges, func(p): return p, true)
	await settle()
	check(overlay.sheet_links.size() == 30, "Thirty outputs share one input")
	var before: int = overlay.tools.route_builds
	var start := Time.get_ticks_usec()
	for i in 20:
		rects.t1.position.x += 1
		overlay.sync(rects, edges, func(p): return p, true)
	var changed: int = overlay.tools.route_builds - before
	print("BENCH 30 incoming wires, 20 moves: %.3f ms, %d builds" % [(Time.get_ticks_usec() - start) / 1000.0, changed])
	check(changed == 20, "Only the moved source rebuilds while lane order stays fixed")
	before = overlay.tools.route_builds
	rects.t1.position.y = rects.t2.position.y + 30
	overlay.sync(rects, edges, func(p): return p, true)
	check(overlay.tools.route_builds - before == 2, "Swapping two return lanes rebuilds both wires")
	overlay.free()
	graph.free()
