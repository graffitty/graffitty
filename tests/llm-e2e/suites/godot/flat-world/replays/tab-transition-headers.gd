extends "../../../../replay/replay.gd"
## Replays tests/llm-e2e/suites/shared/flat-world/tab-transition-headers.md
##
## Transition captures mirror the live pane-header mod, so a header state that
## changes mid-animation shows in the flying panes. Zoomed-out (compact)
## titles must keep the state they had before the click, and arrive in the
## state they land with, on touch and on desktop.

const ACTIONS := ["filetree", "chromium", "split_right", "split_down", "close"]


func shown_actions(header: Control) -> Array:
	return ACTIONS.filter(func(part): return header.has_part(part))


func header_height(view: Control, pane: Control) -> float:
	return view.view_point(pane.position).distance_to(view.view_point(pane.position + Vector2(0, pane.body.position.y)))


## Zooms out until the focused pane's title is compact.
func zoom_out() -> void:
	var view: Control = host.workspace_view
	var pane: Control = view.panes[host.pane_focus]
	await point_at(content(Vector2(.5, .5)))
	await pinch(9.0 / maxf(header_height(view, pane), 1.0))
	await camera_at_rest()
	check(pane.compact_header, "Setup: zoomed out, %s shows a compact title" % pane.key)


## Header state of the active tab's panes: key -> shown actions.
func header_states() -> Dictionary:
	var view: Control = host.workspace_view
	var states := { }
	for key in view.panes:
		var pane: Control = view.panes[key]
		if is_instance_valid(pane) and pane.visible and pane.is_node_ready():
			states[key] = shown_actions(pane.header)
	return states


func set_touch(touch: bool) -> void:
	for pane in host.workspace_view.panes.values():
		if is_instance_valid(pane): pane.header.set_touch_presentation(touch)


## A window-pixel rectangle around a pane header, where its icons would draw.
func header_rect(header: Control) -> Rect2:
	var a := on(header, Vector2.ZERO)
	var b := on(header, Vector2.ONE)
	return Rect2(a.min(b), (b - a).abs()).grow(4)


## Bright marks in `b` with nothing bright under them in `a`, as a share of
## `a`'s marks: icons that appear where the title strip was plain.
func marks_added(a: Image, b: Image, rect: Rect2) -> float:
	var before: Dictionary = luma(a, rect)
	var after: Dictionary = luma(b, rect)
	var sorted: PackedFloat32Array = before.v.duplicate()
	sorted.sort()
	if sorted.is_empty(): return 0.0
	var ground: float = sorted[sorted.size() / 2]
	var marks := 0
	var added := 0
	var count := mini(before.v.size(), after.v.size())
	for i in count:
		if before.v[i] > ground + 0.25: marks += 1
		if after.v[i] > ground + 0.25 and before.v[i] < ground + 0.1: added += 1
	return float(added) / maxf(marks, 20.0)


func switch(index: int, presentation: String) -> void:
	set_touch(presentation == "touch")
	await camera_at_rest()
	var leaving := header_states()
	var leaving_headers := { }
	var rects := { }
	for key in leaving:
		leaving_headers[key] = host.workspace_view.panes[key].header
		rects[key] = header_rect(leaving_headers[key])
	for button in host.workspace_view.tab_bar.tabs.buttons.values():
		button.tooltip_text = ""
	await point_at(tab_grip(index))
	var during_leaving := { }
	var during_arriving := { }
	var flying: Array[bool] = []
	var frames := await frames_during(
		tap,
		func():
			var t: float = host.world.tab_fx_t
			flying.append(t >= 0.0)
			if t >= 0.0:
				for key in leaving_headers:
					var header: Control = leaving_headers[key]
					if is_instance_valid(header) and header.is_inside_tree():
						during_leaving[str(shown_actions(header))] = key
				# Arriving panes take touch presentation as soon as they exist.
				set_touch(presentation == "touch")
				for key in host.workspace_view.panes:
					if leaving_headers.has(key): continue
					var pane: Control = host.workspace_view.panes[key]
					if is_instance_valid(pane) and pane.is_node_ready():
						if not during_arriving.has(key): during_arriving[key] = { }
						during_arriving[key][str(shown_actions(pane.header))] = true
			return not flying[-1],
	)
	check(flying.size() > 1 and flying[0], "%s: the switch animates" % presentation)
	await camera_at_rest()
	var landed := header_states()
	for key in landed:
		check(host.workspace_view.panes[key].compact_header, "%s: %s lands with a compact title" % [presentation, key])
	var leaving_states: Array = during_leaving.keys()
	var expected_leaving: Array = leaving.values().map(func(actions): return str(actions))
	check(
		leaving_states.all(func(state): return state in expected_leaving),
		"%s: leaving titles keep their icons as before the click (%s, before %s)" % [presentation, leaving_states, expected_leaving],
	)
	for key in during_arriving:
		var seen: Array = during_arriving[key].keys()
		check(
			landed.has(key) and seen.all(func(state): return state == str(landed[key])),
			"%s: arriving %s shows the icons it lands with (%s, landed %s)" % [presentation, key, seen, landed.get(key)],
		)
	var evidence := evidence_path("tab-transition-headers-%d" % OS.get_process_id())
	DirAccess.make_dir_recursive_absolute(evidence)
	frames[0].save_png(evidence.path_join("%s-%d-before.png" % [presentation, index]))
	frames[1].save_png(evidence.path_join("%s-%d-first.png" % [presentation, index]))
	frames[-2].save_png(evidence.path_join("%s-%d-last.png" % [presentation, index]))
	frames[-1].save_png(evidence.path_join("%s-%d-landed.png" % [presentation, index]))
	print("TAB_TRANSITION_HEADERS_EVIDENCE ", evidence)
	# Pixels: the first animated frame draws the leaving titles as the last
	# still one did, with no icon added.
	for key in rects:
		var added := marks_added(frames[0], frames[1], rects[key])
		check(added < 0.15, "%s: the first animated frame adds no icons to %s's title (%d%% new ink)" % [presentation, key, roundi(added * 100)])
	for key in landed:
		var rect := header_rect(host.workspace_view.panes[key].header)
		var added := marks_added(frames[-1], frames[-2], rect)
		check(added < 0.15, "%s: the last animated frame draws %s's title as it lands (%d%% extra ink)" % [presentation, key, roundi(added * 100)])


func play() -> void:
	check(await switch_to_world("flat-2d"), "Setup: Flat 2D world")
	await open_tabs(2)
	for i in 2:
		await select_tab(i)
		await camera_at_rest()
		await zoom_out()
	await select_tab(0)
	await camera_at_rest()
	for presentation in ["touch", "desktop"]:
		await say("%s: switch to the second tab and back" % presentation.capitalize())
		await switch(1, presentation)
		await switch(0, presentation)
