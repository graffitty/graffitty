extends "../../../../replay/replay.gd"

func play() -> void:
	await camera_at_rest()
	var view: Control = host.workspace_view
	var pane: Control = view.panes[host.pane_focus]
	var terminal: Control = host.sessions[host.active_session_id].term
	host.world.fx_enabled = false
	var grid: Vector2i = terminal.get_grid_size()
	terminal.send_text("printf '\\033[2J\\033[%d;1H\\033[38;2;0;255;0mBOTTOM_STATUS_VISIBLE\\033[0m\\033[1;1H'\r" % grid.y)
	await hold(.5)
	for zoom in [1.0, .7, .4, .25, 1.0]:
		view.overview = true
		view.navigation_center = pane.position + pane.size * .5
		view.navigation_zoom = zoom
		view._apply_navigation()
		await hold(.3)
		check(pane.texture.position.is_equal_approx(Vector2.ZERO) and pane.texture.size.is_equal_approx(pane.body.size), "Title masks top without translating or shrinking terminal at zoom " + str(zoom))
		check(terminal.get_grid_size() == grid, "Zoom retains PTY dimensions")
		if zoom < .5: check(pane.texture.material.get_shader_parameter("content_clip_top") > 0, "Large title masks the upper rows")
		if DisplayServer.get_name() != "headless":
			var shot := root.get_texture().get_image()
			shot.convert(Image.FORMAT_RGBA8)
			var bytes := shot.get_data()
			var green := 0
			for index in range(0, bytes.size(), 4):
				if bytes[index+1] > 80 and bytes[index+1] > bytes[index] * 2 and bytes[index+1] > bytes[index+2] * 2: green += 1
			check(green > 20, "Bottom status line stays rendered through zoom")

	if DisplayServer.get_name() != "headless":
		await check_tab_bar_clip(view)
		await check_title_handoff()


func check_tab_bar_clip(view: Control) -> void:
	# A changing workspace overlay detects content leaking through transparent
	# gaps between tab controls, without masking the world background.
	var marker := ColorRect.new()
	marker.mouse_filter = Control.MOUSE_FILTER_IGNORE
	marker.size = host.layout_root.size
	marker.z_index = 100
	view.foreground_root.add_child(marker)
	var original_bottom: float = view.tab_bar.offset_bottom
	for height in [original_bottom, original_bottom + 24.0]:
		view.tab_bar.offset_bottom = height
		marker.color = Color.RED
		await hold(.15)
		var red := root.get_texture().get_image()
		marker.color = Color.GREEN
		await hold(.15)
		var green := root.get_texture().get_image()
		var density := float(red.get_height()) / float(root.size.y)
		var cutoff := ceili(view.tab_bar.get_global_rect().end.y * density)
		var leaked := 0
		var visible_below := 0
		for y in range(mini(cutoff + int(100 * density), red.get_height())):
			for x in range(0, red.get_width(), 4):
				var a := red.get_pixel(x, y)
				var b := green.get_pixel(x, y)
				if a.r > a.g + .5 and b.g > b.r + .5:
					if y < cutoff: leaked += 1
					else: visible_below += 1
		check(leaked == 0, "Workspace pixels stay out of the tab strip at height %.0f (%d leaked)" % [height, leaked])
		check(visible_below > 100, "Workspace still renders below the tab strip")
	view.tab_bar.offset_bottom = original_bottom
	marker.queue_free()

## A saturated title swatch makes the overlapping pixels identifiable while
## the camera moves. Opaque PTY rows expose a reversed drawing order.
func check_title_handoff() -> void:
	await open_tabs(2)
	for renderer in ["flat-2d", "flat-3d"]:
		for index in [1, 0]:
			await select_tab(index)
			host.switch_world(renderer)
			host.world.fx_enabled = true
			host.set_tab_transition_effect("push_pull")
			host.session_backend.commit_workspace(host)
			await owner_at_rest()
		var view: Control = host.workspace_view
		var pane: Control = view.panes[host.pane_focus]
		var term: Control = host.sessions[host.active_session_id].term
		term.send_text("printf '\\033[42m\\033[2J\\033[H'\r")
		await camera_at_rest()
		view.overview = true
		view.navigation_center = pane.position + pane.size * .5
		view.navigation_zoom = .25
		view._apply_navigation()
		await hold(.5)
		var title: Label = view.pane_titles[host.pane_focus]
		var marker := ColorRect.new()
		marker.mouse_filter = Control.MOUSE_FILTER_IGNORE
		marker.color = Color.MAGENTA
		var overlap_start: float = (pane.body.position.y - title.position.y) / title.scale.y
		marker.position = Vector2(0, ceilf(overlap_start) + 1)
		marker.size = Vector2(minf(80, title.size.x), floorf(title.size.y - marker.position.y))
		check(marker.size.y >= 2, renderer + ": the readable title overlaps the PTY at 25% zoom")
		title.add_child(marker)
		await point_at(tab_grip(1))
		var corner := on(marker, Vector2.ZERO)
		var area := Rect2(corner, on(marker, Vector2.ONE) - corner).abs().grow(12)
		var frames := await frames_during(tap, func(): return host.world.tab_fx_t > 0.0, 2, 120)
		check(host.world.tab_fx_t > 0.0, renderer + ": tab animation starts")
		var live := marker_pixels(frames[0], area)
		for index in [1, frames.size() - 1]:
			var flying := marker_pixels(frames[index], area)
			check(live > 20 and flying >= live * .9,
				"%s: the title stays above the PTY through the first motion (%d of %d pixels)" % [renderer, flying, live])
		marker.queue_free()
		await camera_at_rest()


func marker_pixels(image: Image, area: Rect2) -> int:
	var density := Vector2(image.get_size()) / root.get_visible_rect().size
	var rect := Rect2i(Rect2(area.position * density, area.size * density)).intersection(Rect2i(Vector2i.ZERO, image.get_size()))
	var count := 0
	for y in range(rect.position.y, rect.end.y):
		for x in range(rect.position.x, rect.end.x):
			var pixel := image.get_pixel(x, y)
			if pixel.r > .65 and pixel.b > .65 and pixel.g < .25: count += 1
	return count
