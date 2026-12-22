extends "res://tests/unit/test_case.gd"
## Cmd+B in Main View: the tiles slide with the docks (TileSlidePath) while
## the camera stays. The graph overlay keeps its cached routes on the laid-out
## rects and maps what it shows: wires, ports and markers stay on the shown
## panes (ports within 1 px of their edge; floating panes only move; a held
## pane stays where sync puts it), and nothing reroutes per frame.
const Graph := preload("res://tests/support/ServerGraph.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
## Main View laid out for the docks hidden (the target), shown in the area
## of the docks still shown (on screen at the slide's start).
const TARGET := Rect2(8, 50, 1264, 738)
const SHOWN := Rect2(316, 50, 908, 738)
const TILED := {"t1": Rect2(12, 54, 626, 730), "t2": Rect2(646, 54, 622, 730)}


func _overlay(graph: Node, parent: Node) -> Control:
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	overlay.sync(TILED, graph.edges.values(), func(p): return p, true, TILED)
	return overlay


func _graph() -> Node:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	return graph


func test_wires_and_ports_follow_the_shown_tiles_without_rerouting() -> void:
	var graph := _graph()
	var parent := Control.new()
	var overlay := _overlay(graph, parent)
	var routed: PackedVector2Array = overlay.links[0].points.duplicate()
	var rebuilds: int = overlay.geometry_rebuilds
	var socket: Button = overlay.sockets(true)[overlay.sheet_links[0].from_socket]
	var anchor: Vector2 = socket.get_meta("sheet_anchor")
	for weight in [0.0, 0.25, 0.5, 0.75]:
		var current := Rect2(SHOWN.position.lerp(TARGET.position, weight), SHOWN.size.lerp(TARGET.size, weight))
		var slide: RefCounted = Layout._core().tile_slide(TARGET, current, TILED)
		overlay.set_tile_slide(slide)
		# A frame's layout pass passes the laid-out rects again: still no reroute.
		overlay.sync(TILED, graph.edges.values(), func(p): return p, true, TILED)
		expect(overlay.geometry_rebuilds == rebuilds, "%.2f: the slide reroutes nothing" % weight)
		expect(overlay.sheet_links[0].points == routed, "%.2f: the cached route stays as laid out" % weight)
		var shown: PackedVector2Array = overlay.links[0].points
		expect(shown.size() == routed.size(), "%.2f: the shown wire keeps the route's bends" % weight)
		for i in routed.size():
			expect(shown[i].distance_to(slide.point(routed[i])) < 0.01, "%.2f: bend %d maps with the tiles" % [weight, i])
		var tile: Rect2 = slide.tile(TILED.t1)
		var center: Vector2 = socket.position + socket.size * 0.5
		expect(absf(center.x - (tile.end.x + 6.0)) <= 1.0, "%.2f: the output port stays on the shown tile's edge (%.2f vs %.2f)" % [weight, center.x, tile.end.x + 6.0])
		expect(center.distance_to(slide.point(anchor)) <= 1.0, "%.2f: the port follows its anchor" % weight)
		expect(overlay.links[0].a.distance_to(center) <= 1.0, "%.2f: the wire leaves the shown port" % weight)
		expect(overlay.pane_screen_bounds.t1.is_equal_approx(tile), "%.2f: pane bounds are the shown tile" % weight)
	overlay.set_tile_slide(Layout._core().tile_slide(TARGET, TARGET, TILED))
	expect(overlay.tile_slide == null, "The slide's end (an identity) shows the layout")
	expect(overlay.links[0].points == routed, "At rest the wire is the cached route")
	var resting: Vector2 = socket.position + socket.size * 0.5
	expect(resting.distance_to(anchor) <= 1.0, "At rest the port is at its anchor")
	parent.free()
	graph.free()


func test_a_graph_change_mid_slide_keeps_the_slide() -> void:
	var graph := _graph()
	var parent := Control.new()
	var overlay := _overlay(graph, parent)
	var slide: RefCounted = Layout._core().tile_slide(TARGET, SHOWN, TILED)
	overlay.set_tile_slide(slide)
	graph.nodes["t3"] = {"provider": "codex"}
	graph.connect_nodes({"from": "t2", "to": "t1", "send": true})
	overlay.sync(TILED, graph.edges.values(), func(p): return p, true, TILED)
	for link in overlay.sheet_links:
		var shown: Dictionary = overlay._shown_link(link)
		expect(shown.points[0].distance_to(slide.point(link.points[0])) < 0.01 and shown.points[-1].distance_to(slide.point(link.points[-1])) < 0.01,
				"A rebuilt route (%s) shows through the slide" % link.key)
	parent.free()
	graph.free()


func test_a_floating_pane_keeps_its_ports_and_wire_ends() -> void:
	var graph := _graph()
	var parent := Control.new()
	var overlay := _overlay(graph, parent)
	# t2 floats: only t1 is a tile, and t2 moves with the area's origin.
	var slide: RefCounted = Layout._core().tile_slide(TARGET, SHOWN, {"t1": TILED.t1})
	overlay.set_tile_slide(slide, ["t2"])
	var shift: Vector2 = slide.floating(Rect2()).position
	var input: Button = overlay.sockets(false)[overlay.sheet_links[0].to_socket]
	var output: Button = overlay.sockets(true)[overlay.sheet_links[0].from_socket]
	var input_center: Vector2 = input.position + input.size * 0.5
	var output_center: Vector2 = output.position + output.size * 0.5
	expect(input_center.distance_to(input.get_meta("sheet_anchor") + shift) <= 1.0, "The floating pane's port moves with the area")
	expect(output_center.distance_to(slide.point(output.get_meta("sheet_anchor"))) <= 1.0, "The tile's port maps with the tile")
	var link: Dictionary = overlay.links[0]
	expect(link.a.distance_to(output_center) <= 1.0 and link.b.distance_to(input_center) <= 1.0,
			"The wire stays on both shown ports (%s, %s vs %s, %s)" % [link.a, link.b, output_center, input_center])
	expect(overlay.pane_screen_bounds.t2.is_equal_approx(slide.floating(TILED.t2)), "The floating pane keeps its size")
	parent.free()
	graph.free()


func test_a_held_pane_keeps_its_ports_where_sync_puts_them() -> void:
	var graph := _graph()
	var parent := Control.new()
	var overlay := _overlay(graph, parent)
	# t2 is dragged: it stays under the pointer while t1 slides as a tile.
	var slide: RefCounted = Layout._core().tile_slide(TARGET, SHOWN, {"t1": TILED.t1})
	overlay.set_tile_slide(slide, [], ["t2"])
	var input: Button = overlay.sockets(false)[overlay.sheet_links[0].to_socket]
	var input_center: Vector2 = input.position + input.size * 0.5
	expect(input_center.distance_to(input.get_meta("sheet_anchor")) <= 1.0, "The held pane's port stays at its anchor")
	expect(overlay.links[0].b.distance_to(input_center) <= 1.0, "The wire ends on the held pane's port")
	expect(overlay.pane_screen_bounds.t2.is_equal_approx(TILED.t2), "The held pane's bounds stay as given")
	parent.free()
	graph.free()


## A slide frame as WorkspaceView.refresh() runs it: set_tile_slide without
## placing (place false), then the frame's sync. Each port moves at most once
## and lands where its shown pane puts it; both wire ends stay on the ports.
## Tiles, a floating pane (moves with the area) and a held pane (stays).
func test_a_slide_frame_places_each_port_once() -> void:
	for mode in ["tiles", "floating", "held"]:
		var graph := _graph()
		var parent := Control.new()
		var overlay := _overlay(graph, parent)
		var moves := {}
		var buttons: Array = overlay.sockets(true).values() + overlay.sockets(false).values()
		for button: Button in buttons:
			var id := button.get_instance_id()
			moves[id] = [0, button.position]
			button.item_rect_changed.connect(func():
				if not is_instance_valid(button) or button.position == moves[id][1]: return
				moves[id] = [moves[id][0] + 1, button.position]
			)
		var tiles: Dictionary = TILED if mode == "tiles" else {"t1": TILED.t1}
		var floating: Array = ["t2"] if mode == "floating" else []
		var held: Array = ["t2"] if mode == "held" else []
		for weight in [0.25, 0.5, 0.75]:
			var current := Rect2(SHOWN.position.lerp(TARGET.position, weight), SHOWN.size.lerp(TARGET.size, weight))
			var slide: RefCounted = Layout._core().tile_slide(TARGET, current, tiles)
			for id in moves: moves[id][0] = 0
			overlay.set_tile_slide(slide, floating, held, false)
			overlay.sync(TILED, graph.edges.values(), func(p): return p, true, TILED)
			var label := "%s %.2f" % [mode, weight]
			for button: Button in buttons:
				expect(moves[button.get_instance_id()][0] <= 1, "%s: a port is placed once per frame (%d moves)" % [label, moves[button.get_instance_id()][0]])
			var input: Button = overlay.sockets(false)[overlay.sheet_links[0].to_socket]
			var output: Button = overlay.sockets(true)[overlay.sheet_links[0].from_socket]
			var input_center: Vector2 = input.position + input.size * 0.5
			var output_center: Vector2 = output.position + output.size * 0.5
			var anchor: Vector2 = input.get_meta("sheet_anchor")
			var expected: Vector2 = slide.point(anchor)
			if mode == "floating": expected = anchor + slide.floating(Rect2()).position
			elif mode == "held": expected = anchor
			expect(input_center.distance_to(expected) <= 1.0, "%s: t2's port shows on its pane (%s vs %s)" % [label, input_center, expected])
			expect(output_center.distance_to(slide.point(output.get_meta("sheet_anchor"))) <= 1.0, "%s: t1's port maps with its tile" % label)
			var link: Dictionary = overlay.links[0]
			expect(link.a.distance_to(output_center) <= 1.0 and link.b.distance_to(input_center) <= 1.0,
					"%s: the wire stays on both shown ports (%s, %s vs %s, %s)" % [label, link.a, link.b, output_center, input_center])
		parent.free()
		graph.free()
