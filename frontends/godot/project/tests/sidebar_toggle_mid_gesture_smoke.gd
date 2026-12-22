extends "res://tests/sidebar_toggle_jump_smoke.gd"
## A zoom gesture started halfway through a Cmd+B slide takes effect at once
## and nothing snaps.
##
## Same fixture and per-frame sampling as sidebar_toggle_jump_smoke.gd. In
## Main View with the docks shown it sends a real Cmd+B (hide). When the
## docks' edges are halfway (their own position, not a clock), it sends
## GESTURE_STEPS real Cmd + two-finger scroll events (the trackpad zoom), one
## per drawn frame, over the focused pane.
##
## To tell an ignored gesture from a fixture fault, it counts the gesture
## events that reach the view's pointer (the signal WorkspaceView itself
## listens to) and the slide's overlay (which passes zooms on to the view),
## notes whether the overlay covers the point, and
## repeats one event at rest afterwards as a control.
##
## Checks on every drawn frame from the first gesture event on:
## - the content under the fingers stays under them (zoom about the pointer),
##   during the rest of the slide and after it. Mid-slide the pane shows
##   where tile_slide puts it, its contents at 1x from its shown corner, so
##   that content is the point at the same offset from the pane's corner as
##   shown (WorkspaceView.shown_rect), wherever the pane is shown next: a
##   pane that snapped back to its layout rect when navigation began, or a
##   zoom anchored on the layout point instead, moves it off the fingers;
## - the layout point the camera anchors (canvas_point_at) is reported;
## - the pane's corner never jumps, and stays put once everything rests;
## and that the gesture was not lost: the view left Main View, zoomed out.
## Run by tests/godot/test_sidebar_toggle_mid_gesture.py.

## Docks' slide progress (0 to 1, by their edges) at which the gesture starts.
const HALFWAY := 0.5
const GESTURE_STEPS := 6
## Scroll delta per event; WorkspaceView zooms by exp(-delta * 0.0024), so
## each step zooms out to about 0.89x and all of them to about 0.49x. One
## step (11%) is past the Main View detent's 8% release band
## (main_detent::DETENT_ZOOM_BAND), so the first event already leaves Main
## View rather than being held and released as a jump later.
const GESTURE_DELTA := 50.0
## One event's zoom, as WorkspaceView applies a Cmd+scroll: exp(-delta * 0.0024).
var STEP_RATIO := exp(-GESTURE_DELTA * 0.0024)
## An event's zoom ratio counts as one step within this relative tolerance.
const STEP_TOLERANCE := 0.005
## The point under the fingers may drift this far, in view pixels.
const ANCHOR_TOLERANCE := 2.0
## The gesture took effect: the terminal's 100 px shrank at least this much.
const MIN_ZOOM_OUT := 0.9


## Gesture events that reached the view's pointer, and the slide's overlay
## (which passes a zoom to the view directly, not through the pointer).
var delivered := 0
var overlay_seen := 0
## The content under the fingers: its offset from the focused pane's shown
## corner when the gesture began.
var content_offset := Vector2.INF


func run() -> void:
	var space: Control = await prepare()
	if space == null: return
	if not check(not space.panels_hidden and not view.overview, "Starts in Main View with the docks shown"):
		quit(1)
		return
	view.pointer.gui_input.connect(_count_gesture)
	var frames: Array = await record_gesture(space)
	var control: Dictionary = await control_gesture(frames[0].at)
	judge_gesture(frames, control)
	print("SIDEBAR_GESTURE_DONE")
	quit(0 if failures.is_empty() else 1)


func _count_gesture(event: InputEvent) -> void:
	if event is InputEventPanGesture: delivered += 1


func _count_overlay(event: InputEvent) -> void:
	if event is InputEventPanGesture: overlay_seen += 1


## How far the hiding docks' edges went, 0 to 1, in the slide's own
## coordinates: from its shown reservation (`_insets`) to its target; -1
## without a slide.
func slide_progress(space: Control) -> float:
	if not is_instance_valid(space._slide): return -1.0
	var start: Vector4 = space._slide._insets
	var span: Vector4 = space._slide._target - start
	if span.dot(span) < .0001: return -1.0
	return clampf((Vector4(space._slide._visual) - start).dot(span) / span.dot(span), 0.0, 1.0)


## Whether the slide's overlay would take a pointer event at `at` (view).
func overlay_covers(space: Control, at: Vector2) -> bool:
	if not is_instance_valid(space._slide) or space._slide.mouse_filter == Control.MOUSE_FILTER_IGNORE: return false
	return space._slide.get_global_rect().has_point(view.get_global_transform_with_canvas() * at)


## A real Cmd + two-finger scroll (Ctrl off macOS) at `at` (view pixels).
func zoom_event(at: Vector2) -> InputEventPanGesture:
	var event := InputEventPanGesture.new()
	event.position = view.get_global_transform_with_canvas() * at
	event.delta = Vector2(0, GESTURE_DELTA)
	event.meta_pressed = OS.get_name() == "macOS"
	event.ctrl_pressed = not event.meta_pressed
	return event


## Presses Cmd+B, starts the zoom gesture halfway through the slide and
## records each drawn frame until the view rests.
func record_gesture(space: Control) -> Array:
	await drawn_frame()
	var frames: Array = [gesture_state(space)]
	print_gesture(0, frames[0], frames[0])
	press_toggle()
	var sent := 0
	var steps: Array[float] = []
	var covered := false
	var delivered_before := delivered
	var first := -1
	var at := Vector2.INF
	var anchor := Vector2.INF
	var last_motion: float = frames[0].ms
	while frames[-1].ms - frames[0].ms < LIMIT_MS:
		if sent < GESTURE_STEPS and (sent > 0 or slide_progress(space) >= HALFWAY):
			if sent == 0:
				first = frames.size()
				# Over the focused pane as drawn, where the fingers rest for the
				# whole gesture.
				at = view.view_point(view.shown_rect(key).get_center())
				anchor = view.canvas_point_at(at)
				content_offset = anchor - view.shown_rect(key).position
				covered = overlay_covers(space, at)
				if is_instance_valid(space._slide): space._slide.gui_input.connect(_count_overlay)
				frames[-1].first_progress = slide_progress(space)
				print("SIDEBAR_GESTURE first event before frame %d, slide %.0f%%, at %s (layout %s), overlay covers it: %s" % [
					first, slide_progress(space) * 100.0, at, anchor, covered])
			# The view handles the event inside push_input: its zoom ratio
			# across the call is this event's effect.
			var before: float = view.navigation_zoom
			root.push_input(zoom_event(at), true)
			steps.append(float(view.navigation_zoom) / maxf(before, .0001))
			sent += 1
		await drawn_frame()
		var state := gesture_state(space)
		state.layout_under = view.view_point(anchor) if anchor.is_finite() else Vector2.INF
		state.under = view.view_point(view.shown_rect(key).position + content_offset) if content_offset.is_finite() else Vector2.INF
		print_gesture(frames.size(), frames[0], state)
		if motion(frames[-1], state) > MOVE: last_motion = state.ms
		frames.append(state)
		var resting: bool = sent == GESTURE_STEPS and state.hidden and not state.sliding \
				and not view.navigation_in_progress()
		if resting and state.ms - last_motion > REST_MS: break
	frames[0]["first"] = first
	frames[0]["at"] = at
	frames[0]["sent"] = sent
	frames[0]["covered"] = covered
	frames[0]["delivered"] = delivered - delivered_before
	frames[0]["overlay"] = overlay_seen
	frames[0]["steps"] = steps
	frames[0]["first_progress"] = frames[first - 1].get("first_progress", -1.0) if first > 0 else -1.0
	return frames


## Control: the same event at the same point, at rest after the slide.
## Returns whether it reached the pointer and whether the view zoomed.
func control_gesture(at: Vector2) -> Dictionary:
	if not at.is_finite(): return {"delivered": false, "zoomed": false}
	var before := delivered
	var zoom: float = view.navigation_zoom
	var was_overview: bool = view.overview
	root.push_input(zoom_event(at), true)
	for i in 3: await drawn_frame()
	var result := {"delivered": delivered > before, "zoomed": not is_equal_approx(view.navigation_zoom, zoom) or view.overview != was_overview}
	print("SIDEBAR_GESTURE control at rest: delivered %s, zoomed %s (zoom %.4f -> %.4f)" % [result.delivered, result.zoomed, zoom, view.navigation_zoom])
	return result


## frame_state plus the view's mode and zoom.
func gesture_state(space: Control) -> Dictionary:
	var state := frame_state(space)
	state.overview = view.overview
	state.zoom = view.navigation_zoom
	state.under = Vector2.INF
	state.layout_under = Vector2.INF
	state.progress = slide_progress(space)
	return state


func print_gesture(i: int, first: Dictionary, f: Dictionary) -> void:
	print("SIDEBAR gesture %d +%dms t=%.1f slide=%.1f progress=%.2f overview=%s zoom=%.4f hidden=%s sliding=%s pane=%s scale=%s under=%s layout_under=%s tiles=%s offset=%s map_error=%.2f" % [
		i, f.ms - first.ms, f.t - first.t, f.slide, f.progress, f.overview, f.zoom, f.hidden, f.sliding, f.pane, f.scale, f.under, f.layout_under, f.tiles, f.offset, f.map_error])


## The farthest the point under the fingers (`field`: the content, or the
## layout point the camera anchors) moved from them, and the frame.
func anchor_drift(frames: Array, field := "under") -> Array:
	var worst := [0.0, -1]
	var at: Vector2 = frames[0].at
	for i in range(maxi(frames[0].first, 1), frames.size()):
		var drift: float = frames[i][field].distance_to(at)
		if worst[1] < 0 or not (drift <= worst[0]): worst = [drift, i]
	return worst


## settle_drift from the frame after the last gesture event once the docks
## stopped too; -1 if that never happened.
func gesture_rest_drift(frames: Array) -> Array:
	var worst := [0.0, -1]
	var from: int = frames[0].first + GESTURE_STEPS
	for i in range(maxi(from, 1), frames.size()):
		if worst[1] < 0 and frames[i].sliding: continue
		var drift: float = frames[i].pane.distance_to(frames[-1].pane)
		if worst[1] < 0 or drift > worst[0]: worst = [drift, i]
	return worst


## How each event's zoom ratio reads: applied once (one STEP_RATIO), twice,
## or not at all; anything else is "other".
func step_kinds(steps: Array) -> Dictionary:
	var kinds := {"once": 0, "twice": 0, "ignored": 0, "other": 0}
	for ratio: float in steps:
		if absf(ratio / STEP_RATIO - 1.0) <= STEP_TOLERANCE: kinds.once += 1
		elif absf(ratio / (STEP_RATIO * STEP_RATIO) - 1.0) <= STEP_TOLERANCE: kinds.twice += 1
		elif absf(ratio - 1.0) <= STEP_TOLERANCE: kinds.ignored += 1
		else: kinds.other += 1
	return kinds


## Why the gesture had no effect, if it had none: the fixture cannot deliver
## it even at rest, the slide's overlay took it, or the view got it and
## ignored it.
func gesture_verdict(frames: Array, control: Dictionary, effective: bool) -> String:
	if effective: return "ok"
	if not control.delivered: return "fixture: the event does not reach the view's pointer even at rest"
	if not control.zoomed: return "fixture: the event reaches the pointer at rest but does not zoom"
	var kinds := step_kinds(frames[0].steps)
	if kinds.once + kinds.twice + kinds.other == 0 and frames[0].delivered + frames[0].overlay > 0:
		return "product: %d of %d events reached the view or the slide's overlay and none zoomed" % [frames[0].delivered + frames[0].overlay, frames[0].sent]
	if frames[0].delivered == 0 and frames[0].overlay == 0:
		return "product: taken before the view and its overlay during the slide (overlay covers the point: %s)" % frames[0].covered
	if frames[0].delivered == 0:
		return "product: the slide's overlay took %d of %d events and the view did not zoom" % [frames[0].overlay, frames[0].sent]
	return "product: %d of %d events reached the view during the slide and it did not zoom" % [frames[0].delivered, frames[0].sent]


func judge_gesture(frames: Array, control: Dictionary) -> void:
	const LABEL := "gesture"
	var last: Dictionary = frames[-1]
	print("SIDEBAR_TIMING %s %s" % [LABEL, timing(frames)])
	var first: int = frames[0].first
	if not check(first > 0 and frames[0].sent == GESTURE_STEPS, "The zoom gesture is sent during the slide (%d of %d events)" % [frames[0].sent, GESTURE_STEPS]): return
	var progress: float = frames[0].first_progress
	check(progress >= HALFWAY and progress < 0.8 and frames[first].sliding,
		"The gesture starts halfway through the slide (%.0f%% of the docks' travel; still sliding after it: %s)" % [progress * 100.0, frames[first].sliding])
	check(last.hidden and not last.sliding, "Cmd+B hides the docks and the slide ends")
	check(frames.all(func(f): return f.pane.is_finite()), "The focused pane is drawn every frame")
	check_mapping(frames, LABEL)
	# Not lost: the view left Main View and zoomed out with the fingers.
	var shrink: float = last.scale.x / maxf(frames[first - 1].scale.x, .01)
	var effective: bool = last.overview and shrink <= MIN_ZOOM_OUT
	var verdict := gesture_verdict(frames, control, effective)
	var kinds := step_kinds(frames[0].steps)
	var ratios := PackedStringArray()
	for ratio: float in frames[0].steps: ratios.append("%.4f" % ratio)
	print("SIDEBAR_GESTURE verdict: %s; zoom steps (each should be %.4f): [%s] = %d applied once, %d twice, %d ignored, %d other; events seen at the view's pointer %d, at the slide's overlay %d" % [
		verdict, STEP_RATIO, ", ".join(ratios), kinds.once, kinds.twice, kinds.ignored, kinds.other, frames[0].delivered, frames[0].overlay])
	if not check(control.delivered and control.zoomed, "Control: the same gesture at rest reaches the view and zooms"): return
	if not check(effective, "The gesture takes effect (Overview %s, terminal scale %.2fx; %s)" % [last.overview, shrink, verdict]): return
	check(kinds.once == GESTURE_STEPS, "Each of the %d zoom events applies exactly once (%d once, %d twice, %d ignored, %d other)" % [
		GESTURE_STEPS, kinds.once, kinds.twice, kinds.ignored, kinds.other])
	var anchored := anchor_drift(frames)
	var layout_anchored := anchor_drift(frames, "layout_under")
	var jumped := jumps(frames)
	var rested := gesture_rest_drift(frames)
	print("SIDEBAR_METRICS %s anchor_drift=%.2f@%d layout_anchor_drift=%.2f@%d rest_drift=%.2f@%d scale=%.3fx largest_step=%s hitches=%s" % [
		LABEL, anchored[0], anchored[1], layout_anchored[0], layout_anchored[1], rested[0], rested[1], shrink, jumped.largest if jumped.largest else "none", jumped.hitches])
	check(anchored[0] <= ANCHOR_TOLERANCE, "The content under the fingers stays under them (%.2f px off at frame %d)" % [anchored[0], anchored[1]])
	check(jumped.jumps.is_empty(), "The pane's top-left corner never jumps (%s)" % ", ".join(jumped.jumps))
	check(rested[1] >= 0, "The gesture and the slide end while recorded")
	check(rested[0] <= SETTLE_TOLERANCE, "The pane stays put once the gesture and slide end (%.2f px from its end at frame %d)" % [rested[0], rested[1]])
