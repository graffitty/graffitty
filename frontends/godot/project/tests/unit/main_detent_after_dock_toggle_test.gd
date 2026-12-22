extends "res://tests/unit/test_case.gd"
## A wheel or trackpad zoom back into Main View after Cmd+B in Overview.
##
## Navigated, the panes keep the area applied before the toggle; the snap
## shows Main View of the docks' new area. The detent compared with Main View
## of the held area instead, so a zoom to where Main View lands never snapped,
## and a snap near the held area's fit jumped (hide: corner 155 px, scale
## 1.05 to 1; show: 86 px, scale .72 to 1). GPUI: framing.rs
## detent_landing_area. Explicit Zoom To Main: dock_slide_frame_test.gd.
const View := preload("res://scenes/WorkspaceView.gd")
const Region := preload("res://scenes/WorkspaceRegion.gd")
const VIEWPORT := Vector2(1280, 790)
const CHROME := 42.0
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom
# scene-core main_detent: DETENT_ZOOM_BAND[0], DETENT_POSITION_BAND[0].
const ENTER_ZOOM := .05
const ENTER_POSITION := .035
const WHEEL_STEP := 1.15 # WHEEL_ZOOM_STEP


static func _docks_region(docks: Vector4) -> RefCounted:
	var region := Region.new()
	region.configure(VIEWPORT, Vector4(docks.x, CHROME + docks.z, docks.y, docks.w))
	return region


## A window that owns its tab's area (RemoteSessionBackend.content_rect):
## navigated it cannot fit, so the panes keep the area the server last
## applied; Main View offers window_fit_rect(), which a navigated Cmd+B holds
## (CameraDockHold). The server never reflows here.
class DetentView extends View:
	var server_area := Rect2()
	var applied := 0
	## [navigation_center, navigation_zoom, layout area offered] at each snap.
	var snaps := []
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, 42 + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2: return server_area if overview else window_fit_rect()
	func begin_navigation_render() -> void: pass
	func _apply_navigation() -> void: applied += 1
	## show_main(), without saving navigation or settling a world's camera.
	func show_main(_preserve_fit := false, _keep_magnet := false, _settle_world := false) -> void:
		snaps.append([navigation_center, navigation_zoom, window_fit_rect()])
		_cancel_inspect()
		overview = false
		_show_main_frame(main_frame())


class Drag extends RefCounted:
	var drag := {}


class ActiveTab extends RefCounted:
	var active := 0


class Host extends Node:
	var world: Node
	var workspace_layout := ActiveTab.new()
	var application := Drag.new()


## Shows navigation_center at navigation_zoom, as the navigation camera and
## Main View's resting camera do. `sheet`: a 3D world.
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


## Main View (`from` docks), then Overview at `zoom` around `center`, then
## Cmd+B to `to`, as ListDockSpace does.
func _navigated_toggle(sheet: bool, from: Vector4, to: Vector4, center: Vector2, zoom: float) -> DetentView:
	var view := DetentView.new()
	view.size = VIEWPORT
	view.dock_insets = from
	var host := Host.new()
	var world := CameraWorld.new()
	world.view = view
	world.sheet = sheet
	host.world = world
	view.host = host
	view.server_area = _docks_region(from).layout_rect()
	view._show_main_frame(view.main_frame())
	view.overview = true
	view.sheet_offset = Vector2.ZERO
	view._shown_main = {}
	view.navigation_center = center
	view.navigation_zoom = zoom
	view.hold_camera_docks()
	view.set_dock_insets(to)
	view.set_slide_insets(null)
	return view


func _free(view: DetentView) -> void:
	var host: Node = view.host
	view.host = null
	host.world.free()
	host.free()
	view.free()


## Main View as it lands after the toggle, in the held area's frame: the
## layout keeps each pane's place from its area's corner.
func _landing(from: Vector4, to: Vector4) -> Dictionary:
	var region := _docks_region(to)
	var held: Rect2 = _docks_region(from).layout_rect()
	var landing: Rect2 = region.layout_rect()
	var fit: Dictionary = region.fit(landing)
	return {"center": Vector2(fit.center) + held.position - landing.position, "zoom": float(fit.zoom)}


## A camera at `zoom` on the line a zoom about screen point `at` takes to
## `goal`.
func _on_path(goal: Dictionary, at: Vector2, zoom: float) -> Vector2:
	var fixed: Vector2 = Vector2(goal.center) + (at - VIEWPORT * .5) / float(goal.zoom)
	return fixed - (at - VIEWPORT * .5) / zoom


## Where the panes' area corner draws, and at what scale.
func _drawn(view: DetentView) -> Array:
	var corner := view.content_rect().position
	var at := view.view_point(corner)
	return [at, (view.view_point(corner + Vector2(100, 0)) - at).x / 100.0]


## Each snap compared the camera with Main View as it lands, kept the layout
## hold until then, and showed that Main View in place.
func _check_snaps(view: DetentView, label: String, from: Vector4, to: Vector4) -> void:
	var landing := _landing(from, to)
	var band := minf(VIEWPORT.x, VIEWPORT.y) * ENTER_POSITION
	for snap in view.snaps:
		expect(absf(float(snap[1]) - landing.zoom) <= ENTER_ZOOM and Vector2(snap[0]).distance_to(landing.center) <= band,
				"%s: the detent snaps only near Main View as it lands (%s at %.4f, lands %s at %.4f)" % [
					label, snap[0], snap[1], landing.center, landing.zoom])
		expect(Rect2(snap[2]) == _docks_region(from).layout_rect(), "%s: the layout keeps the held area until the snap (%s)" % [label, snap[2]])
	if view.snaps.is_empty(): return
	var drawn := _drawn(view)
	var corner := Vector2(to.x, CHROME + to.z)
	expect(not view.overview and Vector2(drawn[0]).distance_to(corner) < .01 and is_equal_approx(float(drawn[1]), 1.0),
			"%s: Main View shows at %s, scale 1 (%s, %.4f)" % [label, corner, drawn[0], drawn[1]])
	expect(view.content_rect() == _docks_region(to).layout_rect(), "%s: Main View lays out the docks' area" % label)
	expect(view.sheet_offset == Vector2.ZERO, "%s: the sheet rests" % label)


## Cmd+wheel: one notch from a notch below Main View's zoom, about a point off
## centre, ends on Main View as it lands. The detent must catch it there.
func test_a_wheel_notch_to_main_view_snaps_where_it_lands() -> void:
	for sheet in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			var from: Vector4 = docks[0]
			var to: Vector4 = docks[1]
			var label := "wheel %s %s to %s" % ["3D" if sheet else "Flat", from, to]
			var landing := _landing(from, to)
			var at := Vector2(900, 500)
			var zoom: float = landing.zoom / WHEEL_STEP
			var view := _navigated_toggle(sheet, from, to, _on_path(landing, at, zoom), zoom)
			view.wheel_zoom(1.0, at)
			for frame in 120:
				if not view._main_nav.wheel_active(): break
				view._advance_wheel_zoom(1.0 / 60.0)
			expect(not view._main_nav.wheel_active(), "%s: the notch settles" % label)
			expect(view.snaps.size() == 1, "%s: the settled notch snaps to Main View once (%d)" % [label, view.snaps.size()])
			_check_snaps(view, label, from, to)
			_free(view)


## A trackpad pinch toward Main View as it lands: it snaps on the way, once in
## the band. Lifting the fingers there leaves Main View.
func test_a_pinch_to_main_view_snaps_where_it_lands() -> void:
	for sheet in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			var from: Vector4 = docks[0]
			var to: Vector4 = docks[1]
			var label := "pinch %s %s to %s" % ["3D" if sheet else "Flat", from, to]
			var landing := _landing(from, to)
			var at := Vector2(900, 500)
			var zoom: float = landing.zoom * .6
			var view := _navigated_toggle(sheet, from, to, _on_path(landing, at, zoom), zoom)
			var factor := pow(1.0 / .6, 1.0 / 24.0)
			for step in 24:
				view.pinch_workspace(at, at, factor)
				if not view.snaps.is_empty(): break
			expect(view.snaps.size() == 1, "%s: the pinch snaps to Main View (%d)" % [label, view.snaps.size()])
			_check_snaps(view, label, from, to)
			_free(view)


## A pinch that ends on the held area's fit, where Main View no longer lands:
## a snap there would jump to the docks' area.
func test_a_pinch_to_the_held_areas_fit_does_not_snap() -> void:
	for sheet in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			var from: Vector4 = docks[0]
			var to: Vector4 = docks[1]
			var label := "held fit %s %s to %s" % ["3D" if sheet else "Flat", from, to]
			var stale: Dictionary = _docks_region(to).fit(_docks_region(from).layout_rect())
			var at := Vector2(900, 500)
			var zoom: float = float(stale.zoom) * .6
			var view := _navigated_toggle(sheet, from, to, _on_path(stale, at, zoom), zoom)
			var factor := pow(1.0 / .6, 1.0 / 24.0)
			for step in 24:
				view.pinch_workspace(at, at, factor)
			expect(Vector2(view.navigation_center).distance_to(stale.center) < .5 or not view.snaps.is_empty(),
					"%s: fixture: the pinch ends on the held area's fit" % label)
			_check_snaps(view, label, from, to)
			_free(view)
