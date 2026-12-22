extends "res://tests/session_effects_smoke.gd"
## Deterministic camera trace for Cmd+B (Toggle Side Panels) on a private
## server: the real Sessions panel docked left, the real ListDockSpace toggle,
## Flat 2D and Flat 3D, in Main View and zoomed out off centre. Every frame
## records the Main area's on-screen rect through the live camera, Main
## View's frame, the content rect, dock insets, the slide's phase, the area
## claim state and topology revisions, then counts separate camera movements.
## A slow-server mode stalls the client's reads past the hold's budget; its
## frames around the slide and the late reflow are saved as PNGs.
## Run through tests/godot/test_session_effects.py --case dock-trace.
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var traces: Array = []

func settled(host: Node) -> bool:
	return not host.session_switch_in_progress and host.world.tab_fx_t < 0.0 and not host.world.tab_fx_preparing and host.active_terminal() != null

## The Main area as the live camera shows it, in view pixels.
static func main_on_screen(view: Control) -> Rect2:
	var area: Rect2 = view.content_rect()
	var a: Vector2 = view.view_point(area.position)
	var b: Vector2 = view.view_point(area.end)
	return Rect2(a, b - a).abs()

func sample(host: Node, space: Control, frame: int) -> Dictionary:
	var view: Control = host.workspace_view
	var backend: RefCounted = host.session_backend
	var tab: int = host.workspace_layout.active
	var main: Dictionary = view.main_frame()
	var slide: Control = space._slide
	var phase := "none"
	if is_instance_valid(slide):
		phase = "capturing" if slide.capturing() else ("holding" if slide._held_since >= 0 else "sliding")
	var shown := main_on_screen(view)
	return {"frame": frame, "msec": Time.get_ticks_msec(),
		"main_screen": [shown.position.x, shown.position.y, shown.size.x, shown.size.y],
		"nav": [view.navigation_center.x, view.navigation_center.y, view.navigation_zoom],
		"main_frame": [Vector2(main.center).x, Vector2(main.center).y, float(main.zoom)],
		"content": [view.content_rect().position.x, view.content_rect().position.y, view.content_rect().size.x, view.content_rect().size.y],
		"docks": [view.dock_insets.x, view.dock_insets.y, view.dock_insets.z, view.dock_insets.w],
		"slide": phase, "visual": [slide._visual.x, slide._visual.y, slide._visual.z, slide._visual.w] if is_instance_valid(slide) else [],
		"size_owner": backend.size_owner(tab), "claiming": backend.claiming.has(tab), "drives": backend.drives_area(tab),
		"revision": int(client.connection.topology_received_revision), "settled": backend.layout_settled(host),
		"pane": _first_pane(view),
		"camera": [snappedf(host.world.fx_cam_zoom, .001), snappedf(host.world.fx_cam_tilt.x, .0001), snappedf(host.world.fx_cam_tilt.y, .0001),
			snappedf(host.world.proj_rect.x, .0001), snappedf(host.world.proj_rect.y, .0001), snappedf(host.world.proj_rect.z, .0001)]}

## The first pane's laid-out rect: when the server's reflow reaches this client.
static func _first_pane(view: Control) -> Array:
	var keys: Array = view.pane_rects.keys()
	if keys.is_empty(): return []
	keys.sort()
	var rect: Rect2 = view.pane_rects[keys[0]]
	return [rect.position.x, rect.position.y, rect.size.x, rect.size.y]

## Separate movements of the Main area on screen: runs of changing frames
## (more than half a pixel) separated by at least 3 still frames.
static func movements(frames: Array) -> Array:
	var runs: Array = []
	var still := 99
	for i in range(1, frames.size()):
		var a: Array = frames[i - 1].main_screen
		var b: Array = frames[i].main_screen
		var moved := false
		for k in 4: moved = moved or absf(a[k] - b[k]) > .5
		if moved:
			if still >= 3: runs.append({"start": i, "end": i})
			else: runs.back().end = i
			still = 0
		else:
			still += 1
	return runs

## `stall_ms`: a slow server. Once the edit is out, the client reads nothing
## until then, so the reflow and `layout_applied` arrive after the hold's budget.
func trace_toggle(host: Node, space: Control, label: String, stall_ms := 0) -> Dictionary:
	var frames: Array = []
	var events: Array = []
	var start := Time.get_ticks_msec()
	var timeouts_before: int = preload("res://scenes/DockVisibilityTransition.gd").hold_timeouts
	var on_applied := func(edit: int): events.append(["layout_applied", edit, Time.get_ticks_msec() - start])
	var on_terminal := func(session: int, frame: Dictionary, _data: PackedByteArray): events.append(["terminal", session, Time.get_ticks_msec() - start, frame.get("cols", frame.get("columns", -1)), frame.get("rows", -1)])
	client.connection.layout_applied.connect(on_applied)
	client.connection.terminal_received.connect(on_terminal)
	space.toggle_panels()
	for frame in 150:
		preload("res://scenes/RenderUpdates.gd").before_draw(func(): pass)
		await RenderingServer.frame_post_draw
		frames.append(sample(host, space, frame))
		if stall_ms > 0 and frame == 2: client.connection.set_process(false)
		if stall_ms > 0 and Time.get_ticks_msec() - start >= stall_ms: client.connection.set_process(true)
		if stall_ms > 0 and label.begins_with("flat-2d") and label.ends_with("hide") and frame >= 6 and frame <= 20:
			root.get_texture().get_image().save_png(evidence.path_join("%s-frame-%d.png" % [label.replace(" ", "_"), frame]))
	client.connection.layout_applied.disconnect(on_applied)
	client.connection.terminal_received.disconnect(on_terminal)
	var resumed := -1
	for f in frames:
		if f.slide == "sliding" and resumed < 0: resumed = f.msec - start
	var timeouts: int = preload("res://scenes/DockVisibilityTransition.gd").hold_timeouts - timeouts_before
	print("TIMING %s: slide resumed %d ms, hold timeouts %d, events %s" % [label, resumed, timeouts, events.slice(0, 8)])
	var runs := movements(frames)
	# While typing, the typing camera keeps easing on its own; its trace is
	# printed (CAMERA) rather than held still.
	if not label.contains("typing"):
		check(runs.is_empty(), "%s: the Main area stays where it is on screen (%s)" % [label, runs])
	var applied := -1
	for e in events:
		if e[0] == "layout_applied" and applied < 0: applied = e[2]
	if label.contains("off-centre"):
		check(resumed >= 0 and resumed < 50 and applied < 0, "%s: only the panels move, no reflow (slide at %d ms)" % [label, resumed])
	elif stall_ms > 0:
		check(timeouts == 1 and resumed < 500, "%s: a slow server freezes the screen only until the budget (%d ms)" % [label, resumed])
	else:
		check(timeouts == 0 and applied >= 0 and resumed - applied < 100, "%s: the slide starts on layout_applied, within a frame (applied %d ms, slide %d ms)" % [label, applied, resumed])
	var record := {"label": label, "movements": runs, "frames": frames, "events": events, "resumed_ms": resumed, "hold_timeouts": timeouts}
	traces.append(record)
	print("TRACE %s: %d movement(s) %s; slide phases %s; claim states %s; revisions %s; layout settled %s; first pane %s" % [label, runs.size(), runs,
		_phases(frames, "slide"), _phases(frames, "size_owner"), _phases(frames, "revision"), _phases(frames, "settled"), _phases(frames, "pane")])
	print("CAMERA %s: %s" % [label, _phases(frames, "camera").slice(0, 40)])
	return record

## The distinct values a field took, in order, with the frame each began.
static func _phases(frames: Array, key: String) -> Array:
	var result: Array = []
	for f in frames:
		if result.is_empty() or result.back()[1] != f[key]: result.append([f.frame, f[key]])
	return result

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
	var host: Node = client.host
	host.application.max_fps = 0
	host.application.inactive_max_fps = 0
	host.application.update_frame_limit()
	# A real docked side panel: Sessions opens on the left by default.
	load("res://scenes/mods/PanelWindow.gd").open(host, "sessions")
	var space: Control = preload("res://scenes/ListDockSpace.gd").for_window(host.get_window())
	if not check_valid(await until(func(): return space._reserved.x > 0.0, 10.0), "Fixture: the Sessions panel docks left (%s)" % space._reserved):
		quit(1)
		return
	for path in ["flat-2d", "flat-3d"]:
		check(host.switch_world(path), "Open " + path)
		await create_timer(1.0).timeout
		var view: Control = host.workspace_view
		for mode in ["main", "typing", "slow", "navigated"]:
			var navigated: bool = mode == "navigated"
			if navigated:
				view.overview = true
				view.navigation_zoom = .6
				view.navigation_center = view.main_frame().center + Vector2(220, -90)
				view._apply_navigation()
			else:
				view.show_main()
			await create_timer(1.0).timeout
			var label := "%s %s" % [path, {"main": "Main View", "typing": "Main View typing", "slow": "Main View slow server", "navigated": "zoomed-out off-centre"}[mode]]
			var stall: int = 600 if mode == "slow" else 0
			if mode == "typing": await type_letters()
			await trace_toggle(host, space, label + " hide", stall)
			await create_timer(1.0).timeout
			if mode == "typing": await type_letters()
			await trace_toggle(host, space, label + " show", stall)
			await create_timer(1.0).timeout
	FileAccess.open(evidence.path_join("dock-trace.json"), FileAccess.WRITE).store_string(JSON.stringify(traces, "\t"))
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)

## Typing effects showing (adaptive zoom, tilt) when Cmd+B comes.
func type_letters() -> void:
	for code in [KEY_E, KEY_C, KEY_H, KEY_O, KEY_SPACE, KEY_A, KEY_B, KEY_C]:
		for down in [true, false]:
			var event := InputEventKey.new()
			event.keycode = code
			event.physical_keycode = code
			event.unicode = (code if code != KEY_SPACE else 32) + (32 if code >= KEY_A and code <= KEY_Z else 0) if down else 0
			event.pressed = down
			Input.parse_input_event(event)
		await create_timer(.06).timeout

func check_valid(ok: bool, message: String) -> bool:
	check(ok, message)
	return ok
