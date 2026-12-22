extends SceneTree
## Run with a display. Timings cover CPU setup and uniform updates, excluding frame waits.
const Layer := preload("res://scenes/GraphWireLayer.gd")
const Geometry := preload("res://scenes/GraphLinkGeometry.gd")

func _initialize() -> void:
	run.call_deferred()

func run() -> void:
	if DisplayServer.get_name() == "headless":
		print("SKIP Graph wire pixel benchmark requires a rendering device")
		quit()
		return
	root.size = Vector2i(640, 480)
	root.content_scale_size = Vector2i(640, 480)
	RenderingServer.set_default_clear_color(Color.BLACK)
	for n in [30, 100, 500, 1000]:
		var layer := Layer.new()
		root.add_child(layer)
		layer.begin_wires()
		var start := Time.get_ticks_usec()
		for i in n:
			# Isolate a dashed and a dotted wire for pixel readback.
			var a := Vector2(20, 60 if i == 0 else 100 if i == 2 else 250)
			var b := Vector2(610, 60 if i == 0 else 100 if i == 2 else 150 + i * 270.0 / n)
			var curve := Geometry.arrival_controls(a, b)
			var entry := layer.wire_entry(str(i), [a, b], "source")
			layer.stroke(entry, PackedVector2Array([a, b]), curve, Color.RED, 1.5, ["dashed", "solid", "dotted"][i % 3])
		layer.end_wires()
		var setup := Time.get_ticks_usec() - start
		await RenderingServer.frame_post_draw
		await RenderingServer.frame_post_draw
		var img := root.get_texture().get_image()
		var pixels := 0
		for x in 640:
			if img.get_pixel(x, 60).r > 0.6: pixels += 1
		var batch: Node2D = layer._batches["source"]
		if batch.commands.size() != 2 or batch.commands[1][1][0].mesh.surface_get_array_len(0) != 4:
			push_error("Expected mixed curve and four-vertex straight strips")
			quit(1)
			return
		if img.get_pixel(27, 60).r < 0.6 or img.get_pixel(32, 60).r > 0.5:
			push_error("Expected the first dash to end ten pixels from its source")
			quit(1)
			return
		var before := layer.wire_draw_count()
		var cost := 0
		for i in 40:
			var z := 1.0 - i * 0.01
			start = Time.get_ticks_usec()
			layer.scale = Vector2.ONE * z
			layer.set_wire_zoom(z)
			cost += Time.get_ticks_usec() - start
			await RenderingServer.frame_post_draw
		layer.scale = Vector2.ONE * 0.25
		layer.set_wire_zoom(0.25)
		await RenderingServer.frame_post_draw
		await RenderingServer.frame_post_draw
		img = root.get_texture().get_image()
		var dots := 0
		for x in range(5, 152):
			if img.get_pixel(x, 25).r > 0.5: dots += 1
		if dots < 40 or dots > 110:
			push_error("Expected distinct dots at quarter zoom, got %d lit pixels" % dots)
			quit(1)
			return
		var repaints := layer.wire_draw_count() - before
		print("BENCH n=%d setup_us=%d 40_zoom_update_us=%d repaints=%d batches=%d dash_pixels=%d" % [
			n, setup, cost, repaints, layer._batches.size(), pixels])
		if repaints != 0 or layer._batches.size() != 1 or pixels < 300 or pixels > 430:
			push_error("Expected one retained batch and visible dashes")
			quit(1)
			return
		layer.queue_free()
		await process_frame
	quit()
