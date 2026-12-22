extends "res://tests/unit/test_case.gd"
## Leaving Main View before the server applies the area this window drives.
##
## After Cmd+B in Overview a wheel or pinch snaps into Main View, which lays
## the panes out in the docks' new area at once and claims it. A gesture that
## leaves again before the reply is navigated: RemoteSessionBackend then lays
## out the area the server last applied. The camera kept its place against
## the panes as Main View laid them out, so the next refresh moved them by the
## two areas' corner step (hide docks: 308 px), and again when the reply came.
## Each refresh must keep the corner on screen: while the reply is pending, on
## a late reply, when another owner's area wins, and when none comes. The fix
## only moves the camera; it sends nothing (avoid new owner requests).
## Snap: main_detent_after_dock_toggle_test.gd.
const View := preload("res://scenes/WorkspaceView.gd")
const VIEWPORT := Vector2(1280, 790)
const CHROME := 42.0
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom


static func _docks_region(docks: Vector4) -> RefCounted:
	var region := preload("res://scenes/WorkspaceRegion.gd").new()
	region.configure(VIEWPORT, Vector4(docks.x, CHROME + docks.z, docks.y, docks.w))
	return region


## RemoteSessionBackend.content_rect for a window that drives its tab's area:
## Main View lays out window_fit_rect() (held by a navigated Cmd+B), Overview
## the area the server last applied (`server_area`), which only a reply
## changes here.
class ReplyView extends View:
	var server_area := Rect2()
	var snaps := 0
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, 42 + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2: return server_area if overview else window_fit_rect()
	func begin_navigation_render() -> void: pass
	func _apply_navigation() -> void: pass
	## show_main(), without saving navigation or settling a world's camera.
	func show_main(_preserve_fit := false, _keep_magnet := false, _settle_world := false) -> void:
		snaps += 1
		_cancel_inspect()
		overview = false
		_show_main_frame(main_frame())


class Drag extends RefCounted:
	var drag := {}


class ActiveTab extends RefCounted:
	var active := 0
	func tab(_id: int) -> Dictionary: return {}


class Backend extends RefCounted:
	pass


class Host extends Node:
	var world: Node
	var workspace_layout := ActiveTab.new()
	var application := Drag.new()
	var session_backend := Backend.new()


## Shows navigation_center at navigation_zoom. `sheet`: a 3D world.
class CameraWorld extends Node:
	var view: Control
	var sheet := false
	var fly_dur := 0.0
	var tab_fx_t := -1.0
	func slides_sheet_content() -> bool: return sheet
	func _apply_camera_fx() -> void: pass
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return view.navigation_center + (fraction * VIEWPORT - VIEWPORT * .5) / view.navigation_zoom
	func sheet_window_fraction(point: Vector2) -> Vector2:
		return ((point - view.navigation_center) * view.navigation_zoom + VIEWPORT * .5) / VIEWPORT


## What refresh() does with the camera before laying the panes out.
func _refresh(view: ReplyView) -> void:
	view._keep_laid_corner()
	if not view.overview: view._show_main_frame(view.main_frame())


## The corner of the panes as the last refresh laid them out, on screen.
func _drawn(view: ReplyView) -> Vector2:
	return view.view_point(Vector2(view._laid_corner[2]))


## Main View (`from` docks); Overview; Cmd+B to `to`; a pinch
## back that snaps into Main View, which lays out the docks' new area.
func _snapped(sheet: bool, from: Vector4, to: Vector4) -> ReplyView:
	var view := ReplyView.new()
	view.size = VIEWPORT
	view.dock_insets = from
	var host := Host.new()
	var world := CameraWorld.new()
	world.view = view
	world.sheet = sheet
	host.world = world
	view.host = host
	view.server_area = _docks_region(from).layout_rect()
	_refresh(view)
	var at := Vector2(900, 500)
	view.overview = true
	view.sheet_offset = Vector2.ZERO
	view._shown_main = {}
	_refresh(view)
	view.hold_camera_docks()
	view.set_dock_insets(to)
	view.set_slide_insets(null)
	_refresh(view)
	# Toward Main View as it lands (see main_detent_after_dock_toggle_test).
	var landing: Dictionary = _docks_region(to).fit(_docks_region(to).layout_rect())
	var held: Rect2 = _docks_region(from).layout_rect()
	var target: Vector2 = Vector2(landing.center) + held.position - _docks_region(to).layout_rect().position
	var fixed: Vector2 = target + (at - VIEWPORT * .5) / float(landing.zoom)
	view.navigation_zoom = float(landing.zoom) * .9
	view.navigation_center = fixed - (at - VIEWPORT * .5) / view.navigation_zoom
	_refresh(view)
	for step in 12:
		view.pinch_workspace(at, at, pow(1.0 / .9, 1.0 / 12.0))
		if view.snaps > 0: break
	_refresh(view)
	return view


func _free(view: ReplyView) -> void:
	var host: Node = view.host
	view.host = null
	host.world.free()
	host.free()
	view.free()


## Leave Main View with a pinch or a Cmd+wheel step, refresh while the reply
## is pending, then the reply: the area applied late, another owner's area,
## or none. The panes' corner stays where the gesture left it every time.
func test_leaving_main_view_before_its_area_applies_keeps_the_corner() -> void:
	for sheet in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for gesture in ["pinch", "zoom"]:
				for reply in ["late", "other owner", "none"]:
					var from: Vector4 = docks[0]
					var to: Vector4 = docks[1]
					var label := "%s %s to %s, %s out, reply: %s" % ["3D" if sheet else "Flat", from, to, gesture, reply]
					var view := _snapped(sheet, from, to)
					var driven: Rect2 = _docks_region(to).layout_rect()
					expect(view.snaps > 0 and not view.overview and view._laid_corner[2] == driven.position,
							"%s: fixture: the pinch snapped into Main View of the docks' area" % label)
					var at := Vector2(700, 300)
					match gesture:
						"pinch": view.pinch_workspace(at, at, .8)
						"zoom": view.zoom_workspace(.8, at)
					expect(view.overview, "%s: fixture: the gesture leaves Main View" % label)
					var left := _drawn(view)
					var step := (view.server_area.position - driven.position) * view.navigation_zoom
					expect(step.length() > 100, "%s: fixture: the areas' corners are %s apart on screen" % [label, step])
					# Remote pending: any refresh before the reply.
					for pending in 2:
						_refresh(view)
						expect(_drawn(view).distance_to(left) < .01, "%s: pending refresh %d keeps the corner at %s, not %s" % [
							label, pending + 1, left, _drawn(view)])
					match reply:
						"late": view.server_area = driven
						"other owner": view.server_area = Rect2(120, 90, 1000, 640)
					_refresh(view)
					expect(_drawn(view).distance_to(left) < .01, "%s: the reply keeps the corner at %s, not %s" % [label, left, _drawn(view)])
					_refresh(view)
					expect(_drawn(view).distance_to(left) < .01, "%s: later refreshes keep it" % label)
					_free(view)


## Main View frames its own area; a navigated tab change or another session
## starts from that tab's saved view, never shifted by this one's corner.
func test_main_view_and_another_tab_never_shift_the_camera() -> void:
	var view := _snapped(false, DOCKS, Vector4.ZERO)
	var main := view.main_frame()
	view.server_area = Rect2(120, 90, 1000, 640)
	_refresh(view)
	expect(Vector2(main.center).is_equal_approx(view.navigation_center), "Main View keeps its own frame")
	view.pinch_workspace(Vector2(700, 300), Vector2(700, 300), .8)
	var center := view.navigation_center
	view.host.workspace_layout.active = 1
	view.server_area = _docks_region(DOCKS).layout_rect()
	expect(not view._keep_laid_corner() and view.navigation_center == center, "Another tab is not shifted")
	view.host.session_backend = Backend.new()
	view.server_area = Rect2(120, 90, 1000, 640)
	expect(not view._keep_laid_corner() and view.navigation_center == center, "Another session is not shifted")
	_free(view)
