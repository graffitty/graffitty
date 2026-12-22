extends "../../../../tests/llm-e2e/replay/replay.gd"
## Capture a settled Flat 2D workspace at the comparison size.

func play() -> void:
	var directory := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
	if not check(not directory.is_empty(), "Comparison fixture has an evidence directory"): return
	overlay.hide()
	root.content_scale_size = Vector2i(800 if OS.has_environment("GRAFFITTY_TEST_NARROW") else 1280, 800)
	root.size = Vector2i(Vector2(root.content_scale_size) * DisplayServer.screen_get_scale(root.current_screen))
	check(host.switch_world("flat-2d"), "Open the Flat 2D world")
	# The GPUI scenes all reserve the bottom band. Wait for the same dock
	# layout before sampling Godot's camera or sharing its workspace geometry.
	var panel: Window = preload("res://scenes/mods/PanelWindow.gd").open(host, "status-line")
	var dock_deadline := Time.get_ticks_msec() + 8000
	while panel != null and Time.get_ticks_msec() < dock_deadline:
		if is_instance_valid(panel._desktop) and panel._desktop.is_visible_in_tree() and panel._desktop.side == "bottom":
			break
		await process_frame
	check(panel != null and is_instance_valid(panel._desktop) and panel._desktop.is_visible_in_tree() and panel._desktop.side == "bottom", "Bottom status line is docked")

	await camera_at_rest()
	await owner_at_rest()
	var scene := OS.get_environment("GRAFFITTY_VISUAL_SCENE")
	if scene in ["horizontal", "vertical"]:
		host.create_terminal_window(host.pane_focus, "h" if scene == "horizontal" else "v")
		var split_deadline := Time.get_ticks_msec() + 10000
		while host.sessions.size() < 2 and Time.get_ticks_msec() < split_deadline:
			await process_frame
		check(host.sessions.size() == 2, "Both fixture panes are present")
		await owner_at_rest()
		await camera_at_rest()
	var title_deadline := Time.get_ticks_msec() + 10000
	var expected := 2 if scene in ["horizontal", "vertical"] else 1
	var settled := 0
	while Time.get_ticks_msec() < title_deadline and settled < 4:
		var panes: Array = host.workspace_view.panes.values()
		var ready := panes.size() == expected and panes.all(func(pane): return pane.handle.text == "Fixture" and host.pane_title(pane.key) == "Fixture")
		settled = settled + 1 if ready else 0
		await create_timer(0.1).timeout
	check(settled == 4, "All fixture pane titles have settled")
	RenderingServer.force_draw(false)
	var peer: Node = preload("res://scenes/session/LiveSessionMenu.gd").transport(host)
	var workspace_file := FileAccess.open(directory.path_join("workspace"), FileAccess.WRITE)
	workspace_file.store_string(peer.workspace)
	workspace_file.close()
	if OS.has_environment("GRAFFITTY_TEST_LAYOUT_ZOOM"):
		var view: Control = host.workspace_view
		var scale := OS.get_environment("GRAFFITTY_TEST_LAYOUT_ZOOM").to_float()
		view.enter_overview()
		view.navigation_zoom = scale / (view.size.y / view.canvas_size().y)
		view.navigation_center = view.content_rect().get_center()
		view._apply_navigation()
		view.refresh()
		await camera_at_rest()

	if OS.has_environment("GRAFFITTY_TEST_STRIP_LABEL"):
		var view: Control = host.workspace_view
		for key in view.panes:
			var monitor: Node = host.resource_monitor_for(PaneAddress.id(key))
			monitor.remote = false
			monitor.set_process_mode(Node.PROCESS_MODE_DISABLED)
			monitor._snapshot = {"status":"running","cpu_valid":true,"cpu_percent":0,"memory_current":7 << 20}
			view._refresh_status(key)
		view._update_status_strips()
		match OS.get_environment("GRAFFITTY_TEST_CORNER_LAYER"):
			"card":
				view.boundary.modulate.a = 0.
				view.agent_links.wire_layer.modulate.a = 0.
			"border":
				for strip in view.status_strips.values():
					strip.modulate.a = 0.
		await RenderingServer.frame_post_draw
	OS.set_environment("GRAFFITTY_FIXTURE_WINDOW_HANDLE", str(DisplayServer.window_get_native_handle(DisplayServer.WINDOW_HANDLE,root.get_window_id())))
	root.title = "Flat 2D fixture"
	var status := GDExtensionManager.load_extension(directory.path_join("fixture.gdextension"))
	check(status == GDExtensionManager.LOAD_STATUS_OK, "Load the fixture's window capture helper")
	if status != GDExtensionManager.LOAD_STATUS_OK: return
	var capture_deadline := Time.get_ticks_msec() + 12000
	while not FileAccess.file_exists(directory.path_join("godot.png")) and Time.get_ticks_msec() < capture_deadline:
		await create_timer(.1).timeout
	check(FileAccess.file_exists(directory.path_join("godot.png")), "Capture the Godot window")
	if OS.has_environment("GRAFFITTY_TEST_LAYOUT_ZOOM"):
		var view: Control = host.workspace_view
		var center := Vector2(640, 400)
		var to_view := view.get_global_transform_with_canvas().affine_inverse()
		var point: Vector2 = view.canvas_point_at(to_view * center)
		var along_x: Vector2 = view.canvas_point_at(to_view * (center + Vector2(100, 0)))
		var along_y: Vector2 = view.canvas_point_at(to_view * (center + Vector2(0, 100)))
		var main: Rect2 = view.content_rect()
		var camera := {"area":[main.position.x, main.position.y, main.size.x, main.size.y], "center":[point.x, point.y], "zoom":[100.0/(along_x.x-point.x), 100.0/(along_y.y-point.y)]}
		FileAccess.open(directory.path_join("godot-camera.json"), FileAccess.WRITE).store_string(JSON.stringify(camera))
	if OS.has_environment("GRAFFITTY_TEST_STRIP_LABEL"):
		await capture_strip_label(directory)
	if OS.has_environment("GRAFFITTY_TEST_PANE_STRIP"):
		await capture_pane_strip(directory)
	if OS.has_environment("GRAFFITTY_TEST_GRAPH_PORTS"):
		await capture_graph_ports(directory)
	if OS.has_environment("GRAFFITTY_TEST_SESSIONS_PANEL"):
		await capture_session_reorder(directory, peer)
	if OS.has_environment("GRAFFITTY_TEST_AGENTS_PANEL"):
		await capture_agent_panel(directory)
	if OS.has_environment("GRAFFITTY_TEST_INDICATORS"):
		var view: Control = host.workspace_view
		host.workspace_layout.tab(host.workspace_layout.active).tree.tiling_gap = 36.0
		host.session_backend.commit_workspace(host)
		view.refresh()
		await owner_at_rest()
		for stage in ["pan", "fit", "return"]:
			if stage == "fit":
				var at := on(view.pane_titles[host.pane_focus])
				await point_at(at)
				var event := InputEventMouseButton.new()
				event.device = REPLAY_POINTER_DEVICE
				event.button_index = MOUSE_BUTTON_LEFT
				event.button_mask = MOUSE_BUTTON_MASK_LEFT
				event.pressed = true
				event.double_click = true
				event.position = at
				event.global_position = at
				root.push_input(event, true)
				check(view._inspect_tween != null, "Double-click starts the fit animation")
				if view._inspect_tween != null:
					await view._inspect_tween.finished
					await RenderingServer.frame_post_draw
					root.get_texture().get_image().save_png(directory.path_join("godot-first-fit.png"))
				await release(MOUSE_BUTTON_LEFT, 0.0)
				await camera_at_rest()
			else:
				view.pan_workspace(Vector2(-3.6, -2.4), view.size / 2)
			for i in 3: await RenderingServer.frame_post_draw
			check(view.boundary.visible == (stage != "fit") and view.agent_links.wire_layer.selection_commands.is_empty() == (stage == "fit"), "Reference indicator visibility at " + str(stage))
			var prefix := directory.path_join("godot-" + str(stage))
			FileAccess.open(prefix + ".ready", FileAccess.WRITE).close()
			var until := Time.get_ticks_msec() + 8000
			while not FileAccess.file_exists(prefix + ".png") and Time.get_ticks_msec() < until:
				await process_frame
	if OS.has_environment("GRAFFITTY_TEST_SHEET_RIPPLE"):
		use_config(directory.path_join("ripple.conf"))
		print("Terminal font ",host.world.term.get_live_font_size(), " cell ",host.world.term.get_cell_size(), " camera ",host.world.camera_2d.zoom," pane scale ",host.world._terminal_sheet_scale()," backing ",DisplayServer.screen_get_scale(root.current_screen)," viewport ",root.get_texture().get_size())
		if OS.has_environment("GRAFFITTY_TEST_SAME_FRAME"):
			# The mark's lower right corner is 8 logical pixels left of the cell origin.
			var term: Control = host.world.term
			var marker := ColorRect.new()
			marker.color = Color.MAGENTA
			marker.size = Vector2(8, 8)
			marker.position = Vector2(term.cell_padding, term.cell_padding) + Vector2(15, 7) * Vector2(term.get_cell_size()) - Vector2(16, 8)
			term.add_child(marker)
		if OS.has_environment("GRAFFITTY_TEST_REFERENCE_GEOMETRY"):
			var world: SubViewport = host.world_viewport
			var origin := terminal_root_point(Vector2.ONE * float(host.world.term.cell_padding))
			var extent := root.get_texture().get_size()
			var geometry := [world.size.x, world.size.y, extent.x, extent.y, origin.x, origin.y]
			FileAccess.open(directory.path_join("viewport-geometry.json"), FileAccess.WRITE).store_string(JSON.stringify(geometry))
		var fixed_ripple := OS.has_environment("GRAFFITTY_TEST_RIPPLE_1100")
		var trail_ms := OS.get_environment("GRAFFITTY_TEST_TRAIL_MS").to_int()
		if fixed_ripple or trail_ms: host.world.set_process(false)
		if trail_ms:
			host.world.effects_2d.trail.clear()
			host.world.effects_2d.trail.event_seed = 0
			host.world.effects_2d.advance_cursor(0.0)
		var began := Time.get_ticks_msec()
		await _key(KEY_X, 120, {}, "x")
		for stamp: int in [1100, 4300]:
			while Time.get_ticks_msec() - began < stamp:
				await process_frame
			if trail_ms and stamp == 1100:
				var effects = host.world.effects_2d
				effects.advance_cursor(0.0)
				effects.advance_cursor(trail_ms / 1000.0)
				var trail = effects.trail
				check(trail.target_cell == Vector2(24,7) and trail.previous.position.x == 16 and trail.event_seed == 1, "Eight-column bolt with seed one")
				var cell := terminal_root_point(Vector2.ONE * float(host.world.term.cell_padding) + Vector2(16,7) * Vector2(host.world.term.get_cell_size()))
				for frame in 3: await RenderingServer.frame_post_draw
				var info := {"cell": [cell.x,cell.y], "age":trail.age, "duration":trail.duration, "seed":trail.event_seed}
				FileAccess.open(directory.path_join("godot-ripple.json"), FileAccess.WRITE).store_string(JSON.stringify(info))
				var deadline := Time.get_ticks_msec() + 10000
				while not FileAccess.file_exists(directory.path_join("godot-ripple-window.png")) and Time.get_ticks_msec() < deadline:
					await create_timer(.05).timeout
				if OS.has_environment("GRAFFITTY_TEST_TRACE_TRAIL"):
					await capture_trail_stages(directory, trail)
				await _key(KEY_R, 114, {}, "r")
			if fixed_ripple and stamp == 1100:
				for tick in 66: host.world._process_body(1.0 / 60.0)
				for frame in 3: await RenderingServer.frame_post_draw
				var terminal: Control = host.world.term
				var logical := Vector2.ONE * float(terminal.cell_padding) + Vector2(15, 7) * Vector2(terminal.get_cell_size())
				var cell := terminal_root_point(logical)
				var info := {"cell": [cell.x, cell.y], "seconds": 1.1,
					"phase": host.world.fx_mat.get_shader_parameter("ripple_phase"),
					"amplitude": host.world.fx_mat.get_shader_parameter("ripple")}
				for param in ["tex_size", "cursor", "panel_rect", "texture_region", "wave_zoom", "ripple_wavelength", "ripple_falloff"]:
					info[param] = str(host.world.fx_mat.get_shader_parameter(param))
				info["sheet_cell"] = str(host.world._terminal_sheet_origin() + (terminal.position + logical) * host.world._terminal_sheet_scale())
				check(info.amplitude > 0, "Typing ripple active at 1.1 seconds")
				FileAccess.open(directory.path_join("godot-ripple.json"), FileAccess.WRITE).store_string(JSON.stringify(info))
				var timeout := Time.get_ticks_msec() + 10000
				while not FileAccess.file_exists(directory.path_join("godot-ripple-window.png")) and Time.get_ticks_msec() < timeout:
					await create_timer(.05).timeout
				check(FileAccess.file_exists(directory.path_join("godot-ripple-window.png")), "Captured the fixed ripple")
			await RenderingServer.frame_post_draw
			check(is_equal_approx(host.world.fx_cam_zoom, 1.0), "Ripple camera stays at 1x")
			root.get_texture().get_image().save_png(directory.path_join("godot-%d.png" % stamp))
		if OS.has_environment("GRAFFITTY_TEST_GODOT_FRAME"):
			await capture_terminal_frame(directory)
			return
	root.always_on_top = false
	root.mode = Window.MODE_MINIMIZED
	var completion := "gpui-expanded-child.png" if OS.has_environment("GRAFFITTY_TEST_AGENTS_PANEL") else "gpui.png"
	if OS.has_environment("GRAFFITTY_TEST_SESSIONS_PANEL"): completion = "gpui-click.png"
	if OS.has_environment("GRAFFITTY_TEST_GRAPH_PORTS"): completion = "gpui-port-unnamed.png"
	if OS.has_environment("GRAFFITTY_TEST_PANE_STRIP"): completion = "gpui-strip-return.png"
	var deadline := Time.get_ticks_msec() + 45000
	while not FileAccess.file_exists(directory.path_join(completion)) and Time.get_ticks_msec() < deadline:
		await create_timer(0.1).timeout
	check(FileAccess.file_exists(directory.path_join(completion)), "GPUI captured the same live workspace")

func capture_trail_stages(directory: String, trail: Node2D) -> void:
	var world: SubViewport = host.world_viewport
	var polygon: Polygon2D = trail._node
	var material: ShaderMaterial = polygon.material
	var probe: ShaderMaterial = material.duplicate()
	var shader := Shader.new()
	shader.code = material.shader.code.replace("render_mode unshaded;", "render_mode unshaded, blend_disabled;").replace('#include "cursor_trail_styles', '#include "res://scenes/cursor_trail_styles')
	probe.shader = shader
	for uniform in material.shader.get_shader_uniform_list():
		probe.set_shader_parameter(uniform.name, material.get_shader_parameter(uniform.name))
	root.get_texture().get_image().save_png(directory.path_join("trail-root-godot.png"))
	for stage in ["composite", "shader", "background"]:
		polygon.material = probe if stage == "shader" else material
		polygon.visible = stage != "background"
		for frame in 3: await RenderingServer.frame_post_draw
		var image := world.get_texture().get_image()
		assert(image.get_format() == Image.FORMAT_RGBAH)
		FileAccess.open(directory.path_join("trail-" + stage + ".rgbah"), FileAccess.WRITE).store_buffer(image.get_data())
	polygon.material = material
	polygon.show()

func terminal_root_point(local_point: Vector2) -> Vector2:
	var pane = host.workspace_view.panes.values()[0]
	var picture: TextureRect = pane.texture
	var sheet: Sprite2D = host.world.sheet_2d
	var world: SubViewport = host.world_viewport
	var term: Control = host.world.term
	var ink_view := term.get_viewport()
	var texel := ink_view.get_final_transform() * term.get_global_transform_with_canvas() * local_point
	var text_origin := texel * picture.size / ink_view.get_texture().get_size()
	var workspace := picture.get_viewport().get_final_transform() * picture.get_global_transform_with_canvas() * text_origin
	var intermediate := world.get_final_transform() * sheet.get_global_transform_with_canvas() * workspace
	return host.world_container.get_global_transform_with_canvas() * intermediate

func capture_terminal_frame(directory: String) -> void:
	var term: Control = host.world.term
	var viewport := term.get_viewport()
	var nonce := randi()
	var cell_origin := Vector2.ONE * float(term.cell_padding) + Vector2(15, 7) * Vector2(term.get_cell_size())
	for i in 34:
		var block := ColorRect.new()
		block.size = Vector2(8, 8)
		block.position = cell_origin + Vector2(-16 + i * 8, -24)
		block.color = Color.WHITE if (nonce >> maxi(0, i - 1)) & 1 else Color.BLACK
		if i == 0: block.color = Color.MAGENTA
		if i == 33: block.color = Color.YELLOW
		term.add_child(block)
	var vertical := ColorRect.new()
	vertical.color = Color.RED
	vertical.size = Vector2(8, 8)
	vertical.position = cell_origin + Vector2(-16, 72)
	term.add_child(vertical)
	# Retain this terminal image while the workspace presents it.
	viewport.render_target_update_mode = SubViewport.UPDATE_ONCE
	await RenderingServer.frame_post_draw
	viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	for i in 2: await RenderingServer.frame_post_draw
	RenderingServer.render_loop_enabled = false
	var raw := viewport.get_texture().get_image()
	var info := {"nonce":nonce, "width":raw.get_width(), "height":raw.get_height(),
		"format":raw.get_format(), "backing":DisplayServer.screen_get_scale(root.current_screen)}
	var root_cell := terminal_root_point(cell_origin)
	info["root_cell"] = [root_cell.x, root_cell.y]
	assert(raw.get_format() == Image.FORMAT_RGBAH)
	FileAccess.open(directory.path_join("terminal.rgba16f"), FileAccess.WRITE).store_buffer(raw.get_data())
	raw.convert(Image.FORMAT_RGBA8)
	raw.linear_to_srgb()
	raw.save_png(directory.path_join("terminal-marked.png"))
	root.get_texture().get_image().save_png(directory.path_join("root-marked.png"))
	FileAccess.open(directory.path_join("godot-frame.json"), FileAccess.WRITE).store_string(JSON.stringify(info))
	var deadline := Time.get_ticks_msec() + 10000
	while not FileAccess.file_exists(directory.path_join("godot-window-marked.png")) and Time.get_ticks_msec() < deadline:
		await create_timer(.05).timeout
	if OS.has_environment("GRAFFITTY_TEST_ROOT_REPLAY"):
		var replay := preload("res://tests/terminal_root_replay.gd").new()
		await replay.run(host, root, viewport, directory)
	RenderingServer.render_loop_enabled = true
	check(FileAccess.file_exists(directory.path_join("godot-window-marked.png")), "Captured frozen Godot window")

func capture_agent_panel(directory: String) -> void:
	var keys: Array = host.workspace_view.panes.keys()
	keys.sort()
	var graph: Node = host.agent_api.graph
	for i in 2:
		var result: Dictionary = await graph.dispatch(PaneAddress.id(keys[i]), "agent.event",
			{"provider":"codex","event":"SessionStart","session_id":"panel-%d" % i,"integrated":true})
		check(not result.has("error"), "Register fixture agent")
		check(await host.set_pane_title(keys[i], ["Review parent", "Review child"][i]), "Name fixture agent")
	var linked: Dictionary = await graph.dispatch(PaneAddress.id(keys[0]), "graph.connect",
		{"from":keys[0],"from_port":"turn_completed","to":keys[1],"to_port":"in"})
	check(not linked.has("error"), "Link parent to child")
	host.focus_pane(keys[0])
	var dialog: Window = preload("res://scenes/mods/PanelWindow.gd").open(host, "agents")
	for stage in ["expanded-parent","compact-parent","compact-child","expanded-child"]:
		var compact: bool = stage.begins_with("compact")
		if dialog.compact != compact: dialog._desktop.space.toggle_fold("left")
		var child_key := ""
		var parent_key := ""
		var deadline := Time.get_ticks_msec() + 6000
		while Time.get_ticks_msec() < deadline:
			await process_frame
			dialog.view.render_now()
			for row in host.application.agents.rows:
				if row.title != "Review parent": continue
				var parent_id := "ag-" + str(row.id)
				var child_id := ("ag-sub-" if compact else "sub-") + str(row.id) + "|" + str(keys[1])
				if parent_id in dialog.view.hit_keys(): parent_key = parent_id
				if child_id in dialog.view.hit_keys(): child_key = child_id
			if not child_key.is_empty() and not parent_key.is_empty(): break
		check(not child_key.is_empty(), "Connected agent row at " + stage)
		if child_key.is_empty(): return
		if stage == "compact-child":
			var location: Vector2 = dialog.view.get_global_transform_with_canvas() * dialog.view.hit_rect(child_key).get_center()
			await click(location)
		var expected: String = keys[1] if stage.ends_with("child") else keys[0]
		while host.pane_focus != expected and Time.get_ticks_msec() < deadline: await process_frame
		check(host.pane_focus == expected, "Pane focus at " + stage)
		await hold(.3)
		var origins := []
		for key in [parent_key, child_key]:
			var rect: Rect2 = dialog.view.get_global_transform_with_canvas() * dialog.view.hit_rect(key)
			origins.append([rect.position.x, rect.position.y, rect.size.x, rect.size.y])
		var prefix := directory.path_join("godot-" + str(stage))
		var frame := root.get_texture().get_image()
		frame.save_png(prefix + ".png")
		var data := {"texts":dialog.texts(),"rows":origins,"focus":host.pane_focus,"width":dialog.view.size.x}
		FileAccess.open(prefix + ".json", FileAccess.WRITE).store_string(JSON.stringify(data))

func capture_session_reorder(directory: String, peer: Node) -> void:
	var a: String = peer.workspace
	await peer.request_action("session_new", {})
	await owner_at_rest()
	var b: String = peer.workspace
	check(a != b, "Created a second local session")
	await peer.request_action("session_switch", {"name":a})
	await owner_at_rest()
	var panel: Window = preload("res://scenes/mods/PanelWindow.gd").open(host, "sessions")
	if panel.compact: panel._desktop.space.toggle_fold("left")
	var rect := func(id: String) -> Rect2:
		panel.view.render_now()
		return panel.view.get_global_transform_with_canvas() * panel.view.hit_rect("session-%s-%s" % [peer.url, id])
	await hold(.5)
	for stage in ["hover", "drop", "compact", "click"]:
		match stage:
			"hover":
				await point_at(rect.call(b).get_center())
				await press()
				await point_at(rect.call(a).get_center())
			"drop": await release()
			"compact": panel._desktop.space.toggle_fold("left")
			"click": await click(rect.call(b).get_center())
		await hold(.5)
		await RenderingServer.frame_post_draw
		var rows := []
		for id in [a, b]:
			var r: Rect2 = rect.call(id)
			rows.append([r.position.x, r.position.y, r.size.x, r.size.y])
		var prefix := directory.path_join("godot-" + str(stage))
		root.get_texture().get_image().save_png(prefix + ".png")
		FileAccess.open(prefix + ".json", FileAccess.WRITE).store_string(JSON.stringify({"rows":rows,"ids":[a,b],"active":peer.workspace}))

func capture_graph_ports(directory: String) -> void:
	var nodes: Array = host.workspace_view.panes.keys()
	nodes.sort()
	var graph: Node = host.agent_api.graph
	for key in nodes:
		var pane := PaneAddress.id(key)
		await graph.dispatch(pane, "agent.event", {"provider":"adapter", "event":"SessionStart","session_id":"ports-"+str(key)})
		var result: Dictionary = await graph.dispatch(pane, "agent.register", {"name":"Fixture", "inputs":[{"id":"receive","name":"Receive"}],"outputs":[{"id":"emit","name":"Read"},{"id":"silent"}]})
		check(not result.has("error"), "Register named and unnamed ports")
	host.workspace_layout.tab(host.workspace_layout.active).tree.tiling_gap = 100.0
	host.session_backend.commit_workspace(host)
	host.workspace_view.show_overview()
	await owner_at_rest()
	await hold(.5)
	var links: Control = host.workspace_view.agent_links
	var output: Button = links.sockets(true)[str(nodes[0])+"/emit"]
	var input: Button = links.sockets(false)[str(nodes[1])+"/receive"]
	var unnamed: Button = links.sockets(true)[str(nodes[0])+"/silent"]
	check(unnamed.tooltip_text.is_empty(), "Unnamed output has no tooltip")
	for stage in ["idle","output","input","unnamed"]:
		var button: Button = unnamed if stage == "unnamed" else input if stage == "input" else output
		var at := Vector2(400, 80) if stage == "idle" else button.get_global_transform_with_canvas() * (button.size / 2)
		await point_at(at)
		await create_timer(1.2).timeout
		await RenderingServer.frame_post_draw
		var prefix := directory.path_join("godot-port-" + str(stage))
		FileAccess.open(prefix + ".json", FileAccess.WRITE).store_string(JSON.stringify([at.x, at.y]))
		print("Graph port ",stage," at ",at," tip ",button.tooltip_text)
		root.get_texture().get_image().save_png(prefix + ".png")

func capture_pane_edge(directory: String, view: Control, pane: Control, vp: Viewport, mapping: Transform2D) -> void:
	var edge_xf := vp.get_final_transform() * pane.get_global_transform_with_canvas()
	var pane_sheet: Transform2D = view.canvas_root.get_global_transform().affine_inverse() * pane.get_global_transform()
	var win_from_pane := mapping * pane_sheet
	var local_edge := win_from_pane.affine_inverse() * Vector2(800.5, win_from_pane.origin.y)
	var edge := edge_xf * local_edge
	var sample_x := floori(edge.x)
	var sample_y := floori(edge.y) - 12
	var style: StyleBoxFlat = pane.get_theme_stylebox("panel")
	var profile := {"window":[win_from_pane.origin.x,win_from_pane.origin.y],"workspace":[edge.x,edge.y],"sample":[sample_x,sample_y],"width":style.border_width_top,"radius":style.corner_radius_top_left,"fill":style.bg_color.to_html(),"border":style.border_color.to_html()}
	profile["corner_origin"] = [edge_xf.origin.x,edge_xf.origin.y]
	profile["antialias"] = [style.anti_aliasing,style.anti_aliasing_size,style.corner_detail]
	for stage in ["combined","under","fill"]:
		if stage != "combined":
			var clear := style.duplicate() as StyleBoxFlat
			clear.bg_color = Color.WHITE if stage == "fill" else Color.TRANSPARENT
			clear.border_color = Color.BLACK if stage == "fill" else Color.TRANSPARENT
			pane.add_theme_stylebox_override("panel", clear)
			await RenderingServer.frame_post_draw
			await RenderingServer.frame_post_draw
		var workspace := vp.get_texture().get_image()
		var corner := workspace.get_region(Rect2i(Vector2i(edge_xf.origin.floor())-Vector2i(4,4),Vector2i(40,40)))
		corner.convert(Image.FORMAT_RGBAH)
		FileAccess.open(directory.path_join("pane-curve-"+stage+".rgba16f"), FileAccess.WRITE).store_buffer(corner.get_data())
		var image := workspace.get_region(Rect2i(sample_x,sample_y,1,24))
		image.convert(Image.FORMAT_RGBAH)
		FileAccess.open(directory.path_join("pane-edge-"+stage+".rgba16f"), FileAccess.WRITE).store_buffer(image.get_data())
	pane.add_theme_stylebox_override("panel",style)
	await RenderingServer.frame_post_draw
	await RenderingServer.frame_post_draw
	FileAccess.open(directory.path_join("pane-edge.json"),FileAccess.WRITE).store_string(JSON.stringify(profile))

func capture_strip_label(directory: String) -> void:
	var view: Control = host.workspace_view
	var strip: Control = view.status_strips["t2"]
	var vp := strip.get_viewport()
	var xf := vp.get_final_transform() * strip.get_global_transform_with_canvas()
	var font := ThemeDB.fallback_font
	var label: Rect2 = strip.hit_rect("label")
	var pair: Dictionary = host.sessions[PaneAddress.id("t2")]
	var pane: Control = view.panes["t2"]
	var term: Control = pair.term
	var metrics: Dictionary = JSON.parse_string(term.get_meta("server_font_signature")).metrics
	var pad: float = term.cell_padding
	var cell: Vector2 = view.terminal_origin("t2") + (term.position + Vector2(pad, pad)) * pane.scale
	var mapping: Transform2D = view.get_global_transform_with_canvas() * view._status_navigation_transform()
	var first: Vector2 = mapping * cell
	var baseline: Vector2 = mapping * (cell + Vector2(0, metrics.baseline) * pane.scale)
	if OS.has_environment("GRAFFITTY_TEST_PANE_EDGE"):
		await capture_pane_edge(directory, view, pane, vp, mapping)
	var title: Label = view.pane_titles["t2"]
	var title_font_size := title.get_theme_font_size("font_size")
	var title_para := TextParagraph.new()
	title_para.add_string(title.text, font, title_font_size)
	var first_title_glyph: Dictionary = TextServerManager.get_primary_interface().shaped_text_get_glyphs(title_para.get_line_rid(0))[0]
	var title_top := (title.size.y - ceilf(title_para.get_size().y)) / 2.0
	var title_pen := Vector2(0, title_top + title_para.get_line_ascent(0)) + Vector2(first_title_glyph.offset)
	var title_sheet: Transform2D = view.canvas_root.get_global_transform().affine_inverse() * title.get_global_transform()
	var title_drawable := vp.get_final_transform() * title.get_global_transform_with_canvas()
	var title_window := mapping * title_sheet
	var title_trace := {"text":title.text,"face":font.get_font_name(),"style":font.get_font_style_name(),"weight":font.get_font_weight(),"size":title_font_size,"color":title.get_theme_color("font_color").to_html(),"rect_height":title.size.y,"paragraph_height":title_para.get_size().y,"top":title_top,"ascent":title_para.get_line_ascent(0),"pen":str(title_pen),"window_pen":str(title_window * title_pen),"workspace_pen":str(title_drawable * title_pen),"window_origin":str(title_window.origin)}
	var title_crop := Rect2i(Vector2i(title_drawable.origin.floor()) - Vector2i(4,4), Vector2i((title_para.get_size() * title_drawable.get_scale()).ceil()) + Vector2i(8,8))
	title_trace["crop"] = [title_crop.position.x,title_crop.position.y,title_crop.size.x,title_crop.size.y]
	title_trace["oversampling"] = vp.get_oversampling()
	var title_src := vp.get_texture().get_image().get_region(title_crop)
	title_src.convert(Image.FORMAT_RGBAH)
	FileAccess.open(directory.path_join("title-workspace.rgba16f"),FileAccess.WRITE).store_buffer(title_src.get_data())
	title.view.hide()
	await RenderingServer.frame_post_draw
	await RenderingServer.frame_post_draw
	var title_bg := vp.get_texture().get_image().get_region(title_crop)
	title_bg.convert(Image.FORMAT_RGBAH)
	FileAccess.open(directory.path_join("title-background.rgba16f"),FileAccess.WRITE).store_buffer(title_bg.get_data())
	title.view.show()
	var mask_vp := SubViewport.new()
	mask_vp.transparent_bg = true
	mask_vp.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	mask_vp.size = Vector2i(96,96)
	root.add_child(mask_vp)
	var native_item := Node2D.new()
	mask_vp.add_child(native_item)
	var density := floorf(vp.get_oversampling() * 64.0)/64.0
	var native := roundf(title_font_size * density) / title_font_size
	native_item.scale = Vector2.ONE * native
	native_item.position = Vector2(16,64) - title_pen * native
	native_item.texture_filter = CanvasItem.TEXTURE_FILTER_NEAREST
	var ts := TextServerManager.get_primary_interface()
	native_item.draw.connect(ts.font_draw_glyph.bind(first_title_glyph.font_rid, native_item.get_canvas_item(),title_font_size,title_pen,first_title_glyph.index,Color.WHITE,density))
	await RenderingServer.frame_post_draw
	mask_vp.get_texture().get_image().save_png(directory.path_join("godot-title-F.png"))
	mask_vp.queue_free()
	FileAccess.open(directory.path_join("godot-title.json"), FileAccess.WRITE).store_string(JSON.stringify(title_trace))
	var term_vp: SubViewport = pair.vp
	var native_xf := term_vp.get_final_transform() * term.get_global_transform_with_canvas()
	var native_pen := native_xf * Vector2(pad, pad + float(metrics.baseline))
	var terminal_image := term_vp.get_texture().get_image()
	var line_origin := native_xf * Vector2(pad, pad)
	var line_extent := native_xf.basis_xform(Vector2("Flat 2D fixture".length() * float(metrics.width), float(metrics.height)))
	var line_rect := Rect2i(Vector2i(line_origin.floor()), Vector2i((line_origin + line_extent).ceil()) - Vector2i(line_origin.floor()))
	var line_image := terminal_image.get_region(line_rect)
	line_image.convert(Image.FORMAT_RGBAH)
	FileAccess.open(directory.path_join("godot-first-line.rgba16f"), FileAccess.WRITE).store_buffer(line_image.get_data())
	var tile := terminal_image.get_region(Rect2i(Vector2i(native_pen)-Vector2i(4,36), Vector2i(24,44)))
	tile.convert(Image.FORMAT_RGBAH)
	FileAccess.open(directory.path_join("godot-first-cell.rgba16f"), FileAccess.WRITE).store_buffer(tile.get_data())
	var geometry := {"native_pen":[native_pen.x,native_pen.y], "native_scale":[native_xf.x.x,native_xf.y.y], "density":pane._layout_scale, "cell":[first.x,first.y], "baseline":[baseline.x,baseline.y], "insets":term.get_meta("server_content_insets"), "metrics":metrics, "pad":pad, "position":[term.position.x,term.position.y]}
	FileAccess.open(directory.path_join("godot-first-cell.json"),FileAccess.WRITE).store_string(JSON.stringify(geometry))
	var text: String = view.pane_status["t2"].label
	var para := TextParagraph.new()
	para.add_string(text, font, 12)
	var ascent := para.get_line_ascent(0)
	var pen := label.position.x
	var glyphs := []
	var server := TextServerManager.get_primary_interface()
	for glyph in server.shaped_text_get_glyphs(para.get_line_rid(0)):
		for repeat_index in glyph.repeat:
			glyphs.append({"id":glyph.index, "x":pen + glyph.offset.x, "advance":glyph.advance})
			pen += glyph.advance
	var crop := Rect2i(Vector2i(xf.origin.floor()), Vector2i((strip.size * xf.get_scale()).ceil()) + Vector2i.ONE)
	var src := vp.get_texture().get_image().get_region(crop)
	src.convert(Image.FORMAT_RGBA8)
	src.save_png(directory.path_join("godot-strip-source.png"))
	var card: Rect2 = view.get_global_transform_with_canvas() * view._status_placements["t2"].rect
	var trace := {"face":font.get_font_name(), "style":font.get_font_style_name(), "size":12,
		"text":text, "memory":view.pane_status["t2"].memory, "scale":xf.get_scale().y, "card":[card.position.x,card.position.y],
		"viewport_oversampling":vp.get_oversampling(), "font_cache":str(TextServerManager.get_primary_interface().font_get_size_cache_info(font.get_rids()[0])),
		"source_phase":[xf.origin.x-crop.position.x, xf.origin.y-crop.position.y],
		"label":[label.position.x,label.position.y], "glyphs":glyphs, "ascent":ascent,
		"baseline":label.position.y + ascent}
	trace["metrics"] = {}
	for row in ["cpu", "memory"]:
		var slot: Rect2 = strip.hit_rect(row)
		var value: String = view.pane_status["t2"][row]
		para.clear()
		para.add_string(value, font, 12)
		pen = slot.position.x
		var origins := []
		for glyph in server.shaped_text_get_glyphs(para.get_line_rid(0)):
			origins.append(pen + glyph.offset.x)
			pen += glyph.advance
		trace.metrics[row] = {"value":value, "x":origins, "baseline":slot.position.y + para.get_line_ascent(0)}
	trace["icons"] = {}
	for id in ["cpu", "memory"]:
		var slot: Rect2 = strip.hit_rect(id + "-icon")
		trace.icons[id] = [slot.position.x, slot.position.y, slot.size.x, slot.size.y]
		var file := "ram" if id == "memory" else "cpu"
		var svg := FileAccess.get_file_as_string("res://assets/icons/%s.svg" % file)
		for side in [32,64]:
			var raster := Image.new()
			raster.load_svg_from_string(svg, float(side) / 32.)
			raster.save_png(directory.path_join("%s-%d.png" % [file,side]))
	# Control snaps its local translation when submitting its canvas item.
	var parent_xf: Transform2D = vp.get_final_transform() * strip.get_parent().get_global_transform_with_canvas()
	var drawn: Vector2 = parent_xf * (strip.position + Vector2(0.5, 0.5)).floor()
	trace["card_size"] = [strip.size.x, strip.size.y]
	trace["crop_origin"] = [crop.position.x, crop.position.y]
	trace["ink_phase"] = [drawn.x - crop.position.x, drawn.y - crop.position.y]
	trace["local_position"] = [strip.position.x, strip.position.y]
	trace["raster_region"] = [view.raster_region.position.x, view.raster_region.position.y, view.raster_region.size.x, view.raster_region.size.y]
	trace["canvas"] = [vp.size.x, vp.size.y, vp.size_2d_override.x, vp.size_2d_override.y]

	if OS.has_environment("GRAFFITTY_TEST_NATIVE_MASK"):
		await capture_native_masks(directory, trace, font)
	FileAccess.open(directory.path_join("godot-label.json"),FileAccess.WRITE).store_string(JSON.stringify(trace))

func capture_native_masks(directory: String, trace: Dictionary, font: Font) -> void:
	var surface := SubViewport.new()
	surface.transparent_bg = true
	surface.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	surface.size = Vector2i(64 * trace.glyphs.size(), 64)
	root.add_child(surface)
	var server := TextServerManager.get_primary_interface()
	var face := font.get_rids()[0]
	var density := floorf(float(trace.viewport_oversampling) * 64.0) / 64.0
	var strike := roundf(12 * density)
	var pixels_per_point := strike / 12.0
	var nodes := []
	for index in trace.glyphs.size():
		var item := Node2D.new()
		surface.add_child(item)
		nodes.append(item)
		item.texture_filter = CanvasItem.TEXTURE_FILTER_NEAREST
		var origin := Vector2(trace.glyphs[index].x, trace.baseline)
		item.scale = Vector2.ONE * pixels_per_point
		item.position = Vector2(64 * index + 12, 40) - origin * pixels_per_point
		item.draw.connect(server.font_draw_glyph.bind(face, item.get_canvas_item(), 12, origin, trace.glyphs[index].id, Color.WHITE, density))
	await RenderingServer.frame_post_draw
	var atlas := surface.get_texture().get_image()
	atlas.convert(Image.FORMAT_RGBA8)
	var path := directory.path_join("godot-native-label.png")
	atlas.save_png(path)
	var saved := Image.load_from_file(path)
	for item in nodes:
		item.hide()
	surface.size = Vector2i(133, 161)
	var textures := []
	for index in trace.glyphs.size():
		var glyph_image := saved.get_region(Rect2i(64 * index, 0, 64, 64))
		var texture := ImageTexture.create_from_image(glyph_image)
		textures.append(texture)
		var sprite := Sprite2D.new()
		sprite.texture = texture
		sprite.texture_filter = CanvasItem.TEXTURE_FILTER_LINEAR
		sprite.centered = false
		var origin := Vector2(trace.glyphs[index].x, trace.baseline)
		sprite.scale = Vector2.ONE * float(trace.scale) / pixels_per_point
		sprite.position = Vector2(trace.source_phase[0], trace.source_phase[1]) + origin * float(trace.scale) - Vector2(12,40) * sprite.scale
		surface.add_child(sprite)
	await RenderingServer.frame_post_draw
	surface.get_texture().get_image().save_png(directory.path_join("godot-native-replay.png"))
	trace["mask_pixels_per_point"] = pixels_per_point
	surface.queue_free()



func capture_pane_strip(directory: String) -> void:
	var view: Control = host.workspace_view
	var key: String = host.pane_focus
	var pane: Control = view.panes[key]
	var monitor: Node = host.resource_monitor_for(PaneAddress.id(key))
	# Hold the injected reading while ScreenCaptureKit captures this window.
	monitor.remote = false
	monitor.set_process_mode(Node.PROCESS_MODE_DISABLED)
	view.enter_overview()
	for stage in ["above","below","visible","wide","exit","return"]:
		var scale: float = {"below":.91,"visible":.79,"wide":.79,"exit":.81}.get(stage,.93)
		view.navigation_zoom = scale / (view.size.y / view.canvas_size().y)
		var mapping: Transform2D = view._status_navigation_transform()
		var target: Vector2 = view.viewport_content_rect().position + Vector2(65, 95)
		view.navigation_center += (mapping * pane.position - target) / mapping.get_scale()
		view._apply_navigation()
		view.refresh()
		await hold(.3)
		monitor._snapshot = {"status":"running","cpu_valid":true,"cpu_percent":37,"memory_current":1073741823 if stage == "wide" else 134217728}
		view._refresh_status(key)
		if stage == "wide":
			view._measure_status_strip(view.status_strips[key])
			await process_frame
		view._update_status_strips()
		await RenderingServer.frame_post_draw
		var strip: Control = view.status_strips.get(key)
		var shown := is_instance_valid(strip) and strip.is_visible_in_tree()
		if shown and OS.get_environment("GRAFFITTY_TEST_STRIP_EDGE") == "indicator":
			strip.self_modulate.a = 0.0
			await RenderingServer.frame_post_draw
		elif shown and OS.has_environment("GRAFFITTY_TEST_STRIP_EDGE"):
			var backing := strip.get_node_or_null("EdgeBacking") as ColorRect
			if backing == null:
				backing = ColorRect.new()
				backing.name = "EdgeBacking"
				backing.show_behind_parent = true
				backing.mouse_filter = Control.MOUSE_FILTER_IGNORE
				backing.color = Color("#505860")
				strip.add_child(backing)
			backing.position = Vector2(-12,-12)
			backing.size = strip.size + Vector2(24,24)
			await RenderingServer.frame_post_draw
		var m: Transform2D = view._status_navigation_transform()
		var owner: Vector2 = view.get_global_transform_with_canvas() * (m * pane.position)
		var data := {"scale":m.y.length(),"header":pane.body.position.y, "owner":[owner.x, owner.y], "visible":shown,"values":view.pane_status[key]}
		if shown:
			var rect: Rect2 = view.get_global_transform_with_canvas() * view._status_placements[key].rect
			data["strip"] = [rect.position.x,rect.position.y,rect.size.x,rect.size.y]
			data["columns"] = {}
			for id in ["label","cpu-icon","cpu","memory-icon","memory"]:
				var r: Rect2 = strip.hit_rect(id)
				data.columns[id] = [r.position.x,r.position.y,r.size.x,r.size.y]
		var prefix := directory.path_join("godot-strip-" + str(stage))
		FileAccess.open(prefix+".json",FileAccess.WRITE).store_string(JSON.stringify(data))
		root.get_texture().get_image().save_png(prefix+".png")

		if shown:
			var strip_view := strip.get_viewport()
			var transform := strip_view.get_final_transform() * strip.get_global_transform_with_canvas()
			var raster_rect := transform * Rect2(Vector2.ZERO, strip.size)
			var center := Vector2i(raster_rect.get_center().x, floor(raster_rect.position.y))
			var raster := strip_view.get_texture().get_image()
			var samples := []
			for dy in range(-3, 4):
				samples.append(raster.get_pixelv(center + Vector2i(0,dy)).to_html())
			var world: SubViewport = host.world_viewport
			var sheet: Sprite2D = host.world.sheet_2d
			var sheet_xf := world.get_final_transform() * sheet.get_global_transform_with_canvas()
			var root_xf: Transform2D = host.world_container.get_global_transform_with_canvas()
			var crop := raster.get_region(Rect2i(Vector2i(raster_rect.position)-Vector2i(5,5),Vector2i(raster_rect.size)+Vector2i(12,12)))
			crop.convert(Image.FORMAT_RGBA8)
			crop.save_png(prefix+"-source.png")
			var boundary: Control = view.boundary
			var edge_rect := strip_view.get_final_transform() * boundary.get_global_transform_with_canvas() * Rect2(Vector2.ZERO,boundary.size)
			var trace := {"boundary":str(edge_rect),"pane":str(strip_view.get_final_transform()*pane.get_global_transform_with_canvas()*Rect2(Vector2.ZERO,pane.size)), "sheet":str(sheet_xf), "root":str(root_xf), "viewport":str(strip_view.size), "rect":str(raster_rect), "top_samples":samples, "center":str(center)}
			FileAccess.open(prefix+"-raster.json", FileAccess.WRITE).store_string(JSON.stringify(trace))
			FileAccess.open(prefix+".ready", FileAccess.WRITE).close()
			while not FileAccess.file_exists(prefix+"-window.png"):
				await process_frame
