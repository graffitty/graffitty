extends "res://tests/session_title_pixels_smoke.gd"
## Rendered, opt-in (#572): an authored world's backdrop brightness, frame by
## frame, from rest through the first key until typing has eased back to rest.
##
## Run against a disposable server with alpha/beta sessions and an installed
## world pack (tests/godot/test_session_effects.py --case typing-pixels
## --world <world ID> --world-data <XDG data>). Measurements and frames go
## to GRAFFITTY_TEST_EVIDENCE; saved frames have every pane blacked out.
##
## Two modes (GRAFFITTY_TITLE_TEXT_MODE runs one):
## - production: the world's own typing camera. Its framing moves scenery,
##   so only the return to rest and single-frame jumps are checked.
## - still-camera: typing zoom, tilt, drift and pane zoom held at 1. Any
##   brightness change left is the world's colour, not its framing.
##
## Brightness is the median sRGB luminance of a fixed grid of backdrop points
## that stay outside every pane and title (grown by MARGIN) in every frame.

## Share of the canvas kept clear around each pane and title.
const MARGIN := 0.06
## Largest change allowed, in sRGB luminance (0..1).
const REST_RETURN := 0.01
const FRAME_STEP := 0.02
const STILL_DEVIATION := 0.015
const REST_FRAMES := 40
const AFTER_FRAMES := 60

var summaries: Array = []

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1" or evidence.is_empty():
		printerr("Requires an isolated session-effects fixture and GRAFFITTY_TEST_EVIDENCE")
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
	var wanted := authored_world()
	if check_valid(not wanted.is_empty() and wanted not in ["flat-2d", "flat-3d"], "Fixture: an authored world is given (asked for %s)" % wanted) \
			and check_valid(await open_world(host, wanted), "Fixture: %s opens" % wanted):
		for mode in ["production", "still-camera"]:
			if not selected(mode): continue
			# A zoom of 1 still lets the adaptive camera fit the typing pane.
			var release := Callable()
			if mode == "still-camera":
				release = host.effect_control.hold(["camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "pane_zoom"])
			await measure(host, mode)
			if release.is_valid(): release.call()
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)

## Window-texture rects of every pane and title, grown by MARGIN.
func covered(view: Control) -> Array[Rect2]:
	var rects: Array[Rect2] = []
	var origin := view.get_global_rect().position
	var final := root.get_final_transform()
	var grow: Vector2 = view.canvas_size() * MARGIN
	var controls: Array = view.panes.values()
	controls.append_array(view.pane_titles.values().filter(func(title): return title.visible))
	for control in controls:
		if not is_instance_valid(control) or not control.is_visible_in_tree(): continue
		var rect: Rect2 = view.control_screen_rect(control)
		rect = rect.grow_individual(grow.x, grow.y, grow.x, grow.y)
		rect.position += origin
		rects.append(Rect2(final * rect.position, rect.size * final.get_scale()))
	return rects

## A fixed grid over the workspace view, in window-texture pixels.
func grid(view: Control, size: Vector2i) -> PackedVector2Array:
	var final := root.get_final_transform()
	var area := view.get_global_rect()
	area = Rect2(final * area.position, area.size * final.get_scale()).intersection(Rect2(Vector2.ZERO, Vector2(size)))
	var step := maxf(8.0, area.size.x / 100.0)
	var points := PackedVector2Array()
	var y := area.position.y + step * .5
	while y < area.end.y:
		var x := area.position.x + step * .5
		while x < area.end.x:
			points.append(Vector2(x, y))
			x += step
		y += step
	return points

## Luminance at each point, NAN where a pane or title covers it.
static func sample(image: Image, points: PackedVector2Array, cover: Array[Rect2]) -> PackedFloat32Array:
	var values := PackedFloat32Array()
	values.resize(points.size())
	for i in points.size():
		var point := points[i]
		var hidden := false
		for rect in cover:
			if rect.has_point(point):
				hidden = true
				break
		values[i] = NAN if hidden else image.get_pixel(int(point.x), int(point.y)).get_luminance()
	return values

static func median_of(values: PackedFloat32Array, indices: PackedInt32Array) -> float:
	var picked := PackedFloat32Array()
	for i in indices:
		if not is_nan(values[i]): picked.append(values[i])
	if picked.is_empty(): return NAN
	picked.sort()
	return picked[picked.size() >> 1]

static func mean_of(values: PackedFloat32Array, indices: PackedInt32Array) -> float:
	var sum := 0.0
	var n := 0
	for i in indices:
		if not is_nan(values[i]):
			sum += values[i]
			n += 1
	return sum / n if n > 0 else NAN

## Saves `image` with every pane and title blacked out: backdrop only.
func save_backdrop(image: Image, cover: Array[Rect2], name: String) -> void:
	var copy: Image = image.duplicate()
	for rect in cover:
		var area := Rect2i(rect).intersection(Rect2i(Vector2i.ZERO, copy.get_size()))
		if area.has_area(): copy.fill_rect(area, Color.BLACK)
	copy.save_png(evidence.path_join(name))

## One key, as a person types it: down and up through the window's input.
static func press_key(code: Key, unicode: int) -> void:
	for down in [true, false]:
		var event := InputEventKey.new()
		event.keycode = code
		event.physical_keycode = code
		event.unicode = unicode if down else 0
		event.pressed = down
		Input.parse_input_event(event)

func at_rest(host: Node) -> bool:
	return settled(host) and host.world.fx_typing == 0.0

func measure(host: Node, mode: String) -> void:
	phase(mode + ": preparing")
	var view: Control = host.workspace_view
	var world: Node = host.world
	if view.overview: view.show_main()
	var key: String = host.pane_focus
	var id: int = host.active_session_id
	if not check_valid(host.sessions.has(id), mode + ": fixture has a focused terminal"): return
	if not check_valid(await shell_ready(host.sessions[id].term), mode + ": fixture shell is quiet"): return
	host.focus_pane(key)
	# A fitted terminal can cover every sample in the workspace.
	view.overview = true
	view.navigation_zoom = 0.6
	view.navigation_center = view.canvas_size() * 0.5
	view._apply_navigation()
	if not check_valid(await until(func(): return at_rest(host), 20.0), mode + ": world and typing effects at rest"): return
	await create_timer(1.5).timeout

	var first := await frame_image(mode, true)
	var points := grid(view, first.get_size())
	var start_pose: Transform3D = world._scenery_cam.global_transform
	var start_rect: Vector4 = world.proj_rect
	var stable_camera := true
	var frames: Array = []
	var keyed_at := -1
	var deadline := 0
	var after := 0
	var peak := {"deviation": -1.0, "image": null, "cover": [], "frame": -1}
	var rest_values := PackedFloat32Array()
	var resting := NAN
	var started := Time.get_ticks_msec()
	var all := PackedInt32Array(range(points.size()))
	while true:
		var index := frames.size()
		if index == REST_FRAMES:
			rest_values.sort()
			resting = rest_values[rest_values.size() >> 1]
			keyed_at = Time.get_ticks_msec()
			deadline = keyed_at + int((world.fx_idle_after + world.fx_leave_duration * 4.0 + 3.0) * 1000.0)
			phase(mode + ": first key")
			press_key(KEY_A, "a".unicode_at(0))
		var image := await frame_image(mode, true)
		stable_camera = stable_camera and start_pose.is_equal_approx(world._scenery_cam.global_transform) and start_rect.is_equal_approx(world.proj_rect)
		var cover := covered(view)
		var values := sample(image, points, cover)
		var label := "rest"
		if keyed_at >= 0:
			var since: float = world.fx_time - world.fx_last_key
			if index == REST_FRAMES: label = "first-key"
			elif world.fx_typing > 0.0 and since < world.fx_idle_after: label = "typing"
			elif world.fx_typing > 0.0: label = "leave"
			else: label = "rest-after"
		var record := {"frame": index, "ms": Time.get_ticks_msec() - started,
			"since_key_ms": Time.get_ticks_msec() - keyed_at if keyed_at >= 0 else -1, "phase": label, "fx_typing": world.fx_typing, "camera_zoom": world.fx_cam_zoom,
			"world_awake": world.world_awake, "visible_median": median_of(values, all), "values": values}
		frames.append(record)
		if label == "rest": rest_values.append(record.visible_median)
		else:
			var deviation := absf(record.visible_median - resting)
			if deviation > peak.deviation:
				peak = {"deviation": deviation, "image": image, "cover": cover, "frame": index}
		if index == 0: save_backdrop(image, cover, mode + "-rest.png")
		if label == "first-key": save_backdrop(image, cover, mode + "-first-key.png")
		if label == "rest-after":
			after += 1
			if after == AFTER_FRAMES:
				save_backdrop(image, cover, mode + "-rest-after.png")
				break
		if keyed_at >= 0 and Time.get_ticks_msec() > deadline:
			break
	if peak.image != null: save_backdrop(peak.image, peak.cover, mode + "-peak.png")
	if mode == "still-camera": check(stable_camera, "Scenery pose and projection stay fixed")
	report(mode, frames, points.size())

## Medians over the points that no pane or title covered in any frame.
func report(mode: String, frames: Array, count: int) -> void:
	var clear := PackedByteArray()
	clear.resize(count)
	clear.fill(1)
	for f in frames:
		var values: PackedFloat32Array = f["values"]
		for i in count:
			if is_nan(values[i]): clear[i] = 0
	var stable := PackedInt32Array()
	for i in count:
		if clear[i] == 1: stable.append(i)
	var typed: Array = frames.filter(func(f): return f.phase != "rest")
	var peak_typing: float = typed.map(func(f): return f.fx_typing).max() if not typed.is_empty() else 0.0
	var reached_rest := frames.any(func(f): return f.phase == "rest-after")
	check_valid(peak_typing > .5, "%s: the first key reached the terminal and started typing (peak %.2f)" % [mode, peak_typing])
	var valid := check_valid(stable.size() >= 150, "%s: %d of %d backdrop points stay clear of panes in every frame" % [mode, stable.size(), count])
	var rows: Array = []
	for f in frames:
		var values: PackedFloat32Array = f["values"]
		var row: Dictionary = f.duplicate()
		row.erase("values")
		row.median = median_of(values, stable)
		row.mean = mean_of(values, stable)
		rows.append(row)
	var rest_medians := PackedFloat32Array(rows.filter(func(r): return r.phase == "rest").map(func(r): return r.median))
	var after_medians := PackedFloat32Array(rows.filter(func(r): return r.phase == "rest-after").map(func(r): return r.median))
	rest_medians.sort()
	after_medians.sort()
	var resting: float = rest_medians[rest_medians.size() >> 1] if not rest_medians.is_empty() else NAN
	var settled_after: float = after_medians[after_medians.size() >> 1] if not after_medians.is_empty() else NAN
	var largest_step := 0.0
	var step_at := -1
	var largest_deviation := 0.0
	var deviation_at := -1
	for i in rows.size():
		var deviation := absf(rows[i].median - resting)
		if deviation > largest_deviation:
			largest_deviation = deviation
			deviation_at = i
		if i > 0:
			var jump := absf(rows[i].median - rows[i - 1].median)
			if jump > largest_step:
				largest_step = jump
				step_at = i
	var summary := {"mode": mode, "points": count, "stable_points": stable.size(), "rest_median": resting,
		"rest_after_median": settled_after, "largest_deviation": largest_deviation,
		"largest_deviation_frame": deviation_at, "largest_step": largest_step, "largest_step_frame": step_at,
		"peak_typing": peak_typing, "reached_rest": reached_rest, "frames": rows}
	summaries.append(summary)
	FileAccess.open(evidence.path_join("typing-world-pixels.json"), FileAccess.WRITE).store_string(JSON.stringify(summaries, "\t"))
	print("%s: rest %.4f, after %.4f, largest deviation %.4f at frame %d (%s), largest step %.4f at frame %d (%s), %d frames" % [mode,
		resting, settled_after, largest_deviation, deviation_at, rows[deviation_at].phase if deviation_at >= 0 else "-",
		largest_step, step_at, rows[step_at].phase if step_at >= 0 else "-", rows.size()])
	if not valid: return
	check(reached_rest, "%s: typing eases back to rest within the run" % mode)
	check(absf(settled_after - resting) <= REST_RETURN, "%s: the backdrop returns to its resting brightness (rest %.4f, after %.4f)" % [mode, resting, settled_after])
	check(largest_step <= FRAME_STEP, "%s: no single-frame backdrop jump (largest %.4f at frame %d)" % [mode, largest_step, step_at])
	if mode == "still-camera":
		check(largest_deviation <= STILL_DEVIATION, "%s: typing keeps the backdrop brightness (largest deviation %.4f at frame %d)" % [mode, largest_deviation, deviation_at])
