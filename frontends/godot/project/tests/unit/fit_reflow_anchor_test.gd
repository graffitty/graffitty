extends "res://tests/unit/test_case.gd"
## A fit that claims a new Main View area holds the frame on screen until the
## server reflows, then hands over to the live workspace. The camera starts
## with the focused pane's top-left where the held frame shows it, at the
## same scale, and the held frame follows it at one uniform scale while it
## fades (FitReflowTransition). The stretch it replaced squashed glyphs to
## 0.456 of their width-to-height at the handover.
const View := preload("res://scenes/WorkspaceView.gd")
const Transition := preload("res://scenes/FitReflowTransition.gd")
const VIEWPORT := Vector2(1280, 790)


## The camera shows navigation_center at navigation_zoom, as the navigation
## camera does.
class CameraWorld extends Node:
	var view: Control
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return view.navigation_center + (fraction * VIEWPORT - VIEWPORT * .5) / view.navigation_zoom
	func sheet_window_fraction(point: Vector2) -> Vector2:
		return ((point - view.navigation_center) * view.navigation_zoom + VIEWPORT * .5) / VIEWPORT


class Host extends Node:
	var world: Node
	var pane_focus := "t1"


class AnchorView extends View:
	var area := Rect2()
	func content_rect() -> Rect2: return area
	func _apply_navigation() -> void: pass


## Overview, zoomed out over another client's phone-shaped Main View.
func _view() -> AnchorView:
	var view := AnchorView.new()
	view.size = VIEWPORT
	var host := Host.new()
	host.world = CameraWorld.new()
	host.world.view = view
	view.host = host
	view.overview = true
	view.area = Rect2(0, 34, 480, 860)
	view.pane_rects = {"t1": Rect2(8, 42, 464, 844)}
	view.navigation_center = Vector2(640, 420)
	view.navigation_zoom = .2857
	return view


func _free(view: AnchorView) -> void:
	var host: Node = view.host
	view.host = null
	host.world.free()
	host.free()
	view.free()


func _scale_y(view: AnchorView, point: Vector2) -> float:
	return (view.view_point(point + Vector2(0, 100)) - view.view_point(point)).length() / 100.0


func test_the_focused_pane_keeps_its_corner_and_scale_across_the_reflow() -> void:
	var view := _view()
	var anchor := view._fit_anchor()
	expect(anchor.key == "t1", "The focused pane anchors the handover (%s)" % anchor)
	var held_at: Vector2 = view.view_point(Vector2(8, 42))
	expect(Vector2(anchor.at).distance_to(held_at) < .001 and is_equal_approx(float(anchor.scale), .2857),
			"The anchor is the pane's top-left as the frame on screen shows it (%s, %.4f)" % [anchor.at, anchor.scale])
	# The server reflows the claimed wide area: the pane moves and widens.
	view.area = Rect2(0, 42, 1280, 790)
	view.pane_rects = {"t1": Rect2(8, 50, 1264, 774)}
	var corner: Vector2 = view.pane_rects.t1.position
	view._place_camera_on(corner, anchor.at, anchor.scale)
	expect(view.view_point(corner).distance_to(anchor.at) < .01,
			"The live pane's top-left is where the held frame shows it (%s, not %s)" % [anchor.at, view.view_point(corner)])
	expect(absf(view._drawn_scale(corner) - float(anchor.scale)) < 1e-5 and absf(_scale_y(view, corner) - float(anchor.scale)) < 1e-5,
			"Its glyphs keep their scale on both axes (%.4f x %.4f, held %.4f)" % [view._drawn_scale(corner), _scale_y(view, corner), anchor.scale])
	_free(view)


func test_without_the_focused_pane_main_views_centre_stays() -> void:
	var view := _view()
	view.host.pane_focus = "t9"
	var anchor := view._fit_anchor()
	expect(anchor.key == "" and not anchor.has("at"), "No focused pane: no pane anchor (%s)" % anchor)
	var held_at: Vector2 = view.view_point(view.area.get_center())
	expect(Vector2(anchor.area_at).distance_to(held_at) < .001, "Main View's centre is kept as shown (%s)" % anchor.area_at)
	view.area = Rect2(0, 42, 1280, 790)
	view._place_camera_on(view.area.get_center(), anchor.area_at, anchor.area_scale)
	expect(view.view_point(view.area.get_center()).distance_to(anchor.area_at) < .01 and absf(view._drawn_scale(view.area.get_center()) - float(anchor.area_scale)) < 1e-5,
			"The reflowed area's centre is where the old one was, at its scale")
	_free(view)


## FitReflowTransition draws overlay point o from the held frame at
## captured + (o - live) / scale: one scale for both axes.
func test_the_held_frame_follows_the_anchor_at_one_scale() -> void:
	var captured := Vector2(459.4, 309.1)
	var origin := Vector2(0, 42)
	var extent := Vector2(1280, 748)
	for case in [[captured, 1.0], [Vector2(420, 290), 1.6], [Vector2(130, 80), 3.5]]:
		var live: Vector2 = case[0]
		var scale: float = case[1]
		var source := Transition.capture_source(captured, live, scale, origin, extent)
		var shows := func(o: Vector2) -> Vector2: return source.position + (o - origin) / extent * source.size
		expect(Vector2(shows.call(live)).distance_to(captured) < .001, "At %s x%.1f the held anchor is drawn on the live one" % [live, scale])
		var right: Vector2 = shows.call(live + Vector2(100, 0)) - captured
		var down: Vector2 = shows.call(live + Vector2(0, 100)) - captured
		expect(is_equal_approx(right.x, down.y) and is_zero_approx(right.y) and is_zero_approx(down.x),
				"At %s x%.1f the held frame is scaled the same on both axes (%s, %s)" % [live, scale, right, down])
		expect(is_equal_approx(right.x, 100.0 / scale), "At x%.1f it grows with the camera" % scale)

