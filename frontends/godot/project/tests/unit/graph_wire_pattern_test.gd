extends "res://tests/unit/test_case.gd"
const Graph := preload("res://scenes/AgentGraph.gd")
const Ports := preload("res://scenes/GraphPorts.gd")

class Overlay extends "res://scenes/AgentGraphOverlay.gd":
	var rendered_pattern := ""
	func draw_wire(_painter: CanvasItem, _points: PackedVector2Array, _color: Color,
			_width: float, dashed: bool, dotted := false) -> void:
		rendered_pattern = "dotted" if dotted else "dashed" if dashed else "solid"

func test_direct_output_style_survives_normalization_and_renaming() -> void:
	var checked := Ports.validate({"name": "My renamed composer", "inputs": [],
		"outputs": [{"id": "out", "line_style": "solid"}]})
	expect(not checked.has("error"), "Direct-output hint is accepted")
	var graph := Graph.new()
	graph.nodes = {"t1": {"manifest": checked.manifest}, "t2": {"provider": "claude"}}
	var overlay := Overlay.new()
	overlay.graph = graph
	var edge := {"from": "t1", "from_port": "out", "send": true}
	expect(overlay.wire_pattern(edge) == "solid", "Renamed direct outputs are solid")
	expect(overlay.wire_pattern({"from": "t2", "from_port": "send", "send": true}) == "dashed", "Agent Send remains conditional")
	expect(overlay.wire_pattern({"from": "t2", "from_port": "read", "read": true}) == "dashed", "Read remains dashed")
	edge.muted = true
	expect(overlay.wire_pattern(edge) == "dotted", "Mute overrides direct output style")
	edge.muted = false
	edge.stop_at = 1
	expect(overlay.wire_pattern(edge) == "dotted", "Expiry overrides direct output style")
	overlay.graph = null
	graph.free()

func test_drag_and_reconnect_resolve_the_new_output_style() -> void:
	var graph := Graph.new()
	graph.nodes = {"t1": {"manifest": {"inputs": [], "outputs": [{"id": "out", "line_style": "solid"}]}},
		"t2": {"provider": "claude"}}
	var overlay := Overlay.new()
	overlay.graph = graph
	var points := PackedVector2Array([Vector2.ZERO, Vector2(100, 0)])
	overlay.draw_preview_wire(points, "t1/out")
	expect(overlay.rendered_pattern == "solid", "New manual-output drag previews its solid wire")
	var previous := {"from": "t2", "from_port": "send", "send": true}
	overlay.draw_preview_wire(points, "t1/out", previous)
	expect(overlay.rendered_pattern == "solid", "Reconnecting to direct output updates the pattern")
	previous.muted = true
	overlay.draw_preview_wire(points, "t1/out", previous)
	expect(overlay.rendered_pattern == "dotted", "Muted reconnection stays dotted")
	previous.muted = false
	previous.stop_at = 1
	overlay.draw_preview_wire(points, "t1/out", previous)
	expect(overlay.rendered_pattern == "dotted", "Expired reconnection stays dotted")
	previous.stop_at = 0
	overlay.draw_preview_wire(points, "t2/turn_completed", previous)
	expect(overlay.rendered_pattern == "solid", "Proposed automatic mode overrides the old Send flag")
	graph.nodes.t1.manifest.outputs[0].line_style = "dashed"
	expect(overlay.wire_pattern({"from": "t1", "turn_completed": true}) == "dashed", "Implicit sole output keeps its dashed hint")
	overlay.graph = null
	graph.free()


class CompactInputOverlay extends Overlay:
	var rendered_color := Color.TRANSPARENT
	var compact_calls: Array = []
	var direct_calls: Array = []
	var snapped_socket := ""
	func draw_wire(_painter: CanvasItem, _points: PackedVector2Array, color: Color,
			_width: float, dashed: bool, dotted := false) -> void:
		rendered_color = color
		super.draw_wire(_painter, _points, color, _width, dashed, dotted)
	func snap_socket(_at: Vector2, _output: bool, _exclude_node := "") -> String:
		return snapped_socket
	func _connect_compact(source: String, target: String, source_chosen := false, target_chosen := false) -> void:
		compact_calls.append([source, target, source_chosen, target_chosen])
	func connect_sockets(source: String, target: String) -> void:
		direct_calls.append([source, target])


func test_compact_new_input_drag_previews_unchosen_and_opens_port_picker() -> void:
	var graph := Graph.new()
	graph.nodes = {
		"t1": {"manifest": {"inputs": [{"id": "in"}], "outputs": [
			{"id": "out0", "line_style": "dashed"},
			{"id": "out1", "line_style": "solid"}]}},
		"t2": {"manifest": {"inputs": [{"id": "in0"}, {"id": "in1"}], "outputs": []}},
	}
	var overlay := CompactInputOverlay.new()
	overlay.graph = graph
	overlay.editing = true
	overlay.snapped_socket = "t1/out0"
	Engine.get_main_loop().root.add_child(overlay)
	overlay.compact_nodes = {"t1": true, "t2": true}
	overlay.tools.gesture = {"kind": "new_input", "node": "t2/in0", "end": "from", "at": Vector2(100, 0)}
	var points := PackedVector2Array([Vector2.ZERO, Vector2(100, 0)])
	var synthetic := {"from": "", "to": "t2", "to_port": "in0"}
	overlay.draw_preview_wire(points, "t1/out0", overlay.tools._preview_previous_edge(synthetic))
	expect(overlay.rendered_color == overlay.UNCHOSEN_WIRE and overlay.rendered_pattern == "solid",
		"Reverse drag onto a compact output previews the neutral unchosen wire")
	var release := InputEventMouseButton.new()
	release.button_index = MOUSE_BUTTON_LEFT
	release.pressed = false
	release.position = Vector2(100, 0)
	overlay.tools._input(release)
	expect(overlay.compact_calls == [["t1/out0", "t2/in0", false, false]] and overlay.direct_calls.is_empty(),
		"Releasing a reverse drag on a compact node routes through _connect_compact")
	expect(overlay.tools.gesture.is_empty(), "Release clears the new_input gesture")
	overlay.free()
	graph.free()
