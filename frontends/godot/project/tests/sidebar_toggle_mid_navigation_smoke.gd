extends "res://tests/sidebar_toggle_jump_smoke.gd"
## Cmd+B while the view zooms back to Main View lands without a jump.
##
## Same fixture and per-frame sampling as sidebar_toggle_jump_smoke.gd. From
## Overview at rest, with the docks shown, it starts Fit to Main View (the
## real WorkspaceView entry point), then sends a real Cmd+B LEAD_SECONDS
## before the zoom lands, so the docks are still sliding when it does. The
## press is timed from the zoom's own elapsed time, not the wall clock.
##
## Each drawn frame records where the focused pane's top-left corner is
## drawn (view_point, including a 3D world's sheet_offset). From Cmd+B on,
## the corner must follow the path the zoom and the slide make together
## (SlideCurve.navigation_residuals, from the shared math). A large step is
## only uneven frame timing when both its frames are on that path; anything
## else is a jump. The terminal's scale must only grow toward Main View, and
## once the zoom and the slide have both ended the corner must stay put on
## the new Main fit.
## Run by tests/godot/test_sidebar_toggle_mid_navigation.py.

## Cmd+B is sent this long before the zoom to Main View lands; the docks'
## slide lasts up to 200 ms (motion::DockSlide), so it is still running.
const LEAD_SECONDS := 0.1


func run() -> void:
	var space: Control = await prepare()
	if space == null: return
	view.show_overview()
	await settle(false)
	var ready: bool = view.overview and not space.panels_hidden and not view.navigation_in_progress()
	if not check(ready, "Starts in Overview at rest with the docks shown (overview %s, hidden %s)" % [view.overview, space.panels_hidden]):
		quit(1)
		return
	var frames: Array = await record_navigation(space)
	judge_navigation(frames)
	print("SIDEBAR_NAV_DONE")
	quit(0 if failures.is_empty() else 1)


## Starts Fit to Main View, presses Cmd+B LEAD_SECONDS before it lands, and
## records each drawn frame until Main View rests with the docks hidden.
func record_navigation(space: Control) -> Array:
	const LABEL := "navigate"
	await drawn_frame()
	var frames: Array = [navigation_state(space)]
	print_navigation(0, frames[0], frames[0])
	view.fit_to_main_area()
	var pressed_at := -1
	var last_motion: float = frames[0].ms
	while frames[-1].ms - frames[0].ms < LIMIT_MS:
		var tween: Tween = view._inspect_tween
		if pressed_at < 0 and tween != null and tween.is_running() \
				and tween.get_total_elapsed_time() >= view._inspection.seconds() - LEAD_SECONDS:
			press_toggle()
			pressed_at = frames.size()
			# The slide's start and target insets, for its length and travel.
			if is_instance_valid(space._slide):
				frames[0]["slide_from"] = space._slide._visual
				frames[0]["slide_to"] = space._slide._target
			print("SIDEBAR_NAV pressed Cmd+B at frame %d, %.0f ms into a %.0f ms zoom" % [
				pressed_at, tween.get_total_elapsed_time() * 1000.0, view._inspection.seconds() * 1000.0])
		await drawn_frame()
		var state := navigation_state(space)
		print_navigation(frames.size(), frames[0], state)
		if motion(frames[-1], state) > MOVE: last_motion = state.ms
		frames.append(state)
		var resting: bool = pressed_at >= 0 and state.hidden and not state.sliding and not state.zooming \
				and not state.overview and not view.navigation_in_progress() and state.error < 1.0
		if resting and state.ms - last_motion > REST_MS: break
	frames[0]["pressed_at"] = pressed_at
	frames[0]["label"] = LABEL
	frames[0]["centre"] = view.size * 0.5
	frames[0]["sheet_slides"] = view._world_slides_sheet()
	return frames


## frame_state plus whether the zoom to Main View runs and the view's mode.
func navigation_state(space: Control) -> Dictionary:
	var state := frame_state(space)
	var tween: Tween = view._inspect_tween
	state.zooming = tween != null and tween.is_running()
	state.overview = view.overview
	return state


func print_navigation(i: int, first: Dictionary, f: Dictionary) -> void:
	print("SIDEBAR navigate %d +%dms t=%.1f slide=%.1f clock=%.1f zooming=%s overview=%s hidden=%s sliding=%s pane=%s scale=%s offset=%s map_error=%.2f error=%.2f" % [
		i, f.ms - first.ms, f.t - first.t, f.slide, f.clock, f.zooming, f.overview, f.hidden, f.sliding, f.pane, f.scale, f.offset, f.map_error, f.error])


## The largest drop in the terminal's 100 px from one frame to the next,
## and the frame: zooming in to Main View only ever grows it.
func scale_drop(frames: Array) -> Array:
	var worst := [0.0, 0]
	for i in range(1, frames.size()):
		var drop: Vector2 = frames[i - 1].scale - frames[i].scale
		var value := maxf(drop.x, drop.y) if drop.is_finite() else INF
		if value > worst[0]: worst = [value, i]
	return worst


## settle_drift, from the first frame where neither the zoom nor the slide
## runs; -1 if that never happened.
func rest_drift(frames: Array) -> Array:
	var worst := [0.0, -1]
	var pressed: int = frames[0].pressed_at
	for i in range(maxi(pressed, 1), frames.size()):
		if worst[1] < 0 and (frames[i].zooming or frames[i].sliding): continue
		var drift: float = frames[i].pane.distance_to(frames[-1].pane)
		if worst[1] < 0 or drift > worst[0]: worst = [drift, i]
	return worst


## Where the corner belongs from Cmd+B on (SlideCurve.navigation_residuals):
## the zoom from the first frame's to the last's, the slide between the
## docks' insets at Cmd+B, Main View's corner resting where it ends. Returns
## per-frame residuals (-1: no known path) and the worst [px, frame].
func navigation_path(frames: Array) -> Dictionary:
	var first: Dictionary = frames[0]
	var last: Dictionary = frames[-1]
	var from: Vector4 = first.get("slide_from", first.insets)
	var to: Vector4 = first.get("slide_to", last.insets)
	var path := {"start_zoom": first.scale.x / 100.0, "end_zoom": last.scale.x / 100.0, "rest": last.pane,
		"travel": Vector2(from.x - to.x, from.z - to.z), "centre": first.centre,
		"sheet_slides": first.sheet_slides, "seconds": SlideCurve.seconds(from, to)}
	var residual := SlideCurve.navigation_residuals(frames.map(func(f): return f.pane), frames.map(func(f): return f.scale.x / 100.0),
		frames.map(func(f): return f.clock), frames.map(func(f): return not f.zooming and not f.overview), first.pressed_at, path)
	var worst := [0.0, -1]
	var unknown := 0
	for i in range(maxi(first.pressed_at, 0), residual.size()):
		if residual[i] < 0.0: unknown += 1
		elif residual[i] > worst[0] or worst[1] < 0: worst = [residual[i], i]
	return {"residual": residual, "worst": worst, "unknown": unknown}


func judge_navigation(frames: Array) -> void:
	const LABEL := "navigate"
	var last: Dictionary = frames[-1]
	print("SIDEBAR_TIMING %s %s" % [LABEL, timing(frames)])
	var pressed: int = frames[0].pressed_at
	if not check(pressed >= 0, "Cmd+B is sent while the view zooms to Main View"): return
	check(frames[pressed].zooming, "Cmd+B lands mid-zoom (frame %d)" % pressed)
	check(last.hidden, "Cmd+B reaches Toggle Side Panels")
	check(frames.slice(pressed).any(func(f): return f.sliding), "The docks slide")
	check(frames.slice(pressed).any(func(f): return f.sliding and not f.zooming), "The docks are still sliding when the zoom lands")
	check(not last.overview and not last.zooming and not last.sliding and last.ms - frames[0].ms < LIMIT_MS,
		"The view lands in Main View and rests")
	check(frames.all(func(f): return f.pane.is_finite()), "The focused pane is drawn every frame")
	check_mapping(frames, LABEL)
	var jumped := jumps(frames)
	var drop := scale_drop(frames)
	var rested := rest_drift(frames)
	var path := navigation_path(frames)
	var kinds := SlideCurve.classify(large_steps(frames), path.residual, CURVE_TOLERANCE)
	var geometric: Array = kinds.geometric.map(step_line)
	print("SIDEBAR_METRICS %s scale_drop=%.2f@%d rest_drift=%.2f@%d largest_step=%s hitches=%s" % [
		LABEL, drop[0], drop[1], rested[0], rested[1], jumped.largest if jumped.largest else "none", jumped.hitches])
	print("SIDEBAR_NAV_PATH %s worst=%.2f@%d unknown_frames=%d timing=%s geometric=%s" % [
		LABEL, path.worst[0], path.worst[1], path.unknown, kinds.timing.map(step_line), geometric])
	check(path.worst[0] <= CURVE_TOLERANCE, "From Cmd+B on, the corner follows the zoom and slide's path (%.2f px off at frame %d)" % path.worst)
	check(geometric.is_empty(), "The pane's top-left corner never jumps (%s)" % ", ".join(geometric))
	check(drop[0] <= SCALE_TOLERANCE, "The terminal only grows toward Main View (100 px shrank %.2f px at frame %d)" % [drop[0], drop[1]])
	check(rested[1] >= 0, "The zoom and the slide end while recorded")
	check(rested[0] <= SETTLE_TOLERANCE, "The pane stays put once the zoom and slide end (%.2f px from its end at frame %d)" % [rested[0], rested[1]])
	check(last.error < 1.0, "The camera ends on the new Main fit (%.2f px off)" % last.error)
