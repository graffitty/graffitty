extends "../../../../tests/llm-e2e/replay/replay.gd"
## Two clients on one workspace: the one that got input last sizes the main area.
## A second local connection stands in for a phone that claims a portrait area.
const PORTRAIT := Rect2(0, 34, 412, 846)


func tab_state(connection: Node) -> Dictionary:
	for tab in connection.topology.get("tabs", []):
		if int(tab.id) == host.workspace_layout.active:
			return tab
	return {}


func area_of(connection: Node) -> Rect2:
	var tabs: Dictionary = connection.topology.get("workspace_state", {}).get("tabs", {})
	var area: Array = tabs.get(str(host.workspace_layout.active), {}).get("area", [0, 0, 0, 0])
	return Rect2(area[0], area[1], area[2], area[3])


func owner_of(connection: Node) -> String:
	return str(tab_state(connection).get("size_owner", ""))


func until(predicate: Callable, seconds := 5.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000)
	while not predicate.call() and Time.get_ticks_msec() < deadline:
		await process_frame
	return predicate.call()


func phone_claims(phone: Node) -> void:
	var tab: int = host.workspace_layout.active
	phone.report_main_view(tab, host.pane_focus)
	var state: Dictionary = phone.topology.workspace_state
	phone.send_action("workspace_edit", -1, {"expected_revision": int(phone.topology.workspace_revision), "claim": true,
		"edit": {"op": "tab", "tab": tab, "layout": state.layout.tabs[str(tab)],
			"settings": {"area": [PORTRAIT.position.x, PORTRAIT.position.y, PORTRAIT.size.x, PORTRAIT.size.y]}}})


func play() -> void:
	var desktop: Node = host.session_backend.connection
	var fitted: Rect2 = host.workspace_view.window_fit_rect()
	check(await until(func(): return owner_of(desktop) == "self" and area_of(desktop).is_equal_approx(fitted)),
		"Attaching claims the main area for this window")
	var phone: Node = load("res://scenes/remote/RemoteConnection.gd").new()
	root.add_child(phone)
	phone.connect_shared({"workspace": desktop.workspace, "capabilities": {"require_workspace": true}})
	check(await until(func(): return phone.connected and owner_of(phone) == "other"), "A second client sees the area as another client's")
	var pane: Control = host.workspace_view.panes[host.pane_focus]
	var term: Control = host.sessions[host.active_session_id].term
	var desktop_width := pane.size.x
	var desktop_grid: Vector2i = term.get_grid_size()
	phone_claims(phone)
	check(await until(func(): return owner_of(desktop) == "other" and area_of(desktop).is_equal_approx(PORTRAIT)),
		"The desktop receives the phone's newer claim")
	await hold(0.5)
	check(owner_of(desktop) == "other" and host.workspace_view.content_rect().is_equal_approx(PORTRAIT),
		"The desktop letterboxes the phone's area without pushing its own size back")
	check(await until(func(): return pane.size.x < desktop_width and term.get_grid_size().x < desktop_grid.x),
		"The tiled pane and terminal both adopt the narrower phone dimensions")
	var held_size := pane.size
	var held_grid: Vector2i = term.get_grid_size()
	phone.report_main_activity()
	await phone.request_action("sync")
	for attempt in 3:
		host.session_backend.note_activity(host)
		host.workspace_view.refresh()
		check(host.workspace_view.content_rect().is_equal_approx(PORTRAIT) and pane.size.is_equal_approx(held_size) and term.get_grid_size() == held_grid,
			"Desktop input keeps the phone owner's frame and terminal grid while its claim is pending")
		check(await until(func(): return not host.session_backend.work_pending() and owner_of(desktop) == "other"),
			"The owner retains the tab during repeated desktop input")
	await hold(3.1)
	for pressed in [true, false]:
		var key := InputEventKey.new()
		key.keycode = KEY_SHIFT
		key.pressed = pressed
		Input.parse_input_event(key)
	check(await until(func(): return owner_of(desktop) == "self" and area_of(desktop).is_equal_approx(fitted)),
		"Input on the desktop takes the area back")
	check(await until(func(): return pane.size.x > held_size.x and term.get_grid_size().x > held_grid.x),
		"The desktop widens both the pane and the terminal after it becomes the owner")
	check(await until(func(): return owner_of(phone) == "other" and area_of(phone).is_equal_approx(fitted)),
		"The phone now letterboxes the desktop's area")
	phone_claims(phone)
	check(await until(func(): return owner_of(desktop) == "other"), "The phone claims again")
	root.size = Vector2i(1100, 760)
	root.content_scale_size = Vector2i(1100, 760)
	await hold(0.5)
	check(owner_of(desktop) == "other" and area_of(desktop).is_equal_approx(PORTRAIT),
		"Resizing the idle desktop window leaves the phone's area")
	for pressed in [true, false]:
		var key := InputEventKey.new()
		key.keycode = KEY_SHIFT
		key.pressed = pressed
		Input.parse_input_event(key)
	check(await until(func(): return (owner_of(desktop) == "self"
			and area_of(desktop).is_equal_approx(host.workspace_view.window_fit_rect())
			and not area_of(desktop).is_equal_approx(PORTRAIT))),
		"Input takes the area back at the resized window's size")
	phone.disconnect_remote()
	phone.queue_free()
