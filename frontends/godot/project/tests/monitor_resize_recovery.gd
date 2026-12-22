extends SceneTree

class Connection extends Node:
	var connected := true
	var workspace := "destination"
	var transport_generation := 1
	var topology := {"workspace_state": {"revision": 8, "subtabs": {"positions": [[0, 0, 1, 1]], "families": [[42]]}}}
	var available_sessions := [{"id": "destination"}]
	var catalog_revision := 1
	var reconnect_during_request := false

	func session_view_ready(session: String) -> bool:
		return connected and session == workspace

	func request_action(kind: String, params: Dictionary) -> Dictionary:
		if kind == "session_switch":
			workspace = params.name
			return {"type": "ok"}
		if reconnect_during_request:
			transport_generation += 1
		return {"type": "error", "message": "Fixture rejected monitor resize"}

class Client extends Node:
	var connection: Node
	var subtab_cameras := {}
	var subtab_camera_workspace := ""

func _initialize() -> void:
	call_deferred("_run")

func _run() -> void:
	var group := preload("res://scenes/MonitorSubtabs.gd").new()
	var client := Client.new()
	var connection := Connection.new()
	root.add_child(client)
	client.add_child(connection)
	client.connection = connection
	group.workspace = connection.workspace
	group.windows[0] = root
	group.clients[0] = client
	group.switching_session = true
	group.previous_workspace = "closed"
	await group._update_session()
	group._read_layout()
	var recovered := not group.switching_session and group.last_revision == 8 and group.view_id(0, 0) == 42

	# A delayed rejection for an older connection must not cancel its replacement switch.
	group.failed_resize.clear()
	group.switching_session = true
	connection.reconnect_during_request = true
	await group._update_session()
	var preserved := group.switching_session
	connection.reconnect_during_request = false

	# A usable fallback still takes priority over staying in the destination.
	connection.available_sessions.append({"id": "previous"})
	group.previous_workspace = "previous"
	await group._update_session()
	var fell_back := group.workspace == "previous" and group.switching_session and group.previous_workspace.is_empty()
	group.free()
	client.free()
	if not recovered or not preserved or not fell_back:
		printerr("Monitor resize rejection: recovered=", recovered, " preserved new switch=", preserved, " selected fallback=", fell_back)
		quit(1)
		return
	print("Rejected resize released layout sync, preserved a new connection and selected an available fallback.")
	quit(0)
