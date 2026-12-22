extends "res://tests/unit/test_case.gd"
## Side panels shown or hidden while typing leave the typing camera's inputs
## as they were before the toggle, until a fresh key or the end of typing.
const Hold := preload("res://scenes/TypingFrameHold.gd")
const Controller := preload("res://scenes/TerminalCameraController.gd")
const DT := 1.0 / 60.0
const SHEET := Vector2(450, 662)
const CELL := Vector2(9, 18)
const SHOWN := Vector4(48, 0, 0, 36) # left, right, top, bottom
const HIDDEN := Vector4.ZERO
const SHOWN_AREA := Rect2(48, 42, 402, 584)
const HIDDEN_AREA := Rect2(0, 42, 450, 620)
const KEY := 25.8 # when the last key arrived, on the effects clock
const PANE := "0:7"


func _live(cursor: Vector2, visible: Rect2, pane := Rect2(56, 50, 330, 518)) -> Dictionary:
	return {"cursor": cursor, "follow_rect": pane, "follow_top_inset": 4.0, "visible_rect": visible,
		"content": visible, "adaptive_target": Vector3(225, 331, 1)}


## A typing frame before the toggle, then the frames of a hide.
func _held_hide(hold: Hold) -> Dictionary:
	var before := _live(Vector2(100, 200), SHOWN_AREA)
	hold.inputs(before, SHOWN, false, true, KEY, PANE, SHEET, CELL)
	return before


func test_a_toggle_while_typing_keeps_the_inputs_through_slide_and_landing() -> void:
	var hold := Hold.new()
	var before := _held_hide(hold)
	expect(hold.inputs(_live(Vector2(100, 200), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL) == before,
		"The new docks' visible area waits")
	expect(hold.held(), "The toggle holds the typing frame")
	for frame in 12:
		var cursor := Vector2(100 - 4 * frame, 200)
		var pane := Rect2(56 - 4 * frame, 50, 330 + 8 * frame, 518)
		expect(hold.inputs(_live(cursor, HIDDEN_AREA, pane), HIDDEN, true, true, KEY, PANE, SHEET, CELL) == before,
			"Slide frame %d keeps the cursor and pane bounds" % frame)
	# Landing reflows the grid: the cursor jumps.
	expect(hold.inputs(_live(Vector2(380, 196), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL) == before,
		"The landing reflow keeps the typing frame")


func test_a_fresh_key_frames_the_live_layout() -> void:
	var hold := Hold.new()
	_held_hide(hold)
	hold.inputs(_live(Vector2(90, 200), HIDDEN_AREA), HIDDEN, true, true, KEY, PANE, SHEET, CELL)
	var now := _live(Vector2(80, 200), HIDDEN_AREA)
	expect(hold.inputs(now, HIDDEN, true, true, KEY + 0.2, PANE, SHEET, CELL) == now and not hold.held(),
		"The next key, mid-slide, takes the live inputs")
	# No freeze after the key: every slide frame and the landing follow the
	# live cursor, which moves on each of them.
	for frame in 12:
		var later := _live(Vector2(70 - 4 * frame, 200), HIDDEN_AREA)
		expect(hold.inputs(later, HIDDEN, true, true, KEY + 0.2, PANE, SHEET, CELL) == later and not hold.held(),
			"Slide frame %d after the key follows the live cursor" % frame)
	var landed := _live(Vector2(380, 196), HIDDEN_AREA)
	expect(hold.inputs(landed, HIDDEN, false, true, KEY + 0.2, PANE, SHEET, CELL) == landed and not hold.held(),
		"The landing after the key follows the live cursor")


## Only the camera's copy is held: the caller's live inputs, which IME, hit
## testing and the drawn cursor read, are never rewritten.
func test_the_hold_leaves_the_live_inputs_untouched() -> void:
	var hold := Hold.new()
	_held_hide(hold)
	var live := _live(Vector2(380, 196), HIDDEN_AREA)
	var copy := live.duplicate(true)
	var used: Dictionary = hold.inputs(live, HIDDEN, false, true, KEY, PANE, SHEET, CELL)
	expect(used != live and live == copy, "The held frame is the camera's; the live cursor stays live")


func test_a_key_with_the_toggle_keeps_the_live_inputs() -> void:
	var hold := Hold.new()
	_held_hide(hold)
	var now := _live(Vector2(100, 200), HIDDEN_AREA)
	expect(hold.inputs(now, HIDDEN, false, true, KEY + 0.01, PANE, SHEET, CELL) == now and not hold.held(),
		"A key in the toggle's frame frames the new area")


func test_typing_end_pane_or_sheet_change_end_the_hold() -> void:
	var ends := {
		"typing ends": [false, KEY, PANE, SHEET],
		"another pane": [true, KEY, "0:8", SHEET],
		"tab change": [true, -1e8, PANE, SHEET],
		"resized sheet": [true, KEY, PANE, Vector2(451, 662)],
	}
	for label in ends:
		var hold := Hold.new()
		_held_hide(hold)
		hold.inputs(_live(Vector2(100, 200), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL)
		var e: Array = ends[label]
		var now := _live(Vector2(380, 196), HIDDEN_AREA)
		expect(hold.inputs(now, HIDDEN, true, e[0], e[1], e[2], e[3], CELL) == now and not hold.held(), "%s ends the hold" % label)


## Zoomed out, the user's navigation is part of the frame: the toggle holds
## it, and panning or zooming frames the live layout.
func test_navigation_is_part_of_the_held_frame() -> void:
	var navigation := [Vector2(900, 120), 0.4]
	var hold := Hold.new()
	var before := _live(Vector2(100, 200), SHOWN_AREA)
	hold.inputs(before, SHOWN, false, true, KEY, PANE, SHEET, CELL, navigation)
	expect(hold.inputs(_live(Vector2(100, 200), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL, navigation) == before,
		"A navigated toggle keeps the pre-toggle visible area")
	for moved in [[Vector2(905, 120), 0.4], [Vector2(900, 120), 0.44], null]:
		var again := Hold.new()
		again.inputs(before, SHOWN, false, true, KEY, PANE, SHEET, CELL, navigation)
		again.inputs(_live(Vector2(100, 200), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL, navigation)
		var now := _live(Vector2(100, 200), HIDDEN_AREA)
		expect(again.inputs(now, HIDDEN, false, true, KEY, PANE, SHEET, CELL, moved) == now and not again.held(),
			"Navigation to %s frames the live area" % [moved])


func test_a_reset_camera_never_resumes_an_old_frame() -> void:
	var hold := Hold.new()
	_held_hide(hold)
	hold.reset()
	var now := _live(Vector2(100, 200), HIDDEN_AREA)
	expect(hold.inputs(now, HIDDEN, false, true, KEY, PANE, SHEET, CELL) == now and not hold.held(),
		"After a reset the toggle frames the live area")


func test_a_cursor_behind_a_dock_after_landing_ends_the_hold() -> void:
	var hold := Hold.new()
	hold.inputs(_live(Vector2(200, 200), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL)
	# Showing: mid-slide the pane still spans the panel's area.
	var sliding := _live(Vector2(20, 200), SHOWN_AREA)
	expect(hold.inputs(sliding, SHOWN, true, true, KEY, PANE, SHEET, CELL) != sliding and hold.held(),
		"A slide keeps holding while the pane passes under the panel")
	# Output after landing moved the cursor under the panel.
	var landed := _live(Vector2(40, 200), SHOWN_AREA)
	expect(hold.inputs(landed, SHOWN, false, true, KEY, PANE, SHEET, CELL) == landed and not hold.held(),
		"A landed cursor behind the dock takes the live inputs")
	var inside := _live(Vector2(60, 200), SHOWN_AREA)
	var again := Hold.new()
	again.inputs(_live(Vector2(200, 200), HIDDEN_AREA), HIDDEN, false, true, KEY, PANE, SHEET, CELL)
	again.inputs(inside, SHOWN, false, true, KEY, PANE, SHEET, CELL)
	expect(again.held(), "A cursor cell inside the visible area keeps the hold")


func test_no_hold_without_typing_before_the_toggle() -> void:
	var hold := Hold.new()
	hold.inputs(_live(Vector2(100, 200), SHOWN_AREA), SHOWN, false, false, KEY, PANE, SHEET, CELL)
	var now := _live(Vector2(100, 200), HIDDEN_AREA)
	expect(hold.inputs(now, HIDDEN, false, true, KEY, PANE, SHEET, CELL) == now and not hold.held(),
		"An idle toggle frames the new area")


func _prepare(camera: Node, inputs: Dictionary) -> void:
	camera.follow_rect = inputs.follow_rect
	camera.follow_top_inset = inputs.follow_top_inset
	camera.visible_rect = inputs.visible_rect
	camera.adaptive_target = inputs.adaptive_target


## The defect: the lean is aimed from the cursor and visible area each frame,
## so the toggle, the slide and the landing reflow re-aimed it mid-ease. With
## the hold the typing camera leans as if no panel moved, frame for frame.
func test_held_typing_camera_leans_as_without_a_toggle() -> void:
	var steady := Controller.new()
	var toggled := Controller.new()
	var unheld := Controller.new()
	var hold := Hold.new()
	for camera in [steady, toggled, unheld]:
		camera.adaptive_enabled = true
		camera.reset(SHEET)
	var before := _live(Vector2(100, 200), SHOWN_AREA)
	var moved := false
	for frame in 90:
		var docks: Vector4 = HIDDEN if frame >= 30 else SHOWN
		var live := before
		if frame >= 30: live = _live(Vector2(100 - 4 * mini(frame - 30, 12), 200), HIDDEN_AREA)
		if frame >= 46: live = _live(Vector2(380, 196), HIDDEN_AREA)
		var used: Dictionary = hold.inputs(live, docks, frame >= 30 and frame < 43, true, KEY, PANE, SHEET, CELL)
		var tilt := deg_to_rad(4.0)
		for pair in [[steady, before], [toggled, used], [unheld, live]]:
			_prepare(pair[0], pair[1])
			pair[0].advance(DT, pair[1].cursor, SHEET, CELL, 1.0, tilt, 0.0, 0.0, true, 0.2)
		expect(toggled.framing_tilt == steady.framing_tilt and toggled.framing_pan == steady.framing_pan
			and toggled.tilt == steady.tilt and toggled.zoom == steady.zoom,
			"Frame %d: the toggle leaves the typing camera's lean, pan and zoom unchanged" % frame)
		moved = moved or not unheld.framing_tilt.is_equal_approx(steady.framing_tilt)
	expect(moved, "Without the hold the live inputs re-aim the lean")
	for camera in [steady, toggled, unheld]: camera.free()
