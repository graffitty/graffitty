extends SceneTree
# Run with the built Godot GDExtension:
# godot --headless --path frontends/godot/project --script res://tests/graph_reveal_smoke.gd
# Checks retained batching and CPU updates; a visible renderer measures GPU frame time.
# Exits 0 when every check passes, 1 otherwise (never waits on a failed assert).

const Wires := preload("res://scenes/GraphWireLayer.gd")
var failures: Array[String] = []

func _initialize() -> void:
	call_deferred("run")

func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)

## The headless (dummy) renderer keeps a MultiMesh's instance count but not its
## per-instance data: custom data reads back as Color() and the buffer is empty.
## Only a renderer that stores the buffer can verify the GPU-side values.
static func _renderer_keeps_instance_data() -> bool:
	var probe := MultiMesh.new()
	probe.transform_format = MultiMesh.TRANSFORM_2D
	probe.use_custom_data = true
	probe.instance_count = 1
	probe.set_instance_custom_data(0, Color(7, 0, 0, 0))
	return is_equal_approx(probe.get_instance_custom_data(0).r, 7.0)

func run() -> void:
	if not ClassDB.class_has_method(&"SceneGeometry", &"wire_instances"):
		push_error("Graph smoke requires the current SceneGeometry extension")
		quit(2)
		return
	var layer := Wires.new()
	layer.frozen = true
	root.add_child(layer)
	var started := Time.get_ticks_usec()
	for i in 300:
		var y := float(i) * 4.0
		layer.stroke(layer, PackedVector2Array([Vector2(0, y), Vector2(300, y)]), PackedVector2Array(), Color.WHITE, 1.5, "solid")
	layer.end_wires()
	var setup_us := Time.get_ticks_usec() - started
	check(layer._batches.size() == 1, "A frozen snapshot draws as one batch")
	if layer._batches.size() != 1:
		_finish()
		return
	var batch: Node2D = layer._batches["snapshot"]
	check(batch.commands.size() == 1, "Straight wires share one strip")
	var mesh: MultiMesh = batch.commands[0][1][0]
	check(mesh.instance_count == 300 and mesh.use_custom_data, "One instance per wire, with custom data")
	# Each instance's custom data is its whole wire's length (start + |length|
	# of its last record, GraphWireLayer.stroke), the source the shader reads.
	var strokes: Image = batch.material.get_shader_parameter("strokes").get_image()
	var records := strokes.get_data().to_float32_array()
	var lengths_ok := true
	for i in 300:
		lengths_ok = lengths_ok and is_equal_approx(records[i * 20 + 14] + absf(records[i * 20 + 15]), 300.0)
	check(lengths_ok, "Every packed record measures its 300 px wire")
	if _renderer_keeps_instance_data():
		var custom_ok := true
		for i in 300:
			custom_ok = custom_ok and is_equal_approx(mesh.get_instance_custom_data(i).r, 300.0)
		check(custom_ok, "Every instance carries its wire length as custom data")
	else:
		print("SKIP Instance custom data readback: this renderer (%s) keeps no MultiMesh buffer" % DisplayServer.get_name())
	layer.marker_fraction = 0.25
	layer.line(Vector2.ZERO, Vector2.ONE, Color.WHITE)
	layer.marker_fraction = 0.75
	layer.line(Vector2.ONE, Vector2(2, 2), Color.WHITE)
	layer._sync_marker_thresholds()
	layer.set_connected(0.1)
	var redraws := layer.marker_redraw_requests
	for i in 100:
		layer.set_connected(0.1001 + float(i) * 0.0001)
	check(layer.marker_redraw_requests == redraws, "Reveal steps that cross no marker threshold do not redraw")
	check(layer._batches["snapshot"] == batch, "Reveal steps keep the retained batch")
	layer.set_connected(0.5)
	check(layer.marker_redraw_requests == redraws + 1, "Crossing a marker threshold redraws once")
	check(layer._batches["snapshot"] == batch, "Crossing a threshold keeps the retained batch")
	check(is_equal_approx(float(batch.material.get_shader_parameter("connected")), 0.5), "The reveal is a shader uniform")
	print("graph reveal smoke: 300 edges setup %d us, 100 uniform updates and marker checks %d us" % [setup_us, Time.get_ticks_usec() - started - setup_us])
	_finish()

func _finish() -> void:
	print("GRAPH_REVEAL_%s" % ("FAIL" if not failures.is_empty() else "PASS"))
	quit(1 if not failures.is_empty() else 0)
