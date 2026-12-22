extends "res://tests/unit/test_case.gd"
## Session and tab transitions rasterize one still per shown pane. In a
## zoomed-out graph Overview, stills at canvas density and every off-screen pane
## made the switch frame lag. These cover the shared sizing rules: stills follow
## the displayed density, panes outside the padded view stay live-only, and the
## mobile 3D overlay keeps its aspect within its pixel cap.
const World := preload("res://scenes/TerminalWorld.gd")
const Overlay := preload("res://scenes/FlightOverlay3D.gd")

## The upper half of the view looks past a tilted sheet's horizon.
class TiltedWorld extends World:
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return Vector2.INF if fraction.y < 0.5 else fraction * 1000.0

class LevelWorld extends World:
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return fraction * 1000.0

class ContentView extends Control:
	func viewport_content_rect() -> Rect2:
		return Rect2(Vector2.ZERO, size)


func test_overview_stills_follow_displayed_density() -> void:
	var view := Vector2(1600, 1000)
	# Zoomed out 5x on a 2x screen: 0.4 px per canvas unit, floored at 0.5.
	expect(is_equal_approx(World.displayed_capture_density(view, Rect2(0, 0, 8000, 5000), 2.0, 3.0), 0.5),
		"a zoomed-out Overview must not rasterize panes at the full canvas density")
	expect(is_equal_approx(World.displayed_capture_density(view, Rect2(0, 0, 1600, 1000), 2.0, 2.0), 2.0),
		"a 1:1 view keeps screen density so text stays sharp")
	expect(is_equal_approx(World.displayed_capture_density(view, Rect2(0, 0, 800, 500), 2.0, 4.0), 4.0),
		"a zoomed-in view keeps the canvas density")
	expect(is_equal_approx(World.displayed_capture_density(view, Rect2(), 2.0, 3.0), 3.0),
		"without a visible rect the canvas density applies")
	expect(is_equal_approx(World.displayed_capture_density(view, Rect2(0, 0, 1600, 1000), 2.0, 2.0, 0.5), 1.0),
		"a scaled pane rasterizes at its own displayed size")


func test_transition_keeps_panes_near_the_view_only() -> void:
	var shown := ["t1", "near", "beside", "far", "unknown"]
	var rects := {
		"t1": Rect2(100, 100, 400, 300),
		# 0.25 of the 1000-unit view pads each side by 250.
		"near": Rect2(1100, 0, 100, 100),
		# Inside the 0.6 dolly padding only.
		"beside": Rect2(1400, 0, 100, 100),
		"far": Rect2(5000, 5000, 10, 10),
	}
	var view := Rect2(0, 0, 1000, 1000)
	expect(World.filter_transition_panes(rects, shown, view) == ["t1", "near", "unknown"],
		"panes beyond the padded view are not captured; unknown panes are kept")
	expect(World.filter_transition_panes(rects, shown, view, true) == ["t1", "near", "beside", "unknown"],
		"a dolly reveals more of the sheet, so its padding is wider")
	expect(World.filter_transition_panes(rects, shown, Rect2()) == shown,
		"no view rect must never drop panes")
	expect(World.filter_transition_panes(rects, shown, Rect2(Vector2.INF, Vector2.ONE)) == shown,
		"a non-finite view rect must never drop panes")


func test_mobile_overlay_keeps_aspect_within_its_cap() -> void:
	expect(Overlay.overlay_size(Vector2i(2000, 1500), false) == Vector2i(2000, 1500), "desktop keeps the window size")
	var capped := Overlay.overlay_size(Vector2i(2000, 1500), true)
	expect(capped.x * capped.y <= int(Overlay.MOBILE_PIXEL_BUDGET) + capped.x + capped.y, "mobile stays within its pixel cap")
	expect(absf(float(capped.x) / capped.y - 2000.0 / 1500.0) < 0.01, "projection stays 1:1 with the canvas")
	expect(Overlay.overlay_size(Vector2i(1000, 1000), true) == Vector2i(1000, 1000), "small targets are not resized")


func test_a_view_past_the_horizon_culls_no_pane() -> void:
	# A pane shown near a tilted sheet's horizon lies beyond every hit corner.
	var rects := {"t1": Rect2(400, 600, 200, 200), "horizon": Rect2(0, -5000, 300, 200)}
	var shown := ["t1", "horizon"]
	var view := ContentView.new()
	view.size = Vector2(1600, 1000)
	var tilted := TiltedWorld.new()
	var level := LevelWorld.new()
	var missed := tilted._displayed_transition_rect(view)
	expect(missed == Rect2(), "a corner past the horizon must not shrink the transition rect")
	expect(World.filter_transition_panes(rects, shown, missed) == shown, "the horizon pane keeps its departure pieces")
	var seen := level._displayed_transition_rect(view)
	expect(seen == Rect2(0, 0, 1000, 1000), "a level view uses the sheet under its corners")
	expect(World.filter_transition_panes(rects, shown, seen) == ["t1"], "a level view still culls far panes")
	expect(World.sheet_corner_bounds([Vector2(0, 0), Vector2(10, 0), Vector2.INF, Vector2(0, 10)]) == Rect2(),
		"one missed corner leaves the destination rect empty")
	view.free()
	tilted.free()
	level.free()
