extends "effects-pixels.gd"
const Appearance = preload("res://scenes/TerminalAppearanceSettings.gd")

func open_appearance() -> Node:
	for entry in host.menu_entries:
		if entry.label == "View::Appearance…":
			host._run_menu_action(entry)
			await hold(.1)
			for child in host.get_children():
				if child is Appearance: return child
	return null

func apply_appearance(dialog: Node) -> void:
	dialog.get_ok_button().pressed.emit()
	await process_frame
	check(dialog.status.text == "Appearance applied to this window.", "Appearance applies through actual controls")
	dialog.canceled.emit()
	await process_frame
	terminal.grab_focus()
	await hold(.1)

func cell_point(cell: Vector2) -> Vector2:
	var view: Control = host.workspace_view
	var local: Vector2 = terminal.position + Vector2.ONE * float(terminal.cell_padding) + cell * terminal.get_cell_size()
	return view.window_point(view.terminal_origin(host.pane_focus) + local * view.terminal_scale(host.pane_focus))

func snap(name: String) -> void:
	capture(name)
	host.sessions[host.active_session_id].vp.get_texture().get_image().save_png(directory.path_join(name + "-terminal.png"))

func await_window_focus(window: Window) -> bool:
	var deadline := Time.get_ticks_msec() + 5000
	while not window.has_focus() and Time.get_ticks_msec() < deadline:
		await process_frame
	return check(window.has_focus(), "Native window receives keyboard focus")

func play() -> void:
	directory = OS.get_environment("GRAFFITTY_INPUT_EVIDENCE")
	terminal = host.active_terminal()
	var pid: int = terminal.get_shell_pid()
	var python := OS.get_environment("GRAFFITTY_INPUT_PYTHON")
	var probe := ProjectSettings.globalize_path("res://../../../tests/fixtures/windows_input_receipt.py")
	FileAccess.open(directory.path_join("quiet-phases"), FileAccess.WRITE).store_string("")
	await type("& '%s' -u '%s' '%s'{enter}" % [python.replace("'", "''"), probe.replace("'", "''"), directory.replace("'", "''")])
	if not check(await wait_file(directory.path_join("ready")), "Appearance raw reader starts"): return
	var release: Callable = host.effect_control.hold(preload("res://graffitty/effects.gd").NAMES)
	await hold(2.8)
	var config = host.world.terminal_config.copy()
	config.copy_on_select = "none"
	config.apply_live(terminal)
	host.world.terminal_config.copy_on_select = "none"
	var dialog := await open_appearance()
	if not check(dialog != null, "Appearance opens through actual Edit menu"): return
	dialog.numbers.opacity.text = "2"
	dialog.get_ok_button().pressed.emit()
	await process_frame
	check("between" in dialog.status.text and host.world.terminal_config.background.alpha != 2, "Invalid opacity preserves live appearance")
	dialog.numbers.opacity.text = "1"
	dialog.colors.background.color = Color.BLACK
	dialog.colors.foreground.color = Color.WHITE
	dialog.colors.selection_background.color = Color.BLUE
	dialog.colors.selection_foreground.color = Color.GREEN
	dialog.colors.cursor_color.color = Color.RED
	dialog.blink.select(Appearance.BLINK.find("off"))
	dialog.outline.button_pressed = false
	await apply_appearance(dialog)
	if not await command("\u001b[2J\u001b[2;3HMMM->MMM\u001b[5;5H\u001b[?25l", Vector2i(-1,-1)): return
	overlay.hide()
	await hold(.1)
	snap("appearance-details-before")
	await drag(cell_point(Vector2(2.1,1.5)), cell_point(Vector2(9.9,1.5)), .1)
	terminal.perform_action("copy")
	check(DisplayServer.clipboard_get() == "MMM->MMM", "Projected selection copies exact shaped text on private clipboard")
	snap("appearance-details-selected")
	dialog = await open_appearance()
	dialog.colors.selection_foreground.color = Color.RED
	await apply_appearance(dialog)
	snap("appearance-details-selection-red")
	await click(cell_point(Vector2(12.5,3.5)))
	dialog = await open_appearance()
	await apply_appearance(dialog)
	await point_at(cell_point(Vector2(12.5,3.5)))
	snap("appearance-details-before-outline")
	var top := host.workspace_view.window_point(host.workspace_view.terminal_origin(host.pane_focus)) as Vector2
	var header_regions := {"left": ceili(top.x), "bottom": floori(top.y), "tab_bottom": floori(host.workspace_view.tab_bar.get_global_rect().end.y)}
	FileAccess.open(directory.path_join("header-regions.json"), FileAccess.WRITE).store_string(JSON.stringify(header_regions))
	dialog = await open_appearance()
	dialog.outline.button_pressed = true
	dialog.numbers.text_outline_width.text = "1"
	dialog.colors.text_outline_color.color = Color.RED
	await apply_appearance(dialog)
	await point_at(cell_point(Vector2(12.5,3.5)))
	snap("appearance-details-outline")
	dialog = await open_appearance()
	dialog.outline.button_pressed = false
	dialog.shape.select(Appearance.SHAPES.find("hollow"))
	await apply_appearance(dialog)
	if not await command("\u001b[?25h\u001b[6 q\u001b[8;12H", Vector2i(11,7)): return
	await process_frame
	snap("appearance-details-hollow")
	if not await command("\u001b[?25l", Vector2i(-1,-1)): return
	snap("appearance-details-hidden")
	dialog = await open_appearance()
	dialog.shape.select(0)
	await apply_appearance(dialog)
	if not await command("\u001b[?25h\u001b[2 q\u001b[8;12H", Vector2i(11,7)): return
	dialog = await open_appearance()
	dialog.blink.select(Appearance.BLINK.find("on"))
	dialog.numbers.cursor_blink_interval_ms.text = "180"
	await apply_appearance(dialog)
	await capture_blink("appearance-details-blink")
	# A real scrollback row shifts the live cursor in the viewport.
	var rows: int = terminal.get_grid_size().y
	# Wait for a distinct cursor position on either side of the line feed so
	# stale coordinates cannot acknowledge a command still in ConPTY.
	if not await command("\u001b[%d;1H" % rows, Vector2i(0, rows - 1)): return
	if not await command("\n\u001b[8;12H", Vector2i(11, 7)): return
	var state: Dictionary = terminal.get_ui_state()
	var bottom := int(state.scroll_total) - int(state.scroll_page)
	if not check(bottom >= 1, "Real PTY produced a history row"): return
	terminal.scroll_to_row(bottom - 1)
	if not await until(func(): return terminal.get_ui_state().scroll_offset == bottom - 1, "Viewport scrolls exactly one history row"): return
	# Scrolling acknowledges the offset before the renderer publishes the shifted grid.
	var cell_size: Vector2 = terminal.get_cell_size()
	var cursor_local := Vector2.ONE * float(terminal.cell_padding) + Vector2(11.5, 8.5) * cell_size
	var cursor_center := Vector2i(terminal.get_global_transform_with_canvas() * cursor_local)
	await capture_blink("appearance-details-scrolled-blink", cursor_center)
	terminal.scroll_to_row(terminal.get_ui_state().scroll_total)
	dialog = await open_appearance()
	dialog.blink.select(Appearance.BLINK.find("off"))
	await apply_appearance(dialog)
	snap("appearance-details-steady-a")
	await hold(.3)
	snap("appearance-details-steady-b")
	dialog = await open_appearance()
	capture("appearance-details-dialog")
	var scroll: ScrollContainer = dialog.grid.get_parent()
	scroll.scroll_vertical = int(dialog.grid.size.y)
	await process_frame
	capture("appearance-details-dialog-bottom")
	dialog.numbers.opacity.text = ".1"
	dialog.canceled.emit()
	await process_frame
	check(host.world.terminal_config.background.alpha == 1, "Cancel discards unapplied appearance edits")
	var window: Window = host.get_window()
	if not await await_window_focus(window): return
	snap("appearance-details-application-block")
	var sibling := Window.new()
	sibling.hide()
	sibling.force_native = true
	sibling.transient = true
	sibling.size = Vector2i(160, 100)
	window.add_child(sibling)
	sibling.show()
	sibling.grab_focus()
	if not await await_window_focus(sibling): return
	if not check(not window.has_focus(), "Terminal window loses focus"): return
	await process_frame
	snap("appearance-details-unfocused")
	sibling.queue_free()
	FileAccess.open(directory.path_join("appearance-metrics.json"), FileAccess.WRITE).store_string(JSON.stringify({"cell": [terminal.get_cell_size().x,terminal.get_cell_size().y],"padding":terminal.cell_padding}, "  "))
	FileAccess.open(directory.path_join("finish"), FileAccess.WRITE).store_string("")
	if check(await wait_file(directory.path_join("receipt.json")), "Appearance raw reader finishes"):
		var receipt: Dictionary = JSON.parse_string(FileAccess.get_file_as_string(directory.path_join("receipt.json")))
		check(receipt.text == "", "Appearance controls and selection leak no PTY input")
	check(terminal.get_shell_pid() == pid, "Appearance preserves original shell")
	release.call()

func capture_blink(prefix: String, visible_cursor := Vector2i(-1, -1)) -> void:
	# Record distinct raster phases, not merely a preference flag.
	var viewport: SubViewport = host.sessions[host.active_session_id].vp
	var start := Time.get_ticks_msec()
	var first_image := viewport.get_texture().get_image()
	while visible_cursor.x >= 0:
		var color := first_image.get_pixelv(visible_cursor)
		if color.r > .8 and color.g < .2 and color.b < .2: break
		if Time.get_ticks_msec() - start >= 3000:
			check(false, "Scrolled viewport renders the cursor at row 9, column 12")
			return
		await RenderingServer.frame_post_draw
		first_image = viewport.get_texture().get_image()
	first_image.save_png(directory.path_join(prefix + "-a-terminal.png"))
	root.get_texture().get_image().save_png(directory.path_join(prefix + "-a.png"))
	var first := first_image.get_data()
	var deadline := Time.get_ticks_msec() + 3000
	while Time.get_ticks_msec() < deadline:
		await RenderingServer.frame_post_draw
		var next := viewport.get_texture().get_image()
		if next.get_data() != first:
			# Save this observed phase. Another forced draw could cross the
			# next blink boundary on a slow GPU.
			next.save_png(directory.path_join(prefix + "-b-terminal.png"))
			root.get_texture().get_image().save_png(directory.path_join(prefix + "-b.png"))
			return
	check(false, "Cursor blink changes the rendered terminal within three seconds")
