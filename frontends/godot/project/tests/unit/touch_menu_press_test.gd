extends "res://tests/unit/test_case.gd"
## Touch menu rows: the pressed background shows while the finger is down on
## the row, and only a release over that same row runs the command. Drags,
## scrolls, cancels and extra fingers clear the background without running it.
const TouchMenu := preload("res://scenes/input/TouchMenu.gd")
const Hyperlink := preload("res://scenes/HyperlinkContextMenu.gd")
const ROW := 40.0


## Rows laid out at fixed 40 px heights, so the gesture logic runs without a window.
class FixedRows extends TouchMenu:
	func _row_at(point: Vector2) -> int:
		var row := int(floorf(point.y / ROW_HEIGHT))
		if point.x < 0 or point.x > 200 or point.y < 0 or row >= buttons.size(): return -1
		return -1 if buttons[row].disabled else row


func _touch(menu: TouchMenu, finger: int, at: Vector2, pressed: bool, canceled := false) -> void:
	var event := InputEventScreenTouch.new()
	event.index = finger
	event.position = at
	event.pressed = pressed
	event.canceled = canceled
	menu._pointer(event)


func _drag(menu: TouchMenu, finger: int, at: Vector2) -> void:
	var event := InputEventScreenDrag.new()
	event.index = finger
	event.position = at
	menu._pointer(event)


func _shown(menu: TouchMenu) -> Array:
	var rows := []
	for row in menu.buttons.size():
		if menu.buttons[row].button_pressed: rows.append(row)
	return rows


func _row(row: int, y := 20.0) -> Vector2:
	return Vector2(100, row * ROW + y)


func _fixture() -> Array:
	var model := PopupMenu.new()
	model.add_item("Copy", 10)
	model.add_item("Paste", 11)
	model.add_item("Disabled", 12)
	model.set_item_disabled(2, true)
	var deeper := PopupMenu.new()
	deeper.name = "More"
	deeper.add_item("Deep", 20)
	model.add_child(deeper)
	model.add_submenu_item("More", "More", 13)
	var menu := FixedRows.new()
	menu.touch = true
	menu.model = model
	menu._build()
	var chosen: Array[int] = []
	model.id_pressed.connect(func(id: int): chosen.append(id))
	deeper.id_pressed.connect(func(id: int): chosen.append(id))
	return [menu, model, chosen]


func test_pressed_row_shows_while_down_and_runs_on_release_over_it() -> void:
	var fixture := _fixture()
	var menu: TouchMenu = fixture[0]
	var chosen: Array[int] = fixture[2]
	_touch(menu, 0, _row(0), true)
	expect(_shown(menu) == [0], "Finger down shows the pressed background on its row")
	expect(chosen.is_empty(), "Pressing alone runs nothing")
	_drag(menu, 0, _row(0, 24))
	expect(_shown(menu) == [0], "A small wobble on the row keeps the background")
	_touch(menu, 0, _row(0, 24), false)
	expect(chosen == [10] and _shown(menu).is_empty(), "Release over the same row runs it once and clears the background")

	_touch(menu, 0, _row(2), true)
	expect(_shown(menu).is_empty(), "Disabled rows never show a pressed background")
	_touch(menu, 0, _row(2), false)
	expect(chosen == [10], "Disabled rows never run")
	fixture[1].free()
	menu.free()


func test_leaving_the_row_scrolling_cancel_and_second_finger_run_nothing() -> void:
	var fixture := _fixture()
	var menu: TouchMenu = fixture[0]
	var chosen: Array[int] = fixture[2]
	# Slide off the row's edge without passing the drag threshold.
	_touch(menu, 0, _row(0, 37), true)
	_drag(menu, 0, _row(1, 2))
	expect(_shown(menu).is_empty(), "Sliding off the row clears its background")
	_drag(menu, 0, _row(0, 37))
	expect(_shown(menu).is_empty(), "Sliding back onto the row does not re-arm it")
	_touch(menu, 0, _row(0, 37), false)
	expect(chosen.is_empty() and _shown(menu).is_empty(), "Release back on the row it left runs nothing")
	# Lift 5 px away, over the next row: inside the drag threshold.
	_touch(menu, 0, _row(0, 37), true)
	_touch(menu, 0, _row(1, 2), false)
	expect(chosen.is_empty() and _shown(menu).is_empty(), "Release over another row runs neither row")
	# A swipe past the threshold that ends on the row it began on.
	_touch(menu, 0, _row(0), true)
	_drag(menu, 0, _row(0, 30))
	expect(_shown(menu).is_empty(), "A swipe on the row clears its background")
	_drag(menu, 0, _row(0))
	expect(_shown(menu).is_empty(), "Swiping back does not re-arm the row")
	_touch(menu, 0, _row(0), false)
	expect(chosen.is_empty(), "A swipe that returns to its row runs nothing")
	menu._stop_glide() # A glide would brake, and so silence, the next press.

	_touch(menu, 0, _row(1), true)
	_drag(menu, 0, _row(1) + Vector2(0, 20))
	expect(_shown(menu).is_empty(), "Scrolling clears the pressed background")
	_drag(menu, 0, _row(1))
	_touch(menu, 0, _row(1), false)
	expect(chosen.is_empty(), "A scroll that returns to the row still runs nothing")

	_touch(menu, 0, _row(1), true)
	_touch(menu, 0, _row(1), false, true)
	expect(chosen.is_empty() and _shown(menu).is_empty(), "A cancelled touch clears without running")

	_touch(menu, 0, _row(1), true)
	_touch(menu, 1, _row(0), true)
	expect(_shown(menu).is_empty(), "A second finger clears the pressed background")
	_touch(menu, 0, _row(1), false)
	_touch(menu, 1, _row(0), false)
	expect(chosen.is_empty(), "A two-finger touch runs nothing")

	_touch(menu, 0, _row(1), true)
	menu.focus_exited.emit()
	expect(_shown(menu).is_empty(), "Losing focus clears the pressed background")
	_touch(menu, 0, _row(1), false)
	expect(chosen.is_empty(), "A release after losing focus runs nothing")
	fixture[1].free()
	menu.free()


func test_submenus_open_and_run_only_on_release() -> void:
	var fixture := _fixture()
	var menu: TouchMenu = fixture[0]
	var model: PopupMenu = fixture[1]
	var chosen: Array[int] = fixture[2]
	_touch(menu, 0, _row(3), true)
	expect(_shown(menu) == [3] and menu.model == model, "Pressing a submenu row only shows the background")
	_touch(menu, 0, _row(3), false)
	expect(menu.model != model and menu.model.name == "More", "Release opens the submenu")
	expect(_shown(menu).is_empty(), "The submenu opens with no pressed row")
	_touch(menu, 0, _row(1), true)
	expect(_shown(menu) == [1], "Submenu rows show the pressed background too")
	_drag(menu, 0, _row(1) + Vector2(0, 20))
	_touch(menu, 0, _row(1) + Vector2(0, 20), false)
	expect(chosen.is_empty(), "A submenu drag runs nothing")
	_touch(menu, 0, _row(0), true)
	expect(_shown(menu) == [0], "Back shows the pressed background")
	expect(menu.buttons[0].text.begins_with("‹"), "Back leads with a return arrow: %s" % menu.buttons[0].text)
	_touch(menu, 0, _row(0), false)
	expect(menu.model == model and menu.stack.is_empty(), "Release over Back returns to the parent menu")
	_touch(menu, 0, _row(3), true)
	_touch(menu, 0, _row(3), false)
	_touch(menu, 0, _row(1), true)
	_touch(menu, 0, _row(1), false)
	expect(chosen == [20], "A submenu tap runs its command")
	model.free()
	menu.free()


func _click(menu: TouchMenu, at: Vector2) -> void:
	for pressed in [true, false]:
		var event := InputEventMouseButton.new()
		event.button_index = MOUSE_BUTTON_LEFT
		event.position = at
		event.pressed = pressed
		menu._pointer(event)


func test_desktop_submenus_open_beside_their_parent_and_touch_keeps_back() -> void:
	var fixture := _fixture()
	var menu: TouchMenu = fixture[0]
	var model: PopupMenu = fixture[1]
	var chosen: Array[int] = fixture[2]
	menu.touch = false
	menu._build()
	_click(menu, _row(3))
	var flyout = menu.flyout
	expect(menu.model == model and menu.stack.is_empty(), "A desktop submenu leaves its parent menu in place")
	expect(flyout != null and flyout.get_parent() == menu and flyout.parent_menu == menu, "The submenu is a child panel of its parent, as nested popups are")
	expect(flyout != null and flyout.model != null and flyout.model.name == "More" and not flyout.touch, "The child panel presents the submenu with desktop rows")
	expect(flyout != null and flyout.buttons.size() == 1 and not flyout.buttons[0].text.begins_with("‹"), "A desktop submenu has no Back row")
	expect(menu.flyout_row == 3 and _shown(menu) == [3], "The row whose submenu is open stays marked")
	menu._cancel()
	expect(_shown(menu) == [3], "Losing focus to the submenu keeps its row marked")
	_click(menu, _row(3))
	expect(menu.flyout == flyout and flyout.model.name == "More", "Clicking the open submenu row keeps the same submenu")
	_click(flyout, _row(0))
	expect(chosen == [20], "A submenu command runs once")
	menu._build()
	expect(menu.flyout_row == -1 and _shown(menu).is_empty(), "Rebuilding the parent closes its submenu")

	menu.touch = true
	menu._build()
	_click(menu, _row(3))
	expect(menu.model != model and menu.model.name == "More" and menu.buttons[0].text.begins_with("‹"), "Touch still opens submenus in place with a Back row")
	model.free()
	menu.free()


func test_hyperlink_context_menu_runs_only_on_release_over_the_same_row() -> void:
	var link := Hyperlink.new()
	link._ready()
	link.offer("https://example.test", true, true)
	var opened: Array[String] = []
	link.open_in_browser_requested.connect(func(uri: String): opened.append(uri))
	var menu := FixedRows.new()
	menu.touch = true
	menu.model = link
	menu._build()
	var browser := link.get_item_index(Hyperlink.Action.BROWSER)
	_touch(menu, 0, _row(browser), true)
	expect(_shown(menu) == [browser], "Context menu rows show the pressed background")
	_drag(menu, 0, _row(browser) + Vector2(0, 30))
	_touch(menu, 0, _row(browser) + Vector2(0, 30), false)
	expect(opened.is_empty(), "Dragging off a context menu row opens nothing")
	link.offer("https://example.test", true, true)
	_touch(menu, 0, _row(browser), true)
	_touch(menu, 0, _row(browser), false)
	expect(opened == ["https://example.test"], "Release over the row opens the link once")
	link.free()
	menu.free()


## As GPUI's touch_step: a press that starts on a disabled row presses
## nothing, even after sliding onto an enabled one, and a disabled
## neighbour clears a press that slides onto it without re-arming it.
func test_disabled_rows_neither_press_nor_hand_a_press_on() -> void:
	var fixture := _fixture()
	var menu: TouchMenu = fixture[0]
	var model: PopupMenu = fixture[1]
	var chosen: Array[int] = fixture[2]
	# Disabled row 2, then 5 px onto the submenu row 3: inside the threshold.
	_touch(menu, 0, _row(2, 37), true)
	_drag(menu, 0, _row(3, 2))
	expect(_shown(menu).is_empty(), "A press begun on a disabled row shows nothing on the next row")
	_touch(menu, 0, _row(3, 2), false)
	expect(chosen.is_empty() and menu.model == model, "Its release opens and runs nothing")
	# Enabled row 1, onto disabled row 2, and back.
	_touch(menu, 0, _row(1, 37), true)
	expect(_shown(menu) == [1], "The enabled row shows pressed")
	_drag(menu, 0, _row(2, 2))
	expect(_shown(menu).is_empty(), "Sliding onto a disabled row clears the press")
	_drag(menu, 0, _row(1, 37))
	expect(_shown(menu).is_empty(), "Sliding back from a disabled row does not re-arm")
	_touch(menu, 0, _row(1, 37), false)
	expect(chosen.is_empty(), "That release runs nothing")
	model.free()
	menu.free()


## Separators and headings are not rows: nothing there can be pressed, and
## each row still runs its own item.
func test_separators_and_headings_are_not_rows() -> void:
	var model := PopupMenu.new()
	model.add_item("Copy", 10)
	model.add_separator()
	model.add_separator("Panels")
	model.add_item("Disabled", 12)
	model.set_item_disabled(3, true)
	model.add_item("Paste", 11)
	var menu := FixedRows.new()
	menu.touch = true
	menu.model = model
	menu._build()
	var chosen: Array[int] = []
	model.id_pressed.connect(func(id: int): chosen.append(id))
	expect(menu.buttons.size() == 3, "Only items become rows: %d" % menu.buttons.size())
	expect(Array(menu.indices) == [0, 3, 4], "Rows skip the separator and heading: %s" % [menu.indices])
	_touch(menu, 0, _row(1), true)
	expect(_shown(menu).is_empty(), "The disabled row after a heading never shows pressed")
	_touch(menu, 0, _row(1), false)
	_touch(menu, 0, _row(2), true)
	_touch(menu, 0, _row(2), false)
	expect(chosen == [11], "The row after them runs its own item")
	model.free()
	menu.free()


## A finger that lands while a cancelled pair is still down presses nothing
## until every finger has lifted. (GPUI's touch_step ignores only the
## second finger, so there a third may press.)
func test_no_row_presses_until_every_finger_lifts() -> void:
	var fixture := _fixture()
	var menu: TouchMenu = fixture[0]
	var chosen: Array[int] = fixture[2]
	_touch(menu, 0, _row(0), true)
	_touch(menu, 1, _row(1), true)
	_touch(menu, 0, _row(0), false)
	_touch(menu, 2, _row(1), true)
	expect(_shown(menu).is_empty(), "A third finger beside a resting second presses nothing")
	_touch(menu, 2, _row(1), false)
	_touch(menu, 1, _row(1), false)
	expect(chosen.is_empty(), "None of the three runs a row")
	_touch(menu, 0, _row(0), true)
	expect(_shown(menu) == [0], "Once every finger lifted, a fresh press shows")
	_touch(menu, 0, _row(0), false)
	expect(chosen == [10], "And its tap runs once")
	fixture[1].free()
	menu.free()
