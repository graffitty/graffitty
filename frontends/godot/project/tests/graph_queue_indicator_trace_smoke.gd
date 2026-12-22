extends "res://tests/session_effects_smoke.gd"
## Private synthetic trace for the graph queue indicator (the dot near a
## connection's end while a message waits) under zoom and typing, in Flat 2D
## and Flat 3D, on a disposable server. Every frame, before the draw, it
## records where the indicator is displayed: its distance from the displayed
## wire, and its position along that wire. The wire is retained sheet
## geometry; the indicator is placed in screen space and unprojected.
## Run through tests/godot/test_session_effects.py --case queue-trace.
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var host: Node
var view: Control
var links: Control
var frames: Array = []
var _last_draws := -1
var _drawn_sheet := Vector2.INF
var _snapshot: Array = []
## Which parts of the overlay's sync snapshot changed at each geometry rebuild.
var changed_parts := {}
const Geometry := preload("res://scenes/GraphLinkGeometry.gd")
const PARTS := ["sockets", "colors", "rectangles", "routing_bounds", "routing_sockets", "edges", "visual", "remote_weight", "editing", "compact"]

## Distance from `p` to the polyline, and the arc length at the nearest point.
static func nearest(points: PackedVector2Array, p: Vector2) -> Vector2:
	var best := INF
	var along := 0.0
	var walked := 0.0
	for i in range(1, points.size()):
		var a := points[i - 1]
		var b := points[i]
		var q := Geometry2D.get_closest_point_to_segment(p, a, b)
		var d := p.distance_to(q)
		if d < best:
			best = d
			along = walked + a.distance_to(q)
		walked += a.distance_to(b)
	return Vector2(best, along)

func sample() -> void:
	if links.waiting.is_empty():
		frames.append({"shown": false})
		return
	var queued: Dictionary = links.waiting.values()[0]
	var link: Dictionary = links._sheet_link(queued.source, queued.target, queued.key)
	var layer: Node2D = links.marker_layer
	# The marker layer keeps its last drawing (sheet coordinates) until redrawn.
	if layer.draw_count != _last_draws:
		_last_draws = layer.draw_count
		var at: Vector2 = links.queue_indicator_position(queued)
		_drawn_sheet = layer.point(at) if at.is_finite() else Vector2.INF
	if link.is_empty() or not _drawn_sheet.is_finite():
		frames.append({"shown": false})
		return
	var wire := PackedVector2Array()
	for p in link.points: wire.append(view.view_point(p))
	var shown: Vector2 = view.view_point(_drawn_sheet)
	var hit := nearest(wire, shown)
	var now: Array = links._sync_snapshot
	if not _snapshot.is_empty() and now.size() == _snapshot.size():
		for i in now.size():
			if str(now[i]) != str(_snapshot[i]): changed_parts[PARTS[i]] = int(changed_parts.get(PARTS[i], 0)) + 1
	_snapshot = now.duplicate(true)
	frames.append({"shown": true, "off": hit.x, "along": hit.y, "msec": Time.get_ticks_msec(), "at": [shown.x, shown.y], "from_socket": [(shown - wire[0]).x, (shown - wire[0]).y],
		"rebuilds": links.geometry_rebuilds, "compact": links.compact_nodes.has(queued.source),
		"zoom": view.navigation_zoom, "tilt": [host.world.fx_cam_tilt.x, host.world.fx_cam_tilt.y]})

func trace(label: String, step: Callable, count := 120) -> void:
	frames.clear()
	_last_draws = -1
	changed_parts.clear()
	_snapshot = []
	RenderingServer.frame_pre_draw.connect(sample)
	for i in count:
		preload("res://scenes/RenderUpdates.gd").before_draw(func(): pass)
		step.call(i)
		await RenderingServer.frame_post_draw
	RenderingServer.frame_pre_draw.disconnect(sample)
	var shown := frames.filter(func(f): return f.shown)
	var hidden := frames.size() - shown.size()
	var worst_off := 0.0
	var worst_jump := 0.0
	var off_frames := 0
	for i in shown.size():
		worst_off = maxf(worst_off, shown[i].off)
		if shown[i].off > 2.0: off_frames += 1
		if i > 0: worst_jump = maxf(worst_jump, absf(shown[i].along - shown[i - 1].along))
	var flips := 0
	var screen_jump := 0.0
	for i in range(1, shown.size()):
		if shown[i].compact != shown[i - 1].compact: flips += 1
		screen_jump = maxf(screen_jump, Vector2(shown[i].at[0], shown[i].at[1]).distance_to(Vector2(shown[i - 1].at[0], shown[i - 1].at[1])))
	var socket_jump := 0.0
	for i in range(1, shown.size()):
		socket_jump = maxf(socket_jump, Vector2(shown[i].from_socket[0], shown[i].from_socket[1]).distance_to(Vector2(shown[i - 1].from_socket[0], shown[i - 1].from_socket[1])))
	print("PARTS %s: %s; worst jump relative to its socket %.2f px" % [label, changed_parts, socket_jump])
	var rebuilds: int = (shown.back().rebuilds - shown.front().rebuilds) if shown.size() > 1 else 0
	print("QUEUE %s: %d frames, %d hidden, %d off the wire (>2 px), worst off %.1f px, worst jump along %.1f px, worst screen jump %.1f px, compact flips %d, geometry rebuilds %d, zoom %.3f-%.3f" % [label, frames.size(), hidden, off_frames, worst_off, worst_jump, screen_jump, flips, rebuilds,
		shown.map(func(f): return f.zoom).min() if not shown.is_empty() else 0.0, shown.map(func(f): return f.zoom).max() if not shown.is_empty() else 0.0])
	if label.ends_with("threshold jitter"):
		check(flips <= 1, "%s: the bank at its fit threshold does not flip with zoom jitter (%d flips, %d rebuilds)" % [label, flips, rebuilds])
	FileAccess.open(evidence.path_join(label.replace(" ", "_") + ".json"), FileAccess.WRITE).store_string(JSON.stringify(frames))
	check(hidden == 0 and off_frames == 0, "%s: the queue indicator stays on its wire (%d hidden, %d off, worst %.1f px)" % [label, hidden, off_frames, worst_off])

## A tab change draws the graph from a frozen copy: the wire shader shows
## each path up to `connected` of its sheet length, and a marker command shows
## once `connected` reaches its fraction. Wherever an indicator shows, the
## wire under it must already be drawn (and still be drawn while the path
## retracts), in sheet length as the shader measures it.
func check_reveal(label: String, received: bool) -> void:
	for queued in links.waiting.values(): queued.received = received
	var copy: Node2D = links.marker_layer.still_copy(false, true)
	var queued: Dictionary = links.waiting.values()[0]
	var link: Dictionary = links._sheet_link(queued.source, queued.target, queued.key)
	var sheet_lengths: PackedFloat32Array = Geometry.distances(link.points)
	var at_sheet: Vector2 = copy.point(links.queue_indicator_position(queued))
	var along: float = nearest(link.points, at_sheet).y / maxf(sheet_lengths[-1], 0.001)
	var fractions := {}
	for command in copy.commands:
		if command.size() >= 3: fractions[float(command[2])] = true
	var worst := INF
	for fraction in fractions:
		# Shown from connected = fraction on; the wire is drawn to `fraction` of its sheet length.
		worst = minf(worst, fraction - along)
	print("REVEAL %s: indicator at %.3f of the wire (sheet length), marker fractions %s" % [label, along, fractions.keys()])
	check(not fractions.is_empty() and worst >= -0.01, "%s: the queue indicator never shows past the drawn part of its wire (margin %.3f)" % [label, worst])
	copy.free()
	for q in links.waiting.values(): q.received = false

func type_key(code: Key) -> void:
	for down in [true, false]:
		var event := InputEventKey.new()
		event.keycode = code
		event.physical_keycode = code
		event.unicode = (code + 32) if down else 0
		event.pressed = down
		Input.parse_input_event(event)

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1":
		quit(2)
		return
	root.size = Vector2i(1200, 800)
	client = preload("res://scenes/SharedWorkspace.gd").new()
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session", "--plugin=flat-2d"])
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "Fixture attaches")
		quit(1)
		return
	host = client.host
	host.application.max_fps = 0
	host.application.inactive_max_fps = 0
	host.application.update_frame_limit()
	view = host.workspace_view
	links = view.agent_links
	if OS.get_environment("GRAFFITTY_QUEUE_STRESS") == "1":
		await run_stress()
		return
	host.create_terminal_window(host.pane_focus)
	var graph = host.agent_api.graph
	if not await until(func(): return graph.nodes.size() >= 2, 15.0):
		check(false, "Two graph nodes (%d)" % graph.nodes.size())
		quit(1)
		return
	var keys: Array = graph.nodes.keys()
	keys.sort()
	print("NODES ", keys)
	# Synthetic graph state on the client: only custom (adapter) nodes may
	# advertise ports on the server. Projection, routing, camera and marker
	# drawing below are the real ones.
	# From the right pane back to the left one: a full-length route, not the
	# gap between neighbours.
	keys.reverse()
	# Eight ports a side, so the banks compact when zoomed out; the queued
	# connection uses row 3 of each.
	var outputs: Array = []
	var inputs: Array = []
	for i in 8:
		outputs.append({"id": "out%d" % i, "color": "#8ab4f8", "name": "out %d" % i})
		inputs.append({"id": "in%d" % i, "color": "#89ddbd", "name": "in %d" % i})
	graph.nodes[keys[0]]["manifest"] = {"inputs": [], "outputs": outputs}
	graph.nodes[keys[1]]["manifest"] = {"inputs": inputs, "outputs": []}
	var edge := {"from": keys[0], "from_port": "out3", "to": keys[1], "to_port": "in3", "revision": 1}
	var key: String = preload("res://scenes/GraphPorts.gd").edge_key(edge)
	graph.edges[key] = edge
	graph.queues[key] = [{"source": keys[0], "target": keys[1], "source_port": "out3", "target_port": "in3", "edge_revision": 1, "event_id": "trace-1", "status": "queued"}]
	view.show_overview()
	view._projection_changed()
	graph.changed.emit()
	if not check_valid(await until(func(): return not links.waiting.is_empty(), 10.0), "A queued message shows its indicator (%s)" % str(links.waiting.keys())):
		quit(1)
		return
	for path in ["flat-2d", "flat-3d"]:
		if path != "flat-2d":
			check(host.switch_world(path), "Open " + path)
			await create_timer(1.5).timeout
		view.show_overview()
		await create_timer(1.0).timeout
		await trace(path + " idle", func(_i): pass, 30)
		check_reveal(path + " overview sent", false)
		check_reveal(path + " overview received", true)
		var center: Vector2 = view.size * 0.5
		await trace(path + " wheel", func(i: int):
			if i % 10 == 0: view.wheel_zoom(1.0 if (i / 40) % 2 == 0 else -1.0, center))
		await trace(path + " direct zoom", func(i: int):
			view.zoom_workspace(1.02 if (i / 30) % 2 == 0 else 0.98, center))
		# Zoom out to where the source bank compacts, then jitter there.
		for i in 200:
			if links.compact_nodes.has(keys[0]): break
			view.zoom_workspace(0.99, center)
			await process_frame
		print("THRESHOLD %s compact=%s zoom=%.3f" % [path, links.compact_nodes.has(keys[0]), view.navigation_zoom])
		await trace(path + " threshold jitter", func(i: int):
			view.zoom_workspace(1.012 if i % 2 == 0 else 1.0 / 1.012, center))
		# Cost of one overlay sync: a geometry rebuild (the snapshot changed, as
		# on every zoom frame) against a reused one (projection only).
		var graph_edges: Array = host.agent_api.graph.edges.values()
		var timings := {}
		for rebuild in [true, false]:
			var started := Time.get_ticks_usec()
			for n in 50:
				if rebuild: links._sync_snapshot = []
				links.sync(links._layout_rectangles, graph_edges, links._layout_project, links._layout_editable, links._routing_rectangles)
			timings["rebuild" if rebuild else "reuse"] = (Time.get_ticks_usec() - started) / 50.0
		print("SYNC_COST %s: rebuild %.0f us, reuse %.0f us per sync (2 panes, 16 ports, 1 connection)" % [path, timings.rebuild, timings.reuse])
		view.show_main()
		await create_timer(1.0).timeout
		check_reveal(path + " main sent", false)
		check_reveal(path + " main received", true)
		await trace(path + " typing", func(i: int):
			if i % 4 == 0: type_key([KEY_A, KEY_S, KEY_D, KEY_F][(i / 4) % 4]))
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)

func check_valid(ok: bool, message: String) -> bool:
	check(ok, message)
	return ok


# --- Stress: a crowded many-edge lane ------------------------------------

var _stress_routes := {}
var _stress_routes_two_ago := {}
var _stress_snapshot_rebuilds := -1
var _stress_prev_marks := {}
var stress_frames: Array = []
var sync_usec: Array = []

## Every queued marker as displayed, its distance from its displayed wire and
## its offset from its socket; every route's shape; and the time the frame's
## overlay sync takes when replayed with the same work.
func stress_sample() -> void:
	var rebuilt: bool = links.geometry_rebuilds != _stress_snapshot_rebuilds
	# Replay this frame's sync: a rebuild if the frame rebuilt, a reuse if not.
	var graph_edges: Array = host.agent_api.graph.edges.values()
	if rebuilt: links._sync_snapshot = []
	var started := Time.get_ticks_usec()
	links.sync(links._layout_rectangles, graph_edges, links._layout_project, links._layout_editable, links._routing_rectangles)
	sync_usec.append(Time.get_ticks_usec() - started)
	_stress_snapshot_rebuilds = links.geometry_rebuilds
	var changed := 0
	var reshaped := 0
	var back := 0
	var lane_move := 0.0
	var end_move := 0.0
	var routes := {}
	for link in links.sheet_links:
		var key: String = link.key
		var points: PackedVector2Array = link.points
		routes[key] = points
		if _stress_routes.has(key):
			var old: PackedVector2Array = _stress_routes[key]
			if old != points: changed += 1
			if old.size() != points.size(): reshaped += 1
			elif old != points:
				# On screen, under this frame's camera: the ends follow their
				# sockets; interior points are the lane the router chose.
				for i in points.size():
					var moved: float = view.view_point(points[i]).distance_to(view.view_point(old[i]))
					if i == 0 or i == points.size() - 1: end_move = maxf(end_move, moved)
					else: lane_move = maxf(lane_move, moved)
			if old != points and _stress_routes_two_ago.get(key, PackedVector2Array()) == points: back += 1
	var off := 0.0
	var jump := 0.0
	var hidden := 0
	var marks := {}
	for group in links.waiting:
		var queued: Dictionary = links.waiting[group]
		var link: Dictionary = links._sheet_link(queued.source, queued.target, queued.key)
		var at: Vector2 = links.queue_indicator_position(queued)
		if link.is_empty() or not at.is_finite():
			hidden += 1
			continue
		var wire := PackedVector2Array()
		for p in link.points: wire.append(view.view_point(p))
		var shown: Vector2 = view.view_point(links.marker_layer.point(at))
		off = maxf(off, nearest(wire, shown).x)
		var relative: Vector2 = shown - (wire[-1] if queued.received else wire[0])
		marks[group] = relative
		if _stress_prev_marks.has(group): jump = maxf(jump, relative.distance_to(_stress_prev_marks[group]))
	_stress_prev_marks = marks
	stress_frames.append({"rebuilt": rebuilt, "routes_changed": changed, "routes_reshaped": reshaped, "routes_back": back, "lane_move": lane_move, "end_move": end_move, "markers": marks.size(), "hidden": hidden,
		"off": off, "jump": jump, "zoom": view.navigation_zoom, "compact": links.compact_nodes.size(), "sync_us": sync_usec.back()})
	_stress_routes_two_ago = _stress_routes
	_stress_routes = routes

static func percentile(values: Array, p: float) -> float:
	if values.is_empty(): return 0.0
	var sorted := values.duplicate()
	sorted.sort()
	return float(sorted[clampi(int(ceil(p * sorted.size())) - 1, 0, sorted.size() - 1)])

func stress_trace(label: String, step: Callable, count := 160) -> void:
	stress_frames.clear()
	sync_usec.clear()
	_stress_routes.clear()
	_stress_routes_two_ago.clear()
	_stress_prev_marks.clear()
	_stress_snapshot_rebuilds = links.geometry_rebuilds
	var frame_ms: Array = []
	var last := Time.get_ticks_usec()
	# Jitter alternates two zooms: frames two apart show the same camera and
	# should render the same pixels. Differences there are flicker.
	var pixels := label.ends_with("threshold jitter")
	var images: Array = []
	var same_zoom_rms: Array = []
	var next_zoom_rms: Array = []
	RenderingServer.frame_pre_draw.connect(stress_sample)
	for i in count:
		preload("res://scenes/RenderUpdates.gd").before_draw(func(): pass)
		step.call(i)
		await RenderingServer.frame_post_draw
		var now := Time.get_ticks_usec()
		frame_ms.append((now - last) / 1000.0)
		last = now
		if pixels and i >= 20 and i < 60:
			images.append(root.get_texture().get_image())
			if images.size() >= 3:
				same_zoom_rms.append(float(images[-1].compute_image_metrics(images[-3], false).root_mean_squared))
				next_zoom_rms.append(float(images[-1].compute_image_metrics(images[-2], false).root_mean_squared))
			if i == 40 or i == 41: images[-1].save_png(evidence.path_join("stress_%s_%d.png" % [label.replace(" ", "_"), i]))
	RenderingServer.frame_pre_draw.disconnect(stress_sample)
	if pixels:
		print("PIXELS %s: frames two apart (same zoom) RMS p50 %.3f max %.3f; adjacent frames (other zoom) RMS p50 %.3f max %.3f" % [label,
			percentile(same_zoom_rms, .5), same_zoom_rms.max(), percentile(next_zoom_rms, .5), next_zoom_rms.max()])
	var rebuilt := stress_frames.filter(func(f): return f.rebuilt).size()
	var changed := stress_frames.filter(func(f): return f.routes_changed > 0).size()
	var reshaped := stress_frames.filter(func(f): return f.routes_reshaped > 0).size()
	var hidden := stress_frames.filter(func(f): return f.hidden > 0).size()
	var worst_off: float = stress_frames.map(func(f): return f.off).max()
	var worst_jump: float = stress_frames.map(func(f): return f.jump).max()
	var off_frames := stress_frames.filter(func(f): return f.off > 2.0).size()
	var flips := 0
	for i in range(1, stress_frames.size()):
		if stress_frames[i].compact != stress_frames[i - 1].compact: flips += 1
	var lane_moves: Array = stress_frames.map(func(f): return f.lane_move)
	var back_frames := stress_frames.filter(func(f): return f.routes_back > 0).size()
	print("ROUTES %s: lane points moved on screen p50 %.2f px p95 %.2f px max %.2f px; ends max %.2f px; routes back to their shape of two frames before in %d frames" % [label,
		percentile(lane_moves, .5), percentile(lane_moves, .95), lane_moves.max(), stress_frames.map(func(f): return f.end_move).max(), back_frames])
	var rebuild_us := stress_frames.filter(func(f): return f.rebuilt).map(func(f): return f.sync_us)
	var reuse_us := stress_frames.filter(func(f): return not f.rebuilt).map(func(f): return f.sync_us)
	print("STRESS %s: %d frames, zoom %.3f-%.3f; rebuilt %d, routes changed in %d (point count in %d); markers hidden in %d, off wire in %d (worst %.1f px), worst jump vs socket %.1f px; compact changes %d" % [label, stress_frames.size(),
		stress_frames.map(func(f): return f.zoom).min(), stress_frames.map(func(f): return f.zoom).max(), rebuilt, changed, reshaped, hidden, off_frames, worst_off, worst_jump, flips])
	print("STRESS_COST %s: sync p50 %.0f us p95 %.0f us (rebuild frames p95 %.0f us n=%d, reuse p95 %.0f us n=%d); frame p50 %.1f ms p95 %.1f ms" % [label, percentile(sync_usec, .5), percentile(sync_usec, .95),
		percentile(rebuild_us, .95), rebuild_us.size(), percentile(reuse_us, .95), reuse_us.size(), percentile(frame_ms, .5), percentile(frame_ms, .95)])
	FileAccess.open(evidence.path_join("stress_" + label.replace(" ", "_") + ".json"), FileAccess.WRITE).store_string(JSON.stringify(stress_frames))
	check(hidden == 0 and off_frames == 0, "%s: every queued marker stays on its wire (%d hidden, %d off, worst %.1f px)" % [label, hidden, off_frames, worst_off])
	if label.ends_with("threshold jitter"):
		check(flips == 0, "%s: zoom jitter at the fit threshold changes no bank (%d changes, routes changed in %d frames)" % [label, flips, changed])

func run_stress() -> void:
	var graph = host.agent_api.graph
	for i in 5:
		host.create_terminal_window(host.pane_focus, "h" if i % 2 == 0 else "v")
		await create_timer(0.6).timeout
	if not await until(func(): return graph.nodes.size() >= 6, 20.0):
		check(false, "Six graph nodes (%d)" % graph.nodes.size())
		quit(1)
		return
	var keys: Array = graph.nodes.keys()
	keys.sort()
	keys = keys.slice(0, 6)
	print("STRESS_NODES ", keys)
	for key in keys:
		var outputs: Array = []
		var inputs: Array = []
		for i in 4:
			outputs.append({"id": "out%d" % i, "color": ["#8ab4f8", "#f28b82", "#fdd663", "#81c995"][i], "name": "out %d" % i})
			inputs.append({"id": "in%d" % i, "color": "#89ddbd", "name": "in %d" % i})
		graph.nodes[key]["manifest"] = {"inputs": inputs, "outputs": outputs}
	# Nine edges that share targets, cross and run back: a crowded lane.
	var pairs := [[0, 3, 0, 0], [1, 3, 0, 1], [2, 3, 0, 2], [4, 3, 1, 3], [5, 0, 0, 0], [5, 1, 1, 0], [3, 0, 2, 1], [4, 1, 2, 1], [2, 5, 3, 2]]
	var queued := 0
	for n in pairs.size():
		var pair: Array = pairs[n]
		var edge := {"from": keys[pair[0]], "from_port": "out%d" % pair[2], "to": keys[pair[1]], "to_port": "in%d" % pair[3], "revision": 1}
		var key: String = preload("res://scenes/GraphPorts.gd").edge_key(edge)
		graph.edges[key] = edge
		if n % 2 == 0:
			graph.queues[key] = [{"source": edge.from, "target": edge.to, "source_port": edge.from_port, "target_port": edge.to_port, "edge_revision": 1,
				"event_id": "stress-%d" % n, "status": "queued", "progress": {"status": "pending"} if n % 4 == 0 else {}}]
			queued += 1
	view.show_overview()
	view._projection_changed()
	graph.changed.emit()
	if not check_valid(await until(func(): return links.waiting.size() >= queued and links.sheet_links.size() >= pairs.size(), 10.0), "Stress graph: %d links, %d queued markers" % [links.sheet_links.size(), links.waiting.size()]):
		quit(1)
		return
	for path in ["flat-2d", "flat-3d"]:
		if path != "flat-2d":
			check(host.switch_world(path), "Open " + path)
			await create_timer(1.5).timeout
			view.show_overview()
		await create_timer(1.0).timeout
		var center: Vector2 = view.size * 0.5
		await stress_trace(path + " idle", func(_i): pass, 40)
		# Out, then in, across the compact thresholds.
		await stress_trace(path + " zoom out in", func(i: int):
			view.zoom_workspace(0.985 if i < 80 else 1.0 / 0.985, center))
		# Find where some bank compacts or spreads, then jitter there.
		var before: int = links.compact_nodes.size()
		for i in 300:
			if links.compact_nodes.size() != before: break
			view.zoom_workspace(0.995 if before == 0 else 1.005, center)
			await process_frame
		print("STRESS_THRESHOLD %s compact %d -> %d at zoom %.3f" % [path, before, links.compact_nodes.size(), view.navigation_zoom])
		await stress_trace(path + " threshold jitter", func(i: int):
			view.zoom_workspace(1.012 if i % 2 == 0 else 1.0 / 1.012, center))
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)
