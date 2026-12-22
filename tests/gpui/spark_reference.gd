extends SceneTree
## Freeze three Flat 2D sparks on black so GPUI can compare both coverage and tint.
func _initialize() -> void:
	capture.call_deferred()

func capture() -> void:
	var view := SubViewport.new()
	view.size = Vector2i(256, 128)
	view.disable_3d = true
	view.use_hdr_2d = true
	root.add_child(view)
	var black := ColorRect.new()
	black.color = Color.BLACK
	black.size = Vector2(view.size)
	view.add_child(black)
	var particles := preload("res://scenes/TerminalParticles2D.gd").new()
	view.add_child(particles)
	var mesh: MultiMesh = particles.mesh.multimesh
	mesh.visible_instance_count = 3
	for i in 3:
		mesh.set_instance_transform_2d(i, Transform2D([-1.15, -0.35, 0.55][i], Vector2(48 + 80 * i, 64)))
		mesh.set_instance_color(i, Color(0.5, 0.68, 0.84, 0.8))
		mesh.set_instance_custom_data(i, Color(2.4, [0.06, 0.45, 0.75][i], [0.125, 0.375, 0.625][i], 650.0))
	view.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	for i in 3: await RenderingServer.frame_post_draw
	# Present the HDR viewport through Godot's own canvas blit to an 8-bit target.
	var display := SubViewport.new()
	display.size = view.size
	display.disable_3d = true
	root.add_child(display)
	var screen := TextureRect.new()
	screen.texture = view.get_texture()
	screen.size = Vector2(view.size)
	var presentation := ShaderMaterial.new()
	presentation.shader = preload("res://scenes/linear_canvas_composite.gdshader")
	screen.material = presentation
	display.add_child(screen)
	display.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	for i in 3: await RenderingServer.frame_post_draw
	var image := display.get_texture().get_image()
	if image == null:
		quit(1)
		return
	quit(image.save_png(OS.get_environment("GRAFFITTY_SPARK_REFERENCE")))
