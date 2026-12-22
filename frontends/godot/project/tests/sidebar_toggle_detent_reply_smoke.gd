extends "res://tests/sidebar_toggle_jump_smoke.gd"
## Cmd+B in Overview, a zoom that snaps into Main View, and a zoom out again
## before the server answers the area that snap claimed: the panes change
## size once, at the snap, and nothing moves when the answer comes.
##
## Same fixture as sidebar_toggle_jump_smoke.gd (private server, real docked
## panels). Two rounds: a Cmd+wheel zoom with the docks hiding, then a
## trackpad pinch with them showing. Each round zooms out of Main View,
## sends a real Cmd+B (the docks slide; the panes keep the area applied
## before), then zooms toward Main View as it lands on the docks' new area
## (the real wheel and pinch entry points; the detent snaps, Main View lays
## the panes out in this window's area and claims it). In the same step,
## before any network message is read, a zoom out leaves Main View, and an
## unrelated refresh lays the panes out while the claim is unanswered.
##
## Right after that refresh, and on every drawn frame until the answer has
## arrived and nothing moved for REST_MS, it records each pane's layout rect
## and where the focused pane's corner and 100 px of it are drawn. The
## refresh must keep the layout the snap made, and every frame must match
## it: no pane changes size or place, on screen or in the layout.
## Unit tests: navigated_claim_reply_test.gd, navigated_area_reply_test.gd.
## Run by tests/godot/test_sidebar_toggle_detent_reply.py.

## The zoom out of Main View before Cmd+B, and the one after the snap.
const AWAY := 0.7
const LEAVE := 0.8
## Layout rects may differ by this much (logical pixels) between frames.
const LAYOUT_TOLERANCE := 0.5


func run() -> void:
	var space: Control = await prepare()
	if space == null: return
	for setup in [{"label": "wheel-hide", "hidden": true, "gesture": "wheel"},
			{"label": "pinch-show", "hidden": false, "gesture": "pinch"}]:
		var frames: Array = await record_round(space, setup)
		if frames.is_empty(): break
		judge_round(frames, setup.label)
		view.fit_to_main_area()
		await settle(true)
	print("DETENT_REPLY_DONE")
	quit(0 if failures.is_empty() else 1)


## One round; returns its frames (frames[0] holds the round's facts), or
## [] when the setup could not reach the state it measures.
func record_round(space: Control, setup: Dictionary) -> Array:
	var label: String = setup.label
	var backend: RefCounted = host.session_backend
	var off_centre := view.size * .5 + Vector2(120, -60)
	view.zoom_workspace(AWAY, off_centre)
	await settle(false)
	if not check(view.overview, "%s: a zoom leaves Main View" % label): return []
	press_toggle()
	var slid := func(): return not is_instance_valid(space._slide) and space.panels_hidden == setup.hidden
	if not check(await wait_for(slid, 5.0), "%s: Cmd+B slides the docks (hidden %s)" % [label, space.panels_hidden]): return []
	await settle(false)
	var held: Rect2 = view.content_rect()
	var landing_area: Rect2 = view._landing_content_rect()
	if not check(not _same_rect(held, landing_area), "%s: navigated, the panes keep the area applied before Cmd+B (%s, Main View lands on %s)" % [
			label, held, landing_area]): return []
	var idle := func(): return backend.layout_settled(host)
	if not check(await wait_for(idle, 5.0), "%s: nothing is in flight before the snap" % label): return []
	await drawn_frame()
	var before: Dictionary = reply_state(space)
	print_reply(label, -1, before, before)
	# Toward Main View as it lands: a zoom about `at` ends on it exactly.
	var landing: Dictionary = view._detent_landing()
	var target: Vector2 = Vector2(landing.main.center) + Vector2(landing.shift)
	var goal: float = landing.main.zoom
	var start: Vector2 = view.navigation_center
	var zoom: float = view.navigation_zoom
	var at: Vector2 = view.size * .5 + (target - start) / (1.0 / zoom - 1.0 / goal)
	match setup.gesture:
		"wheel":
			view.wheel_zoom(log(goal / zoom) / log(1.15), at)
			for step in 240:
				if not view._main_nav.wheel_active(): break
				view._advance_wheel_zoom(1.0 / 60.0)
		"pinch":
			view.pinch_workspace(at, at, goal / zoom)
	var snapped: bool = not view.overview
	var snap_area: Rect2 = view.content_rect()
	var snap_rects: Dictionary = view.pane_rects.duplicate()
	var claimed: bool = not backend.layout_settled(host)
	# Same step: no network message has been read since the snap.
	view.zoom_workspace(LEAVE, off_centre)
	var left: bool = view.overview
	view.refresh()
	var unanswered: bool = not backend.layout_settled(host)
	print("DETENT_REPLY %s snapped=%s snap_area=%s claimed=%s left=%s unanswered=%s laid=%s server=%s" % [
		label, snapped, snap_area, claimed, left, unanswered, view.content_rect(), held])
	check(snapped, "%s: the %s snaps into Main View" % [label, setup.gesture])
	check(_same_rect(snap_area, landing_area), "%s: Main View lays out the docks' area (%s)" % [label, snap_area])
	check(claimed, "%s: the snap claims it" % label)
	if not check(left and unanswered, "%s: the zoom out leaves Main View before the answer (left %s, unanswered %s)" % [label, left, unanswered]):
		return []
	# Sampled before any frame: what the refresh laid out with the claim
	# unanswered. Every drawn frame after it is compared with it.
	var frames: Array = [reply_state(space)]
	frames[0]["snap_rects"] = snap_rects
	print_reply(label, 0, frames[0], frames[0])
	var last_motion: float = frames[0].ms
	while frames[-1].ms - frames[0].ms < LIMIT_MS:
		await drawn_frame()
		var state := reply_state(space)
		print_reply(label, frames.size(), frames[0], state)
		if motion(frames[-1], state) > MOVE or layout_motion(frames[-1], state) > LAYOUT_TOLERANCE: last_motion = state.ms
		frames.append(state)
		if state.answered and state.ms - last_motion > REST_MS: break
	frames[0]["landing"] = landing_area
	return frames


## frame_state plus every pane's layout rect and whether the area edit
## this window sent has been answered (applied, its terminals here).
func reply_state(space: Control) -> Dictionary:
	var state := frame_state(space)
	state.rects = view.pane_rects.duplicate()
	state.answered = host.session_backend.layout_settled(host)
	state.overview = view.overview
	return state


## The largest change of any pane's layout rect between two frames.
func layout_motion(a: Dictionary, b: Dictionary) -> float:
	var worst := 0.0
	for pane in a.rects:
		if not b.rects.has(pane): return INF
		var from: Rect2 = a.rects[pane]
		var to: Rect2 = b.rects[pane]
		worst = maxf(worst, maxf(from.position.distance_to(to.position), from.end.distance_to(to.end)))
	return worst if a.rects.size() == b.rects.size() else INF


func print_reply(label: String, i: int, first: Dictionary, f: Dictionary) -> void:
	print("DETENT_REPLY %s %d +%dms answered=%s overview=%s main=%s pane=%s scale=%s layout_step=%.2f" % [
		label, i, f.ms - first.ms, f.answered, f.overview, f.main, f.pane, f.scale, layout_motion(first, f)])


func judge_round(frames: Array, label: String) -> void:
	var first: Dictionary = frames[0]
	var last: Dictionary = frames[-1]
	var snap := layout_motion({"rects": first.snap_rects}, first)
	check(snap <= LAYOUT_TOLERANCE, "%s: leaving keeps the layout Main View laid out at the snap (%.2f)" % [label, snap])
	check(not first.answered, "%s: the first sample is before the answer" % label)
	check(last.answered, "%s: the server answers within %d ms" % [label, LIMIT_MS])
	check(frames.all(func(f): return f.overview), "%s: the view stays navigated" % label)
	check(frames.all(func(f): return f.pane.is_finite()), "%s: the focused pane is drawn every frame" % label)
	var layout := [0.0, 0]
	var screen := [0.0, 0]
	var scale := [0.0, 0]
	for i in frames.size():
		var step := layout_motion(first, frames[i])
		if step > layout[0]: layout = [step, i]
		var moved: float = frames[i].pane.distance_to(first.pane)
		if moved > screen[0]: screen = [moved, i]
		var grown: float = frames[i].scale.distance_to(first.scale)
		if grown > scale[0]: scale = [grown, i]
	print("DETENT_REPLY_METRICS %s frames=%d layout=%.2f@%d screen=%.2f@%d scale=%.2f@%d" % [
		label, frames.size(), layout[0], layout[1], screen[0], screen[1], scale[0], scale[1]])
	check(layout[0] <= LAYOUT_TOLERANCE, "%s: no pane changes its layout rect while the answer comes (%.2f at frame %d)" % [label, layout[0], layout[1]])
	check(screen[0] <= SETTLE_TOLERANCE, "%s: the focused pane stays put on screen (%.2f px at frame %d)" % [label, screen[0], screen[1]])
	check(scale[0] <= SCALE_TOLERANCE, "%s: and keeps its size on screen (%.2f px at frame %d)" % [label, scale[0], scale[1]])
	check(_same_rect(last.main, first.landing), "%s: the panes end in the docks' area the server applied (%s, expected %s)" % [label, last.main, first.landing])


## Whole logical pixels, as the server stores areas.
func _same_rect(a: Rect2, b: Rect2) -> bool:
	return a.position.distance_to(b.position) < 1.0 and a.end.distance_to(b.end) < 1.0
