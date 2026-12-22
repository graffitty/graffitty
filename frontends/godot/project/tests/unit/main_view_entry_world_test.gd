extends "res://tests/unit/test_case.gd"
## A 3D world's wall and scenery when Main View comes back after Cmd+B while
## zoomed out, by the ways other than Fit To Main View, and when another
## client releases the area a scaled Main View shows.
##
## Zoomed out after the toggle, the page (sheet_page_region) and the lens
## (world_main_frame) keep the shared layout's pre-toggle area; Main View
## takes the docks' area. world_lens_navigation_test covers Fit To Main View;
## it runs here too, as the control. The ways back, each from a pan-only
## excursion (left Main View by panning, not zooming, as these need):
## - Animated, through _animate_inspection toward Main View: typing
##   (_return_to_main_for_typing), and a reveal (focus on a pane Main View
##   holds, reveal_navigation_target) at Main View's zoom. The world moves
##   without a jump at the zoom's start, any step or its landing
##   (HANDOFF_SPIKE times its neighbours), then rests on Main View's page and
##   lens.
## - A reveal's Main View branch needs the navigation zoom to be Main View's.
##   After the toggle Main View fits the area kept into the docks' region, at
##   another zoom (x1.05 and x0.722 here), so a reveal from a pan stays
##   navigated: it pans to the pane, page and lens kept. Its Main View branch
##   runs here after a pinch to Main View's new zoom that the pinch's detent
##   (_magnetize_navigation) does not snap.
## - Instant: the wheel or pinch detent (_magnetize_navigation) and the CLI's
##   tiling.view main (show_main with `settle_world`, as TilingCommands
##   calls it). The camera and input land on Main View at once; the world
##   does not move then (STILL_PX), eases over a Zoom To Main's frames
##   without a jump (_world_settle, HANDOFF_SPIKE times its neighbours), then
##   rests on Main View's page and lens with no second jump at the next
##   refreshes.
## - Another owner releases the area of a scaled, held Main View: the size
##   owner changes, the area does not (RemoteSessionBackend.content_rect keeps
##   the server's area; RemoteClient's layout signature refreshes). This
##   window's page after that refresh, and no second jump at the next
##   refreshes. Its own step is reported.
## - A Zoom To Main stopped mid-way keeps the world as shown (_world_hold)
##   only for its own tab, size and area: a tab switch during the zoom shows
##   the next tab's own world, and a resize or a new area and back again
##   moves the world no more than the same change moves a view without that
##   zoom (the hold does not come back).
## The entry methods are the real ones. Outside the tree there is no tween:
## _animate_inspection records the call and starts the zoom as it does, and
## _zoom_frame replays its tween's step; refresh() is its Main View branch.
const View := preload("res://scenes/WorkspaceView.gd")
const World := preload("res://scenes/TerminalWorld.gd")
const Motion := preload("res://scenes/CameraMotion.gd")
const VIEWPORT := Vector2(1280, 800)
const CHROME := 42.0
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom
const TOGGLES := [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]
const ZOOM_FRAMES := 18 # A Zoom To Main's 300 ms at 60 Hz.
const HANDOFF_SPIKE := 2.5
const STILL_PX := 0.25
const PAN := Vector2(90, -60)
const PANE := "t1"
const WALL_ORIGIN := Vector3(-8, 5, -20)
const WALL_U := Vector3(16, 0, 0)
const WALL_V := Vector3(0, -10, 0)
const EYE := Vector3(0.3, -0.2, 0)
const FIXED := [Vector3(-8, 5, -20), Vector3(8, 5, -20), Vector3(-8, -5, -20), Vector3(8, -5, -20),
		Vector3(3, -2, -35), Vector3(-6, 1, -12)]
## Another client's Main View, in the other orientation than this window.
const OTHER_AREA := Rect2(0, 34, 480, 860)
## Where a pan stops the Zoom To Main (of ZOOM_FRAMES).
const STOP_FRAME := 6
## A resize away and back: the Android keyboard, or restoring a maximized window.
const RESIZED := Vector2(1280, 560)
## Another client reflows the shared area while this window is zoomed out.
const AREA_STEP := Vector2(0, 120)


## RemoteSessionBackend.content_rect: zoomed out, or while the server's area
## lays the panes out (`server_laid`: another owner's, and after it releases
## the area until this window claims it), the server's area (`server_area`);
## this window's own Main View, the docks' region.
class EntryView extends View:
	var server_area := Rect2()
	var server_laid := false
	## _animate_inspection's calls: {center, zoom, main, from_center, from_zoom}.
	var animated := []
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, CHROME + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2:
		return server_area if overview or server_laid else workspace_region().layout_rect()
	func _apply_navigation() -> void: pass
	func save_navigation() -> void: pass
	## _animate_inspection up to its tween: the zoom's start.
	func _animate_inspection(target_center: Vector2, target_zoom: float, main_view: bool) -> void:
		animated.append({"center": target_center, "zoom": target_zoom, "main": main_view,
				"from_center": navigation_center, "from_zoom": navigation_zoom})
		if main_view: _begin_main_zoom(navigation_center, navigation_zoom, target_center, target_zoom)
		else: _main_zoom = {}
	## refresh()'s Main View branch (WorkspaceView.refresh).
	func refresh() -> void:
		if overview: return
		var target := main_frame()
		if not _camera_hold.is_empty() and not target.has("sheet_scale"):
			_release_camera_hold()
			target = main_frame()
		elif target.has("sheet_scale") and _shows_fixed_area(): _camera_hold.area = content_rect()
		_show_main_frame(target)
		_update_tile_slide(target.get("tile_slide", false))


## WorkspaceLayout's tabs: their saved navigation (restore_navigation).
class ActiveTab extends RefCounted:
	var active := 0
	var tabs := {}
	func tab(id: int) -> Dictionary: return tabs.get(id, {})


## RemoteSessionBackend as these paths read it.
class OwnerBackend extends RefCounted:
	var owner := "none"
	var is_remote := false
	func size_owner(_tab: int) -> String: return owner
	func note_activity(_host: Node, _claim := true) -> void: pass


class EntryHost extends Node:
	var workspace_view: Control
	var world: Node
	var workspace_layout := ActiveTab.new()
	var session_backend := OwnerBackend.new()
	var active_session_id := -1
	var pane_focus := ""
	func workspace_chrome_bottom() -> float: return CHROME
	## The pane is not a terminal: a reveal frames the whole pane, no cursor.
	func is_terminal_pane(_key: String) -> bool: return false


## The window's sheet and frame follow the view's size; the wall's canvas is
## authored.
class EntryWorld extends World:
	func _sheet_size() -> Vector2: return host.workspace_view.size
	func _canvas_aspect() -> float: return VIEWPORT.x / VIEWPORT.y
	func _frame_aspect() -> float: return host.workspace_view.size.x / host.workspace_view.size.y
	func _saddle_uv(uv: Vector2, _inverse := false) -> Vector2: return uv


func _setup(docks: Vector4) -> EntryView:
	var view := EntryView.new()
	view.size = VIEWPORT
	view.dock_insets = docks
	var host := EntryHost.new()
	var world := EntryWorld.new()
	world.host = host
	world.fx_enabled = false
	world.fx_cfg = preload("res://scenes/Effects.gd").new()
	host.workspace_view = view
	host.world = world
	view.host = host
	view.server_area = view.workspace_region().layout_rect()
	return view


func _free(view: EntryView) -> void:
	var host: Node = view.host
	view.host = null
	var world: Node = host.world
	if is_instance_valid(world.fx_camera): world.fx_camera.free()
	world.free()
	host.free()
	view.free()


## Main View at `from`, a pan away from it (no zoom), then Cmd+B to `to`.
func _panned_toggle(from: Vector4, to: Vector4) -> EntryView:
	var view := _setup(from)
	view.refresh()
	var main := view.main_frame()
	view.pane_rects[PANE] = view.server_area.grow(-24)
	view.host.pane_focus = PANE
	view.overview = true
	view.sheet_offset = Vector2.ZERO
	view._shown_main = {}
	view.navigation_center = Vector2(main.center) + PAN
	view.navigation_zoom = float(main.zoom)
	view._departure_zoom = float(main.zoom)
	view.hold_camera_docks()
	view.set_dock_insets(to)
	view.set_slide_insets(null)
	return view


## The fixed points on screen through the world camera TerminalWorld shows
## (as world_lens_navigation_test): the page on the wall, its camera, the lens.
func _world_points(view: EntryView) -> Array:
	var world: EntryWorld = view.host.world
	var window: Rect2 = world._sheet_window()
	world.uv_origin = WALL_ORIGIN + WALL_U * window.position.x + WALL_V * window.position.y
	world.uv_du = WALL_U * window.size.x
	world.uv_dv = WALL_V * window.size.y
	var base: Dictionary = world._camera_base_frame(EYE, Vector3.FORWARD, Vector3.UP, 0.5)
	var frame: Dictionary = world._unfitted_camera_fx_frame(base, Vector2(0.5, 0.5))
	var basis: Basis = frame.transform.basis
	var points := []
	for point: Vector3 in FIXED:
		var delta: Vector3 = point - frame.transform.origin
		var fraction: Vector2 = Motion._core().window_fraction(frame.rect,
				Vector3(delta.dot(basis.x), delta.dot(basis.y), delta.dot(-basis.z)))
		points.append(fraction * view.size)
	return points


func _step(a: Array, b: Array) -> float:
	var worst := 0.0
	for i in a.size(): worst = maxf(worst, Vector2(a[i]).distance_to(b[i]))
	return worst


## The page and lens the world fits to now, for the messages.
func _page_and_lens(view: EntryView) -> String:
	var lens: Dictionary = view.world_main_frame()
	return "page %s, sheet window %s, lens %s x%.3f" % [view.sheet_page_region(), view.host.world._sheet_window(),
			Vector2(lens.center), float(lens.zoom)]


## Main View's own page and lens: the docks' region and its fit.
func _settled_on_main(label: String, view: EntryView) -> void:
	expect(not view.overview, "%s: Main View is back" % label)
	var page: Rect2 = view.sheet_page_region()
	expect(page.is_equal_approx(view.viewport_content_rect()),
			"%s: the page is Main View's area (%s, docks' %s)" % [label, page, view.viewport_content_rect()])
	var lens: Dictionary = view.world_main_frame()
	var main: Dictionary = view.main_frame()
	expect(Vector2(lens.center).is_equal_approx(main.center) and is_equal_approx(float(lens.zoom), float(main.zoom)),
			"%s: the lens fits Main View's frame (%s x%.3f, Main View %s x%.3f)" % [label, lens.center, lens.zoom, main.center, main.zoom])


## No second jump: the next two refreshes keep `after`.
func _no_second_jump(label: String, view: EntryView, after: Array) -> void:
	var again := 0.0
	for _refresh in 2:
		view.refresh()
		again = maxf(again, _step(after, _world_points(view)))
	expect(again <= STILL_PX, "%s: no second jump at the next refresh (%.3f px; after it: %s)" % [label, again, _page_and_lens(view)])


## The tween's step of _animate_inspection's Zoom To Main at `frame`.
func _zoom_frame(view: EntryView, frame: int) -> void:
	var progress := frame / float(ZOOM_FRAMES)
	var weight: float = view._inspection.weight(progress)
	var camera: Vector3
	if view._main_zoom.has("carried"):
		camera = view._carried_zoom_sample(progress, weight)
	else:
		var goal: Dictionary = view._main_zoom_goal()
		camera = view._inspection.sample(view._main_zoom.start_center, view._main_zoom.start_zoom, goal.center, goal.zoom, progress)
		view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
		view._main_zoom.weight = weight
	view.navigation_center = Vector2(camera.x, camera.y)
	view.navigation_zoom = camera.z


## An animated way back (`enter`, the real entry): one Zoom To Main from the
## camera shown, then Main View at rest. `prepare` moves the camera first and
## returns whether the view is still navigated. Returns how many toggles
## reached the zoom.
func _animated_entry(label: String, enter: Callable, prepare := Callable()) -> int:
	var reached := 0
	for docks in TOGGLES:
		var case := "%s, Cmd+B %s -> %s while panned" % [label, docks[0], docks[1]]
		var view := _panned_toggle(docks[0], docks[1])
		if prepare.is_valid() and not prepare.call(view):
			print("%s: not reachable; Main View came back before it (%s)" % [case, _page_and_lens(view)])
			_free(view)
			continue
		var before_values := _page_and_lens(view)
		var shown := [_world_points(view)]
		var main: Dictionary = view.main_frame()
		enter.call(view)
		if view.animated.size() != 1 or not view.animated[0].main or view._main_zoom.is_empty():
			print("%s: not reached; Main View zoom x%.3f, navigation x%.3f, calls %s" % [case, float(main.zoom), view.navigation_zoom, view.animated])
			_free(view)
			continue
		reached += 1
		# The frame the zoom starts in, before its tween's first step.
		shown.append(_world_points(view))
		for frame in range(1, ZOOM_FRAMES + 1):
			_zoom_frame(view, frame)
			# The tween's last step, then its `finished` in the same frame.
			if frame == ZOOM_FRAMES: view._finish_inspection(true)
			shown.append(_world_points(view))
		for _rest in 2:
			view.refresh()
			shown.append(_world_points(view))
		var steps := [0.0]
		for i in range(1, shown.size()): steps.append(_step(shown[i - 1], shown[i]))
		var landing := 1 + ZOOM_FRAMES
		for i in range(1, steps.size()):
			var neighbour := maxf(steps[i - 1] if i > 1 else 0.0, steps[i + 1] if i + 1 < steps.size() else 0.0)
			var what := "its start" if i == 1 else "its landing" if i == landing else "frame %d" % (i - 1)
			expect(steps[i] <= HANDOFF_SPIKE * neighbour + STILL_PX,
					"%s: the world does not jump at %s (%.2f px, neighbours %.2f)" % [case, what, steps[i], neighbour])
		var settled := _step(shown[-2], shown[-1]) + _step(shown[landing], shown[-1])
		expect(settled <= STILL_PX, "%s: the world rests once Main View is back (%.3f px)" % [case, settled])
		print("%s: start step %.2f px, landing step %.2f px, largest %.2f px; before: %s; after: %s" % [
				case, steps[1], steps[landing], steps.max(), before_values, _page_and_lens(view)])
		_settled_on_main(case, view)
		_free(view)
	return reached


## The control: world_lens_navigation_test's path, from a pan.
func test_fit_to_main_view_after_a_panned_toggle_moves_the_world_without_a_jump() -> void:
	var reached := _animated_entry("Fit To Main View", func(view: EntryView) -> void:
		var target: Dictionary = view.main_frame()
		view._animate_fit(target.center, target.zoom, true))
	expect(reached == TOGGLES.size(), "Fit To Main View zooms to Main View after each toggle (%d of %d)" % [reached, TOGGLES.size()])


## A pinch to Main View's zoom after the toggle, then a reveal.
func test_a_reveal_into_main_view_moves_the_world_without_a_jump() -> void:
	var reached := _animated_entry("Reveal at Main View's zoom", func(view: EntryView) -> void: view.reveal_navigation_target(PANE),
		func(view: EntryView) -> bool:
			view.navigation_zoom = float(view.main_frame().zoom)
			# The pinch's end: its detent may snap to Main View instead.
			view._magnetize_navigation()
			return view.overview)
	expect(reached == TOGGLES.size(), "A reveal at Main View's zoom zooms to Main View after each toggle (%d of %d)" % [reached, TOGGLES.size()])


## The reveal from the pan itself: Main View's zoom changed with the toggle,
## so it pans to the pane (or stays) and keeps the page and lens.
func test_a_reveal_from_a_pan_after_a_toggle_stays_navigated() -> void:
	for docks in TOGGLES:
		var case := "Reveal from a pan, Cmd+B %s -> %s" % [docks[0], docks[1]]
		var view := _panned_toggle(docks[0], docks[1])
		var main: Dictionary = view.main_frame()
		var before_values := _page_and_lens(view)
		var page := view.sheet_page_region()
		var lens: Dictionary = view.world_main_frame()
		var shown := [_world_points(view)]
		view.reveal_navigation_target(PANE)
		var to_main := view.animated.any(func(entry: Dictionary) -> bool: return entry.main)
		expect(view.overview and not to_main and view._main_zoom.is_empty(),
				"%s: the reveal stays navigated (Main View x%.3f, navigation x%.3f, calls %s)" % [case, float(main.zoom), view.navigation_zoom, view.animated])
		shown.append(_world_points(view))
		if view.animated.size() == 1 and not to_main:
			var reveal: Dictionary = view.animated[0]
			for frame in range(1, ZOOM_FRAMES + 1):
				var camera: Vector3 = view._inspection.sample(reveal.from_center, reveal.from_zoom, reveal.center, reveal.zoom, frame / float(ZOOM_FRAMES))
				view.navigation_center = Vector2(camera.x, camera.y)
				view.navigation_zoom = camera.z
				shown.append(_world_points(view))
		var steps := [0.0]
		for i in range(1, shown.size()): steps.append(_step(shown[i - 1], shown[i]))
		expect(steps[1] <= STILL_PX, "%s: nothing moves before the reveal's first step (%.3f px)" % [case, steps[1]])
		for i in range(2, steps.size()):
			var neighbour := maxf(steps[i - 1], steps[i + 1] if i + 1 < steps.size() else 0.0)
			expect(steps[i] <= HANDOFF_SPIKE * neighbour + STILL_PX,
					"%s: the world does not jump at frame %d (%.2f px, neighbours %.2f)" % [case, i - 1, steps[i], neighbour])
		var lens_after: Dictionary = view.world_main_frame()
		expect(view.sheet_page_region().is_equal_approx(page) and Vector2(lens_after.center).is_equal_approx(lens.center)
				and is_equal_approx(float(lens_after.zoom), float(lens.zoom)),
				"%s: the page and lens stay the pre-toggle area's (before: %s; after: %s)" % [case, before_values, _page_and_lens(view)])
		print("%s: calls %s, largest step %.2f px; before: %s; after: %s" % [case, view.animated, steps.max(), before_values, _page_and_lens(view)])
		_free(view)


func test_typing_back_into_main_view_moves_the_world_without_a_jump() -> void:
	var reached := _animated_entry("Typing", func(view: EntryView) -> void: view._return_to_main_for_typing())
	expect(reached == TOGGLES.size(), "Typing zooms to Main View after each toggle while panned (%d of %d)" % [reached, TOGGLES.size()])


## An instant way back (`enter`, the real entry): Main View's camera at once,
## the world still; its settle's tween steps (_step_world_settle) ease it into
## Main View's page and lens; then nothing moves at the next refreshes.
func _instant_entry(label: String, enter: Callable, prepare := Callable()) -> void:
	for docks in TOGGLES:
		var case := "%s, Cmd+B %s -> %s while panned" % [label, docks[0], docks[1]]
		var view := _panned_toggle(docks[0], docks[1])
		if prepare.is_valid(): prepare.call(view)
		var before_values := _page_and_lens(view)
		var before := _world_points(view)
		enter.call(view)
		if view.overview:
			expect(false, "Cannot judge %s: Main View did not come back" % case)
			_free(view)
			continue
		var shown := [before, _world_points(view)]
		expect(_step(before, shown[1]) <= STILL_PX,
				"%s: the world does not move as Main View lands (%.3f px; before: %s; after: %s)" % [case, _step(before, shown[1]), before_values, _page_and_lens(view)])
		expect(not view._world_settle.is_empty(), "%s: the world settles into Main View (%s)" % [case, _page_and_lens(view)])
		# A refresh in Main View keeps the settle where it is.
		view.refresh()
		expect(_step(shown[1], _world_points(view)) <= STILL_PX, "%s: a refresh keeps the settle (%s)" % [case, _page_and_lens(view)])
		for frame in range(1, ZOOM_FRAMES + 1):
			view._step_world_settle(frame / float(ZOOM_FRAMES))
			shown.append(_world_points(view))
		view._end_world_settle()
		var after := _world_points(view)
		var steps := [0.0]
		for i in range(1, shown.size()): steps.append(_step(shown[i - 1], shown[i]))
		for i in range(2, steps.size()):
			var neighbour := maxf(steps[i - 1], steps[i + 1] if i + 1 < steps.size() else 0.0)
			expect(steps[i] <= HANDOFF_SPIKE * neighbour + STILL_PX,
					"%s: the world does not jump at frame %d (%.2f px, neighbours %.2f)" % [case, i - 1, steps[i], neighbour])
		expect(_step(shown[-1], after) <= STILL_PX, "%s: the settle's end does not jump (%.3f px)" % [case, _step(shown[-1], after)])
		print("%s: largest settle step %.2f px; before: %s; after: %s" % [case, steps.max(), before_values, _page_and_lens(view)])
		_settled_on_main(case, view)
		_no_second_jump(case, view, after)
		_free(view)


## Panning away mid-settle keeps the world as shown (_world_hold).
func test_panning_away_mid_settle_keeps_the_world() -> void:
	for docks in TOGGLES:
		var case := "Pan mid-settle, Cmd+B %s -> %s" % [docks[0], docks[1]]
		var view := _panned_toggle(docks[0], docks[1])
		view.show_main(false, false, true)
		if view.overview or view._world_settle.is_empty():
			expect(false, "Cannot judge %s: no settle (%s)" % [case, _page_and_lens(view)])
			_free(view)
			continue
		view._step_world_settle(STOP_FRAME / float(ZOOM_FRAMES))
		var before := _world_points(view)
		var window: Rect2 = view.host.world._sheet_window()
		var lens: Dictionary = view.world_main_frame()
		view._begin_navigation()
		var after := _world_points(view)
		var lens_after: Dictionary = view.world_main_frame()
		expect(view.overview and view._world_settle.is_empty() and view._world_hold_applies(),
				"%s: the pan ends the settle and holds the world" % case)
		expect(_step(before, after) <= STILL_PX,
				"%s: the world stays still on pan-away (%.3f px; after: %s)" % [case, _step(before, after), _page_and_lens(view)])
		expect(view.host.world._sheet_window().is_equal_approx(window)
				and Vector2(lens_after.center).is_equal_approx(lens.center)
				and is_equal_approx(float(lens_after.zoom), float(lens.zoom)),
				"%s: the sheet window and lens stay as shown (%s)" % [case, _page_and_lens(view)])
		_free(view)


func test_the_wheel_detent_lands_on_main_view_once() -> void:
	_instant_entry("Wheel detent", func(view: EntryView) -> void:
		view._magnetize_navigation(),
		func(view: EntryView) -> void:
			# Just inside the detent: the snap compares in its landing's frame.
			var landing: Dictionary = view._detent_landing()
			view.navigation_center = Vector2(landing.main.center) + Vector2(landing.shift)
			view.navigation_zoom = float(landing.main.zoom) * 0.999)


func test_the_cli_main_view_lands_once() -> void:
	_instant_entry("tiling.view main", func(view: EntryView) -> void: view.show_main(false, false, true))


## Main View of another owner's area, scaled into this window, with the
## camera held through a Cmd+B; then that owner releases the area.
func test_another_owner_releasing_a_scaled_main_view_settles_once() -> void:
	for docks in TOGGLES:
		var case := "Owner release, Cmd+B %s -> %s in its scaled Main View" % [docks[0], docks[1]]
		var view := _setup(docks[0])
		view.server_laid = true
		view.server_area = OTHER_AREA
		view.host.session_backend.owner = "other"
		view.refresh()
		view.hold_camera_docks()
		view.set_dock_insets(docks[1])
		view.set_slide_insets(null)
		view.refresh()
		if view._camera_hold.is_empty() or is_equal_approx(float(view.main_frame().zoom), 1.0):
			expect(false, "Cannot judge %s: Main View is not a held, scaled camera (zoom %.3f)" % [case, float(view.main_frame().zoom)])
			_free(view)
			continue
		var before_values := _page_and_lens(view)
		var before := _world_points(view)
		# Only the owner changes; the area stays until this window claims it.
		view.host.session_backend.owner = "none"
		view.refresh()
		var after := _world_points(view)
		print("%s: the world steps %.2f px at the release's refresh (reported); hold kept: %s; before: %s; after: %s" % [
				case, _step(before, after), not view._camera_hold.is_empty(), before_values, _page_and_lens(view)])
		expect(view.sheet_page_region().is_equal_approx(view.viewport_content_rect()),
				"%s: the page is this window's after the release (%s, docks' %s)" % [case, view.sheet_page_region(), view.viewport_content_rect()])
		_no_second_jump(case, view, after)
		_free(view)


## Fit To Main View after the panned toggle, stopped by a pan at STOP_FRAME
## (_begin_magnetic_navigation's _cancel_inspect): the world stays as shown.
func _stopped_fit(from: Vector4, to: Vector4) -> EntryView:
	var view := _panned_toggle(from, to)
	var target: Dictionary = view.main_frame()
	view._animate_fit(target.center, target.zoom, true)
	for frame in range(1, STOP_FRAME + 1): _zoom_frame(view, frame)
	view._cancel_inspect()
	return view


## The same window, tab, docks, area, size and camera, without the zoom.
func _fresh_like(view: EntryView) -> EntryView:
	var fresh := _setup(view.dock_insets)
	fresh.size = view.size
	fresh.server_area = view.server_area
	fresh.host.workspace_layout.active = view.host.workspace_layout.active
	fresh.overview = view.overview
	fresh.navigation_center = view.navigation_center
	fresh.navigation_zoom = view.navigation_zoom
	fresh.sheet_offset = view.sheet_offset
	return fresh


## The world points of _fresh_like(view), and its page and lens.
func _fresh_world(view: EntryView) -> Array:
	var fresh := _fresh_like(view)
	var shown := [_world_points(fresh), _page_and_lens(fresh)]
	_free(fresh)
	return shown


## A stopped zoom whose world a view without it would not show: otherwise
## nothing here can tell a hold that comes back.
func _judgeable(case: String, view: EntryView) -> bool:
	var fresh := _fresh_world(view)
	var apart := _step(_world_points(view), fresh[0])
	if view._world_hold_applies() and apart > STILL_PX: return true
	expect(false, "Cannot judge %s: no world held (applies %s, %.3f px from a view without the zoom)" % [case, view._world_hold_applies(), apart])
	return false


## TerminalHost's tab switch: the active tab first, then its navigation.
func _switch_tab(view: EntryView, id: int) -> void:
	view.host.workspace_layout.active = id
	view.restore_navigation(id)


func test_a_tab_switch_during_the_zoom_shows_the_next_tabs_own_world() -> void:
	for docks in TOGGLES:
		var case := "Tab switch at frame %d of a Fit To Main View, Cmd+B %s -> %s while panned" % [STOP_FRAME, docks[0], docks[1]]
		var view := _panned_toggle(docks[0], docks[1])
		var target: Dictionary = view.main_frame()
		view._animate_fit(target.center, target.zoom, true)
		for frame in range(1, STOP_FRAME + 1): _zoom_frame(view, frame)
		var before_values := _page_and_lens(view)
		# The next tab, zoomed out over the same area elsewhere.
		var center := Vector2(target.center) + Vector2(-140, 80)
		view.host.workspace_layout.tabs[1] = {"navigation": {"overview": true, "center": [center.x, center.y], "zoom": float(target.zoom)}}
		_switch_tab(view, 1)
		if not view.overview:
			expect(false, "Cannot judge %s: the next tab is not zoomed out" % case)
			_free(view)
			continue
		var fresh := _fresh_world(view)
		var apart := _step(_world_points(view), fresh[0])
		print("%s: %.2f px from the tab's own world; held %s for tab %s; before: %s; after: %s; own: %s" % [
				case, apart, view._world_hold_applies(), view._world_hold.get("tab", "-"), before_values, _page_and_lens(view), fresh[1]])
		expect(apart <= STILL_PX, "%s: the next tab shows its own world, not the zoom's (%.2f px off; after: %s; own: %s)" % [
				case, apart, _page_and_lens(view), fresh[1]])
		_free(view)


## `change` moves the view away and `undo` back; the return moves the world
## no more than the same return moves a view without the stopped zoom.
func _away_and_back(label: String, change: Callable, undo: Callable) -> void:
	for docks in TOGGLES:
		var case := "%s after a Fit To Main View stopped at frame %d, Cmd+B %s -> %s while panned" % [label, STOP_FRAME, docks[0], docks[1]]
		var view := _stopped_fit(docks[0], docks[1])
		if not _judgeable(case, view):
			_free(view)
			continue
		var held_values := _page_and_lens(view)
		var held := _world_points(view)
		change.call(view)
		view.refresh()
		var away := _world_points(view)
		var away_values := _page_and_lens(view)
		var fresh_away := _fresh_world(view)
		undo.call(view)
		view.refresh()
		var back := _world_points(view)
		var fresh_back := _fresh_world(view)
		var step := _step(away, back)
		var fresh_step := _step(fresh_away[0], fresh_back[0])
		print("%s: away %.2f px (without the zoom %.2f px from its world), back %.2f px (without the zoom %.2f px), back %.2f px off a view without it, held again %s; held: %s; away: %s; back: %s; without the zoom back: %s" % [
				case, _step(held, away), _step(away, fresh_away[0]), step, fresh_step, _step(back, fresh_back[0]),
				view._world_hold_applies(), held_values, away_values, _page_and_lens(view), fresh_back[1]])
		expect(step <= fresh_step + STILL_PX, "%s: the way back does not jump (%.2f px, %.2f px without the zoom; held again: %s)" % [
				case, step, fresh_step, view._world_hold_applies()])
		_free(view)


func test_a_resize_away_and_back_does_not_bring_the_stopped_zoom_back() -> void:
	_away_and_back("Resize to %s and back" % RESIZED,
			func(view: EntryView) -> void: view.size = RESIZED,
			func(view: EntryView) -> void: view.size = VIEWPORT)


func test_a_new_area_and_back_does_not_bring_the_stopped_zoom_back() -> void:
	_away_and_back("Area moved %s and back" % AREA_STEP,
			func(view: EntryView) -> void:
				view.server_area = Rect2(view.server_area.position + AREA_STEP, view.server_area.size - AREA_STEP),
			func(view: EntryView) -> void:
				view.server_area = Rect2(view.server_area.position - AREA_STEP, view.server_area.size + AREA_STEP))
