extends "res://tests/unit/test_case.gd"
## Chromium presentation mode: shared Rust policy bridge, chrome three-dot
## button, pane layout/reflow toggle, exit pill reveal/auto-hide, and Hold Esc.
const Chrome := preload("res://scenes/ChromiumChrome.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const WorkspacePane := preload("res://scenes/WorkspacePane.gd")


class FakeChromium extends Node:
	signal changed
	signal presented
	signal context_menu_requested(menu: Dictionary)
	var session_id := 1
	var selected_page_id := 1
	var captured_page_id := 1
	var primary_page_id := 1
	var page_tabs: Array = [{"id": 1, "title": "Slides", "url": "https://example.test", "loading": false, "can_go_back": false, "can_go_forward": false}]
	var title := "Slides"
	var texture: Texture2D = null
	var chromium_ready := true
	var native_visible := false
	var stream_paused := false
	var sandbox_enabled := true
	var failure_reason := ""
	var page_crashed := false
	var page_not_responding := false
	var restartable := false
	var restarting := false
	var present_at_draw := false
	var chrome_revision := 1
	var preview_sizes: Array[Vector2] = []
	var release_count := 0

	func can_open_native() -> bool:
		return false

	func set_preview_size(sz: Vector2) -> void:
		preview_sizes.append(sz)

	func release_input() -> void:
		release_count += 1

	func command(_action: String, _args: Dictionary = {}) -> int:
		return 1


class FakeHost extends Node:
	var pane_focus := "c1"
	var presentation_active := true
	var moving_window := false
	var pointer_can_hover := true
	var touch_keybar: Node = null
	var world: Node = null
	var sessions: Dictionary = {}
	var chromiums: Dictionary = {}
	var focused_keys: Array[String] = []

	func is_terminal_pane(_key: String) -> bool:
		return false

	func is_chromium_pane(key: String) -> bool:
		return key == "c1"

	func shortcut_text(_action: String) -> String:
		return ""

	func focus_pane(key: String) -> void:
		pane_focus = key
		focused_keys.append(key)


func _esc_event(pressed: bool, echo := false, ctrl := false) -> InputEventKey:
	var event := InputEventKey.new()
	event.keycode = KEY_ESCAPE
	event.pressed = pressed
	event.echo = echo
	event.ctrl_pressed = ctrl
	return event


func test_shared_policy_dwell_touch_and_hold_escape() -> void:
	var policy := ChromiumPresentationPolicy.new()
	expect(not policy.is_active() and not policy.is_pill_visible(), "Starts inactive")
	expect(ChromiumPresentationPolicy.esc_hold_ms() == 1500, "Verified Chromium Esc hold is 1500 ms")
	expect(ChromiumPresentationPolicy.desktop_dwell_ms() == 500, "Desktop dwell is 500 ms")
	expect(ChromiumPresentationPolicy.pill_auto_hide_ms() == 3000, "Exit pill auto-hides after 3000 ms")

	var entered: Dictionary = policy.enter()
	expect(entered.presentation_changed and policy.is_active() and not policy.is_pill_visible(),
		"Entering presentation keeps the exit pill hidden by default")

	# Desktop dwell hover at top center reveals after 500 ms and auto-hides after 3000 ms.
	var pane_size := Vector2(1000, 700)
	policy.pointer_moved(Vector2(500, 12), pane_size, 1000)
	expect(policy.next_deadline_ms() == 1500, "Top-center hover arms 500 ms dwell")
	policy.tick(1499)
	expect(not policy.is_pill_visible(), "Pill stays hidden before 500 ms")
	var revealed: Dictionary = policy.tick(1500)
	expect(revealed.pill_changed and policy.is_pill_visible(), "Pill appears at 500 ms dwell")
	policy.tick(4499)
	expect(policy.is_pill_visible(), "Pill remains visible before 3000 ms")
	var hidden: Dictionary = policy.tick(4500)
	expect(hidden.pill_changed and not policy.is_pill_visible(), "Pill auto-hides after 3000 ms")

	# Touch downward drag starting at top of pane reveals the pill; mid-pane drag does not.
	expect(not policy.touch_down(1, Vector2(500, 140), pane_size), "Mid-pane touch is ignored")
	expect(policy.touch_down(4, Vector2(200, 55), pane_size), "Touches start tracking anywhere in the 56 pt top band")
	policy.touch_cancel_all()
	expect(not policy.touch_down(5, Vector2(200, 58), pane_size), "Touches below the 56 pt band stay with the page")
	expect(policy.touch_down(2, Vector2(200, 12), pane_size), "Top-edge touch starts tracking")
	var drag: Dictionary = policy.touch_move(2, Vector2(204, 46), 5000)
	expect(drag.touch_revealed and policy.is_pill_visible(), "Downward top drag reveals exit pill")
	policy.touch_up(2)
	policy.tick(8000)
	expect(not policy.is_pill_visible(), "Touch-revealed pill auto-hides after 3000 ms")

	# Short Esc press + release never exits; repeats do not restart timer; 1500 ms hold exits.
	policy.escape_down(false, false, 9000)
	policy.escape_up()
	policy.tick(11000)
	expect(policy.is_active(), "Short Esc release cancels hold")

	policy.escape_down(false, false, 12000)
	policy.escape_down(true, false, 12400)
	expect(policy.tick(12500).pill_changed, "Esc hold shows the exit hint at 500 ms")
	expect(policy.next_deadline_ms() == 13500, "Esc repeat must not restart the 1500 ms timer")
	policy.focus_lost()
	policy.tick(14000)
	expect(policy.is_active(), "Focus loss cancels Esc hold without exiting")

	policy.escape_down(false, false, 15000)
	var exited: Dictionary = policy.escape_down(true, false, 16500)
	expect(exited.exited and not policy.is_active(), "Holding Esc 1500 ms exits presentation mode")


func test_chrome_three_dots_menu_button_and_hidden_cmd_l() -> void:
	var chrome := Chrome.new()
	chrome._ready()
	expect(chrome.menu_button != null and chrome.menu_button.visible,
		"Every Chromium toolbar shows More options, which holds Session information")
	var opened := [0]
	chrome.menu_requested.connect(func(): opened[0] += 1)
	chrome.set_presentation_supported(true)
	expect(chrome.menu_button.visible, "Workspace Chromium panes show the vertical three-dot button")
	chrome.menu_button.pressed.emit()
	expect(opened[0] == 1, "Clicking three dots requests the browser toolbar menu")

	chrome.visible = false
	var cmd_l := InputEventKey.new()
	cmd_l.keycode = KEY_L
	cmd_l.pressed = true
	if OS.get_name() == "macOS": cmd_l.meta_pressed = true
	else: cmd_l.ctrl_pressed = true
	expect(not chrome.handle_shortcut(cmd_l), "Cmd/Ctrl+L does not focus a hidden address bar in presentation mode")
	chrome.free()


func test_session_information_moves_from_the_i_button_into_more_options() -> void:
	var chrome := Chrome.new()
	chrome._ready()
	expect(not "info_button" in chrome, "The circled i toolbar button is gone")
	expect(not chrome.info.visible, "Session information starts collapsed")
	var menu := PopupMenu.new()
	chrome.add_options(menu)
	var index := menu.get_item_index(Chrome.SESSION_INFO_ID)
	expect(index >= 0 and menu.get_item_text(index) == "Session information" and menu.is_item_checkable(index) and not menu.is_item_checked(index),
		"More options offers an unchecked Session information item")
	expect(chrome.options_action(Chrome.SESSION_INFO_ID) and chrome.info.visible, "Session information shows the session line")
	menu.clear()
	chrome.add_options(menu)
	expect(menu.is_item_checked(menu.get_item_index(Chrome.SESSION_INFO_ID)), "The item is checked while the line shows")
	expect(chrome.options_action(Chrome.SESSION_INFO_ID) and not chrome.info.visible, "Choosing it again hides the line")
	expect(not chrome.options_action(0), "Host items such as Presentation mode stay with the host")

	# A host without its own menu (side panel) gets the same item from the toolbar.
	var own: PopupMenu = chrome._own_options()
	expect(own == chrome.options_menu and own.get_item_index(Chrome.SESSION_INFO_ID) >= 0,
		"More options without a presentation host builds the toolbar's own menu")
	chrome.options_menu.id_pressed.emit(Chrome.SESSION_INFO_ID)
	expect(chrome.info.visible, "The toolbar's own menu toggles Session information")
	chrome.toggle_session_info()

	# Errors and security state still show without opening the menu.
	var chromium := FakeChromium.new()
	chromium.sandbox_enabled = false
	# Out of the tree, a session switch cannot release address focus.
	chrome.session = chromium
	chrome.refresh(chromium)
	expect(not chrome.info.visible and "sandbox disabled" in chrome.info.text, "A healthy session keeps its sandbox state in the collapsed line")
	chromium.failure_reason = "Chromium host exited"
	chrome.refresh(chromium)
	expect(chrome.info.visible and chrome.info.text == "Chromium host exited", "A failure opens the line without a click")
	menu.free()
	chrome.free()
	chromium.free()


func test_touch_toolbar_has_no_open_in_chrome_button() -> void:
	var chrome := Chrome.new()
	chrome._ready()
	var chromium := NativeChromium.new()
	chrome.touch_controls = false
	chrome.session = chromium
	chrome.refresh(chromium)
	expect(chrome.native_button.visible, "Desktop sessions that can open native Chrome show the button")
	chrome.touch_controls = true
	chrome.refresh(chromium)
	expect(not chrome.native_button.visible, "Touch toolbars never show Open all tabs in Chrome")
	chrome.free()
	chromium.free()


class NativeChromium extends FakeChromium:
	func can_open_native() -> bool:
		return true


func test_workspace_pane_presentation_toggle_layout_and_escape() -> void:
	var host := FakeHost.new()
	var chromium := FakeChromium.new()
	chromium.session_id = PaneAddress.id("c1")
	host.chromiums[PaneAddress.id("c1")] = chromium
	var pane := WorkspacePane.new()
	pane.host = host
	pane.key = "c1"
	pane.size = Vector2(960, 640)
	var clock := [1000]
	pane._presentation_clock = func(): return clock[0]
	host.add_child(pane)
	pane._ensure_content_kind()
	pane.chrome._ready()
	pane.find_bar._ready()

	expect(pane.chrome != null and pane.chrome.menu_button != null and pane.chrome.menu_button.visible,
		"Chromium WorkspacePane enables the three-dot menu button")
	expect(pane.presentation_exit_pill != null and not pane.presentation_exit_pill.visible,
		"Exit pill is created hidden by default")
	expect(is_equal_approx(pane.texture.offset_top, 84.0), "Normal mode offsets page below browser chrome")

	pane.set_presentation_mode(true)
	expect(pane.presentation_mode, "Presentation mode activates")
	expect(not pane.header_row.visible and not pane.header.visible and not pane.chrome.visible,
		"Presentation mode hides pane title row, header, tabs and toolbar")
	expect(is_equal_approx(pane.texture.offset_top, 0.0), "Page expands to top of pane")
	expect(not pane.presentation_exit_pill.visible, "Exit pill remains hidden immediately on entry")

	# Desktop dwell reveals pill; clicking pill exits and restores chrome.
	pane._presentation_pointer_moved(Vector2(480, 10), Vector2(960, 640), 1000)
	clock[0] = 1500
	pane.tick_presentation(1500)
	clock[0] = 1550
	pane._sync_presentation_pill()
	expect(pane.presentation_exit_pill.modulate.a > 0.0 and pane.presentation_exit_pill.modulate.a < 1.0,
		"Desktop exit pill slides and fades in")
	expect(pane.presentation_exit_pill.visible, "Desktop dwell hover reveals exit pill")
	pane.presentation_exit_pill.pressed.emit()
	expect(not pane.presentation_mode, "Clicking exit pill exits presentation mode")
	expect(pane.header_row.visible and pane.header.visible and pane.chrome.visible,
		"Exiting restores pane title row, header and browser chrome")
	expect(is_equal_approx(pane.texture.offset_top, 84.0), "Exiting restores page top offset")

	# Re-enter and test touch downward drag reveal + auto-hide.
	pane.set_presentation_mode(true)
	expect(not pane.presentation_touch_down(5, Vector2(300, 60), Vector2(960, 640)),
		"A touch below the 56 pt band belongs to the page")
	expect(pane.presentation_touch_down(3, Vector2(300, 12), Vector2(960, 640)),
		"Top-of-pane touch starts reveal tracking")
	clock[0] = 1750
	expect(not pane.presentation_touch_move(3, Vector2(304, 28), 1750), "Partial pull remains unclaimed")
	var partial := pane.presentation_exit_pill.position.y
	clock[0] = 1800
	expect(pane.presentation_touch_move(3, Vector2(304, 48), 1800),
		"Downward drag from top reveals exit pill")
	expect(pane.presentation_exit_pill.visible, "Exit pill becomes visible after top downward drag")
	expect(pane.presentation_exit_pill.position.y > partial, "Exit pill tracks the touch")
	expect(pane.presentation_touch_up(3), "Reveal touch reports consumed on lift")
	clock[0] = 2000
	pane._sync_presentation_pill()
	clock[0] = 4800
	pane.tick_presentation(4800)
	clock[0] = 5000
	pane._sync_presentation_pill()
	expect(not pane.presentation_exit_pill.visible, "Exit pill auto-hides after 3000 ms")

	# Short Esc press + release does not exit; 1500 ms Hold Esc exits and releases held input.
	expect(not pane.handle_presentation_escape(_esc_event(true, false), 5000),
		"Initial Esc press forwards to browser so short Esc works normally")
	expect(not pane.handle_presentation_escape(_esc_event(false, false), 5200),
		"Short Esc release cancels hold and forwards to browser")
	pane.tick_presentation(7000)
	expect(pane.presentation_mode, "Short Esc does not exit presentation mode")

	pane.handle_presentation_escape(_esc_event(true, false), 8000)
	expect(not pane.handle_presentation_escape(_esc_event(true, true), 8600),
		"Early Esc repeat does not exit or restart timer")
	expect(pane.handle_presentation_escape(_esc_event(true, true), 9500),
		"Holding Esc 1500 ms exits presentation mode")
	expect(not pane.presentation_mode, "Pane left presentation mode on 1500 ms Esc hold")
	expect(chromium.release_count == 1, "Esc-hold exit releases held Chromium input")
	expect(pane.handle_presentation_escape(_esc_event(false, false), 9600),
		"Trailing Esc release after hold-exit is consumed cleanly")
	expect(not pane.handle_presentation_escape(_esc_event(true, false), 9700),
		"Next fresh Esc after exit passes through normally")

	host.free()
	chromium.free()
