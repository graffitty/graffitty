extends "res://tests/main_view_gaps_smoke.gd"
## Cmd+B in Main View slides the owner's terminal without a jump.
##
## Reuses the Main View gaps fixture (private server, real docked Sessions
## and Agents panels, typing into Main). Each direction sends a real Cmd+B,
## then draws and samples every frame: dock insets, the Main rect,
## and where the focused pane's top-left corner and 100 px of it are drawn
## (the pane as shown: mid-slide the tiles follow the docks, tile_slide;
## through the view's mapping, including a 3D world's sheet_offset). Every
## frame must keep the terminal's scale within 1 px. The corner, and the
## pane's bottom-right, must move one way per axis, inside their start and
## end; no frame may move them far more than their neighbours; they stay put
## once the docks stop. Main View as drawn must fill the area the docks'
## drawn edges leave (no empty strip at the far side), and the layout the
## server reflows (pane_rects, content_rect) must change in one motion.
## A straight slide has an analytic path (tests/sidebar_slide_curve.gd): both
## corners must be on it, within 1 px, at each frame's own slide clock. A large
## step with both frames on it is uneven frame timing; off it, a jump.
## The global origin is not judged: a reflow moves canvas coordinates
## without moving anything on screen.
## Run by tests/godot/test_sidebar_toggle_jump.py.

## Per-frame movement that counts as motion, in view pixels.
const MOVE := 0.25
## A pause longer than this between two motions makes them separate jumps.
const PAUSE_MS := 120
## Recording ends this long after the last motion, once the slide is over
## and Main View is fitted again.
const REST_MS := 600
const LIMIT_MS := 8000
## The terminal's 100 px may differ from its size before Cmd+B by this much.
const SCALE_TOLERANCE := 1.0
## A step of at least JUMP_PX, and JUMP_RATIO times as long as both
## neighbouring steps, is a jump rather than an eased slide.
const JUMP_PX := 24.0
const JUMP_RATIO := 2.5
## Once the docks stop, the pane may still move this far, in view pixels.
const SETTLE_TOLERANCE := 1.0
## Setup only: the longest the setup typing's effects may take to ease out
## (idle_after plus the leave ease to its exact end), and how many frames
## without the effect clock moving mean the world has no effects to settle.
const EFFECTS_SETTLE_S := 15.0
const STILL_FRAMES := 30
## A straight slide draws the corner this close to its analytic curve.
const CURVE_TOLERANCE := 1.0
## Main View as drawn is this close to the area the docks' drawn edges leave.
const AREA_TOLERANCE := 1.0
## The slide clock is read before the wall time a frame is stamped with.
const CLOCK_TOLERANCE_MS := 1.0
const SlideCurve := preload("res://tests/sidebar_slide_curve.gd")

## Stamps the end of each frame's processing, after the slide and the camera
## moved: the time the sampled state is for. Sampling resumes on the next
## process_frame, after the frame limiter's sleep.
const PROBE := "extends Node\nvar usec := 0\nfunc _process(_delta: float) -> void:\n\tusec = Time.get_ticks_usec()\n"
var probe: Node


func run() -> void:
	var space: Control = await prepare()
	if space == null: return
	for hidden in [true, false]:
		var label := "hide" if hidden else "show"
		judge(await record_toggle(space, hidden, label), hidden, label)
	print("SIDEBAR_JUMP_DONE")
	quit(0 if failures.is_empty() else 1)


## Attaches to the private server, docks the panels, types into Main and
## starts the frame probe. Returns the dock space, or null after quitting.
func prepare() -> Control:
	OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "0")
	root.size = Vector2i(SHAPES["16x10"] * DisplayServer.screen_get_scale())
	root.add_child(load("res://scenes/terminal.tscn").instantiate())
	var app: Node = root.get_node("TerminalApplication")
	var ready := func(): return app.hosts.size() == 1 and app.hosts[0].session_backend.connection.connected and not app.hosts[0].sessions.is_empty() and app.hosts[0].world != null
	if not await wait_for(ready, 60.0):
		check(false, "The desktop window attaches to its server")
		quit(1)
		return null
	host = app.hosts[0]
	view = host.workspace_view
	world = host.world
	key = host.pane_focus
	if not expected_world.is_empty():
		check(host.current_world_id() == expected_world, "The requested world %s is loaded (%s)" % [expected_world, host.current_world_id()])
	world.fx_cfg.set_option("behavior", "idle_after", 0.3)
	world.fx_cfg.set_option("behavior", "leave_duration", 0.4)
	await dock_panels()
	await type_burst()
	check(await settle_setup_typing(), "The setup typing's effects ease out before measuring (%s)" % effect_clock())
	await settle(true)
	check(projection_error() < 1.0, "Starts in Main View (%.2f px off the fit)" % projection_error())
	var space: Control = ListDockSpace.for_window(host.get_window())
	var stamp := GDScript.new()
	stamp.source_code = PROBE
	stamp.reload()
	probe = Node.new()
	probe.set_script(stamp)
	probe.process_priority = 1 << 30
	root.add_child(probe)
	# Let it stamp a processed frame before the first sample.
	for i in 2: await process_frame
	# The app sets Engine.max_fps from [window] max_fps / inactive_max_fps.
	# Measure under the cap it applies once the setup's hover has lapsed.
	var capped := func(): return Time.get_ticks_msec() >= int(world.pointer_active_until) and Engine.max_fps == frame_cap()
	check(await wait_for(capped, 3.0), "The window runs at its frame cap before measuring (Engine.max_fps %d, expected %d)" % [Engine.max_fps, frame_cap()])
	print("SIDEBAR_FPS max_fps=%d physics=%d expected=%d app_focused=%s window_focused=%s focus_skip=%s world_awake=%s" % [
		Engine.max_fps, Engine.physics_ticks_per_second, frame_cap(), app.application_focused,
		host.get_window().has_focus(), world.get("background_skip"), world.get("world_awake")])
	return space


## The private window is never focused. With focus skip on (the app's
## default), a 3D world then steps its typing effects only within 750 ms of
## pointer activity (TerminalWorld._process), and its effect clock stands
## still. type_burst() leaves the setup typing pending on that stopped clock:
## it played out later, during the first measured pointer input. Hover-like
## activity lets it run out here, as a focused window would, so the motion
## the tests measure is the docks' and the camera's alone. The activity then
## lapses: measuring runs unfocused, with focus skip, as in the background.
func settle_setup_typing() -> bool:
	var deadline := Time.get_ticks_msec() + int(EFFECTS_SETTLE_S * 1000)
	var clock: float = world.fx_time
	var still := 0
	while not effects_at_rest() and Time.get_ticks_msec() < deadline:
		world.pointer_activity()
		await process_frame
		# A world without effects never advances the clock: nothing to settle.
		still = still + 1 if is_equal_approx(world.fx_time, clock) else 0
		clock = world.fx_time
		if still > STILL_FRAMES: break
	return effects_at_rest() or still > STILL_FRAMES


## The typing ease has finished: idle, and fx_typing exactly at rest (the
## world snaps the last 1e-6 of the ease).
func effects_at_rest() -> bool:
	return world.fx_time - world.fx_last_key >= world.fx_idle_after and world.fx_typing == 0.0


func effect_clock() -> String:
	return "fx_time %.3f, last key %.3f, idle after %.2f, typing %.6f, world_awake %s" % [
		world.fx_time, world.fx_last_key, world.fx_idle_after, world.fx_typing, world.get("world_awake")]


## The cap TerminalApplication.update_frame_limit() applies without hover.
func frame_cap() -> int:
	var app: Node = host.application
	if app.application_focused or host.get_window().has_focus(): return app.max_fps
	return mini(app.inactive_max_fps, app.max_fps)


## Sends Cmd+B (Ctrl+B off macOS) and records each drawn frame until the
## slide has run, Main View is fitted again and nothing has moved for REST_MS.
func record_toggle(space: Control, hidden: bool, label: String) -> Array:
	await drawn_frame()
	var frames: Array = [frame_state(space)]
	print_frame(label, 0, frames[0], frames[0])
	press_toggle()
	# The slide's own start and target insets, for its analytic curve.
	if is_instance_valid(space._slide):
		frames[0]["slide_from"] = space._slide._visual
		frames[0]["slide_to"] = space._slide._target
	var last_motion: float = frames[0].ms
	var slid := false
	while frames[-1].ms - frames[0].ms < LIMIT_MS:
		await drawn_frame()
		var state := frame_state(space)
		# Printed as recorded, so a stuck run still shows how far it got.
		print_frame(label, frames.size(), frames[0], state)
		slid = slid or state.sliding
		if motion(frames[-1], state) > MOVE or main_motion(frames[-1], state) > MOVE: last_motion = state.ms
		frames.append(state)
		var resting: bool = slid and state.hidden == hidden and not state.sliding and not view.navigation_in_progress() and state.error < 1.0
		if resting and state.ms - last_motion > REST_MS: break
	frames[0]["slid"] = slid
	return frames


## A real Cmd+B (Ctrl+B off macOS), pressed and released.
func press_toggle() -> void:
	var event := InputEventKey.new()
	event.keycode = KEY_B
	event.meta_pressed = OS.get_name() == "macOS"
	event.ctrl_pressed = not event.meta_pressed
	for pressed in [true, false]:
		event.pressed = pressed
		root.push_input(event.duplicate())


## The background guard disables the render loop and the window may be
## hidden, so draw each frame here and sample what it drew. Never wait for a
## draw signal: none may come.
func drawn_frame() -> void:
	await process_frame
	RenderingServer.force_draw(false)


func print_frame(label: String, i: int, first: Dictionary, f: Dictionary) -> void:
	print("SIDEBAR %s %d +%dms t=%.1f slide=%.1f clock=%.1f hidden=%s sliding=%s insets=%s visual=%s main=%s pane=%s far=%s scale=%s layout_pane=%s area=%s..%s tiles=%s offset=%s map_error=%.2f error=%.2f" % [
		label, i, f.ms - first.ms, f.t - first.t, f.slide, f.clock, f.hidden, f.sliding, f.insets, f.visual, f.main, f.pane, f.far, f.scale,
		f.layout_pane, f.area_near, f.area_far, f.tiles, f.offset, f.map_error, f.error])


## The focused pane's top-left corner on screen (`pane`), its bottom-right
## (`far`), and the on-screen length of 100 px of it across and down,
## through the view's own layout-to-screen mapping (view_point). The pane is
## measured as shown (WorkspaceView.shown_rect: mid-slide, where tile_slide
## puts it; its contents stay at 1x). The mapping includes sheet_offset, so
## a world that moved the sheet's content would not hide behind a still
## camera. `map_error`: how far that is from where the canvas draws the pane
## node itself (the world projecting the node's own position, moved by the
## canvas's applied offset), so neither a mapping that ignored the offset nor
## a shown rect the node is not at can hide a jump. `layout_pane`: the layout
## rect's corner (pane_rects, what the server lays out) through the same
## mapping. `area_near`/`area_far`: Main View's area as drawn (_shown_area).
## `visual`: the docks' edges as the slide draws them this frame.
func frame_state(space: Control) -> Dictionary:
	var pane := Vector2.INF
	var far := Vector2.INF
	var layout_pane := Vector2.INF
	var scale := Vector2.INF
	var map_error := INF
	if view.pane_rects.has(key):
		var shown: Rect2 = view.shown_rect(key)
		var corner := shown.position
		pane = view.view_point(corner)
		far = view.view_point(shown.end)
		layout_pane = view.view_point(view.pane_rects[key].position)
		scale = Vector2((view.view_point(corner + Vector2(100, 0)) - pane).length(), (view.view_point(corner + Vector2(0, 100)) - pane).length())
		var node: Variant = view.panes.get(key)
		if is_instance_valid(node):
			map_error = projected(Vector2(node.position) + view._mapped_sheet_offset).distance_to(pane)
	var area: Rect2 = view._shown_area()
	var visual: Vector4 = space._slide._visual if is_instance_valid(space._slide) else view.dock_insets
	# `ms`: when sampled (wall clock, after the draw). `t`: when the sampled
	# state was processed. `slide`: wall time since the slide began, -1
	# outside it. `clock`: the time the slide sampled for this frame
	# (motion::SlideClock: a late frame advances it at most 40 ms), -1 outside.
	var t: float = probe.usec / 1000.0
	var slide: float = (probe.usec - space._slide._started_usec) / 1000.0 if is_instance_valid(space._slide) else -1.0
	var clock := -1.0
	if is_instance_valid(space._slide) and space._slide._path != null: clock = space._slide._path.elapsed() * 1000.0
	return {"ms": Time.get_ticks_msec(), "t": t, "slide": slide, "clock": clock, "map_error": map_error, "offset": view.sheet_offset, "hidden": space.panels_hidden, "sliding": is_instance_valid(space._slide),
		"insets": view.dock_insets, "main": view.content_rect(), "pane": pane, "far": far, "layout_pane": layout_pane, "scale": scale,
		"area_near": view.view_point(area.position), "area_far": view.view_point(area.end), "visual": visual,
		"tiles": view.get("tile_slide") != null, "error": projection_error()}


func motion(a: Dictionary, b: Dictionary) -> float:
	return a.pane.distance_to(b.pane) + a.scale.distance_to(b.scale)


func main_motion(a: Dictionary, b: Dictionary) -> float:
	return a.main.position.distance_to(b.main.position) + a.main.end.distance_to(b.main.end)


## The layout the server reflows (pane_rects), not what the slide shows.
func layout_motion(a: Dictionary, b: Dictionary) -> float:
	return a.layout_pane.distance_to(b.layout_pane) if a.layout_pane.is_finite() and b.layout_pane.is_finite() else 0.0


## Motions separated by a pause longer than PAUSE_MS.
func episodes(frames: Array, delta: Callable) -> int:
	var count := 0
	var last := -PAUSE_MS - 1
	for i in range(1, frames.size()):
		if delta.call(frames[i - 1], frames[i]) <= MOVE: continue
		if frames[i].ms - last > PAUSE_MS: count += 1
		last = frames[i].ms
	return count


## The largest difference from the terminal's 100 px before Cmd+B, and the frame.
func scale_drift(frames: Array) -> Array:
	var worst := [0.0, 0]
	for i in frames.size():
		var drift: Vector2 = (frames[i].scale - frames[0].scale).abs()
		var value := maxf(drift.x, drift.y) if drift.is_finite() else INF
		if value > worst[0]: worst = [value, i]
	return worst


## Frames where the corner (`field`) leaves its start-to-end span or turns
## back, per axis.
func turns(frames: Array, field := "pane") -> Array:
	var found := []
	for axis in 2:
		var start: float = frames[0][field][axis]
		var end: float = frames[-1][field][axis]
		var direction := 0.0
		for i in range(1, frames.size()):
			var value: float = frames[i][field][axis]
			if value < minf(start, end) - SCALE_TOLERANCE or value > maxf(start, end) + SCALE_TOLERANCE:
				found.append("%s at frame %d (%.1f outside %.1f..%.1f)" % ["xy"[axis], i, value, start, end])
				break
			var step: float = value - frames[i - 1][field][axis]
			if absf(step) <= MOVE: continue
			if direction != 0.0 and signf(step) != direction:
				found.append("%s at frame %d (step %.1f)" % ["xy"[axis], i, step])
				break
			direction = signf(step)
	return found


## Frames where the corner moves JUMP_PX or more and JUMP_RATIO times as far
## as in both neighbouring frames (a resting neighbour moved zero). Distances
## only: frame times jitter by several ms, so an even slide can show 40 px
## "in 4 ms". A frame whose processing interval (`t`) is JUMP_RATIO times
## both neighbours' is a hitch, not a jump; it is reported, not failed.
## Used as is where no analytic path exists (a slide during navigation or a
## gesture); a straight Cmd+B slide also checks its curve (slide_curve).
func jumps(frames: Array) -> Dictionary:
	var found := {"jumps": [], "hitches": [], "largest": ""}
	var largest := 0.0
	for step in large_steps(frames):
		if step.step >= JUMP_PX and step.ratio > largest:
			largest = step.ratio
			found.largest = "%.1fx at %s" % [largest, step_line(step)]
		if step.large: found["hitches" if step.hitch else "jumps"].append(step_line(step))
	return found


func large_steps(frames: Array, field := "pane") -> Array[Dictionary]:
	return SlideCurve.large_steps(frames.map(func(f): return f[field]), frames.map(func(f): return f.t), JUMP_PX, JUMP_RATIO)


func step_line(step: Dictionary) -> String:
	return "frame %d (%.1f px in %.1f ms, neighbours %.1f and %.1f px)" % [step.frame, step.step, step.interval, step.before, step.after]


## A straight Cmd+B slide: where the corner belongs at each frame's own slide
## clock, between its rest before Cmd+B and its rest after. Before the slide
## starts that is the start; once it ended, the end; a frame inside the
## slide without a clock has no expectation (-1). Returns the slide's
## seconds, per-frame residuals, the worst [px, frame] and the worst clock
## error [ms, frame].
func slide_curve(frames: Array, field := "pane") -> Dictionary:
	var first: Dictionary = frames[0]
	var secs := SlideCurve.seconds(first.get("slide_from", first.insets), first.get("slide_to", frames[-1].insets))
	var clocks: Array[float] = []
	var started := false
	for i in frames.size():
		var f: Dictionary = frames[i]
		started = started or f.clock >= 0.0
		if f.clock >= 0.0: clocks.append(f.clock)
		elif not f.sliding: clocks.append(secs * 1000.0 if started else 0.0)
		else: clocks.append(-1.0)
	var residual := SlideCurve.residuals(frames.map(func(f): return f[field]), clocks, first[field], frames[-1][field], secs)
	var worst := [0.0, 0]
	for i in residual.size():
		if residual[i] > worst[0]: worst = [residual[i], i]
	var walls := frames.map(func(f): return f.slide if f.clock >= 0.0 else -1.0)
	return {"seconds": secs, "clocks": clocks, "residual": residual, "worst": worst,
		"clock_error": SlideCurve.clock_error(walls, frames.map(func(f): return f.clock), CLOCK_TOLERANCE_MS)}


## The farthest the corner is from where it ends once the docks stopped
## sliding, and that frame; -1 if they never stopped. Main View should
## already be fitted by then.
func settle_drift(frames: Array) -> Array:
	var worst := [0.0, -1]
	for i in range(1, frames.size()):
		if worst[1] < 0 and not (frames[i - 1].sliding and not frames[i].sliding): continue
		var drift: float = frames[i].pane.distance_to(frames[-1].pane)
		if worst[1] < 0 or drift > worst[0]: worst = [drift, i]
	return worst


## Where time went: the longest processing interval, the longest step (and
## its x/y), and how long after Cmd+B each axis reached its end for good.
func timing(frames: Array) -> String:
	var interval := [0.0, 0]
	var step := [0.0, 0, Vector2.ZERO]
	for i in range(1, frames.size()):
		var gap: float = frames[i].t - frames[i - 1].t
		if gap > interval[0]: interval = [gap, i]
		var move: Vector2 = frames[i].pane - frames[i - 1].pane
		if move.is_finite() and move.length() > step[0]: step = [move.length(), i, move]
	var settled := ["", ""]
	for axis in 2:
		var at := 0
		for i in frames.size():
			if absf(frames[i].pane[axis] - frames[-1].pane[axis]) > SETTLE_TOLERANCE: at = mini(i + 1, frames.size() - 1)
		settled[axis] = "%.1f ms (frame %d)" % [frames[at].t - frames[0].t, at]
	var slide_end := frames.size() - 1
	for i in range(1, frames.size()):
		if frames[i - 1].sliding and not frames[i].sliding:
			slide_end = i
			break
	return "worst_interval=%.1f ms (frame %d) worst_step=%.1f px (dx %.1f, dy %.1f) at frame %d x_settled=%s y_settled=%s slide_ended=%.1f ms recorded=%.1f ms frames=%d" % [
		interval[0], interval[1], step[0], step[2].x, step[2].y, step[1], settled[0], settled[1],
		frames[slide_end].t - frames[0].t, frames[-1].t - frames[0].t, frames.size()]


## The farthest Main View as drawn is from the area the docks' drawn edges
## leave, and the frame. A locally laid-out Main View rests unscaled, so that
## area is the resting one moved by how far each dock edge is from its rest:
## its near corner by the left and top docks, its far corner by the right and
## bottom. The whole layout moving with the near docks once left an empty
## strip as wide as the slide's travel at the far side.
func area_error(frames: Array) -> Array:
	var rest: Dictionary = frames[-1]
	var worst := [0.0, 0]
	for i in frames.size():
		var f: Dictionary = frames[i]
		var moved: Vector4 = f.visual - rest.visual
		var near: Vector2 = rest.area_near + Vector2(moved.x, moved.z)
		var far: Vector2 = rest.area_far - Vector2(moved.y, moved.w)
		var off := maxf(Vector2(f.area_near).distance_to(near), Vector2(f.area_far).distance_to(far))
		if not (off <= worst[0]): worst = [off, i]
	return worst


## The measured corner is where the canvas draws it, within 1 px, every frame.
func check_mapping(frames: Array, label: String) -> void:
	var worst := [0.0, 0]
	for i in frames.size():
		if not (frames[i].map_error <= worst[0]): worst = [frames[i].map_error, i]
	check(worst[0] <= SCALE_TOLERANCE, "%s: the measured corner is where the canvas is drawn (%.2f px off at frame %d)" % [label, worst[0], worst[1]])


func judge(frames: Array, hidden: bool, label: String) -> void:
	print("SIDEBAR_TIMING %s %s" % [label, timing(frames)])
	var last: Dictionary = frames[-1]
	if not check(last.hidden == hidden, "%s: Cmd+B reaches Toggle Side Panels" % label): return
	check(frames[0].slid, "%s: the docks slide" % label)
	check(not last.sliding and frames[-1].ms - frames[0].ms < LIMIT_MS, "%s: the slide finishes and the camera rests" % label)
	check(frames.all(func(f): return f.pane.is_finite()), "%s: the focused pane is drawn every frame" % label)
	check_mapping(frames, label)
	var drift := scale_drift(frames)
	check(drift[0] <= SCALE_TOLERANCE, "%s: the terminal keeps its scale (100 px off by %.2f px at frame %d)" % [label, drift[0], drift[1]])
	var turned := turns(frames)
	check(turned.is_empty(), "%s: the pane's top-left corner moves one way (%s)" % [label, ", ".join(turned)])
	var far_turned := turns(frames, "far")
	check(far_turned.is_empty(), "%s: the pane's bottom-right corner moves one way (%s)" % [label, ", ".join(far_turned)])
	var jumped := jumps(frames)
	var settled := settle_drift(frames)
	# Large steps: on the slide's curve at both frames' clocks = uneven frame
	# timing; off it = a real jump. Every frame must also be on the curve.
	var curve := slide_curve(frames)
	var kinds := SlideCurve.classify(large_steps(frames), curve.residual, CURVE_TOLERANCE)
	var timing_steps: Array = kinds.timing.map(step_line)
	var geometric: Array = kinds.geometric.map(step_line)
	print("SIDEBAR_METRICS %s scale_drift=%.2f@%d settle_drift=%.2f@%d largest_step=%s hitches=%s" % [
		label, drift[0], drift[1], settled[0], settled[1], jumped.largest if jumped.largest else "none", jumped.hitches])
	print("SIDEBAR_CURVE %s seconds=%.3f curve_off=%.2f@%d clock_error=%.2f@%d timing_steps=%s geometric_jumps=%s" % [
		label, curve.seconds, curve.worst[0], curve.worst[1], curve.clock_error[0], curve.clock_error[1], timing_steps, geometric])
	check(curve.clock_error[0] <= 0.0, "%s: the slide clock keeps to the wall clock, never ahead and at most %d ms behind (%.2f ms over at frame %d)" % [
		label, int(SlideCurve.MAX_LAG_MS + SlideCurve.MAX_FRAME_MS), curve.clock_error[0], curve.clock_error[1]])
	check(curve.worst[0] <= CURVE_TOLERANCE, "%s: the pane's top-left corner is on the slide's curve at every frame's clock (%.2f px off at frame %d)" % [label, curve.worst[0], curve.worst[1]])
	check(geometric.is_empty(), "%s: the pane's top-left corner never jumps (%s)" % [label, ", ".join(geometric)])
	var far_curve := slide_curve(frames, "far")
	var far_kinds := SlideCurve.classify(large_steps(frames, "far"), far_curve.residual, CURVE_TOLERANCE)
	var far_geometric: Array = far_kinds.geometric.map(step_line)
	print("SIDEBAR_CURVE_FAR %s curve_off=%.2f@%d geometric_jumps=%s" % [label, far_curve.worst[0], far_curve.worst[1], far_geometric])
	check(far_curve.worst[0] <= CURVE_TOLERANCE, "%s: the pane's bottom-right corner is on the slide's curve at every frame's clock (%.2f px off at frame %d)" % [label, far_curve.worst[0], far_curve.worst[1]])
	check(far_geometric.is_empty(), "%s: the pane's bottom-right corner never jumps (%s)" % [label, ", ".join(far_geometric)])
	var area := area_error(frames)
	print("SIDEBAR_AREA %s area_off=%.2f@%d" % [label, area[0], area[1]])
	check(area[0] <= AREA_TOLERANCE, "%s: Main View as drawn fills the area the docks leave (%.2f px off at frame %d)" % [label, area[0], area[1]])
	check(settled[1] >= 0, "%s: the docks stop sliding while recorded" % label)
	check(settled[0] <= SETTLE_TOLERANCE, "%s: the pane stays put once the docks stop (%.2f px from its end at frame %d)" % [label, settled[0], settled[1]])
	var pane := episodes(frames, motion)
	var main := episodes(frames, main_motion)
	check(pane <= 1, "%s: the pane moves in one motion, not %d" % [label, pane])
	check(main <= 1, "%s: the Main viewport changes in one motion, not %d" % [label, main])
	var reflows := episodes(frames, layout_motion)
	check(reflows <= 1, "%s: the server's layout reflows in one motion, not %d" % [label, reflows])
	check(last.error < 1.0, "%s: the camera ends on the new Main fit (%.2f px off)" % [label, last.error])
