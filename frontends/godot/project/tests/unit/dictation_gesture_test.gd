extends "res://tests/unit/test_case.gd"
## Dictation's microphone gesture comes from scene-core's `mic_gesture`, which GPUI uses too.

func test_press_records_stops_or_waits() -> void:
	expect(MicGesture.press(false, false, false) == "record", "No bar: recording starts")
	expect(MicGesture.press(false, false, true) == "stop", "A shown bar, even an error, is stopped")
	expect(MicGesture.press(true, false, false) == "ignore", "Draining waits")
	expect(MicGesture.press(false, true, true) == "ignore", "Sent text cannot be called back")

func test_hold_sends_and_quick_tap_latches() -> void:
	expect(MicGesture.lift(false, false, 349) == {"stop": false, "enter": false}, "A quick tap latches")
	expect(MicGesture.lift(false, false, 350) == {"stop": true, "enter": false}, "A hold sends")
	expect(MicGesture.lift(true, false, 10) == {"stop": true, "enter": false}, "The second tap stops")
	expect(MicGesture.lift(false, true, 10) == {"stop": true, "enter": true}, "Even a quick slide up sends with Enter")

func test_slide_up_arms_enter_and_left_cancels() -> void:
	var short: Dictionary = MicGesture.slide(Vector2(0, -79), true, 80.0)
	expect(short.upward and not short.enter and not short.cancel, "79 px up is short of Enter: %s" % short)
	expect(MicGesture.slide(Vector2(5, -80), true, 80.0).enter, "80 px up arms Enter")
	var far: Dictionary = MicGesture.slide(Vector2(0, -200), true, 80.0)
	expect(far.offset == Vector2(0, -80) and far.track_rise == 200.0 and far.track_fade == 1.0, "The button follows at most 80 px: %s" % far)
	expect(far.hint_alpha == 0.0, "The cancel hint has faded")
	var left: Dictionary = MicGesture.slide(Vector2(-79, 0), true, 80.0)
	expect(not left.cancel and left.offset == Vector2(-79, 0) and left.track_rise == 0.0, "79 px left still records: %s" % left)
	expect(is_equal_approx(left.track_fade, 1.0 / 80.0), "Sliding toward cancel fades the track")
	expect(MicGesture.slide(Vector2(-80, 5), true, 80.0).cancel, "80 px left cancels")

func test_toolbar_microphone_has_no_swipe_up() -> void:
	var up: Dictionary = MicGesture.slide(Vector2(0, -200), false, 80.0)
	expect(not up.upward and not up.enter and not up.cancel and up.offset == Vector2.ZERO, "Without a track, up does nothing: %s" % up)
	expect(MicGesture.slide(Vector2(-80, -300), false, 80.0).cancel, "Left still cancels")

func test_desktop_status_mic_has_a_short_track_and_a_small_enter() -> void:
	expect(MicGesture.track(false, 52.0, 0.0) == {"travel": 80.0, "icon": 20.0, "badge": false}, "Floating buttons keep their track")
	var desk: Dictionary = MicGesture.track(true, 28.0, 80.0)
	expect(desk.travel == 40.0 and desk.icon == 14.0, "The status-bar track is shorter, with a smaller ↵: %s" % desk)
	expect(MicGesture.track(true, 16.0, 80.0).icon == 10.0, "A tiny status bar keeps a readable ↵")
	expect(not MicGesture.slide(Vector2(0, -39), true, desk.travel).enter, "39 px up is short of Enter")
	var up: Dictionary = MicGesture.slide(Vector2(0, -200), true, desk.travel)
	expect(up.enter and up.offset == Vector2(0, -40), "40 px up arms Enter and the mic stops on the ↵: %s" % up)
	expect(not MicGesture.slide(Vector2(-79, 0), true, desk.travel).cancel, "Cancel still needs the full 80 px")
