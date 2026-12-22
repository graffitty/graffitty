extends "res://tests/unit/test_case.gd"
## Cmd+B during Fit To Main View refreshes the docks once in its frame.
##
## The frame of that Cmd+B, as Godot runs it (SceneTree.process):
## 1. input: ListDockSpace reserves the docks (set_dock_insets);
## 2. the deferred calls queued so far run;
## 3. the process pass: the dock slide (process priority -1) samples its
##    first frame (set_slide_insets), then this view (_process);
## 4. the deferred calls queued in the pass run; then the tweens step.
## The refresh set_dock_insets queued used to run at 2 and the slide's at 4:
## two refreshes and two graph syncs in one frame (interrupt-toggle-main and interrupt-late-main, flat_3d_dock_slide_interrupt
## _smoke.gd --interrupt-graph). Now it waits for this view's _process and
## runs once at 4, with the slide's first frame, before the zoom steps.
##
## The view runs outside the tree (tests/run.gd), so set_slide_insets cannot
## queue its refresh: the slide's request is _queue_dock_refresh(false), as
## set_slide_insets makes it inside the tree. The GPU smoke checks the drawn
## frame end to end (at most one graph sync per frame).
const Lens := preload("res://tests/unit/world_lens_navigation_test.gd")
const View := preload("res://scenes/WorkspaceView.gd")
const DOCKS := Vector4(308, 48, 0, 36)


## Records each dock refresh (the docks and slide it laid out) and the
## deferred dock refreshes, which flush() runs as the engine's flush would.
class SlideView extends Lens.LensView:
	var refreshes: Array = []
	var deferred := 0
	func refresh() -> void: refreshes.append([dock_insets, _slide_insets])
	func _defer_dock_refresh() -> void: deferred += 1
	func flush() -> void:
		while deferred > 0:
			deferred -= 1
			_run_dock_refresh()


## A view zoomed out from Main View at `from` with Cmd+B to `to`, then three
## frames into Fit To Main View, processing (as _animate_inspection sets).
func _zooming(lens: Lens, from: Vector4, to: Vector4) -> SlideView:
	var view := SlideView.new()
	view.size = Lens.VIEWPORT
	view.dock_insets = from
	var host := Lens.LensHost.new()
	var world := Lens.LensWorld.new()
	world.host = host
	world.fx_enabled = false
	host.workspace_view = view
	host.world = world
	view.host = host
	view.server_area = view.workspace_region().layout_rect()
	var shown: Array = lens._zoomed_out(view, "fixture", to, true, 0.85)
	lens._start_fit(view, Lens.Mode.CLAIM, shown)
	for frame in range(1, 4):
		lens._zoom_step(view, frame)
		lens._refresh_navigated(view)
	view.flush()
	view.refreshes.clear()
	view.set_process(true)
	return view


func _done(lens: Lens, view: SlideView) -> void:
	failures.append_array(lens.failures)
	lens._free(view)


## Steps 1-4 of a frame with the slide at `sample`; `toggle` (step 1) if valid.
func _frame(view: SlideView, sample: Vector4, toggle := Callable()) -> void:
	if toggle.is_valid(): toggle.call()
	view.flush()
	view._slide_insets = sample
	view._queue_dock_refresh(false)
	view._take_held_dock_refresh()
	view.flush()


func test_cmd_b_during_the_zoom_refreshes_the_docks_once_in_its_frame() -> void:
	for case in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		var lens: Lens = Lens.new()
		# Zoomed out, Cmd+B to case[1]; Fit To Main View; Cmd+B back to case[0].
		var back: Vector4 = case[0]
		var view := _zooming(lens, case[0], case[1])
		var label := "%s to %s, back during the zoom" % case
		var first: Vector4 = Vector4(case[1]).lerp(back, 0.01)
		expect(view.overview and view._zooming_to_main(), "%s: fixture: zooming to Main View" % label)
		_frame(view, first, func():
			view.hold_camera_docks()
			view.set_dock_insets(back))
		expect(view.refreshes.size() == 1, "%s: one dock refresh in the Cmd+B's frame (%d: %s)" % [label, view.refreshes.size(), view.refreshes])
		if not view.refreshes.is_empty():
			expect(view.refreshes[-1] == [back, first], "%s: it lays out the new docks with the slide's first frame (%s)" % [label, view.refreshes[-1]])
		expect(not view._dock_refresh_after_process and view._dock_refresh == View.DOCK_IDLE, "%s: nothing stays queued" % label)
		# Each later slide frame refreshes once, as before.
		var second: Vector4 = Vector4(case[1]).lerp(back, 0.1)
		_frame(view, second)
		expect(view.refreshes.size() == 2 and view.refreshes[-1] == [back, second],
				"%s: the next slide frame refreshes once (%s)" % [label, view.refreshes])
		_done(lens, view)


## No process pass this frame (processing stopped first): the held refresh
## still runs before the draw (frame_pre_draw), once.
func test_a_held_dock_refresh_still_runs_before_the_draw() -> void:
	var lens: Lens = Lens.new()
	var view := _zooming(lens, DOCKS, Vector4.ZERO)
	view.hold_camera_docks()
	view.set_dock_insets(DOCKS)
	view.flush()
	expect(view.refreshes.is_empty(), "Cmd+B during the zoom waits for the process pass (%s)" % [view.refreshes])
	expect(RenderingServer.frame_pre_draw.is_connected(view._run_held_dock_refresh), "The draw runs it otherwise")
	view.set_process(false)
	view._run_held_dock_refresh()
	view._run_held_dock_refresh()
	expect(view.refreshes.size() == 1 and view.refreshes[0][0] == DOCKS, "It refreshes once with the new docks (%s)" % [view.refreshes])
	_done(lens, view)


## Not zooming, a dock change queues its refresh at once, as before.
func test_cmd_b_outside_a_zoom_queues_at_once() -> void:
	for overview in [false, true]:
		var view := SlideView.new()
		view.size = Lens.VIEWPORT
		view.overview = overview
		view.dock_insets = DOCKS
		view.set_process(true)
		view.set_dock_insets(Vector4.ZERO)
		expect(view.deferred == 1 and not view._dock_refresh_after_process,
				"%s: the dock refresh is deferred at once (%d deferred)" % ["navigated" if overview else "Main View", view.deferred])
		view.free()
