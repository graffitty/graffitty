extends SceneTree
## Session-transition capture cost and budget, without a server or GPU.
## Prints setup and per-frame timings (p50/p95) for 6 and 12 panes with 300 and
## 1000 frozen graph commands, and checks invariants, not machine speed: every
## panel keeps its capture and shows its whole logical rectangle (the budget
## lowers density, never crops), and captures stay within the pixel limit.
## Wire strokes need the native extension, so frozen marker and socket commands
## stand in for the graph's CPU replay. `--mobile-budget` uses Android/iOS limits.
const Transition := preload("res://scenes/TabTransition2D.gd")
const Retained := preload("res://scenes/RetainedViewport.gd")
const Budget := preload("res://scenes/EffectCaptureBudget.gd")
const Wires := preload("res://scenes/GraphWireLayer.gd")
var failures := 0

class Effects:
	func allows(_key: String) -> bool: return false

func _initialize() -> void:
	if "--mobile-budget" in OS.get_cmdline_user_args():
		ProjectSettings.set_setting("_custom_features", "android")
	# Frame times measure work, not the frame cap.
	Engine.max_fps = 0
	OS.low_processor_usage_mode = false
	run.call_deferred()

func check(ok: bool, message: String) -> void:
	print(("PASS " if ok else "FAIL ") + message)
	if not ok: failures += 1

static func percentile(samples: Array, fraction: float) -> float:
	var sorted := samples.duplicate()
	sorted.sort()
	return float(sorted[clampi(int(ceil(fraction * sorted.size())) - 1, 0, sorted.size() - 1)])

## One retained capture of `logical` size drawn at `density`, like _pane_panel.
func still(logical: Vector2, density: float) -> SubViewport:
	var viewport := Retained.new()
	viewport.disable_3d = true
	viewport.transparent_bg = true
	viewport.size_2d_override = Vector2i(logical.ceil())
	viewport.size_2d_override_stretch = true
	Budget.fit(viewport, Vector2i((logical * density).ceil()))
	viewport.render_target_update_mode = SubViewport.UPDATE_ONCE
	var drawing := ColorRect.new()
	drawing.size = logical
	viewport.add_child(drawing)
	root.add_child(viewport)
	return viewport

## A frozen graph copy as `still_copy` records it: `count` commands, each
## shown once the wires have connected past its fraction.
func frozen(count: int, canvas: Vector2, staged: bool) -> Node2D:
	var layer := Wires.new()
	layer.frozen = true
	for i in count:
		var a := Vector2(fmod(i * 37.0, canvas.x), fmod(i * 53.0, canvas.y))
		var points := PackedVector2Array([a, a + Vector2(40, 10), a + Vector2(80, 30), a + Vector2(120, 25)])
		if staged: layer.commands.append([&"draw_polyline", [points, Color.CYAN, 1.5, true], float(i % 16) / 16.0])
		else: layer.commands.append([&"draw_circle", [a, 4.0, Color.WHITE]])
	return layer

func run_case(panes: int, wires: int) -> void:
	var anchor := Node2D.new()
	root.add_child(anchor)
	var transition := Transition.new()
	anchor.add_child(transition)
	transition.effect_control = Effects.new()
	transition.depth_mode = true
	# A phone canvas at 2x: 12 panes on a 4x3 grid, each pane's backing and header,
	# plus the workspace's graph wires, sockets and one status strip per pane.
	var pane := Vector2(560, 380)
	var setup_started := Time.get_ticks_usec()
	for i in panes:
		var group := Node2D.new()
		group.position = Vector2(300 + (i % 4) * 600, 220 + (i / 4) * 420)
		transition.add_child(group)
		transition.pane_groups.append(group)
		for part in [pane, Vector2(pane.x, 28)]:
			var viewport := still(part, 2.0)
			transition.captures.append(viewport)
			transition.panel(viewport.get_texture(), Rect2(-part * 0.5, part), group)
		var strip := still(Vector2(200, 18), 2.0)
		transition.captures.append(strip)
		transition.panel(strip.get_texture(), Rect2(Vector2(-100, -9), Vector2(200, 18)), group)
	var graph: Node2D
	for layer in ["wires", "sockets"]:
		var canvas := Vector2(2400, 1300)
		var group := transition.ui_group(canvas * 0.5, canvas)
		group.set_meta("graph_layer", layer)
		var drawing := frozen(wires, canvas, layer == "wires")
		drawing.position = -group.position
		group.add_child(drawing)
		if layer == "wires": graph = drawing
	for group in transition.pane_groups + transition.ui_groups:
		group.set_meta("depth_origin", group.position)
		group.set_meta("depth_scale", group.scale)
	var setup := Time.get_ticks_usec() - setup_started
	var panels := transition.panels.size()
	check(transition.raster_items.size() == panels, "%d panes: every panel tracks its capture (%d)" % [panes, panels])
	# A departing depth flight: magnification grows every frame, crossing
	# quarter-density steps, so captures ask for larger rasters.
	var frames: Array = []
	var before := 0
	for viewport in transition.captures: before += viewport.size.x * viewport.size.y
	var draws: int = graph.draw_count
	await process_frame
	var updates: Array = []
	for frame in 120:
		# A whole frame: the transition update plus the redraws it queued.
		var started := Time.get_ticks_usec()
		transition.set_progress(frame / 119.0)
		updates.append(Time.get_ticks_usec() - started)
		await process_frame
		frames.append(Time.get_ticks_usec() - started)
	draws = graph.draw_count - draws
	var after := 0
	var whole := true
	var density := INF
	for item in transition.panels:
		var shown: Vector2 = item.scale * Vector2(item.texture.get_size())
		var viewport: SubViewport = item.get_meta("presentation_viewport").get_ref()
		var logical := Vector2(viewport.size_2d_override)
		# Stretch maps the whole logical drawing into the raster and the sprite
		# scales it back, so the panel always shows its full rectangle.
		if not shown.is_equal_approx(logical): whole = false
		density = minf(density, minf(viewport.size.x / logical.x, viewport.size.y / logical.y))
	for viewport in transition.captures: after += viewport.size.x * viewport.size.y
	print("BENCH panes=%d wires=%d panels=%d setup_us=%d update_p50_us=%d update_p95_us=%d frame_p50_us=%d frame_p95_us=%d frame_max_us=%d graph_redraws=%d pixels=%d->%d limit=%d min_density=%.2f" % [
		panes, wires, panels, setup, percentile(updates, 0.5), percentile(updates, 0.95), percentile(frames, 0.5), percentile(frames, 0.95), percentile(frames, 1.0), draws, before, after, Budget.limit(), density])
	check(whole, "%d panes, %d wires: every panel shows its whole rectangle" % [panes, wires])
	check(after <= Budget.limit(), "%d panes, %d wires: captures stay within the pixel limit" % [panes, wires])
	check(draws <= 17, "%d panes, %d wires: the graph redraws only at marker thresholds (%d)" % [panes, wires, draws])
	anchor.queue_free()
	for viewport in transition.captures: viewport.queue_free()
	await process_frame
	await process_frame

func run() -> void:
	for panes in [6, 12]:
		for wires in [300, 1000]: await run_case(panes, wires)
	print("RESULT failures=%d" % failures)
	quit(1 if failures > 0 else 0)
