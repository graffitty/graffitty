extends "res://tests/shared_chromium_gpu.gd"

func play() -> void:
	if DisplayServer.get_screen_count() < 2:
		check(false, "Monitor extension requires two real outputs")
		return
	var group_script := preload("res://scenes/MonitorExtension.gd")
	var shell: int = host.sessions[host.active_session_id].term.get_shell_pid()
	var chromium: Node = await host.create_chromium_session(OS.get_environment("GRAFFITTY_GPU_URL"))
	if not await until(func(): return chromium != null and chromium.texture != null, "Real Chromium surface ready"): return
	var owner_rect := Rect2i(root.position, root.size)
	group_script.open(host)
	await wait(1)
	var group: Node = root.get_meta(&"monitor_extension")
	check(group.windows.size() == DisplayServer.get_screen_count() - 1, "One native extension per additional display")
	for screen: int in group.windows:
		var actual: Window = group.windows[screen]
		check(actual.current_screen == screen, "Native window on assigned screen %d (actual %d)" % [screen,actual.current_screen])
	check(Rect2i(root.position, root.size) == owner_rect, "Entering extension preserves the main window frame")
	var index: int = group.windows.keys()[0]
	var window: Window = group.windows[index]
	var output: Control = window.get_child(0)
	var view: Control = host.workspace_view
	var key := PaneAddress.key(chromium.session_id)
	host.focus_pane(key)
	var tab: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	tab.tree["tiling"] = false
	tab.tree["physics"] = false
	# Use a known seam independent of the physical arrangement.
	check(not window.borderless and window.mode == Window.MODE_WINDOWED, "Extension has a movable and resizable native frame")
	var old_origin: Vector2 = group.rectangles[index].position
	var old_position := window.position
	window.position += Vector2i(48, 24)
	await wait(.2)
	check(window.position != old_position and not group.rectangles[index].position.is_equal_approx(old_origin), "Moving the native window moves its workspace region")
	var old_size: Vector2 = group.rectangles[index].size
	window.size -= Vector2i(96, 64)
	await wait(.2)
	check(group.rectangles[index].size != old_size and group.rectangles[index].size == window.get_visible_rect().size, "Resizing a native window updates its workspace extent")
	var board: Control = group.editor.board
	var before: Rect2 = group.rectangles[index]
	var target_origin := Vector2(group.rectangles[group.primary].size.x, 0)
	var board_point: Vector2 = board.offset + before.get_center() * board.factor
	var press := InputEventMouseButton.new()
	press.button_index = MOUSE_BUTTON_LEFT
	press.pressed = true
	press.position = board_point
	board._gui_input(press)
	var motion := InputEventMouseMotion.new()
	motion.position = board_point + (target_origin - before.position) * board.factor
	board._gui_input(motion)
	check(group.rectangles[index].position.distance_to(target_origin) <= 1, "Dragging the arrangement aligns the live output before release")
	press.pressed = false
	press.position = motion.position
	board._gui_input(press)
	var arrangement: Window = group.editor
	arrangement.queue_free()
	await arrangement.tree_exited
	window.grab_focus()
	await until(window.has_focus, "Extension receives native keyboard focus", 3.0)
	check(preload("res://scenes/AgentAttention.gd").host_in_view(host), "A focused extension counts its workspace as viewed")
	await camera_at_rest()
	var seam: Vector2 = group.rectangles[index].position - group.bounds.position
	seam.y += minf(group.rectangles[index].size.y, group.rectangles[group.primary].size.y) * .5
	var center: Vector2 = view.canvas_point_at(seam)
	var pane_size := Vector2(640, 360)
	view.set_window_rect(key, Rect2(center - pane_size * .5, pane_size), true)
	await camera_at_rest()
	var pane: Control = view.panes[key]
	var css: Dictionary = await chromium.request("cdp", {"method":"Runtime.evaluate", "params":{"expression":"window.taps=[];document.onclick=e=>taps.push(e.target.id);document.onkeydown=e=>taps.push(e.key);true","returnByValue":true}})
	check(not css.has("error"), "Page listens for real clicks")
	var previous_frames: int = chromium.gpu_frames
	await paint(chromium, "#6080a0", "#6080a0")
	await until(func(): return chromium.gpu_frames > previous_frames, "The new Chromium frame reached the shared compositor")
	await hold(.25)
	overlay.hide() # The replay paints its green pass labels over the main window.
	await process_frame
	RenderingServer.force_draw(false)
	var samples_by_window: Array[Color] = []
	for fraction in [.25,.75]:
		var point: Vector2 = view.view_point(pane.get_transform() * (pane.body.position + pane.body.size * Vector2(fraction,.5)))
		var primary_area: Rect2 = group.rectangles[group.primary]
		var in_primary := primary_area.has_point(point + group.bounds.position)
		var target: Window = root if in_primary else window
		var local: Vector2 = point + view.global_position if in_primary else point + group.bounds.position - Vector2(group.rectangles[index].position)
		check(in_primary == (fraction == .25), "Page straddles primary and extension at " + str(fraction))
		var image := target.get_texture().get_image()
		check(image != null, "Output texture readable")
		if image != null:
			var px := Vector2i(local * Vector2(image.get_size()) / target.get_visible_rect().size)
			check(Rect2i(Vector2i.ZERO,image.get_size()).has_point(px), "Sample is inside the native output")
			if Rect2i(Vector2i.ZERO,image.get_size()).has_point(px):
				var color := image.get_pixelv(px)
				samples_by_window.append(color)
				image.save_png(OS.get_environment("GRAFFITTY_GPU_EVIDENCE").path_join("output-%s.png" % fraction))
		for pressed in [true,false]:
			var event := InputEventMouseButton.new()
			event.device = REPLAY_POINTER_DEVICE
			event.button_index = MOUSE_BUTTON_LEFT
			event.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
			event.pressed = pressed
			event.position = local
			event.global_position = local
			target.push_input(event,true)
			await process_frame
	if samples_by_window.size() == 2:
		var expected := Color("#6080a0")
		var main := samples_by_window[0]
		var other := samples_by_window[1]
		check(main.is_equal_approx(expected) and main.is_equal_approx(other), "Matching midtone Chromium pixels on both windows: %s and %s" % [main, other])
	for pressed in [true, false]:
		var key_event := InputEventKey.new()
		key_event.pressed = pressed
		key_event.keycode = KEY_J
		key_event.physical_keycode = KEY_J
		key_event.unicode = 106
		window.push_input(key_event, true)
		await process_frame
	await wait(.3)
	var taps: Dictionary = await chromium.request("cdp", {"method":"Runtime.evaluate", "params":{"expression":"taps.join(',')","returnByValue":true}})
	check(taps.get("result",{}).get("result",{}).get("value","") == "a,b,j", "Both halves and extension keyboard route to the same Chromium page")
	var original_tab: int = host.workspace_layout.active
	host.world.create_terminal_tab()
	await owner_at_rest()
	check(host.workspace_layout.active != original_tab and group.host == host, "Extension follows a tab switch")
	host.select_workspace(original_tab)
	await camera_at_rest()
	var zoom: float = view.navigation_zoom
	var gesture := InputEventMagnifyGesture.new()
	gesture.position = output.size * .5
	gesture.factor = 1.35
	window.push_input(gesture, true)
	await wait(.2)
	check(not is_equal_approx(zoom, view.navigation_zoom), "Extension pinch zooms the shared view")
	var before_pan: Vector2 = view.navigation_center
	var pan := InputEventPanGesture.new()
	pan.position = output.size * .5
	pan.delta = Vector2(8, 5)
	window.push_input(pan, true)
	await wait(.2)
	check(not view.navigation_center.is_equal_approx(before_pan), "Extension pan moves the shared view")
	var panels: Control = preload("res://scenes/ListDockSpace.gd").for_window(root)
	var moved: Control
	for panel: Control in panels.panels.duplicate():
		if not panel.visible: continue
		group.move_panel(panel, window)
		check(panel.get_window() == window, "Move a live dock to an extension")
		moved = panel
		break
	check(is_instance_valid(moved), "A real dock participated")
	group.stop()
	await wait(.3)
	check(is_instance_valid(moved) and moved.get_window() == root, "The same dock returns to the principal window")
	check(not root.has_meta(&"monitor_extension") and not host.monitor_bounds.has_area(), "Stop restores the main window")
	check(host.sessions[host.active_session_id].term.get_shell_pid() == shell, "Terminal survives extension lifecycle")
