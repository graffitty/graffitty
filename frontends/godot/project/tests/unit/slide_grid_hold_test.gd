extends "res://tests/unit/test_case.gd"
## A Cmd+B slide that begins while an area claim is still open (the sidebar
## just unfolded): the owner's answer resizes the PTY mid-slide. The terminal
## keeps showing its last frame at the slide's grid
## (TerminalViewportUpdates.hold_grid) until the area settles after landing,
## so neither the reflow nor its blank frames show mid-slide.
const ViewportUpdates := preload("res://scenes/TerminalViewportUpdates.gd")


class GridTerminal extends Node:
	var grid := Vector2i(34, 20)
	func get_grid_size() -> Vector2i: return grid


func _viewport(terminal: GridTerminal) -> SubViewport:
	var viewport := SubViewport.new()
	viewport.set_meta("terminal_frame_events", true)
	viewport.set_meta("terminal_render_node", weakref(terminal))
	viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	return viewport


func test_a_held_terminal_draws_only_at_its_grid_until_released() -> void:
	var terminal := GridTerminal.new()
	var viewport := _viewport(terminal)
	ViewportUpdates.hold_grid(viewport, terminal.grid)
	ViewportUpdates.request(viewport)
	expect(viewport.render_target_update_mode == SubViewport.UPDATE_ONCE, "Output at the held grid still draws")
	ViewportUpdates.request(viewport)
	# The owner answers the open claim: 34 -> 21 columns, mid-slide.
	terminal.grid = Vector2i(21, 20)
	ViewportUpdates.request(viewport)
	expect(viewport.render_target_update_mode == SubViewport.UPDATE_DISABLED,
		"A frame at another grid waits, and cancels one already requested")
	expect(not ViewportUpdates.shows_held_grid(viewport), "The terminal no longer draws at the held grid")
	ViewportUpdates.release_grid(viewport)
	expect(viewport.render_target_update_mode == SubViewport.UPDATE_ONCE, "Released, the new grid draws at once")
	expect(ViewportUpdates.shows_held_grid(viewport), "Nothing is held any more")
	ViewportUpdates.request(viewport)
	expect(viewport.render_target_update_mode == SubViewport.UPDATE_ONCE, "Later output draws as usual")
	viewport.free()
	terminal.free()


func test_an_unheld_terminal_draws_at_any_grid() -> void:
	var terminal := GridTerminal.new()
	var viewport := _viewport(terminal)
	terminal.grid = Vector2i(36, 20)
	ViewportUpdates.request(viewport)
	expect(viewport.render_target_update_mode == SubViewport.UPDATE_ONCE, "Without a hold every frame draws")
	ViewportUpdates.release_grid(viewport)
	expect(viewport.render_target_update_mode == SubViewport.UPDATE_ONCE, "Releasing nothing changes nothing")
	viewport.free()
	terminal.free()


const Hold := preload("res://scenes/SlideGridHold.gd")


func _never(_key: String, _resizes: int) -> bool:
	return false


func test_a_landing_shows_every_terminal_together_once_each_shows_its_new_size() -> void:
	var hold := Hold.new()
	var added := hold.slide({"t1": Vector2i(34, 20), "t2": Vector2i(34, 20)}, {"t1": 3, "t2": 5})
	expect(added == ["t1", "t2"], "Sliding holds both terminals")
	expect(hold.slide({"t1": Vector2i(21, 20)}, {"t1": 4}).is_empty() and hold.resizes.t1 == 3,
		"A refresh mid-slide keeps the grid and resize count from the slide's start")
	var released := hold.land({"t1": Vector2i(21, 20), "t2": Vector2i(21, 20)}, 1000)
	expect(released.is_empty(), "Landing alone shows nothing: the resize may still be blank (%s)" % [released])
	expect(hold.deadline == 1000 + Hold.TIMEOUT_MSEC, "The landing fixes the deadline")
	var drawn := {}
	var asked := {}
	var shows := func(key: String, resizes: int) -> bool:
		asked[key] = resizes
		return drawn.get(key, false)
	expect(hold.poll(false, 1100, shows).is_empty() and asked.is_empty(), "An unsettled area asks nobody")
	# t2's program repaints first, as in dedges202: it must not show alone.
	drawn.t2 = true
	expect(hold.poll(true, 1110, shows).is_empty(), "One repainted terminal waits for the other")
	expect(hold.holds("t1") and hold.holds("t2"), "Both keep their frames")
	drawn.t1 = true
	released = hold.poll(true, 1125, shows)
	expect(released.size() == 2 and "t1" in released and "t2" in released, "Both show in the same frame (%s)" % [released])
	expect(asked == {"t1": 3, "t2": 5}, "Each is asked against its count from the slide's start (%s)" % [asked])
	expect(hold.grids.is_empty() and hold.resizes.is_empty() and hold.deadline == 0, "Nothing is held after")


func test_a_grid_the_landing_left_alone_does_not_hold_the_others() -> void:
	var hold := Hold.new()
	hold.slide({"t1": Vector2i(34, 20), "t2": Vector2i(50, 20)}, {"t1": 0, "t2": 0})
	hold.land({"t1": Vector2i(21, 20), "t2": Vector2i(50, 20)}, 1000)
	# As WorkspaceView._handed_over: a grid still at its held size shows once
	# the area settled (the owner's resizes come before its answer); a
	# resized one once its program drew at the new size.
	var now := {"t1": Vector2i(21, 20), "t2": Vector2i(50, 20)}
	var drawn := {"t1": false}
	var shows := func(key: String, _resizes: int) -> bool: return now[key] == hold.grids[key] or drawn.get(key, false)
	expect(hold.poll(true, 1050, shows).is_empty(), "The resized one has not repainted: both wait")
	drawn.t1 = true
	var released := hold.poll(true, 1060, shows)
	expect(released.size() == 2, "Repainted, it shows with the unchanged one, which never waited for a resize (%s)" % [released])


func test_one_terminal_that_never_repaints_holds_the_group_at_most_the_limit() -> void:
	var hold := Hold.new()
	hold.slide({"t1": Vector2i(34, 20), "t2": Vector2i(34, 20)}, {"t1": 0, "t2": 0})
	hold.land({"t1": Vector2i(21, 20), "t2": Vector2i(21, 20)}, 1000)
	var only_t2 := func(key: String, _resizes: int) -> bool: return key == "t2"
	expect(hold.poll(true, 1200, only_t2).is_empty(), "Settled, t2 waits for t1's repaint")
	expect(hold.poll(true, 1200 + Hold.HANDOFF_MSEC - 1, only_t2).is_empty(), "Within HANDOFF_MSEC both still wait")
	var released := hold.poll(true, 1200 + Hold.HANDOFF_MSEC, only_t2)
	expect(released.size() == 2, "Then both show together (%s)" % [released])


func test_a_terminal_that_never_repaints_shows_soon_after_the_area_settles() -> void:
	var hold := Hold.new()
	hold.slide({"t1": Vector2i(34, 20)}, {"t1": 0})
	hold.land({"t1": Vector2i(21, 20)}, 1000)
	# A cleared full-screen program, or one that stays silent, never draws.
	expect(hold.poll(false, 1150, _never).is_empty() and hold.settled_at == 0, "The wait starts once the area settles")
	expect(hold.poll(true, 1200, _never).is_empty() and hold.settled_at == 1200, "Settled: it waits for the repaint")
	expect(hold.poll(true, 1200 + Hold.HANDOFF_MSEC - 1, _never).is_empty(), "Within HANDOFF_MSEC it still waits")
	expect(hold.poll(true, 1200 + Hold.HANDOFF_MSEC, _never) == ["t1"], "Then the cleared screen shows anyway")
	expect(hold.grids.is_empty() and hold.resizes.is_empty() and hold.deadline == 0 and hold.settled_at == 0, "Nothing is held after")
	expect(Hold.HANDOFF_MSEC <= 100, "A silent shell or clear never stays frozen past GPUI's hold limit")


func test_the_fallback_deadline_is_fixed_by_the_first_landing() -> void:
	var hold := Hold.new()
	hold.slide({"t1": Vector2i(34, 20)})
	hold.land({"t1": Vector2i(21, 20)}, 1000)
	# Every refresh after landing lands again: the deadline must not move.
	for now in [1100, 1400, 2000]:
		hold.land({"t1": Vector2i(21, 20)}, now)
	expect(hold.deadline == 1000 + Hold.TIMEOUT_MSEC, "Refreshes keep the first deadline (%d)" % hold.deadline)
	expect(hold.poll(false, 1000 + Hold.TIMEOUT_MSEC - 1, _never).is_empty(), "Unsettled, it waits until the deadline")
	expect(hold.poll(false, 1000 + Hold.TIMEOUT_MSEC, _never) == ["t1"], "Unsettled, it shows at the deadline")


func test_a_new_slide_resumes_the_hold_and_a_vanished_terminal_lets_go() -> void:
	var hold := Hold.new()
	hold.slide({"t1": Vector2i(34, 20), "t2": Vector2i(34, 20)}, {"t1": 1, "t2": 1})
	hold.land({"t1": Vector2i(21, 20), "t2": Vector2i(21, 20)}, 1000)
	expect(hold.poll(true, 1050, _never).is_empty() and hold.settled_at == 1050, "Landed and settled, both wait")
	hold.slide({"t1": Vector2i(21, 20)}, {"t1": 2})
	expect(hold.deadline == 0 and hold.settled_at == 0, "Sliding again clears the deadline and the settled wait")
	expect(hold.grids.t1 == Vector2i(34, 20) and hold.resizes.t1 == 1, "It keeps the shown grid and its first count")
	expect(hold.poll(true, 9999, func(_key, _resizes): return true).is_empty(), "Mid-slide nothing shows, settled or drawn")
	var released := hold.land({"t1": Vector2i(36, 20)}, 5000)
	expect(released == ["t2"] and not hold.resizes.has("t2"), "A terminal gone from the view lets go (%s)" % [released])
	expect(hold.deadline == 5000 + Hold.TIMEOUT_MSEC, "The new landing fixes a new deadline")
	expect(hold.release_all() == ["t1"] and hold.grids.is_empty() and hold.resizes.is_empty(), "Typing shows everything at once")
