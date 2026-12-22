extends "res://tests/unit/test_case.gd"
## Close-mode margin, timeouts and animated viewport sizing share the Rust core
## across workspace tabs (TabStrip) and browser tabs (ChromiumTabStrip).
func test_scene_tab_strip_exposes_shared_close_timings_area_and_viewport() -> void:
	var core: RefCounted = ClassDB.instantiate("SceneTabStrip")
	expect(is_equal_approx(float(core.close_exit_duration()), 0.3), "Pointer close exit timeout matches 0.3 s")
	expect(is_equal_approx(float(core.touch_close_exit_duration()), 2.0), "Touch close exit timeout matches 2.0 s")
	var origin := Vector2(100.0, 50.0)
	var extent := Vector2(300.0, 42.0)
	expect(core.in_close_area(origin, origin, extent, 1.0), "Strip origin stays inside close area")
	expect(core.in_close_area(Vector2(459.5, 131.5), origin, extent, 1.0), "60x40 right/bottom margin stays inside close area")
	expect(not core.in_close_area(Vector2(99.5, 60.0), origin, extent, 1.0), "Left of strip exits close area")
	expect(not core.in_close_area(Vector2(150.0, 49.5), origin, extent, 1.0), "Above strip exits close area")
	expect(not core.in_close_area(Vector2(460.0, 80.0), origin, extent, 1.0), "Exact right margin edge exits close area")
	expect(not core.in_close_area(Vector2(200.0, 132.0), origin, extent, 1.0), "Exact bottom margin edge exits close area")
	expect(core.in_close_area(Vector2(429.5, 111.5), origin, extent, 0.5), "Scaled 0.5x margin stays inside close area")
	expect(not core.in_close_area(Vector2(430.0, 80.0), origin, extent, 0.5), "Scaled 0.5x right edge exits close area")
	expect(is_equal_approx(float(core.animated_viewport_width(206.0, 600.0, 309.0)), 309.0), "Collapsing width extends viewport")
	expect(is_equal_approx(float(core.animated_viewport_width(400.0, 544.0, 700.0)), 544.0), "Animated viewport clamps to available strip width")
	expect(is_equal_approx(float(core.animated_viewport_width(309.0, 600.0, 200.0)), 309.0), "Animated viewport never shrinks below settled width")
