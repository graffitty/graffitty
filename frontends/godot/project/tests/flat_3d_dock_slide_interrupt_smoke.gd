extends "res://tests/flat_3d_dock_slide_smoke.gd"
## Cmd+B while zoomed out, then a Fit To Main View that something interrupts:
## the rendered world never jumps, and Main View lands exactly where the
## uninterrupted return lands.
##
## Runs flat_3d_dock_slide_smoke.gd's cases first (with its own opt-ins),
## then, unless they could not be judged, from Main View with the docks
## shown and this window owning its area:
## - interrupt-reference: Fit To All Panes, Cmd+B (hide) while zoomed out,
##   Fit To Main View uninterrupted. Its landing is the reference; a Cmd+B in
##   Main View then shows the docks again.
## - interrupt-toggle: the same, with a second Cmd+B (show) INTERRUPT_AFTER
##   frames into the visible zoom (after any claim's held frame). It must
##   land where the case started: Main View with the docks shown.
## - interrupt-pan, interrupt-pinch: the same, with a pan or pinch for
##   GESTURE_FRAMES frames from INTERRUPT_AFTER frames into the zoom, which
##   stops it; then Fit To Main View again. Both must land on the reference.
## Every frame samples the fixed world points through the camera that drew
## it, and the pane's corners (handoff_sample): judge_handoff's no-jump rule
## applies to the whole return, gesture and second fit included; frames a
## claim's held frame covers are bridged as there. Landings are judged
## against their uninterrupted equivalent within CAMERA_DRIFT_PX, the area too.
##
## DOCK_SLIDE_INTERRUPT_GRAPH=1 (opt-in) first wires GRAPH_PANES terminals
## to each other both ways with a queued receipt, then samples the graph
## after every draw (graph_wire_probe.gd, graph_dock_slide_sync_smoke.gd's
## checks) through interrupt-reference-main, interrupt-toggle-main (the slide
## ends before the zoom lands) and interrupt-late-main (a second Cmd+B from
## LATE_WEIGHT: the slide ends after the landing). Ports stay on their
## projected anchors, wire ends on their ports, one placement per port and
## one graph sync per frame; frames a reflow hold covers are not judged. The
## interrupted returns may reroute, rebuild wire geometry or solve receipts
## only as the uninterrupted one does (judge_graph); frames that change the
## layout may do so once more (the second Cmd+B's reflow).
##
## Run with tests/godot/test_dock_slide_3d.py --interrupt (sets
## DOCK_SLIDE_INTERRUPT=1 and runs this script; --interrupt-graph also sets
## DOCK_SLIDE_INTERRUPT_GRAPH=1). Exit 0 pass, 1 fail, 2 cannot judge (the
## zoom ended before the interruption, a gesture snapped to Main View, or the
## slide did not end in the order a graph case needs). Frames go into
## dock-slide-3d.json as the handoff cases'; graph rows too (case *-graph).

## Visible frames of Fit To Main View's zoom before the interruption.
const INTERRUPT_AFTER := 4
## Frames a pan or pinch lasts.
const GESTURE_FRAMES := 6
## A pan's step per frame (view px) and a pinch's factor per frame: away
## from Main View, so the Main detent does not take it.
const PAN_STEP := Vector2(14, 9)
const PINCH_FACTOR := 0.98
## DOCK_SLIDE_INTERRUPT_GRAPH: terminals wired to each other, and the zoom's
## eased weight from which the late second Cmd+B fires. Fit To Main View runs
## 0.3 s; a dock slide 0.12 s plus 0.4 ms per px, at most 0.2 s (scene-core
## inspection, workspace-core motion): a rail's slide is about 0.14 s. The
## slide runs on the wall clock and the zoom on process time, so under
## --fixed-fps 120 on a 60 Hz display the slide takes half the frames (from
## 0.95 it ended the frame before the landing). From 0.995 (0.27 s in,
## eased cubic; at 60 to 120 fps one to three frames before the landing) the
## slide still has most of its travel left when Main View lands.
const GRAPH_PANES := 3
const LATE_WEIGHT := 0.995
const GraphWireProbe := preload("res://tests/graph_wire_probe.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Ports := preload("res://scenes/GraphPorts.gd")

var _interrupt_done := false
## DOCK_SLIDE_INTERRUPT_GRAPH's probe, else null.
var _graph: GraphWireProbe = null


func finish(code: int) -> void:
	if code != 2 and not _interrupt_done and OS.get_environment("DOCK_SLIDE_INTERRUPT") == "1":
		_interrupt_done = true
		if not await interrupt_cases(): code = 2
		elif not failures.is_empty(): code = 1
	await super.finish(code)


func interrupt_cases() -> bool:
	var host: Node = client.host
	var view: Control = host.workspace_view
	var space: Control = ListDockSpace.for_window(host.get_window())
	if OS.get_environment("DOCK_SLIDE_INTERRUPT_GRAPH") == "1" and not space.panels_hidden and not view.overview:
		var problem: String = await wire_graph(host, space)
		if not problem.is_empty():
			check(false, "Cannot judge the graph interruption cases: " + problem)
			return false
	var key := corner_pane(view)
	if key.is_empty() or space.panels_hidden or view.overview:
		check(false, "Cannot judge the interruption cases: no pane, the docks are hidden or the view is zoomed out")
		return false
	if host.pane_focus != key: host.focus_pane(key)
	var moving: String = await camera_comes_to_rest(host.world, "before the interruption cases")
	if not moving.is_empty():
		check(false, "Cannot judge the interruption cases: " + moving)
		return false
	var points := anchors(host.world)
	print("Interruption cases: area %s, size owner %s" % [view.content_rect(),
			host.session_backend.size_owner(host.workspace_layout.active) if host.session_backend.has_method("size_owner") else "?"])
	var toggle := func(): HostActions.run(host, "ToggleSidePanels")
	var fit_main := func(): HostActions.run(host, "FitToMainView")
	# The uninterrupted return, and Main View with the docks shown again.
	var shown_main := handoff_sample(host, points, key, space)
	if not await zoom_out_and_toggle("interrupt-reference", host, points, key, space): return false
	if _graph != null: _graph.begin("interrupt-reference-main-graph")
	var reference: Array = await handoff_motion("interrupt-reference-main", host, points, key, space, fit_main)
	var reference_graph: Array = _graph.end() if _graph != null else []
	judge_handoff("interrupt-reference-main", reference)
	if reference[-1].overview:
		check(false, "Cannot judge the interruption cases: the uninterrupted Fit To Main View stayed zoomed out")
		return false
	var hidden_main: Dictionary = reference[-1]
	if not await show_docks_again("interrupt-reference", host, points, key, space, shown_main): return false
	# A second Cmd+B during the return: Main View with the docks shown.
	var start := handoff_sample(host, points, key, space)
	if not await zoom_out_and_toggle("interrupt-toggle", host, points, key, space): return false
	if _graph != null: _graph.begin("interrupt-toggle-main-graph")
	var toggled: Array = await interrupted_motion("interrupt-toggle-main", host, points, key, space, fit_main, toggle, 1)
	var toggled_graph: Array = _graph.end() if _graph != null else []
	if toggled.is_empty(): return false
	judge_handoff("interrupt-toggle-main", toggled)
	judge_landing("interrupt-toggle-main", toggled[-1], start, "Main View with the docks shown")
	check(not space.panels_hidden, "interrupt-toggle-main: the second Cmd+B showed the docks")
	if _graph != null:
		judge_graph("interrupt-reference-main", reference_graph, [], "")
		if not judge_graph("interrupt-toggle-main", toggled_graph, reference_graph, "early"): return false
	await create_timer(0.5).timeout
	if _graph != null:
		# A second Cmd+B late in the zoom: the slide ends after the landing.
		var late_when := func(): return view._zooming_to_main() and float(view._main_zoom.get("weight", 0.0)) >= LATE_WEIGHT
		start = handoff_sample(host, points, key, space)
		if not await zoom_out_and_toggle("interrupt-late", host, points, key, space): return false
		_graph.begin("interrupt-late-main-graph")
		var late: Array = await interrupted_motion("interrupt-late-main", host, points, key, space, fit_main, toggle, 1, late_when)
		var late_graph: Array = _graph.end()
		if late.is_empty(): return false
		judge_handoff("interrupt-late-main", late)
		judge_landing("interrupt-late-main", late[-1], start, "Main View with the docks shown")
		check(not space.panels_hidden, "interrupt-late-main: the second Cmd+B showed the docks")
		if not judge_graph("interrupt-late-main", late_graph, reference_graph, "late"): return false
		await create_timer(0.5).timeout
	# A pan or pinch stops the return; Fit To Main View again.
	for gesture in ["pan", "pinch"]:
		var label := "interrupt-%s" % gesture
		var center: Vector2 = view.size * .5
		var move := func():
			if gesture == "pan": view.pan_workspace(PAN_STEP, center)
			else: view.pinch_workspace(center, center, PINCH_FACTOR)
		start = handoff_sample(host, points, key, space)
		if not await zoom_out_and_toggle(label, host, points, key, space): return false
		var stopped: Array = await interrupted_motion(label + "-main", host, points, key, space, fit_main, move, GESTURE_FRAMES)
		if stopped.is_empty(): return false
		if not view.overview:
			check(false, "Cannot judge %s: the %s snapped to Main View" % [label, gesture])
			return false
		var back: Array = await handoff_motion(label + "-main-again", host, points, key, space, fit_main)
		# One return: the stopped zoom, the gesture, the rest and the second fit.
		judge_handoff(label + "-main", stopped + back.slice(1))
		judge_landing(label + "-main-again", back[-1], hidden_main, "the uninterrupted return")
		if not await show_docks_again(label, host, points, key, space, start): return false
	return true


## Fit To All Panes, then Cmd+B (hide) while zoomed out: nothing moves.
func zoom_out_and_toggle(label: String, host: Node, points: Dictionary, key: String, space: Control) -> bool:
	var view: Control = host.workspace_view
	var fit: Array = await handoff_motion(label + "-fit-all", host, points, key, space, func(): HostActions.run(host, "FitToAllPanes"))
	if not view.overview:
		check(false, "Cannot judge %s: Fit To All Panes stayed in Main View" % label)
		return false
	judge_handoff(label + "-fit-all", fit)
	var hidden: Array = await handoff_motion(label + "-hide-zoomed-out", host, points, key, space, func(): HostActions.run(host, "ToggleSidePanels"))
	var worst := 0.0
	for i in range(1, hidden.size()): worst = maxf(worst, handoff_step(hidden[0], hidden[i]))
	check(worst <= CAMERA_DRIFT_PX, "%s-hide-zoomed-out: Cmd+B while zoomed out moves neither the world nor the panes (%.3f px)" % [label, worst])
	if not space.panels_hidden:
		check(false, "Cannot judge %s: Cmd+B did not hide the docks" % label)
		return false
	return true


## Cmd+B in Main View shows the docks again; the view returns to `shown`.
func show_docks_again(label: String, host: Node, points: Dictionary, key: String, space: Control, shown: Dictionary) -> bool:
	var again: Array = await handoff_motion(label + "-show", host, points, key, space, func(): HostActions.run(host, "ToggleSidePanels"))
	judge_handoff(label + "-show", again)
	if space.panels_hidden or again[-1].overview:
		check(false, "Cannot judge the next interruption case: Main View with the docks shown did not come back")
		return false
	judge_landing(label + "-show", again[-1], shown, "Main View with the docks shown")
	await create_timer(0.5).timeout
	return true


## `landed` is its uninterrupted equivalent `expected` (handoff samples):
## Main View, the same area, the world and the pane within CAMERA_DRIFT_PX.
func judge_landing(label: String, landed: Dictionary, expected: Dictionary, what: String) -> void:
	check(not landed.overview, "%s: Main View is back" % label)
	check(Rect2(landed.area).is_equal_approx(expected.area), "%s: the area is %s's (%s, expected %s)" % [label, what, landed.area, expected.area])
	var off := handoff_step(expected, landed)
	check(off <= CAMERA_DRIFT_PX, "%s: lands on %s (%.3f px off; camera %s, expected %s)" % [label, what, off,
			landed.inputs.navigation, expected.inputs.navigation])


## handoff_motion with an interruption: runs `action`, and once the zoom to
## Main View has shown INTERRUPT_AFTER visible frames (or, given `when`, once
## it returns true), runs `interrupt` before each of the next `times` frames.
## Samples every frame until the view is still for TAIL_FRAMES frames after
## the last interruption. Returns the samples (the first before `action`), or
## [] when the zoom ended first.
func interrupted_motion(label: String, host: Node, points: Dictionary, key: String, space: Control,
		action: Callable, interrupt: Callable, times: int, when := Callable()) -> Array:
	var view: Control = host.workspace_view
	var frames := [handoff_sample(host, points, key, space)]
	var frames_setting := OS.get_environment("DOCK_SLIDE_FRAMES")
	var save_frames := not evidence.is_empty() and (frames_setting == "1" if frames_setting in ["0", "1"] else not _scenery)
	action.call()
	var running := 0
	var fired := 0
	var still := 0
	for frame in LIMIT_FRAMES:
		if fired < times and (fired > 0 or (bool(when.call()) if when.is_valid() else running >= INTERRUPT_AFTER)):
			interrupt.call()
			fired += 1
		await process_frame
		var sample := handoff_sample(host, points, key, space)
		frames.append(sample)
		if fired == 0 and view._zooming_to_main() and not sample.holding: running += 1
		if save_frames: root.get_texture().get_image().save_png(evidence.path_join("%s-%03d.png" % [label, frame + 1]))
		var step := handoff_step(frames[-2], sample)
		still = still + 1 if fired >= times and not sample.moving and step <= CAMERA_DRIFT_PX else 0
		var groups := drift(frames[-2].camera, sample.camera)
		trace.append({"case": label, "frame": frame + 1, "step": step, "overview": sample.overview,
				"moving": sample.moving, "holding": sample.holding, "roundtrip": sample.roundtrip, "sheet_scale": sample.sheet_scale,
				"corner": [sample.corners[0].x, sample.corners[0].y], "camera_corners": groups.get("corners", 0.0),
				"camera_off": groups.get("off", 0.0), "area": _rect_list(sample.area), "inputs": sample.inputs,
				"interrupted": fired, "zoom_frames": running,
				"far": [sample.corners[-1].x, sample.corners[-1].y], "timing": sample.timing})
		if fired == 0 and not sample.moving and not view.overview: break
		if still >= TAIL_FRAMES: break
	if fired < times:
		check(false, "Cannot judge %s: the zoom landed after %d visible frames, before the interruption (%s)" % [label, running,
				"weight %.2f" % LATE_WEIGHT if when.is_valid() else "frame %d" % INTERRUPT_AFTER])
		return []
	print("%s: interrupted %d visible frames into the zoom, %d frames in all" % [label, running, frames.size()])
	check(still >= TAIL_FRAMES, "%s: the view comes to rest within %d frames" % [label, LIMIT_FRAMES])
	return frames


## DOCK_SLIDE_INTERRUPT_GRAPH: GRAPH_PANES terminals, each wired to every
## other both ways (graph_dock_slide_sync_smoke.gd's registration), a queued
## receipt on one wire, and the probe. Returns the problem, or "".
func wire_graph(host: Node, space: Control) -> String:
	var view: Control = host.workspace_view
	view.graph_sync_probe_enabled = true
	var terminals := func(): return view.pane_rects.keys().filter(func(key): return host.is_terminal_pane(key))
	var axis := "h"
	while terminals.call().size() < GRAPH_PANES:
		var count: int = terminals.call().size()
		host.create_terminal_window(host.pane_focus, axis)
		axis = "v" if axis == "h" else "h"
		if not await until(func(): return terminals.call().size() > count):
			return "%d terminal panes (%d)" % [GRAPH_PANES, count]
	var keys: Array = terminals.call()
	var graph: Node = host.agent_api.graph
	for key in keys:
		await graph.dispatch(PaneAddress.id(key), "agent.event", {"provider": "adapter", "event": "SessionStart"})
		await graph.dispatch(PaneAddress.id(key), "agent.register", {"name": key, "inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "send"}]})
	var ports_ready := func():
		return keys.all(func(key):
			var node: Dictionary = graph.nodes.get(key, {})
			return Ports.has_port(node, true, "out") and Ports.has_port(node, false, "in"))
	if not await until(ports_ready, 5.0): return "the owner publishes the registered ports"
	for from in keys:
		for to in keys:
			if from == to: continue
			var connection: Dictionary = graph.connect_nodes({"from": from, "from_port": "out", "to": to, "to_port": "in", "send": true})
			if connection.has("error"): return "graph connection %s -> %s: %s" % [from, to, connection.error]
	# A queued message nobody takes keeps a receipt on its wire.
	var sent: Dictionary = await graph.dispatch(PaneAddress.id(keys[0]), "graph.send", {"to": keys[1], "text": "interrupt graph receipt"})
	var receipts := false
	if sent.has("result"): receipts = await until(func(): return not view.agent_links.waiting.is_empty(), 5.0)
	_graph = GraphWireProbe.new(view, space)
	var wanted := keys.size() * (keys.size() - 1)
	if not await until(func(): return _graph.wires() >= wanted, 5.0):
		return "%d wires on screen (%d)" % [wanted, _graph.wires()]
	await until(func(): return not is_instance_valid(space._slide), 5.0)
	await create_timer(1.0).timeout
	print("Interruption graph: %d terminals %s, %d wires, receipt on screen %s %s; Main View zoom %.3f, area %s" % [keys.size(), keys,
			_graph.wires(), receipts, sent.get("error", ""), float(view.main_frame().zoom), view.content_rect()])
	return ""


## The first row of the rest of `rows` in Main View: the landing. -1: none.
static func landing_row(rows: Array) -> int:
	var landing := -1
	for i in rows.size():
		if rows[i].overview: landing = -1
		elif landing < 0: landing = i
	return landing


## [first sliding row, first row after the slide] (-1: never started, or
## still sliding at the end).
static func slide_span(rows: Array) -> Array:
	var first := -1
	for i in rows.size():
		if rows[i].sliding and first < 0: first = i
		elif not rows[i].sliding and first >= 0: return [first, i]
	return [first, -1]


## The work (GraphWireProbe.KINDS) any row that does not reflow did.
static func kinds_in(rows: Array) -> Array:
	var kinds := []
	for row in rows:
		if row.reflow: continue
		for kind in GraphWireProbe.work(row):
			if kind not in kinds: kinds.append(kind)
	return kinds


## Per kind, how many rows did that work: {kind: [without a reflow, with one]}.
static func work_frames(rows: Array) -> Dictionary:
	var frames := {}
	for kind in GraphWireProbe.KINDS: frames[kind] = [0, 0]
	for row in rows:
		for kind in GraphWireProbe.work(row): frames[kind][1 if row.reflow else 0] += 1
	return frames


## DOCK_SLIDE_INTERRUPT_GRAPH: one return's graph rows (GraphWireProbe).
## Every frame no reflow hold covers: ports on their projected anchors and
## wire ends on their ports within PORT_PX; every frame: one placement per
## port, one graph sync. With the uninterrupted return's rows as `reference`
## and `ordering` ("early": the second Cmd+B's slide ends before the zoom
## lands, "late": after), a frame that does not reflow (no layout install, no
## laid-out rect change: GraphWireProbe) may reroute, rebuild wire geometry or
## solve receipts only as the reference does: before the landing, kinds the
## reference's zoom did; on the landing frame, kinds its landing did; after
## it, kinds the reference did after its landing. Reroutes and geometry
## rebuilds without a reflow take no more frames than the reference's; with
## one, at most REBUILD_FRAMES more (the second Cmd+B's reflow, which a zoom
## it follows may defer to the landing). Returns false when it cannot be judged.
func judge_graph(label: String, rows: Array, reference: Array, ordering: String) -> bool:
	trace.append_array(rows)
	var visible := rows.filter(func(row): return not row.holding)
	var worst_port := 0.0
	var worst_wire := 0.0
	var doubled := []
	var synced := []
	for row in visible:
		worst_port = maxf(worst_port, row.port_px)
		worst_wire = maxf(worst_wire, row.wire_px)
	for row in rows:
		if row.port_moves > GraphWireProbe.PORT_MOVES_PER_FRAME: doubled.append(row.frame)
		if row.syncs > GraphWireProbe.SYNCS_PER_FRAME: synced.append(row.frame)
	var landing := landing_row(rows)
	var slide := slide_span(rows)
	var frames := work_frames(rows)
	var reflows := rows.filter(func(row): return row.reflow).map(func(row): return row.frame)
	print("%s graph: %d draws over %d process frames (%d held), landing draw %d, slide draws %s, reflow draws %s; work draws [no reflow, reflow] %s" % [
			label, rows.size(), rows[-1].process_frame - rows[0].process_frame + 1 if not rows.is_empty() else 0,
			rows.size() - visible.size(), landing, slide, reflows, frames])
	print("%s graph draws: %s" % [label, JSON.stringify(GraphWireProbe.draw_summary(rows))])
	check(not rows.is_empty(), "%s graph: frames drawn" % label)
	check(worst_port <= GraphWireProbe.PORT_PX, "%s graph: ports stay on their projected anchors (worst %.2f px)" % [label, worst_port])
	check(worst_wire <= GraphWireProbe.PORT_PX, "%s graph: both ends of each wire stay on their ports (worst %.2f px)" % [label, worst_wire])
	check(doubled.is_empty(), "%s graph: each port is placed at most %d time per frame (frames over: %s)" % [
			label, GraphWireProbe.PORT_MOVES_PER_FRAME, doubled])
	check(synced.is_empty(), "%s graph: at most %d graph sync per frame (frames over: %s)" % [label, GraphWireProbe.SYNCS_PER_FRAME, synced])
	if landing < 0:
		check(false, "Cannot judge %s graph: Main View is not back" % label)
		return false
	if reference.is_empty(): return true
	var reference_landing := landing_row(reference)
	if reference_landing < 0:
		check(false, "Cannot judge %s graph: the uninterrupted return did not land" % label)
		return false
	var ended: int = slide[1]
	if slide[0] < 0 or ended < 0:
		check(false, "Cannot judge %s graph: the second Cmd+B's slide %s" % [label, "did not start" if slide[0] < 0 else "did not end"])
		return false
	if (ordering == "early" and ended >= landing) or (ordering == "late" and ended <= landing):
		check(false, "Cannot judge %s graph: the slide ended at frame %d and the zoom landed at %d; this case needs it to end %s" % [
				label, ended, landing, "before" if ordering == "early" else "after"])
		return false
	var allowed := [kinds_in(reference.slice(0, reference_landing)), kinds_in(reference.slice(reference_landing, reference_landing + 1)),
			kinds_in(reference.slice(reference_landing + 1))]
	var extra := []
	for i in rows.size():
		var row: Dictionary = rows[i]
		if row.reflow: continue
		var phase := 0 if i < landing else 1 if i == landing else 2
		var unexpected: Array = GraphWireProbe.work(row).filter(func(kind): return kind not in allowed[phase])
		if unexpected.is_empty(): continue
		extra.append(row.frame)
		print("%s graph frame %d (%s, slide %s): %s the uninterrupted return does not do then; sources %s; geometry %s" % [label, row.frame,
				["zooming", "landing", "landed"][phase], "on" if row.sliding else "ended" if i >= ended else "not yet", unexpected,
				row.sources, row.get("geometry_changes", {})])
	print("%s graph: the uninterrupted return works %s while zooming, %s on landing, %s after" % [label, allowed[0], allowed[1], allowed[2]])
	check(extra.is_empty(), "%s graph: no reroute, geometry rebuild or receipt solve the uninterrupted return does not do (frames %s)" % [label, extra])
	var expected := work_frames(reference)
	for kind in ["routes", "geometry"]:
		check(frames[kind][0] <= expected[kind][0], "%s graph: %s change in no more frames than the uninterrupted return without a reflow (%d, it %d)" % [
				label, kind, frames[kind][0], expected[kind][0]])
		check(frames[kind][1] <= expected[kind][1] + GraphWireProbe.REBUILD_FRAMES,
				"%s graph: %s change in at most %d more reflow frame than the uninterrupted return (%d, it %d)" % [
				label, kind, GraphWireProbe.REBUILD_FRAMES, frames[kind][1], expected[kind][1]])
	return true
