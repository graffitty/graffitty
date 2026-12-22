extends "res://tests/mods_fixture.gd"

const PaneAddress := preload("res://scenes/PaneAddress.gd")
## The Agents window renders the Agents mod from published rows: sections,
## captions, connected panes, fold, pin and focus. Isolated UI fixture.

func wait_past_double_click() -> void:
	await create_timer(0.45).timeout
	pump()

func run() -> void:
	setup()
	var now := int(Time.get_unix_time_from_system())
	for index in 5:
		app.agents.rows.append({"id": "test-%d" % index, "key": PaneAddress.key(index),
			"title": ["Review the release", "Permission needed", "Tests complete", "Implement the agent list", "Ready for a task"][index],
			"provider": ["claude", "pi", "codex", "pi", "opencode"][index],
			"status": ["idle", "blocked", "done", "working", "idle"][index],
			"section": ["Pinned", "Needs you", "Done", "Working", "Idle"][index],
			"at": now - index * 70, "focused": false, "pinned": index == 0, "remote": "", "session": ""})
	app.agents.trees["test-3"] = [{"key": "t9", "kind": "chromium", "title": "Docs", "status": "", "icon": "chromium", "lines": ["└"], "host_id": host.get_instance_id()}]
	app.agents.changed.emit()
	var dialog: Window = PanelWindow.open(host, "agents")
	await settle()
	check(dialog.load_error.is_empty() and dialog.view.last_error().is_empty(), "Agents mod loads and renders: " + dialog.view.last_error())
	check(is_instance_valid(dialog._desktop) and dialog._desktop.side == "left" and not dialog.visible, "Agents docks into the left sidebar by default")
	# The rest exercises the floating window, as a title double-click leaves it.
	dialog.float_native()
	await settle()
	check(dialog.visible and dialog._desktop.side.is_empty(), "Undocking floats the window again")
	check(not dialog.exclusive and not dialog.unresizable, "Non-modal, draggable/resizable normal window")
	var shown := texts(dialog)
	check("Pinned  1" in shown and "Needs you  1" in shown and "Working  1" in shown, "Five section headers with counts: %s" % [shown])
	check("Review the release" in shown and "Docs" in shown, "Rows and connected panes are drawn")
	check("<1m" in shown and "2m" in shown, "Herdr elapsed times")
	var keys: PackedStringArray = dialog.view.hit_keys()
	check("sub-test-3|t9" in keys and "fold-test-3" in keys, "Connected pane row and its fold chevron exist")
	dialog.view.click("fold-test-3")
	await settle()
	check(not "sub-test-3|t9" in dialog.view.hit_keys() and "1" in texts(dialog), "Folding hides connected panes and shows their count")
	dialog.view.click("sec-Done")
	await settle()
	check(not "Tests complete" in texts(dialog), "Group folds")
	dialog.view.click("sec-Done")
	await settle()
	check("Tests complete" in texts(dialog), "Group unfolds")
	# Hovering a row swaps its time for the pin; pinning never focuses.
	var row: Rect2 = dialog.view.hit_rect("ag-test-0")
	dialog.view.hover_at(row.get_center())
	await settle()
	dialog.view.render_now()
	check("pin-test-0" in dialog.view.hit_keys() and not "time-test-0" in dialog.view.hit_keys(), "Hover shows the pin in place of the time")
	dialog.view.click("pin-test-0")
	pump()
	check(app.agents.pinned.get("test-0") == false and app.agents.focused.is_empty(), "Pin does not select")
	dialog.view.click("ag-test-3")
	pump()
	check(app.agents.focus_count == 1, "First release focuses immediately")
	await wait_past_double_click()
	check(app.agents.focused == "test-3" and not app.agents.fitted, "Single click focuses without fitting")
	var target: Rect2 = dialog.view.hit_rect("ag-test-3")
	dialog.view.click("ag-test-3")
	pump()
	check(app.agents.focus_count == 2 and not app.agents.fitted, "Reveal before the second click")
	for pressed in [true, false]:
		var event := InputEventMouseButton.new()
		event.position = dialog.view.get_global_transform_with_canvas() * target.get_center()
		event.button_index = MOUSE_BUTTON_LEFT
		event.pressed = pressed
		event.double_click = pressed
		dialog.push_input(event, true)
	pump()
	check(app.agents.focused == "test-3" and app.agents.fitted and app.agents.focus_count == 3, "Double click fits the agent pane once")
	await wait_past_double_click()
	check(app.agents.focus_count == 3, "No delayed reveal after a double-click")
	dialog.view.click("fold-test-3")
	await settle()
	dialog.view.render_now()
	dialog.view.click("sub-test-3|t9")
	pump()
	check(host.focused_key == "t9", "Connected pane row focuses that pane in its host")
	check(dialog.visible, "Selecting a row leaves Agents open")
	# Title-only updates re-render without losing fold state.
	dialog.view.click("fold-test-3")
	app.agents.rows[0].title = "Retitled"
	app.agents.changed.emit()
	await settle()
	check("Retitled" in texts(dialog) and not "sub-test-3|t9" in dialog.view.hit_keys(), "Title updates keep the folded state")
	# Captions: one per consecutive server/session; local shows session only.
	var contexts := [["", "work"], ["", "work"], ["build", "api"], ["build", "api"], ["build", "web"]]
	for index in 5:
		app.agents.rows[index].section = "Idle"
		app.agents.rows[index].status = "idle"
		app.agents.rows[index].remote = contexts[index][0]
		app.agents.rows[index].session = contexts[index][1]
	app.agents.changed.emit()
	await settle()
	shown = texts(dialog)
	check("work" in shown and "build · api" in shown and "build · web" in shown and shown.count("build · api") == 1, "Repeated server/session is skipped; local omits the server name: %s" % [shown])
	for index in [0, 2, 4]:
		var caption_rect: Rect2 = dialog.view.hit_rect("ctx-test-%d" % index)
		var agent_rect: Rect2 = dialog.view.hit_rect("ag-test-%d" % index)
		check(caption_rect.has_area() and caption_rect.end.y <= agent_rect.position.y,
			"Server/session caption ends above its agent row %d" % index)
	var full_caption: float = dialog.view.hit_rect("ctx-test-0").size.y
	var tall: Vector2i = dialog.size
	dialog.size = Vector2i(tall.x, 120)
	await settle()
	dialog.view.render_now()
	check(full_caption > 8.0 and dialog.view.hit_rect("ctx-test-0").size.y == full_caption, "An overflowing list scrolls instead of squashing captions")
	dialog.size = tall
	await settle()
	dialog.set_compact(true)
	await settle()
	shown = texts(dialog)
	check("1" in shown and "5" in shown and not "Idle  5" in shown, "Compact mode has numbered agents, no groups")
	check(not dialog.footer.visible, "Compact mode removes the footer")
	check(dialog.view.get_tooltip(dialog.view.hit_rect("ag-test-2").get_center()) == "build · api · Tests complete", "Compact tooltip identifies the remote computer, session and agent")
	check(dialog.view.get_tooltip(dialog.view.hit_rect("ag-test-0").get_center()) == dialog.tr("This Computer") + " · work · Retitled", "Local agent tooltip identifies this computer")
	dialog.view.click("ag-test-2")
	await wait_past_double_click()
	check(app.agents.focused == "test-2", "Compact rows focus the same agent")
	app.agents.trees["test-3"].append({"key": "t17", "kind": "agent", "title": "Remote child", "provider": "pi", "icon": "pi", "status": "idle", "lines": ["└"], "row_id": "child", "away_id": "child"})
	app.agents.changed.emit()
	await settle()
	dialog.view.click("ag-sub-test-3|t17")
	await wait_past_double_click()
	check(app.agents.focused == "child", "Compact background child routes to its session and pane")
	dialog.set_compact(false)
	await settle()
	check("Idle  5" in texts(dialog), "Expanding restores grouped rows")
	dialog.view.click("fold-test-3")
	await settle()
	app.agents.focused = ""
	dialog.view.click("sub-test-3|t17")
	await wait_past_double_click()
	check(app.agents.focused == "child", "Expanded background child uses the same destination")
	# Keep the same JS copy (and its fold state) across changes of presentation.
	var replacement := Host.new()
	replacement.application = app
	root.add_child(replacement)
	var other_window := Window.new()
	root.add_child(other_window)
	var independent := Host.new()
	independent.application = app
	other_window.add_child(independent)
	app.hosts.append(independent)
	var independent_dialog: Window = PanelWindow.open(independent, "agents")
	var copy: int = dialog.view.copy_id()
	app.agents.selections = {host.get_instance_id(): "test-1", replacement.get_instance_id(): "test-2"}
	for current: Host in [replacement, host, replacement]:
		app.hosts = [current, independent]
		space.test_hosts = [current]
		app.agents.changed.emit()
		await settle()
		dialog.set_compact(current == replacement)
		dialog.view.render_now()
		check(independent_dialog.source == independent and independent_dialog._props().window == independent.get_instance_id(),
			"The other workspace window keeps its own panel source")
		var selection: String = app.agents.selected_id(current)
		check(dialog.source == current and dialog._props().window == current.get_instance_id() and dialog.view.copy_id() == copy,
			"The retained panel follows the presenting host and its selection topic")
		check(dialog.view.click("ag-" + selection), "Selected agent is actionable in this presentation")
		await wait_past_double_click()
		check(app.mods.last_action_host == current and app.agents.focused == selection, "Agent action resolves the current presentation")
	host.queue_free()
	await settle()
	check(dialog.source == replacement, "Freeing the outgoing host keeps the surviving panel bound")
	dialog.set_compact(false)
	app.agents.rows.clear()
	app.agents.changed.emit()
	await settle()
	check(has_text(dialog, "No agent status yet"), "Empty list explains itself")
	independent_dialog.queue_free()
	dialog.queue_free()
	await settle()
	finish("AGENTS_DIALOG")
