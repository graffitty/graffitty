extends "res://tests/unit/test_case.gd"
## The frame that crosses idle_after eases its typing part toward the typing
## frame and only its idle part toward rest (typing_camera::typing_steps), so
## one late 50 ms frame from 1.49 s lands where five 10 ms frames do.
const Controller := preload("res://scenes/TerminalCameraController.gd")
const Effects := preload("res://scenes/Effects.gd")
const Motion := preload("res://scenes/CameraMotion.gd")

## presets/flat.conf's behaviour.
const IDLE_AFTER := 1.5
const ENTER := 0.8
const LEAVE := 2.5
const VIEWPORT := Vector2(1200, 800)

## TerminalWorld's typing camera without a scene: _fx_present, the once per
## frame part, is recorded instead of drawn.
class World extends "res://scenes/TerminalWorld.gd":
	var presented: Array[float] = []
	var counted: CountedControl
	func _floating() -> bool: return false
	func _sheet_size() -> Vector2: return VIEWPORT
	func _fx_present(dt: float, _pane_px: Vector2) -> void: presented.append(dt)

## Records the whole-frame effect weight steps.
class CountedControl extends "res://scenes/EffectControl.gd":
	var steps: Array[float] = []
	func advance(dt: float, enter: float, leave: float) -> void:
		steps.append(dt)
		super(dt, enter, leave)


## A world typed into at 0 s and stepped to 1.49 s in 10 ms frames, with a
## fixed typing zoom of 1.6.
func _typed_world() -> World:
	var world := World.new()
	world.fx_cfg = Effects.new()
	world.fx_cfg.set_option("scene.camera", "zoom_mode", "typing")
	world.fx_cfg.states["typing"] = {"camera.zoom": 1.6}
	world.fx_idle_after = IDLE_AFTER
	world.fx_enter_duration = ENTER
	world.fx_leave_duration = LEAVE
	world.fx_mat = ShaderMaterial.new()
	world.counted = CountedControl.new()
	world.effect_control = world.counted
	world.fx_time = 0.0
	world.fx_last_key = 0.0
	for i in 149: world._fx_step(0.01)
	world.presented.clear()
	world.counted.steps.clear()
	return world


func _free(world: World) -> void:
	world.fx_camera.free()
	world.free()


func test_one_late_frame_across_idle_after_lands_where_five_short_frames_do() -> void:
	var late := _typed_world()
	var short := _typed_world()
	var before := late.fx_typing
	expect(late.fx_camera.was_typing and before > 0.999 and late.fx_camera.zoom > 1.05,
		"1.49 s after the key the camera still frames typing: zoom %.4f" % late.fx_camera.zoom)
	late._fx_step(0.05)
	for i in 5: short._fx_step(0.01)
	expect(not late.fx_camera.was_typing and not short.fx_camera.was_typing, "Both end the frame idle")
	expect(absf(late.fx_typing - short.fx_typing) < 1e-6,
		"Typing factor: %.6f after one 50 ms frame, %.6f after five 10 ms" % [late.fx_typing, short.fx_typing])
	# 10 ms more typing, then only the 40 ms past idle_after leave it; all
	# 50 ms toward rest gave 0.8706.
	var typed := before + (1.0 - before) * (1.0 - pow(2.0, -10.0 * 0.01 / ENTER))
	expect(absf(late.fx_typing - typed * pow(2.0, -10.0 * 0.04 / LEAVE)) < 1e-6,
		"40 ms of the leave ramp, not 50: %.6f" % late.fx_typing)
	expect(absf(late.fx_camera.zoom - short.fx_camera.zoom) < 1e-5,
		"Zoom: %.6f against %.6f" % [late.fx_camera.zoom, short.fx_camera.zoom])
	expect(late.fx_camera.pan.distance_to(short.fx_camera.pan) < 1e-3
		and late.fx_camera.render_pan.distance_to(short.fx_camera.render_pan) < 1e-3,
		"Pan: %s against %s" % [late.fx_camera.render_pan, short.fx_camera.render_pan])
	_free(late)
	_free(short)


func test_the_crossing_frame_presents_and_counts_its_time_once() -> void:
	var world := _typed_world()
	var clock := world.fx_time
	world._fx_step(0.05)
	expect(world.presented == [0.05], "One presentation of the whole frame: %s" % [world.presented])
	expect(world.counted.steps == [0.05], "Effect weights advance by the frame once: %s" % [world.counted.steps])
	expect(is_equal_approx(world.fx_time - clock, 0.05), "The clock advances by the frame once: %.6f" % (world.fx_time - clock))
	_free(world)


## typing_steps: a frame with no time still takes one step, typing while
## before idle_after, so a same-tick redraw never ends typing for a moment.
func test_a_frame_with_no_time_keeps_typing() -> void:
	var world := _typed_world()
	var zoom := world.fx_camera.zoom
	var typing := world.fx_typing
	world._fx_step(0.0)
	expect(world.fx_camera.was_typing and world.fx_typing == typing, "Still typing after a zero-length frame")
	expect(world.fx_camera.zoom == zoom, "A zero-length frame keeps the camera: %.6f -> %.6f" % [zoom, world.fx_camera.zoom])
	expect(world.presented == [0.0], "It still presents once: %s" % [world.presented])
	_free(world)


## The adaptive projection advances at the render query, after the frame's
## steps. Its crossing frame's typing part eases toward the last typing fit
## (the controller's lead); only the rest eases toward rest.
func test_the_adaptive_projection_eases_the_crossing_frame_like_short_frames() -> void:
	var base := Motion.pose(Vector3.ZERO, Vector3.FORWARD, Vector3.UP, Vector4(-.5, -.5, 1, 1))
	var fit := Motion.pose(Vector3(2, 1, 0), Vector3.FORWARD, Vector3.UP, Vector4(-1, -1, 2, 2))
	var project := func(frames: Array) -> Dictionary:
		var c := Controller.new()
		c.reset(VIEWPORT)
		c.adaptive_enabled = true
		c.adaptive_target = Vector3(600, 400, 1.2)
		for i in 60:
			c.advance(.01, VIEWPORT * .5, VIEWPORT, Vector2.ONE, 1, 0, 0, 0, true, .5)
			c.project(base, fit)
		for frame in frames:
			for step in frame: c.advance(step[0], VIEWPORT * .5, VIEWPORT, Vector2.ONE, 1, 0, 0, 0, step[1], .5)
			c.project(base, fit if c.was_typing else base)
		var result: Dictionary = c.project(base, base)
		c.free()
		return result
	var late: Dictionary = project.call([[[.01, true], [.04, false]]])
	var short: Dictionary = project.call([[[.01, true]], [[.01, false]], [[.01, false]], [[.01, false]], [[.01, false]]])
	var whole: Dictionary = project.call([[[.05, false]]])
	var rect_gap := func(a: Dictionary, b: Dictionary) -> float: return (a.rect - b.rect).length()
	expect(rect_gap.call(late, short) < 1e-5, "Lens: %s against %s" % [late.rect, short.rect])
	expect(late.transform.origin.distance_to(short.transform.origin) < 1e-5,
		"Eye: %s against %s" % [late.transform.origin, short.transform.origin])
	expect(rect_gap.call(whole, short) > rect_gap.call(late, short) * 10.0,
		"All 50 ms toward rest lands elsewhere: %s" % [whole.rect])


## A reset, a navigation takeover or a resume drops the crossing frame's lead
## with the time it was part of: the next projection never eases toward the
## typing fit of before.
func test_projection_resets_drop_the_crossing_lead() -> void:
	var drops := {
		"reset_projection": func(c: Controller) -> void: c.reset_projection(),
		"take_over_navigation": func(c: Controller) -> void: c.take_over_navigation(),
		"resume_projection": func(c: Controller) -> void: c.resume_projection(),
		"reset": func(c: Controller) -> void: c.reset(VIEWPORT),
	}
	for name in drops:
		var c := Controller.new()
		c.reset(VIEWPORT)
		c.advance(.01, VIEWPORT * .5, VIEWPORT, Vector2.ONE, 1, 0, 0, 0, true, .5)
		c.advance(.04, VIEWPORT * .5, VIEWPORT, Vector2.ONE, 1, 0, 0, 0, false, .5)
		expect(c._projection_lead_dt > 0.0, "%s: the crossing frame keeps a lead" % name)
		drops[name].call(c)
		expect(c._projection_lead_dt == 0.0 and c._projection_dt == 0.0, "%s drops the lead and its time" % name)
		c.free()
