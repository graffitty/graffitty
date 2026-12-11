extends "res://tests/unit/test_case.gd"

const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Views := preload("res://scenes/remote/RemoteViewState.gd")
const Connection := preload("res://scenes/remote/RemoteConnection.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")

class Host extends Node:
	var workspace_layout := Layout.new()
	var workspace_view: Control

func transport(offset := 0) -> Node:
	var result := Connection.new()
	result.url = "ws://example.test:7183"
	result.workspace = "main"
	result.epoch = "live-owner"
	result.namespace_ids = true
	result.local_ids = {0: 10 + offset, 1: 11 + offset, 2: 12 + offset}
	result.topology = {"tabs": [{"id": 10 + offset}, {"id": 11 + offset}], "panes": []}
	return result

func group(id: int, pane: int) -> Dictionary:
	return {"id": id, "focused": PaneAddress.key(pane), "tree": {"windows": [{"pane": PaneAddress.key(pane), "shown": true}]}}

func store() -> RefCounted:
	return Views.new(cache_directory().path_join("views-%d.json" % Time.get_ticks_usec()))

func test_recent_connections_survive_restart_newest_first_and_explicit_forget() -> void:
	var views := store()
	var key := JSON.stringify(["ws://example.test:7183", "main"])
	for other in ["a", "b", "c", "d"]: views.remember_connection(other)
	views.remember_connection(key)
	var reloaded: Array[String] = Views.new(views.path).recent_connections
	expect(Array(reloaded) == [key, "d", "c", "b"], "The last %d servers survive process recreation, newest first" % Views.RECENT_LIMIT)
	views.remember_connection("c")
	expect(Array(Views.new(views.path).recent_connections) == ["c", key, "d", "b"], "Watching a server again moves it to the front")
	views.forget_connection(key)
	expect(key not in Views.new(views.path).recent_connections, "Explicit disconnect is persisted")
	DirAccess.remove_absolute(views.path)

func test_restart_restores_owner_ids_camera_and_pane_without_sharing_geometry() -> void:
	var views := store()
	var connection := transport()
	var host := Host.new()
	host.workspace_layout.tabs.assign([group(10, 10), group(11, 12)])
	host.workspace_layout.active = 11
	var navigation := {"overview": true, "center": [-320.0, 980.0], "zoom": 0.65, "pan_only": true}
	host.workspace_layout.tab(11).navigation = navigation.duplicate(true)
	views.capture(host, [connection])
	var reopened := Views.new(views.path)
	var replacement := transport(100)
	var restored := group(111, 112)
	var geometry: Dictionary = restored.tree.duplicate(true)
	restored.focused = ""
	reopened.restore_tab(replacement, restored)
	expect(reopened.active_tab(replacement) == 111, "Restart selects the same server tab despite new frontend IDs")
	expect(restored.get("navigation") == navigation and restored.focused == "t112", "Pan, zoom and focused pane survive a disk round trip")
	expect(restored.tree == geometry, "Saved navigation cannot overwrite the server's layout")
	navigation.zoom = 2.0
	expect(restored.navigation.zoom == 0.65, "Saved camera state does not alias the live layout")
	DirAccess.remove_absolute(views.path)
	host.free()
	connection.free()
	replacement.free()

func test_monitor_autosaves_merge_tabs_across_windows_and_restart() -> void:
	var primary := preload("res://scenes/remote/RemoteClient.gd").new()
	var manager := preload("res://scenes/remote/RemoteManager.gd").new()
	expect(manager.view_state == primary.view_state, "The server manager and standalone windows share one device store")
	primary.view_state = store()
	var app: Node = Engine.get_main_loop().root.get_node("TerminalApplication")
	var peer: Node = app._session_client(primary, "main", false, 11)
	expect(peer.view_state == primary.view_state, "A monitor peer inherits its source's store")
	var first := transport()
	var second := transport(100)
	var left := Host.new()
	var right := Host.new()
	left.workspace_layout.tabs.assign([group(10, 10)])
	right.workspace_layout.tabs.assign([group(111, 112)])
	left.workspace_layout.active = 10
	right.workspace_layout.active = 111
	var left_camera := {"overview": true, "center": [15.0, 21.0], "zoom": 0.7}
	var right_camera := {"overview": true, "center": [303.0, -90.0], "zoom": 1.4}
	left.workspace_layout.tab(10).navigation = left_camera
	right.workspace_layout.tab(111).navigation = right_camera
	primary.view_state.capture(left, [first])
	peer.view_state.capture(right, [second])
	left_camera.zoom = 2.0
	primary.view_state.capture(left, [first])
	var reopened := Views.new(peer.view_state.path)
	var left_tab := group(110, 110)
	var right_tab := group(11, 12)
	left_tab.focused = ""
	right_tab.focused = ""
	reopened.restore_tab(second, left_tab)
	reopened.restore_tab(first, right_tab)
	expect(left_tab.get("navigation") == left_camera and left_tab.focused == "t110", "The first monitor restores its latest camera and focus")
	expect(right_tab.get("navigation") == right_camera and right_tab.focused == "t12", "Saving the first monitor again preserves the second monitor's camera and focus")
	DirAccess.remove_absolute(peer.view_state.path)
	for node in [left, right, first, second, primary, peer, manager]: node.free()

func test_server_session_and_epoch_isolate_views_and_removed_targets_fall_back() -> void:
	var views := store()
	var connection := transport()
	var host := Host.new()
	host.workspace_layout.tabs.assign([group(10, 10), group(11, 12)])
	host.workspace_layout.active = 11
	host.workspace_layout.tab(11).navigation = {"overview": false, "center": [0, 0], "zoom": 1.0, "pan_only": false}
	views.capture(host, [connection])
	for property in ["url", "workspace", "epoch"]:
		var original: String = connection.get(property)
		connection.set(property, "different")
		var untouched := group(11, 12)
		views.restore_tab(connection, untouched)
		expect(views.active_tab(connection) == -1 and not untouched.has("navigation"), "A different %s cannot inherit the view" % property)
		connection.set(property, original)
	connection.topology.tabs = [{"id": 10}]
	expect(views.active_tab(connection) == -1, "A closed tab is never selected")
	var surviving := group(11, 10)
	views.restore_tab(connection, surviving)
	expect(surviving.focused == "t10", "A closed focused pane leaves the current valid focus intact")
	expect(surviving.navigation.overview == false, "Main View remains fitted instead of becoming an overview")
	DirAccess.remove_absolute(views.path)
	host.free()
	connection.free()

func test_malformed_navigation_and_obsolete_documents_are_ignored() -> void:
	var views := store()
	var connection := transport()
	for navigation in [{"overview": true, "center": [0], "zoom": 1}, {"overview": true, "center": [0, 0], "zoom": 0}, {"overview": true, "center": [NAN, 0], "zoom": 1}, {"overview": true, "center": [0, 0], "zoom": "large"}, {"overview": true, "center": [0, 0], "zoom": 1, "pan_only": "yes"}]:
		views.entries[Views._key(connection)] = {"epoch": connection.epoch, "active": "invalid", "tabs": {"1": {"navigation": navigation, "focused": []}}}
		var restored := group(11, 12)
		views.restore_tab(connection, restored)
		expect(not restored.has("navigation") and restored.focused == "t12" and views.active_tab(connection) == -1, "Invalid preference cannot corrupt navigation or focus")
	var file := FileAccess.open(views.path, FileAccess.WRITE)
	file.store_string(JSON.stringify({"version": 0, "connections": views.entries}))
	file.close()
	expect(Views.new(views.path).entries.is_empty(), "There is only one supported view-state document version")
	DirAccess.remove_absolute(views.path)
	connection.free()

func test_last_session_per_server_survives_restart() -> void:
	var views := store()
	expect(views.session("ws://example.test:7183").is_empty(), "A new server has no remembered session")
	var connection := transport()
	connection.workspace = "work"
	views.remember_session(connection)
	var reopened := Views.new(views.path)
	expect(reopened.session("ws://example.test:7183/") == "work", "The last session survives an app restart")
	expect(reopened.session("ws://other.test:7183").is_empty(), "Servers keep separate sessions")
	connection.free()

func test_window_views_are_private_and_switch_autosave_cannot_relabel_old_tabs() -> void:
	var views := Views.new("", false)
	var other_window := Views.new("", false)
	var connection := transport()
	connection.topology.workspace = connection.workspace
	var host := Host.new()
	host.workspace_layout.tabs.assign([group(10, 10)])
	host.workspace_layout.active = 10
	host.workspace_layout.tab(10).navigation = {"overview": true, "center": [70, -20], "zoom": 0.7, "pan_only": false}
	views.capture(host, [connection])
	expect(views.active_tab(connection) == 10, "The departing window captures its tab")
	expect(other_window.active_tab(connection) == -1, "Another window has an independent view")
	connection.workspace = "arriving"
	views.capture(host, [connection])
	expect(views.active_tab(connection) == -1, "Autosave between switch and topology cannot relabel departing tabs")
	connection.workspace = "main"
	var restored := group(10, 10)
	views.restore_tab(connection, restored)
	expect(restored.navigation.zoom == 0.7, "The original viewport remains available")
	expect(views.path.is_empty(), "Desktop window navigation does not share a persisted device store")
	host.free()
	connection.free()

func test_failed_save_retries_unchanged_state_and_preserves_prior_view() -> void:
	var views := store()
	views.remember_connection("original")
	var original_path: String = views.path
	# A file used as a parent directory produces a real non-capacity error.
	views.path = original_path.path_join("child")
	var app: Node = Engine.get_main_loop().root.get_node("TerminalApplication")
	var previous_service: Node = app.notifications
	var service := preload("res://scenes/AppNotifications.gd").new()
	app.notifications = service
	var before: int = service.history.size()
	views.remember_connection("latest")
	views.remember_connection("latest")
	expect(views.save_pending and Views.warned_paths.has(views.path), "One reported outage keeps the save pending")
	expect(service.history.size() == before + 1 and service.history.back().localization.title == "Workspace layout", "Repeated write failures produce one readable notification")
	expect(Array(Views.new(original_path).recent_connections) == ["original"], "A failed write preserves the prior view")
	DirAccess.remove_absolute(original_path)
	views.remember_connection("latest")
	expect(not views.save_pending and not Views.warned_paths.has(views.path), "A successful retry clears the warning")
	expect(Views.new(views.path).recent_connections.front() == "latest", "An unchanged view is retried after storage recovers")
	DirAccess.remove_absolute(views.path)
	DirAccess.remove_absolute(original_path)
	app.notifications = previous_service
	service.free()

func test_capacity_failures_explain_the_local_autosave_once_per_cause() -> void:
	var views := store()
	var app: Node = Engine.get_main_loop().root.get_node("TerminalApplication")
	var previous: Node = app.notifications
	var service := preload("res://scenes/AppNotifications.gd").new()
	app.notifications = service
	for cause in ["full", "quota"]:
		for attempt in 2:
			views._save_failed({"cause": cause, "detail": "write failed"})
		var entry: Dictionary = service.history.back()
		expect(entry.localization.title == ("Storage full" if cause == "full" else "Storage quota exceeded"),
			"The warning names the filesystem's cause")
		expect(entry.localization.body.contains("this device") and entry.level == "warning",
			"The notification identifies the device that needs free space")
	expect(service.history.size() == 2, "Each distinct cause is reported once across retries")
	Views.warned_paths.erase(views.path)
	app.notifications = previous
	service.free()
