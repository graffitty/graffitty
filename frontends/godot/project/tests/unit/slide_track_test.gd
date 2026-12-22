extends "res://tests/unit/test_case.gd"
## The swipe-up track of the floating microphone and keyboard buttons.

const SlideTrack := preload("res://scenes/input/SlideTrack.gd")


func test_a_tap_shows_nothing_and_a_rise_shows_the_track_above_the_button() -> void:
	var layer := CanvasLayer.new()
	Engine.get_main_loop().root.add_child(layer)
	var track := SlideTrack.new()
	expect(track._icon.texture is DPITexture, "Enter icon uses DPITexture for crisp HiDPI rendering")
	layer.add_child(track)
	var rest := Rect2(Vector2(300, 600), Vector2(52, 52))
	track.follow(rest, 0.0, false)
	track.follow(rest, SlideTrack.SHOW_RISE - 1, false)
	expect(not track.visible and not track.is_shown(), "A tap and its jitter show no track")
	track.follow(rest, SlideTrack.SHOW_RISE + 1, false)
	expect(track.visible and track.is_shown(), "Rising past the threshold shows the track")
	expect(track.modulate.a < 1.0, "It fades in rather than popping")
	var top := rest.position.y - SlideTrack.TRAVEL
	expect(track.global_position.is_equal_approx(Vector2(rest.position.x, top)), "The track rises from the button: %s" % track.global_position)
	expect(is_equal_approx(track.size.x, rest.size.x) and is_equal_approx(track.size.y, rest.size.y + SlideTrack.TRAVEL), "It is the button's width and just its travel long")
	expect(not track.is_armed(), "Below the ↵ end it stays neutral")
	track.follow(rest, SlideTrack.TRAVEL, true)
	expect(track.is_armed(), "At the ↵ end the whole track turns purple")
	expect(track.global_position.is_equal_approx(Vector2(rest.position.x, top)), "The ↵ end stays put while the finger moves")
	track.follow(rest, 0.0, false, 0.5)
	expect(not track.is_armed() and track.visible, "Sliding back disarms it")
	track.finish()
	expect(not track.visible and not track.is_shown(), "Lifting hides it")
	track.follow(rest, 5.0, false)
	expect(not track.visible, "The next tap shows nothing again")
	layer.free()


func test_desktop_status_mic_track_is_short_with_a_small_enter() -> void:
	var layer := CanvasLayer.new()
	Engine.get_main_loop().root.add_child(layer)
	var track := SlideTrack.new()
	layer.add_child(track)
	var rest := Rect2(Vector2(900, 700), Vector2(28, 28))
	var shape: Dictionary = MicGesture.track(true, rest.size.y, rest.position.y)
	track.follow(rest, SlideTrack.SHOW_RISE + 1, false, 1.0, shape.travel, shape.icon)
	expect(track.global_position.is_equal_approx(rest.position - Vector2(0, shape.travel)), "It rises only the short travel: %s" % track.global_position)
	expect(is_equal_approx(track.size.y, rest.size.y + shape.travel), "Just the button plus the short travel")
	expect(track._icon.size == Vector2(shape.icon, shape.icon) and shape.icon < SlideTrack.ICON, "The ↵ is smaller than the floating one")
	var icon_center: Vector2 = track.global_position + track._icon.position + track._icon.size / 2
	expect(icon_center.is_equal_approx(rest.get_center() - Vector2(0, shape.travel)), "The ↵ sits where the armed mic stops: %s" % icon_center)
	layer.free()
