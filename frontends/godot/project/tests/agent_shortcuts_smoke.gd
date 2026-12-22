extends "../../../../tests/llm-e2e/replay/replay.gd"

func play() -> void:
	await camera_at_rest()
	for count in [2, 3]:
		host.create_terminal_window(host.pane_focus, "h")
		var deadline := Time.get_ticks_msec() + 8000
		while host.sessions.size() < count and Time.get_ticks_msec() < deadline: await process_frame
		if not check(host.sessions.size() == count, "Created %d fixture panes" % count): return
		await owner_at_rest()
	var panes: Array = host.workspace_view.panes.keys()
	panes.sort()
	# Place the child between two agents whose pane IDs are consecutive.
	var order := [panes[0], panes[2], panes[1]]
	var graph: Node = host.agent_api.graph
	for key in order:
		var result: Dictionary = await graph.dispatch(PaneAddress.id(key), "agent.event",
			{"provider":"codex","event":"SessionStart","session_id":"cycle-" + str(key),"integrated":true})
		if not check(not result.has("error"), "Registered " + str(key)): return
	for i in 2:
		var result: Dictionary = await graph.dispatch(PaneAddress.id(order[i]), "graph.connect",
			{"from":order[i],"from_port":"turn_completed","to":order[i+1],"to_port":"in"})
		if not check(not result.has("error"), "Linked " + str(order[i]) + " to " + str(order[i+1])): return
	host.focus_pane(order[0])
	var agents: Node = host.application.agents
	var displayed: Array = []
	var deadline := Time.get_ticks_msec() + 8000
	while Time.get_ticks_msec() < deadline:
		await process_frame
		displayed.clear()
		for row in agents.rows:
			displayed.append(row.key)
			for sub in agents.trees.get(row.id, []):
				if sub.kind == "agent" and sub.has("row_id"): displayed.append(sub.key)
		if displayed == order: break
	if not check(displayed == order, "Agents display order " + str(displayed)): return
	var trace := [host.pane_focus]
	for i in [1, 2, 0, 2, 1, 0]:
		var forward := trace.size() <= 3
		_send_key(KEY_BRACKETRIGHT if forward else KEY_BRACKETLEFT, 0, {"cmd":true})
		deadline = Time.get_ticks_msec() + 3000
		while host.pane_focus != order[i] and Time.get_ticks_msec() < deadline: await process_frame
		trace.append(host.pane_focus)
		if not check(host.pane_focus == order[i], "Shortcut focused " + str(host.pane_focus)): return
		await hold(.15)
	print("Godot agent shortcuts ", trace)
	var directory := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
	var peer: Node = preload("res://scenes/session/LiveSessionMenu.gd").transport(host)
	FileAccess.open(directory.path_join("godot.json"), FileAccess.WRITE).store_string(JSON.stringify({"workspace":peer.workspace,"trace":trace}))
	root.mode = Window.MODE_MINIMIZED
	deadline = Time.get_ticks_msec() + 60000
	while not FileAccess.file_exists(directory.path_join("done")) and Time.get_ticks_msec() < deadline: await create_timer(.1).timeout
