extends SceneTree
## test_desktop_sessions.py owns all three servers and their live processes.
var failures: Array[String] = []
const Model := preload("res://scenes/session/SessionsList.gd")

func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)

func wait_for(condition: Callable) -> bool:
	var deadline := Time.get_ticks_msec() + 20000
	while not condition.call() and Time.get_ticks_msec() < deadline: await process_frame
	return condition.call()

func _initialize() -> void:
	run.call_deferred()

func run() -> void:
	OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "0")
	root.size = Vector2i(1280, 800)
	var entry: String = ProjectSettings.get_setting("application/run/main_scene")
	check(entry == "res://scenes/terminal.tscn", "Remote arguments use the normal desktop entry")
	var local: Node = load(entry).instantiate()
	var worlds := []
	node_added.connect(func(node):
		if node.has_method("begin_session_transition"): worlds.append(node.get_instance_id()))
	root.add_child(local)
	var app: Node = root.get_node("TerminalApplication")
	if not await wait_for(func(): return app.session_groups().size() == 3 and app.session_groups().all(func(g): return g.connected and not g.sessions.is_empty()) and app.hosts.size() == 1 and get_nodes_in_group("shared_presentations").all(func(client): return not client.desktop_connecting)):
		check(false, "Three computers are ready in the desktop window")
		quit(1)
		return
	var groups: Array = app.session_groups()
	var shared: Node = app.hosts[0]
	var current: Node = shared.session_backend.connection
	var late: Node = groups[0].client if groups[0].peer != current else groups[1].client
	late.desktop_connecting = true
	late._refresh_body()
	check(shared.session_backend.connection == current and late.applying, "A late connection callback cannot replace a newer selection")
	check(worlds.size() == 1, "Opening two remote computers creates exactly one world")
	check(groups[0].local, "This Computer stays first")
	var pids := {}
	for group in groups:
		await app.mods._select_session(group.sessions[0], group)
		check(shared.session_backend.connection == group.peer, "Sessions binds the selected computer to the shared host")
		pids[group.id] = shared.active_terminal().get_shell_pid()
	# Exercise the actual Sessions panel action and its camera restoration.
	await app.mods._select_session(groups[0].sessions[0], groups[0])
	await process_frame
	var local_view: Node = local.host.workspace_view
	local_view.overview = true
	local_view.navigation_zoom = .7
	local_view.navigation_center = Vector2(880, 460)
	local_view._apply_navigation()
	for index in [1, 2, 0, 2, 1, 0]:
		groups = app.session_groups()
		var group: Dictionary = groups[index]
		await app.mods._select_session(group.sessions[0], group)
		await process_frame
		check(app.hosts.size() == 1 and app.hosts[0] == shared and shared.session_backend.connection == group.peer, "Sessions selects the computer in the existing window")
		check(groups.all(func(g): return g.peer.connected), "Switching computers keeps every transport connected")
		check(shared.active_terminal().get_shell_pid() == pids[group.id], "Switching preserves the live shell PID")
		var composite: Material = shared.world_container.material
		check(shared.world_viewport.use_hdr_2d and composite is ShaderMaterial and composite.shader.resource_path.ends_with("linear_canvas_composite.gdshader"), "Switching keeps the Flat 2D world's color encoding")
	check(is_equal_approx(local_view.navigation_zoom, .7) and local_view.navigation_center.is_equal_approx(Vector2(880, 460)), "Local pan and zoom survive repeated computer switches")
	# Agents lists a local agent while a remote computer is shown; clicking it
	# returns this window to the local computer and focuses that pane.
	groups = app.session_groups()
	var ids := []
	var keys := []
	for index in [0, 1]:
		var group: Dictionary = groups[index]
		var pane: int = int(group.peer.topology.panes[0].id)
		if index == 1:
			var added: Dictionary = await group.peer.request_action("create", {"kind":"tab"})
			pane = int(added.created)
			check(await wait_for(func(): return group.peer.topology.tabs.any(func(tab): return int(tab.id) == pane)), "The parked remote publishes a second tab")
		var result: Dictionary = await group.peer.remote_call(pane, "agent.event", {"provider":"pi", "event":"SessionStart", "integrated":true})
		check(not result.has("error"), "Register an agent on each computer")
		keys.append(preload("res://scenes/PaneAddress.gd").key(pane))
		ids.append(JSON.stringify([group.peer.url, group.peer.epoch, group.peer.wire_id(pane)]))
		shared.set_effects_profile("world")
		shared.set_session_transition_effect("fly_away_and_in")
	var both_listed := func():
		return ids.all(func(id): return app.agents.rows.any(func(row): return row.id == id))
	if not await wait_for(both_listed):
		check(false, "Agents lists local and parked remote agents together")
		quit(1)
		return
	check(local.host.switch_world("flat-3d"), "Select a different world while viewing the local computer")
	var selected_world: Node = shared.world
	var original_parent := selected_world.get_parent()
	for index in [1, 0, 1, 0]:
		var target := shared
		app.agents.focus(ids[index])
		check(await wait_for(func(): return target.session_backend.connection == groups[index].peer), "Clicking the agent presents its computer")
		check(shared.pane_focus == keys[index], "The native arrival targets the clicked agent immediately")
		check(target.world == selected_world and target.world.get_parent() == original_parent and target.current_plugin == "flat-3d", "The window keeps the selected world on both computers")
		if DisplayServer.get_name() != "headless":
			check(await wait_for(func(): return target.world.tab_fx_t >= 0.0), "Agent selection starts the session flight")
			check(await wait_for(func(): return target.world.tab_fx_t < 0.0 and not target.session_switch_in_progress), "The destination lands")
		app.agents.refresh()
		check(both_listed.call(), "Both agents stay in the panel after the switch")
		check(target.pane_focus == keys[index], "The selected agent has pane focus")
	app.agents.focus(ids[1])
	check(shared.session_backend.connection == groups[1].peer, "A parked catalog agent uses the existing renderer")
	app.agents.focus(ids[0])
	check(shared.session_backend.connection == groups[0].peer and shared.world == selected_world, "Reversing a flight keeps the same live scene")
	# The server allocates local IDs independently of remote presentation IDs.
	var collision_peer: Node = groups[2].peer
	var collision_id := int(collision_peer.topology.panes[0].id)
	var made := int(local.connection.topology.panes[0].id)
	while made < collision_id:
		var created: Dictionary = await local.connection.request_action("create", {"kind":"tab"})
		made = int(created.created)
		check(await wait_for(func(): return local.connection.topology.tabs.any(func(tab): return int(tab.id) == made)), "The matching local tab is ready")
	shared.select_workspace(collision_id)
	var local_terminal_pid: int = shared.active_terminal().get_shell_pid()
	await app.mods._select_session(groups[2].sessions[0], groups[2], shared)
	await app.mods._select_session(groups[0].sessions[0], groups[0], shared)
	check(shared.active_session_id == collision_id and is_instance_valid(shared.world.term) and shared.world.term == shared.sessions[collision_id].term and shared.world.term.get_shell_pid() == local_terminal_pid, "A matching remote pane ID still binds the local terminal to the world")
	shared.select_workspace(int(local.connection.topology.panes[0].id))
	# The two computers both have $1. A later selection must supersede an
	# outstanding request even if an intervening click chose the other computer.
	var local_peer: Node = groups[0].peer
	var local_first: String = local_peer.workspace
	await local_peer.request_action("session_new", {})
	check(await wait_for(func(): return local_peer.workspace != local_first), "The new local session is selected")
	var local_second: String = local_peer.workspace
	check(await wait_for(func(): return local_peer.session_view_ready(local_second)), "A second local session is ready")
	await local_peer.request_action("session_switch", {"name": local_first})
	check(await wait_for(func(): return local_peer.session_view_ready(local_first)), "The local connection returns to its first session")
	app.mods._publish_sessions()
	app.mods.run(shared, "SelectSession", {"server": groups[1].id, "session": groups[1].peer.workspace})
	app.mods.run(shared, "SelectSession", {"server": groups[0].id, "session": local_second})
	app.mods.run(shared, "SelectSession", {"server": groups[1].id, "session": groups[1].peer.workspace})
	app.mods.run(shared, "SelectSession", {"server": groups[0].id, "session": local_first})
	check(await wait_for(func(): return app.mods._pending_selections.is_empty() and shared.session_backend.connection == local_peer and local_peer.session_view_ready(local_first) and shared.active_terminal() != null and shared.active_terminal().get_shell_pid() == pids[groups[0].id]), "Returning to local $1 restores its original live terminal after overlapping clicks")
	# A deliberate remote disconnect still returns locally without shutting down
	# that server or removing the other remote connection.
	groups = app.session_groups()
	var remote: Node = groups[1].client
	var other: Node = groups[2].peer
	check(local.host.switch_world("flat-2d"), "Select Flat 2D for the short-arrival effect")
	local.host.set_session_transition_effect("fly_away")
	app.agents.focus(ids[1])
	if DisplayServer.get_name() != "headless":
		check(await wait_for(func(): return shared.world.tab_fx_t > 0.12 and is_instance_valid(shared.world._transition_in)), "Fly Away starts painting the remote arrival")
		var pieces := weakref(shared.world._transition_in) as WeakRef
		app.agents.focus(ids[0])
		check(pieces.get_ref() in shared.world._transition_stale, "A reversal retains the partially assembled remote panes")
		check(await wait_for(func(): return pieces.get_ref() == null), "The native world retires the old pieces")
		app.agents.focus(ids[1])
		check(await wait_for(func(): return remote.host.world.tab_fx_t < 0.0), "Fly Away lands the remote pane")
		check(root.get_node_or_null("ComputerDeparture") == null, "The world animates without a window screenshot")
	remote.detach()
	await process_frame
	check(app.hosts.has(local.host) and local.connection.connected, "Explicit disconnect restores the local presentation")
	check(other.connected, "Disconnect affects only the chosen remote connection")
	# The Python owner verifies these actual PIDs. Godot's Unix helper only
	# accepts its own child processes, whereas these belong to three servers.
	print("DESKTOP_SHELL_PIDS " + JSON.stringify(pids.values()))
	check(app.session_groups()[0].local, "Local computer remains the first group after disconnect")
	app.retire_empty_host(local.host, true)
	await process_frame
	check(app.hosts.size() == 1 and app.hosts[0].session_backend.connection == other, "Closing the local presentation reveals a retained remote instead of quitting")
	groups = app.session_groups([], true)
	check(groups[0].local and groups[0].peer == null, "This Computer remains available when its last view closes")
	app.mods._publish_sessions()
	app.mods.run(app.hosts[0], "NewSession", {"server": "shared://local"})
	check(await wait_for(func(): return app.session_hosts().any(func(h): return h.session_backend.connection.url == "shared://local" and h.active_terminal() != null)), "This Computer can open a new local session from the remote presentation")
	groups = app.session_groups([], true)
	check(groups[0].local and groups[0].connected, "The local server resumes its first position with real sessions")
	var first_window: Node = groups[0].host
	var first_peer: Node = first_window.session_backend.connection
	app.open_local_session(PackedStringArray(["--new-session"]), "")
	check(await wait_for(func(): return app.hosts.any(func(h): return h != first_window and h.session_backend.connection.url == first_peer.url and is_instance_valid(h.active_terminal()))), "Another window presents a different local session")
	var second_window: Node = app.hosts.filter(func(h): return h != first_window and h.session_backend.connection.url == first_peer.url)[0]
	var first_pid: int = first_window.active_terminal().get_shell_pid()
	var original_session: String = first_peer.workspace
	var group: Dictionary = app.session_groups()[0]
	var unviewed: Dictionary = group.sessions.filter(func(row): return not row.viewing)[0]
	app.mods.run(second_window, "SelectSession", {"server": group.id, "session": unviewed.id})
	check(await wait_for(func(): return second_window.session_backend.connection.session_view_ready(unviewed.id)), "An unviewed session opens in the window that selected it")
	check(first_peer.workspace == original_session and first_window.active_terminal().get_shell_pid() == first_pid, "The other local window retains its session and terminal")
	for client in get_nodes_in_group("shared_presentations"): client.connection.disconnect_remote()
	await create_timer(.3).timeout
	print("DESKTOP_SESSIONS_%s" % ("PASS" if failures.is_empty() else "FAIL"))
	quit(0 if failures.is_empty() else 1)
