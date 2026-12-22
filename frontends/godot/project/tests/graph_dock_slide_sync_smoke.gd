extends "res://tests/session_effects_smoke.gd"
## Cmd+B over a graph with a queued receipt syncs the graph at most once per
## frame and never reroutes, rebuilds wire geometry or re-solves a receipt
## after the reflow. Ports stay where the drawn camera projects them.
##
## Cases: Main View (the sheet moves with the docks) and navigated Overview
## (the sheet stays put); then, back in Main View, a held pane (a header drag
## held through the slide: its ports stay with the pane under the pointer)
## and floating panes (tiling off: their ports move with the docks' area).
## Every case also checks that both ends of each wire stay on their ports
## (as at rest) and that no port is placed more than once per frame.
## Last, floating-settling-*: Cmd+B right after tiling turns off, on the
## frame after the free windows' physics moved them. The slide pauses the
## physics while it holds the area (WorkspaceView.holds_area_claim): no step
## and no pane rect change then, one graph sync and one port placement per
## frame, and the physics moves the windows again after the landing.
## SIDEBAR_TREE_BIAS reports, per case, the layout tree's rect minus
## pane_rects before Cmd+B, on its first frame and its last (not judged).
##
## Run with tests/godot/test_graph_dock_slide_sync.py (private server).
## Exit 0 pass, 1 fail, 2 cannot judge. Writes graph-dock-slide-sync.json to
## GRAFFITTY_TEST_EVIDENCE. With `--render-stats` the app reports the same
## cost as WorkspaceView.graph_sync.

const HostActions := preload("res://scenes/HostActions.gd")
const ListDockSpace := preload("res://scenes/ListDockSpace.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Ports := preload("res://scenes/GraphPorts.gd")
## Graph syncs one frame may run.
const SYNCS_PER_FRAME := 1
## Frames in one slide that may reroute, rebuild geometry or solve receipts:
## the reflow onto the docks' new area.
const REBUILD_FRAMES := 1
## Screen px a port may sit from its projected sheet anchor.
const PORT_PX := 1.0
## Position changes one port may take in one frame: a second is a duplicate
## placement (placed, then placed again).
const PORT_MOVES_PER_FRAME := 1
## Pointer travel that starts a header drag (WorkspacePane needs more than 6 px).
const DRAG_STEPS := [Vector2(0, 4), Vector2(0, 8), Vector2(0, 12)]
const TAIL_FRAMES := 4
const LIMIT_FRAMES := 240

var trace: Array = []
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var _view: Control
var _space: Control
var _frame: Dictionary = {}
var _pointer := Vector2.ZERO
## The pane a held case drags, else empty.
var _held_key := ""
## Port position changes since the last sample: instance id -> count.
var _port_moves := {}
var _port_at := {}

func counters() -> Dictionary:
	var links: Control = _view.agent_links
	return {"syncs": _view.graph_syncs, "routes": links.tools.route_builds,
			"geometry": links.geometry_rebuilds, "receipts": links.marker_solves}

## One axis of `point` on a pane laid out over [laid, laid_end] and shown
## over [shown, shown_end]: inside it scales with the pane; beyond an edge
## (a socket's gap) it keeps its distance from that edge.
func shown_axis(point: float, laid: float, laid_end: float, shown: float, shown_end: float) -> float:
	if point <= laid: return shown + point - laid
	if point >= laid_end: return shown_end + point - laid_end
	return shown + (point - laid) * (shown_end - shown) / maxf(laid_end - laid, 0.001)

## A port's sheet anchor where the pane as shown (WorkspaceView.shown_rect,
## mid-slide too) puts it.
func shown_anchor(key: String, anchor: Vector2) -> Vector2:
	var laid: Rect2 = _view.pane_rects[key]
	var shown: Rect2 = _view.shown_rect(key)
	return Vector2(shown_axis(anchor.x, laid.position.x, laid.end.x, shown.position.x, shown.end.x),
			shown_axis(anchor.y, laid.position.y, laid.end.y, shown.position.y, shown.end.y))

## Worst distance between a port and where the drawn camera projects its
## anchor on the pane as shown.
func port_error() -> float:
	var links: Control = _view.agent_links
	var worst := 0.0
	for key in links.ports:
		if not _view.pane_rects.has(key): continue
		for slot in links.ports[key]:
			var button: Button = links.ports[key][slot]
			if not button.has_meta("sheet_anchor"): continue
			var expected: Vector2 = _view.view_point(shown_anchor(key, button.get_meta("sheet_anchor"))) - button.size * .5
			worst = maxf(worst, expected.distance_to(button.position))
	return worst

## Counts each port's position changes (item_rect_changed), also new ports.
func watch_ports() -> void:
	var links: Control = _view.agent_links
	for key in links.ports:
		for slot in links.ports[key]:
			var button: Button = links.ports[key][slot]
			var id := button.get_instance_id()
			if _port_at.has(id): continue
			_port_at[id] = button.position
			button.item_rect_changed.connect(func():
				if not is_instance_valid(button) or button.position == _port_at.get(id): return
				_port_at[id] = button.position
				_port_moves[id] = int(_port_moves.get(id, 0)) + 1
			)

## Each wire's ends from its ports' centres, in the overlay:
## link key -> [start - output port centre, end - input port centre].
func wire_ends() -> Dictionary:
	var links: Control = _view.agent_links
	var outputs: Dictionary = links.sockets(true)
	var inputs: Dictionary = links.sockets(false)
	var ends := {}
	for link in links.links:
		var output: Button = outputs.get(link.get("from_socket", ""))
		var input: Button = inputs.get(link.get("to_socket", ""))
		if output == null or input == null: continue
		ends[link.key] = [Vector2(link.a) - (output.position + output.size * .5), Vector2(link.b) - (input.position + input.size * .5)]
	return ends

## The layout tree's rect minus pane_rects, per pane where they differ:
## [dx, dy, dw, dh]. Tiled panes keep their last free rect in the tree.
func tree_bias() -> Dictionary:
	var layout = _view.host.workspace_layout
	var tree: Dictionary = layout.tab(layout.active).get("tree", {})
	var bias := {}
	for key in _view.pane_rects:
		var item: Dictionary = layout.find(tree, key)
		if item.is_empty() or not (item.get("rect") is Rect2): continue
		var held: Rect2 = item.rect
		var laid: Rect2 = _view.pane_rects[key]
		var delta := [held.position.x - laid.position.x, held.position.y - laid.position.y, held.size.x - laid.size.x, held.size.y - laid.size.y]
		if delta.any(func(d): return absf(d) > 0.0001): bias[key] = delta
	return bias

## Worst distance a wire end moved off its port since rest (`rest`: wire_ends()).
func wire_error(rest: Dictionary) -> float:
	var worst := 0.0
	var now := wire_ends()
	for key in rest:
		if not now.has(key): continue
		for end in 2: worst = maxf(worst, Vector2(now[key][end]).distance_to(rest[key][end]))
	return worst

## AgentGraphOverlay.sync's geometry snapshot, in order.
const SNAPSHOT_FIELDS := ["edge_sockets", "colors", "edge_rectangles", "routing_bounds", "routing_sockets",
		"edges", "visual", "remote_weight", "editing", "compact_nodes"]

## Enough digits to show sub-pixel drift.
func exact(value: Variant) -> String:
	if value is Vector2: return "(%.10f, %.10f)" % [value.x, value.y]
	if value is Rect2: return "[%.10f, %.10f, %.10f, %.10f]" % [value.position.x, value.position.y, value.size.x, value.size.y]
	return str(value)

## What changed in the overlay's geometry snapshot: field -> {key: [old, new]}.
func snapshot_changes(before: Array, after: Array) -> Dictionary:
	var changes := {}
	for index in mini(after.size(), SNAPSHOT_FIELDS.size()):
		var old: Variant = before[index] if index < before.size() else null
		if old == after[index]: continue
		var keys := {}
		if old is Dictionary and after[index] is Dictionary:
			for key in old.keys() + after[index].keys():
				if old.get(key) != after[index].get(key): keys[str(key)] = [exact(old.get(key)), exact(after[index].get(key))]
		changes[SNAPSHOT_FIELDS[index]] = keys if not keys.is_empty() else [exact(old), exact(after[index])]
	return changes

## Runs right before each draw, after this frame's process and deferred calls.
func sample() -> void:
	var now := counters()
	var row := {"frame": _frame.index, "sliding": is_instance_valid(_space._slide), "port_px": port_error(), "tree_bias": tree_bias(),
			"wire_px": wire_error(_frame.wire_rest), "tile_slide": _view.tile_slide != null, "moving": _view.moving,
			"holding": _view.holds_area_claim(), "rects_changed": _view.pane_rects != _frame.get("rects", _view.pane_rects),
			"floating": _view.pane_rects.keys().filter(func(key): return key not in _view._main_tiles).size()}
	var moves := 0
	for id in _port_moves: moves = maxi(moves, _port_moves[id])
	row["port_moves"] = moves
	_frame.rects = _view.pane_rects.duplicate()
	row["moved_ports"] = _port_moves.size()
	_port_moves.clear()
	watch_ports()
	for name in now: row[name] = now[name] - _frame.last[name]
	_frame.last = now
	# Which callers synced and what asked the flush to (WorkspaceView.graph_sync_probe).
	var probe: Dictionary = _view.graph_sync_probe
	var sources := {}
	for label in probe:
		var count: int = probe[label] - int(_frame.probe.get(label, 0))
		if count != 0: sources[label] = count
	_frame.probe = probe.duplicate()
	row["sources"] = sources
	# The same labels in order, with engine phase and process frame.
	var order: Array = _view.graph_sync_order.slice(maxi(0, _view.graph_sync_order.size() - (_view.graph_sync_order_count - int(_frame.get("order", 0)))))
	_frame.order = _view.graph_sync_order_count
	if row.syncs > SYNCS_PER_FRAME: print("%s frame %d: %d graph syncs %s; in order %s" % [_frame.label, _frame.index, row.syncs, sources, order])
	var snapshot: Array = _view.agent_links._sync_snapshot
	if row.geometry > 0:
		row["geometry_changes"] = snapshot_changes(_frame.snapshot, snapshot)
		if _frame.index > 0: print("%s frame %d geometry: %s" % [_frame.label, _frame.index, row.geometry_changes])
	_frame.snapshot = snapshot.duplicate(true)
	_frame.index += 1
	_frame.rows.append(row)

func ports_ready(keys: Array) -> bool:
	for key in keys:
		var node: Dictionary = _view.host.agent_api.graph.nodes.get(key, {})
		if not Ports.has_port(node, true, "out") or not Ports.has_port(node, false, "in"): return false
	return true

## One toggle, frame by frame. Returns false when it cannot be judged.
## `needs`: "held" (the slide runs with _held_key dragged), "floating", or
## "settling" (floating while the physics still settles: reroutes reported).
func slide_case(label: String, host: Node, needs := "") -> bool:
	var bias_before := tree_bias()
	watch_ports()
	_port_moves.clear()
	_frame = {"index": 0, "last": counters(), "rows": [], "label": label, "order": _view.graph_sync_order_count, "snapshot": _view.agent_links._sync_snapshot.duplicate(true),
			"probe": _view.graph_sync_probe.duplicate(), "wire_rest": wire_ends(), "rects": _view.pane_rects.duplicate()}
	var rest_wires := 0.0
	for key in _frame.wire_rest:
		for end in 2: rest_wires = maxf(rest_wires, Vector2(_frame.wire_rest[key][end]).length())
	RenderingServer.frame_pre_draw.connect(sample)
	HostActions.run(host, "ToggleSidePanels")
	var started := is_instance_valid(_space._slide)
	var quiet := 0
	while started and quiet < TAIL_FRAMES and _frame.index < LIMIT_FRAMES:
		# Power saving draws only changed frames; sample every frame.
		OS.low_processor_usage_mode = false
		await RenderingServer.frame_post_draw
		quiet = 0 if is_instance_valid(_space._slide) else quiet + 1
	RenderingServer.frame_pre_draw.disconnect(sample)
	check(started, "%s: Cmd+B starts a dock slide" % label)
	if not started: return false
	var rows: Array = _frame.rows
	var slide: Array = rows.filter(func(row): return row.sliding)
	var most := 0
	var total := 0
	var worst_port := 0.0
	var worst_wire := 0.0
	var worst_moves := 0
	var doubled := []
	var rebuilds := {"routes": 0, "geometry": 0, "receipts": 0}
	for row in rows:
		most = maxi(most, row.syncs)
		total += row.syncs
		worst_port = maxf(worst_port, row.port_px)
		worst_wire = maxf(worst_wire, row.wire_px)
		worst_moves = maxi(worst_moves, row.port_moves)
		if row.port_moves > PORT_MOVES_PER_FRAME: doubled.append(row.frame)
		for name in rebuilds:
			if row[name] > 0: rebuilds[name] += 1
	for row in rows: row["case"] = label
	trace.append_array(rows)
	print("%s: %d slide frames, %d graph syncs, at most %d per frame, rebuild frames %s, worst port %.2f px" % [
			label, slide.size(), total, most, rebuilds, worst_port])
	check(_frame.index < LIMIT_FRAMES, "%s: the slide ends within %d frames" % [label, LIMIT_FRAMES])
	check(slide.size() > 2, "%s: the slide animates (%d frames)" % [label, slide.size()])
	check(most <= SYNCS_PER_FRAME, "%s: at most %d graph sync per frame (worst %d)" % [label, SYNCS_PER_FRAME, most])
	# The slide sets its insets before the reflowed layout installs, so that
	# refresh lays them out and the queued plain dock refresh has nothing left.
	# Names the cause apart from the RemoteClient duplicate, which also breaks
	# the check above.
	var topology := 0
	var late_docks := []
	for row in rows:
		var sources: Dictionary = row.sources
		if not sources.keys().any(func(name): return str(name).begins_with("refresh<-_refresh_workspace_layout")): continue
		topology += 1
		if sources.has("refresh<-_run_dock_refresh"): late_docks.append(row.frame)
	print("%s: %d frames install a layout; a plain dock refresh followed in frames %s" % [label, topology, late_docks])
	check(late_docks.is_empty(), "%s: no plain dock refresh after a layout install in its frame (frames %s)" % [label, late_docks])
	print("SIDEBAR_TREE_BIAS %s tiling=%s before=%s first=%s last=%s" % [label, not _view._main_tiles.is_empty(), bias_before,
			rows[0].tree_bias if not rows.is_empty() else {}, rows[-1].tree_bias if not rows.is_empty() else {}])
	if needs != "settling":
		for name in rebuilds:
			check(rebuilds[name] <= REBUILD_FRAMES, "%s: %s change in at most %d frame (%d)" % [label, name, REBUILD_FRAMES, rebuilds[name]])
	check(worst_port <= PORT_PX, "%s: ports stay on their projected anchors (worst %.2f px)" % [label, worst_port])
	print("%s: %d wires, ends %.2f px from their ports at rest, worst drift %.2f px; port moves per frame at most %d (frames over: %s)" % [
			label, _frame.wire_rest.size(), rest_wires, worst_wire, worst_moves, doubled])
	check(not _frame.wire_rest.is_empty(), "%s: wires to follow (%d)" % [label, _frame.wire_rest.size()])
	check(worst_wire <= PORT_PX, "%s: both ends of each wire stay on their ports (worst %.2f px)" % [label, worst_wire])
	check(doubled.is_empty(), "%s: each port is placed at most %d time per frame (worst %d, frames %s)" % [
			label, PORT_MOVES_PER_FRAME, worst_moves, doubled])
	match needs:
		"held":
			check(slide.any(func(row): return row.moving == _held_key and row.tile_slide),
					"%s: fixture: %s stays held while the tiles slide" % [label, _held_key])
		"floating":
			check(slide.any(func(row): return row.tile_slide and row.floating > 0),
					"%s: fixture: floating panes while the area slides" % label)
		"settling":
			# Frames the hold spans from start to end (it held at the sample
			# before too): a step in Cmd+B's own frame may precede the hold.
			var held := []
			for i in range(1, rows.size()):
				if rows[i].holding and rows[i - 1].holding: held.append(rows[i])
			var stepped := held.filter(func(row): return row.sources.has(PHYSICS_STEP)).map(func(row): return row.frame)
			var moved := held.filter(func(row): return row.rects_changed).map(func(row): return row.frame)
			print("%s: %d frames hold the area throughout; physics stepped in held frames %s, all frames %s; rects changed in held frames %s" % [
					label, held.size(), stepped, rows.filter(func(row): return row.sources.has(PHYSICS_STEP)).map(func(row): return row.frame), moved])
			check(slide.any(func(row): return row.tile_slide and row.floating > 0),
					"%s: fixture: floating panes while the area slides" % label)
			check(not held.is_empty(), "%s: fixture: the slide holds the area" % label)
			check(stepped.is_empty(), "%s: the physics pauses while the slide holds the area (stepped in frames %s)" % [label, stepped])
			check(moved.is_empty(), "%s: the free windows keep their rects while paused (changed in frames %s)" % [label, moved])
	return true

## Where the view draws a view point, in the window's viewport.
func on_window(view_local: Vector2) -> Vector2:
	return _view.get_global_transform_with_canvas() * view_local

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

## WorkspaceView.graph_sync_probe's label for a physics step that moved panes.
const PHYSICS_STEP := "dirty:drag"

## Physics steps that moved panes so far.
func physics_steps() -> int:
	return int(_view.graph_sync_probe.get(PHYSICS_STEP, 0))

## Waits (at most `seconds`) for a physics step that moves the free windows.
func physics_moves(seconds: float) -> bool:
	var start := physics_steps()
	var deadline := Time.get_ticks_msec() + int(seconds * 1000.0)
	while physics_steps() == start and Time.get_ticks_msec() < deadline:
		OS.low_processor_usage_mode = false
		await RenderingServer.frame_post_draw
	return physics_steps() > start

## Layout installs from the server so far (refresh passes from
## _refresh_workspace_layout, WorkspaceView.graph_sync_probe).
func topology_installs() -> int:
	var count := 0
	for label in _view.graph_sync_probe:
		if str(label).begins_with("refresh<-_refresh_workspace_layout"): count += int(_view.graph_sync_probe[label])
	return count

## Waits until the layout rests: SETTLE_FRAMES frames in a row with no graph
## sync, reroute or pane rect change (at most `seconds`).
const SETTLE_FRAMES := 30
func settled(seconds := 5.0) -> bool:
	var quiet := 0
	var last := counters()
	var rects: Dictionary = _view.pane_rects.duplicate()
	var deadline := Time.get_ticks_msec() + int(seconds * 1000.0)
	while quiet < SETTLE_FRAMES and Time.get_ticks_msec() < deadline:
		OS.low_processor_usage_mode = false
		await RenderingServer.frame_post_draw
		var now := counters()
		quiet = quiet + 1 if now == last and _view.pane_rects == rects else 0
		last = now
		rects = _view.pane_rects.duplicate()
	return quiet >= SETTLE_FRAMES

## One toggle with `key`'s header held (dragged, then still) through it.
func held_case(label: String, host: Node, key: String) -> bool:
	_pointer = title_point(key)
	if not _pointer.is_finite():
		check(false, "%s: a title to grab on %s" % [label, key])
		return false
	send_motion(_pointer, false)
	await process_frame
	send_button(true)
	var origin := _pointer
	for step in DRAG_STEPS:
		await process_frame
		send_motion(origin + step, true)
	await RenderingServer.frame_post_draw
	if _view.moving != key:
		send_button(false)
		check(false, "%s: the header drag starts (moving %s)" % [label, _view.moving])
		return false
	_held_key = key
	var judged := await slide_case(label, host, "held")
	_held_key = ""
	send_button(false)
	await until(func(): return _view.moving.is_empty(), 2.0)
	return judged

func finish(code: int) -> void:
	if not evidence.is_empty():
		FileAccess.open(evidence.path_join("graph-dock-slide-sync.json"), FileAccess.WRITE).store_string(JSON.stringify(trace, "  "))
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
	var host: Node = client.host
	_view = host.workspace_view
	_view.graph_sync_probe_enabled = true
	_space = ListDockSpace.for_window(host.get_window())
	host.create_terminal_window(host.pane_focus)
	var terminal_keys := func(): return _view.pane_rects.keys().filter(func(key): return host.is_terminal_pane(key))
	if not await until(func(): return terminal_keys.call().size() == 2):
		await cannot_judge("two terminal panes")
		return
	var keys: Array = terminal_keys.call()
	var graph: Node = host.agent_api.graph
	for key in keys:
		await graph.dispatch(PaneAddress.id(key), "agent.event", {"provider": "adapter", "event": "SessionStart"})
		await graph.dispatch(PaneAddress.id(key), "agent.register", {"name": key, "inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "send"}]})
	if not await until(func(): return ports_ready(keys), 5.0):
		await cannot_judge("the owner publishes the registered ports")
		return
	for pair in [[keys[0], keys[1]], [keys[1], keys[0]]]:
		var connection: Dictionary = graph.connect_nodes({"from": pair[0], "from_port": "out", "to": pair[1], "to_port": "in", "send": true})
		if connection.has("error"):
			await cannot_judge("graph connection: %s" % connection.error)
			return
	# A queued message nobody takes keeps a receipt on its wire.
	var sent: Dictionary = await graph.dispatch(PaneAddress.id(keys[0]), "graph.send", {"to": keys[1], "text": "graph dock slide receipt"})
	var receipts := false
	if sent.has("result"): receipts = await until(func(): return not _view.agent_links.waiting.is_empty(), 5.0)
	print("Receipt on screen: %s %s" % [receipts, sent.get("error", "")])
	if _space.panels_hidden:
		HostActions.run(host, "ToggleSidePanels")
	if _space._reserved == Vector4.ZERO:
		HostActions.run(host, "OpenPanel", {"name": "sessions"})
	await until(func(): return not is_instance_valid(_space._slide) and _space._reserved != Vector4.ZERO)
	if _space._reserved.x <= 0.0 and _space._reserved.z <= 0.0:
		await cannot_judge("no left or top dock to slide: %s" % _space._reserved)
		return
	await create_timer(1.0).timeout
	if _view.overview:
		await cannot_judge("not in Main View")
		return
	for label in ["main-hide", "main-show"]:
		if not await slide_case(label, host):
			await finish(2)
			return
		await create_timer(0.5).timeout
	_view.show_overview()
	await create_timer(1.0).timeout
	if not _view.overview:
		await cannot_judge("navigated Overview")
		return
	for label in ["navigated-hide", "navigated-show"]:
		if not await slide_case(label, host):
			await finish(2)
			return
		await create_timer(0.5).timeout
	# Held and floating panes, back in Main View.
	HostActions.run(host, "FitToMainView")
	if not await until(func(): return not _view.overview and not _view.uses_navigation_camera(), 5.0):
		await cannot_judge("back in Main View")
		return
	await create_timer(1.0).timeout
	# Scripted input moves no OS pointer: the drag follows these events.
	var scripted: bool = host.application.scripted_pointer
	host.application.scripted_pointer = true
	for label in ["held-hide", "held-show"]:
		if not await held_case(label, host, keys[1]):
			await finish(2)
			return
		await create_timer(0.5).timeout
	host.application.scripted_pointer = scripted
	HostActions.run(host, "ToggleTiling")
	if not await until(func(): return _view._main_tiles.is_empty(), 5.0):
		await cannot_judge("tiling off (floating panes)")
		return
	for label in ["floating-hide", "floating-show"]:
		# Free windows may still settle after tiling turns off or a slide.
		if not await settled():
			await cannot_judge("%s: the free layout rests before Cmd+B" % label)
			return
		print("%s: at rest before Cmd+B: %s" % [label, _view.pane_rects])
		if not await slide_case(label, host, "floating"):
			await finish(2)
			return
		await create_timer(0.5).timeout
	# Cmd+B while the free windows still settle: tiling back on, rest, off.
	for label in ["floating-settling-hide", "floating-settling-show"]:
		HostActions.run(host, "ToggleTiling")
		if not await until(func(): return not _view._main_tiles.is_empty(), 5.0) or not await settled():
			await cannot_judge("%s: the tiled layout rests" % label)
			return
		var installs := topology_installs()
		HostActions.run(host, "ToggleTiling")
		# The server's reply lays the free windows out (a topology install and
		# its remote-move animation): wait for both, so Cmd+B meets only the
		# physics still settling, not the reply.
		if not await until(func(): return _view._main_tiles.is_empty() and topology_installs() > installs \
				and _view._remote_move_weight <= 0.0, 5.0):
			await cannot_judge("%s: tiling off, applied by the server (installs %d -> %d, remote move %.2f)" % [
					label, installs, topology_installs(), _view._remote_move_weight])
			return
		# Cmd+B on the frame after a physics step moved the windows.
		if not await physics_moves(2.0):
			await cannot_judge("%s: the physics moves the free windows after tiling turns off" % label)
			return
		if not await slide_case(label, host, "settling"):
			await finish(2)
			return
		var resumed := await physics_moves(1.5)
		check(resumed, "%s: the physics moves the free windows again after the landing" % label)
		await create_timer(0.5).timeout
	HostActions.run(host, "ToggleTiling")
	await until(func(): return not _view._main_tiles.is_empty(), 5.0)
	await finish(0 if failures.is_empty() else 1)
