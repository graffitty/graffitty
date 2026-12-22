extends "res://tests/unit/test_case.gd"
const View := preload("res://scenes/WorkspaceView.gd")
const VISIBLE := Rect2(0, 40, 800, 600)
const Layout := preload("res://scenes/WorkspaceLayout.gd")


func test_drag_limits_are_the_actual_layout_limits_not_an_overview_fit() -> void:
	var distant := Rect2(-50000, 70000, 480, 300)
	expect(Layout.clamp_window_position(distant) == distant, "Valid placements far beyond the default Overview remain available")
	for direction in [Vector2.LEFT, Vector2.RIGHT, Vector2.UP, Vector2.DOWN]:
		var outside := Rect2(direction * 2_000_000, Vector2(480, 300))
		var limit := Layout.clamp_window_position(outside)
		expect(limit.position == direction * 1_000_000 and limit.size == outside.size, "Only the validated placement boundary limits a drag")
		var farther := Layout.clamp_window_position(Rect2(limit.position + direction * 100, limit.size))
		expect(farther.position - limit.position == Vector2.ZERO, "Outward camera movement stops when the pane cannot follow")
		var inward := Rect2(limit.position - direction * 100, limit.size)
		expect(Layout.clamp_window_position(inward) == inward, "A window at the real boundary can immediately move back inward")


class FittedView extends View:
	func content_rect() -> Rect2: return Rect2(0, 34, 1280, 766)
	func viewport_content_rect() -> Rect2: return VISIBLE


func test_main_outline_depends_on_both_pan_and_zoom() -> void:
	var view := FittedView.new()
	view.size = Vector2(800, 640)
	view.overview = true
	var main := view.main_frame()
	expect(main.zoom != 1.0, "Remote/letterboxed Main uses its actual fitted zoom, not a hardcoded 1")
	for offset in [Vector2.ZERO, Vector2(4, 0), Vector2(-4, 0), Vector2(0, 4), Vector2(0, -4)]:
		for factor in [.99, 1.0, 1.01, 1.5]:
			view.navigation_center = main.center + offset
			view.navigation_zoom = main.zoom * factor
			expect(view.main_boundary_visible() == (offset != Vector2.ZERO or factor != 1.0), "The outline hides only when BOTH pan and zoom match Main")
	view.navigation_center = main.center + Vector2(.75, -.5) / float(main.zoom)
	view.navigation_zoom = main.zoom
	expect(not view.main_boundary_visible(), "Subpixel pan at a fitted view hides the outline")
	view.navigation_center = main.center
	view.navigation_zoom = main.zoom + .5 / 1280.0
	expect(not view.main_boundary_visible(), "Subpixel scale drift at a fitted view hides the outline")
	view.navigation_center = main.center + Vector2(.0001, 0)
	view.navigation_zoom = main.zoom * (1.0 + .000001)
	expect(not view.main_boundary_visible(), "Floating-point noise does not flicker the outline")
	view.overview = false
	view.navigation_center = Vector2.ZERO
	expect(not view.main_boundary_visible(), "Startup and Main's transient typing effects do not expose a stale navigation frame")
	view.free()


## The shared Rust core (`graffitty_scene_core::edge_pan`) owns the band,
## dwell and ramp math and its exact tests. These check that Godot's adapter
## converts a Rect2 and drives the same motion.
func test_only_a_cursor_inside_the_edge_band_requests_scrolling() -> void:
	for cursor in [VISIBLE.get_center(), Vector2(400, 39), Vector2(-1, 300), Vector2(801, 300), Vector2(400, 641), Vector2(800, 300), Vector2(400, 640)]:
		expect(SceneEdgePan.pressure(cursor, VISIBLE) == Vector2.ZERO, "Interior, chrome, and outside cursors never scroll")
	for sample in [
		[Vector2(1, 300), Vector2.LEFT], [Vector2(799, 300), Vector2.RIGHT],
		[Vector2(400, 41), Vector2.UP], [Vector2(400, 639), Vector2.DOWN],
	]:
		var pressure := SceneEdgePan.pressure(sample[0], VISIBLE)
		expect(pressure.normalized().is_equal_approx(sample[1]), "Each edge scrolls outward")
		expect(pressure.length() > .99, "The cursor at the very edge can reach full speed")
	expect(SceneEdgePan.pressure(Vector2(0, 300), VISIBLE) == Vector2.LEFT, "The first visible pixel is inside the view")


func test_pressure_rises_smoothly_with_cursor_proximity() -> void:
	var band := SceneEdgePan.band()
	expect(band == 24.0, "A 24 px band")
	var previous := 0.0
	for step in 25:
		var distance := band * (1.0 - step / 24.0)
		var pressure := SceneEdgePan.pressure(Vector2(distance, 300), VISIBLE).length()
		expect(pressure >= previous and pressure <= 1.0, "Closer cursors increase speed without exceeding full pressure")
		previous = pressure
	expect(SceneEdgePan.pressure(Vector2(band, 300), VISIBLE) == Vector2.ZERO, "No jump at the band's inner boundary")
	expect(SceneEdgePan.pressure(Vector2(band - .1, 300), VISIBLE).length() < .001, "Entering the band starts almost at rest")
	expect(is_equal_approx(SceneEdgePan.pressure(Vector2(band * .5, 300), VISIBLE).length(), .5), "Halfway in provides a controlled half speed")
	var corner := SceneEdgePan.pressure(Vector2(1, 41), VISIBLE)
	expect(corner.x < 0 and corner.y < 0 and absf(corner.length() - 1.0) < .0001, "Diagonal scrolling has the same overall speed cap")


## Wide enough that the core's f32 travel rounds well below 0.5 px/s.
func velocity_at(held: float) -> float:
	var epsilon := .01
	return (SceneEdgePan.travel(held + epsilon) - SceneEdgePan.travel(held - epsilon)) / (2.0 * epsilon)


func test_dwell_then_gentle_acceleration_to_a_moderate_cap() -> void:
	var delay := SceneEdgePan.delay()
	var ramp := SceneEdgePan.ramp()
	var max_speed := SceneEdgePan.max_speed()
	expect(is_equal_approx(delay, .25) and is_equal_approx(ramp, .8) and max_speed == 800.0, "A quarter-second dwell, then a 0.8 s ease to 800 px/s")
	expect(SceneEdgePan.travel(0) == 0 and SceneEdgePan.travel(delay) == 0, "No movement during the dwell")
	var first_frame := SceneEdgePan.travel(delay + 1.0 / 60.0)
	expect(first_frame > 0 and first_frame < .05, "The first scrolling frame eases in rather than jumping")
	expect(absf(velocity_at(delay + ramp * .5) - max_speed * .5) < .5, "The ramp midpoint has half speed")
	expect(absf(velocity_at(5) - max_speed) < .5, "Long holds stay capped")


func test_integrated_travel_is_identical_at_different_frame_rates() -> void:
	var duration := 2.0
	var max_speed := SceneEdgePan.max_speed()
	var expected := max_speed * (duration - SceneEdgePan.delay() - SceneEdgePan.ramp() * .5)
	for fps in [30, 60, 120, 144]:
		var motion := SceneEdgePan.new()
		var distance := 0.0
		for _frame in roundi(duration * fps):
			var step := motion.advance(Vector2(0, 300), VISIBLE, 1.0 / fps)
			expect(step.x <= 0 and step.y == 0, "The left edge pans left")
			expect(-step.x <= max_speed / fps + .001, "Every frame respects the speed cap")
			distance -= step.x
		expect(absf(distance - expected) < .1, "Frame rate does not change travel or acceleration: %d fps" % fps)


func test_leaving_the_band_restarts_the_dwell_and_stalls_never_jump() -> void:
	var motion := SceneEdgePan.new()
	var edge := Vector2(0, 300)
	expect(motion.advance(edge, VISIBLE, .2) == Vector2.ZERO, "Dwelling does not pan")
	expect(motion.advance(VISIBLE.get_center(), VISIBLE, .016) == Vector2.ZERO and motion.held() == 0, "Leaving the band restarts the dwell")
	for _frame in 40:
		motion.advance(edge, VISIBLE, .05)
	var stalled := motion.advance(edge, VISIBLE, 3.0)
	expect(absf(-stalled.x - SceneEdgePan.max_speed() * .05) < .01, "A long stall moves only one capped frame")
	motion.reset()
	expect(motion.held() == 0, "Reset restarts the dwell")
