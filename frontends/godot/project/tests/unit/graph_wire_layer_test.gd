extends "res://tests/unit/test_case.gd"
const Layer := preload("res://scenes/GraphWireLayer.gd")

class Painter extends Node2D:
	var batches: Array[PackedVector2Array] = []
	func polyline(_points: PackedVector2Array, _color: Color, _width: float, _antialiased: bool) -> void:
		pass
	func multiline(points: PackedVector2Array, _color: Color, _width: float, _antialiased: bool) -> void:
		batches.append(points)

func test_collapsed_dashed_wire_does_not_submit_empty_multiline() -> void:
	var overlay := preload("res://scenes/AgentGraphOverlay.gd").new()
	var painter := Painter.new()
	var start := Vector2(100, 200)
	overlay.draw_wire(painter, PackedVector2Array([start, start]), Color.WHITE, 3.0, true)
	expect(painter.batches.is_empty(), "Coincident drag endpoints do not reach draw_multiline")
	overlay.draw_wire(painter, PackedVector2Array([start, start + Vector2(40, 0)]), Color.WHITE, 3.0, true)
	expect(painter.batches.size() == 1 and painter.batches[0].size() >= 2
		and painter.batches[0].size() % 2 == 0, "Dragging away from the port draws complete dash pairs")
	painter.free()
	overlay.free()

func test_retained_multiline_rejects_incomplete_endpoint_pairs() -> void:
	var layer := Layer.new()
	layer.frozen = true
	layer.multiline(PackedVector2Array(), Color.WHITE)
	layer.multiline(PackedVector2Array([Vector2.ZERO, Vector2.ONE, Vector2(2, 2)]), Color.WHITE)
	expect(layer.commands.is_empty(), "Invalid batches cannot be retained for a later draw")
	layer.multiline(PackedVector2Array([Vector2.ZERO, Vector2.ONE]), Color.WHITE)
	expect(layer.commands.size() == 1, "A valid endpoint pair is retained")
	layer.free()

func test_zoom_width_changes_reuse_the_ribbon_style_texture() -> void:
	var layer := Layer.new()
	layer.frozen = true
	var path := PackedVector2Array([Vector2.ZERO, Vector2(100, 0)])
	var styles := [[Color.RED, "solid"], [Color.BLUE, "dashed"]]
	layer.patterned_ribbon(path, styles, 8.0, 1.0)
	var texture: Texture2D = layer.commands[0][1][3]
	layer.commands.clear()
	layer.patterned_ribbon(path, styles, 40.0, 5.0)
	expect(layer.commands[0][1][3] == texture, "Zooming changes geometry without uploading the color/pattern texture again")
	styles[1][1] = "dotted"
	layer.commands.clear()
	layer.patterned_ribbon(path, styles, 40.0, 5.0)
	expect(layer.commands[0][1][3] != texture, "Changing delivery style refreshes the texture")
	layer.free()

func test_compact_ribbon_preserves_godot_rgba8_and_period() -> void:
	var core := preload("res://scenes/GraphLinkGeometry.gd")._core()
	var palette := Image.create(2, 1, false, Image.FORMAT_RGBA8)
	palette.set_pixel(0, 0, Color(0.125, 0.375, 0.625, 0.875))
	palette.set_pixel(1, 0, Color(0.25, 0.5, 0.75, 0.3))
	var image: Image = core.ribbon_image(palette.get_data(), PackedByteArray([1, 2]))
	expect(image.get_size() == Vector2i(64, 8), "One 32-by-8 tile per compact wire")
	expect(image.get_pixel(9, 3) == palette.get_pixel(0, 0) and image.get_pixel(10, 3) == Color.TRANSPARENT, "Dash ends after ten texels")
	expect(image.get_pixel(35, 3) == palette.get_pixel(1, 0) and image.get_pixel(39, 3) == Color.TRANSPARENT, "Muted dot keeps its alpha and gap")
	expect(core.ribbon_period(31.25, 2, 1.0) == 31.25 and core.ribbon_period(300.0, 2, 1.5) == 96.0, "Short and repeating UV periods match the core")

func test_distant_pulse_uses_local_geometry_without_moving_its_center() -> void:
	var layer := Layer.new()
	layer.frozen = true
	var center := Vector2(100000,500000)
	layer.circle(center,1.55,Color.WHITE)
	expect(layer.commands.size()==3,"A visible pulse records a transform, polygon, and reset")
	if layer.commands.size()==3:
		var origin: Vector2 = layer.commands[0][1][0]
		var vertices: PackedVector2Array = layer.commands[1][1][0]
		expect(vertices[0]==Vector2.ZERO,"Triangulation starts at a local origin")
		expect(origin.distance_to(center+Vector2(1.55,0))<.02,"The local transform preserves the pulse position")
		expect(not Geometry2D.triangulate_polygon(vertices).is_empty(),"The distant small pulse is triangulatable")
		expect(layer.commands[2][1][0]==Vector2.ZERO,"The next wire inherits no drawing offset")
	layer.free()

func test_collapsed_projection_does_not_submit_an_invalid_polygon() -> void:
	var layer := Layer.new()
	layer.frozen = true
	layer.unproject = func(_point): return Vector2(12,34)
	layer.circle(Vector2(300,400),3.2,Color.WHITE)
	expect(layer.commands.is_empty(),"A collapsed offscreen pulse cannot open a rendering diagnostic")
	layer.free()

# GraphStroke reads raw sRGB stroke colors. In an HDR 2D (linear) viewport it
# must decode them, or #89ddbd shows as about #c2efdf instead of v0.0.15's color.
# Unit tests run outside the scene tree, so the viewport flag is stubbed.
class HdrLayer extends "res://scenes/GraphWireLayer.gd":
	var hdr := true
	func _linear_output() -> bool:
		return hdr

func test_gpu_strokes_decode_srgb_only_in_hdr_2d_viewports() -> void:
	var layer := HdrLayer.new()
	layer.begin_wires()
	var entry: Node2D = layer.wire_entry("t1/send>t2/in", ["send"], "t1")
	layer.stroke(entry, PackedVector2Array([Vector2.ZERO, Vector2(100, 0)]), PackedVector2Array(), Color("89ddbd"), 1.5, "dashed")
	layer.end_wires()
	var batch: Node2D = layer._batches.get("t1")
	if expect(batch != null, "A Send wire is batched for the GPU stroke shader"):
		var material: ShaderMaterial = batch.material
		expect(material.get_shader_parameter("linear_output") == true, "An HDR 2D viewport decodes sRGB stroke colors")
		layer.hdr = false
		layer._draw_body()
		expect(material.get_shader_parameter("linear_output") == false, "An sRGB viewport writes stroke colors unchanged")
		layer.hdr = true
		layer._draw_body()
		expect(material.get_shader_parameter("linear_output") == true, "Switching back to HDR 2D decodes again")
	layer.free()

func test_frozen_snapshot_tracks_wire_lengths_and_connected_uniform() -> void:
	var layer := Layer.new()
	layer.frozen = true
	layer.begin_wires()
	var straight := PackedVector2Array([Vector2.ZERO, Vector2(100, 0), Vector2(200, 0)])
	var cubic := preload("res://scenes/GraphLinkGeometry.gd").controls(Vector2.ZERO, Vector2(160, 80))
	layer.stroke(layer, straight, PackedVector2Array(), Color("89ddbd"), 1.5, "dashed")
	layer.stroke(layer, PackedVector2Array([Vector2.ZERO, Vector2(160, 80)]), cubic, Color("8ecaff"), 1.5, "solid")
	expect(layer._wire_lengths[0].size() == 1 and layer._wire_lengths[0][0] > 160.0,
		"Cubic stroke carries its arc length for fragment clipping")
	expect(layer._wire_lengths[1].size() == 2
		and is_equal_approx(layer._wire_lengths[1][0], 200.0)
		and is_equal_approx(layer._wire_lengths[1][1], 200.0),
		"Multi-segment linear stroke stores full wire length on every segment")
	layer.end_wires()
	var batch: Node2D = layer._batches.get("snapshot")
	if expect(batch != null, "Frozen snapshot flushes strokes into a single shader batch"):
		var material: ShaderMaterial = batch.material
		expect(is_equal_approx(float(material.get_shader_parameter("connected")), 1.0), "Fresh snapshot starts fully connected")
		expect(layer._wire_lengths[0].is_empty() and layer._wire_lengths[1].is_empty(), "Flushing clears temporary wire lengths")
		# Curve multimesh is first (1 instance), linear multimesh is second (2 segments sharing total length 200).
		if expect(batch.commands.size() == 2, "Snapshot creates separate cubic and linear multimeshes"):
			var curve_mm: MultiMesh = batch.commands[0][1][0]
			var line_mm: MultiMesh = batch.commands[1][1][0]
			expect(curve_mm.use_custom_data and curve_mm.instance_count == 1,
				"Cubic multimesh enables custom data for its stroke instance")
			expect(line_mm.use_custom_data and line_mm.instance_count == 2,
				"Linear multimesh enables custom data for both segment instances")
			if DisplayServer.get_name() != "headless":
				expect(curve_mm.get_instance_custom_data(0).r > 160.0, "Cubic GPU custom data carries arc length")
				expect(is_equal_approx(line_mm.get_instance_custom_data(0).r, 200.0)
					and is_equal_approx(line_mm.get_instance_custom_data(1).r, 200.0),
					"Linear GPU custom data carries full wire length on every segment")
		expect(layer.set_connected(0.45), "Changing connected returns true")
		expect(is_equal_approx(float(material.get_shader_parameter("connected")), 0.45), "set_connected forwards normalized clip distance to shader")
		expect(not layer.set_connected(0.45), "Unchanged connected avoids redundant redraws")
		# Re-flushing while partially connected initializes the new batch at the current connected value.
		layer.stroke(layer, straight, PackedVector2Array(), Color("89ddbd"), 1.5, "solid")
		layer.end_wires()
		var rebuilt: Node2D = layer._batches.get("snapshot")
		expect(rebuilt != null and is_equal_approx(float(rebuilt.material.get_shader_parameter("connected")), 0.45),
			"Rebuilt snapshot inherits current connected progress")
	layer.free()

func test_frozen_commands_and_ribbons_clip_to_visible_portion_and_hide_at_zero() -> void:
	var layer := Layer.new()
	layer.frozen = true
	layer.marker_fraction = 0.0
	layer.line(Vector2.ZERO, Vector2(10, 0), Color.WHITE, 1.0)
	layer.marker_fraction = 0.15
	layer.line(Vector2(15, 0), Vector2(20, 0), Color.WHITE, 1.0)
	layer.marker_fraction = 0.5
	layer.line(Vector2(50, 0), Vector2(55, 0), Color.WHITE, 1.0)
	layer.marker_fraction = 1.0
	layer.line(Vector2(95, 0), Vector2(100, 0), Color.WHITE, 1.0)
	layer.marker_fraction = 0.0
	var marker_count := layer.commands.size()
	var ribbon := PackedVector2Array([Vector2.ZERO, Vector2(25, 0), Vector2(50, 0), Vector2(75, 0), Vector2(100, 0)])
	layer.patterned_ribbon(ribbon, [[Color.RED, "solid"], [Color.BLUE, "dashed"]], 8.0, 1.0)
	var count_visible := func(start: int, stop: int) -> int:
		var visible := 0
		for i in range(start, stop):
			if layer._command_visible(layer.commands[i]):
				visible += 1
		return visible
	expect(count_visible.call(0, marker_count) == 4 and count_visible.call(marker_count, layer.commands.size()) == 4,
		"Full connected draws all markers and ribbon segments")
	layer.set_connected(0.6)
	expect(count_visible.call(0, marker_count) == 3 and count_visible.call(marker_count, layer.commands.size()) == 2,
		"At 0.6 only markers and ribbon segments within 60% from output remain visible")
	layer.set_connected(0.2)
	expect(count_visible.call(0, marker_count) == 2 and count_visible.call(marker_count, layer.commands.size()) == 0,
		"Retracting past 0.5 hides the midpoint arrow while keeping the 0.15 outgoing marker")
	layer.set_connected(0.0)
	expect(count_visible.call(0, marker_count) == 0 and count_visible.call(marker_count, layer.commands.size()) == 0,
		"At connected 0.0 no fraction-tagged markers, zero-fraction draws, or ribbon quads leak")
	layer.free()

func test_set_connected_queues_canvas_redraw_only_across_marker_thresholds() -> void:
	var layer := Layer.new()
	layer.frozen = true
	layer.begin_wires()
	layer.stroke(layer, PackedVector2Array([Vector2.ZERO, Vector2(200, 0)]), PackedVector2Array(), Color("89ddbd"), 1.5, "dashed")
	layer.end_wires()
	# Pure GPU strokes with no canvas commands never trigger canvas queue_redraw on set_connected.
	for step in [0.9, 0.7, 0.5, 0.2, 0.0, 0.5, 1.0]:
		layer.set_connected(step)
	expect(layer.marker_redraw_requests == 0, "Pure GPU strokes update shader uniform with zero canvas redraws")
	# Add 50 midpoint arrowheads at 0.5 and 1 outgoing clock at 0.1 -> only 2 unique thresholds (0.1, 0.5).
	layer.marker_fraction = 0.5
	for i in 50:
		layer.line(Vector2(100, i), Vector2(106, i), Color.WHITE, 1.0)
	layer.marker_fraction = 0.1
	layer.line(Vector2(20, 0), Vector2(24, 0), Color.WHITE, 1.0)
	layer.marker_fraction = 0.0
	# Sweep 40 departure frames (1.0 -> 0.0): redraws only when crossing 0.5 and 0.1 (not 40 times),
	# and sorts unique thresholds once rather than per frame.
	for i in range(1, 41):
		layer.set_connected(1.0 - float(i) / 40.0)
	expect(layer.marker_redraw_requests == 2,
		"40 retreat frames across thresholds [0.1, 0.5] queue only 2 canvas redraws (got %d)" % layer.marker_redraw_requests)
	expect(layer._threshold_rebuilds == 1,
		"Threshold table is sorted once and reused via bsearch across all frames (got %d)" % layer._threshold_rebuilds)
	layer.free()

# Prompt 19: wires must draw without a RenderingDevice (Compatibility/OpenGL
# fallback, headless). The stroke path uses only canvas MultiMesh, an RGBAF
# ImageTexture and builtins GLES3 provides (INSTANCE_ID, INSTANCE_CUSTOM).
func test_gpu_strokes_need_no_rendering_device_and_keep_compatibility_srgb() -> void:
	var layer := Layer.new()
	layer.begin_wires()
	var entry: Node2D = layer.wire_entry("t1/send>t2/in", ["send"], "t1")
	layer.stroke(entry, PackedVector2Array([Vector2.ZERO, Vector2(100, 0)]), PackedVector2Array(), Color("89ddbd"), 1.5, "dashed")
	layer.end_wires()
	var batch: Node2D = layer._batches.get("t1")
	if expect(batch != null, "A wire batches through canvas resources, not RenderingDevice"):
		var material: ShaderMaterial = batch.material
		var texture := material.get_shader_parameter("strokes") as ImageTexture
		expect(texture != null and texture.get_format() == Image.FORMAT_RGBAF and texture.get_width() == 5,
			"One stroke is five RGBAF texels that GLES3 reads with texelFetch")
		expect(batch.commands.size() == 1 and batch.commands[0][0] == &"draw_multimesh", "The stroke is one canvas MultiMesh draw")
	var code: String = preload("res://scenes/GraphStroke.gdshader").code
	var guard := code.find("#if CURRENT_RENDERER != RENDERER_COMPATIBILITY")
	var decode := code.find("if (linear_output) COLOR.rgb = srgb_to_linear(COLOR.rgb);")
	expect(guard >= 0 and decode > guard and code.find("#endif", guard) > decode,
		"Compatibility draws 2D in sRGB even in an HDR viewport, so it never decodes")
	layer.free()
