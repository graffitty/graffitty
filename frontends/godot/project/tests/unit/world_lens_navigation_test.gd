extends "res://tests/unit/test_case.gd"
## A 3D world's camera while a local layout leaves Main View and returns
## with Fit To Main View (not carried: no other owner's held camera), in the
## three ways the area can return (Mode):
## - CLAIM: this window owns the area and claims the docks' area first
##   (_animate_fit: main_refit_needed). FitReflowTransition holds the frame
##   on screen until the server lays it out; the world under that frame is
##   crossfaded, so judging starts at the zoom's first step.
## - NO_CLAIM: the same window zooms without a claim (main_refit_needed is
##   false during a layout transaction or while not authoritative); the
##   server lays out the docks' area once Main View is back.
## - FIXED: the server keeps the area through Main View (Follow Server, or no
##   owner): the docks never reflow it.
## The world camera is the one TerminalWorld draws: the sheet's page on the
## wall (_sheet_window, from WorkspaceView.sheet_page_region), the camera on
## it (_camera_base_frame) and navigation's lens fitted to Main View
## (_navigation_frame, from WorkspaceView.world_main_frame). Fixed points of
## the wall and the scenery must:
## - stay put when Cmd+B shows or hides the docks while zoomed out;
## - move without a jump through the zoom: its start (release_layout and
##   _begin_main_zoom, before any tween step), every step and its landing stay
##   within HANDOFF_SPIKE times their neighbours (the rule of
##   tests/flat_3d_dock_slide_smoke.gd's handoff case);
## - rest once Main View is back, with Main View's page and lens, and leave
##   nothing held for the next time the view zooms out.
## The same holds when the zoom is interrupted: a second Cmd+B during it
## (early: its slide ends before the landing; late: after), or a pan or pinch
## that stops it (the world then stays as shown while navigating, and the
## next Fit To Main View blends from there).
## The page and the lens follow the docks' area together; one taking it
## before the other moved the world by half the docks' insets (about 70 px in
## a tall window: nav147, handoff1241).
const View := preload("res://scenes/WorkspaceView.gd")
const World := preload("res://scenes/TerminalWorld.gd")
const Motion := preload("res://scenes/CameraMotion.gd")
const VIEWPORT := Vector2(1280, 800)
const CHROME := 42.0
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom
const ZOOM_FRAMES := 18 # A Zoom To Main's 300 ms at 60 Hz.
const SLIDE_FRAMES := 12 # The docks' slide, at most 200 ms (motion::DockSlide).
const GESTURE_FRAMES := 6
const HANDOFF_SPIKE := 2.5
const STILL_PX := 0.25
# The wall the sheet lies on (16 x 10 world units, the canvas's aspect), and
# the authored eye in front of it.
const WALL_ORIGIN := Vector3(-8, 5, -20)
const WALL_U := Vector3(16, 0, 0)
const WALL_V := Vector3(0, -10, 0)
const EYE := Vector3(0.3, -0.2, 0)
# World points that never move: the wall's corners and scenery off it.
const FIXED := [Vector3(-8, 5, -20), Vector3(8, 5, -20), Vector3(-8, -5, -20), Vector3(8, -5, -20),
		Vector3(3, -2, -35), Vector3(-6, 1, -12)]


enum Mode { CLAIM, NO_CLAIM, FIXED }
const MODE_NAMES := ["claim", "no claim", "fixed area"]


## RemoteSessionBackend.content_rect: navigated, the panes stay where the
## server last laid them out (`server_area`). An owner's Main View is the
## docks' region at once; a `fixed` area stays.
class LensView extends View:
	var server_area := Rect2()
	var zooming := false
	var fixed := false
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, CHROME + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2:
		return server_area if overview or fixed else workspace_region().layout_rect()
	func _zooming_to_main() -> bool: return zooming
	func _apply_navigation() -> void: pass


class ActiveTab extends RefCounted:
	var active := 0


class LensHost extends Node:
	var workspace_view: Control
	var world: Node
	var workspace_layout := ActiveTab.new()
	var active_session_id := -1
	var pane_focus := ""


## TerminalWorld's camera math over a flat wall at the canvas's aspect.
class LensWorld extends World:
	func _sheet_size() -> Vector2: return VIEWPORT
	func _canvas_aspect() -> float: return VIEWPORT.x / VIEWPORT.y
	func _frame_aspect() -> float: return VIEWPORT.x / VIEWPORT.y
	func _saddle_uv(uv: Vector2, _inverse := false) -> Vector2: return uv


func _setup(docks: Vector4, mode: Mode) -> LensView:
	var view := LensView.new()
	view.fixed = mode == Mode.FIXED
	view.size = VIEWPORT
	view.dock_insets = docks
	var host := LensHost.new()
	var world := LensWorld.new()
	world.host = host
	world.fx_enabled = false
	host.workspace_view = view
	host.world = world
	view.host = host
	view.server_area = view.workspace_region().layout_rect()
	return view


func _free(view: LensView) -> void:
	var host: Node = view.host
	view.host = null
	var world: Node = host.world
	if is_instance_valid(world.fx_camera): world.fx_camera.free()
	world.free()
	host.free()
	view.free()


## What WorkspaceView.refresh() does in Main View.
func _refresh(view: LensView) -> Dictionary:
	var frame := view.main_frame()
	view._show_main_frame(frame)
	view._update_tile_slide(frame.get("tile_slide", false))
	return frame


## What WorkspaceView.refresh() does while navigated: a zoom that follows the
## docks shows the sheet offset and the tiles as its goal does.
func _refresh_navigated(view: LensView) -> void:
	var follows: Dictionary = view._main_zoom_goal() if view._main_zoom.get("follows", false) else {}
	view.sheet_offset = follows.get("sheet_offset", Vector2.ZERO)
	view._update_tile_slide(follows.get("tile_slide", false))


## The fixed points on screen through the world camera TerminalWorld shows:
## its sheet window fitted on the wall (_fit_uv_basis), the camera framing it,
## then navigation's lens.
func _world_points(view: LensView) -> Array:
	var world: LensWorld = view.host.world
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
		points.append(fraction * VIEWPORT)
	return points


func _step(a: Array, b: Array) -> float:
	var worst := 0.0
	for i in a.size(): worst = maxf(worst, Vector2(a[i]).distance_to(b[i]))
	return worst


## The tween's step (_animate_inspection) at `frame` of the zoom.
func _zoom_step(view: LensView, frame: int) -> void:
	var goal := view._main_zoom_goal()
	var camera: Vector3 = view._inspection.sample(view._main_zoom.start_center, view._main_zoom.start_zoom,
			goal.center, goal.zoom, frame / float(ZOOM_FRAMES))
	view.navigation_center = Vector2(camera.x, camera.y)
	view.navigation_zoom = camera.z
	view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
	view._main_zoom.weight = view._inspection.weight(frame / float(ZOOM_FRAMES))


## Fit To All Panes left Main View at `docks`; with `toggle`, Cmd+B then
## reserved `to` while zoomed out. Returns the frames shown.
func _zoomed_out(view: LensView, label: String, to: Vector4, toggle: bool, start_zoom: float) -> Array:
	var main := _refresh(view)
	view.overview = true
	view.sheet_offset = Vector2.ZERO
	view._shown_main = {}
	view.navigation_center = Vector2(main.center) + Vector2(40, -25)
	view.navigation_zoom = float(main.zoom) * start_zoom
	var shown := [_world_points(view)]
	if not toggle: return shown
	# ListDockSpace: hold, reserve, then slide from the old edges.
	var from := view.dock_insets
	view.hold_camera_docks()
	view.set_dock_insets(to)
	for frame in range(1, SLIDE_FRAMES + 2):
		var s := minf(float(frame) / SLIDE_FRAMES, 1.0)
		view.set_slide_insets(from.lerp(to, s * s * (3.0 - 2.0 * s)) if frame <= SLIDE_FRAMES else null)
		_refresh_navigated(view)
		shown.append(_world_points(view))
	var moved := 0.0
	for i in range(1, shown.size()): moved = maxf(moved, _step(shown[0], shown[i]))
	expect(moved <= STILL_PX, "%s: Cmd+B while zoomed out keeps the world (%.3f px)" % [label, moved])
	return shown


## Fit To Main View as _animate_fit starts it: Main View takes the docks'
## area (release_layout); a CLAIM first holds the frame until the server lays
## it out, and the zoom starts from the camera on screen
## (_animate_reflowed_fit). Appends the frames shown; returns the steps the
## held frame crossfades (not judged).
func _start_fit(view: LensView, mode: Mode, shown: Array) -> Array:
	var before: Dictionary = view._world_page_and_lens()
	view._camera_docks.release_layout()
	var crossfaded := []
	if mode == Mode.CLAIM and view._landing_content_rect() != view.content_rect():
		view.server_area = view.workspace_region().layout_rect()
		_refresh_navigated(view)
		shown.append(_world_points(view))
		crossfaded = [shown.size() - 1, shown.size()]
	else:
		view._world_before_main = before
	var target := view.main_frame()
	view._begin_main_zoom(view.navigation_center, view.navigation_zoom, target.center, float(target.zoom))
	view._world_before_main = {}
	view.zooming = true
	# The frame the zoom starts in, before its tween's first step.
	_refresh_navigated(view)
	shown.append(_world_points(view))
	return crossfaded


## The zoom's frames, each refitting the page as sync_sheet_window does. A
## second Cmd+B at frame `press` (> 0) reserves `back`, its slide running to
## its end, also after the landing. A pan or pinch (`gesture`) at frame
## `cancel` (> 0) stops the zoom and moves the camera for GESTURE_FRAMES.
## Returns the landing's index in `shown`, or -1 when stopped.
func _run_zoom(view: LensView, shown: Array, press := 0, back := Vector4.ZERO, cancel := 0, gesture := "") -> int:
	var landing := -1
	var stopped := false
	var slide_from := view.dock_insets
	var slide_end := press + SLIDE_FRAMES if press > 0 else 0
	var last := maxi(cancel + GESTURE_FRAMES if cancel > 0 else ZOOM_FRAMES, slide_end + 1) + 2
	for frame in range(1, last + 1):
		if frame == press:
			view.hold_camera_docks()
			view.set_dock_insets(back)
		if press > 0 and frame >= press and frame <= slide_end:
			var s := float(frame - press) / SLIDE_FRAMES
			view.set_slide_insets(slide_from.lerp(back, s * s * (3.0 - 2.0 * s)))
		elif press > 0 and frame == slide_end + 1:
			view.set_slide_insets(null)
		if frame == cancel and landing < 0:
			# The gesture's first event stops the zoom (_begin_magnetic_navigation).
			view.zooming = false
			view._cancel_main_magnet()
			stopped = true
		if stopped:
			if frame < cancel + GESTURE_FRAMES:
				if gesture == "pinch": view.navigation_zoom *= 1.02
				else: view.navigation_center += Vector2(6, 4) / view.navigation_zoom
			_refresh_navigated(view)
		elif landing < 0:
			_zoom_step(view, frame)
			if frame < ZOOM_FRAMES:
				_refresh_navigated(view)
			else:
				# The tween finishes: _finish_inspection, then show_main; the
				# server lays the panes out in Main View's area.
				view.zooming = false
				view._main_zoom = {}
				view.overview = false
				_refresh(view)
				landing = shown.size()
		else:
			_refresh(view)
		shown.append(_world_points(view))
	return landing


## No step from `from` on jumps: each stays within HANDOFF_SPIKE times its
## larger neighbour, the crossfaded steps aside.
func _expect_smooth(label: String, shown: Array, from: int, crossfaded: Array, landing: int) -> void:
	var steps := [0.0]
	for i in range(1, shown.size()): steps.append(_step(shown[i - 1], shown[i]))
	for i in crossfaded:
		if i < steps.size():
			print("%s: under the claim's held frame the world moves %.2f px (crossfaded, not judged)" % [label, steps[i]])
			steps[i] = 0.0
	for i in range(from + 1, steps.size()):
		if i in crossfaded: continue
		var neighbour := maxf(steps[i - 1] if i - 1 > from else 0.0, steps[i + 1] if i + 1 < steps.size() else 0.0)
		var what := "its landing" if i == landing else "frame %d" % (i - from)
		expect(steps[i] <= HANDOFF_SPIKE * neighbour + STILL_PX,
				"%s: the world does not jump at %s of Fit To Main View (%.2f px, neighbours %.2f)" % [label, what, steps[i], neighbour])


## Main View is back at rest: the world stays, framed by Main View's page and
## lens, and zooming out again holds nothing over.
func _expect_main_view(label: String, view: LensView, shown: Array) -> void:
	expect(not view.overview, "%s: fixture: Main View is back" % label)
	var settled := _step(shown[-2], shown[-1])
	expect(settled <= STILL_PX, "%s: the world rests once Main View is back (%.3f px)" % [label, settled])
	var main := view.main_frame()
	var lens := view.world_main_frame()
	expect(view.sheet_page_region().is_equal_approx(view.viewport_content_rect()),
			"%s: Main View measures the page against the docks' area (%s, docks' %s)" % [label, view.sheet_page_region(), view.viewport_content_rect()])
	expect(Vector2(lens.center).is_equal_approx(main.center) and is_equal_approx(float(lens.zoom), float(main.zoom)),
			"%s: Main View fits the lens to its own frame (%s, Main View %s)" % [label, lens, main])
	expect(view.navigation_center.is_equal_approx(main.center) and is_equal_approx(view.navigation_zoom, float(main.zoom)),
			"%s: the camera lands on Main View" % label)
	view.overview = true
	expect(view.sheet_page_region().is_equal_approx(view._layout_region().rect()),
			"%s: zoomed out again, the page is the layout's area (%s)" % [label, view.sheet_page_region()])
	view.overview = false


func _zoomed_out_and_back(mode: Mode, from: Vector4, to: Vector4, toggle: bool, start_zoom: float) -> void:
	var label := "%s %s, zoom %.2f%s" % [MODE_NAMES[mode], from, start_zoom, ", Cmd+B to %s while zoomed out" % to if toggle else ""]
	var view := _setup(from, mode)
	var shown := _zoomed_out(view, label, to, toggle, start_zoom)
	var start := shown.size() - 1
	var crossfaded := _start_fit(view, mode, shown)
	var landing := _run_zoom(view, shown)
	_expect_smooth(label, shown, start, crossfaded, landing)
	_expect_main_view(label, view, shown)
	_free(view)


## Cmd+B while zoomed out, Fit To Main View, then Cmd+B again at `press`.
func _toggled_back_during_the_fit(mode: Mode, from: Vector4, to: Vector4, press: int, start_zoom: float) -> void:
	var label := "%s %s to %s and back at zoom frame %d, zoom %.2f" % [MODE_NAMES[mode], from, to, press, start_zoom]
	var view := _setup(from, mode)
	var shown := _zoomed_out(view, label, to, true, start_zoom)
	var start := shown.size() - 1
	var crossfaded := _start_fit(view, mode, shown)
	var landing := _run_zoom(view, shown, press, from)
	expect(landing > 0, "%s: fixture: the zoom lands" % label)
	_expect_smooth(label, shown, start, crossfaded, landing)
	_expect_main_view(label, view, shown)
	_free(view)


## Cmd+B while zoomed out, Fit To Main View, a pan or pinch at `cancel`, then
## Fit To Main View again.
func _stopped_during_the_fit(mode: Mode, from: Vector4, to: Vector4, cancel: int, gesture: String, start_zoom: float) -> void:
	var label := "%s %s to %s, a %s at zoom frame %d, zoom %.2f" % [MODE_NAMES[mode], from, to, gesture, cancel, start_zoom]
	var view := _setup(from, mode)
	var shown := _zoomed_out(view, label, to, true, start_zoom)
	var start := shown.size() - 1
	var crossfaded := _start_fit(view, mode, shown)
	var landing := _run_zoom(view, shown, 0, Vector4.ZERO, cancel, gesture)
	expect(landing < 0 and view.overview, "%s: fixture: the gesture stopped the zoom" % label)
	crossfaded += _start_fit(view, mode, shown)
	landing = _run_zoom(view, shown)
	_expect_smooth(label, shown, start, crossfaded, landing)
	_expect_main_view(label, view, shown)
	_free(view)


func test_fit_to_main_view_moves_the_world_without_a_jump() -> void:
	for mode in [Mode.NO_CLAIM, Mode.FIXED]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for start_zoom in [.85, 1.3]:
				_zoomed_out_and_back(mode, docks[0], docks[1], false, start_zoom)


func test_docks_toggled_while_zoomed_out_keep_the_world_through_fit_to_main_view() -> void:
	for mode in [Mode.CLAIM, Mode.NO_CLAIM, Mode.FIXED]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for start_zoom in [.85, 1.3]:
				_zoomed_out_and_back(mode, docks[0], docks[1], true, start_zoom)


func test_a_second_cmd_b_during_the_fit_keeps_the_world() -> void:
	for mode in [Mode.CLAIM, Mode.NO_CLAIM, Mode.FIXED]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for press in [4, 14]:
				_toggled_back_during_the_fit(mode, docks[0], docks[1], press, .85)


## A Cmd+B in the zoom's last frames: what is left of the blend into Main
## View's page and lens takes those frames. Main View's own page and lens
## follow the docks' slide without a step for an area this window lays out,
## so nothing may jump there. A FIXED area is left out: Main View itself
## measures its page against the docks' new area at once on Cmd+B.
func test_a_late_cmd_b_during_the_fit_keeps_the_world() -> void:
	for mode in [Mode.CLAIM, Mode.NO_CLAIM]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for press in [16, 17]:
				for start_zoom in [.85, 1.3]:
					_toggled_back_during_the_fit(mode, docks[0], docks[1], press, start_zoom)


func test_a_pan_or_pinch_stopping_the_fit_keeps_the_world() -> void:
	for mode in [Mode.CLAIM, Mode.NO_CLAIM, Mode.FIXED]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for gesture in ["pan", "pinch"]:
				_stopped_during_the_fit(mode, docks[0], docks[1], 8, gesture, .85)
