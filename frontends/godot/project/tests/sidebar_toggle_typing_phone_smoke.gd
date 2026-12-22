extends "res://tests/sidebar_toggle_jump_smoke.gd"
## Cmd+B while typing in Main View, with the area a phone sized.
##
## Same fixture as sidebar_toggle_jump_smoke.gd (private server, real docked
## panels). A second client claims a phone-shaped Main area; this window
## follows the server (Follow Server), so its typing never takes the area
## back. Main View then letterboxes that area, and the navigation camera
## frames it, typing zoom, lean and framing included.
##
## It types into Main, presses a real Cmd+B once the typing has moved the
## camera, keeps typing through the slide, and records every drawn frame:
## the focused pane's corner and 100 px of it (as the other sidebar smokes),
## and the navigation camera's zoom, lean and pans. The window is never
## focused, so each frame reports pointer activity, as hovering does; only
## then does the world step its typing effects and cameras. The docks' refit used to reset
## that camera: its zoom snapped to exactly 1 and its lean to 0 in one frame,
## then eased back, so the pane's size and place jumped. No frame may do
## that, and neither the corner nor the 100 px may jump (JUMP_PX, JUMP_RATIO).
## Unit test: tests/unit/dock_refit_camera_test.gd.
## Run by tests/godot/test_sidebar_toggle_typing_phone.py.

const PHONE := Vector2(480, 860)
## Typing runs this long before Cmd+B and this long after it.
const TYPE_BEFORE_MS := 600
const TYPE_AFTER_MS := 500
const KEY_MS := 30
## How far typing must have moved the navigation camera before Cmd+B.
const TYPING_MOVED := 0.005
## A frame that keeps less than this share of the tilt was reset.
const TILT_KEPT_AFTER_RESET := 0.5


func run() -> void:
	var space: Control = await prepare()
	if space == null: return
	var transport: Node = host.session_backend.connection
	var phone: Node = await claim_phone(transport)
	if phone == null:
		quit(1)
		return
	# Follow Server: typing here leaves the phone's area in place.
	host.session_backend.set_fit_main_view(host, false)
	await settle()
	var fixed: bool = view.content_rect().size.is_equal_approx(PHONE) and not view.overview and view.uses_navigation_camera()
	if check(fixed, "Main View letterboxes the phone's area through the navigation camera (%s, overview %s)" % [view.content_rect(), view.overview]):
		judge_typing(await record_typing(space))
	phone.disconnect_remote()
	phone.queue_free()
	print("TYPING_PHONE_DONE")
	quit(0 if failures.is_empty() else 1)


## Types, presses Cmd+B mid-typing, and records each drawn frame until the
## slide is over, the typing has eased out and nothing moved for REST_MS.
func record_typing(space: Control) -> Array:
	var hidden: bool = not space.panels_hidden
	host.focus_pane(key)
	world.pointer_activity()
	await drawn_frame()
	var frames: Array = [typing_state(space)]
	var started: int = frames[0].ms
	var next_key := started
	var pressed_at := -1
	var letters := "echo typing during cmd b "
	var typed := 0
	var last_motion: float = frames[0].ms
	while frames[-1].ms - started < LIMIT_MS:
		# The private window is never focused. Pointer activity runs the
		# typing effects and both cameras, as for a focused or hovered window
		# (TerminalWorld: _fx_step); otherwise nothing types the camera.
		world.pointer_activity()
		var now := Time.get_ticks_msec()
		# Before Cmd+B typing goes on; after it, for TYPE_AFTER_MS more.
		var typing_until: int = started + LIMIT_MS
		if pressed_at >= 0: typing_until = int(frames[pressed_at].ms) + TYPE_AFTER_MS
		if now >= next_key and now < typing_until:
			type_key(letters[typed % letters.length()])
			typed += 1
			next_key = now + KEY_MS
		if pressed_at < 0 and now - started >= TYPE_BEFORE_MS:
			frames[0]["camera_before"] = frames[-1].camera
			press_toggle()
			pressed_at = frames.size()
			print("TYPING_PHONE pressed Cmd+B at frame %d after %d keys" % [pressed_at, typed])
		await drawn_frame()
		var state := typing_state(space)
		print_typing(frames.size(), frames[0], state)
		if motion(frames[-1], state) > MOVE: last_motion = state.ms
		frames.append(state)
		var resting: bool = pressed_at >= 0 and state.hidden == hidden and not state.sliding and now >= typing_until
		if resting and state.ms - last_motion > REST_MS: break
	frames[0]["pressed_at"] = pressed_at
	frames[0]["target_hidden"] = hidden
	return frames


## One key into the focused terminal, pressed and released.
func type_key(letter: String) -> void:
	var event := InputEventKey.new()
	event.keycode = OS.find_keycode_from_string(letter.to_upper()) if letter != " " else KEY_SPACE
	event.unicode = letter.unicode_at(0)
	for pressed in [true, false]:
		event.pressed = pressed
		root.push_input(event.duplicate())


## frame_state plus the navigation camera: whether it frames Main View, its
## zoom (eased and target), lean (eased and framing) and pans from the
## sheet's centre (eased and framing), as TerminalWorld reads them.
func typing_state(space: Control) -> Dictionary:
	var state := frame_state(space)
	var camera: Node = world.navigation_camera
	var centre: Vector2 = camera._viewport_size * .5 if camera != null else Vector2.ZERO
	state.camera = {"active": false} if camera == null else {"active": bool(world.navigation_camera_active),
		"zoom": float(camera.zoom), "target_zoom": float(camera.target_zoom), "tilt": Vector2(camera.tilt),
		"framing_tilt": Vector2(camera.framing_tilt), "pan": Vector2(camera.render_pan) - centre,
		"framing_pan": Vector2(camera.framing_pan) - centre}
	state.overview = view.overview
	return state


func print_typing(i: int, first: Dictionary, f: Dictionary) -> void:
	print("TYPING_PHONE %d +%dms hidden=%s sliding=%s overview=%s camera=%s pane=%s scale=%s main=%s" % [
		i, f.ms - first.ms, f.hidden, f.sliding, f.overview, f.camera, f.pane, f.scale, f.main])


## How far the camera's pose is from rest: zoom and lean in their own units,
## pans per 100 sheet pixels.
func typing_pose(camera: Dictionary) -> float:
	if not camera.get("active", false): return 0.0
	return maxf(maxf(absf(camera.zoom - 1.0), absf(camera.target_zoom - 1.0)),
		maxf(maxf(camera.tilt.length(), camera.framing_tilt.length()), maxf(camera.pan.length(), camera.framing_pan.length()) / 100.0))


## Frames where the typing tilt lost most of itself at once.
## TerminalCameraController.reset() zeroes the tilt, but the camera steps again
## before the frame is sampled, so the sample is never exactly at rest. Measured
## per frame: a reset keeps 7-15% of the tilt; easing keeps 94% or more.
func camera_resets(frames: Array, from: int) -> Array:
	var found := []
	for i in range(maxi(from, 1), frames.size()):
		var before: Dictionary = frames[i - 1].camera
		var after: Dictionary = frames[i].camera
		if not (before.get("active", false) and after.get("active", false)): continue
		var tilt: float = before.tilt.length()
		if tilt > TYPING_MOVED and after.tilt.length() < tilt * TILT_KEPT_AFTER_RESET:
			found.append(i)
	return found


func judge_typing(frames: Array) -> void:
	var first: Dictionary = frames[0]
	var pressed: int = first.pressed_at
	if not check(pressed > 0, "Cmd+B is sent while typing"): return
	var before: Dictionary = first.get("camera_before", {"active": false})
	check(before.get("active", false), "The navigation camera frames Main View when Cmd+B is pressed")
	check(typing_pose(before) > TYPING_MOVED, "Typing has moved the navigation camera before Cmd+B (%s)" % [before])
	check(frames.slice(pressed).any(func(f): return f.sliding), "The docks slide")
	check(frames[-1].hidden == first.target_hidden, "Cmd+B reaches Toggle Side Panels")
	check(frames.all(func(f): return not f.overview), "The view stays in Main View")
	check(frames.all(func(f): return f.pane.is_finite()), "The focused pane is drawn every frame")
	var resets := camera_resets(frames, pressed)
	check(resets.is_empty(), "The docks' refit keeps the typing camera (tilt reset at frames %s)" % [resets])
	var corner := jumps(frames)
	var sizes := SlideCurve.large_steps(frames.map(func(f): return f.scale), frames.map(func(f): return f.t), JUMP_PX, JUMP_RATIO) \
			.filter(func(step): return step.large and not step.hitch).map(step_line)
	print("TYPING_PHONE_METRICS frames=%d pressed=%d resets=%s largest_step=%s jumps=%s hitches=%s size_jumps=%s" % [
		frames.size(), pressed, resets, corner.largest if corner.largest else "none", corner.jumps, corner.hitches, sizes])
	check(corner.jumps.is_empty(), "The pane's corner never jumps (%s)" % ", ".join(corner.jumps))
	check(sizes.is_empty(), "The pane's 100 px never jump (%s)" % ", ".join(sizes))
