extends "res://tests/session_effects_smoke.gd"
## Cmd+B during a pane header drag: the pane stays where the pointer holds it
## and the drag ends on its release. Cases cross a held or moving pointer with
## a release after or during the slide, hiding and showing the docks.
## Controls repeat each drag with no Cmd+B (the same frames: CONTROL_FRAMES
## stand in for the slide), so the step a release takes by itself (the drop
## settling) is told apart from what the slide adds. Every case records the
## first frame after the release (SIDEBAR_DRAG_RELEASE).
## Last, with tiling off, floating-* drop a free window mid-slide (hiding and
## showing, pointer held still or moving): the first frame after the release
## shows it where it was dropped, moved only by the docks' step that frame;
## it then rides the docks' area with no second shift, and rests where it was
## dropped less the docks' remaining travel, as laid out.
##
## Input goes through the window (root.push_input): GUI capture, the slide's
## pointer-stopping layer and WorkspaceView._forward_pointer, as a mouse does.
##
## Run with tests/godot/test_graph_dock_slide_sync.py --smoke pane-drag.
## Exit 0 pass, 1 fail, 2 cannot judge. Writes pane-drag-dock-slide.json to
## GRAFFITTY_TEST_EVIDENCE: per frame the pointer, the pane's drawn corner, the
## drift from the grab and the sheet offset. A release must drop the window's
## layout rect where the pointer holds it.

const HostActions := preload("res://scenes/HostActions.gd")
const ListDockSpace := preload("res://scenes/ListDockSpace.gd")
## Screen px the pane may part from where the pointer grabbed it.
const ANCHOR_PX := 2.0
## Pointer travel that starts the drag (WorkspacePane needs more than 6 px).
const START_STEPS := [Vector2(0, 4), Vector2(0, 8), Vector2(0, 12)]
## Pointer travel per frame while it moves during the slide.
const STEP := Vector2(2, 1)
## A mid-slide release lets go on this frame of the slide.
const RELEASE_FRAME := 8
const TAIL_FRAMES := 4
## A control's stand-in for the slide: frames of motion::DockSlide's 200 ms at 60 Hz.
const CONTROL_FRAMES := 12
const LIMIT_FRAMES := 240

var trace: Array = []
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var _host: Node
var _view: Control
var _space: Control
var _pointer := Vector2.ZERO
## Case label -> the drawn pane's step on the first frame after the release.
var _release_steps := {}

## Where the view draws a canvas point, in the window's viewport.
func on_window(view_local: Vector2) -> Vector2:
	return _view.get_global_transform_with_canvas() * view_local

## The pane's drawn top-left corner in the window: its rect as shown
## (WorkspaceView.shown_rect; the held pane is not mapped through tile_slide).
func drawn_corner(key: String) -> Vector2:
	if not _view.pane_rects.has(key): return Vector2.INF
	return on_window(_view.view_point(_view.shown_rect(key).position))

## A point on the pane's title that starts a header drag, in the window.
func title_point(key: String) -> Vector2:
	var title: Variant = _view.pane_titles.get(key)
	if title != null and is_instance_valid(title) and title.visible:
		return on_window(_view.title_screen_rect(title).get_center())
	var pane: Control = _view.panes.get(key)
	if pane == null or not is_instance_valid(pane.handle) or not pane.handle.is_visible_in_tree(): return Vector2.INF
	return on_window(_view.view_point(pane.handle.get_global_rect().get_center()))

func send_button(down: bool) -> void:
	var event := InputEventMouseButton.new()
	event.button_index = MOUSE_BUTTON_LEFT
	event.pressed = down
	event.button_mask = MOUSE_BUTTON_MASK_LEFT if down else 0
	event.position = _pointer
	event.global_position = _pointer
	root.push_input(event, true)

func send_motion(to: Vector2, held: bool) -> void:
	var event := InputEventMouseMotion.new()
	event.position = to
	event.global_position = to
	event.relative = to - _pointer
	event.button_mask = MOUSE_BUTTON_MASK_LEFT if held else 0
	_pointer = to
	root.push_input(event, true)

## The rectangle a release now drops (the moving window's layout rect) against
## where the pointer holds the window on the sheet as drawn, in layout px.
func drop_error(key: String) -> float:
	var group: Dictionary = _host.workspace_layout.tab(_host.workspace_layout.containing(key))
	var item: Dictionary = _host.workspace_layout.find(group.get("tree", {}), key)
	var pane: Control = _view.panes.get(key)
	if item.is_empty() or pane == null: return INF
	var held: Vector2 = _view.layout_point(_view.pointer_screen) - pane.grab_offset()
	return (item.get("rect", Rect2()) as Rect2).position.distance_to(held)

## Nothing of the drag is left: no moving pane, held press, transfer or app drag.
func drag_state(key: String) -> Dictionary:
	var pane: Control = _view.panes.get(key)
	return {"moving": _view.moving, "pressed": pane != null and pane._pressed, "dragging": pane != null and pane._dragging,
			"transfer": pane != null and pane._transfer, "app_drag": not _host.application.drag.is_empty(), "held": _view._held}

func drag_ended(state: Dictionary) -> bool:
	return state.moving.is_empty() and not state.pressed and not state.dragging and not state.transfer and not state.app_drag and state.held == 0

## The terminal pane with a title the pointer can grab, nearest the content's
## top-left corner (it rides the docks' edge).
func grab_pane() -> String:
	var best := ""
	for key in _view.pane_rects:
		if not _host.is_terminal_pane(key) or not title_point(key).is_finite(): continue
		var rect: Rect2 = _view.pane_rects[key]
		if best.is_empty() or rect.position.x + rect.position.y < _view.pane_rects[best].position.x + _view.pane_rects[best].position.y:
			best = key
	return best

## One drag across one Cmd+B. `moves`: the pointer moves every slide frame;
## `release_during`: it lets go on RELEASE_FRAME instead of after the slide.
## `toggle` false: a control, the same drag with no Cmd+B.
## Returns false when it cannot be judged.
func drag_case(label: String, moves: bool, release_during: bool, toggle := true) -> bool:
	var key := grab_pane()
	if key.is_empty():
		check(false, "%s: a terminal pane title to grab" % label)
		return false
	_pointer = title_point(key)
	send_motion(_pointer, false)
	await process_frame
	send_button(true)
	var origin := _pointer
	for step in START_STEPS:
		await process_frame
		send_motion(origin + step, true)
	await RenderingServer.frame_post_draw
	var started := drag_state(key)
	check(started.moving == key and started.pressed and started.dragging, "%s: the header drag starts (%s)" % [label, started])
	if started.moving != key:
		send_button(false)
		return false
	# Where the pointer holds the pane, on screen.
	var grab := _pointer - drawn_corner(key)
	if toggle:
		HostActions.run(_host, "ToggleSidePanels")
		if not is_instance_valid(_space._slide):
			check(false, "%s: Cmd+B starts a dock slide" % label)
			send_button(false)
			return false
	var worst_held := 0.0
	var worst_frame := -1
	var drop := INF
	var unmapped := []
	var released_at := -1
	var after_release: Dictionary = {}
	# Reported, not judged: how far the drawn pane moves on the first frame
	# after the release (mid-slide, a dropped window rides the docks' area).
	var held_corner := Vector2.INF
	var release_step := -1.0
	var released := {}
	var transfer_frames := []
	var frame := 0
	var quiet := 0
	while quiet < TAIL_FRAMES and frame < LIMIT_FRAMES:
		await RenderingServer.frame_post_draw
		frame += 1
		var sliding := is_instance_valid(_space._slide) if toggle else frame <= CONTROL_FRAMES
		var state := drag_state(key)
		var corner := drawn_corner(key)
		# The frame just drawn shows the pane for the pointer sent before it.
		var drift := ((_pointer - corner) - grab).length() if released_at < 0 else -1.0
		if released_at < 0: held_corner = corner
		elif release_step < 0.0 and frame == released_at + 1 and held_corner.is_finite():
			release_step = corner.distance_to(held_corner)
			released = release_frame(label, key, frame, held_corner, corner)
		if released_at < 0 and drift > worst_held:
			worst_held = drift
			worst_frame = frame
		if state.transfer or state.app_drag: transfer_frames.append(frame)
		# The measured corner uses drawn_sheet_offset(); the canvas drew with
		# _mapped_sheet_offset. Equal, or this frame's corner is not what was drawn.
		if not _view.drawn_sheet_offset().is_equal_approx(_view._mapped_sheet_offset): unmapped.append(frame)
		trace.append({"case": label, "frame": frame, "sliding": sliding, "pointer": [_pointer.x, _pointer.y],
				"corner": [corner.x, corner.y], "drift": drift, "state": state, "tile_slide": _view.tile_slide != null,
				"sheet_offset": [_view.drawn_sheet_offset().x, _view.drawn_sheet_offset().y],
				"edges": [_space._slide._visual.x, _space._slide._visual.z] if is_instance_valid(_space._slide) else [], "overview": _view.overview})
		if released_at >= 0 and after_release.is_empty() and frame >= released_at + 1:
			after_release = state
		if released_at < 0 and ((release_during and frame == RELEASE_FRAME) or (not release_during and not sliding and quiet + 1 >= TAIL_FRAMES)):
			drop = drop_error(key)
			send_button(false)
			released_at = frame
		elif released_at < 0 and moves:
			send_motion(_pointer + STEP, true)
		quiet = 0 if sliding else quiet + 1
	if released_at < 0:
		drop = drop_error(key)
		send_button(false)
		released_at = frame
	await RenderingServer.frame_post_draw
	if after_release.is_empty(): after_release = drag_state(key)
	if released.is_empty() and held_corner.is_finite():
		var corner := drawn_corner(key)
		release_step = corner.distance_to(held_corner)
		released = release_frame(label, key, released_at + 1, held_corner, corner)
	_release_steps[label] = release_step
	# A stuck drag would follow a pointer that moves with no button held.
	var resting: Rect2 = _view.pane_rects.get(key, Rect2())
	send_motion(_pointer + Vector2(40, 30), false)
	await RenderingServer.frame_post_draw
	await RenderingServer.frame_post_draw
	var followed: bool = not _view.pane_rects.get(key, Rect2()).position.is_equal_approx(resting.position)
	print("%s: %d frames, released on frame %d%s, worst drift %.2f px on frame %d, drop error %.2f px, release step %.2f px, transfer frames %s" % [
			label, frame, released_at, " (mid-slide)" if release_during else "", worst_held, worst_frame, drop, release_step, transfer_frames])
	check(not released.is_empty(), "%s: the first frame after the release is recorded" % label)
	check(frame < LIMIT_FRAMES, "%s: the slide ends within %d frames" % [label, LIMIT_FRAMES])
	check(not release_during or released_at == RELEASE_FRAME, "%s: the release lands during the slide (frame %d)" % [label, released_at])
	check(unmapped.is_empty(), "%s: the measured sheet offset is the one the canvas drew (frames %s)" % [label, unmapped])
	check(worst_held <= ANCHOR_PX, "%s: the pane stays under the pointer while held (worst %.2f px, frame %d)" % [label, worst_held, worst_frame])
	check(drop <= ANCHOR_PX, "%s: the release drops the window where the pointer holds it (%.2f px)" % [label, drop])
	check(transfer_frames.is_empty(), "%s: the drag stays a local move, never a transfer (frames %s)" % [label, transfer_frames])
	check(drag_ended(after_release), "%s: the release ends the drag (%s)" % [label, after_release])
	check(not followed, "%s: after the release the pane no longer follows the pointer" % label)
	return true

## The first frame after the release: where the pane is drawn against the
## last frame held, as shown and as laid out. Traced and printed, not judged.
func release_frame(label: String, key: String, frame: int, held: Vector2, corner: Vector2) -> Dictionary:
	var shown: Rect2 = _view.shown_rect(key) if _view.pane_rects.has(key) else Rect2()
	var laid: Rect2 = _view.pane_rects.get(key, Rect2())
	var row := {"case": label, "release_frame": frame, "held_corner": [held.x, held.y], "corner": [corner.x, corner.y],
			"step": corner.distance_to(held), "pointer": [_pointer.x, _pointer.y],
			"shown": [shown.position.x, shown.position.y, shown.size.x, shown.size.y],
			"layout": [laid.position.x, laid.position.y, laid.size.x, laid.size.y],
			"tile_slide": _view.tile_slide != null, "sliding": is_instance_valid(_space._slide), "moving": _view.moving}
	trace.append(row)
	print("SIDEBAR_DRAG_RELEASE %s frame=%d step=%.2f held=%s corner=%s shown=%s layout=%s tile_slide=%s sliding=%s" % [
			label, frame, row.step, held, corner, shown, laid, row.tile_slide, row.sliding])
	return row

## The docks' left and top edges on screen (view pixels) now.
func dock_edges() -> Vector2:
	if is_instance_valid(_space._slide): return Vector2(_space._slide._visual.x, _space._slide._visual.z)
	var reserved: Vector4 = Vector4.ZERO if _space.panels_hidden else _space._reserved
	return Vector2(reserved.x, reserved.z)

## Waits until no pane rect changes and no server move animates for 30 frames
## in a row (at most `seconds`).
func panes_rest(seconds := 5.0) -> bool:
	var quiet := 0
	var rects: Dictionary = _view.pane_rects.duplicate()
	var deadline := Time.get_ticks_msec() + int(seconds * 1000.0)
	while quiet < 30 and Time.get_ticks_msec() < deadline:
		OS.low_processor_usage_mode = false
		await RenderingServer.frame_post_draw
		quiet = quiet + 1 if _view.pane_rects == rects and _view._remote_move_weight <= 0.0 else 0
		rects = _view.pane_rects.duplicate()
	return quiet >= 30

## Release a free window’s header after the docks travel half their distance.
## Positions are the pane node's (canvas pixels, as drawn); the
## area's shift is the docks' left/top edges from their final place, in canvas
## pixels. Returns false when it cannot be judged.
func floating_case(label: String, moves: bool) -> bool:
	var key := grab_pane()
	if key.is_empty() or key in _view._main_tiles:
		check(false, "%s: a free terminal window to grab (%s)" % [label, key])
		return false
	_pointer = title_point(key)
	send_motion(_pointer, false)
	await process_frame
	send_button(true)
	var origin := _pointer
	for step in START_STEPS:
		await process_frame
		send_motion(origin + step, true)
	await RenderingServer.frame_post_draw
	var started := drag_state(key)
	check(started.moving == key and started.dragging, "%s: the header drag starts (%s)" % [label, started])
	if started.moving != key:
		send_button(false)
		return false
	# Counted, not exempted: physics steps (dirty:drag) name a cause when the
	# window moves apart from the docks.
	var probing: bool = _view.graph_sync_probe_enabled
	_view.graph_sync_probe_enabled = true
	var physics_at := func() -> int: return int(_view.graph_sync_probe.get("dirty:drag", 0))
	var start_edges := dock_edges()
	HostActions.run(_host, "ToggleSidePanels")
	if not is_instance_valid(_space._slide):
		_view.graph_sync_probe_enabled = probing
		check(false, "%s: Cmd+B starts a dock slide" % label)
		send_button(false)
		return false
	# Frame eight can already be past the end on a busy renderer.
	var target: Vector4 = _space._slide._target
	var halfway := start_edges.distance_to(Vector2(target.x, target.z)) * 0.5
	var frames := []
	var released_at := -1
	var frame := 0
	var quiet := 0
	while quiet < TAIL_FRAMES and frame < LIMIT_FRAMES:
		await RenderingServer.frame_post_draw
		frame += 1
		var sliding := is_instance_valid(_space._slide)
		var pane: Control = _view.panes.get(key)
		frames.append({"frame": frame, "sliding": sliding, "released": released_at >= 0,
				"corner": pane.position if is_instance_valid(pane) else Vector2.INF, "edges": dock_edges(),
				"tile_slide": _view.tile_slide != null, "layout": _view.pane_rects.get(key, Rect2()), "physics": physics_at.call()})
		if released_at < 0 and start_edges.distance_to(frames[-1].edges) >= halfway:
			send_button(false)
			released_at = frame
		elif released_at < 0 and moves:
			send_motion(_pointer + STEP, true)
		# Recorded until the window stops: the slide is over, nothing moved
		# it this frame and no server move animates it.
		var still: bool = frames.size() > 1 and frames[-1].corner == frames[-2].corner and _view._remote_move_weight <= 0.0
		quiet = quiet + 1 if released_at >= 0 and not sliding and still else 0
	if released_at < 0:
		send_button(false)
	await RenderingServer.frame_post_draw
	_view.graph_sync_probe_enabled = probing
	check(frame < LIMIT_FRAMES, "%s: the window comes to rest within %d frames" % [label, LIMIT_FRAMES])
	var after_release := drag_state(key)
	var final_edges := dock_edges()
	var canvas_shift := func(edges: Vector2) -> Vector2:
		return _view.canvas_point_at(edges) - _view.canvas_point_at(final_edges)
	var trace_rows := []
	for f in frames:
		var shift: Vector2 = canvas_shift.call(f.edges)
		trace_rows.append({"case": label, "frame": f.frame, "sliding": f.sliding, "released": f.released,
				"corner": [f.corner.x, f.corner.y], "edges": [f.edges.x, f.edges.y], "shift": [shift.x, shift.y],
				"tile_slide": f.tile_slide, "physics": f.physics,
				"layout": [f.layout.position.x, f.layout.position.y, f.layout.size.x, f.layout.size.y]})
	trace.append_array(trace_rows)
	check(released_at > 0, "%s: the release lands during the slide (frame %d)" % [label, released_at])
	if released_at <= 0 or frames.size() <= released_at: return false
	var at_release: Dictionary = frames[released_at - 1]
	var release_shift: Vector2 = canvas_shift.call(at_release.edges)
	check(at_release.sliding and at_release.tile_slide and release_shift.length() > 4.0,
			"%s: fixture: the docks still travel %s px at the release" % [label, release_shift])
	# The first frame after the release: where it was dropped, moved by the
	# docks' step that frame only.
	var first: Dictionary = frames[released_at]
	var first_error: Vector2 = (first.corner - at_release.corner) - (canvas_shift.call(first.edges) - release_shift)
	print("SIDEBAR_FLOAT_RELEASE %s dropped=%s first=%s shift=%s -> %s error=%s" % [
			label, at_release.corner, first.corner, release_shift, canvas_shift.call(first.edges), first_error])
	check(first_error.length() <= ANCHOR_PX,
			"%s: the first frame after the release shows the window where it was dropped, moved only with the docks (%.2f px off)" % [
			label, first_error.length()])
	# Then it rides the docks' area: each frame's step is the docks' step.
	var worst := 0.0
	var worst_frame := -1
	for i in range(released_at + 1, frames.size()):
		var step: Vector2 = frames[i].corner - frames[i - 1].corner
		var area: Vector2 = canvas_shift.call(frames[i].edges) - canvas_shift.call(frames[i - 1].edges)
		if (step - area).length() > worst:
			worst = (step - area).length()
			worst_frame = frames[i].frame
	var physics_steps: int = frames[-1].physics - at_release.physics
	check(worst <= ANCHOR_PX, "%s: after the release the window moves only with the docks, no second shift (%.2f px, frame %d; %d physics steps)" % [
			label, worst, worst_frame, physics_steps])
	# At rest: where it was dropped less the docks' remaining travel, as laid out.
	var rested: Control = _view.panes.get(key)
	var rest: Vector2 = rested.position if is_instance_valid(rested) else Vector2.INF
	var expected: Vector2 = at_release.corner - release_shift
	var laid: Rect2 = _view.pane_rects.get(key, Rect2())
	var item: Dictionary = _host.workspace_layout.find(_host.workspace_layout.tab(_host.workspace_layout.containing(key)).get("tree", {}), key)
	print("SIDEBAR_FLOAT_REST %s rest=%s expected=%s laid=%s tree=%s" % [label, rest, expected, laid, item.get("rect")])
	check(rest.distance_to(expected) <= ANCHOR_PX, "%s: it rests where it was dropped less the docks' remaining travel (%s vs %s)" % [label, rest, expected])
	check(rest.distance_to(laid.position) <= .01 and item.get("rect") is Rect2 and Rect2(item.rect).position.distance_to(laid.position) <= .01,
			"%s: at rest it shows as laid out, and the layout keeps that place (%s, %s, %s)" % [label, rest, laid, item.get("rect")])
	check(drag_ended(after_release), "%s: the release ends the drag (%s)" % [label, after_release])
	return true

func finish(code: int) -> void:
	if not evidence.is_empty():
		FileAccess.open(evidence.path_join("pane-drag-dock-slide.json"), FileAccess.WRITE).store_string(JSON.stringify(trace, "  "))
	if is_instance_valid(client): client.queue_free()
	await process_frame
	await process_frame
	quit(code)

func cannot_judge(problem: String) -> void:
	check(false, "Cannot judge: " + problem)
	await finish(2)

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1" or DisplayServer.get_name() == "headless":
		printerr("Requires a windowed renderer and an isolated session-effects fixture")
		quit(2)
		return
	client = preload("res://scenes/SharedWorkspace.gd").new()
	var plugin := OS.get_environment("GRAFFITTY_GRAPH_SLIDE_PLUGIN")
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session"] + (["--plugin=" + plugin] if not plugin.is_empty() else []))
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		await cannot_judge("the fixture attaches")
		return
	_host = client.host
	_view = _host.workspace_view
	_space = ListDockSpace.for_window(_host.get_window())
	# Scripted input moves no OS pointer: drags follow these events.
	_host.application.scripted_pointer = true
	_host.create_terminal_window(_host.pane_focus)
	if not await until(func(): return _view.pane_rects.keys().filter(func(key): return _host.is_terminal_pane(key)).size() == 2):
		await cannot_judge("two terminal panes")
		return
	if _space.panels_hidden:
		HostActions.run(_host, "ToggleSidePanels")
	if _space._reserved == Vector4.ZERO:
		HostActions.run(_host, "OpenPanel", {"name": "sessions"})
	await until(func(): return not is_instance_valid(_space._slide) and _space._reserved != Vector4.ZERO)
	if _space._reserved.x <= 0.0 and _space._reserved.z <= 0.0:
		await cannot_judge("no left or top dock to slide: %s" % _space._reserved)
		return
	await create_timer(1.0).timeout
	if _view.overview or _view.uses_navigation_camera():
		await cannot_judge("not in Main View")
		return
	# Docks shown, then hidden, alternately: each case toggles them once.
	for case in [["held-release-after-hide", false, false], ["held-release-after-show", false, false],
			["moving-release-during-hide", true, true], ["moving-release-during-show", true, true],
			["held-release-during-hide", false, true], ["moving-release-after-show", true, false]]:
		if not await drag_case(case[0], case[1], case[2]):
			await finish(2)
			return
		await until(func(): return not is_instance_valid(_space._slide))
		await create_timer(0.5).timeout
	# Controls: the same drags with no Cmd+B (the docks stay shown).
	var controls := {}
	for case in [["control-held-release-after", false, false], ["control-moving-release-during", true, true],
			["control-held-release-during", false, true], ["control-moving-release-after", true, false]]:
		if not await drag_case(case[0], case[1], case[2], false):
			await finish(2)
			return
		controls["%s/%s" % [case[1], case[2]]] = case[0]
		await create_timer(0.5).timeout
	for label in _release_steps:
		if str(label).begins_with("control-"): continue
		var moves := str(label).begins_with("moving-")
		var during := str(label).contains("-during-")
		var control: String = controls.get("%s/%s" % [moves, during], "")
		var own: float = _release_steps[label]
		var base: float = _release_steps.get(control, -1.0)
		print("SIDEBAR_DRAG_STEP %s release_step=%.2f control=%s control_step=%.2f slide_added=%.2f" % [
				label, own, control, base, own - base if base >= 0.0 and own >= 0.0 else INF])
	# Free windows: tiling off, at rest, then drops mid-slide (docks shown first).
	var tiled: bool = not _view._main_tiles.is_empty()
	if tiled: HostActions.run(_host, "ToggleTiling")
	if not await until(func(): return _view._main_tiles.is_empty(), 5.0) or not await panes_rest():
		await cannot_judge("tiling off, free windows at rest")
		return
	for case in [["floating-held-release-during-hide", false], ["floating-held-release-during-show", false],
			["floating-moving-release-during-hide", true], ["floating-moving-release-during-show", true]]:
		if _space.panels_hidden != str(case[0]).ends_with("-show"):
			await cannot_judge("%s: docks %s before the case" % [case[0], "hidden" if _space.panels_hidden else "shown"])
			return
		if not await floating_case(case[0], case[1]):
			await finish(2)
			return
		await until(func(): return not is_instance_valid(_space._slide))
		if not await panes_rest():
			await cannot_judge("%s: free windows at rest afterwards" % case[0])
			return
	if tiled:
		HostActions.run(_host, "ToggleTiling")
		await until(func(): return not _view._main_tiles.is_empty(), 5.0)
	await finish(0 if failures.is_empty() else 1)
