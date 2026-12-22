extends SceneTree
## End-to-end headless smoke for SessionPanelDrag on mobile / federated clients
## (FederatedConnection + opens_windows() == false): pane drags, tab drags,
## blank-list drops, cross-server rejection, and transfer + session_switch commit.
## godot --headless --path . --script tests/session_panel_federated_smoke.gd

const SessionDrag := preload("res://scenes/session/SessionPanelDrag.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const ScreenSpace := preload("res://scenes/ScreenSpace.gd")

var failures := 0


class FakeView extends Control:
	var rects := {}
	func hit_rect(key: String) -> Rect2:
		return rects.get(key, Rect2())


class FakePanel extends Node:
	var mod_name := "sessions"
	var view: Control
	func _init(v: Control) -> void:
		view = v
		add_to_group("panel_window")


class FakeModHost extends RefCounted:
	var published: Array = []
	func publish(key: String, text: String) -> void:
		published.append({"key": key, "text": text})


class FakeMods extends Node:
	var host := FakeModHost.new()
	var refreshes := 0
	func queue_refresh() -> void:
		refreshes += 1


class FakePeer extends Node:
	var url := "ws://server-a"
	var ssh_profile_url := ""
	var workspace := "$1"
	var available_sessions: Array = [{"id": "$1", "name": "main"}, {"id": "$2", "name": "work"}]
	var connected := true
	var calls: Array = []
	var fail_transfer := false
	var ready_sessions := {}
	var host: Node

	func wire_id(id: int) -> int:
		return id

	func disconnect_remote() -> void:
		connected = false

	func session_view_ready(name: String) -> bool:
		return ready_sessions.get(name, true)

	func request_action(kind: String, request: Dictionary) -> Dictionary:
		calls.append({"kind": kind, "request": request.duplicate(true)})
		if kind == "regroup":
			var layout = host.workspace_layout
			var source: Dictionary = layout.tab(layout.containing(request.pane))
			source.tree.windows = source.tree.windows.filter(func(w): return w.pane != request.pane)
			var next_id: int = 99 if request.tab == null else int(request.tab)
			if layout.tab(next_id).is_empty():
				layout.add(next_id, {"windows": [Layout.leaf(request.pane)], "tiling": false})
			else:
				layout.tab(next_id).tree.windows.append(Layout.leaf(request.pane))
			return {"tab": next_id}
		if kind == "session_transfer":
			if fail_transfer:
				return {"type": "error", "message": "Transfer rejected"}
			var dest := str(request.get("destination", ""))
			if dest.is_empty(): dest = "$new"
			return {"workspace": dest, "tab": request.tab, "source_empty": false}
		if kind == "session_switch":
			workspace = str(request.name)
			ready_sessions[workspace] = true
			return {"workspace": workspace}
		return {}


class FakeFederation extends Node:
	var owners := {}
	var selected: Node
	var connected := true


class FakeBackend extends RefCounted:
	var is_remote := true
	var connection: Node
	func work_pending() -> bool:
		return false
	func commit_workspace(_host: Node) -> void:
		pass


class FakeClient extends Node:
	var federated := true
	var transferring := false
	var applying := false
	var topology_signature := "sig"
	var workspace_signature := "wsig"
	var switching_peer: Node = null
	var switching_topology_generation := 0
	var connection: Node
	var host: Node
	var refreshes := 0
	func _refresh() -> void:
		refreshes += 1


class FakeHost extends Node:
	var session_backend: RefCounted
	var workspace_layout := Layout.new()
	var close_dialog = null
	var layout_transaction := false
	var sessions := {}
	var chromiums := {}
	var server_chooser: Callable = Callable()
	var active_session_id := 10
	func focus_pane(key: String) -> void:
		workspace_layout.active = workspace_layout.containing(key)


class FakeSessionsWindow extends Window:
	var mod_name := "sessions"
	func _init() -> void:
		visible = false
		add_to_group(&"panel_window")


class FakeStrip extends Control:
	var external := false
	var window_drag := false
	func set_drag_external(value: bool) -> void:
		external = value


class FakeApp extends Node:
	enum DragMode { REORDER, DOCKED, MERGE, FLOATING, BLOCKED, SUBTAB }
	var scripted_pointer := true
	var allow_windows := false
	var mods := FakeMods.new()
	var drag := {}
	var drag_preview: Control = null
	var hover_scheduled := 0
	var hosts: Array = []
	var desktop_presentations: Array = []

	func desktop_presentation(client: Node) -> RefCounted:
		for view in desktop_presentations:
			if view.client == client: return view
		var view := preload("res://scenes/remote/DesktopPresentation.gd").new()
		view.client = client
		desktop_presentations.append(view)
		return view

	func opens_windows() -> bool:
		return allow_windows

	func _clear_drop_hints() -> void:
		pass

	func _hover_tab(_host: Node, _id: int) -> void:
		pass

	func schedule_drag_hover() -> void:
		hover_scheduled += 1

	func move_pane(source: Node, _target: Node, key: String, destination := -1, _pane := "", _edge := "right", _commit := true, _rects := {}) -> bool:
		var peer: FakePeer = source.session_backend.connection.owners[source.workspace_layout.containing(key)]
		var reply: Dictionary = await peer.request_action("regroup", {"pane": key, "tab": null if destination < 0 else destination})
		return reply.get("type") != "error"


func _initialize() -> void:
	run.call_deferred()


func check(ok: bool, message: String) -> void:
	print(("PASS " if ok else "FAIL ") + message)
	if not ok: failures += 1


func run() -> void:
	root.size = Vector2i(800, 600)
	await process_frame

	var app := FakeApp.new()
	root.add_child(app)
	app.add_child(app.mods)
	var peer_a := FakePeer.new()
	peer_a.url = "ws://server-a"
	peer_a.workspace = "$1"
	var peer_b := FakePeer.new()
	peer_b.url = "ws://server-b"
	peer_b.workspace = "$9"
	var federation := FakeFederation.new()
	federation.selected = peer_a
	federation.add_child(peer_a)
	federation.add_child(peer_b)
	var client := FakeClient.new()
	client.federated = true
	client.connection = federation
	client.add_child(federation)
	var host := FakeHost.new()
	var backend := FakeBackend.new()
	backend.connection = federation
	host.session_backend = backend
	peer_a.host = host
	peer_b.host = host
	host.workspace_layout.add(10, {"windows": [Layout.leaf("t1"), Layout.leaf("t2")], "tiling": false})
	host.workspace_layout.add(20, {"windows": [Layout.leaf("t3")], "tiling": false})
	host.workspace_layout.active = 10
	federation.owners = {10: peer_a, 20: peer_a}
	client.host = host
	client.add_child(host)
	app.add_child(client)

	var view := FakeView.new()
	view.position = Vector2(0, 0)
	view.size = Vector2(220, 400)
	view.rects = {
		"session-ws://server-a-$1": Rect2(0, 20, 220, 30),
		"session-ws://server-a-$2": Rect2(0, 50, 220, 30),
		"session-ws://server-b-$9": Rect2(0, 120, 220, 30),
		"server-ws://server-a": Rect2(0, 0, 220, 20),
		"list": Rect2(0, 0, 220, 400),
	}
	var panel := FakePanel.new(view)
	app.add_child(view)
	app.add_child(panel)
	var strip := FakeStrip.new()
	app.add_child(strip)
	app.mods.set_meta(&"session_groups", [
		{"id": "ws://server-a", "sessions": [{"id": "$1"}, {"id": "$2"}]},
		{"id": "ws://server-b", "sessions": [{"id": "$9"}]},
	])
	await process_frame

	# 1. Blank list hit on federated client resolves owner peer without accessing .url on FederatedConnection.
	var blank := ScreenSpace.of(view, Vector2(100, 300))
	var hit := SessionDrag.hit(app, blank, host, 10)
	check(hit.get("server") == "ws://server-a" and hit.get("session") == "" and hit.get("key") == "list",
		"Federated blank-list hit resolves owner server without url error")

	# 2. Tab drag on mobile/federated reaches Sessions panel and highlights destination row.
	var row_a2 := ScreenSpace.of(view, Vector2(100, 65))
	var row_b9 := ScreenSpace.of(view, Vector2(100, 135))
	app.drag = {"source": host, "id": 20, "kind": "tab", "strip": strip}
	check(SessionDrag.update(app, row_a2), "Tab drag over Sessions panel is handled on mobile")
	check(app.drag.get("session_drop", {}).get("session") == "$2", "Tab drag targets hovered session on same server")
	check(strip.external, "Tab drag hides carried tab while over Sessions panel")
	check(app.hover_scheduled == 1, "Mobile federated drag schedules hover-open preview over another session")

	# 3. Cross-server drop is rejected cleanly.
	check(SessionDrag.update(app, row_b9), "Cross-server hover stays handled by Sessions panel")
	check(not app.drag.has("session_drop"), "Cross-server drop clears session_drop")

	# 4. Pane drag over blank list targets a new session on source server.
	app.drag = {"source": host, "id": 10, "kind": "pane", "pane": "t1", "strip": strip}
	check(SessionDrag.update(app, blank), "Pane drag over blank list is handled on mobile")
	check(app.drag.get("session_drop", {}).get("server") == "ws://server-a" and app.drag.session_drop.session == "",
		"Pane drag over blank list targets new session on pane owner server")

	# 5. Commit: tab dropped on own current session is a no-op.
	await SessionDrag.commit(app, {"source": host, "id": 20, "kind": "tab", "session_drop": {"server": "ws://server-a", "session": "$1"}}, null)
	check(peer_a.calls.is_empty(), "Dropping a tab on its own current session sends no transfer")

	# 6. Commit: tab dropped on another session transfers and switches there.
	await SessionDrag.commit(app, {"source": host, "id": 20, "kind": "tab", "session_drop": {"server": "ws://server-a", "session": "$2"}}, null)
	check(peer_a.calls.size() == 2
		and peer_a.calls[0].kind == "session_transfer" and peer_a.calls[0].request == {"tab": 20, "destination": "$2"}
		and peer_a.calls[1].kind == "session_switch" and peer_a.calls[1].request == {"name": "$2"},
		"Federated tab drop transfers to destination session and switches there")
	check(not client.transferring and not client.applying and client.refreshes == 1,
		"Client transfer locks release and refresh after commit")

	# 7. Commit: pane from split tab dropped on blank list splits, transfers to new session, and switches there.
	peer_a.calls.clear()
	peer_a.workspace = "$1"
	federation.owners[99] = peer_a
	await SessionDrag.commit(app, {"source": host, "id": 10, "kind": "pane", "pane": "t1", "keys": ["t1"], "session_drop": {"server": "ws://server-a", "session": ""}}, null)
	check(peer_a.calls.size() == 3
		and peer_a.calls[0].kind == "regroup" and peer_a.calls[0].request.pane == "t1"
		and peer_a.calls[1].kind == "session_transfer" and peer_a.calls[1].request == {"tab": 99}
		and peer_a.calls[2].kind == "session_switch" and peer_a.calls[2].request == {"name": "$new"},
		"Federated pane drop splits from multi-pane tab, transfers to new session, and switches there")

	# 8. Commit: failed transfer restores split pane and releases locks.
	host.workspace_layout.add(30, {"windows": [Layout.leaf("t4"), Layout.leaf("t5")], "tiling": false})
	federation.owners[30] = peer_a
	peer_a.calls.clear()
	peer_a.workspace = "$1"
	peer_a.fail_transfer = true
	await SessionDrag.commit(app, {"source": host, "id": 30, "kind": "pane", "pane": "t4", "keys": ["t4"], "session_drop": {"server": "ws://server-a", "session": "$2"}}, null)
	check(peer_a.calls.size() == 3
		and peer_a.calls[2].kind == "regroup" and peer_a.calls[2].request == {"pane": "t4", "tab": 30, "restore": true},
		"Failed transfer restores split pane to its original tab")
	check(not client.transferring and not client.applying, "Client locks release cleanly on transfer error")

	# 9. Commit: pane from split tab dropped on own current session (matched by name)
	# splits cleanly into its own tab without calling session_transfer or warning.
	peer_a.calls.clear()
	peer_a.fail_transfer = false
	peer_a.workspace = "main"
	host.workspace_layout.add(40, {"windows": [Layout.leaf("t6"), Layout.leaf("t7")], "tiling": false})
	federation.owners[40] = peer_a
	await SessionDrag.commit(app, {"source": host, "id": 40, "kind": "pane", "pane": "t6", "keys": ["t6"], "session_drop": {"server": "ws://server-a", "session": "$1"}}, null)
	check(peer_a.calls.size() == 1 and peer_a.calls[0].kind == "regroup" and peer_a.calls[0].request == {"pane": "t6", "tab": null},
		"Same-session split pane drop creates a new tab locally without session_transfer error")

	# 10. clear(app, target_host) preserves federated_drag_preview until settle_federated_preview runs.
	var preview_client := FakeClient.new()
	preview_client.federated = false
	preview_client.set_meta(&"federated_drag_preview", true)
	var preview_peer := FakePeer.new()
	preview_peer.workspace = "$2"
	preview_client.connection = preview_peer
	preview_client.add_child(preview_peer)
	var preview_host := FakeHost.new()
	var preview_backend := FakeBackend.new()
	preview_backend.connection = preview_peer
	preview_host.session_backend = preview_backend
	preview_client.host = preview_host
	preview_client.add_child(preview_host)
	app.add_child(preview_client)
	app.hosts.append(preview_host)
	app.desktop_presentation(preview_client).parked = true
	app.set_meta(&"session_drag_origin", client)
	app.set_meta(&"session_drag_presentations", [preview_client])
	SessionDrag.clear(app, preview_host)
	check(not preview_client.is_queued_for_deletion() and preview_host in app.hosts,
		"clear(app, target_host) keeps federated hover preview alive for deferred drop commit")
	peer_a.calls.clear()
	peer_a.workspace = "$1"
	federation.selected = peer_b
	federation.owners[host.workspace_layout.active] = peer_b
	await SessionDrag.settle_federated_preview(app, host, preview_host, peer_a, 20, true)
	check(peer_a.calls.size() == 1 and peer_a.calls[0].kind == "session_switch" and peer_a.calls[0].request == {"name": "$2"},
		"settle_federated_preview switches federated peer to hovered destination session")
	check(preview_client.is_queued_for_deletion() and not (preview_host in app.hosts),
		"settle_federated_preview disposes temporary hover preview after switch")

	# 11. Real TabStrip starts drag directly from InputEventScreenTouch + InputEventScreenDrag.
	var real_strip: Control = preload("res://scenes/TabStrip.gd").new()
	real_strip.position = Vector2(0, 0)
	real_strip.size = Vector2(400, 36)
	app.add_child(real_strip)
	real_strip.reconcile([{"id": 10, "title": "One"}, {"id": 20, "title": "Two"}], 10)
	await process_frame
	var started_tabs: Array = []
	var motion_points: Array = []
	real_strip.drag_started.connect(func(tab_id: int): started_tabs.append(tab_id))
	real_strip.external_motion = func(pt: Vector2): motion_points.append(pt)
	var tab_button: Button = real_strip.buttons[20]
	var touch_down := InputEventScreenTouch.new()
	touch_down.index = 0
	touch_down.pressed = true
	touch_down.position = Vector2(20, 18)
	real_strip._tab_input(20, tab_button, touch_down)
	var touch_drag := InputEventScreenDrag.new()
	touch_drag.index = 0
	touch_drag.position = Vector2(20, 34)
	real_strip._tab_input(20, tab_button, touch_drag)
	check(started_tabs == [20] and real_strip._touch_finger == 0 and motion_points.size() == 1,
		"TabStrip initiates touch drag immediately on InputEventScreenDrag with finger tracking")

	# 12. Both menus track the same panel without rebuilding their entries.
	var LiveMenu := preload("res://scenes/session/LiveSessionMenu.gd")
	var sessions: Dictionary = LiveMenu.entries(host)[0]
	var view_toggle: Dictionary = LiveMenu.panel_entry("View")
	check(not sessions.checked.call(host) and not view_toggle.checked.call(host), "Both Sessions Panel toggles start unchecked")
	var sessions_win := FakeSessionsWindow.new()
	root.add_child(sessions_win)
	check(sessions.checked.call(host) and view_toggle.checked.call(host), "Both Sessions Panel toggles are checked while open")
	check(LiveMenu.entries(host)[0].label == "Sessions::Sessions Panel" and view_toggle.label == "View::Sessions Panel",
		"Both labels stay fixed while open")
	sessions_win.queue_free()
	await process_frame
	check(not sessions.checked.call(host) and not view_toggle.checked.call(host), "Both Sessions Panel toggles clear on close")

	print("session_panel_federated_smoke: %d failure(s)" % failures)
	quit(0 if failures == 0 else 1)
