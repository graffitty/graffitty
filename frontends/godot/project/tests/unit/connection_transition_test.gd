extends "res://tests/unit/test_case.gd"
const Transition := preload("res://scenes/TabTransition2D.gd")

class Host extends Node:
	var world: Node
	var chromiums := {}
	var sessions := {}
	var agent_api: Node

class World extends Node:
	var tab_fx_t := -1.0

class View extends "res://scenes/WorkspaceView.gd":
	func content_rect() -> Rect2: return Rect2(0, 0, 800, 600)

func test_live_connection_layers_hide_for_tab_transition_and_restore() -> void:
	var host := Host.new()
	host.world = World.new()
	var view := View.new()
	view.host = host
	# Wire layers are siblings of panes rather than children of the overlay.
	view.canvas_root.add_child(view.chromium_links.wire_layer)
	view.canvas_root.add_child(view.agent_links.wire_layer)
	for time in [-1.0, 0.0, 0.25, 1.0, -1.0]:
		host.world.tab_fx_t = time
		view._sync_chromium_links()
		expect(view.chromium_links.wire_layer.visible == (time < 0), "Filetree/Chromium live wires yield throughout the transition")
		expect(view.agent_links.wire_layer.visible == (time < 0), "Node live wires yield throughout the transition")
		expect(is_equal_approx(view.agent_links.modulate.a, 1.0 if time < 0 else 0.0), "Live sockets follow the same visibility")

func test_captured_connections_fade_with_pane_backings_in_both_styles() -> void:
	for dust in [false, true]:
		var transition := Transition.new()
		transition.dust_mode = dust
		var panel := Sprite2D.new()
		transition.add_child(panel)
		transition.panels.append(panel)
		for kind in ["wires", "sockets"]:
			var group := transition.ui_group(Vector2(300, 200), Vector2(800, 600))
			group.set_meta("graph_layer", kind)
		for progress in [0.0, 0.1, 0.3, 0.7, 1.0, 0.3, 0.1, 0.0]:
			transition.set_progress(progress)
			for group in transition.ui_groups:
				expect(is_equal_approx(group.modulate.a, panel.modulate.a), "Captured connections fade and return with the pane backing")
				expect(group.position == Vector2(300, 200) and group.scale == Vector2.ONE, "Connections never fly independently of their panes")
		transition.free()

func test_arriving_connections_fade_in_over_the_last_thirty_percent() -> void:
	var transition := Transition.new()
	transition.arriving = true
	var group := transition.ui_group(Vector2(300, 200), Vector2(800, 600))
	group.set_meta("graph_layer", "wires")
	# Flat2DWorld drives an arrival from 1 (waiting) down to 0 (landed).
	for sample in [[1.0, 0.0], [0.5, 0.0], [0.3, 0.0], [0.15, 0.5], [0.0, 1.0]]:
		transition.set_progress(sample[0])
		expect(is_equal_approx(group.modulate.a, sample[1]), "Arriving graph alpha %s at progress %s" % [sample[1], sample[0]])
		expect(group.position == Vector2(300, 200) and group.scale == Vector2.ONE, "The arriving graph never flies or scales")
	transition.free()

func test_scatter_mirrors_the_wind_and_lands_at_the_same_origin() -> void:
	var transition := Transition.new()
	var origin := Vector2(400, 300)
	var group := transition.ui_group(origin, Vector2(800, 600))
	# Keep the same gust for both directions and both phases.
	group.set_meta("rank", 0.5)
	group.set_meta("wind", Vector2(-1, 0.4))
	group.set_meta("drift", Vector2(0, 0.01))
	for arriving in [false, true]:
		transition.arriving = arriving
		transition.flight_side = 1.0
		transition.set_progress(0.5)
		var offset := group.position - origin
		expect(absf(offset.x) > 1.0, "The gust displaces the group")
		transition.flight_side = -1.0
		transition.set_progress(0.5)
		expect(group.position.is_equal_approx(origin + Vector2(-offset.x, offset.y)), "Only the lateral motion reverses")
		transition.set_progress(0.0)
		expect(group.position.is_equal_approx(origin) and group.scale.is_equal_approx(Vector2.ONE), "The assembled UI stays anchored")
	transition.free()

func test_interrupted_arrival_keeps_connections_on_the_backing_curve() -> void:
	var transition := Transition.new()
	transition.arriving = true
	var origin := Vector2(300, 200)
	var wires := transition.ui_group(origin, Vector2(800, 600))
	wires.set_meta("graph_layer", "wires")
	var outline := Sprite2D.new()
	transition.add_child(outline)
	transition.panels.append(outline)
	transition.set_progress(0.15)
	transition.retire()
	# Momentum briefly brightens the wires before the flight turns around.
	var elapsed := 0.0
	for sample in [[0.0, 0.5], [0.05, 0.576817], [0.15, 0.406166], [0.25, 0.096872], [0.4, 0.0]]:
		expect(transition.advance_retirement(sample[0] - elapsed), "The letters are still retiring")
		elapsed = sample[0]
		expect(absf(wires.modulate.a - sample[1]) < 0.00001, "Wire opacity at %s seconds" % elapsed)
		expect(is_equal_approx(wires.modulate.a, outline.modulate.a), "The outline fades with the wire")
		expect(wires.position == origin and wires.scale == Vector2.ONE, "Retiring wires stay put")
	transition.free()

func test_2d_session_transition_drives_wire_retreat_arrival_reversal_and_depth_mode() -> void:
	var WireLayer := preload("res://scenes/GraphWireLayer.gd")
	var DepthMotion := preload("res://scenes/TabDepthMotion.gd")
	# Departure (FlyAwayAndIn / FlyAway departure / scatter): input-to-output retreat (connected 1 -> 0).
	var leaving := Transition.new()
	var out_group := leaving.ui_group(Vector2(300, 200), Vector2(800, 600))
	out_group.set_meta("graph_layer", "wires")
	var out_wires: Node2D = WireLayer.new()
	out_wires.frozen = true
	out_group.add_child(out_wires)
	for sample in [[0.0, 1.0], [0.15, 0.5], [0.3, 0.0], [0.7, 0.0]]:
		leaving.set_progress(sample[0])
		expect(is_equal_approx(out_wires._connected, sample[1])
			and is_equal_approx(out_group.modulate.a, sample[1]),
			"Departing wires retract and fade to %s at progress %s" % [sample[1], sample[0]])
	leaving.free()

	# Arrival (FlyAwayAndIn / scatter): output-to-input progressive draw (connected 0 -> 1) over the last 30%.
	var entering := Transition.new()
	entering.arriving = true
	var in_group := entering.ui_group(Vector2(300, 200), Vector2(800, 600))
	in_group.set_meta("graph_layer", "wires")
	var in_wires: Node2D = WireLayer.new()
	in_wires.frozen = true
	in_group.add_child(in_wires)
	for sample in [[1.0, 0.0], [0.3, 0.0], [0.15, 0.5], [0.0, 1.0]]:
		entering.set_progress(sample[0])
		expect(is_equal_approx(in_wires._connected, sample[1])
			and is_equal_approx(in_group.modulate.a, sample[1]),
			"Arriving wires draw progressively to %s at progress %s" % [sample[1], sample[0]])
	# Interrupted scatter arrival reverses cleanly back to 0.
	entering.set_progress(0.15)
	entering.retire()
	var elapsed := 0.0
	for sample in [[0.05, 0.576817], [0.25, 0.096872], [0.4, 0.0]]:
		entering.advance_retirement(sample[0] - elapsed)
		elapsed = sample[0]
		expect(absf(in_wires._connected - sample[1]) < 0.00001
			and is_equal_approx(in_wires._connected, in_group.modulate.a),
			"Interrupted arrival reverses wire connection to %s at %s s" % [sample[1], elapsed])
	entering.free()

	# Depth / live arrival mode (FlyAway arrival & Push/Pull): progressive draw, retreat, and interrupted retirement.
	var depth_host := Node2D.new()
	var depth := Transition.new()
	depth.depth_mode = true
	depth.arriving = true
	depth.effect_control = preload("res://scenes/EffectControl.gd").new()
	depth_host.add_child(depth)
	var depth_group := depth.ui_group(Vector2(300, 200), Vector2(800, 600))
	depth_group.set_meta("graph_layer", "wires")
	depth_group.set_meta("depth_origin", depth_group.position)
	depth_group.set_meta("depth_scale", Vector2.ONE)
	var depth_wires: Node2D = WireLayer.new()
	depth_wires.frozen = true
	depth_group.add_child(depth_wires)
	# FlyAway live arrival: progress 1.0 -> 0.0 draws wires output-to-input in lockstep with depth opacity.
	for p in [1.0, 0.75, 0.5, 0.25, 0.0]:
		depth.set_progress(p)
		var expected: float = 1.0 - DepthMotion.phase(p)
		expect(is_equal_approx(depth_wires._connected, expected)
			and is_equal_approx(depth_group.modulate.a, expected),
			"2D depth_mode/FlyAway arrival draws wires to %s at progress %s" % [expected, p])
	# Push/Pull departure: progress 0.0 -> 1.0 retracts wires input-to-output in lockstep with depth opacity.
	depth.arriving = false
	for p in [0.0, 0.25, 0.5, 0.75, 1.0]:
		depth.set_progress(p)
		var expected: float = 1.0 - DepthMotion.phase(p)
		expect(is_equal_approx(depth_wires._connected, expected)
			and is_equal_approx(depth_group.modulate.a, expected),
			"2D depth_mode departure retracts wires to %s at progress %s" % [expected, p])
	# Interrupted FlyAway live arrival: retire() + advance_retirement() retracts smoothly to 0.
	depth.arriving = true
	depth.set_progress(0.35)
	var before_retire: float = depth_wires._connected
	expect(before_retire > 0.5 and before_retire < 1.0, "Mid-flight FlyAway live arrival is partially drawn")
	depth.retire()
	depth.advance_retirement(DepthMotion.RETIRE_DURATION * 0.5)
	expect(depth_wires._connected > 0.0 and depth_wires._connected < before_retire
		and is_equal_approx(depth_wires._connected, depth_group.modulate.a),
		"Interrupted 2D depth_mode arrival retracts wires with opacity")
	depth.advance_retirement(DepthMotion.RETIRE_DURATION)
	expect(is_equal_approx(depth_wires._connected, 0.0) and is_equal_approx(depth_group.modulate.a, 0.0),
		"Completed 2D depth_mode retirement finishes at connected 0")
	depth_host.free()

func test_3d_cell_shatter_wire_capture_retracts_arrives_and_handles_depth_mode_and_interruption() -> void:
	var Shatter := preload("res://scenes/CellShatter.gd")
	var WireLayer := preload("res://scenes/GraphWireLayer.gd")
	var DepthMotion := preload("res://scenes/TabDepthMotion.gd")
	var vp := SubViewport.new()
	vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	var layer: Node3D = Shatter.new()
	layer.build_analytic_region(Vector3.ZERO, Vector3.RIGHT, Vector3.DOWN)
	var drawing: Node2D = WireLayer.new()
	drawing.frozen = true
	vp.add_child(drawing)
	layer.set_meta("wire_capture", drawing)
	# Scatter / FlyAway departure (fly 0 -> 1): connected 1 -> 0.
	for sample in [[0.0, 1.0], [0.5, 0.5], [1.0, 0.0]]:
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, sample[0])
		expect(is_equal_approx(drawing._connected, sample[1]),
			"3D departure wire connected %s at fly %s" % [sample[1], sample[0]])
	# Scatter arrival (fly 1 -> 0): connected 0 -> 1.
	for sample in [[0.5, 0.5], [0.0, 1.0]]:
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, sample[0])
		expect(is_equal_approx(drawing._connected, sample[1])
			and vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
			"3D arrival wire connected %s at fly %s and refreshes viewport" % [sample[1], sample[0]])
	# Depth / FlyAway live arrival mode (tab_depth_3d.gdshader): draws 0 -> 1 and retracts on interruption.
	layer._material().shader = preload("res://scenes/tab_depth_3d.gdshader")
	layer.set_meta("depth_mode", true)
	layer._material().set_shader_parameter("depth_opacity", 1.0)
	for p in [1.0, 0.5, 0.0]:
		var phase: float = DepthMotion.phase(p)
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, phase)
		var expected: float = 1.0 - phase
		expect(is_equal_approx(drawing._connected, expected),
			"3D depth_mode/FlyAway live arrival draws wires to %s at progress %s" % [expected, p])
	# Interrupted 3D depth_mode layer retires via set_depth_opacity -> retracts smoothly to 0.
	layer.set_fly(Vector3.ZERO, DepthMotion.phase(0.35))
	var mid_connected: float = drawing._connected
	vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	layer.set_depth_opacity(0.5)
	expect(is_equal_approx(drawing._connected, mid_connected * 0.5)
		and vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
		"Interrupted 3D depth_mode wire capture retracts in lockstep with depth_opacity")
	layer.set_depth_opacity(0.0)
	expect(is_equal_approx(drawing._connected, 0.0),
		"Completed 3D depth_mode retirement finishes at connected 0")
	vp.free()
	layer.free()

func test_queue_indicators_and_arrows_clip_to_visible_wire_portion() -> void:
	var Overlay := preload("res://scenes/AgentGraphOverlay.gd")
	var WireLayer := preload("res://scenes/GraphWireLayer.gd")
	var Graph := preload("res://scenes/AgentGraph.gd")
	var Geometry := preload("res://scenes/GraphLinkGeometry.gd")
	var overlay: Control = Overlay.new()
	var graph: Node = Graph.new()
	var key := "t1/send>t2/in"
	graph.edges = {key: {"from": "t1", "to": "t2", "revision": 1}}
	overlay.graph = graph
	overlay._layout_project = func(p: Vector2) -> Vector2: return p
	var pts := PackedVector2Array([Vector2(0, 50), Vector2(100, 50), Vector2(200, 50)])
	var lengths: PackedFloat32Array = Geometry.distances(pts)
	var controls: PackedVector2Array = Geometry.controls(pts[0], pts[-1])
	overlay.sheet_links = [{
		"key": key,
		"source": "t1",
		"target": "t2",
		"from_socket": "t1/send",
		"points": pts,
		"lengths": lengths,
		"controls": controls,
		"first_controls": controls,
		"revision": 1,
	}]
	# Outgoing queue (received omitted -> defaults false, near output at 12/200 = 0.06)
	# and received queue (at input end = 1.0).
	overlay.waiting = {
		"q_out": {"source": "t1", "target": "t2", "key": key, "revision": 1},
		"q_in": {"source": "t1", "target": "t2", "key": key, "revision": 1, "received": true},
	}
	var copy: Node2D = WireLayer.new()
	copy.frozen = true
	copy.include_selection = false
	copy.sheet_coordinates = true
	overlay.draw_established_links(copy)
	var arrow_end: int = copy.commands.size()
	copy.sheet_coordinates = false
	overlay.draw_markers(copy)
	expect(is_equal_approx(copy.marker_fraction, 0.0), "draw_markers resets marker_fraction after painting")
	expect(arrow_end > 0 and copy.commands.size() > arrow_end, "Snapshot records arrowhead and queue marker commands")
	var has_fraction := func(target: float, at_connected: float) -> bool:
		copy.set_connected(at_connected)
		for cmd in copy.commands:
			if cmd.size() >= 3 and is_equal_approx(float(cmd[2]), target) and copy._command_visible(cmd):
				return true
		return false
	# Received queue (1.0) clips first on retreat, arrow (0.5) clips at midpoint, outgoing clock (0.06) clips near output.
	expect(has_fraction.call(1.0, 1.0) and not has_fraction.call(1.0, 0.9), "Received queue indicator clips as soon as wire retreats from input")
	expect(has_fraction.call(0.5, 0.6) and not has_fraction.call(0.5, 0.4), "Arrowhead clips when wire retreats past midpoint")
	expect(has_fraction.call(0.06, 0.1) and not has_fraction.call(0.06, 0.05), "Outgoing queue indicator stays visible until wire retreats past it")
	expect(not has_fraction.call(0.06, 0.0), "No queue indicator leaks at connected 0.0")
	copy.free()
	overlay.free()
	graph.free()
