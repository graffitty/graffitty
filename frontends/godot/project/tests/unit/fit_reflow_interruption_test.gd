extends "res://tests/unit/test_case.gd"
## A tab switch while a fit holds its reflow or fades the held frame ends the
## fit: the overlay goes, a late `resumed` moves nothing, and no zoom, status
## strip motion or sheet offset carries over to the new tab. Switching again
## changes nothing. The status strips used to stay frozen after a switch
## during the zoom: the switch dropped the tween before cancelling it.
##
## Unit tests run before the scene tree does, so the fixture puts the fit in
## its hold and fade states by hand, wired as WorkspaceView._hold_fit_reflow
## and _animate_inspection leave them.
const View := preload("res://scenes/WorkspaceView.gd")
const Transition := preload("res://scenes/FitReflowTransition.gd")
const VIEWPORT := Vector2(1280, 790)
## The switched-to tab's saved navigation.
const SAVED := {"center": [333, 444], "zoom": .4, "overview": true}


## A 3D world's camera: it shows navigation_center at navigation_zoom and
## moves the sheet's content for a local slide.
class CameraWorld extends Node:
	var view: Control
	func slides_sheet_content() -> bool: return true
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return view.navigation_center + (fraction * VIEWPORT - VIEWPORT * .5) / view.navigation_zoom
	func sheet_window_fraction(point: Vector2) -> Vector2:
		return ((point - view.navigation_center) * view.navigation_zoom + VIEWPORT * .5) / VIEWPORT


class Host extends Node:
	var world: Node
	var pane_focus := "t1"
	var workspace_layout := preload("res://scenes/WorkspaceLayout.gd").new()
	func workspace_chrome_bottom() -> float: return 0.0


## Main View lands on `area`; navigated, the panes keep `held` when it is set
## (a Cmd+B while the fit held its reflow), as RemoteSessionBackend does.
class FittingView extends View:
	var area := Rect2()
	var held := Rect2()
	func content_rect() -> Rect2: return held if overview and held.has_area() else area
	func _apply_navigation() -> void: pass


## Overview, zoomed out; Fit to Main View holds the frame on screen for its claim.
func _holding() -> FittingView:
	var view := FittingView.new()
	view.size = VIEWPORT
	var host := Host.new()
	host.world = CameraWorld.new()
	host.world.view = view
	host.workspace_layout.ensure_terminal(1)
	host.workspace_layout.ensure_terminal(2)
	host.workspace_layout.tab(2).navigation = SAVED.duplicate()
	view.host = host
	view.overview = true
	view.area = Rect2(0, 34, 480, 860)
	view.pane_rects = {"t1": Rect2(8, 42, 464, 844)}
	view.navigation_center = Vector2(640, 420)
	view.navigation_zoom = .2857
	var layer := CanvasLayer.new()
	var transition := Transition.new()
	layer.add_child(transition)
	view._fit_reflow = transition
	transition.resumed.connect(view._animate_reflowed_fit.bind(transition, view._fit_anchor()))
	transition._held_since = Time.get_ticks_msec()
	transition.set_process(true)
	return view


## The server reflowed the claimed area; Cmd+B came after the claim, so the
## panes keep the old area while navigated. The held frame fades over the
## zoom to Main View, which follows the docks with a 3D sheet offset.
func _fade(view: FittingView) -> void:
	var transition: Control = view._fit_reflow
	transition._held_since = -1
	transition.set_process(false)
	view.held = Rect2(0, 42, 1100, 790)
	view.area = view.workspace_region().layout_rect()
	view.pane_rects = {"t1": Rect2(8, 50, 1084, 774)}
	var main := view.main_frame()
	view._begin_main_zoom(view.navigation_center, view.navigation_zoom, main.center, float(main.zoom))
	view._inspect_tween = Engine.get_main_loop().create_tween()
	view._inspect_tween.tween_interval(.3)
	view._status_motion = {"items": {}, "alpha": {}, "placements": {}, "snapshot": []}
	# One step of the zoom (_animate_inspection).
	var goal := view._main_zoom_goal()
	var camera: Vector3 = view._inspection.sample(view._main_zoom.start_center, view._main_zoom.start_zoom, goal.center, goal.zoom, .3)
	view.navigation_center = Vector2(camera.x, camera.y)
	view.navigation_zoom = camera.z
	view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
	expect(view._main_zoom.get("follows", false) and view.drawn_sheet_offset() != Vector2.ZERO,
			"Fixture: the zoom follows the docks with a sheet offset (%s)" % view.drawn_sheet_offset())


func _free(view: FittingView) -> void:
	var host: Node = view.host
	view.host = null
	host.world.free()
	host.free()
	view.free()


## The tab switch, and what must be left of the fit and its zoom.
func _switch(view: FittingView, transition: Control, label: String) -> void:
	view.restore_navigation(2)
	expect(view._fit_reflow == null, "%s: the fit ends" % label)
	expect(not transition.visible and not transition.is_processing() and transition.get_parent().is_queued_for_deletion(),
			"%s: its overlay is hidden, stops waiting for the layout and goes" % label)
	expect(view._inspect_tween == null and view._main_zoom.is_empty() and view._status_motion.is_empty(),
			"%s: no zoom or status strip motion carries over (%s)" % [label, view._status_motion])
	expect(view.sheet_offset == Vector2.ZERO and view.drawn_sheet_offset() == Vector2.ZERO,
			"%s: no sheet offset carries over (%s)" % [label, view.sheet_offset])
	expect(view.overview and view.navigation_center == Vector2(333, 444) and is_equal_approx(view.navigation_zoom, .4),
			"%s: the tab shows its saved navigation" % label)


## A late `resumed` and repeated cancels start or move nothing.
func _stays(view: FittingView, transition: Control, label: String) -> void:
	var generation: int = transition._generation
	transition.resumed.emit()
	view.restore_navigation(2)
	view._cancel_main_magnet()
	expect(view._fit_reflow == null and view._inspect_tween == null and view._main_zoom.is_empty() and view._status_motion.is_empty(),
			"%s: nothing starts again" % label)
	expect(view.navigation_center == Vector2(333, 444) and is_equal_approx(view.navigation_zoom, .4) and view.sheet_offset == Vector2.ZERO,
			"%s: the camera stays on the tab's navigation (%s x%.3f)" % [label, view.navigation_center, view.navigation_zoom])
	expect(transition._generation == generation, "%s: the ended fit is not touched again" % label)


func test_a_tab_switch_during_the_hold_ends_the_fit() -> void:
	var view := _holding()
	var transition: Control = view._fit_reflow
	var generation: int = transition._generation
	_switch(view, transition, "During the hold")
	expect(transition._generation > generation, "During the hold: the capture's pending frame is dropped")
	_stays(view, transition, "After the hold")
	_free(view)


func test_a_tab_switch_during_the_fade_ends_the_fit_and_its_zoom() -> void:
	var view := _holding()
	var transition: Control = view._fit_reflow
	_fade(view)
	var tween: Tween = view._inspect_tween
	_switch(view, transition, "During the fade")
	expect(not tween.is_valid(), "During the fade: the zoom's tween is stopped")
	_stays(view, transition, "After the fade")
	_free(view)
