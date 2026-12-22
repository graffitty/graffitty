extends "res://tests/unit/test_case.gd"


func test_main_detent_hysteresis_and_idle_timeout() -> void:
	var nav: RefCounted = ClassDB.instantiate("SceneMainDetent")
	var viewport := Vector2(1000.0, 800.0)
	var main_center := Vector2(500.0, 400.0)

	expect(not bool(nav.begin_detent(100).held), "Detent starts unheld")
	expect(not nav.evaluate_detent(main_center, 1.051, main_center, 1.0, viewport), "Stays out at +0.051 zoom")
	expect(nav.evaluate_detent(main_center, 1.049, main_center, 1.0, viewport), "Enters at +0.049 zoom")
	expect(nav.is_detent_held(), "Detent is held after entry")

	var resumed: Dictionary = nav.begin_detent(350)
	expect(bool(resumed.held), "Still held within 300 ms idle window")
	expect(is_equal_approx(float(resumed.zoom), 1.049), "Restores saved raw zoom behind detent")
	expect(nav.evaluate_detent(main_center, 1.079, main_center, 1.0, viewport), "Holds at +0.079 exit band")
	expect(not nav.evaluate_detent(main_center, 1.081, main_center, 1.0, viewport), "Releases at +0.081 exit band")

	# Position band: 3.5% enter (28 px), 5.5% exit (44 px) of shorter side 800 px.
	expect(not nav.evaluate_detent(main_center + Vector2(28.5, 0.0), 1.0, main_center, 1.0, viewport), "Position outside enter band stays free")
	expect(nav.evaluate_detent(main_center + Vector2(27.5, 0.0), 1.0, main_center, 1.0, viewport), "Position inside enter band snaps")
	expect(nav.evaluate_detent(main_center + Vector2(43.5, 0.0), 1.0, main_center, 1.0, viewport), "Position inside exit band stays held")
	expect(not bool(nav.begin_detent(701).held), "Idle gap > 300 ms resets held state")


func test_wheel_zoom_accumulator_clamp_snap_and_typing_return() -> void:
	var nav: RefCounted = ClassDB.instantiate("SceneMainDetent")
	var anchor := Vector2(640.0, 320.0)
	nav.queue_wheel_zoom(1.0, anchor, 0.83, 1.0)
	expect(nav.wheel_active(), "Queued wheel zoom activates accumulator")
	var product := 1.0
	var settled := false
	for _i in 30:
		var step: Dictionary = nav.advance_wheel_zoom(1.0 / 60.0)
		product *= float(step.factor)
		expect(Vector2(step.anchor) == anchor, "Wheel step preserves pointer anchor")
		if bool(step.settled):
			settled = true
			break
	expect(settled, "Wheel notch settles within 30 frames")
	expect(absf(0.83 * product - 1.0) < 0.001, "Notch landing within 0.05 of Main eases into Main zoom")
	expect(is_equal_approx(nav.clamp_zoom(0.01), 0.05) and is_equal_approx(nav.clamp_zoom(10.0), 6.0), "Zoom clamp matches [0.05, 6.0]")

	var main_rect := Rect2(0.0, 0.0, 1200.0, 800.0)
	var inside := Rect2(100.0, 100.0, 500.0, 400.0)
	var outside := Rect2(1300.0, 100.0, 500.0, 400.0)
	expect(nav.should_return_to_main(true, false, 1.0, 1.0, main_rect, inside), "Pan-only excursion inside Main returns on typing")
	expect(not nav.should_return_to_main(true, false, 1.15, 1.0, main_rect, inside), "Zoomed view stays put on typing")
	expect(not nav.should_return_to_main(true, false, 1.0, NAN, main_rect, inside), "Cleared departure zoom stays put on typing")
	expect(not nav.should_return_to_main(true, true, 1.0, 1.0, main_rect, inside), "Active navigation blocks typing return")
	expect(not nav.should_return_to_main(true, false, 1.0, 1.0, main_rect, outside), "Focused pane outside Main blocks typing return")
