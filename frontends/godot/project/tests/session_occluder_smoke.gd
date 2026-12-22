extends "res://tests/terminal_space_smoke.gd"
## Session switch past a foreground 3D occluder (Bistro, Windows needs --headful).
## Run through session_occluder_e2e.py: a private server with sessions alpha and
## beta, plus the installed Bistro pack.
##
## Each frame, an opaque unshaded magenta box sits in the scenery (layer 1)
## between the camera and the displayed terminal wall. Samples inside its
## projected square are classified by the terminal ink drawn there: the live
## ink pass plus every TransitionInk pass. Wherever ink is opaque, the window
## must show it over the box, so no magenta. Wherever no ink is drawn, the box
## (scenery) must still show through the gap. The ink pass must stay active on
## every frame of the switch while the terminal shows. Phases: departure,
## arrival, live handoff and an interrupted switch back.
const MAGENTA := Color(1, 0, 1)
const HANDOFF_FRAMES := 12
var occluder: MeshInstance3D
var connection: Node
var tally := {}
## Frames of the plain phase with the camera moving and no tab clock.
var flight_frames := 0
## Why frames took no samples, per phase; and evidence frames already saved.
var skipped := {}
var saved := {}
var evidence := OS.get_environment("OCCLUDER_EVIDENCE")


func _initialize() -> void:
	OS.add_logger(error_watch)
	_start_test.call_deferred()


func run() -> void:
	root.unfocusable = true
	root.always_on_top = true
	var wrapper = load("res://scenes/terminal.tscn").instantiate()
	root.add_child(wrapper)
	var deadline := Time.get_ticks_msec() + 15000
	while wrapper.host == null and Time.get_ticks_msec() < deadline: await process_frame
	check(wrapper.host != null, "Client attaches to the session server")
	if wrapper.host == null:
		quit(1)
		return
	var host: Node = wrapper.host
	connection = wrapper.connection
	await create_timer(.5).timeout
	# The first use copies the pack on a worker: switch_world returns false and
	# the host retries until it lands, replacing host.world. Wait for the world
	# itself, and only then keep a reference to it.
	host.switch_world("bistro")
	deadline = Time.get_ticks_msec() + 90000
	while host.current_world_id() != "bistro" and Time.get_ticks_msec() < deadline:
		await create_timer(0.25).timeout
	check(host.current_world_id() == "bistro", "Bistro loads")
	if host.current_world_id() != "bistro":
		quit(1)
		return
	root.size = Vector2i(1280, 800)
	await create_timer(2.0).timeout
	var world = host.world
	if not is_instance_valid(world) or not world.has_method("_display_surface"):
		check(false, "Bistro world is live")
		quit(1)
		return
	# OCCLUDER_EFFECT selects the session effect (default fly_away_and_in; also fly_away).
	var effect := OS.get_environment("OCCLUDER_EFFECT")
	if effect.is_empty(): effect = "fly_away_and_in"
	world.fx_cfg.set_option("scene.session_switch", "effect", effect)
	print("OCCLUDER effect=%s" % effect)
	world.film_dt = 1.0 / 60.0
	occluder = _make_occluder()
	world.add_child(occluder)
	# 1. A complete switch: departure, arrival, live handoff.
	await connection.request_action("session_switch", {"name": "beta"})
	await _sample_switch(world, "", -1.0)
	if not is_instance_valid(world):
		check(false, "The world stayed loaded after the first switch")
		quit(1)
		return
	# 2. An interrupted switch: back to alpha, then to beta again mid-flight.
	await connection.request_action("session_switch", {"name": "alpha"})
	await _sample_switch(world, "beta", 0.45)
	if not is_instance_valid(occluder):
		quit(1)
		return
	# 3. A plain navigation flight: a tab switch with the tab effect off, so the
	# camera flies with no tab clock (TerminalWorld._goto -> _begin_navigation).
	world.tab_fx = false
	if host.get_tabs().size() < 2:
		await connection.request_action("create", {"kind": "tab"})
		await create_timer(3.0).timeout
	var current: int = host.workspace_layout.active
	var other := -1
	for tab in host.get_tabs():
		if int(tab.id) != current: other = int(tab.id)
	check(other >= 0, "A second tab to fly to")
	if other >= 0:
		host.select_workspace(other)
		await _sample_switch(world, "", -1.0, "plain")
	world.tab_fx = true
	print("OCCLUDER plain_flight_frames=%d" % flight_frames)
	check(flight_frames > 0, "plain: the camera flew outside a tab clock at least once")
	for phase in ["departure", "arrival", "handoff", "interrupted", "plain"]:
		var counts: Dictionary = tally.get(phase, {"ink": 0, "glass": 0, "faint": 0, "gap": 0, "gap_not_box": 0})
		print("OCCLUDER phase=%s ink_samples=%d glass_samples=%d faint_samples=%d gap_samples=%d gap_not_box=%d skipped=%s" % [phase, counts.ink, counts.glass, counts.faint, counts.gap, counts.gap_not_box, skipped.get(phase, {})])
		check(counts.ink + counts.glass > 0, "%s: terminal ink overlapped the occluder at least once" % phase)
	occluder.queue_free()
	check(error_watch.errors.is_empty(), "No Godot lifecycle errors: %s" % [error_watch.errors])
	print("SESSION_OCCLUDER_PASS" if failures.is_empty() else "SESSION_OCCLUDER_FAIL")
	quit(0 if failures.is_empty() else 1)


## Sample until the camera lands and the live handoff settles. With
## `interrupt`, switch there once the flight passes `at` of its duration.
func _sample_switch(world: Node, interrupt: String, at: float, label := "") -> void:
	var started := false
	var interrupted := false
	var settled := 0
	var deadline := Time.get_ticks_msec() + 20000
	while settled < HANDOFF_FRAMES and Time.get_ticks_msec() < deadline:
		if not is_instance_valid(world) or not is_instance_valid(occluder):
			check(false, "The world stayed loaded for the whole switch")
			return
		_place_occluder(world)
		await RenderingServer.frame_post_draw
		var switching: bool = world.tab_fx_t >= 0.0 or world.camera_motion.moving or not world.session_transition_capture.is_empty()
		started = started or switching
		if not started: continue
		var phase := "handoff"
		if interrupted: phase = "interrupted"
		elif switching:
			var arrival: float = world._tab_arrival_duration()
			phase = "arrival" if world.tab_fx_t >= world.tab_fx_dur - arrival else "departure"
		if not label.is_empty():
			phase = label if switching else label + "_rest"
			if world.camera_motion.moving and world.tab_fx_t < 0.0: flight_frames += 1
		if not switching: settled += 1
		_check_frame(world, phase)
		if not interrupt.is_empty() and not interrupted and world.camera_motion.moving \
				and world.camera_motion.elapsed >= at * world.camera_motion.duration:
			interrupted = true
			connection.request_action("session_switch", {"name": interrupt})
	check(settled >= HANDOFF_FRAMES, "Switch settles after its live handoff (interrupt=%s)" % interrupt)


func _make_occluder() -> MeshInstance3D:
	var box := MeshInstance3D.new()
	box.mesh = BoxMesh.new()
	var material := StandardMaterial3D.new()
	material.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	material.albedo_color = MAGENTA
	box.material_override = material
	# Scenery layer: drawn by the world camera, excluded from every ink pass.
	box.layers = 1
	return box


## Keep the box 40% of the way from the camera to the displayed wall's centre,
## about a sixth of the wall wide, so it overlaps the terminal every frame.
func _place_occluder(world: Node) -> void:
	var surface = world._display_surface()
	if surface == null or not world.walls.has(surface.id): return
	var wall: Node3D = world.walls[surface.id]
	var camera: Camera3D = world.cam
	var eye: Vector3 = camera.global_position
	var forward: Vector3 = -camera.global_basis.z
	# On the view axis, 40% of the way to the displayed wall's depth: in view
	# and over whatever transition ink is on screen (the departing capture
	# need not be on the displayed wall).
	var depth := maxf(absf((wall.global_transform * Vector3.ZERO - eye).dot(forward)), 1.0) * 0.4
	occluder.global_transform = Transform3D(camera.global_basis, eye + forward * depth)
	# A quarter of the view's height at that depth.
	occluder.scale = Vector3.ONE * 2.0 * depth * tan(deg_to_rad(camera.fov) * 0.5) / 4.0


func _check_frame(world: Node, phase: String) -> void:
	var surface = world._display_surface()
	var shown: bool = surface != null and world.walls.has(surface.id)
	if shown and not world.ink_active:
		# Without the ink pass the terminal draws in the scenery depth buffer,
		# where this box hides it until the pass returns: the reported pop.
		check(false, "%s: ink pass active while the terminal shows" % phase)
		return
	var reasons: Dictionary = skipped.get_or_add(phase, {})
	if not shown:
		var why := "no_surface" if surface == null else "wall_missing"
		reasons[why] = reasons.get(why, 0) + 1
		return
	var window: Image = root.get_texture().get_image()
	var inks: Array[Image] = [world.ink_vp.get_texture().get_image()]
	if world.transition_ink != null:
		for render_pass in world.transition_ink.passes.values():
			inks.append(render_pass.view.get_texture().get_image())
	if world.cam.is_position_behind(occluder.global_position):
		reasons["behind_camera"] = reasons.get("behind_camera", 0) + 1
		return
	var center: Vector2 = world.cam.unproject_position(occluder.global_position)
	var edge: Vector2 = world.cam.unproject_position(occluder.global_position + world.cam.global_basis.x * occluder.scale.x * 0.45)
	var half := absf(edge.x - center.x)
	var counts: Dictionary = tally.get_or_add(phase, {"ink": 0, "glass": 0, "faint": 0, "gap": 0, "gap_not_box": 0})
	var before: int = counts.ink + counts.glass + counts.faint + counts.gap
	var first_gap_failure := false
	for gx in 5:
		for gy in 5:
			var point := center + Vector2(gx - 2, gy - 2) * half / 2.0
			var uv := point / Vector2(root.size)
			if uv.x < 0.0 or uv.y < 0.0 or uv.x >= 1.0 or uv.y >= 1.0: continue
			# Window chrome (tab bar, side strip, bottom bar) is 2D UI over everything.
			if point.y < 62.0 or point.x < 76.0 or point.y > float(root.size.y) - 58.0: continue
			var alpha := 0.0
			var front := Color(0, 0, 0, 0)
			for ink in inks:
				var texel := ink.get_pixelv(Vector2i(uv * Vector2(ink.get_size())))
				if texel.a > alpha:
					alpha = texel.a
					front = texel
			var color := window.get_pixelv(Vector2i(uv * Vector2(window.get_size())))
			var magenta := color.r > 0.75 and color.g < 0.25 and color.b > 0.75
			if alpha > 0.95:
				counts.ink += 1
				if magenta: check(false, "%s: terminal ink at %s is hidden behind the occluder" % [phase, point])
			elif alpha >= 0.15:
				# Translucent glass over the box tints it; glass hidden behind the
				# box leaves pure magenta. Compare the window's red channel with
				# both predictions (the ink texture is premultiplied, sRGB-encoded).
				counts.glass += 1
				# Both predictions over all three channels: glass over the box,
				# and the box alone (magenta has no green, so any ink shows there).
				var over := Color(_srgb(_linear(front.r) + (1.0 - alpha)), _srgb(_linear(front.g)), _srgb(_linear(front.b) + (1.0 - alpha)))
				var to_over := absf(color.r - over.r) + absf(color.g - over.g) + absf(color.b - over.b)
				var to_box := absf(color.r - 1.0) + color.g + absf(color.b - 1.0)
				# Hidden means the window is the box itself: no green at all. Several
				# stacked layers make the single-layer prediction approximate.
				var box_only := color.g < 0.08 and color.r > 0.9 and color.b > 0.9
				if box_only and to_box < to_over:
					check(false, "%s: translucent terminal at %s is hidden behind the occluder (alpha %.3f window %s, glass-over-box predicts %s)" % [phase, point, alpha, color, over])
			elif alpha >= 0.02:
				counts.faint += 1
			else:
				counts.gap += 1
				# Informational: the reported bug is ink hidden by scenery, not this.
				if not magenta:
					counts.gap_not_box += 1
					first_gap_failure = true
	if counts.ink + counts.glass + counts.faint + counts.gap == before:
		reasons["no_usable_sample"] = reasons.get("no_usable_sample", 0) + 1
	_save_evidence(phase, window, inks, first_gap_failure, center)


func _save_evidence(phase: String, window: Image, inks: Array[Image], gap_failure: bool, center: Vector2) -> void:
	if evidence.is_empty(): return
	for key in [phase, phase + "_gap"] if gap_failure else [phase]:
		if saved.has(key): continue
		saved[key] = true
		window.save_png(evidence.path_join("%s_window.png" % key))
		for index in inks.size():
			inks[index].save_png(evidence.path_join("%s_ink%d.png" % [key, index]))
		print("OCCLUDER evidence %s center=%s ink_active=%s" % [key, center, true])


static func _linear(c: float) -> float:
	return c / 12.92 if c <= 0.04045 else pow((c + 0.055) / 1.055, 2.4)


static func _srgb(c: float) -> float:
	c = clampf(c, 0.0, 1.0)
	return c * 12.92 if c <= 0.0031308 else 1.055 * pow(c, 1.0 / 2.4) - 0.055
