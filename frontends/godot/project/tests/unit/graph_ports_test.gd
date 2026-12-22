extends "res://tests/unit/test_case.gd"
const Ports := preload("res://scenes/GraphPorts.gd")
const Topology := preload("res://scenes/GraphVisualTopology.gd")
func manifest() -> Dictionary:
	return {"name": "Judge", "inputs": [{"id": "evaluate"}], "outputs": [
		{"id": "yes", "name": "Approved", "color": "#00ff00"},
		{"id": "no", "color": "#ff0000"}]}

func test_reroute_stems_are_grouped_by_output_socket() -> void:
	var edges := {
		"t1/yes>t2": {"from": "t1", "from_port": "yes", "to": "t2"},
		"t1/no>t2": {"from": "t1", "from_port": "no", "to": "t2"}}
	var data := {"routes": {}}
	Topology.ensure(data)
	var segments: Array = Topology.segments(data, edges)
	expect(segments.size() == 2, "Independent outputs never collapse into a shared wire")
	expect(segments[0].from != segments[1].from, "Socket identities include port IDs")


func test_node_and_output_icon_manifest_validation() -> void:
	var declaration := manifest()
	declaration["icon"] = {"text": "⚖", "font": "Symbols Nerd Font Mono"}
	declaration.outputs[0]["icon"] = "✓"
	var checked := Ports.validate(declaration)
	expect(checked.manifest.icon.font == "Symbols Nerd Font Mono", "Custom text font family survives registration")
	expect(checked.manifest.outputs[0].icon.text == "✓", "Short string icons normalize to text")
	declaration.outputs[0].icon = {"svg": "x".repeat(17000)}
	expect(Ports.validate(declaration).has("error"), "Oversized SVG is rejected")
	declaration.outputs[0].icon = {"text": 123}
	expect(Ports.validate(declaration).has("error"), "Non-text glyph is rejected")

func test_dangling_reroutes_leave_live_neighbors_connected() -> void:
	var edge := {"from": "t1", "to": "t2"}
	var key := Ports.edge_key(edge)
	var data := {"routes": {key: ["gone", "first", "missing", "keep"]},
		"reroutes": {"first": {"position": Vector2(1, 2)}, "keep": {"position": Vector2(3, 4)}}}
	var hops := Topology.segments(data, {key: edge})
	expect(hops.size() == 3, "Two live reroutes produce three hops")
	if hops.size() != 3: return
	expect(hops[0].from == "t1" and hops[0].to == "first" and hops[1].from == "first" and hops[1].to == "keep" and hops[2].from == "keep" and hops[2].to == "t2", "Segments connect consecutive live neighbors")
	Topology.prune(data, {key: edge})
	expect(data.reroutes["first"].position == Vector2(1, 2) and data.reroutes["keep"].position == Vector2(3, 4), "Pruning keeps used reroutes and their positions")
	Topology.prune(data, {})
	expect(data.routes.is_empty() and data.reroutes.is_empty(), "Removing the wire prunes its route and reroutes")
