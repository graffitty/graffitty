extends "res://tests/unit/test_case.gd"
## Checkpoints save, list and restore on the server the selected window uses,
## through that window's connection: never this computer's CLI.
##
## tests/run.gd calls cases synchronously, before the first frame. The fakes
## answer at once, so every await here completes in the same call, and each
## window's frame comes from a parked-presentation stand-in, not the tree.
const Checkpoints := preload("res://scenes/Checkpoints.gd")


## A window's connection: answers each checkpoint request kind from `replies`.
class FakeConnection extends Node:
	var url := "shared://local"
	var token := ""
	var workspace := "main"
	var connected := true
	var epoch := "e1"
	var requests: Array = []
	var replies: Dictionary = {}
	## Remote windows number their tabs apart from the server's IDs.
	var offset := 0
	func request_action(kind: String, values: Dictionary = {}, timeout_msec: int = 10000) -> Dictionary:
		requests.append({"kind": kind, "values": values.duplicate(true), "timeout": timeout_msec})
		return replies.get(kind, {"type": "error", "message": "Unexpected " + kind})
	func wire_id(id: int) -> int: return id + offset
	func local_id(id: int) -> int: return id - offset

class FakeBackend extends RefCounted:
	var connection: Node
	func work_pending() -> bool: return false

class FakeLayout extends RefCounted:
	var tabs: Array = []
	var active := -1

class FakeHost extends Node:
	var workspace_layout := FakeLayout.new()
	var session_backend := FakeBackend.new()
	var current_plugin := "flat-2d"

class FakeClient extends Node:
	var connection: Node
	var settings := {}

## DesktopPresentation's parked window: the frame `shown` reports.
class FakeView extends RefCounted:
	var parked := true
	var window: Window
	var client: Node

class FakeApplication extends Node:
	var hosts: Array = []
	var desktop_presentations: Array = []
	var views: Dictionary = {}
	func desktop_presentation(client: Node) -> RefCounted: return views.get(client)


## Records dialogs instead of showing them.
class Recording extends "res://scenes/Checkpoints.gd":
	var shown_results: Array = []
	var restored: Array = []
	func restore_remote(_host: Node, connection: Node, prepared: Dictionary) -> void:
		restored.append({"connection": connection, "document": prepared})
	func show_result(_host: Node, message: String, _args: Array = []) -> void: shown_results.append(message)
	func show_saved_result(_host: Node, saved: Dictionary) -> void: shown_results.append(saved)


func _window(app: FakeApplication, url: String, tabs: Array, active: int, offset := 0) -> FakeHost:
	var client := FakeClient.new()
	var connection := FakeConnection.new()
	connection.url = url
	connection.offset = offset
	client.connection = connection
	client.add_child(connection)
	var host := FakeHost.new()
	host.session_backend.connection = connection
	for id in tabs: host.workspace_layout.tabs.append({"id": id})
	host.workspace_layout.active = active
	client.add_child(host)
	var view := FakeView.new()
	view.client = client
	view.window = Window.new()
	view.window.position = Vector2i(10 * app.hosts.size(), 20)
	view.window.size = Vector2i(900, 600)
	app.views[client] = view
	app.hosts.append(host)
	return host


func _fixture() -> Array:
	var app := FakeApplication.new()
	var checkpoints := Recording.new()
	checkpoints.application = app
	return [app, checkpoints]


func _cleanup(app: FakeApplication, checkpoints: Node) -> void:
	for client in app.views:
		app.views[client].window.free()
		client.free()
	app.free()
	checkpoints.free()


func test_shown_windows_carry_only_presentation_in_server_tab_ids() -> void:
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var remote := _window(app, "wss://b.example:7000", [1, 2], 2, 500)
	remote.workspace_layout.tabs[1]["navigation"] = {"pan": Vector2(3, 4)}
	var other := _window(app, "wss://b.example:7000", [7], 7, 500)
	other.current_plugin = "x".repeat(101)
	_window(app, "shared://local", [3], 3)
	var shown := Checkpoints.shown_windows(app.hosts, Checkpoints.server_connection(remote), checkpoints._presentation_window)
	if expect(shown.size() == 2, "Only the selected server's two windows are shown: %s" % [shown]):
		var first: Dictionary = shown[0]
		expect(first.get("tabs") == [501, 502] and first.get("active") == 502, "Tabs and the active tab use the server's IDs: %s" % [first])
		expect(first.get("navigation") == {"502": {"pan": {"vec2": [3.0, 4.0]}}}, "Navigation is keyed by the server's tab ID: %s" % [first.get("navigation")])
		expect(first.get("plugin") == "flat-2d" and first.get("position") == [0, 20] and first.get("size") == [900, 600] and first.has("mode"),
			"The window frame and world are kept: %s" % [first])
		var allowed := ["tabs", "active", "position", "size", "mode", "plugin", "navigation"]
		expect(shown.all(func(window): return window.keys().all(func(key): return key in allowed)), "Only the server's allow-listed fields are sent")
		expect(not shown[1].has("plugin"), "A world name the server would refuse keeps the server's own")
	_cleanup(app, checkpoints)


func test_server_identity_and_world_names_match_the_server_rules() -> void:
	var a := FakeConnection.new()
	var b := FakeConnection.new()
	a.url = "wss://b.example:7000"
	b.url = a.url
	expect(Checkpoints.same_server(a, b), "One address, epoch and token is one server")
	a.token = "first"
	expect(not Checkpoints.same_server(a, b), "Another credential on the same address is not the same server")
	b.token = "first"
	b.epoch = "e2"
	expect(not Checkpoints.same_server(a, b), "A restarted server (new epoch) is not the same server")
	a.free()
	b.free()
	expect(Checkpoints.shown_plugin("flat-2d") and Checkpoints.shown_plugin("성-harbor"), "Ordinary world names are sent")
	for bad in ["a\nb", "tab\tx", "bell" + char(7), "del" + char(0x7f), "c1" + char(0x85), "x".repeat(101), "가".repeat(34)]:
		expect(not Checkpoints.shown_plugin(bad), "A world name the server refuses is omitted: %s" % bad.c_escape())


func test_save_requests_the_selected_windows_server_and_shows_its_receipt() -> void:
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var local := _window(app, "shared://local", [3], 3)
	var remote := _window(app, "wss://b.example:7000", [1], 1)
	var connection: FakeConnection = Checkpoints.server_connection(remote)
	checkpoints.history_connection = connection
	var receipt := {"path": "/srv/history/manual/checkpoint-3.json", "windows": 1, "tabs": 1, "panes": 2}
	connection.replies = {"checkpoint_save": {"type": "ack", "receipt": receipt},
		"checkpoint_info": {"type": "ack", "manual": [{"path": receipt.path, "saved_at": 1.0, "windows": 1, "tabs": 1, "panes": 2}], "auto": []}}
	await checkpoints.menu_action(remote, {"action": "SaveCheckpoint", "tag": "manual"})
	var saves := connection.requests.filter(func(r): return r.kind == "checkpoint_save")
	if expect(saves.size() == 1, "Save sends one checkpoint_save to the window's own server: %s" % [connection.requests]):
		expect(saves[0].values.keys() == ["shown"] and saves[0].values.shown.size() == 1 and saves[0].values.shown[0].get("tabs") == [1],
			"The request carries only `shown`, for that server's windows: %s" % [saves[0].values])
		expect(saves[0].timeout >= 120000, "Save waits for the server's CLI time limit")
	expect(Checkpoints.server_connection(local).requests.all(func(r): return r.kind == "checkpoint_info"), "The other server saves nothing; it is only listed again")
	expect(checkpoints.shown_results == [receipt], "The server's receipt is shown: %s" % [checkpoints.shown_results])
	# The history re-read goes to the selected window: the newest, here `remote`.
	expect(checkpoints.history_connection == connection and checkpoints.history.manual.size() == 1, "The history is re-read from the server that saved")
	expect(not checkpoints.busy and not checkpoints.capturing, "Save releases its state")
	connection.replies.checkpoint_save = {"type": "error", "message": "No sessions to save", "error": {"code": "no_sessions"}}
	await checkpoints.menu_action(remote, {"action": "SaveCheckpoint", "tag": "manual"})
	expect(not checkpoints.shown_results.is_empty() and checkpoints.shown_results.back() == "No sessions to save", "A refusal shows the server's message: %s" % [checkpoints.shown_results])
	_cleanup(app, checkpoints)


func test_history_follows_the_selected_server() -> void:
	if OS.has_feature("mobile"): return
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var local := _window(app, "shared://local", [3], 3)
	var near: FakeConnection = Checkpoints.server_connection(local)
	near.replies.checkpoint_info = {"type": "ack", "manual": [{"path": "/home/a.json", "saved_at": 1.0}, {"saved_at": 2.0}], "auto": []}
	await checkpoints.refresh_history()
	if expect(near.requests.size() == 1, "History asks the selected server once: %s" % [near.requests]):
		expect(near.requests[0].kind == "checkpoint_info" and near.requests[0].values == {"history_only": true}, "History asks only for the list: %s" % [near.requests[0]])
	expect(checkpoints.history.manual.map(func(c): return c.path) == ["/home/a.json"], "Entries without a path are dropped: %s" % [checkpoints.history])
	# A newer window on another server becomes the selected one.
	var remote := _window(app, "wss://b.example:7000", [1], 1)
	var far: FakeConnection = Checkpoints.server_connection(remote)
	far.replies.checkpoint_info = {"type": "ack", "manual": [], "auto": [{"path": "/srv/auto.json", "saved_at": 1.0}]}
	checkpoints._check_selection()
	expect(checkpoints.history_connection == far and checkpoints.history.manual.is_empty() and checkpoints.history.auto.size() == 1,
		"Selecting another server's window lists that server's history: %s" % [checkpoints.history])
	checkpoints._check_selection()
	expect(far.requests.size() == 1, "An unchanged selection asks nothing more")
	far.replies.checkpoint_info = {"type": "error", "message": "Checkpoints are busy; retry shortly"}
	await checkpoints.refresh_history()
	expect(checkpoints.history.auto.is_empty(), "A refused list shows no stale entries")
	_cleanup(app, checkpoints)


func test_restore_asks_the_server_that_listed_the_checkpoint() -> void:
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var local := _window(app, "wss://a.example:7000", [3], 3)
	var connection: FakeConnection = Checkpoints.server_connection(local)
	var prepared := {"version": 1, "windows": [{"panes": [], "chromiums": [], "tabs": []}]}
	connection.replies.checkpoint_restore = {"type": "ack", "document": prepared}
	checkpoints.history_connection = connection
	# The menu was opened from a window on another server.
	var other := _window(app, "wss://b.example:7000", [1], 1)
	await checkpoints.menu_action(other, {"action": "RestoreCheckpoint", "tag": "manual", "checkpoint": "/home/a.json"})
	if expect(connection.requests.size() == 1, "Restore asks the server whose history listed it: %s" % [connection.requests]):
		expect(connection.requests[0].kind == "checkpoint_restore" and connection.requests[0].values == {"tag": "manual", "path": "/home/a.json"},
			"Restore names only the tag and path: %s" % [connection.requests[0]])
	expect(Checkpoints.server_connection(other).requests.is_empty(), "A window on another server is not asked")
	if expect(checkpoints.restored.size() == 1, "The listing server prepared one background restore"):
		expect(checkpoints.restored[0].connection == connection and checkpoints.restored[0].document == prepared,
			"Restore uses the server whose history listed the file")
	connection.replies.checkpoint_restore = {"type": "error", "message": "Checkpoint not found", "error": {"code": "not_found"}}
	await checkpoints.menu_action(local, {"action": "RestoreCheckpoint", "tag": "manual", "checkpoint": "/etc/passwd"})
	expect(not checkpoints.shown_results.is_empty() and checkpoints.shown_results.back() == "Checkpoint not found" and checkpoints.restored.size() == 1,
		"A refused restore shows the server's message and opens nothing: %s" % [checkpoints.shown_results])
	expect(not checkpoints.busy, "Restore releases its state")
	_cleanup(app, checkpoints)


func test_resume_menus_list_every_connected_machine() -> void:
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var near: FakeConnection = Checkpoints.server_connection(_window(app, "shared://local", [3], 3))
	var far: FakeConnection = Checkpoints.server_connection(_window(app, "wss://b.example:7000", [1], 1))
	near.replies.checkpoint_info = {"type": "ack", "manual": [{"path": "/home/a.json", "saved_at": 1.0, "agents": 2}], "auto": []}
	far.replies.checkpoint_info = {"type": "ack", "manual": [], "auto": [{"path": "/srv/auto.json", "saved_at": 1.0}]}
	await checkpoints.refresh_history()
	var listed := checkpoints.machines.map(func(machine): return machine.connection)
	if OS.has_feature("mobile"):
		expect(listed == [far] and near.requests.is_empty(), "Mobile lists remote machines only: %s" % [listed])
	else:
		expect(listed == [near, far], "Every connected machine is listed in window order: %s" % [listed])
		expect(checkpoints.machines[0].history.manual.size() == 1 and checkpoints.machines[1].history.auto.size() == 1, "Each machine keeps its own history")
	expect(far.requests.size() == 1 and far.requests[0].values == {"history_only": true}, "Each machine is asked once for its list")
	var labels := checkpoints.menu_entries().map(func(e): return e.label)
	expect(labels.any(func(l): return l.begins_with("Sessions::Resume auto checkpoint::wss://b.example:7000::") and l.ends_with(" agents")),
		"The remote machine is a submenu: %s" % [labels])
	expect(labels.any(func(l): return "::This Computer::" in l) != OS.has_feature("mobile"), "This Computer is a submenu on desktop only")
	_cleanup(app, checkpoints)


## TerminalApplication retires a window whose session moved away: its client
## and the connection under it are freed before the next listing.
func _retire(app: FakeApplication, host: FakeHost) -> void:
	var client: Node = host.get_parent()
	app.hosts.erase(host)
	app.views[client].window.free()
	app.views.erase(client)
	client.free()


func test_resume_menus_outlive_a_connection_freed_by_a_session_transfer() -> void:
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var source := _window(app, "wss://b.example:7000", [1], 1)
	var gone: FakeConnection = Checkpoints.server_connection(source)
	gone.replies.checkpoint_info = {"type": "ack", "manual": [{"path": "/srv/a.json", "saved_at": 1.0}], "auto": []}
	var stays: FakeConnection = Checkpoints.server_connection(_window(app, "wss://b.example:7000", [2], 2))
	stays.replies.checkpoint_info = gone.replies.checkpoint_info
	await checkpoints.refresh_history()
	expect(checkpoints.machines.map(func(m): return m.connection) == [gone], "One listing per server")
	_retire(app, source)
	# The sessions menu rebuilds before the selection check lists again.
	var listed := checkpoints.menu_entries().filter(func(e): return e.get("literal_label", false))
	if expect(listed.size() == 1 and str(listed[0].label).begins_with("Sessions::Resume manual checkpoint::wss://b.example:7000::"),
			"The server's history stays listed while another window reaches it: %s" % [listed]):
		var prepared := {"version": 1, "windows": [{"panes": [], "chromiums": [], "tabs": []}]}
		stays.replies.checkpoint_restore = {"type": "ack", "document": prepared}
		listed[0].action.call(app.hosts[0])
		expect(stays.requests.any(func(r): return r.kind == "checkpoint_restore" and r.values == {"tag": "manual", "path": "/srv/a.json"}),
			"Restore goes to that server's remaining connection: %s" % [stays.requests])
		expect(checkpoints.restored.size() == 1 and checkpoints.restored[0].connection == stays, "The remaining connection prepares the restore")
	checkpoints._check_selection()
	expect(checkpoints.machines.map(func(m): return m.connection) == [stays], "The next check lists the remaining connection")
	_retire(app, app.hosts[0])
	var labels := checkpoints.menu_entries().map(func(e): return e.label)
	expect(labels.has("Sessions::Resume manual checkpoint::No checkpoints") and labels.has("Sessions::Resume auto checkpoint::No checkpoints"),
		"A server no window reaches lists nothing: %s" % [labels])
	if not listed.is_empty():
		listed[0].action.call(null)
		expect(checkpoints.shown_results.back() == "Server is not connected" and checkpoints.restored.size() == 1,
			"An open menu's entry restores nothing once its server is gone: %s" % [checkpoints.shown_results])
	_cleanup(app, checkpoints)


func test_menu_restore_goes_to_the_chosen_machine_only() -> void:
	var fixture := _fixture()
	var app: FakeApplication = fixture[0]
	var checkpoints: Recording = fixture[1]
	var near: FakeConnection = Checkpoints.server_connection(_window(app, "shared://local", [3], 3))
	var far: FakeConnection = Checkpoints.server_connection(_window(app, "wss://b.example:7000", [1], 1))
	var host: Node = app.hosts[0]
	checkpoints.history_connection = near
	var prepared := {"version": 1, "windows": [{"panes": [], "chromiums": [], "tabs": []}]}
	far.replies.checkpoint_restore = {"type": "ack", "document": prepared}
	await checkpoints.restore_on(host, far, "auto", "/srv/auto.json")
	if expect(far.requests.size() == 1, "The chosen remote machine is asked: %s" % [far.requests]):
		expect(far.requests[0].kind == "checkpoint_restore" and far.requests[0].values == {"tag": "auto", "path": "/srv/auto.json"}, "It restores the listed file")
	expect(checkpoints.restored.size() == 1 and checkpoints.restored[0].connection == far, "The chosen machine prepares the restore")
	expect(near.requests.is_empty() and checkpoints.worker == null, "This computer runs nothing for a remote choice")
	far.connected = false
	await checkpoints.restore_on(host, far, "auto", "/srv/auto.json")
	expect(checkpoints.shown_results.back() == "Server is not connected" and near.requests.is_empty() and checkpoints.worker == null,
		"A lost remote machine restores nothing and never falls back to this computer: %s" % [checkpoints.shown_results])
	_cleanup(app, checkpoints)
