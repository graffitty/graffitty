extends RefCounted
## Samples graph wires over the workspace right after each draw, for smokes
## that extend another harness. The checks are graph_dock_slide_sync_smoke.gd's:
## ports on the anchors the drawn camera projects (PORT_PX), both wire ends on
## their ports as at rest, each port placed at most once per frame, at most one
## graph sync per frame, and the route, geometry and receipt work each frame did.
##
## begin(label) before the motion, end() after it: end() returns one row per
## frame_post_draw, with the process frame and draw count it ran in (to align
## rows with a harness's per-process-frame samples). After the draw, not
## before it (graph_dock_slide_sync_smoke.gd samples at frame_pre_draw): a
## pre-draw handler connected after the probe (WorkspaceView._flush_before_draw,
## one-shot each frame) still moves ports for that draw, and each row then
## counts all work that frame drew. A row reflows when it
## installs a layout, or the laid-out pane rects or the rects the overlay
## routes on (its routing_bounds) changed since the last row: work there
## follows a layout change; work elsewhere has none to follow.
## WorkspaceView.graph_sync_probe_enabled must be on (sources).

## Screen px a port may sit from its projected anchor, and a wire end from
## where it sat on its port at rest.
const PORT_PX := 1.0
## Position changes one port may take in one frame: a second is a duplicate placement.
const PORT_MOVES_PER_FRAME := 1
const SYNCS_PER_FRAME := 1
## Frames one Cmd+B may reroute or rebuild geometry in: its reflow onto the
## docks' new area.
const REBUILD_FRAMES := 1
## WorkspaceView.graph_sync_probe's label prefix for a layout install.
const LAYOUT_INSTALL := "refresh<-_refresh_workspace_layout"
## Counted work: reroutes, wire geometry rebuilds, receipt marker solves.
const KINDS := ["routes", "geometry", "receipts"]
## AgentGraphOverlay.sync's geometry snapshot, in order.
const SNAPSHOT_FIELDS := ["edge_sockets", "colors", "edge_rectangles", "routing_bounds", "routing_sockets",
		"edges", "visual", "remote_weight", "editing", "compact_nodes"]

var view: Control
var space: Control
var _rows: Array = []
var _label := ""
var _last := {}
var _probe := {}
var _snapshot: Array = []
var _wire_rest := {}
var _rects := {}
var _port_moves := {}
var _port_at := {}
var _low_processor := false
## Diagnostics (rows' "draw" field): frame_pre_draw and process_frame
## emissions since the last row, the last row's time and (process frame,
## frames drawn), how many rows that pair has had, and graph_sync_order's
## count at the last row.
var _pre_draws := 0
var _process_ticks := 0
var _last_us := 0
var _last_pair := []
var _pair_calls := 0
var _order_count := 0


func _init(workspace: Control, docks: Control) -> void:
	view = workspace
	space = docks


func counters() -> Dictionary:
	var links: Control = view.agent_links
	return {"syncs": view.graph_syncs, "routes": links.tools.route_builds,
			"geometry": links.geometry_rebuilds, "receipts": links.marker_solves}


## One axis of `point` on a pane laid out over [laid, laid_end] and shown over
## [shown, shown_end]: inside it scales with the pane; beyond an edge (a
## socket's gap) it keeps its distance from that edge.
static func shown_axis(point: float, laid: float, laid_end: float, shown: float, shown_end: float) -> float:
	if point <= laid: return shown + point - laid
	if point >= laid_end: return shown_end + point - laid_end
	return shown + (point - laid) * (shown_end - shown) / maxf(laid_end - laid, 0.001)


## A port's sheet anchor where the pane as shown (WorkspaceView.shown_rect) puts it.
func shown_anchor(key: String, anchor: Vector2) -> Vector2:
	var laid: Rect2 = view.pane_rects[key]
	var shown: Rect2 = view.shown_rect(key)
	return Vector2(shown_axis(anchor.x, laid.position.x, laid.end.x, shown.position.x, shown.end.x),
			shown_axis(anchor.y, laid.position.y, laid.end.y, shown.position.y, shown.end.y))


## Worst distance between a port and where the drawn camera projects its
## anchor on the pane as shown.
func port_error() -> float:
	var links: Control = view.agent_links
	var worst := 0.0
	for key in links.ports:
		if not view.pane_rects.has(key): continue
		for slot in links.ports[key]:
			var button: Button = links.ports[key][slot]
			if not button.has_meta("sheet_anchor"): continue
			var expected: Vector2 = view.view_point(shown_anchor(key, button.get_meta("sheet_anchor"))) - button.size * .5
			worst = maxf(worst, expected.distance_to(button.position))
	return worst


## Counts each port's position changes (item_rect_changed), new ports too.
func watch_ports() -> void:
	var links: Control = view.agent_links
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
	var links: Control = view.agent_links
	var outputs: Dictionary = links.sockets(true)
	var inputs: Dictionary = links.sockets(false)
	var ends := {}
	for link in links.links:
		var output: Button = outputs.get(link.get("from_socket", ""))
		var input: Button = inputs.get(link.get("to_socket", ""))
		if output == null or input == null: continue
		ends[link.key] = [Vector2(link.a) - (output.position + output.size * .5), Vector2(link.b) - (input.position + input.size * .5)]
	return ends


## Worst distance a wire end moved off its port since rest (`rest`: wire_ends()).
func wire_error(rest: Dictionary) -> float:
	var worst := 0.0
	var now := wire_ends()
	for key in rest:
		if not now.has(key): continue
		for end in 2: worst = maxf(worst, Vector2(now[key][end]).distance_to(rest[key][end]))
	return worst


func wires() -> int:
	return wire_ends().size()


## Enough digits to show sub-pixel drift.
static func exact(value: Variant) -> String:
	if value is Vector2: return "(%.10f, %.10f)" % [value.x, value.y]
	if value is Rect2: return "[%.10f, %.10f, %.10f, %.10f]" % [value.position.x, value.position.y, value.size.x, value.size.y]
	return str(value)


## What changed in the overlay's geometry snapshot: field -> {key: [old, new]}.
static func snapshot_changes(before: Array, after: Array) -> Dictionary:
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


## Starts sampling every drawn frame; wire ends as they sit now are the rest.
func begin(label: String) -> void:
	_label = label
	_rows = []
	watch_ports()
	_port_moves.clear()
	_last = counters()
	_probe = view.graph_sync_probe.duplicate()
	_snapshot = view.agent_links._sync_snapshot.duplicate(true)
	_wire_rest = wire_ends()
	_rects = view.pane_rects.duplicate()
	# Power saving draws only changed frames; sample every frame.
	_low_processor = OS.low_processor_usage_mode
	OS.low_processor_usage_mode = false
	RenderingServer.frame_post_draw.connect(sample)
	RenderingServer.frame_pre_draw.connect(_count_pre_draw)
	view.get_tree().process_frame.connect(_count_process)
	_pre_draws = 0
	_process_ticks = 0
	_last_us = Time.get_ticks_usec()
	_last_pair = []
	_pair_calls = 0
	_order_count = view.graph_sync_order_count
	print("%s probe: %s" % [label, JSON.stringify(handlers())])


## Stops sampling; returns the rows, labelled.
func end() -> Array:
	if RenderingServer.frame_post_draw.is_connected(sample): RenderingServer.frame_post_draw.disconnect(sample)
	if RenderingServer.frame_pre_draw.is_connected(_count_pre_draw): RenderingServer.frame_pre_draw.disconnect(_count_pre_draw)
	if view.get_tree().process_frame.is_connected(_count_process): view.get_tree().process_frame.disconnect(_count_process)
	OS.low_processor_usage_mode = _low_processor
	for row in _rows: row["case"] = _label
	return _rows


func _count_pre_draw() -> void: _pre_draws += 1
func _count_process() -> void: _process_ticks += 1


## Diagnostics: who listens to frame_pre_draw and frame_post_draw (in call
## order: object class, script, method, flags), how often this probe's
## sample is connected, and how the renderer runs. A second post-draw row per
## (process frame, frames drawn) is a second emission, not a second
## connection, when `probe_connections` is 1.
func handlers() -> Dictionary:
	var lists := {}
	for name in ["frame_pre_draw", "frame_post_draw"]:
		var list: Array = []
		for connection in RenderingServer.get_signal_connection_list(name):
			var callable: Callable = connection.callable
			var target: Object = callable.get_object()
			var script: Variant = target.get_script() if target != null else null
			list.append("%s%s.%s%s" % [target.get_class() if target != null else "?",
					"(" + script.resource_path + ")" if script is Script and not script.resource_path.is_empty() else "",
					callable.get_method(), " flags %d" % connection.flags if connection.flags != 0 else ""])
		lists[name] = list
	var mine: Array = RenderingServer.get_signal_connection_list("frame_post_draw").filter(func(connection): return connection.callable == Callable(self, "sample"))
	return {"handlers": lists, "probe_connections": mine.size(),
			"thread_model": ProjectSettings.get_setting("rendering/driver/threads/thread_model", -1),
			"godot": Engine.get_version_info().get("string", ""), "main_thread": OS.get_main_thread_id() == OS.get_thread_caller_id()}


## Runs right after each draw: what it drew and the work before it.
func sample() -> void:
	OS.low_processor_usage_mode = false
	var us: int = Time.get_ticks_usec()
	var pair: Array = [Engine.get_process_frames(), Engine.get_frames_drawn()]
	_pair_calls = _pair_calls + 1 if pair == _last_pair else 0
	_last_pair = pair
	# The probe labels (each with its engine phase and process frame) since the last row.
	var fresh: int = view.graph_sync_order_count - _order_count
	var order: Array = view.graph_sync_order.slice(maxi(0, view.graph_sync_order.size() - fresh)) if fresh > 0 else []
	_order_count = fresh + _order_count
	var draw: Dictionary = {"us": us, "since_us": us - _last_us, "call": _pair_calls, "pre_draws": _pre_draws, "process_frames": _process_ticks,
			"physics": Engine.is_in_physics_frame(), "main_thread": OS.get_main_thread_id() == OS.get_thread_caller_id(),
			"setup_ms": RenderingServer.get_frame_setup_time_cpu(),
			"draw_calls": RenderingServer.get_rendering_info(RenderingServer.RENDERING_INFO_TOTAL_DRAW_CALLS_IN_FRAME),
			"objects": RenderingServer.get_rendering_info(RenderingServer.RENDERING_INFO_TOTAL_OBJECTS_IN_FRAME), "order": order}
	_last_us = us
	_pre_draws = 0
	_process_ticks = 0
	var now := counters()
	var reflow: Variant = view.get("_fit_reflow")
	var row := {"frame": _rows.size(), "process_frame": Engine.get_process_frames(), "drawn": Engine.get_frames_drawn(), "sliding": is_instance_valid(space._slide), "zooming": view._zooming_to_main(),
			"overview": view.overview, "tile_slide": view.tile_slide != null,
			"holding": is_instance_valid(reflow) and reflow.holding(),
			"port_px": port_error(), "wire_px": wire_error(_wire_rest), "draw": draw}
	var moves := 0
	for id in _port_moves: moves = maxi(moves, _port_moves[id])
	row["port_moves"] = moves
	_port_moves.clear()
	watch_ports()
	for name in now: row[name] = now[name] - _last[name]
	_last = now
	var probe: Dictionary = view.graph_sync_probe
	var sources := {}
	for label in probe:
		var count: int = probe[label] - int(_probe.get(label, 0))
		if count != 0: sources[label] = count
	_probe = probe.duplicate()
	row["sources"] = sources
	row["installs"] = sources.keys().any(func(name): return str(name).begins_with(LAYOUT_INSTALL))
	row["relaid"] = view.pane_rects != _rects
	_rects = view.pane_rects.duplicate()
	var snapshot: Array = view.agent_links._sync_snapshot
	var routed := SNAPSHOT_FIELDS.find("routing_bounds")
	row["rerouted_rects"] = snapshot.size() > routed and _snapshot.size() > routed and snapshot[routed] != _snapshot[routed]
	row["reflow"] = row.installs or row.relaid or row.rerouted_rects
	if row.geometry > 0: row["geometry_changes"] = snapshot_changes(_snapshot, snapshot)
	_snapshot = snapshot.duplicate(true)
	_rows.append(row)


## The kinds of work `row` did (KINDS with a count).
static func work(row: Dictionary) -> Array:
	return KINDS.filter(func(kind): return int(row.get(kind, 0)) > 0)


## Diagnostics: how rows map to draws. Rows per (process frame, frames
## drawn), and per row how many frame_pre_draw and process_frame emissions
## came before it (since the last row), with the time since the last row
## (µs, min and max) for first and later rows of a pair. One pre-draw and one
## process frame per row: one real draw per row. Zero of both on a pair's
## second row: a second emission of frame_post_draw for the same draw.
static func draw_summary(rows: Array) -> Dictionary:
	var pairs := {}
	for row in rows:
		var key: String = "%d/%d" % [row.process_frame, row.drawn]
		pairs[key] = int(pairs.get(key, 0)) + 1
	var per_pair := {}
	for key in pairs: per_pair[str(pairs[key])] = int(per_pair.get(str(pairs[key]), 0)) + 1
	var calls := {}
	for row in rows:
		var draw: Dictionary = row.get("draw", {})
		if draw.is_empty(): continue
		var slot: String = "first" if int(draw.call) == 0 else "later"
		var entry: Dictionary = calls.get(slot, {"rows": 0, "pre_draws": {}, "process_frames": {}, "since_us": [1e18, 0.0]})
		entry.rows += 1
		entry.pre_draws[str(draw.pre_draws)] = int(entry.pre_draws.get(str(draw.pre_draws), 0)) + 1
		entry.process_frames[str(draw.process_frames)] = int(entry.process_frames.get(str(draw.process_frames), 0)) + 1
		entry.since_us = [minf(entry.since_us[0], draw.since_us), maxf(entry.since_us[1], draw.since_us)]
		calls[slot] = entry
	return {"rows_per_pair": per_pair, "calls": calls}
