extends "res://tests/terminal_space_smoke.gd"
## Two windows of one app on a private server; tabs move between them through
## TerminalApplication.move_workspace, as a cross-window tab drag does.
## Run through tests/godot/session_workspace_repeat_e2e.py, which starts the
## server with GRAFFITTY_TEST_WORKSPACE_REJECTION=1 so every request refused
## with "Session is not in this workspace" is logged with its type, method and
## target. This smoke drives the moves, lets both windows idle and poll after
## each, and reports what each window's connection saw.
const IDLE_SECONDS := 4.0
const MESSAGE := "Session is not in this workspace"
var seen := {}


func _initialize() -> void:
	OS.add_logger(error_watch)
	_start_test.call_deferred()


func run() -> void:
	root.unfocusable = true
	var wrapper = load("res://scenes/terminal.tscn").instantiate()
	root.add_child(wrapper)
	var deadline := Time.get_ticks_msec() + 15000
	while wrapper.host == null and Time.get_ticks_msec() < deadline: await process_frame
	check(wrapper.host != null, "Window 1 attaches to the session server")
	if wrapper.host == null:
		quit(1)
		return
	var first: Node = wrapper.host
	var app: Node = first.application
	await create_timer(1.0).timeout
	# Window 1 gets three tabs.
	deadline = Time.get_ticks_msec() + 20000
	while first.get_tabs().size() < 3 and Time.get_ticks_msec() < deadline:
		await wrapper.connection.request_action("create", {"kind": "tab"})
		for _frame in 6: await process_frame
	check(first.get_tabs().size() >= 3, "Window 1 has three tabs")
	# Window 2: the app's own "new window" (a new session with one tab).
	var opened: bool = await app.open_session_window(first)
	check(opened, "A second window opens on a new session")
	deadline = Time.get_ticks_msec() + 15000
	while app.hosts.size() < 2 and Time.get_ticks_msec() < deadline: await process_frame
	var second: Node = null
	for host in app.hosts:
		if host != first: second = host
	check(second != null, "Window 2 has a host")
	if second == null:
		quit(1)
		return
	deadline = Time.get_ticks_msec() + 15000
	while second.get_tabs().is_empty() and Time.get_ticks_msec() < deadline: await process_frame
	await _idle("baseline", first, second)
	# 1. A tab from window 1 to window 2.
	var moved: int = int(first.get_tabs()[0].id)
	check(await app.move_workspace(first, second, moved), "Tab %d moves to window 2" % moved)
	await _idle("tab 1->2", first, second)
	# 2. The same tab back.
	check(await app.move_workspace(second, first, moved), "Tab %d moves back to window 1" % moved)
	await _idle("tab 2->1", first, second)
	# 3. A split pane docks into window 2 as its own tab (drag onto its strip).
	var connection: Node = first.session_backend.connection
	var split: Dictionary = await connection.request_action("create", {"kind": "pane", "session": first.active_session_id})
	for _frame in 20: await process_frame
	if split.has("created"):
		await app._dock_pane(first, second, PaneAddress.key(int(split.created)), 0)
		check(second.workspace_layout.containing(PaneAddress.key(int(split.created))) >= 0, "The split pane docks into window 2")
	await _idle("pane dock 1->2", first, second)
	# 4. Another split pane merges into window 2's shown tab.
	split = await connection.request_action("create", {"kind": "pane", "session": first.active_session_id})
	for _frame in 20: await process_frame
	if split.has("created"):
		var destination: int = second.workspace_layout.active
		var beside := str(second.workspace_layout.tab(destination).get("focused", ""))
		var merged: bool = await app.move_pane(first, second, PaneAddress.key(int(split.created)), destination, beside, "right")
		check(merged, "A split pane merges into window 2's tab")
	await _idle("pane merge 1->2", first, second)
	# Positive control: window 1's connection targets the pane window 2 now owns,
	# as a stale window would. The server must refuse it with the exact message
	# and log it, or the zeros above prove nothing.
	if split.has("created"):
		var refused: Dictionary = await connection.request_action("text", {"session": int(split.created), "text": ""})
		print("REPEAT control reply=%s" % [refused])
		check(str(refused.get("message", "")) == MESSAGE, "A stale-window request is refused with the exact message")
	# 5. Every window 2 tab back to window 1; the last leaves its source empty.
	while is_instance_valid(second) and not second.get_tabs().is_empty():
		var tab: int = int(second.get_tabs()[0].id)
		var last: bool = second.get_tabs().size() == 1
		check(await app.move_workspace(second, first, tab), "Window 2 tab %d moves to window 1" % tab)
		await _idle("last tab 2->1" if last else "tab %d 2->1" % tab, first, second if not last else null)
		if last: break
	for phase in seen:
		print("REPEAT phase=%s %s" % [phase, seen[phase]])
	print("SESSION_WORKSPACE_REPEAT_DONE")
	quit(0 if failures.is_empty() else 1)


## Let both windows run; count the windows' connection errors per message.
func _idle(phase: String, first: Node, second: Node) -> void:
	var counts := {}
	var until := Time.get_ticks_msec() + int(IDLE_SECONDS * 1000.0)
	var last := {}
	while Time.get_ticks_msec() < until:
		await create_timer(0.5).timeout
		for pair in [["window1", first], ["window2", second]]:
			var host: Node = pair[1]
			if not is_instance_valid(host): continue
			var connection = _connection_of(host)
			if connection == null: continue
			var error := str(connection.last_error)
			if error != str(last.get(pair[0], "")) and not error.is_empty():
				var key := "%s:%s" % [pair[0], error]
				counts[key] = int(counts.get(key, 0)) + 1
			last[pair[0]] = error
			# Clear so the next refusal of the same text counts again.
			connection.last_error = ""
			last[pair[0]] = ""
	seen[phase] = counts
	print("REPEAT idle %s errors=%s" % [phase, counts])


func _connection_of(host: Node) -> Variant:
	var client: Node = preload("res://scenes/remote/DesktopPresentation.gd").owner_of(host)
	return client.connection if client != null and "connection" in client else null
