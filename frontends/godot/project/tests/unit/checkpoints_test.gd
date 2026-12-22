extends "res://tests/unit/test_case.gd"
const Checkpoints := preload("res://scenes/Checkpoints.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")

class DetachedHost extends Node:
	var session_backend: RefCounted

func test_split_session_rejects_a_detached_restore_host() -> void:
	var checkpoints := Checkpoints.new()
	var host := DetachedHost.new()
	expect(await checkpoints._split_session(host, [41]) == "", "A detached restore host cannot start a tab transfer")
	checkpoints.free()
	host.free()


class TransferClient extends Node:
	var transferring := false
	var applying := false

class TransferApplication extends Node:
	func _finish_transfer(client: Node) -> void:
		client.transferring = false
		client.applying = false

class DetachingConnection extends Node:
	signal acknowledged(message: Dictionary)
	var host: DetachedHost
	var tabs := []
	func request_action(_kind: String, request: Dictionary) -> Dictionary:
		tabs.append(request.tab)
		host.session_backend = null
		return {"workspace": "$2"}

func test_split_session_stops_when_the_first_acknowledgement_loses_its_host() -> void:
	var checkpoints := Checkpoints.new()
	var client := TransferClient.new()
	var host := DetachedHost.new()
	var connection := DetachingConnection.new()
	client.add_child(host)
	client.add_child(connection)
	connection.host = host
	host.session_backend = preload("res://scenes/session/RemoteSessionBackend.gd").new(connection)
	checkpoints.application = TransferApplication.new()
	checkpoints.add_child(checkpoints.application)
	var session := await checkpoints._split_session(host, [41, 42])
	expect(session == "" and connection.tabs == [41], "A stale acknowledgement cannot transfer another tab")
	expect(not client.transferring and not client.applying, "Ending the import releases transfer state")
	checkpoints.free()
	client.free()


func test_saved_typed_keys_and_user_titles_round_trip() -> void:
	var saved := {"focused": "c1", "title": "%1", "tree": {"windows": [{"pane": "t1"}, {"pane": "c1"}]},
		"graph_visual": {"routes": {"t1/out>t2/in": ["r1"]}}}
	expect(Checkpoints.decode(Checkpoints.encode(saved)) == saved, "Typed keys and literal user titles survive")

func test_layout_json_round_trip_keeps_stashes_and_split_ratios() -> void:
	var tabs := [
		{
			"id": 7,
			"title": "review",
			"focused": "t9",
			"tree": {
				"windows": [
					{ "pane": "t7", "rect": Rect2(-420, 80, 400, 300), "stashed": true },
					{ "pane": "t9", "rect": Rect2(4, 80, 800, 600), "shown": true },
				],
				"tiles": {
					"axis": "h",
					"children": [
						{ "pane": "t9", "weight": 0.37 },
						{ "pane": "t10", "weight": 0.63 },
					],
				},
				"tiling": true,
			},
		}
	]
	var restored: Array = Checkpoints.decode(JSON.parse_string(JSON.stringify(Checkpoints.encode(tabs))))
	expect(
		restored[0].tree.windows[0].rect == Rect2(-420, 80, 400, 300),
		"Off-sheet location and size survive JSON",
	)
	expect(restored[0].tree.windows[0].stashed, "Stash state survives")
	expect(
		is_equal_approx(restored[0].tree.tiles.children[0].weight, 0.37)
		and is_equal_approx(restored[0].tree.tiles.children[1].weight, 0.63),
		"Split ratio survives",
	)
	expect(
		restored[0].focused == "t9" and restored[0].title == "review",
		"Focus and title survive",
	)


func test_saved_message_includes_counts_and_path_without_elapsed_time() -> void:
	var checkpoints := Checkpoints.new()
	var text := checkpoints.format_saved_message({
		"path": "/tmp/checkpoints/manual/checkpoint-1.json",
		"windows": 3,
		"tabs": 7,
		"panes": 11,
	})
	expect("Checkpoint saved" in text, "Saved message includes confirmation header")
	expect("3 sessions, 7 tabs, 11 panes" in text and "ago" not in text, "Saved message includes session, tab, and pane counts without elapsed time: %s" % text)
	expect("/tmp/checkpoints/manual/checkpoint-1.json" in text, "Saved message includes checkpoint path")
	checkpoints.free()


func test_restored_panes_spawn_their_prepared_program_and_arguments() -> void:
	var saved := {"program": "/bin/bash", "args": ["--norc"], "login": true}
	expect(Checkpoints.spawn_options({"shell": saved}) == {"shell": "/bin/bash", "args": ["--norc"], "login": true},
		"A plain pane starts its original shell")
	var resumed := Checkpoints.spawn_options({"shell": saved, "restore_shell": "/restore/pane-3.sh"})
	expect(resumed.checkpoint_shell == saved and not resumed.has("args"), "The next save remembers the shell behind a restore script")
	var windows := Checkpoints.spawn_options({"cwd": "C:/work", "restore_shell": "pwsh.exe",
		"restore_args": ["-NoLogo", "-NoExit", "-ExecutionPolicy", "Bypass", "-File", "C:/restore/pane-3.ps1"]})
	expect(windows == {"cwd": "C:/work", "shell": "pwsh.exe", "args": ["-NoLogo", "-NoExit", "-ExecutionPolicy", "Bypass", "-File", "C:/restore/pane-3.ps1"],
		"login": false, "shell_integration": false}, "A Windows pane runs PowerShell on its prepared script")
	var posix := Checkpoints.spawn_options({"cwd": "/work", "restore_shell": "/restore/pane-3.sh"})
	expect(posix == {"cwd": "/work", "shell": "/restore/pane-3.sh", "login": false, "shell_integration": false}, "A POSIX pane runs its script directly")
	expect(Checkpoints.spawn_options({"cwd": "/work"}) == {"cwd": "/work"}, "A plain pane keeps the default shell")

func test_restored_panes_ask_for_their_saved_ids_only_from_local_history() -> void:
	var window := {"panes": [{"id": 3}, {"id": 4}, {"id": 9}], "chromiums": [{"id": 12}],
		"tabs": [{"id": 7, "tree": {"windows": [{"pane": "t3"}, {"pane": "t4"}]}}]}
	var saved := {"keep_ids": true, "windows": [window]}
	expect(Checkpoints.saved_tabs(saved) == {3: 7, 4: 7}, "Each placed pane knows its saved tab")
	expect(Checkpoints.saved_identity(saved, window.panes[0], true) == {"id": 3, "tab": 7, "through": 9},
		"A pane that opens its tab asks for both IDs, and new IDs start after the largest saved one")
	expect(Checkpoints.saved_identity(saved, window.panes[1], false) == {"id": 4, "through": 9}, "A later pane joins its tab")
	expect(Checkpoints.saved_identity(saved, window.panes[2], true) == {"id": 9, "through": 9}, "A pane outside every tab opens a new one")
	saved.keep_ids = false
	expect(Checkpoints.saved_identity(saved, window.panes[0], true) == {}, "An imported checkpoint takes new IDs")


func test_checkpoints_are_a_separated_group_inside_sessions() -> void:
	var checkpoints := Checkpoints.new()
	var commands := checkpoints.menu_entries()
	expect(commands[0].action == "SaveCheckpoint", "Save checkpoint comes first, beside the Resume menus")
	expect(not commands.is_empty(), "Desktop exposes checkpoint commands")
	expect(commands.all(func(e): return not (e.action is String and e.action == "SaveCheckpointAndQuit")), "Save checkpoint and quit is removed")
	for command in commands:
		expect(command.label.begins_with("Sessions::") and not command.label.begins_with("Sessions::Checkpoints"), "Checkpoint entries sit directly under Sessions: %s" % command.label)
		expect("checkpoint" in command.label and "snapshot" not in command.label, "Entries name the checkpoint explicitly: %s" % command.label)
	var entries: Array[Dictionary] = [{"label": "Sessions::New Session…", "action": "new"}]
	entries.append_array(commands)
	entries.append({"label": "Sessions::Servers…", "action": "servers"})
	var ordered := preload("res://scenes/session/LiveSessionMenu.gd").order(entries)
	var first := ordered.find(commands[0])
	expect(first > 0 and ordered[first - 1].action == "Separator", "A divider separates checkpoints from live sessions and servers")
	expect(ordered.slice(first) == commands, "Checkpoint command order stays intact")
	checkpoints.free()


## Records menu restores instead of running them.
class RoutingCheckpoints extends "res://scenes/Checkpoints.gd":
	var actions := []
	func menu_action(_host: Node, entry: Dictionary) -> void: actions.append(entry)


func test_menu_lists_saved_history_like_tmux_restore_agents() -> void:
	var checkpoints := RoutingCheckpoints.new()
	var now := Time.get_unix_time_from_system()
	var empty := checkpoints.menu_entries()
	var resume := empty.filter(func(e): return "Resume manual checkpoint" in e.label or "Resume auto checkpoint" in e.label)
	expect(resume.size() == 2 and resume.all(func(e): return e.label.ends_with("::No checkpoints") and not e.enabled.call(null)), "Empty histories show one disabled entry per tag")
	expect(empty.all(func(e): return "History" not in e.label and "Restore Latest" not in e.label), "No history dialog or restore-latest command")
	var local := ServerConnection.new()
	local.url = "shared://local"
	var studio := ServerConnection.new()
	studio.display_name = "Studio"
	var twin := ServerConnection.new()
	twin.display_name = "Studio"
	checkpoints.machines.assign([
		{"connection": local, "local": true, "label": tr("This Computer"), "history": {
			"manual": [{"path": "/tmp/a.json", "saved_at": now - 52 * 86400, "windows": 4, "tabs": 20, "panes": 20, "agents": 7},
				{"path": "/tmp/b.json", "saved_at": now - 90, "windows": 1, "tabs": 2, "panes": 3}],
			"auto": [{"path": "/tmp/c.json", "saved_at": now - 400 * 86400, "windows": 2, "tabs": 9, "panes": 9}]}},
		{"connection": studio, "local": false, "label": "Studio", "history": {
			"manual": [{"path": "/srv/s.json", "saved_at": now - 90, "windows": 2, "tabs": 3, "panes": 4, "agents": 5}], "auto": []}},
		{"connection": twin, "local": false, "label": "Studio", "history": {"manual": [], "auto": []}},
	])
	var entries := checkpoints.menu_entries()
	var here := "Sessions::Resume manual checkpoint::This Computer::"
	var there := "Sessions::Resume manual checkpoint::Studio::"
	var manual := entries.filter(func(e): return e.label.begins_with(here))
	var auto := entries.filter(func(e): return e.label.begins_with("Sessions::Resume auto checkpoint::This Computer::"))
	var remote := entries.filter(func(e): return e.label.begins_with(there))
	expect(manual.size() == 2 and auto.size() == 1, "Each machine is a submenu under its tag, one entry per checkpoint")
	expect(manual[0].label.ends_with("::7w ago, 4 sessions, 20 tabs, 20 panes, 7 agents") and manual[0].literal_label, "Entries read age, sessions, tabs, panes: %s" % manual[0].label)
	expect(manual[1].label.ends_with("::1m ago, 1 sessions, 2 tabs, 3 panes, 0 agents"), "Recent entries use minutes")
	expect(auto[0].label.ends_with("::1y ago, 2 sessions, 9 tabs, 9 panes, 0 agents"), "Old entries use years")
	expect(remote.size() == 1 and remote[0].label == there + "1m ago, 2 sessions, 3 tabs, 4 panes, 5 agents", "A remote machine lists its own counts: %s" % [remote])
	expect(entries.any(func(e): return e.label == "Sessions::Resume auto checkpoint::Studio::No checkpoints" and not e.enabled.call(null)), "A machine without checkpoints shows one disabled entry")
	expect(entries.any(func(e): return e.label == "Sessions::Resume manual checkpoint::Studio (2)::No checkpoints"), "Two machines with one name stay two submenus")
	var host := Node.new()
	manual[0].action.call(host)
	auto[0].action.call(host)
	remote[0].action.call(host)
	var routed := checkpoints.actions.map(func(e): return [e.tag, e.checkpoint, e.connection])
	expect(routed == [["manual", "/tmp/a.json", local], ["auto", "/tmp/c.json", local], ["manual", "/srv/s.json", studio]],
		"Choosing an entry restores that file from the machine it is listed under: %s" % [routed])
	expect(checkpoints.actions.all(func(e): return e.action == "RestoreCheckpoint"), "Menu entries restore")
	for node in [host, local, studio, twin, checkpoints]: node.free()


class ServerConnection extends Node:
	var url := "wss://example.invalid"
	var display_name := ""
	var server_alias := ""
	var server_hostname := ""
	var connected := true
	func wire_id(id: int) -> int: return id + 1000

class ServerBackend extends RefCounted:
	var connection: Node
	func work_pending() -> bool: return false

class ServerLayout extends RefCounted:
	var tabs: Array = []
	var active := -1

class ServerHost extends Node:
	var session_backend := ServerBackend.new()
	var workspace_layout := ServerLayout.new()
	var current_plugin := "flat-2d"

class ServerApplication extends Node:
	var hosts: Array[Node] = []
	var desktop_presentations: Array = []


func _server_host(connection: Node, tabs: Array, active: int) -> ServerHost:
	var host := ServerHost.new()
	host.session_backend.connection = connection
	host.workspace_layout.tabs = tabs
	host.workspace_layout.active = active
	return host


func test_save_targets_list_each_connected_server_once() -> void:
	var checkpoints := Checkpoints.new()
	var application := ServerApplication.new()
	checkpoints.application = application
	var local := ServerConnection.new()
	local.url = "shared://local"
	var remote := ServerConnection.new()
	remote.display_name = "Studio"
	var lost := ServerConnection.new()
	lost.connected = false
	for connection in [local, remote, remote, lost]:
		application.hosts.append(_server_host(connection, [{"id": 1}], 1))
	var targets := checkpoints.save_targets()
	var labels := targets.map(func(target): return target.label)
	if OS.has_feature("mobile"):
		expect(labels == ["Studio"], "Mobile saves on remote servers only: %s" % [labels])
	else:
		expect(labels == [tr("This Computer"), "Studio"], "Each connected server is listed once, in window order: %s" % [labels])
	expect(targets.all(func(target): return target.connection != lost), "A disconnected server cannot be chosen")
	for host in application.hosts: host.free()
	for node in [local, remote, lost, application]: node.free()
	checkpoints.free()


func test_shown_windows_describe_this_servers_windows_with_server_ids() -> void:
	var connection := ServerConnection.new()
	var other := ServerConnection.new()
	var shown_host := _server_host(connection, [{"id": 4, "navigation": {"center": Vector2(10, 20), "zoom": 0.5}}, {"id": 7}], 7)
	shown_host.current_plugin = "/".repeat(101)
	var other_host := _server_host(other, [{"id": 9}], 9)
	var window := Window.new()
	window.position = Vector2i(30, 40)
	window.size = Vector2i(800, 600)
	window.mode = Window.MODE_MAXIMIZED
	var shown := Checkpoints.shown_windows([shown_host, other_host], connection, func(_host): return window)
	expect(shown.size() == 1, "Only windows of the chosen server are described")
	var described: Dictionary = shown[0]
	expect(described.tabs == [1004, 1007] and described.active == 1007, "Tabs and the active tab use the server's ids: %s" % [described])
	expect(described.position == [30, 40] and described.size == [800, 600] and described.mode == Window.MODE_MAXIMIZED, "Window frame is kept")
	expect(described.navigation.keys() == ["1004"] and described.navigation["1004"].center == {"vec2": [10.0, 20.0]}, "Navigation is keyed by server tab id and encoded: %s" % [described.navigation])
	expect(not described.has("plugin"), "A world path longer than the server keeps is left out")
	var unchanged := Checkpoints.shown_windows([shown_host], other, func(_host): return window)
	expect(unchanged.is_empty(), "A server without windows here gets no presentations")
	window.free()
	for node in [shown_host, other_host, connection, other]: node.free()


func test_save_preview_and_errors_read_the_server_reply() -> void:
	var checkpoints := Checkpoints.new()
	var counted := checkpoints.preview_text({"type": "ack", "preview": {"windows": 2, "tabs": 3, "panes": 4, "agents": 1}})
	expect(counted == checkpoints.describe_checkpoint_counts({"windows": 2, "tabs": 3, "panes": 4, "agents": 1}), "Preview shows what the server would save: %s" % counted)
	expect(checkpoints.preview_text({"type": "ack", "preview": null}) == tr("unavailable"), "A failed count reads unavailable")
	var refused := {"type": "error", "message": "No terminal layout to save", "error": {"code": "no_sessions", "message": "No terminal layout to save"}}
	expect(checkpoints.preview_text(refused) == tr("No terminal layout to save"), "Server errors are shown")
	expect(Checkpoints.reply_error({"type": "error", "code": "owner_unavailable", "message": "Session owner disconnected or timed out"}) == "Session owner disconnected or timed out",
		"A lost connection explains itself")
	checkpoints.free()


## A namespaced transport (several servers, or a managed remote): the window
## shows wire ID w as local w - 1000. Its RPC replies keep numeric IDs as sent.
class NamespacedConnection extends Node:
	var topology := {"graph": {}}
	var panes: Array = []
	var chromiums: Array = []
	func local_id(id: int) -> int: return id - 1000 if id >= 1000 else id
	func remote_call(_id: int, method: String, params: Dictionary) -> Dictionary:
		if method != "session.capture" or not params.get("layout", false):
			return {"error": {"message": "unexpected %s" % method}}
		return {"result": {"version": 1, "windows": [{"panes": panes.duplicate(true), "chromiums": chromiums.duplicate(true)}]}}

class CaptureHost extends ServerHost:
	var chromiums := {}
	var terminals: Array = []
	func get_terminal_tabs() -> Array[Dictionary]:
		var result: Array[Dictionary] = []
		for id in terminals: result.append({"id": id})
		return result


# Prompt 212: testers saw "Pane closed while saving the checkpoint" with no pane
# closing. The capture named panes by wire ID; the window looked up local IDs.
func test_namespaced_capture_finds_every_pane_by_its_local_id() -> void:
	var browser := PaneAddress.CHROMIUM_BASE + 9
	var connection := NamespacedConnection.new()
	connection.panes = [
		{"id": 1007, "cwd": "/Users/Shared/gft/demo"},
		{"id": 1008, "spawned_by": 1007, "dies_with_parent": true, "filetree": {"owner": 1007, "root": "/Users/Shared/gft/demo"}},
	]
	connection.chromiums = [{"id": browser + 1000, "owner": 1007, "urls": ["about:blank"]}]
	var host := CaptureHost.new()
	host.session_backend.connection = connection
	host.terminals = [7, 8]
	host.chromiums = {browser: true}
	host.workspace_layout.tabs = [{"id": 7, "tree": {"windows": [{"pane": "t7"}, {"pane": "t8"}, {"pane": PaneAddress.key(browser)}]}}]
	await Engine.get_main_loop().process_frame
	Engine.get_main_loop().root.add_child(host)
	var checkpoints := Checkpoints.new()
	checkpoints.application = ServerApplication.new()
	checkpoints.application.hosts.append(host)
	var saved := await checkpoints.capture()
	if expect(saved.has("result"), "Every listed pane is in its owner's capture: %s" % [saved]):
		var window: Dictionary = saved.result.windows[0]
		var panes: Array = window.panes
		expect(panes.map(func(p): return int(p.id)) == [7, 8], "Panes are saved under the window's IDs: %s" % [panes])
		expect(int(panes[1].spawned_by) == 7 and int(panes[1].filetree.owner) == 7, "Parent and filetree owner use local IDs too")
		expect(window.chromiums.size() == 1 and int(window.chromiums[0].id) == browser and int(window.chromiums[0].owner) == 7,
			"The chromium reopens through its local owner: %s" % [window.chromiums])
	# A pane that really is missing from the capture still fails the save, never vanishes.
	connection.panes.pop_back()
	var missing := await checkpoints.capture()
	expect(missing.get("error", {}).get("message") == "Pane closed while saving the checkpoint",
		"A pane absent from its owner's capture is reported, not omitted: %s" % [missing])
	host.queue_free()
	for node in [connection, checkpoints.application, checkpoints]: node.free()


class SavingConnection extends ServerConnection:
	var requests := []
	var reply := {}
	func request_action(kind: String, values: Dictionary, timeout_msec: int) -> Dictionary:
		requests.append([kind, values, timeout_msec])
		return reply

class RecordingCheckpoints extends "res://scenes/Checkpoints.gd":
	var shown_results := []
	var window: Window
	func _presentation_window(_host: Node) -> Window: return window
	func show_saved_result(_host: Node, saved: Dictionary) -> void: shown_results.append(["saved", saved])
	func show_result(_host: Node, message: String, _args: Array = []) -> void: shown_results.append(["error", message])


func test_save_command_asks_the_windows_own_server_for_its_file() -> void:
	var checkpoints := RecordingCheckpoints.new()
	var application := ServerApplication.new()
	checkpoints.application = application
	checkpoints.window = Window.new()
	var connection := SavingConnection.new()
	connection.reply = {"type": "ack", "receipt": {"path": "/srv/checkpoint-1.json", "windows": 1, "tabs": 1, "panes": 2, "agents": 0}}
	var host := _server_host(connection, [{"id": 3}], 3)
	application.hosts.append(host)
	await checkpoints.menu_action(host, {"action": "SaveCheckpoint"})
	expect(connection.requests.size() == 1 and connection.requests[0][0] == "checkpoint_save", "The window's server saves; the client runs no CLI: %s" % [connection.requests])
	expect(connection.requests[0][1].shown[0].tabs == [1003], "The save describes how this client shows the server's sessions")
	expect(checkpoints.shown_results == [["saved", connection.reply.receipt]], "The receipt shows the server's file: %s" % [checkpoints.shown_results])
	expect(not checkpoints.busy and not checkpoints.capturing, "A finished save frees the menu")
	connection.reply = {"type": "error", "message": "No terminal layout to save"}
	await checkpoints.menu_action(host, {"action": "SaveCheckpoint"})
	expect(checkpoints.shown_results.back() == ["error", "No terminal layout to save"], "A refused save explains why")
	connection.connected = false
	await checkpoints.menu_action(host, {"action": "SaveCheckpoint"})
	expect(connection.requests.size() == 2 and checkpoints.shown_results.back() == ["error", "Server is not connected"], "Without a server nothing is saved")
	checkpoints.window.free()
	for node in [host, connection, application, checkpoints]: node.free()


func test_save_form_receipt_names_the_chosen_server_and_its_file() -> void:
	var checkpoints := Checkpoints.new()
	var saved := checkpoints.saved_text("Studio", {"type": "ack", "receipt": {"path": "/srv/checkpoint-1.json", "windows": 1, "tabs": 2, "panes": 3, "agents": 0}})
	var lines := saved.split("\n")
	expect(lines.size() == 4 and lines[1] == "Studio" and lines[3] == "/srv/checkpoint-1.json", "The receipt lists the server and the file it wrote: %s" % saved)
	expect(checkpoints.saved_text("Studio", {"type": "ack"}) == "Studio\n" + tr("Checkpoint failed"), "A reply without a file is a failure")
	checkpoints.free()


## Replies arrive only when the test answers them, in any order.
class DeferredConnection extends ServerConnection:
	signal answered
	var asked := []
	var replies := {}
	func request_action(kind: String, values: Dictionary, _timeout_msec: int) -> Dictionary:
		var index := asked.size()
		asked.append([kind, values])
		while not replies.has(index): await answered
		return replies[index]
	func answer(index: int, reply: Dictionary) -> void:
		replies[index] = reply
		answered.emit()

class FormLocalization extends RefCounted:
	func text(node: Object, key: String, args: Array, property: String) -> void:
		node.set(property, tr(key) % args if not args.is_empty() else tr(key))

class FormHost extends ServerHost:
	var localization := FormLocalization.new()


## Pick `index` from the dropdown's menu as a click does. Godot emits
## `item_selected` only inside a running tree, which unit cases are not.
func choose(servers: OptionButton, index: int) -> void:
	servers.get_popup().index_pressed.emit(index)
	if not servers.is_inside_tree(): servers.item_selected.emit(servers.selected)


func test_save_form_counts_and_saves_only_the_chosen_server() -> void:
	var checkpoints := RecordingCheckpoints.new()
	var application := ServerApplication.new()
	checkpoints.application = application
	var studio := DeferredConnection.new()
	studio.display_name = "Studio"
	var lab := DeferredConnection.new()
	lab.display_name = "Lab"
	var hosts: Array[FormHost] = []
	for connection in [studio, lab]:
		var host := FormHost.new()
		host.session_backend.connection = connection
		host.workspace_layout.tabs = [{"id": 1}]
		host.workspace_layout.active = 1
		Engine.get_main_loop().root.add_child(host)
		application.hosts.append(host)
		hosts.append(host)
	# Unit cases run before the tree starts, so the form is built, not popped up.
	var dialog := checkpoints.save_form(hosts[0], checkpoints.save_targets())
	expect(dialog.get_parent() == hosts[0], "The form opens on the window that asked")
	var servers: OptionButton = dialog.find_child("Servers", true, false)
	var preview: Label = dialog.find_child("Preview", true, false)
	var result: Label = dialog.find_child("Result", true, false)
	expect(servers.item_count == 2 and servers.get_item_text(0) == "Studio" and servers.get_item_text(1) == "Lab", "Both connected servers are offered")
	expect(studio.asked == [["checkpoint_info", {}]] and preview.text == tr("Counting…"), "The first server is counted on open")

	# Lab is chosen from the dropdown's menu while Studio's count is still on its way.
	choose(servers, 1)
	expect(servers.selected == 1, "The dropdown shows Lab")
	expect(lab.asked == [["checkpoint_info", {}]], "Choosing a server counts it")
	studio.answer(0, {"type": "ack", "preview": {"windows": 9, "tabs": 9, "panes": 9, "agents": 9}})
	expect(preview.text == tr("Counting…"), "A late count from the previous server is dropped: %s" % preview.text)
	var lab_counts := {"windows": 1, "tabs": 2, "panes": 3, "agents": 0}
	lab.answer(0, {"type": "ack", "preview": lab_counts})
	expect(preview.text == checkpoints.describe_checkpoint_counts(lab_counts), "The chosen server's count is shown: %s" % preview.text)

	dialog.confirmed.emit()
	expect(lab.asked.size() == 2 and lab.asked[1][0] == "checkpoint_save", "Save asks the chosen server: %s" % [lab.asked])
	expect(studio.asked.size() == 1, "The other server saves nothing")
	expect(result.text == tr("Saving…") and dialog.get_ok_button().disabled and servers.disabled, "The form waits for the save")
	lab.answer(1, {"type": "ack", "receipt": {"path": "/srv/lab/checkpoint-7.json", "windows": 1, "tabs": 2, "panes": 3, "agents": 0}})
	var lines := result.text.split("\n")
	expect(lines.size() == 4 and lines[1] == "Lab" and lines[3] == "/srv/lab/checkpoint-7.json", "The receipt names the chosen server and its file: %s" % result.text)
	expect(not dialog.dialog_hide_on_ok and not dialog.is_queued_for_deletion() and not dialog.get_ok_button().disabled and not servers.disabled, "The form stays open with its receipt")
	expect(checkpoints.shown_results.is_empty(), "No separate result window opens")

	# Switching again clears the receipt and recounts.
	choose(servers, 0)
	expect(servers.selected == 0 and result.text.is_empty() and preview.text == tr("Counting…") and studio.asked.size() == 2, "Switching clears the receipt and counts again")
	studio.answer(1, {"type": "error", "message": "unavailable"})
	expect(preview.text == tr("unavailable"), "A failed count reads unavailable")
	for host in hosts: host.free()
	for node in [studio, lab, application, checkpoints]: node.free()


## Prompt 378: opening the dropdown opens only its list, and a swipe has
## nothing to scroll. The list is its own popup window over the form, so its
## length never sizes the form, and the form holds no scroll container.
func test_save_form_dropdown_overlays_and_the_form_does_not_scroll() -> void:
	var checkpoints := RecordingCheckpoints.new()
	var application := ServerApplication.new()
	checkpoints.application = application
	var host := FormHost.new()
	var connection := DeferredConnection.new()
	connection.display_name = "Studio"
	host.session_backend.connection = connection
	host.workspace_layout.tabs = [{"id": 1}]
	Engine.get_main_loop().root.add_child(host)
	application.hosts.append(host)
	var one := checkpoints.save_form(host, checkpoints.save_targets())
	var many_targets: Array[Dictionary] = []
	for index in 20: many_targets.append({"connection": connection, "local": false, "label": "Server %d" % index})
	var many := checkpoints.save_form(host, many_targets)
	var servers: OptionButton = many.find_child("Servers", true, false)
	var list: Node = servers.get_popup()
	expect(servers.item_count == 20 and list is Window and not list is Control,
		"The server list is a popup window over the form, not a row inside it")
	expect(many.get_contents_minimum_size().y == one.get_contents_minimum_size().y,
		"A long server list does not make the form taller: %s vs %s" % [many.get_contents_minimum_size(), one.get_contents_minimum_size()])
	expect(many.find_children("*", "ScrollContainer", true, false).filter(func(node): return not servers.is_ancestor_of(node)).is_empty(),
		"The form has no scroll container, so a swipe cannot move its title, close button or actions")
	host.free()
	for node in [connection, application, checkpoints]: node.free()
