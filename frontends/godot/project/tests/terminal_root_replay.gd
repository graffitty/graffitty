extends RefCounted

func matrix(t: Transform2D) -> Array:
	return [t.x.x, t.x.y, t.y.x, t.y.y, t.origin.x, t.origin.y]

func raster_transform(item: CanvasItem) -> Transform2D:
	return item.get_viewport().get_final_transform() * item.get_global_transform_with_canvas()

func draw(view: SubViewport, world: SubViewport) -> void:
	for frame in 3:
		await view.get_tree().process_frame
		view.render_target_update_mode = SubViewport.UPDATE_ONCE
		world.render_target_update_mode = SubViewport.UPDATE_ONCE
		RenderingServer.force_draw(false)

func run(host, root: Window, terminal: SubViewport, directory: String) -> void:
	var pane = host.workspace_view.panes.values()[0]
	var picture: TextureRect = pane.texture
	var workspace: SubViewport = host.workspace_view.canvas
	var world: SubViewport = host.world_viewport
	var sheet: Sprite2D = host.world.sheet_2d
	var container: SubViewportContainer = host.world_container
	var material: ShaderMaterial = picture.material
	var meta := {
		"pane":matrix(raster_transform(picture)), "pane_size":Array([picture.size.x,picture.size.y]),
		"sheet":matrix(raster_transform(sheet)), "sheet_rect":str(sheet.get_rect()),
		"root_container":matrix(container.get_global_transform_with_canvas()),
		"container_size":[container.size.x,container.size.y], "root_size":str(root.get_texture().get_size()),
		"world_size":[world.size.x,world.size.y], "workspace_size":[workspace.size.x,workspace.size.y],
		"terminal_size":[terminal.size.x, terminal.size.y], "region":str(material.get_shader_parameter("texture_region")),
		"pane_filter":picture.texture_filter, "workspace_default_filter":workspace.canvas_item_default_texture_filter
	}
	meta["root_default_filter"] = root.canvas_item_default_texture_filter
	var item: CanvasItem = container
	var filters := []
	while item:
		filters.append(item.texture_filter)
		item = item.get_parent() as CanvasItem
	meta["root_filter_chain"] = filters
	for param in ["texture_region", "ripple", "splash_count", "panel_rect", "tex_size"]:
		meta[param] = str(host.world.fx_mat.get_shader_parameter(param))
	FileAccess.open(directory.path_join("draw.json"), FileAccess.WRITE).store_string(JSON.stringify(meta, "  "))

	# Capture the retained scene with the terminal contribution removed.
	var original := picture.texture
	var tree := root.get_tree()
	var was_paused := tree.paused
	tree.paused = true
	picture.hide()
	await draw(workspace, world)
	FileAccess.open(directory.path_join("world-background.rgba16f"), FileAccess.WRITE).store_buffer(world.get_texture().get_image().get_data())
	root.get_texture().get_image().save_png(directory.path_join("root-background.png"))

	# Replay the captured half-float ink through the same three canvas draws.
	var saved := FileAccess.get_file_as_bytes(directory.path_join("terminal.rgba16f"))
	var hdr := Image.create_from_data(terminal.size.x, terminal.size.y, false, Image.FORMAT_RGBAH, saved)
	picture.texture = ImageTexture.create_from_image(hdr)
	picture.show()
	await draw(workspace, world)
	FileAccess.open(directory.path_join("world-replay.rgba16f"), FileAccess.WRITE).store_buffer(world.get_texture().get_image().get_data())
	root.get_texture().get_image().save_png(directory.path_join("root-replay.png"))
	picture.texture = original
	tree.paused = was_paused
