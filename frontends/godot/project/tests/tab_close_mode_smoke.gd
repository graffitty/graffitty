extends "res://tests/tab_overflow_smoke.gd"
## Close-mode margin, timeouts and animated viewport sizing share the Rust core
## across workspace tabs (TabStrip) and browser tabs (ChromiumTabStrip).
const TabStrip := preload("res://scenes/TabStrip.gd")
const ChromiumTabStrip := preload("res://scenes/ChromiumTabStrip.gd")
const TabStripNavigation := preload("res://scenes/TabStripNavigation.gd")


func _mouse_motion(at: Vector2) -> InputEventMouseMotion:
	var event := InputEventMouseMotion.new()
	event.position = at
	event.global_position = at
	return event


func _mouse_press(at: Vector2) -> InputEventMouseButton:
	var event := InputEventMouseButton.new()
	event.button_index = MOUSE_BUTTON_LEFT
	event.pressed = true
	event.position = at
	event.global_position = at
	return event


func run() -> void:
	root.unfocusable = true
	test_tab_strip_and_chromium_strip_use_shared_close_margin_and_exit_timer()
	test_chromium_scaled_canvas_keeps_close_margin_in_local_strip_units()
	test_touch_close_timeout_uses_shared_duration_and_extends_while_dragging()
	test_navigation_viewport_keeps_collapsing_chromium_tab_visible()
	test_chromium_close_visibility_uses_shared_core()
	await test_scrolled_chromium_close_keeps_animated_scroll_range()
	quit(1 if failures else 0)


func test_tab_strip_and_chromium_strip_use_shared_close_margin_and_exit_timer() -> void:
	for script in [TabStrip, ChromiumTabStrip]:
		var strip: ScrollContainer = script.new()
		Engine.get_main_loop().root.add_child(strip)
		strip.position = Vector2(20.0, 10.0)
		strip.size = Vector2(300.0, 34.0)
		strip.reconcile([{"id": 1, "title": "One"}, {"id": 2, "title": "Two"}, {"id": 3, "title": "Three"}], 1)
		strip._fit()
		strip._request_close(2)
		if strip._closing_touch:
			strip._closing_touch = false
			strip._close_exit_timer.stop()
		check(strip._closing_available > 0.0, "Requesting close locks strip width")
		# Pointer inside the +60x40 right/bottom margin keeps closing mode alive.
		strip._input(_mouse_motion(strip.position + strip.size + Vector2(59.0, 39.0)))
		check(strip._close_exit_timer.is_stopped(), "Pointer within 60x40 margin does not start exit timer")
		check(strip._closing_available > 0.0, "Width stays constrained inside margin")
		# Moving outside starts the shared 0.3 s exit timer.
		strip._input(_mouse_motion(strip.position + strip.size + Vector2(61.0, 10.0)))
		check(not strip._close_exit_timer.is_stopped(), "Leaving margin starts close exit timer")
		check(is_equal_approx(strip._close_exit_timer.wait_time, strip._close_exit_duration), "Exit timer uses shared close exit duration")
		# Returning inside cancels the pending exit.
		strip._input(_mouse_motion(strip.position + Vector2(10.0, 10.0)))
		check(strip._close_exit_timer.is_stopped(), "Re-entering margin stops exit timer")
		check(strip._closing_available > 0.0, "Re-entering keeps close mode active")
		# Pressing outside exits close mode immediately.
		strip._input(_mouse_press(strip.position + Vector2(10.0, strip.size.y + 45.0)))
		check(strip._closing_available < 0.0, "Pressing outside margin exits close mode immediately")
		check(strip._close_exit_timer.is_stopped(), "Immediate exit clears close timer")
		strip.free()


func test_chromium_scaled_canvas_keeps_close_margin_in_local_strip_units() -> void:
	var holder := Control.new()
	holder.position = Vector2(40.0, 20.0)
	holder.scale = Vector2(0.5, 0.5)
	Engine.get_main_loop().root.add_child(holder)
	var strip: ScrollContainer = ChromiumTabStrip.new()
	strip.size = Vector2(300.0, 34.0)
	holder.add_child(strip)
	strip.reconcile([{"id": 1, "title": "A"}, {"id": 2, "title": "B"}, {"id": 3, "title": "C"}], 1)
	strip._fit()
	strip._request_close(2)
	if strip._closing_touch:
		strip._closing_touch = false
		strip._close_exit_timer.stop()
	var xform := strip.get_global_transform_with_canvas()
	strip._input(_mouse_motion(xform * (strip.size + Vector2(59.0, 39.0))))
	check(strip._close_exit_timer.is_stopped(), "Scaled Chromium strip keeps pointer inside local 60x40 margin")
	strip._input(_mouse_motion(xform * (strip.size + Vector2(61.0, 10.0))))
	check(not strip._close_exit_timer.is_stopped(), "Scaled Chromium strip starts exit timer past local 60x40 margin")
	strip._input(_mouse_press(xform * Vector2(10.0, strip.size.y + 45.0)))
	check(strip._closing_available < 0.0, "Outside press exits scaled Chromium close mode immediately")
	holder.free()


func test_touch_close_timeout_uses_shared_duration_and_extends_while_dragging() -> void:
	var strip: ScrollContainer = TabStrip.new()
	Engine.get_main_loop().root.add_child(strip)
	strip._closing_available = 300.0
	strip._closing_touch = true
	strip._dragging = true
	strip._close_exit_timer.start(strip._touch_close_exit_duration)
	strip._close_exit_timer.timeout.emit()
	check(strip._closing_available == 300.0, "Touch close mode stays active while a drag is in progress")
	check(not strip._close_exit_timer.is_stopped(), "Drag restarts the touch close timer")
	check(is_equal_approx(strip._close_exit_timer.wait_time, strip._touch_close_exit_duration), "Touch close timer uses shared 2 s duration")
	strip._dragging = false
	strip._close_exit_timer.timeout.emit()
	check(strip._closing_available < 0.0, "Touch close mode exits once idle timeout elapses")
	strip.free()


func test_navigation_viewport_keeps_collapsing_chromium_tab_visible() -> void:
	var holder := Control.new()
	holder.size = Vector2(640.0, 42.0)
	Engine.get_main_loop().root.add_child(holder)
	var tabs: ScrollContainer = ChromiumTabStrip.new()
	holder.add_child(tabs)
	tabs.plus.reparent(holder)
	var nav: Node = TabStripNavigation.new()
	holder.add_child(nav)
	nav.configure(holder, tabs, func(): pass)
	tabs.reconcile([{"id": 1, "title": "One"}, {"id": 2, "title": "Two"}, {"id": 3, "title": "Three"}], 1)
	nav.layout(8.0, 8.0, 8.0)
	# Finish the initial layout before measuring the closing animation.
	tabs._fit()
	tabs._process_body(0.0)
	tabs._process_body(tabs._bounds_duration)
	var before_width: float = tabs.size.x
	tabs._request_close(2)
	tabs.reconcile([{"id": 1, "title": "One"}, {"id": 3, "title": "Three"}], 1)
	nav.layout(8.0, 8.0, 8.0)
	check(not tabs._closing_tabs.is_empty(), "Closing a Chromium tab keeps a collapsing slot")
	check(tabs.size.x >= before_width - 0.5, "TabStripNavigation keeps the collapsing tab inside the viewport: %.1f vs %.1f" % [tabs.size.x, before_width])
	holder.free()


func test_chromium_close_visibility_uses_shared_core() -> void:
	var strip: ScrollContainer = ChromiumTabStrip.new()
	Engine.get_main_loop().root.add_child(strip)
	strip.size = Vector2(500.0, 34.0)
	strip.reconcile([{"id": 1, "title": "One"}, {"id": 2, "title": "Two"}], 1)
	check(is_equal_approx(strip._narrow_width, 100.0), "ChromiumTabStrip caches shared narrow width threshold")
	var selected_btn: Button = strip.buttons[1]
	var inactive_btn: Button = strip.buttons[2]
	strip._fit_button(selected_btn, 40.0, 34.0)
	check(not selected_btn.get_node("Close").visible, "Below minimum width hides close even on the selected tab")
	strip._fit_button(selected_btn, 80.0, 34.0)
	strip._fit_button(inactive_btn, 80.0, 34.0)
	strip._update_close_visibility(inactive_btn, true)
	check(selected_btn.get_node("Close").visible, "Narrow selected Chromium tab shows close")
	check(not inactive_btn.get_node("Close").visible, "Narrow inactive Chromium tab hides close even on hover")
	strip._fit_button(selected_btn, 160.0, 34.0)
	strip._fit_button(inactive_btn, 160.0, 34.0)
	check(selected_btn.get_node("Close").visible, "Wide selected Chromium tab shows close")
	check(not inactive_btn.get_node("Close").visible, "Wide inactive Chromium tab hides close at rest")
	strip._update_close_visibility(inactive_btn, true)
	var touch := preload("res://scenes/input/InteractionProfile.gd").touch_controls()
	check(inactive_btn.get_node("Close").visible == (not touch), "Wide inactive Chromium tab reveals close on hover only off touch")
	var core: RefCounted = strip._tab_strip_core
	check(core.chromium_close_visible(160.0, 64.0, false, true, false), "Shared core reveals wide inactive close on desktop hover")
	check(not core.chromium_close_visible(160.0, 64.0, false, true, true), "Shared core hides wide inactive close on touch")
	strip.free()


func test_scrolled_chromium_close_keeps_animated_scroll_range() -> void:
	var holder := Control.new()
	root.add_child(holder)
	var strip := ChromiumTabStrip.new()
	holder.add_child(strip)
	strip.plus.reparent(holder)
	strip.size = Vector2(200, 34)
	var pages := []
	for id in range(1, 11):
		pages.append({"id": id, "title": "Page %d" % id})
	strip.reconcile(pages, 9)
	for frame in 3: await process_frame
	strip.set_process(false)
	strip.scroll_horizontal = 1000
	check(absf(strip.scroll_horizontal - 467.0) <= 1.0, "Ten 64-point tabs have nine scrollable gaps")
	strip._request_close(10)
	pages.pop_back()
	strip.reconcile(pages, 9)
	# Drive the actual animation, letting ScrollContainer sort its child between samples.
	# Without the production layout hook the range jumps straight to nine tabs.
	var half := strip._bounds_duration * 0.5
	for sample in [Vector2(0, 467), Vector2(half, 416.75), Vector2(half, 400)]:
		strip._process_body(sample.x)
		strip.set_process(false)
		for frame in 2: await process_frame
		var bar := strip.get_h_scroll_bar()
		check(absf(bar.max_value - bar.page - sample.y) <= 1.0,
			"Chromium scroll range follows collapsing slot at %.2f" % sample.y)
		check(absf(strip.scroll_horizontal - sample.y) <= 1.0,
			"Rightmost Chromium scroll follows the shrinking range at %.2f" % sample.y)
	holder.free()
