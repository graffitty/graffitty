extends "res://tests/unit/test_case.gd"
## Zoom To Main and the other fits step on the dock slide's clock
## (motion::SlideClock through WorkspaceView._pace_inspection): steady frames
## run the tween exactly as Godot did, and a late frame advances it by at
## most one paced frame instead of the whole stall (a 217 px corner step at
## an 80 ms stall before).
##
## tests/run.gd runs cases before the tree is ready, so each frame here is
## the order SceneTree uses: every node's _process (the pacing), then the
## tween's step by the same dt (Tween.custom_step). The GPU smoke measures
## the drawn camera.
const View := preload("res://scenes/WorkspaceView.gd")
const FRAME := 1.0 / 60.0
const EXACT := 1e-5


## A view whose fit is a bare 0.3 s tween, outside the tree.
func _view() -> View:
	var view := View.new()
	var tree: SceneTree = Engine.get_main_loop()
	view._inspect_tween = tree.create_tween()
	view._inspect_tween.tween_method(func(_progress: float): pass, 0.0, 1.0, view._inspection.seconds())
	view._inspect_clock_from = -1.0
	return view


## One frame: the view paces, then the tween steps; the tween's step.
func _frame(view: View, dt: float) -> float:
	var before := view._inspect_tween.get_total_elapsed_time()
	view._pace_inspection(dt)
	view._inspect_tween.custom_step(dt)
	return view._inspect_tween.get_total_elapsed_time() - before


func _free(view: View) -> void:
	view._inspect_tween.kill()
	view.free()


func test_steady_frames_step_the_fit_as_before() -> void:
	for hz: float in [30.0, 60.0, 120.0]:
		var view := _view()
		var dt := 1.0 / hz
		var worst := 0.0
		var frames := int(0.25 * hz)
		for i in frames:
			worst = maxf(worst, absf(_frame(view, dt) - dt))
		expect(worst <= EXACT, "%d Hz: every step is the frame's dt (worst %.7f s off)" % [hz, worst])
		# Speed 1 as measured: the fit is exactly as far as its frames' time.
		var elapsed := view._inspect_tween.get_total_elapsed_time()
		expect(absf(elapsed - frames * dt) <= EXACT * frames, "%d Hz: the fit ran in step with the frames (%.6f s over %.6f s)" % [hz, elapsed, frames * dt])
		_free(view)


## The frame that starts a fit steps by Godot's dt, as before; the clock
## counts from there.
func test_the_first_step_stays_godots() -> void:
	var view := _view()
	var first := _frame(view, 0.05)
	expect(absf(first - 0.05) <= EXACT, "The first step is its frame's dt (%.4f s)" % first)
	var second := _frame(view, FRAME)
	expect(absf(second - FRAME) <= EXACT, "The next frame steps its dt from there (%.4f s)" % second)
	_free(view)


func test_a_stall_advances_the_fit_one_paced_frame() -> void:
	var view := _view()
	# The same frames on the shared clock: the step a stalled frame may take.
	var reference: RefCounted = ClassDB.instantiate("SlideClock")
	reference.start(0.0)
	var wall := 0.0
	_frame(view, FRAME)
	for i in 6:
		wall += FRAME
		reference.tick(wall)
		_frame(view, FRAME)
	var before: float = reference.elapsed()
	wall += 0.08
	var allowed: float = reference.tick(wall) - before
	var stalled := _frame(view, 0.08)
	expect(absf(stalled - allowed) <= EXACT and stalled < 0.04, "An 80 ms frame steps the shared clock's %.1f ms (%.1f ms)" % [allowed * 1000.0, stalled * 1000.0])
	var after := _frame(view, FRAME)
	expect(absf(after - FRAME) <= EXACT, "The next frame steps its dt; the stall is dropped, not replayed (%.1f ms)" % (after * 1000.0))
	expect(view._inspect_tween.is_running(), "The fit is still in flight after the stall")
	_free(view)


## A finished fit leaves pacing alone (the view stops processing then).
func test_no_pacing_without_a_running_fit() -> void:
	var view := _view()
	for i in 40:
		if not view._inspecting(): break
		_frame(view, FRAME)
	expect(not view._inspecting(), "The fit finished")
	view._pace_inspection(FRAME)
	view._inspect_tween = null
	view._pace_inspection(FRAME)
	expect(not view._inspecting(), "No fit: nothing to pace")
	view.free()
