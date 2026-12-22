extends "../../../../tests/llm-e2e/replay/replay.gd"


func play() -> void:
	await camera_at_rest()
	var view: Control = host.workspace_view
	var first: String = host.pane_focus
	host.create_terminal_window(first)
	await camera_at_rest()
	var second: String = host.pane_focus
	if first == second:
		check(false, "Split creates a focused second tile")
		return
	view.zoom_workspace(0.4, view.size * 0.5)
	await camera_at_rest()
	check(view.status_strips.has(first) and view.status_strips[first].visible, "Overview shows the original tile's status")
	var pair: Dictionary = host.sessions[PaneAddress.id(second)]
	var sizes: Array[Vector2] = []
	pair.term.resized.connect(func(): sizes.append(pair.term.size))
	view.toggle_expansion(second)
	await check_motion(view, second, pair)
	await hold(0.4)
	check(sizes.size() == 1, "Expand reflows the terminal once %s" % [sizes])
	var pane: Control = view.panes[first]
	check(view.covered_tile(first) and pane.visible and pane.modulate.a > 0.2 and pane.modulate.a < 0.6, "Covered terminal stays visible and dim")
	check(view.window_at(pane.position + pane.size * 0.5) == second, "Expanded pane receives input over the original tile")
	check(view.status_strips.has(first) and view.status_strips[first].visible and view.status_strips[first].get_parent() is CanvasGroup, "Covered status stays visible and filtered")
	sizes.clear()
	view.toggle_expansion(second)
	view.expansion_finished.connect(func():
		check(pane.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED, "Final collapse frame restores sibling input"), CONNECT_ONE_SHOT)
	await check_motion(view, second, pair)
	await hold(0.4)
	await click(on(pane.texture))
	check(host.pane_focus == first, "First click focuses the former background terminal")
	var first_id := PaneAddress.id(first)
	check(not host.sessions[first_id].vp.gui_disable_input, "Focused terminal accepts keyboard input")
	check(not view.covered_tile(first) and pane.modulate.a == 1.0, "Cancelling expansion restores the split")
	check(sizes.size() == 1, "Restore reflows the terminal once %s" % [sizes])
	view._pane_zoom_tab = host.workspace_layout.active
	view._pane_zoom.pulse(first, 1.0)
	view.raise_window(first)
	view._process(0.5)
	var other: Control = view.panes[second]
	check(other.modulate.a == 1.0 and pane.modulate.a == 1.0, "Exposed ink stays undimmed")
	var material: ShaderMaterial = other.texture.material
	var cover: Vector4 = material.get_shader_parameter("tile_cover") if material.get_shader_parameter("tile_cover") != null else Vector4.ZERO
	var overlap := Rect2(cover.x, cover.y, cover.z, cover.w).intersection(Rect2(Vector2.ZERO, other.size))
	check(material.get_shader_parameter("tile_glass").y > 0.0 and overlap.has_area() and overlap.size.x < other.size.x, "Only the typing sheet overlap is blurred")
	host.focus_pane(second)
	view._process(0.016)
	check(view._pane_zoom.raised() == first and pane.get_index() > other.get_index(), "Click keeps the shrinking pane above its neighbour")
	check(material.get_shader_parameter("tile_glass").y > 0.0, "Blur follows the shrinking sheet")
	check(other.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED, "Typing preserves background input")
	view._reset_pane_zoom()
	check(material.get_shader_parameter("tile_glass").y == 0.0, "Cancelling typing clears the filter")

	# Main View shows the complete header toolbar.
	view.show_main()
	await camera_at_rest()
	await check_right_toolbar(second)
	check(view.covered_tile(first), "Header expands the second tile")
	await check_right_toolbar(second)
	await click(await on_header(first, "expand"))
	await hold(0.35)
	check(view.covered_tile(second), "Former background header expands on the first click")
	# Moving Expand between tiles frosts the old sheet and clears the new one
	# with the moving edges; neither tint jumps on the first or last frame.
	await check_moved_expand(view, second, first)
	await check_moved_expand(view, first, second)
	host.focus_pane(second)
	await hold(0.35)
	check(other.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED, "Focus-driven collapse restores the selected tile")
	await type("paneinput")
	await hold(0.3)
	check(terminal_text(PaneAddress.id(second)).contains("paneinput"), "Typing reaches the newly focused terminal")


func check_motion(view: Control, key: String, pair: Dictionary) -> void:
	var pane: Control = view.panes[key]
	var samples := 0
	var filled := true
	var steady := true
	while view.animating_expansion(key) and samples < 240:
		await process_frame
		if not view.animating_expansion(key): break
		samples += 1
		var region: Vector4 = pane.texture.material.get_shader_parameter("texture_region")
		var shown: Vector2 = pane.texture.size * Vector2(region.z, region.w)
		steady = steady and shown.is_equal_approx(pane._layout_region.size)
		filled = filled and pane.texture.is_visible_in_tree() and pane.texture.texture != null \
			and pane.texture.size.is_equal_approx(pane.body.size) and pair.vp.size.x > 1
	check(steady, "Terminal glyph pitch stays constant during motion")
	check(samples > 0 and samples < 240 and filled, "Live terminal texture fills every intermediate pane body")


func check_moved_expand(view: Control, key: String, previous: String) -> void:
	var sheet: Control = view.panes[key]
	var old: Control = view.panes[previous]
	var start := Vector2(sheet.modulate.a, old.modulate.a)
	# Lambdas capture locals by value: keep the samples in an Array.
	var frames: Array[Vector2] = []
	var sample := func():
		if view.animating_expansion(key): frames.append(Vector2(sheet.modulate.a, old.modulate.a))
	process_frame.connect(sample)
	# A covered tile has no reachable header. Its old button position can
	# hit Close on the expanded sheet. Target the tile by key instead.
	view.toggle_expansion(key)
	await hold(0.45)
	process_frame.disconnect(sample)
	check(start.x < 1.0 and start.y == 1.0, "Before the move only the covered tile is dim %s" % start)
	# The defect showed the new sheet clear and the old one half dim at once.
	check(frames.size() > 2 and frames[0].x < 1.0 and frames[0].y > 0.9, "Moved Expand starts from the shown tints %s" % [frames.slice(0, 3)])
	var steady := true
	for index in range(1, frames.size()):
		steady = steady and frames[index].x >= frames[index - 1].x and frames[index].y <= frames[index - 1].y
	check(steady, "The new sheet only clears and the old one only frosts %s" % [frames])
	check(view.covered_tile(previous) and not view.covered_tile(key) and sheet.modulate.a == 1.0 and old.modulate.a < 1.0 and (frames.is_empty() or old.modulate.a <= frames.back().y),
		"The moved Expand lands with the old sheet behind glass")
	check(Rect2(old.position, old.size).is_equal_approx(view.pane_rects[previous]), "The old sheet lands on its tile")


func check_right_toolbar(key: String) -> void:
	var view: Control = host.workspace_view
	var header: Control = view.panes[key].header
	var button := await on_header(key, "expand")
	var start := toolbar_centers(header)
	var samples: Array[Vector2] = []
	var sample := func():
		if view.animating_expansion(key):
			samples.append(toolbar_centers(header))
	process_frame.connect(sample)
	await click(button)
	await hold(0.35)
	process_frame.disconnect(sample)
	var drift := 0.0
	for centers in samples:
		drift = maxf(drift, centers.distance_to(start))
	check(not samples.is_empty() and drift < 0.01, "Right tile expand and close stay put through motion (drift %s)" % drift)


func toolbar_centers(header: Control) -> Vector2:
	var transform := header.get_global_transform()
	return Vector2((transform * header.part_rect("expand").get_center()).x,
		(transform * header.part_rect("close").get_center()).x)
