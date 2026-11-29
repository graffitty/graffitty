extends SceneTree
## Main View keeps every tiling gap, in any world.
##
## One tiled pane (plus one stashed outside Main), a known gap, a docked
## panel on each side and three window shapes. Each phase checks the four gaps
## twice: projected through the world's own camera, and in rendered pixels
## (the pane is painted an opaque colour and each edge is found to sub-pixel
## precision). Phases: at rest, after typing, after a pan nudge or a real
## focus reveal followed by typing, after a second client's phone-shaped
## claim, and after one keystroke takes Main back. After typing the window must
## be in Main View; a deliberate Overview must stay one, border shown.
## `--expect-world=<id>` names the world that must be loaded (no silent
## fallback); without it, client.toml's [world] path. (`--world=` itself would
## also set the renderer's world mode.)
## Run by tests/godot/test_main_view_gaps.py.
const Connection := preload("res://scenes/remote/RemoteConnection.gd")
const PanelWindow := preload("res://scenes/mods/PanelWindow.gd")
const ListDockSpace := preload("res://scenes/ListDockSpace.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
## The tab's tiling gap, set by this test.
const GAP := 16.0
const PANE_COLOR := Color(1, 0, 1)
## Window shapes in logical pixels; HiDPI screens get the same layout.
const SHAPES := {"16x10": Vector2(1280, 800), "2x1": Vector2(1600, 800), "1x1": Vector2(900, 900)}
## Projected corners, in logical pixels.
const TOLERANCE := 1.0
## Rendered pane edges, in logical pixels. Tight enough to catch a camera
## fitted to the wrong plane: Flat 3D's 0.06 lift moved each edge 0.5-1 px.
const EDGE_TOLERANCE := 0.6
var failures: Array[String] = []
var out := ""
var expected_world := ""
var host: Node
var view: Control
var world: Node
var key := ""


func check(ok: bool, message: String) -> bool:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)
	return ok


func wait_for(condition: Callable, seconds := 20.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000)
	while not condition.call() and Time.get_ticks_msec() < deadline: await process_frame
	return condition.call()


func _initialize() -> void:
	for arg in OS.get_cmdline_user_args():
		if arg.begins_with("--out="): out = arg.trim_prefix("--out=")
		if arg.begins_with("--expect-world="): expected_world = arg.trim_prefix("--expect-world=")
	if not out.is_empty(): DirAccess.make_dir_recursive_absolute(out)
	run.call_deferred()


func run() -> void:
	OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "0")
	root.size = Vector2i(SHAPES["16x10"] * DisplayServer.screen_get_scale())
	root.add_child(load("res://scenes/terminal.tscn").instantiate())
	var app: Node = root.get_node("TerminalApplication")
	var ready := func(): return app.hosts.size() == 1 and app.hosts[0].session_backend.connection.connected and not app.hosts[0].sessions.is_empty() and app.hosts[0].world != null
	if not await wait_for(ready, 60.0):
		check(false, "The desktop window attaches to its server")
		quit(1)
		return
	host = app.hosts[0]
	view = host.workspace_view
	world = host.world
	# The world this window was configured with must be the one loaded:
	# a pack that fails to load falls back to a flat world.
	if expected_world.is_empty(): expected_world = preload("res://config/UserConfig.gd").world_path(OS.get_cmdline_user_args())
	var script_path: String = world.get_script().resource_path
	print("GAPS world ", host.current_world_id(), " ", script_path, " ", "3D sheet" if world.fx_mat is ShaderMaterial and world.surfaces[world.active] is TerminalSurface3D else "2D surface")
	var scripts := {"flat-3d": "res://scenes/FlatTerminalSpaceWorld.gd", "flat-2d": "res://scenes/Flat2DWorld.gd"}
	# The manifest id tells a pack from a fallback; built-ins also name their script.
	var identified: bool = host.current_world_id() == expected_world and (
		script_path == scripts[expected_world] if scripts.has(expected_world) else true)
	if not check(identified, "The requested world %s is loaded, not a fallback (%s, %s)" % [expected_world, host.current_world_id(), script_path]):
		quit(1)
		return
	key = host.pane_focus
	# Name the owner's reason whenever it refuses a layout edit.
	host.session_backend.connection.state_changed.connect(func(message): print("GAPS owner state: ", message))
	host.session_backend.workspace_rejected.connect(func(): print("GAPS layout edit rejected"))
	var tree: Dictionary = host.workspace_layout.tab(host.workspace_layout.active).tree
	check(tree.get("tiling", false) and view.pane_rects.size() == 1, "One tiled pane")
	var stash := await stash_outside_main()
	# A known gap, committed like a new tab's configured gap.
	host.workspace_layout.tab(host.workspace_layout.active).tree.tiling_gap = GAP
	host.session_backend.commit_workspace(host)
	view.refresh()
	check(await wait_for(func(): return view.pane_rects[key].end.distance_to(view.content_rect().end - Vector2.ONE * GAP) < .5, 10.0), "The tile keeps the %s px gap" % GAP)
	# Quick idle return keeps each phase short; the camera path is unchanged.
	world.fx_cfg.set_option("behavior", "idle_after", 0.3)
	world.fx_cfg.set_option("behavior", "leave_duration", 0.4)
	paint_pane()
	await dock_panels()
	var transport: Node = host.session_backend.connection
	for shape in SHAPES:
		var physical := Vector2i(SHAPES[shape] * DisplayServer.screen_get_scale())
		root.size = physical
		await wait_for(func(): return root.size == physical, 5.0)
		await settle()
		print("GAPS shape %s: window %s, view %s, Main %s, usable %s, %d fps" % [shape, root.size, view.size, view.content_rect(), view.viewport_content_rect(), Engine.get_frames_per_second()])
		check(absf(view.size.aspect() - SHAPES[shape].aspect()) < .02, "%s: the window has that shape (%s)" % [shape, view.size])
		await check_gaps(shape + " at rest")
		await type_burst()
		await check_gaps(shape + " after typing")
		# A hand or trackpad pan leaves Main at the shown zoom and moves a little.
		view._begin_navigation()
		view.navigation_center += Vector2(36, -14)
		view._apply_navigation()
		await type_burst()
		await check_gaps(shape + " after a pan nudge and typing")
		if not stash.is_empty():
			await place_stash(stash)
			# Keyboard focus reveals the stashed pane outside Main; a click on
			# the tile's part still on screen (no reveal) focuses it, and
			# typing follows.
			host.focus_pane(stash)
			view.reveal_navigation_target(stash)
			await wait_for(func(): return not view.navigation_in_progress(), 5.0)
			check(view.overview and view.main_boundary_visible(), shape + ": the reveal leaves Main, border shown")
			await type_burst()
			await check_gaps(shape + " after a reveal and typing")
		# With effects off, typing still returns a pan nudge to Main.
		world.fx_enabled = false
		await wait_for(func(): return world.get("effects_2d") == null or not world.effects_2d.enabled, 2.0)
		view._begin_navigation()
		view.navigation_center += Vector2(30, 20)
		view._apply_navigation()
		await type_burst()
		await check_gaps(shape + " after a pan nudge and typing with effects off")
		world.fx_enabled = true
		await settle()
		# Overview chosen outright stays one while typing.
		view.show_overview()
		await type_burst("echo gaps", false)
		check(view.overview and view.boundary.visible, shape + ": a deliberate Overview stays one after typing, Main border shown")
		view.fit_to_main_area()
		await settle()
		await check_gaps(shape + " after Fit to Main Area")
		var other := await claim_phone(transport)
		if other != null:
			await check_gaps(shape + " letterboxed by a phone-shaped claim", Vector2(480, 860))
			# The phone stays connected but idle. Once its hold lapses, a pan
			# nudge and one keystroke here return to Main and take it back.
			await create_timer(3.5).timeout
			view._begin_navigation()
			view.navigation_center += Vector2(-24, 10)
			view._apply_navigation()
			await type_burst("x")
			check(await wait_for(func(): return not view.content_rect().size.is_equal_approx(Vector2(480, 860)), 10.0), shape + ": one keystroke takes Main back")
			await check_gaps(shape + " after taking Main back")
			other.disconnect_remote()
			other.queue_free()
	print("GAPS_DONE")
	quit(0 if failures.is_empty() else 1)


## An opaque test colour, borders included, so pane edges are unambiguous.
func paint_pane() -> void:
	world.terminal_config.background.color = PANE_COLOR
	world.terminal_config.background.alpha = 1.0
	view.refresh()
	var style: StyleBoxFlat = view.panes[key].get_theme_stylebox("panel")
	style.border_color = PANE_COLOR


## Real docked panels: Sessions on the left, Agents on the right.
func dock_panels() -> void:
	var space: Control = ListDockSpace.for_window(host.get_window())
	for entry in [["sessions", "left"], ["agents", "right"]]:
		var panel: Window = PanelWindow.open(host, entry[0])
		await wait_for(func(): return is_instance_valid(panel) and is_instance_valid(panel._desktop), 5.0)
		if is_instance_valid(panel) and is_instance_valid(panel._desktop) and panel._desktop.side != entry[1]:
			space.dock_default(panel._desktop, entry[1])
	check(await wait_for(func(): return view.dock_insets.x > 40 and view.dock_insets.y > 40, 10.0), "Panels dock on both sides: %s" % view.dock_insets)


## Real key input through the window: the host sees activity and claims
## Main, and the focused terminal types.
## A second, small pane stashed just right of Main, for the focus reveal:
## revealing it still leaves part of the tile on screen to click.
func stash_outside_main() -> String:
	host.create_terminal_window(key, "h")
	if not check(await wait_for(func(): return view.pane_rects.size() == 2, 10.0), "A second pane opens"):
		return ""
	var other := ""
	for candidate in view.pane_rects:
		if candidate != key: other = candidate
	# Edit only once the owner's layout has the new pane.
	var transport: Node = host.session_backend.connection
	var owned := func():
		var tab: Dictionary = transport.topology.get("workspace_state", {}).get("layout", {}).get("tabs", {}).get(str(host.workspace_layout.active), {})
		return tab.get("windows", []).any(func(item): return str(item.key) == other)
	check(await wait_for(owned, 10.0), "The owner's layout includes the new pane")
	await place_stash(other)
	return other


## Stash `other` just right of the current Main area.
func place_stash(other: String) -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	var area: Rect2 = view.content_rect()
	var rect := Rect2(Vector2(area.end.x + 24, area.position.y + 40), Vector2(320, 200))
	Layout.place(group.tree, other, rect, area)
	host.session_backend.commit_workspace(host)
	host.focus_pane(key)
	view.refresh()
	var stashed := func(): return view.pane_rects.has(other) and not view.content_rect().intersects(view.pane_rects[other]) \
		and view.pane_rects[key].get_center().distance_to(view.content_rect().get_center()) < 1.0
	check(await wait_for(stashed, 10.0), "The second pane is stashed right of Main (%s) and the tile fills Main" % view.pane_rects.get(other))
	await settle()
	# A late owner update must not have undone it.
	var owner_item := func() -> Dictionary:
		var tab: Dictionary = host.session_backend.connection.topology.get("workspace_state", {}).get("layout", {}).get("tabs", {}).get(str(host.workspace_layout.active), {})
		for item in tab.get("windows", []): if str(item.key) == other: return item
		return {}
	check(await wait_for(func(): return not host.session_backend.work_pending(), 10.0) and stashed.call(), "The stash survives the owner's acknowledgement (%s; owner %s, revision %s)" % [view.pane_rects.get(other), owner_item.call(), host.session_backend.connection.topology.get("workspace_revision")])


func type_burst(text := "echo gaps", at_main := true) -> void:
	host.focus_pane(key)
	for letter in text:
		var event := InputEventKey.new()
		event.keycode = OS.find_keycode_from_string(letter.to_upper()) if letter != " " else KEY_SPACE
		event.unicode = letter.unicode_at(0)
		for pressed in [true, false]:
			event.pressed = pressed
			root.push_input(event.duplicate())
		await create_timer(.03).timeout
	await settle(at_main)


func claim_phone(transport: Node) -> Node:
	# This window's own typing holds Main for three seconds; let it lapse.
	await create_timer(3.5).timeout
	var other := Connection.new()
	root.add_child(other)
	var options: Dictionary = transport.shared_options.duplicate(true)
	options.workspace = transport.workspace
	other.connect_shared(options)
	if not check(await wait_for(func(): return other.connected and not other.topology.tabs.is_empty()), "A second client attaches"):
		other.queue_free()
		return null
	var tab: int = other.topology.tabs[0].id
	var snapshot: Dictionary = other.topology.workspace_state
	other.report_main_view(tab, str(snapshot.layout.tabs[str(tab)].focused))
	await create_timer(.3).timeout
	var reply: Dictionary = await other.request_action("workspace_edit", {"expected_revision": int(other.topology.workspace_revision), "claim": true,
		"edit": {"op": "tab", "tab": tab, "layout": snapshot.layout.tabs[str(tab)], "settings": {"area": [0, 34, 480, 860]}}})
	check(reply.get("type") == "ack", "The second client claims a phone-shaped Main View")
	check(await wait_for(func(): return view.content_rect().size.is_equal_approx(Vector2(480, 860))), "This window letterboxes the claimed area")
	await settle()
	return other


## Typing effects idle back, navigation tweens finish and the camera stops.
## `at_main`: the camera is heading for the Main fit.
func settle(at_main := true) -> void:
	await create_timer(.9).timeout
	await wait_for(func(): return not view.navigation_in_progress(), 5.0)
	# The camera eases to rest; an idle window sleeps between frames. Wait
	# (bounded in time) until it reaches the Main fit or stops trying.
	if at_main: await wait_for(func(): return projection_error() < .25, 8.0)
	for i in 3: await process_frame


## The largest distance between the projected and the fitted Main corners.
func projection_error() -> float:
	var area: Rect2 = view.content_rect()
	var error := 0.0
	for corner in [area.position, area.end, Vector2(area.position.x, area.end.y), Vector2(area.end.x, area.position.y)]:
		var shown := projected(corner)
		error = maxf(error, shown.distance_to(expected(corner)) if shown.is_finite() else INF)
	return error


## Where the world's camera draws a canvas point, in view pixels.
func projected(point: Vector2) -> Vector2:
	var fraction := Vector2.INF
	if world.has_method("_texture_uv_to_window") and world.surfaces[world.active] is TerminalSurface3D:
		fraction = world._texture_uv_to_window(point / world._sheet_size()) / world._window_render_size()
	else:
		fraction = world.sheet_window_fraction(point)
	return fraction * view.size


## Main fitted into the usable region, computed without the world: the
## shared letterbox rule (WorkspaceRegion.fit), then this view's pixels.
func expected(point: Vector2) -> Vector2:
	var main: Dictionary = view.main_frame()
	return (point - Vector2(main.center)) * float(main.zoom) + view.size * .5


func check_gaps(label: String, area_size := Vector2.ZERO) -> void:
	print("GAPS phase %s at %.1f s" % [label, Time.get_ticks_msec() / 1000.0])
	check(not view.overview, label + ": Main View, not Overview")
	var area: Rect2 = view.content_rect()
	if area_size != Vector2.ZERO: check(area.size.is_equal_approx(area_size), label + ": Main is %s" % area_size)
	var tile: Rect2 = view.pane_rects.get(key, Rect2())
	check(tile.position.distance_to(area.position + Vector2.ONE * GAP) < .5 and tile.end.distance_to(area.end - Vector2.ONE * GAP) < .5,
		label + ": layout keeps a %s px gap (%s in %s)" % [GAP, tile, area])
	# Main fits inside the usable region (between the docks, below the tabs).
	var usable: Rect2 = view.viewport_content_rect()
	var shown := Rect2(expected(area.position), Vector2.ZERO).expand(expected(area.end))
	check(usable.grow(1.0).encloses(shown), label + ": Main %s lies inside the usable region %s" % [shown, usable])
	var zoom := float(view.main_frame().zoom)
	var errors := []
	for corner in [tile.position, tile.end, area.position, area.end]:
		errors.append(projected(corner).distance_to(expected(corner)))
	check(errors.max() <= TOLERANCE, label + ": projection matches the Main fit within %s px (%s)" % [TOLERANCE, errors])
	# An idle window may not draw on its own; draw the settled state now.
	RenderingServer.force_draw(false)
	var image := root.get_texture().get_image()
	if not out.is_empty(): image.save_png(out.path_join(label.replace(" ", "-") + ".png"))
	var pixel := Vector2(image.get_size()) / root.get_visible_rect().size
	var to_image := func(local: Vector2) -> Vector2: return (view.get_global_transform_with_canvas() * local) * pixel
	var centre := tile.get_center()
	# Side: canvas point on the pane edge's midline, outward normal.
	for side in [["left", Vector2(tile.position.x, centre.y), Vector2.LEFT], ["right", Vector2(tile.end.x, centre.y), Vector2.RIGHT],
			["top", Vector2(centre.x, tile.position.y), Vector2.UP], ["bottom", Vector2(centre.x, tile.end.y), Vector2.DOWN]]:
		var edge: Vector2 = to_image.call(expected(side[1]))
		var normal: Vector2 = side[2]
		var gap_px: float = (to_image.call(expected(side[1] + normal * GAP)) - edge).length()
		var inside := sample(image, edge - normal * 4.0 * pixel.x)
		var in_gap := sample(image, edge + normal * gap_px * .5)
		var contrast := colour_distance(inside, in_gap)
		check(contrast > .25, "%s: %s gap shows behind the pane (pane %s, gap %s)" % [label, side[0], inside, in_gap])
		if side[0] != "top": check(is_pane_colour(inside), "%s: %s edge of the pane has the test colour (%s)" % [label, side[0], inside])
		var found := rendered_edge(image, edge - normal * 4.0 * pixel.x, normal, 4.0 * pixel.x + gap_px * .5, inside, in_gap)
		var offset := found - 4.0 * pixel.x
		check(absf(offset) <= EDGE_TOLERANCE * pixel.x, "%s: rendered %s gap is %.2f px, expected %.2f (edge off by %.2f px)" % [label, side[0], (gap_px - offset) / pixel.x, gap_px / pixel.x, offset / pixel.x])
	check(absf(zoom * GAP - (expected(area.end).x - expected(tile.end).x)) < .01, label + ": the shown gap is the layout gap at Main's zoom")


func sample(image: Image, point: Vector2) -> Color:
	var p := Vector2i(point.floor()).clamp(Vector2i.ZERO, image.get_size() - Vector2i.ONE)
	return image.get_pixelv(p)


func colour_distance(a: Color, b: Color) -> float:
	return Vector3(a.r - b.r, a.g - b.g, a.b - b.b).length()


func is_pane_colour(c: Color) -> bool:
	return c.r > .45 and c.b > .45 and c.g < .35 and absf(c.r - c.b) < .25


## Distance along `normal` from `start` where the colour crosses halfway from
## the pane's to the gap's, interpolated between pixel centres.
func rendered_edge(image: Image, start: Vector2, normal: Vector2, length: float, pane: Color, gap: Color) -> float:
	var span := colour_distance(pane, gap)
	var previous := 0.0
	var steps := int(ceil(length))
	for i in range(1, steps + 1):
		var weight := clampf(colour_distance(sample(image, start + normal * float(i)), pane) / maxf(span, .001), 0.0, 1.0)
		if weight >= .5:
			return float(i - 1) + (.5 - previous) / maxf(weight - previous, .001)
		previous = weight
	return length
