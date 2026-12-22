extends "res://tests/unit/test_case.gd"

const Shatter := preload("res://scenes/CellShatter.gd")
const WireLayer := preload("res://scenes/GraphWireLayer.gd")


func _make_layer_with_wires(drawing: Node2D) -> Dictionary:
	var vp := SubViewport.new()
	vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	vp.add_child(drawing)
	var layer: Node3D = Shatter.new()
	layer.build_analytic_region(Vector3.ZERO, Vector3.RIGHT, Vector3.DOWN)
	layer.set_meta("wire_capture", drawing)
	return {"vp": vp, "layer": layer}


func test_static_owner_link_capture_skips_redundant_viewport_redraws_during_departure() -> void:
	var drawing: Node2D = WireLayer.new()
	drawing.frozen = true
	drawing.polyline(PackedVector2Array([Vector2.ZERO, Vector2(180, 0)]), Color("8ecaff"), 2.0, true)
	var pair := _make_layer_with_wires(drawing)
	var vp: SubViewport = pair.vp
	var layer: Node3D = pair.layer

	var redraws := 0
	for i in range(1, 31):
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, float(i) / 30.0)
		if vp.render_target_update_mode == SubViewport.UPDATE_ONCE:
			redraws += 1
	expect(redraws == 0,
		"Owner-link capture without stroke batches triggers zero viewport redraws during departure (got %d)" % redraws)
	expect(is_equal_approx(drawing._connected, 0.0),
		"Owner-link capture still tracks connected down to 0.0")

	# Reversing from 0.0 back into visible range refreshes once, then stays static.
	vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	layer.set_fly(Vector3.ZERO, 0.5)
	expect(vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
		"Returning from connected 0.0 flushes deferred viewport redraw once")
	var arrival_redraws := 0
	for i in range(1, 11):
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, 0.5 * (1.0 - float(i) / 10.0))
		if vp.render_target_update_mode == SubViewport.UPDATE_ONCE:
			arrival_redraws += 1
	expect(arrival_redraws == 0,
		"Continuing arrival over static owner links triggers zero extra viewport redraws (got %d)" % arrival_redraws)

	# Depth mode opacity fade over static owner links also avoids per-frame redraws.
	layer._material().shader = preload("res://scenes/tab_depth_3d.gdshader")
	layer.set_meta("depth_mode", true)
	layer._material().set_shader_parameter("depth_opacity", 1.0)
	layer.set_fly(Vector3.ZERO, 0.0)
	var depth_redraws := 0
	for i in range(1, 21):
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_depth_opacity(1.0 - float(i) / 20.0)
		if vp.render_target_update_mode == SubViewport.UPDATE_ONCE:
			depth_redraws += 1
	expect(depth_redraws == 0,
		"Depth-mode fade of static owner links triggers zero viewport redraws (got %d)" % depth_redraws)
	expect(is_equal_approx(drawing._connected, 0.0),
		"Depth-mode fade still drives drawing._connected to 0.0")

	vp.free()
	layer.free()


func test_command_only_markers_redraw_only_on_threshold_crossings_and_flush_after_zero() -> void:
	var drawing: Node2D = WireLayer.new()
	drawing.frozen = true
	drawing.marker_fraction = 0.5
	drawing.line(Vector2(100, 0), Vector2(108, 0), Color.WHITE, 1.0)
	drawing.marker_fraction = 0.1
	drawing.line(Vector2(20, 0), Vector2(28, 0), Color.WHITE, 1.0)
	drawing.marker_fraction = 0.0
	var pair := _make_layer_with_wires(drawing)
	var vp: SubViewport = pair.vp
	var layer: Node3D = pair.layer

	var redraws := 0
	for i in range(1, 41):
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, float(i) / 40.0)
		if vp.render_target_update_mode == SubViewport.UPDATE_ONCE:
			redraws += 1
	expect(redraws == 2,
		"40 departure frames across marker thresholds [0.1, 0.5] refresh viewport only 2 times (got %d)" % redraws)
	expect(is_equal_approx(drawing._connected, 0.0),
		"Marker-only departure finishes at connected 0.0")

	# Jumping 1.0 -> 0.0 (skipped because invisible) -> 0.05 (still below 0.1)
	# must still flush once so the initial 1.0 texture cannot flash back in.
	vp.free()
	layer.free()
	var jump_drawing: Node2D = WireLayer.new()
	jump_drawing.frozen = true
	jump_drawing.marker_fraction = 0.5
	jump_drawing.line(Vector2(100, 0), Vector2(108, 0), Color.WHITE, 1.0)
	jump_drawing.marker_fraction = 0.1
	jump_drawing.line(Vector2(20, 0), Vector2(28, 0), Color.WHITE, 1.0)
	jump_drawing.marker_fraction = 0.0
	var jump_pair := _make_layer_with_wires(jump_drawing)
	vp = jump_pair.vp
	layer = jump_pair.layer
	vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	layer.set_fly(Vector3.ZERO, 1.0)
	expect(vp.render_target_update_mode == SubViewport.UPDATE_DISABLED,
		"Invisible connected 0.0 defers viewport redraw")
	layer.set_fly(Vector3.ZERO, 0.85)
	expect(jump_drawing._connected > 0.0001 and jump_drawing._connected < 0.1,
		"Test sample lies in visible sub-threshold bucket (0.0001, 0.1)")
	expect(vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
		"Re-entering visible range after deferred 0.0 flushes stale texture once")
	vp.free()
	layer.free()


func test_gpu_stroke_capture_preserves_path_progression_and_skips_invisible_zero_frame() -> void:
	var drawing: Node2D = WireLayer.new()
	drawing.frozen = true
	drawing.begin_wires()
	drawing.stroke(drawing, PackedVector2Array([Vector2.ZERO, Vector2(200, 0)]), PackedVector2Array(), Color("89ddbd"), 1.5, "dashed")
	drawing.end_wires()
	var pair := _make_layer_with_wires(drawing)
	var vp: SubViewport = pair.vp
	var layer: Node3D = pair.layer
	var batch: Node2D = drawing._batches.get("snapshot")
	if expect(batch != null, "GPU stroke capture builds snapshot shader batch"):
		for step in [0.15, 0.35, 0.5, 0.75]:
			vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
			layer.set_fly(Vector3.ZERO, step)
			var expected := 1.0 - smoothstep(0.0, 1.0, step)
			expect(is_equal_approx(float(batch.material.get_shader_parameter("connected")), expected)
				and vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
				"Visible GPU stroke step %s updates shader connected=%s and refreshes viewport" % [step, expected])
		# Invisible terminal frame (fly = 1.0 -> connected = 0.0) skips wasted viewport rasterization.
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, 1.0)
		expect(is_equal_approx(float(batch.material.get_shader_parameter("connected")), 0.0)
			and vp.render_target_update_mode == SubViewport.UPDATE_DISABLED,
			"Connected 0.0 updates uniform without redundant viewport redraw")
		# Reversing back to visible range immediately refreshes the viewport again.
		vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
		layer.set_fly(Vector3.ZERO, 0.5)
		expect(is_equal_approx(float(batch.material.get_shader_parameter("connected")), 0.5)
			and vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
			"Reversal from 0.0 resumes GPU stroke viewport updates cleanly")
	vp.free()
	layer.free()
