extends "../../../../replay/mac_pinch.gd"

func play() -> void:
	await prepare("")
	var script: String = get_script().resource_path.get_base_dir().path_join("focus_window.gd")
	var focus_pid := OS.create_process(OS.get_executable_path(), ["--path", ProjectSettings.globalize_path("res://"), "--script", ProjectSettings.globalize_path(script)])
	if not check(focus_pid > 0, "Separate native focus window starts"): return
	var deadline := Time.get_ticks_msec() + 8000
	while app.application_focused and Time.get_ticks_msec() < deadline: await process_frame
	check(not app.application_focused and not root.has_focus(), "Separate process holds keyboard focus")
	var view: Control = host.workspace_view
	var zoom: float = view.navigation_zoom
	var center: Vector2 = view.navigation_center
	for step in 8: await gesture(1.025, Vector2(4, 2), true)
	check(view.navigation_zoom > zoom and view.navigation_center.distance_to(center) > 1, "Delivered pinch and pan route to the intended workspace")
	check(not app.application_focused and not root.has_focus(), "Pinch and pan preserve the other process’s keyboard focus")
	check(app.max_fps == 120 and Engine.max_fps == 120, "Pointer interaction uses the default 120 FPS cap")
	app.max_fps = 60
	app.update_frame_limit()
	check(Engine.max_fps == 60, "Configured 60 FPS cap applies")
	await hold(1.1)
	check(app.inactive_max_fps == 30 and Engine.max_fps == 30, "Unfocused workspace uses the default inactive cap")
	app.inactive_max_fps = 15
	app.update_frame_limit()
	check(Engine.max_fps == 15, "Configured inactive cap applies")
	app.inactive_max_fps = 120
	app.update_frame_limit()
	check(Engine.max_fps == 60, "Inactive cap cannot exceed the active cap")
	app.inactive_max_fps = 30
	app.update_frame_limit()
	check(anchor_error < 2, "Background gesture preserves its moving anchor")
	if OS.is_process_running(focus_pid): OS.kill(focus_pid)
