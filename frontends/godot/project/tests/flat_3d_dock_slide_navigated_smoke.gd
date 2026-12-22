extends "res://tests/flat_3d_dock_slide_smoke.gd"
## Cmd+B while typing in a navigated overview (Fit To All Panes): what the
## user sees holds through the slide, and the next key releases the hold.
##
## Runs flat_3d_dock_slide_smoke.gd's cases first (with its own opt-ins),
## then, unless they could not be judged, zooms out and runs
## navigated-typing-hide and navigated-typing-show:
## - Typing camera: each is a typing case (slide_case "typing"). The world's
##   fixed points, as the user sees them, must not move further than in a
##   typing run without Cmd+B (two controls first show it repeats).
## - Navigation: the view's centre and zoom stay where the user left them.
## - Release: the case's erase (backspaces after the slide) is the next key.
##   After it no dock or typing frame hold is held, and the navigation
##   camera frames the docks' live area. The page (sheet_page_region,
##   sheet_window, the sheet's placement) and the lens's Main View frame
##   stay as the slide left them: they change only in Main View.
## - Return (navigated-toggle, navigated-main): Cmd+B while zoomed out moves
##   nothing and keeps the page; Fit To Main View lands with no frame jump
##   (handoff_motion, judge_handoff) and the page takes the docks' area.
##
## Run with tests/godot/test_dock_slide_3d.py --navigated-typing (sets
## DOCK_SLIDE_NAVIGATED_TYPING=1 and runs this script). Exit 0 pass, 1 fail,
## 2 cannot judge. Per-frame navigation state goes into dock-slide-3d.json's
## typing_fx.

## How far, in view px or zoom, navigation may move during a case.
const NAVIGATION_EPSILON := 0.01

var _navigated_done := false


func finish(code: int) -> void:
	if code != 2 and not _navigated_done and OS.get_environment("DOCK_SLIDE_NAVIGATED_TYPING") == "1":
		_navigated_done = true
		if not await navigated_typing_cases(): code = 2
		elif not failures.is_empty(): code = 1
	await super.finish(code)


func navigated_typing_cases() -> bool:
	var host: Node = client.host
	var view: Control = host.workspace_view
	var space: Control = ListDockSpace.for_window(host.get_window())
	var key := corner_pane(view)
	if key.is_empty() or space.panels_hidden:
		check(false, "Cannot judge the navigated typing cases: no pane, or the docks are hidden")
		return false
	if host.pane_focus != key: host.focus_pane(key)
	var moving: String = await camera_comes_to_rest(host.world, "before zooming out")
	if not moving.is_empty():
		check(false, "Cannot judge the navigated typing cases: " + moving)
		return false
	# The base run's second client is gone: its release of the area is only an
	# owner change, and the sheet must show this window's page already.
	var world: Node = host.world
	var applied: Rect2 = world._sheet_window_applied
	check(applied.is_equal_approx(world._sheet_window()),
			"Before zooming out the sheet shows the current page (applied %s, now %s; size owner %s)" % [
			applied, world._sheet_window(), host.session_backend.size_owner(host.workspace_layout.active)
			if host.session_backend.has_method("size_owner") else "?"])
	HostActions.run(host, "FitToAllPanes")
	var zoomed := await until(func(): return view.overview and (view._inspect_tween == null or not view._inspect_tween.is_running()))
	moving = await camera_comes_to_rest(host.world, "after Fit To All Panes")
	if not zoomed or not moving.is_empty() or not view.uses_navigation_camera():
		check(false, "Cannot judge the navigated typing cases: Fit To All Panes %s" % (
				moving if not moving.is_empty() else "left no navigated overview"))
		return false
	for label in ["navigated-typing-hide", "navigated-typing-show"]:
		var navigation := [view.navigation_center, float(view.navigation_zoom)]
		if not await slide_case(label, host, space, "typing"): return false
		judge_navigation(label, navigation)
		await judge_release(label, host)
		await create_timer(0.5).timeout
	return await return_to_main(host, space, key)


## Cmd+B while zoomed out moves nothing; Fit To Main View then lands without
## a jump and takes the docks' area for the layout, page and lens.
func return_to_main(host: Node, space: Control, key: String) -> bool:
	var view: Control = host.workspace_view
	var world: Node = host.world
	var moving: String = await camera_comes_to_rest(world, "before the return to Main View")
	if not moving.is_empty():
		check(false, "Cannot judge navigated-main: " + moving)
		return false
	var points := anchors(world)
	var toggled: Array = await handoff_motion("navigated-toggle", host, points, key, space, func(): HostActions.run(host, "ToggleSidePanels"))
	var worst := 0.0
	for i in range(1, toggled.size()): worst = maxf(worst, handoff_step(toggled[0], toggled[i]))
	check(worst <= CAMERA_DRIFT_PX, "navigated-toggle: Cmd+B while zoomed out moves neither the world nor the panes (%.3f px)" % worst)
	var page: Rect2 = view.sheet_page_region()
	check(not page.is_equal_approx(view.viewport_content_rect()), "navigated-toggle: the page keeps the pre-toggle area until Main View (%s)" % page)
	var back: Array = await handoff_motion("navigated-main", host, points, key, space, func(): HostActions.run(host, "FitToMainView"))
	judge_handoff("navigated-main", back)
	check(not back[-1].overview, "navigated-main: Main View is back")
	check(view.sheet_page_region().is_equal_approx(view.viewport_content_rect()),
			"navigated-main: Main View measures the page against the docks' area (%s, docks' %s)" % [view.sheet_page_region(), view.viewport_content_rect()])
	var applied: Rect2 = world._sheet_window_applied
	check(applied.is_equal_approx(world._sheet_window()), "navigated-main: the sheet shows that page (applied %s, now %s)" % [applied, world._sheet_window()])
	return true


## The view's centre and zoom on every frame of the case, against before Cmd+B.
func judge_navigation(label: String, before: Array) -> void:
	var worst := 0.0
	var worst_frame := -1
	for row in trace:
		if row.case != label or not row.typing_fx.has("navigation"): continue
		var now: Array = row.typing_fx.navigation
		var moved := maxf(Vector2(now[0], now[1]).distance_to(before[0]), absf(float(now[2]) - float(before[1])) * 1000.0)
		if moved > worst:
			worst = moved
			worst_frame = row.frame
	var last: Array = trace.filter(func(row): return row.case == label)
	var held: Dictionary = last[-1].typing_fx if not last.is_empty() else {}
	print("%s: at the last frame before the next key: dock hold %s, typing frame hold %s, navigation frame hold %s" % [
			label, held.get("camera_docks_held"), held.get("typing_frame_held"), held.get("navigation_frame_held")])
	check(worst <= NAVIGATION_EPSILON, "%s: Cmd+B leaves the user's navigation where it was (worst %.4f, frame %d; zoom counted x1000)" % [
			label, worst, worst_frame])


## slide_case's erase typed after the slide: the next key. Neither hold is
## held now, and the navigation camera frames the docks' live area.
func judge_release(label: String, host: Node) -> void:
	var view: Control = host.workspace_view
	var world: Node = host.world
	for _frame in 2: await RenderingServer.frame_post_draw
	var docks_held: bool = view._camera_docks.held()
	var typing_held := _held(world, "_typing_frame_hold")
	var navigation_held := _held(world, "_navigation_frame_hold")
	check(not docks_held and not typing_held and not navigation_held,
			"%s: the next key releases the camera's hold (dock hold %s, typing frame hold %s, navigation frame hold %s)" % [
			label, docks_held, typing_held, navigation_held])
	var navigation: Object = world.get("navigation_camera")
	var live: Rect2 = view.workspace_region().in_projection(world._sheet_size())
	var framed: Rect2 = navigation.visible_rect if navigation != null else Rect2()
	check(bool(world.get("navigation_camera_active")) and framed.is_equal_approx(live),
			"%s: after the next key the typing camera frames the docks' live area (framed %s, live %s)" % [label, framed, live])
	# The page and lens stay until Main View: the key moves no jump there.
	var rows: Array = trace.filter(func(row): return row.case == label)
	if rows.is_empty():
		check(false, "Cannot judge %s: no frames recorded" % label)
		return
	var before: Dictionary = rows[-1].typing_fx
	var now := typing_trace(world)
	for field in ["sheet_page_region", "sheet_window", "world_main_frame"]:
		check(_same_list(before.get(field, []), now.get(field, [])),
				"%s: the next key leaves %s as the slide left it (%s, then %s)" % [label, field, before.get(field), now.get(field)])
	for field in ["uv_origin", "uv_du", "uv_dv"]:
		var a: Array = before.get("lens", {}).get(field, [])
		var b: Array = now.get("lens", {}).get(field, [])
		check(_same_list(a, b), "%s: the next key leaves the sheet's %s (%s, then %s)" % [label, field, a, b])


## Two number lists equal within float noise, and both present.
func _same_list(a: Array, b: Array) -> bool:
	if a.is_empty() or a.size() != b.size(): return false
	for i in a.size():
		if not is_equal_approx(float(a[i]), float(b[i])): return false
	return true


## A Main View frame's centre and zoom: [x, y, zoom].
func _main_list(frame: Dictionary) -> Array:
	var center: Vector2 = frame.get("center", Vector2.ZERO)
	return [center.x, center.y, float(frame.get("zoom", 0.0))]


## A vector's components as a list, for the evidence JSON.
func _vector_list(value: Variant) -> Array:
	match typeof(value):
		TYPE_VECTOR2: return [value.x, value.y]
		TYPE_VECTOR3: return [value.x, value.y, value.z]
		TYPE_VECTOR4: return [value.x, value.y, value.z, value.w]
	return []


## Whether the world's TypingFrameHold `name` holds now.
func _held(world: Node, name: String) -> bool:
	var hold: Object = world.get(name)
	return hold != null and hold.held()


## The navigation camera's lean and area each frame, with both holds and the
## user's navigation, besides the base trace.
func typing_trace(world: Node) -> Dictionary:
	var result: Dictionary = super.typing_trace(world)
	var host: Node = world.get("host")
	if host == null or host.workspace_view == null: return result
	var view: Control = host.workspace_view
	result["navigated"] = view.uses_navigation_camera()
	result["navigation"] = [view.navigation_center.x, view.navigation_center.y, float(view.navigation_zoom)]
	result["camera_docks_held"] = view._camera_docks.held()
	result["typing_frame_held"] = _held(world, "_typing_frame_hold")
	result["navigation_frame_held"] = _held(world, "_navigation_frame_hold")
	result["live_visible"] = _rect_list(view.workspace_region().in_projection(world._sheet_size()))
	# What the lens fits to, and the lens itself: Main View's frame as the
	# world sees it and as laid out, the page the sheet measures against, the
	# sheet window, the raw pose.
	result["world_main_frame"] = _main_list(view.world_main_frame())
	result["main_frame"] = _main_list(view.main_frame())
	result["viewport_content_rect"] = _rect_list(view.viewport_content_rect())
	result["content_rect"] = _rect_list(view.content_rect())
	result["sheet_page_region"] = _rect_list(view.sheet_page_region())
	result["sheet_window"] = _rect_list(world._sheet_window())
	result["lens"] = {"pose_eye": _vector_list(world.pose_eye), "pose_forward": _vector_list(world.pose_forward),
			"pose_half_x": float(world.pose_half_x), "proj_eye": _vector_list(world.proj_eye),
			"proj_rect": _vector_list(world.proj_rect), "uv_origin": _vector_list(world.uv_origin),
			"uv_du": _vector_list(world.uv_du), "uv_dv": _vector_list(world.uv_dv)}
	var base: Dictionary = world._camera_base_frame(world.pose_eye, world.pose_forward, world.pose_up, world.pose_half_x)
	if base.has("rect") and base.has("transform"):
		var inputs: Dictionary = world._navigation_frame_inputs(base, world._view_camera_zoom(), world._view_camera_center())
		result["lens_navigation"] = {"base_rect": _vector_list(base.rect), "base_eye": _vector_list(base.transform.origin),
				"fitted_rect": _vector_list(inputs.base.get("rect", Vector4.ZERO)), "zoom": float(inputs.zoom),
				"pan": _vector_list(inputs.pan)}
	var navigation: Object = world.get("navigation_camera")
	if navigation != null and bool(world.get("navigation_camera_active")):
		result["navigation_camera"] = {"visible": _rect_list(navigation.visible_rect),
				"framing_pan": [navigation.framing_pan.x, navigation.framing_pan.y],
				"framing_tilt": [navigation.framing_tilt.x, navigation.framing_tilt.y],
				"zoom": [navigation.zoom, navigation.target_zoom]}
	return result


## The navigation camera's drift phase and shake seed carry over from run to
## run too; each typing run restores both cameras'.
func typing_camera_state(world: Node) -> Dictionary:
	var state: Dictionary = super.typing_camera_state(world)
	var navigation: Object = world.get("navigation_camera")
	if navigation != null: state["navigation"] = {"drift_phase": navigation.drift_phase, "rng": navigation.rng}
	return state


func restore_typing(host: Node, points: Dictionary, camera_rest: Dictionary, state: Dictionary) -> String:
	var problem: String = await super.restore_typing(host, points, camera_rest, state)
	var navigation: Object = host.world.get("navigation_camera")
	if problem.is_empty() and navigation != null and state.has("navigation"):
		navigation.drift_phase = state.navigation.drift_phase
		navigation.rng = state.navigation.rng
	return problem
