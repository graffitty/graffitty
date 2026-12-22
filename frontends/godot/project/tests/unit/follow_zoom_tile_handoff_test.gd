extends "res://tests/unit/test_case.gd"
## Cmd+B while zoomed out, Fit To Main View, then a second Cmd+B during its
## zoom (the zoom then follows the docks): the panes' corners, near and far,
## never jump, in either order of the slide's end and the zoom's landing,
## and Main View lands as it was before the round trip.
##
## In a 3D world the tiles slide into Main View's landing area while the
## camera rests (tile_slide). When the slide ended first, the zoom used to
## drop the tiles back to the held area's layout at its own size under a
## sheet offset: the far corners jumped (58 px in interrupt167's tall window,
## the docks' width here) and jumped back on landing (60 px). Real window:
## tests/flat_3d_dock_slide_interrupt_smoke.gd's interrupt-toggle.
const View := preload("res://scenes/WorkspaceView.gd")
const VIEWPORT := Vector2(1280, 790)
const CHROME := 42.0
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom
const GAP := 8.0
const ZOOM_FRAMES := 18 # A Zoom To Main's 300 ms at 60 Hz.
const SLIDE_FRAMES := 12 # The docks' slide, at most 200 ms (motion::DockSlide).
const HANDOFF_SPIKE := 2.5
## Below this a step is not a jump: two layouts of one area may round a
## tile edge differently.
const JUMP_FLOOR_PX := 1.0
const STILL_PX := 0.25


## RemoteSessionBackend.content_rect for a window that owns its area:
## navigated, the area the server laid out (`server_area`); Main View, the
## docks' region.
class FollowView extends View:
	var server_area := Rect2()
	var zooming := false
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, CHROME + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2:
		return server_area if overview else workspace_region().layout_rect()
	func _zooming_to_main() -> bool: return zooming
	func _apply_navigation() -> void: pass


## A 3D world's sheet, drawn through the navigation camera.
class SheetWorld extends Node:
	var view: Control
	func slides_sheet_content() -> bool: return true
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return view.navigation_center + (fraction * VIEWPORT - VIEWPORT * .5) / view.navigation_zoom
	func sheet_window_fraction(point: Vector2) -> Vector2:
		return ((point - view.navigation_center) * view.navigation_zoom + VIEWPORT * .5) / VIEWPORT


class ActiveTab extends RefCounted:
	var active := 0


class FollowHost extends Node:
	var world: Node
	var workspace_layout := ActiveTab.new()


## Layout.arrange for two tiles side by side, GAP apart, over content_rect().
func _lay_out(view: FollowView) -> void:
	var area := view.content_rect()
	var half := floorf((area.size.x - GAP) * .5)
	view.pane_rects.clear()
	view.pane_rects["t1"] = Rect2(area.position, Vector2(half, area.size.y))
	view.pane_rects["t2"] = Rect2(area.position + Vector2(half + GAP, 0), Vector2(area.size.x - half - GAP, area.size.y))


## WorkspaceView.refresh(): Main View's camera, or a zoom following the docks
## showing its goal's sheet offset and tiles; then the layout and the tiles.
func _refresh(view: FollowView) -> void:
	var sliding := false
	if not view.overview:
		var frame := view.main_frame()
		view._show_main_frame(frame)
		sliding = frame.get("tile_slide", false)
	else:
		var goal: Dictionary = view._main_zoom_goal() if view._main_zoom.get("follows", false) else {}
		view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
		sliding = goal.get("tile_slide", false)
	_lay_out(view)
	view._update_tile_slide(sliding)


## Both panes' top-left and bottom-right corners on screen, as drawn.
func _corners(view: FollowView) -> Array:
	var points := []
	for key in ["t1", "t2"]:
		var rect: Rect2 = view.shown_rect(key)
		points.append(view.view_point(rect.position))
		points.append(view.view_point(rect.end))
	return points


func _step(a: Array, b: Array) -> float:
	var worst := 0.0
	for i in a.size(): worst = maxf(worst, Vector2(a[i]).distance_to(b[i]))
	return worst


## The tween's step (_animate_inspection) at `frame` of the zoom.
func _zoom_step(view: FollowView, frame: int) -> void:
	var goal := view._main_zoom_goal()
	var camera: Vector3 = view._inspection.sample(view._main_zoom.start_center, view._main_zoom.start_zoom,
			goal.center, goal.zoom, frame / float(ZOOM_FRAMES))
	view.navigation_center = Vector2(camera.x, camera.y)
	view.navigation_zoom = camera.z
	view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)


## The round trip with the second Cmd+B at zoom frame `press`.
func _round_trip(from: Vector4, to: Vector4, press: int, start_zoom: float) -> void:
	var slide_end := press + SLIDE_FRAMES
	var label := "%s to %s and back at zoom frame %d (the slide ends %s the zoom lands), zoom %.2f" % [
			from, to, press, "before" if slide_end < ZOOM_FRAMES else "after", start_zoom]
	var view := FollowView.new()
	view.size = VIEWPORT
	view.dock_insets = from
	var host := FollowHost.new()
	var world := SheetWorld.new()
	world.view = view
	host.world = world
	view.host = host
	view._main_tiles.assign(["t1", "t2"])
	view.server_area = view.workspace_region().layout_rect()
	_refresh(view)
	var main := view.main_frame()
	var before := _corners(view)
	# Fit To All Panes, then Cmd+B while zoomed out: the layout keeps its area.
	view.overview = true
	view.sheet_offset = Vector2.ZERO
	view._shown_main = {}
	view.navigation_center = Vector2(main.center) + Vector2(40, -25)
	view.navigation_zoom = float(main.zoom) * start_zoom
	view.hold_camera_docks()
	view.set_dock_insets(to)
	view.set_slide_insets(null)
	_refresh(view)
	# Fit To Main View: Main View takes the docks' area, claimed under a held
	# frame; the server lays it out; the zoom starts from the camera on screen.
	view._camera_docks.release_layout()
	view.server_area = view.workspace_region().layout_rect()
	_refresh(view)
	var target := view.main_frame()
	view._begin_main_zoom(view.navigation_center, view.navigation_zoom, target.center, float(target.zoom))
	view.zooming = true
	var shown := [_corners(view)]
	var landing := -1
	for frame in range(1, maxi(ZOOM_FRAMES, slide_end + 1) + 3):
		if frame == press:
			# ListDockSpace: hold, reserve, then slide from the old edges.
			view.hold_camera_docks()
			view.set_dock_insets(from)
		if frame >= press and frame <= slide_end:
			var s := float(frame - press) / SLIDE_FRAMES
			view.set_slide_insets(to.lerp(from, s * s * (3.0 - 2.0 * s)))
		elif frame == slide_end + 1:
			view.set_slide_insets(null)
		if frame <= ZOOM_FRAMES:
			_zoom_step(view, frame)
			if frame == ZOOM_FRAMES:
				# _finish_inspection, then show_main.
				view.zooming = false
				view._main_zoom = {}
				view.overview = false
				landing = shown.size()
		_refresh(view)
		shown.append(_corners(view))
	expect(not view.overview and view.dock_insets == from, "%s: fixture: Main View is back with the docks as they were" % label)
	var steps := [0.0]
	for i in range(1, shown.size()): steps.append(_step(shown[i - 1], shown[i]))
	for i in range(1, steps.size()):
		var neighbour := maxf(steps[i - 1], steps[i + 1] if i + 1 < steps.size() else 0.0)
		var what := "its landing" if i == landing else "the slide's end" if i == press + SLIDE_FRAMES + 1 else "frame %d" % i
		expect(steps[i] <= HANDOFF_SPIKE * neighbour + JUMP_FLOOR_PX,
				"%s: no pane corner jumps at %s (%.2f px, neighbours %.2f)" % [label, what, steps[i], neighbour])
	var off := _step(before, shown[-1])
	expect(off <= STILL_PX, "%s: the panes land where they were before the round trip (%.3f px; %s, were %s)" % [label, off, shown[-1], before])
	view.host = null
	world.free()
	host.free()
	view.free()


## The slide ends first (pressed early), and last (pressed late).
func test_a_second_cmd_b_during_the_fit_keeps_the_panes_corners() -> void:
	for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		for press in [2, 12]:
			for start_zoom in [.85, 1.3]:
				_round_trip(docks[0], docks[1], press, start_zoom)
