extends SceneTree
## Another client sizes Main smaller than this window. A 3D world refits its
## sheet to the letterboxed area: the mesh, projection and shader page must
## share one window, or content outside the stale page is discarded.
const Connection := preload("res://scenes/remote/RemoteConnection.gd")
var failures: Array[String] = []
var out := ""

func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)

func wait_for(condition: Callable, seconds := 20.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000)
	while not condition.call() and Time.get_ticks_msec() < deadline: await process_frame
	return condition.call()

func shot(label: String) -> void:
	if out.is_empty(): return
	for i in 3: await process_frame
	await RenderingServer.frame_post_draw
	root.get_texture().get_image().save_png(out.path_join(label + ".png"))

func _initialize() -> void:
	for arg in OS.get_cmdline_user_args():
		if arg.begins_with("--out="): out = arg.trim_prefix("--out=")
	run.call_deferred()

## The shader page, projection basis and mesh all match a fresh fit to the
## current sheet window: refitting now changes none of them.
func sheet_consistent(world: Node) -> bool:
	var surface: TerminalSurface3D = world.surfaces[world.active]
	var before := [world.fx_mat.get_shader_parameter("sheet_window"), world.uv_origin, world.uv_du, world.uv_dv,
		world.fx_mat.get_shader_parameter("texture_region"), surface.get_meta("render_region", Rect2())]
	world._fit_uv_basis()
	var after := [world.fx_mat.get_shader_parameter("sheet_window"), world.uv_origin, world.uv_du, world.uv_dv,
		world.fx_mat.get_shader_parameter("texture_region"), surface.get_meta("render_region", Rect2())]
	var uniform: Variant = after[0]
	var window: Rect2 = world._sheet_window()
	var same: bool = uniform is Vector4 and Rect2(uniform.x, uniform.y, uniform.z, uniform.w).is_equal_approx(window)
	if not same: print("LETTERBOX shader page ", uniform, " != sheet window ", window)
	for i in before.size():
		var a: Variant = before[i]
		var b: Variant = after[i]
		var close: bool = typeof(a) == typeof(b) and (a.is_equal_approx(b) if typeof(a) in [TYPE_VECTOR3, TYPE_VECTOR4, TYPE_RECT2] else a == b)
		if not close:
			print("LETTERBOX stale ", i, " ", a, " -> ", b)
			same = false
	return same

func run() -> void:
	OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "0")
	root.size = Vector2i(1280, 800)
	root.add_child(load("res://scenes/terminal.tscn").instantiate())
	var app: Node = root.get_node("TerminalApplication")
	var ready := func(): return app.hosts.size() == 1 and app.hosts[0].session_backend.connection.connected and not app.hosts[0].sessions.is_empty()
	if not await wait_for(ready):
		check(false, "The desktop window attaches to its server")
		quit(1)
		return
	var host: Node = app.hosts[0]
	var transport: Node = host.session_backend.connection
	var view: Control = host.workspace_view
	var world: Node = host.world
	var sheet: bool = world.fx_mat is ShaderMaterial and world.surfaces[world.active] is TerminalSurface3D
	print("LETTERBOX world ", "3D sheet" if sheet else "2D surface")
	await create_timer(1.0).timeout
	if sheet: check(sheet_consistent(world), "The sheet starts with one window")
	if sheet:
		# A new surface_lift moves the drawn plane; the surface itself triggers
		# the refit, with no workspace refresh.
		var surface: TerminalSurface3D = world.surfaces[world.active]
		var lift := surface.surface_lift
		var before: Vector3 = world.uv_origin
		surface.surface_lift = lift + 0.25
		for i in 2: await process_frame
		var moved: Vector3 = world.uv_origin - before
		check(moved.is_equal_approx(surface.global_basis.z * 0.25), "A changed surface_lift refits the projection to the drawn plane (moved %s)" % moved)
		check(sheet_consistent(world), "The lifted sheet keeps one plane")
		surface.surface_lift = lift
		for i in 2: await process_frame
		check(world.uv_origin.is_equal_approx(before), "Restoring the lift restores the plane")
	await shot("0-own-area")
	var other := Connection.new()
	root.add_child(other)
	var options: Dictionary = transport.shared_options.duplicate(true)
	options.workspace = transport.workspace
	other.connect_shared(options)
	check(await wait_for(func(): return other.connected and not other.topology.tabs.is_empty()), "A second client attaches to the same session")
	var tab: int = other.topology.tabs[0].id
	var snapshot: Dictionary = other.topology.workspace_state
	other.report_main_view(tab, str(snapshot.layout.tabs[str(tab)].focused))
	await create_timer(.3).timeout
	var reply: Dictionary = await other.request_action("workspace_edit", {"expected_revision": int(other.topology.workspace_revision), "claim": true,
		"edit": {"op": "tab", "tab": tab, "layout": snapshot.layout.tabs[str(tab)], "settings": {"area": [0, 34, 480, 860]}}})
	check(reply.get("type") == "ack", "The second client claims a phone-shaped Main View")
	check(await wait_for(func(): return view.content_rect().size.is_equal_approx(Vector2(480, 860))), "This window letterboxes the claimed area")
	await create_timer(1.0).timeout
	if sheet: check(sheet_consistent(world), "The sheet refits to the letterboxed area")
	await shot("1-letterbox")
	# Keep observing beyond the server's three-second activity hold.
	var key: String = host.pane_focus
	var pane: Control = view.panes.get(key)
	check(is_instance_valid(pane), "A focused pane is present for the idle check")
	if is_instance_valid(pane):
		var start: Rect2 = view.control_screen_rect(pane)
		var deadline := Time.get_ticks_msec() + 3500
		var drift := 0.0
		while Time.get_ticks_msec() < deadline:
			await process_frame
			if not is_instance_valid(pane) or view.panes.get(key) != pane:
				check(false, "The idle pane stays attached")
				break
			var rect: Rect2 = view.control_screen_rect(pane)
			drift = maxf(drift, maxf(rect.position.distance_to(start.position), rect.end.distance_to(start.end)))
		check(start.has_area() and drift < 0.5, "An idle pane stays put across the activity timeout (%.3f px)" % drift)
	other.disconnect_remote()
	other.queue_free()
	print("LETTERBOX_DONE")
	quit(0 if failures.is_empty() else 1)
