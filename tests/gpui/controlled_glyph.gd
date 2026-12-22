extends SceneTree
func _initialize(): render.call_deferred()
func render():
	var font := FontFile.new()
	font.data=FileAccess.get_file_as_bytes(ProjectSettings.globalize_path("res://../extension/fonts/JetBrainsMonoNerdFont-Regular.ttf"))
	var v:=SubViewport.new()
	v.size=Vector2i(112,80)
	v.disable_3d=true
	v.render_target_update_mode=SubViewport.UPDATE_ALWAYS
	v.use_hdr_2d=true
	v.transparent_bg=true
	root.add_child(v)
	var c:=Node2D.new()
	v.add_child(c)
	# The server rounds the ascender and descender into a 22 px cell.
	var baseline:=roundf(ceilf(font.get_ascent(16))+(22-ceilf(font.get_ascent(16))-ceilf(font.get_descent(16)))/2.)
	print("Godot ascent ",font.get_ascent(16)," descent ",font.get_descent(16)," baseline ",baseline)
	c.draw.connect(func():
		c.draw_rect(Rect2(60,32,16,22),Color("#272b33"))
		for x in [32,64]:
			font.draw_char(c.get_canvas_item(),Vector2(x,32+baseline),120,16,Color("#12e8cd"),1.)
	)
	c.queue_redraw()
	var screen:=SubViewport.new()
	screen.size=v.size
	screen.disable_3d=true
	screen.render_target_update_mode=SubViewport.UPDATE_ALWAYS
	root.add_child(screen)
	var display:=TextureRect.new()
	display.texture=v.get_texture()
	var mat:=ShaderMaterial.new()
	mat.shader=load("res://scenes/linear_canvas_composite.gdshader")
	display.material=mat
	screen.add_child(display)
	for i in 4: await RenderingServer.frame_post_draw
	var directory := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
	screen.get_texture().get_image().save_png(directory.path_join("control.png"))
	var raw := v.get_texture().get_image()
	var mask := Image.create_empty(16,22,false,Image.FORMAT_RGBA8)
	for y in 22:
		for x in 16:
			var coverage := raw.get_pixel(28+x,32+y).a
			mask.set_pixel(x,y,Color8(roundi(255 * coverage), roundi(255 * coverage), roundi(255 * coverage)))
	mask.save_png(directory.path_join("control-mask.png"))
	quit()
