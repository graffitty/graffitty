extends SceneTree
## Isolated A/B benchmark: progressive wire reveal/retraction vs full static
## geometry across identical wire counts and transition cycles.
##
## Run (headless CPU + cache invariants):
##   godot --headless --path frontends/godot/project --script res://tests/graph_reveal_bench.gd
## Run (with display for GPU + frame timing + pixel readback):
##   godot --path frontends/godot/project --script res://tests/graph_reveal_bench.gd
## Optional args after `--`: --wires=30,100,300 --transitions=6 --frames=30

const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Graph := preload("res://scenes/AgentGraph.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")
const Transition := preload("res://scenes/TabTransition2D.gd")
const WireLayer := preload("res://scenes/GraphWireLayer.gd")

var failures := 0
var wire_counts: Array[int] = [30, 100, 300]
var transition_cycles := 6
var frames_per_phase := 30


func _initialize() -> void:
	preload("../../../../tests/llm-e2e/replay/background.gd").install(self)
	_parse_args()
	run.call_deferred()


func _parse_args() -> void:
	for arg in OS.get_cmdline_user_args():
		if arg.begins_with("--wires="):
			var parsed: Array[int] = []
			for part in arg.substr(8).split(",", false):
				var v := int(part)
				if v > 0:
					parsed.append(v)
			if not parsed.is_empty():
				wire_counts = parsed
		elif arg.begins_with("--transitions="):
			transition_cycles = maxi(1, int(arg.substr(14)))
		elif arg.begins_with("--frames="):
			frames_per_phase = maxi(4, int(arg.substr(9)))


func check(ok: bool, label: String) -> void:
	if not ok:
		print("FAIL ", label)
		failures += 1


func _build_graph(wire_count: int) -> Dictionary:
	var graph := Graph.new()
	root.add_child(graph)
	graph.set_process(false)
	var canvas := Control.new()
	canvas.size = Vector2(1280, 720)
	root.add_child(canvas)

	# Enough nodes so every wire has distinct (from, to) pairs across a grid.
	var node_count := maxi(8, ceili((1.0 + sqrt(1.0 + 4.0 * wire_count)) * 0.5) + 1)
	var cols := maxi(4, ceili(sqrt(float(node_count))))
	var rects := {}
	for i in node_count:
		var key := PaneAddress.key(i)
		graph.nodes[key] = {
			"provider": "adapter",
			"manifest": {
				"inputs": [{"id": "in", "name": "In", "color": "#8ecaff"}],
				"outputs": [{
					"id": "out",
					"name": "Out",
					"color": "#89ddbd" if (i % 2) == 0 else "#c6a0f6",
					"mode": "send",
					"line_style": ["solid", "dashed", "solid"][i % 3],
				}],
			},
		}
		rects[key] = Rect2(40 + (i % cols) * 190, 40 + (i / cols) * 130, 120, 80)

	var added := 0
	var step := 1
	while added < wire_count and step < node_count:
		for i in node_count:
			if added >= wire_count:
				break
			var dst := (i + step) % node_count
			if dst == i:
				continue
			var from_key := PaneAddress.key(i)
			var to_key := PaneAddress.key(dst)
			var edge_key := "%s/out>%s/in" % [from_key, to_key]
			graph.edges[edge_key] = {
				"key": edge_key,
				"from": from_key,
				"to": to_key,
				"from_port": "out",
				"to_port": "in",
				"send": true,
				"revision": 1,
				"muted": (added % 7) == 0,
			}
			added += 1
		step += 1

	var overlay := Overlay.new()
	overlay.size = Vector2(1280, 720)
	canvas.add_child(overlay)
	overlay.graph = graph
	overlay.sync(rects, graph.edges.values(), func(p: Vector2) -> Vector2: return p, true)
	# Seed queued indicators on the first two edges to benchmark queue clipping too.
	var keys: Array = graph.edges.keys()
	if keys.size() >= 2:
		var e0: Dictionary = graph.edges[keys[0]]
		var e1: Dictionary = graph.edges[keys[1]]
		overlay.waiting = {
			"bench_out": {"source": e0.from, "target": e0.to, "key": keys[0], "revision": e0.get("revision", 1), "received": false},
			"bench_in": {"source": e1.from, "target": e1.to, "key": keys[1], "revision": e1.get("revision", 1), "received": true},
		}
	return {"graph": graph, "canvas": canvas, "overlay": overlay, "edges": added}


func _make_transition_fixture(overlay: Control, reveal_enabled: bool) -> Dictionary:
	var capture_started := Time.get_ticks_usec()
	var wires: Node2D = overlay.wire_layer.still_copy(false, true)
	var capture_us := Time.get_ticks_usec() - capture_started
	var batch: Node2D = wires._batches.get("snapshot")
	var instances := 0
	if batch != null:
		for cmd in batch.commands:
			instances += cmd[1][0].instance_count
	var transition := Transition.new()
	root.add_child(transition)
	var group := transition.ui_group(Vector2(640, 360), Vector2(1280, 720))
	# Both A and B use the exact same wire snapshot, batch, and alpha fade curve;
	# only B enables progressive connected reveal/retraction (`graph_layer = "wires"`).
	group.set_meta("graph_layer", "wires" if reveal_enabled else "static_wires")
	wires.position = -group.position
	group.add_child(wires)
	return {
		"transition": transition,
		"group": group,
		"wires": wires,
		"capture_us": capture_us,
		"batch": batch,
		"instances": instances,
		"commands": wires.commands.size(),
		"thresholds": wires._marker_thresholds.size(),
	}


func _run_mode(overlay: Control, reveal_enabled: bool, with_display: bool) -> Dictionary:
	var route_builds_before: int = overlay.tools.route_builds
	var geom_rebuilds_before: int = overlay.geometry_rebuilds
	var capture_total_us := 0
	var cpu_update_us := 0
	var total_frames := 0
	var batch_changes := 0
	var redraw_requests := 0
	var draw_calls := 0
	var threshold_rebuilds := 0
	var stroke_instances := 0
	var marker_commands := 0
	var unique_thresholds := 0
	var wall_started := Time.get_ticks_usec()

	for _cycle in transition_cycles:
		# 1) Departure: progress 0.0 -> 1.0 (input-to-output retreat in reveal mode).
		var dep := _make_transition_fixture(overlay, reveal_enabled)
		capture_total_us += dep.capture_us
		stroke_instances = dep.instances
		marker_commands = dep.commands
		unique_thresholds = dep.thresholds
		var dep_t: Node2D = dep.transition
		var dep_w: Node2D = dep.wires
		var dep_batch = dep.batch
		var dep_rebuilds_before: int = dep_w._threshold_rebuilds
		for f in frames_per_phase:
			var p := float(f) / float(frames_per_phase - 1)
			var t0 := Time.get_ticks_usec()
			dep_t.set_progress(p)
			cpu_update_us += Time.get_ticks_usec() - t0
			total_frames += 1
			if dep_w._batches.get("snapshot") != dep_batch:
				batch_changes += 1
			if with_display:
				await RenderingServer.frame_post_draw
		threshold_rebuilds += dep_w._threshold_rebuilds - dep_rebuilds_before
		redraw_requests += dep_w.marker_redraw_requests
		draw_calls += dep_w.draw_count
		dep_t.queue_free()

		# 2) Arrival: progress 1.0 -> 0.0 (output-to-input draw in reveal mode),
		#    followed by an interrupted arrival reversal (`retire` -> `advance_retirement`).
		var arr := _make_transition_fixture(overlay, reveal_enabled)
		capture_total_us += arr.capture_us
		var arr_t: Node2D = arr.transition
		arr_t.arriving = true
		var arr_w: Node2D = arr.wires
		var arr_batch = arr.batch
		var arr_rebuilds_before: int = arr_w._threshold_rebuilds
		for f in frames_per_phase:
			var p := 1.0 - float(f) / float(frames_per_phase - 1)
			var t0 := Time.get_ticks_usec()
			arr_t.set_progress(p)
			cpu_update_us += Time.get_ticks_usec() - t0
			total_frames += 1
			if arr_w._batches.get("snapshot") != arr_batch:
				batch_changes += 1
			if with_display:
				await RenderingServer.frame_post_draw

		# 3) Interrupted arrival mid-fade (progress 0.15 -> retire back to 0.0).
		arr_t.set_progress(0.15)
		arr_t.retire()
		var retire_steps := maxi(10, frames_per_phase / 2)
		var dt := 0.5 / float(retire_steps)
		for _f in retire_steps:
			var t0 := Time.get_ticks_usec()
			arr_t.advance_retirement(dt)
			cpu_update_us += Time.get_ticks_usec() - t0
			total_frames += 1
			if arr_w._batches.get("snapshot") != arr_batch:
				batch_changes += 1
			if with_display:
				await RenderingServer.frame_post_draw
		threshold_rebuilds += arr_w._threshold_rebuilds - arr_rebuilds_before
		redraw_requests += arr_w.marker_redraw_requests
		draw_calls += arr_w.draw_count
		arr_t.queue_free()
		await process_frame

	var wall_us := Time.get_ticks_usec() - wall_started
	return {
		"capture_us": capture_total_us,
		"cpu_us": cpu_update_us,
		"wall_us": wall_us,
		"frames": total_frames,
		"route_builds": overlay.tools.route_builds - route_builds_before,
		"geometry_rebuilds": overlay.geometry_rebuilds - geom_rebuilds_before,
		"batch_changes": batch_changes,
		"redraw_requests": redraw_requests,
		"draw_calls": draw_calls,
		"threshold_rebuilds": threshold_rebuilds,
		"instances": stroke_instances,
		"commands": marker_commands,
		"thresholds": unique_thresholds,
	}


func _verify_reveal_pixels() -> void:
	# Isolate one horizontal solid wire at y = 120 from x = 40 to x = 440 (length 400).
	var layer := WireLayer.new()
	layer.frozen = true
	root.add_child(layer)
	layer.begin_wires()
	layer.stroke(layer, PackedVector2Array([Vector2(40, 120), Vector2(440, 120)]), PackedVector2Array(), Color.RED, 3.0, "solid")
	layer.end_wires()
	var count_lit := func() -> int:
		var img := root.get_texture().get_image()
		var lit := 0
		for x in range(40, 441):
			if img.get_pixel(x, 120).r > 0.5:
				lit += 1
		return lit
	layer.set_connected(1.0)
	await RenderingServer.frame_post_draw
	await RenderingServer.frame_post_draw
	var full_lit: int = count_lit.call()
	layer.set_connected(0.5)
	await RenderingServer.frame_post_draw
	await RenderingServer.frame_post_draw
	var half_lit: int = count_lit.call()
	var img_half := root.get_texture().get_image()
	var left_lit := img_half.get_pixel(120, 120).r > 0.5
	var right_dark := img_half.get_pixel(360, 120).r < 0.1
	layer.set_connected(0.0)
	await RenderingServer.frame_post_draw
	await RenderingServer.frame_post_draw
	var zero_lit: int = count_lit.call()
	print("PIXEL_CHECK full=%d half=%d zero=%d output_side_lit=%s input_side_clipped=%s" % [
		full_lit, half_lit, zero_lit, left_lit, right_dark])
	check(full_lit > 380, "Full connected draws entire 400px wire (%d)" % full_lit)
	check(half_lit > 170 and half_lit < 230 and left_lit and right_dark,
		"Half connected retains output half only (%d)" % half_lit)
	check(zero_lit == 0, "Zero connected discards entire wire (%d)" % zero_lit)
	layer.queue_free()
	await process_frame


func run() -> void:
	var with_display := DisplayServer.get_name() != "headless"
	if with_display:
		root.size = Vector2i(1280, 720)
		root.content_scale_size = Vector2i(1280, 720)
		RenderingServer.set_default_clear_color(Color.BLACK)
		await _verify_reveal_pixels()
	print("MODE display=%s transitions=%d frames_per_phase=%d" % [with_display, transition_cycles, frames_per_phase])
	for n in wire_counts:
		var env := _build_graph(n)
		for _i in 2:
			await process_frame
		var overlay: Control = env.overlay
		check(overlay.sheet_links.size() == n, "Graph built %d retained routes (got %d)" % [n, overlay.sheet_links.size()])

		# Warmup one snapshot so shader compilation does not skew A vs B.
		var warm := _make_transition_fixture(overlay, true)
		warm.transition.set_progress(0.15)
		if with_display:
			await RenderingServer.frame_post_draw
		warm.transition.queue_free()
		await process_frame

		var static_res := await _run_mode(overlay, false, with_display)
		var reveal_res := await _run_mode(overlay, true, with_display)

		var static_per_frame := float(static_res.cpu_us) / maxf(1.0, float(static_res.frames))
		var reveal_per_frame := float(reveal_res.cpu_us) / maxf(1.0, float(reveal_res.frames))
		var delta_per_frame := reveal_per_frame - static_per_frame
		var ratio := reveal_per_frame / maxf(0.001, static_per_frame)

		print("AB_BENCH wires=%d instances=%d cmds=%d thresholds=%d frames=%d static_cpu_us=%d (%.2f us/f) reveal_cpu_us=%d (%.2f us/f) delta=%.2f us/f ratio=%.2fx static_wall_ms=%.2f reveal_wall_ms=%.2f reveal_redraws=%d/%d threshold_rebuilds=%d route_rebuilds=%d geom_rebuilds=%d batch_rebuilds=%d" % [
			n,
			reveal_res.instances,
			reveal_res.commands,
			reveal_res.thresholds,
			reveal_res.frames,
			static_res.cpu_us,
			static_per_frame,
			reveal_res.cpu_us,
			reveal_per_frame,
			delta_per_frame,
			ratio,
			static_res.wall_us / 1000.0,
			reveal_res.wall_us / 1000.0,
			reveal_res.redraw_requests,
			reveal_res.frames,
			reveal_res.threshold_rebuilds,
			reveal_res.route_builds,
			reveal_res.geometry_rebuilds,
			reveal_res.batch_changes,
		])

		# Hard workload & efficiency invariants: real nonzero routes/strokes/markers,
		# zero per-frame reroute/rebuild/sorting, retained GPU batch, sparse marker redraws.
		check(reveal_res.instances >= n and static_res.instances >= n,
			"Snapshot packed real GPU stroke instances (%d for %d wires)" % [reveal_res.instances, n])
		check(reveal_res.commands > 0 and static_res.commands > 0,
			"Snapshot recorded real marker/arrow/queue commands (%d for %d wires)" % [reveal_res.commands, n])
		check(reveal_res.thresholds >= 2,
			"Snapshot has distinct marker thresholds (%d for %d wires)" % [reveal_res.thresholds, n])
		check(reveal_res.redraw_requests > 0,
			"Reveal mode performed real nonzero marker threshold redraws (%d)" % reveal_res.redraw_requests)
		check(reveal_res.threshold_rebuilds == 0,
			"Zero per-frame threshold sorting during transitions (got %d)" % reveal_res.threshold_rebuilds)
		check(reveal_res.route_builds == 0 and static_res.route_builds == 0,
			"Zero route rebuilds during %d-wire transitions" % n)
		check(reveal_res.geometry_rebuilds == 0 and static_res.geometry_rebuilds == 0,
			"Zero geometry rebuilds during %d-wire transitions" % n)
		check(reveal_res.batch_changes == 0 and static_res.batch_changes == 0,
			"Retained GPU stroke batch survives every frame (%d wires)" % n)
		check(reveal_res.redraw_requests < reveal_res.frames / 3,
			"Threshold-cached marker redraws stay sparse (%d/%d frames for %d wires)" % [
				reveal_res.redraw_requests, reveal_res.frames, n])

		env.canvas.free()
		env.graph.free()
		await process_frame
	print("RESULT failures=%d" % failures)
	quit(1 if failures else 0)
