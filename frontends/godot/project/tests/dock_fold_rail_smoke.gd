extends "res://tests/mods_fixture.gd"
## Double-clicking a sidebar's gap folds it to its rail: as narrow as a drag
## allows, the same with and without the slide, the terminal right after it.
## Agents over Sessions in the left column; once at 100%, once with Agents
## magnified. A rendering run also checks the rail rows' ink fits the rail.
const PaneAddress := preload("res://scenes/PaneAddress.gd")

## Horizontal extent of the rendered ink inside a panel, relative to its left edge.
func ink(panel: Control) -> Vector2:
	await RenderingServer.frame_post_draw
	var image := root.get_texture().get_image()
	var scale := Vector2(image.get_size()) / root.get_visible_rect().size
	var rect := panel.get_global_rect()
	var background := image.get_pixelv(Vector2i((rect.position + Vector2(rect.size.x * 0.5, rect.size.y - 3)) * scale))
	var low := INF
	var high := -INF
	for y in range(int((rect.position.y + 2) * scale.y), int((rect.end.y - 2) * scale.y)):
		for x in range(int(rect.position.x * scale.x), int(rect.end.x * scale.x)):
			var color := image.get_pixel(x, y)
			if maxf(maxf(absf(color.r - background.r), absf(color.g - background.g)), absf(color.b - background.b)) > 0.12:
				low = minf(low, x / scale.x)
				high = maxf(high, (x + 1) / scale.x)
	return Vector2(low, high) - Vector2.ONE * rect.position.x

## Ends a fold's slide as layout_applied and the last step would.
func finish_slide() -> void:
	for i in 120:
		if not is_instance_valid(space._slide): return
		var slide: Control = space._slide
		if slide._held_since >= 0: slide._resume()
		if slide._tween != null: slide._tween.custom_step(5.0)
		await process_frame

## The folded column, its panels and the terminal's left edge.
func folded(windows: Array) -> Dictionary:
	await settle(4)
	var result := {"width": space.widths.left, "inset": host.workspace_view.insets.x, "panels": []}
	for window in windows: result.panels.append(Rect2(window._desktop.position, window._desktop.size))
	return result

func fold_case(windows: Array, label: String) -> void:
	var rail: float = space.COLLAPSED_WIDTH * space.side_scale("left")
	space.toggle_fold("left")
	var plain := await folded(windows)
	space.toggle_fold("left")
	await settle()
	space.toggle_fold("left", true)
	await finish_slide()
	var animated := await folded(windows)
	print("%s: rail %s, plain %s, animated %s" % [label, rail, plain, animated])
	check(is_equal_approx(rail, space.MIN_PANEL * space.side_scale("left")), "%s: the rail is the drag minimum at the column's magnification" % label)
	check(is_equal_approx(animated.width, rail) and animated.panels.all(func(r): return is_equal_approx(r.size.x, rail)), "%s: the animated fold ends at the rail" % label)
	check(is_equal_approx(animated.inset, space.gap() + rail), "%s: the terminal starts right after the rail" % label)
	check(animated == plain, "%s: animated and plain folds end alike" % label)
	check(windows.all(func(w): return w.compact), "%s: both panels show their rail rows" % label)
	if DisplayServer.get_name() != "headless":
		for window in windows:
			var extent := await ink(window._desktop)
			# Clipped content would ink the rail's very edge.
			check(extent.x >= 2.0 and extent.y <= window._desktop.size.x - 2.0, "%s: %s's rail rows fit the rail: ink %s in %s px" % [label, window.mod_name, extent, window._desktop.size.x])
	space.toggle_fold("left", true)
	await finish_slide()
	check(is_equal_approx(space.widths.left, 300.0), "%s: unfolding restores the width" % label)

func run() -> void:
	setup(false)
	var now := int(Time.get_unix_time_from_system())
	# Two-digit numbers: the widest rail row.
	for index in 12:
		app.agents.rows.append({"id": "t-%d" % index, "key": PaneAddress.key(index), "title": "Agent %d" % index, "provider": "claude",
			"status": ["idle", "blocked", "done", "working"][index % 4], "section": "Idle", "at": now, "focused": false, "pinned": false, "remote": "", "session": ""})
	app.agents.changed.emit()
	var agents: Window = PanelWindow.open(host, "agents")
	var sessions: Window = PanelWindow.open(host, "sessions")
	await settle()
	if sessions._desktop.side != "left": space.commit(sessions._desktop, space.plan(sessions._desktop, Vector2(4, 700), "left"))
	if agents._desktop.side != "left": space.commit(agents._desktop, space.plan(agents._desktop, Vector2(4, 100), "left"))
	space.widths.left = 300.0
	space.reflow()
	await settle()
	var windows := [agents, sessions]
	check(space.column("left").map(func(p): return p.dialog) == windows, "Agents over Sessions in the left column")
	await fold_case(windows, "100%")
	for step in 5: agents.zoom_step(1)
	await settle()
	await fold_case(windows, "Agents at 150%")
	finish("DOCK_FOLD_RAIL")
