extends "res://tests/session_effects_smoke.gd"
## Real session transitions with a populated graph, profiled per frame. Run
## through tests/godot/test_session_effects.py --case graph-profile (a private
## server with alpha/beta sessions). Each session gets PANES floating terminal
## windows connected by real graph.connect edits; then alpha -> beta -> alpha
## switches run in Flat 2D and Flat 3D with both flight effects, unstepped
## (the app's own clock), while every frame records process time, the root
## viewport's measured render CPU/GPU time, transition captures and their
## pixels, and how many retained graph captures re-render that frame.
## GRAFFITTY_PROFILE_MOBILE=1 applies the Android/iOS capture and raster
## budgets (as tests/graph_transition_bench.gd --mobile-budget). Timings are
## this desktop's, not a device's: they rank costs, they do not pass a device.
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const PANES := 6
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var results: Array = []

func settled(host: Node) -> bool:
	return not host.session_switch_in_progress and host.world.tab_fx_t < 0.0 and not host.world.tab_fx_preparing and host.active_terminal() != null

func terminal_keys(host: Node) -> Array:
	return Layout.keys(host.workspace_layout.tab(host.workspace_layout.active).tree).filter(func(key): return host.is_terminal_pane(key))

## PANES floating windows in a grid, with a chain and a fan-in of real edges.
func populate(host: Node, name: String) -> int:
	await client.connection.request_action("session_switch", {"name": name})
	if not await until(func(): return settled(host), 20.0):
		check(false, "Profile: %s settles" % name)
		return 0
	while terminal_keys(host).size() < PANES:
		var before := terminal_keys(host).size()
		host.create_terminal_window(host.pane_focus)
		if not await until(func(): return terminal_keys(host).size() > before, 10.0): break
	var keys := terminal_keys(host)
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	group.tree["tiling"] = false
	for i in keys.size():
		var item := Layout.find(group.tree, keys[i])
		item["rect"] = Rect2(80 + (i % 3) * 520, 80 + int(i / 3) * 420, 460, 340)
		item["stashed"] = false
		item["graph_floating"] = true
	host.workspace_view.refresh()
	host.session_backend.commit_workspace(host)
	await create_timer(.5).timeout
	var graph: Node = host.agent_api.graph
	# Plain shells advertise no graph ports: each terminal runs a real filter
	# node through the fixture shell until its manifest reaches the graph.
	var command := '"$GRAFFITTY_BIN"'
	match OS.get_environment("GRAFFITTY_PROFILE_SHELL"):
		"cmd": command = '"%GRAFFITTY_BIN%"'
		"pwsh", "powershell": command = '& "$env:GRAFFITTY_BIN"'
	var advertised := func(key: String) -> bool:
		return graph.nodes.has(key) and not (graph.nodes[key].get("manifest", {}) as Dictionary).get("outputs", []).is_empty()
	for attempt in 6:
		for key in keys:
			if not advertised.call(key):
				client.connection.send_input(PaneAddress.id(key), (command + " node filter --headless --condition true" + char(13)).to_utf8_buffer())
		if await until(func(): return keys.all(advertised), 5.0): break
	if not check_valid(keys.all(advertised), "Profile: %s terminals advertise filter ports (%d of %d)" % [name, keys.filter(advertised).size(), keys.size()]): return 0
	for i in range(1, keys.size()):
		for target in ([keys[i - 1], keys[0]] if i >= 2 else [keys[i - 1]]):
			var result: Dictionary = graph.connect_nodes({"from": keys[i], "to": target, "from_port": "matched", "to_port": "in", "send": true})
			if result.has("error"): print("Profile: connect %s -> %s: %s" % [keys[i], target, result.error])
	if not await until(func(): return graph.edges.size() >= 2 * keys.size() - 3, 15.0):
		check(false, "Profile: %s graph edges arrive (%d)" % [name, graph.edges.size()])
	var view: Control = host.workspace_view
	view.overview = true
	view.navigation_zoom = .55
	view.navigation_center = Vector2(860, 520)
	view._apply_navigation()
	view.save_navigation()
	await create_timer(.6).timeout
	print("Profile: %s has %d terminals and %d edges" % [name, keys.size(), graph.edges.size()])
	return graph.edges.size()

## Retained graph captures in flight: [pending count, pending pixels, captures].
static func graph_rerenders(world: Node) -> Array:
	var count := 0
	var pixels := 0
	var all: Array = []
	var layers: Array = world.tab_fx_out + world.tab_fx_in if "tab_fx_out" in world else []
	for layer in layers:
		if not is_instance_valid(layer) or not layer.has_meta("graph_layer"): continue
		for reference in layer._raster_targets:
			var capture: SubViewport = reference.get_ref()
			if not is_instance_valid(capture): continue
			all.append(capture)
			if capture.render_target_update_mode == SubViewport.UPDATE_ONCE:
				count += 1
				pixels += capture.size.x * capture.size.y
	return [count, pixels, all]

## Transition capture viewports alive now, and their pixels.
func captures(node: Node) -> Array:
	var count := 0
	var pixels := 0
	for viewport in node.find_children("*", "SubViewport", true, false):
		if viewport.get_script() == preload("res://scenes/RetainedViewport.gd"):
			count += 1
			pixels += viewport.size.x * viewport.size.y
	return [count, pixels]

static func percentile(samples: Array, fraction: float) -> float:
	if samples.is_empty(): return 0.0
	var sorted := samples.duplicate()
	sorted.sort()
	return float(sorted[clampi(int(ceil(fraction * sorted.size())) - 1, 0, sorted.size() - 1)])

func profile_switch(host: Node, label: String, incoming: String) -> Dictionary:
	var world: Node = host.world
	var frames: Array = []
	var sample := {"rerenders": [0, 0, []], "viewports": []}
	# Every SubViewport's own GPU time (the root timer excludes them): turn
	# measurement on before each draw, read it after.
	var pre_draw := func():
		sample.rerenders = graph_rerenders(world)
		sample.viewports = root.find_children("*", "SubViewport", true, false)
		for viewport in sample.viewports: RenderingServer.viewport_set_measure_render_time(viewport.get_viewport_rid(), true)
	RenderingServer.frame_pre_draw.connect(pre_draw)
	var rid := root.get_viewport_rid()
	RenderingServer.viewport_set_measure_render_time(rid, true)
	const FrameProfile := preload("res://graffitty/frame_profile.gd")
	# Idle baseline: the same workload with no transition, frames requested.
	FrameProfile.take()
	var idle: Array = []
	for i in 30:
		preload("res://scenes/RenderUpdates.gd").before_draw(func(): pass)
		await RenderingServer.frame_post_draw
		FrameProfile.frame()
		idle.append(Performance.get_monitor(Performance.TIME_PROCESS) * 1000.0)
	print("IDLE-PROFILE %s p50=%.1fms %s" % [label, percentile(idle, .5), FrameProfile.take()])
	var started := Time.get_ticks_msec()
	client.connection.request_action("session_switch", {"name": incoming})
	var seen_flight := false
	var last_frame := Time.get_ticks_usec()
	while Time.get_ticks_msec() - started < 15000:
		await RenderingServer.frame_post_draw
		var now := Time.get_ticks_usec()
		var wall_frame_ms := (now - last_frame) / 1000.0
		last_frame = now
		FrameProfile.frame()
		# The spike frame's own accounting, apart from the rest of the flight.
		if wall_frame_ms > 150.0:
			print("SPIKE-PROFILE %s frame %d wall %.0f ms: %s" % [label, frames.size(), wall_frame_ms, FrameProfile.take()])
		var flying: bool = world.tab_fx_t >= 0.0 or world.tab_fx_preparing
		seen_flight = seen_flight or flying
		var alive := captures(root)
		# Did each graph capture actually render this frame (its own GPU time),
		# and what reveal value is it showing?
		var graph_gpu := 0.0
		var graph_drawn := 0
		var reveal := -1.0
		for capture in sample.rerenders[2]:
			if not is_instance_valid(capture): continue
			var gpu := RenderingServer.viewport_get_measured_render_time_gpu(capture.get_viewport_rid())
			graph_gpu += gpu
			if gpu > 0.0: graph_drawn += 1
		for layer in (world.tab_fx_out + world.tab_fx_in if "tab_fx_out" in world else []):
			if is_instance_valid(layer) and layer.has_meta("wire_capture"): reveal = maxf(reveal, layer.get_meta("wire_capture")._connected)
		var subviewport_gpu := 0.0
		var subviewport_cpu := 0.0
		var rendered := 0
		for viewport in sample.viewports:
			if not is_instance_valid(viewport): continue
			var gpu := RenderingServer.viewport_get_measured_render_time_gpu(viewport.get_viewport_rid())
			subviewport_gpu += gpu
			subviewport_cpu += RenderingServer.viewport_get_measured_render_time_cpu(viewport.get_viewport_rid())
			if gpu > 0.0: rendered += 1
		if flying and frames.filter(func(f): return f.flying).size() == 12:
			root.get_texture().get_image().save_png(evidence.path_join(label.replace(" ", "_").replace(">", "") + "-midflight.png"))
		frames.append({"graph_capture_gpu_ms": graph_gpu, "graph_captures_drawn": graph_drawn, "graph_reveal": reveal, "subviewport_gpu_ms": subviewport_gpu, "subviewport_cpu_ms": subviewport_cpu, "subviewports_rendered": rendered, "wall_ms": wall_frame_ms, "max_fps": Engine.max_fps, "process_ms": Performance.get_monitor(Performance.TIME_PROCESS) * 1000.0,
			"render_cpu_ms": RenderingServer.viewport_get_measured_render_time_cpu(rid) + RenderingServer.get_frame_setup_time_cpu(),
			"render_gpu_ms": RenderingServer.viewport_get_measured_render_time_gpu(rid),
			"flying": flying, "captures": alive[0], "capture_mpx": alive[1] / 1e6,
			"graph_rerenders": sample.rerenders[0], "graph_rerender_mpx": sample.rerenders[1] / 1e6,
			"objects": Performance.get_monitor(Performance.RENDER_TOTAL_OBJECTS_IN_FRAME)})
		if seen_flight and settled(host): break
	var wall_ms := Time.get_ticks_msec() - started
	RenderingServer.frame_pre_draw.disconnect(pre_draw)
	print("FRAME-PROFILE %s %s" % [label, FrameProfile.take()])
	# The settled sheet, for clipped panes.
	await RenderingServer.frame_post_draw
	root.get_texture().get_image().save_png(evidence.path_join(label.replace(" ", "_").replace(">", "") + "-landed.png"))
	var flight: Array = frames.filter(func(f): return f.flying)
	var summary := {"label": label, "frames": flight.size(), "total_frames": frames.size(), "wall_ms": wall_ms,
		"idle_process_p50": percentile(idle, .5),
		"graph_drawn_frames": flight.filter(func(f): return f.graph_captures_drawn > 0).size(),
		"graph_capture_gpu_total_ms": flight.reduce(func(sum, f): return sum + f.graph_capture_gpu_ms, 0.0),
		"graph_reveal_changes": range(1, flight.size()).filter(func(i): return flight[i].graph_reveal != flight[i - 1].graph_reveal).size(),
		"subviewport_gpu_p50": percentile(flight.map(func(f): return f.subviewport_gpu_ms), .5),
		"subviewport_gpu_p95": percentile(flight.map(func(f): return f.subviewport_gpu_ms), .95),
		"subviewport_cpu_p50": percentile(flight.map(func(f): return f.subviewport_cpu_ms), .5),
		"subviewports_rendered_p50": percentile(flight.map(func(f): return f.subviewports_rendered), .5),
		"frame_wall_p50": percentile(flight.map(func(f): return f.wall_ms), .5),
		"frame_wall_p95": percentile(flight.map(func(f): return f.wall_ms), .95),
		"frame_wall_max": flight.map(func(f): return f.wall_ms).max() if not flight.is_empty() else 0.0,
		"max_fps_seen": flight.map(func(f): return f.max_fps).max() if not flight.is_empty() else -1,
		"process_p50": percentile(flight.map(func(f): return f.process_ms), .5),
		"process_p95": percentile(flight.map(func(f): return f.process_ms), .95),
		# The capture build lands in one frame: its spike, and where it was.
		"process_max": frames.map(func(f): return f.process_ms).max() if not frames.is_empty() else 0.0,
		"process_max_frame": frames.find(frames.reduce(func(a, f): return f if a == null or f.process_ms > a.process_ms else a, null)),
		"render_cpu_max": frames.map(func(f): return f.render_cpu_ms).max() if not frames.is_empty() else 0.0,
		"render_cpu_p95": percentile(flight.map(func(f): return f.render_cpu_ms), .95),
		"render_gpu_p95": percentile(flight.map(func(f): return f.render_gpu_ms), .95),
		"captures_max": flight.map(func(f): return f.captures).max() if not flight.is_empty() else 0,
		"capture_mpx_max": flight.map(func(f): return f.capture_mpx).max() if not flight.is_empty() else 0.0,
		"graph_rerender_frames": flight.filter(func(f): return f.graph_rerenders > 0).size(),
		"graph_rerender_mpx_total": flight.reduce(func(sum, f): return sum + f.graph_rerender_mpx, 0.0)}
	print("PROFILE %s" % JSON.stringify(summary))
	results.append({"summary": summary, "frames": frames})
	return summary

## Median process time of 40 idle frames (each requested), with the frame
## profiler's per-callback accounting for them.
func idle_cost(label: String) -> float:
	const FrameProfile := preload("res://graffitty/frame_profile.gd")
	FrameProfile.take()
	var samples: Array = []
	for i in 40:
		preload("res://scenes/RenderUpdates.gd").before_draw(func(): pass)
		await RenderingServer.frame_post_draw
		FrameProfile.frame()
		samples.append(Performance.get_monitor(Performance.TIME_PROCESS) * 1000.0)
	var median := percentile(samples, .5)
	print("ABLATION %s: idle process p50 %.1f ms, nodes %d; %s" % [label, median, Performance.get_monitor(Performance.OBJECT_NODE_COUNT), FrameProfile.take()])
	return median

## Process cost per subtree at idle: each subtree's processing is turned off
## in turn (diagnostic only, at the end of a run) and the idle cost measured.
func subtree_costs(host: Node) -> void:
	var candidates: Array = []
	for child in root.get_children(): candidates.append(child)
	for child in client.get_children(): candidates.append(child)
	for child in host.get_children(): candidates.append(child)
	var baseline := await idle_cost("subtree baseline")
	for node in candidates:
		if not is_instance_valid(node) or node == client: continue
		var before: int = node.process_mode
		node.process_mode = Node.PROCESS_MODE_DISABLED
		var cost := await idle_cost("without %s (%s, %d nodes)" % [node.get_path(), node.get_class(), node.get_child_count(true)])
		node.process_mode = before
		print("SUBTREE %s saves %.1f ms of %.1f" % [node.get_path(), baseline - cost, baseline])

## Which part of the workload costs the idle frame: measured, not assumed.
func ablate(host: Node) -> void:
	await subtree_costs(host)
	var view: Control = host.workspace_view
	var graph: Node = host.agent_api.graph
	await idle_cost("full workload (6 terminals, filter nodes, edges, overview)")
	view.agent_links.visible = false
	view.chromium_links.visible = false
	await idle_cost("graph overlay hidden")
	view.agent_links.visible = true
	view.chromium_links.visible = true
	var edges: Array = graph.edges.values().duplicate()
	for edge in edges: graph.disconnect_nodes(edge.from, edge.to, str(edge.get("from_port", "")), str(edge.get("to_port", "")))
	await until(func(): return graph.edges.is_empty(), 10.0)
	await create_timer(.5).timeout
	await idle_cost("no edges (nodes still advertise ports)")
	for edge in edges: graph.connect_nodes({"from": edge.from, "to": edge.to, "from_port": edge.get("from_port", ""), "to_port": edge.get("to_port", ""), "send": true})
	await until(func(): return graph.edges.size() >= edges.size(), 10.0)
	view.show_main()
	await create_timer(.5).timeout
	await idle_cost("edges restored, Main View (not overview)")
	view.overview = true
	view.navigation_zoom = .55
	view.navigation_center = Vector2(860, 520)
	view._apply_navigation()
	await create_timer(.5).timeout

## The capture build a switch does in its first frame, timed piece by piece
## on the settled workspace (median of 5): the graph's wire, Chromium-link and
## socket copies, then the whole build for the current world. Built pieces
## are freed; nothing is shown.
func build_breakdown(host: Node, label: String) -> Dictionary:
	var world: Node = host.world
	var view: Control = host.workspace_view
	var times := {"wires_still_copy": [], "chromium_links_still_copy": [], "draw_sockets": [], "whole_build": []}
	for round in 5:
		var started := Time.get_ticks_usec()
		var wires: Node2D = view.agent_links.wire_layer.still_copy(false, true)
		times.wires_still_copy.append((Time.get_ticks_usec() - started) / 1000.0)
		started = Time.get_ticks_usec()
		var owners: Node2D = view.chromium_links.wire_layer.still_copy()
		times.chromium_links_still_copy.append((Time.get_ticks_usec() - started) / 1000.0)
		started = Time.get_ticks_usec()
		var sockets: Node2D = view.agent_links.wire_layer.get_script().new()
		sockets.frozen = true
		sockets.unproject = view.agent_links.wire_layer.unproject
		view.agent_links.draw_sockets(sockets)
		times.draw_sockets.append((Time.get_ticks_usec() - started) / 1000.0)
		var commands: int = wires.commands.size()
		for node in [wires, owners, sockets]: node.free()
		started = Time.get_ticks_usec()
		var built: Array = []
		if "_foreground_canvas_2d" in world:
			var layer: Node2D = preload("res://scenes/TabTransition2D.gd").new()
			world._foreground_canvas_2d.add_child(layer)
			layer.build(world)
			built.append(layer)
		else:
			var origin: Vector3 = world._effect_surface_frame(Vector2.ZERO).origin
			built.append_array(world._workspace_transition_layers(origin, world.uv_du, world.uv_dv))
			var shown: Array = world._shown_panes()
			for i in shown.size(): built.append_array(world._window_layers(shown[i], origin, world.uv_du, world.uv_dv, {}, i))
		times.whole_build.append((Time.get_ticks_usec() - started) / 1000.0)
		for node in built:
			if is_instance_valid(node): node.queue_free()
		await create_timer(.3).timeout
		if round == 0: print("BUILD %s: %d wire commands" % [label, commands])
	var result := {}
	for key in times: result[key] = percentile(times[key], .5)
	print("BUILD %s %s" % [label, JSON.stringify(result)])
	return result

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1":
		quit(2)
		return
	if OS.get_environment("GRAFFITTY_PROFILE_MOBILE") == "1":
		ProjectSettings.set_setting("_custom_features", "android")
	Engine.max_fps = 0
	root.size = Vector2i(1200, 800)
	client = preload("res://scenes/SharedWorkspace.gd").new()
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session", "--plugin=flat-2d"])
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "Fixture attaches")
		quit(1)
		return
	var host: Node = client.host
	# The app caps an unfocused window at inactive_max_fps (30) and re-applies
	# it on focus and world-awake changes; a test window behind other windows
	# is unfocused. Lift both caps so frame times measure work, not the cap.
	host.application.max_fps = 0
	host.application.inactive_max_fps = 0
	host.application.update_frame_limit()
	host.set_session_transition_effect("none")
	await idle_cost("base: one terminal, no graph")
	var beta_edges := await populate(host, "beta")
	var alpha_edges := await populate(host, "alpha")
	if not check_valid(beta_edges >= 2 * PANES - 3 and alpha_edges >= 2 * PANES - 3, "Profile: both sessions have their graph (%d, %d edges)" % [alpha_edges, beta_edges]):
		quit(1)
		return
	if OS.get_environment("GRAFFITTY_PROFILE_BUILD") == "1":
		for path in ["flat-2d", "flat-3d"]:
			check(host.switch_world(path), "Open " + path)
			await create_timer(1.0).timeout
			await build_breakdown(host, path + " with graph")
			host.workspace_view.agent_links.visible = false
		quit(0 if failures.is_empty() else 1)
		return
	if OS.get_environment("GRAFFITTY_PROFILE_ABLATE") == "1":
		await ablate(host)
		FileAccess.open(evidence.path_join("graph-profile.json"), FileAccess.WRITE).store_string(JSON.stringify(results, "	"))
		client.queue_free()
		await process_frame
		quit(0 if failures.is_empty() else 1)
		return
	for path in ["flat-2d", "flat-3d"]:
		check(host.switch_world(path), "Open " + path)
		await create_timer(.8).timeout
		for effect in ["fly_away_and_in", "fly_away"]:
			host.set_session_transition_effect(effect)
			for incoming in ["beta", "alpha"]:
				var summary := await profile_switch(host, "%s %s -> %s" % [path, effect, incoming], incoming)
				check(summary.frames > 5, summary.label + ": the flight is profiled (%d frames)" % summary.frames)
				await create_timer(.6).timeout
	FileAccess.open(evidence.path_join("graph-profile.json"), FileAccess.WRITE).store_string(JSON.stringify(results, "\t"))
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)

func check_valid(ok: bool, message: String) -> bool:
	check(ok, message)
	return ok
