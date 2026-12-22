extends "res://tests/unit/test_case.gd"
## Sheet sockets depend only on the layout. A port button reads its size back
## from float offsets at its screen position, so deriving a socket from that
## size made far camera positions round it and rebuild every wire mid-slide.
const Graph := preload("res://tests/support/ServerGraph.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")

const RECTS := {"t1": Rect2(8, 237, 200, 100), "t2": Rect2(400, 0, 200, 200)}

func test_far_camera_positions_keep_sheet_sockets_and_geometry() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	graph.connect_nodes({"from": "t2", "to": "t1", "send": true})
	var parent := Control.new()
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	overlay.sync(RECTS, graph.edges.values(), func(p): return p, true)
	var sockets: Dictionary = overlay.sheet_sockets.duplicate()
	var rebuilds: int = overlay.geometry_rebuilds
	expect(sockets.has("in:t1/in") and sockets.has("in:t2/in"), "The fixture has sheet sockets: %s" % [sockets.keys()])
	# Fractional, far screen positions, as a sliding Main View or a far pan gives.
	for shift in [Vector2(12345.678, 9876.543), Vector2(23456.789, 8765.4321), Vector2(-3333.3337, 77777.77), Vector2(0.4, 0.6)]:
		overlay.sync(RECTS, graph.edges.values(), func(p): return p + shift, true)
		for key in sockets:
			expect(overlay.sheet_sockets.get(key) == sockets[key], "Socket %s stays at %s at screen shift %s, got %s" % [key, sockets[key], shift, overlay.sheet_sockets.get(key)])
	expect(overlay.geometry_rebuilds == rebuilds, "Camera translation never rebuilds wire geometry (%d rebuilds)" % (overlay.geometry_rebuilds - rebuilds))
	parent.free()
	graph.free()
