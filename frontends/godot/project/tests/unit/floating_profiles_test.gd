extends "res://tests/unit/test_case.gd"

const Profiles := preload("res://scenes/input/FloatingLayoutProfile.gd")
const Floating := preload("res://scenes/input/FloatingButtons.gd")
const SIZES := [Vector2i(1080, 2520), Vector2i(2520, 1080), Vector2i(1968, 2184), Vector2i(2184, 1968)]

func test_four_distinct_fold_and_orientation_profiles() -> void:
	var keys := {}
	for size in SIZES: keys[Profiles.key(size)] = true
	expect(keys.size() == 4, "Cover/inner and portrait/landscape each select a separate profile")
	expect(Profiles.path("user://buttons.conf", Vector2i.ZERO) == "user://buttons.conf", "Desktop retains its regular layout file")
	# scene-core's floating_profile, shared with GPUI.
	expect(Profiles.key(Vector2i(1080, 2520)) == "1080x2520" and Profiles.key(Vector2i(2520, 1080)) == "2520x1080", "The key names the oriented display")
	expect(Profiles.path("user://buttons.conf", Vector2i(2520, 1080)) == "user://buttons.conf.display-2520x1080", "Each display profile has its own file")
	expect(FloatingButtonLayout.profile_seed("user://buttons.conf", Vector2i(1080, 2520)) == "user://buttons.conf", "A new display profile seeds from the default layout")
	expect(FloatingButtonLayout.profile_seed("user://buttons.conf", Vector2i.ZERO).is_empty(), "The default layout never seeds itself")

func test_profiles_restore_anchors_and_cancel_cross_screen_drag() -> void:
	var base := cache_directory().path_join("floating-profile-unit-%d-%d.conf" % [OS.get_process_id(), Time.get_ticks_usec()])
	var config := ConfigFile.new()
	config.set_value("layout", "reference_size", Vector2(800, 600))
	config.set_value("anchors", "keyboard", Vector2(.8, .9))
	config.save(base)
	var state := {"size": SIZES[0]}
	var floating := Floating.new()
	floating.preferences_path = base
	floating.display_size_provider = func(): return state.size
	floating.add("keyboard", Button.new(), Vector2.ONE)
	for index in range(SIZES.size()):
		state.size = SIZES[index]
		floating._sync_profile()
		expect(floating._gesture.is_empty(), "Rotation/folding cancels the previous profile's drag")
		expect(floating.entries.keyboard.anchor == Vector2(.8, .9), "New profiles seed from default, not another profile's edits")
		var anchor := Vector2(.1 * (index + 1), .15 * (index + 1))
		floating.entries.keyboard.anchor = anchor
		floating._save("keyboard", anchor)
		floating._gesture = {"id": "keyboard", "dragging": true}
	floating.free()
	# Recreate the controller: persisted state, not just in-memory caching.
	floating = Floating.new()
	floating.preferences_path = base
	floating.display_size_provider = func(): return state.size
	floating.add("keyboard", Button.new(), Vector2.ONE)
	for cycle in range(10):
		for index in range(SIZES.size()):
			state.size = SIZES[index]
			floating._sync_profile()
			expect(floating.entries.keyboard.anchor == Vector2(.1 * (index + 1), .15 * (index + 1)), "Each of four layouts restores independently")
			floating.set_bottom_inset(300)
			floating.set_bottom_inset(0)
			expect(not floating._sync_profile(), "IME does not change the orientation profile")
	floating.free()
	DirAccess.remove_absolute(base)
	for size in SIZES: DirAccess.remove_absolute(Profiles.path(base, size))


func test_settle_tween_keeps_embedded_catcher_aligned() -> void:
	var root: Window = Engine.get_main_loop().root
	var prior_embed := root.gui_embed_subwindows
	var base := cache_directory().path_join("floating-catcher-settle-%d-%d.conf" % [OS.get_process_id(), Time.get_ticks_usec()])
	root.gui_embed_subwindows = true
	var floating := Floating.new()
	floating.preferences_path = base
	floating.display_size_provider = func(): return Vector2i.ZERO
	floating.animate_layout = true
	root.add_child(floating)
	var button := Button.new()
	floating.add("mic", button, Vector2(.8, .8))
	var home: Vector2 = floating.targets["mic"]
	var free_area := floating.area()
	var shifted := (home - Vector2(80, 0)).clamp(free_area.position, (free_area.end - button.size).max(free_area.position))
	button.position = shifted
	floating._gesture = {"id": "mic", "dragging": false, "moved": true, "at": 0, "can_move": true, "double_hold": false}
	floating._finish(true)
	floating._process_body(0.016)
	expect(floating.is_processing(), "Process stays active while a settle tween moves a floating button")
	var catcher: Window = floating._catchers.get("mic")
	var tween: Tween = floating._returns.get("mic", {}).get("tween")
	expect(catcher != null and tween != null and tween.is_valid(), "Embedded catcher and settle tween are active")
	if catcher != null and tween != null and tween.is_valid():
		tween.custom_step(0.10)
		floating._process_body(0.016)
		expect(catcher.position == Vector2i(button.get_global_rect().position.floor()), "Embedded catcher tracks the button during settle")
		tween.custom_step(0.15)
		tween.custom_step(0.25)
		expect(not floating._returns.has("mic"), "Finished settle tween clears its return state")
		expect(catcher.position == Vector2i(button.get_global_rect().position.floor()), "Embedded catcher lands on the settled button position")
		floating._process_body(0.016)
		expect(not floating.is_processing(), "Process stops once the settle tween finishes")
	floating._stop_return("mic")
	floating.free()
	root.gui_embed_subwindows = prior_embed
	DirAccess.remove_absolute(base)
