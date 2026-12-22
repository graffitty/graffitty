extends "res://tests/mods_fixture.gd"
## The Sessions window renders the Sessions mod from published servers and
## switches sessions through the owning peer. No real servers.
const Fixture := preload("res://tests/unit/sessions_test.gd")
const SessionDrag := preload("res://scenes/session/SessionPanelDrag.gd")
const ScreenSpace := preload("res://scenes/ScreenSpace.gd")

func check_drop_targets(dialog: Window, peer: Node, label: String) -> void:
	var row: Rect2 = dialog.view.hit_rect("session-%s-$2" % peer.url)
	var found := SessionDrag.hit(app, ScreenSpace.of(dialog.view, row.get_center()), app.hosts[0])
	check(found.get("session") == "$2" and found.get("server") == peer.url, label + " session row accepts a transfer")
	var plus: Rect2 = dialog.view.hit_rect("new-%s" % peer.url)
	# Compact sidebars omit the header; blank list space is their new-session target.
	var point: Vector2 = plus.get_center() if plus.has_area() else dialog.view.hit_rect("list").end - Vector2(2, 2)
	found = SessionDrag.hit(app, ScreenSpace.of(dialog.view, point), app.hosts[0])
	check(found.get("session") == "" and found.get("server") == peer.url, label + " new-session target accepts a drop: " + str(found))

class Reply extends RefCounted:
	signal completed(success: bool)

class Peer extends Fixture.Peer:
	signal changed
	var replies := {}
	var switched := ""
	var created := 0
	var topology_session := "$1"
	var hold_topology := false
	func session_view_ready(session: String) -> bool: return topology_session == session
	func request_action(action: String, params: Dictionary, _timeout := 10000) -> Dictionary:
		if action == "session_new":
			created += 1
			return {"type": "ack"}
		assert(action == "session_switch")
		switched = params.name
		if replies.has(params.name):
			if not await replies[params.name].completed: return {"type": "error"}
		workspace = params.name
		if not hold_topology: topology_session = params.name
		return {"type": "ack"}

class Client extends Node:
	var host: Node
	var federated := false

class SessionHost extends Fixture.Host:
	var server_chooser := Callable()
	var active_session_id := 1
	var application: Node
	func active_terminal() -> Node: return null

func highlighted(dialog: Window, peer: Peer, session: String) -> bool:
	dialog.view.render_now()
	for line in dialog.view.describe().split("\n"):
		if line.contains('"session-%s-%s"' % [peer.url, session]):
			return line.contains(app.mods.THEME.selected)
	return false

func check_switch_feedback(dialog: Window, peer: Peer) -> void:
	peer.replies = {"$3": Reply.new(), "$4": Reply.new()}
	dialog.view.click("session-%s-$3" % peer.url)
	pump()
	check(highlighted(dialog, peer, "$3") and not highlighted(dialog, peer, "$2"), "Pending row highlights immediately")
	await create_timer(0.22).timeout
	check(not has_text(dialog, "Opening"), "A pending switch shows no status text")
	peer.replies["$3"].completed.emit(true)
	await create_timer(0.25).timeout
	check(not has_text(dialog, "Opening") and highlighted(dialog, peer, "$3"), "A fast switch stays quiet")
	dialog.view.click("session-%s-$4" % peer.url)
	pump()
	peer.hold_topology = true
	peer.replies["$4"].completed.emit(true)
	await create_timer(0.5).timeout
	check(not has_text(dialog, "Opening") and highlighted(dialog, peer, "$4"), "A slow switch keeps only the highlighted row, like herdr")
	peer.topology_session = "$4"
	peer.hold_topology = false
	await settle()
	check(not has_text(dialog, "Opening") and highlighted(dialog, peer, "$4"), "Presenting the destination keeps the row highlighted")
	dialog.view.click("session-%s-$3" % peer.url)
	pump()
	dialog.view.click("session-%s-$2" % peer.url)
	pump()
	peer.replies["$3"].completed.emit(false)
	await settle()
	check(highlighted(dialog, peer, "$2") and not has_text(dialog, "Opening") and not has_text(dialog, "Could not switch"), "Superseded replies leave the latest selection intact")
	dialog.view.click("session-%s-$3" % peer.url)
	pump()
	peer.replies["$3"].completed.emit(false)
	await settle()
	check(has_text(dialog, "Could not switch session") and highlighted(dialog, peer, "$2"), "Failure restores the displayed row and reports the error immediately")

func run() -> void:
	setup()
	var client := Client.new()
	root.add_child(client)
	var session_host := SessionHost.new()
	session_host.application = app
	client.add_child(session_host)
	client.host = session_host
	var peer := Peer.new()
	root.add_child(peer)
	peer.available_sessions = [
		{"id": "$1", "name": "first"}, {"id": "$2", "name": "second"},
		{"id": "$3", "name": "third"}, {"id": "$4", "name": "fourth"}]
	session_host.session_backend.connection = peer
	var manager_opened := [false]
	host.server_chooser = func(): manager_opened[0] = true
	session_host.server_chooser = host.server_chooser
	app.hosts = [session_host]
	app.mods._publish_sessions()
	var sessions_command := preload("res://scenes/session/SessionsDialog.gd")
	var dialog: Window = sessions_command.open(host)
	await settle()
	check(is_instance_valid(dialog._desktop) and dialog._desktop.side == "left" and not dialog.visible, "Sessions docks into the left sidebar by default")
	check_drop_targets(dialog, peer, "Docked")
	var dock = dialog._desktop
	print("First Sessions command: side=", dock.side, " width=", dock.space.widths[dock.side], " folded=", dialog.folded, " owner_focus=", root.has_focus())
	check(sessions_command.open(host) == dialog, "Repeating Sessions reuses the docked panel")
	await settle()
	print("Repeated Sessions command: side=", dock.side, " width=", dock.space.widths[dock.side], " folded=", dialog.folded, " owner_focus=", root.has_focus())
	check(dock.visible and not dialog.folded and root.has_focus(), "Dock stays open in the focused owner")
	dialog.view.click("session-%s-$2" % peer.url)
	pump()
	await settle()
	check(peer.switched == "$2" and dock.visible and root.has_focus(), "Docked selection focuses the workspace")
	dialog.close_requested.emit()
	await settle()
	check(not is_instance_valid(dialog) and root.has_focus(), "Closing docked Sessions keeps the owner focused")
	dialog = sessions_command.open(host)
	await settle()
	# The rest exercises the floating window, as a title double-click leaves it.
	dialog.float_native()
	await settle()
	check(dialog.load_error.is_empty() and dialog.view.last_error().is_empty(), "Sessions mod loads and renders: " + dialog.view.last_error())
	check(dialog._available().encloses(Rect2i(dialog.position, dialog.size)), "Window fits the screen")
	check_drop_targets(dialog, peer, "Floating")
	root.grab_focus()
	check(sessions_command.open(host) == dialog, "Repeating Sessions reuses the floating window")
	await settle()
	check(dialog.has_focus(), "Repeating Sessions focuses its floating window")
	var shown := texts(dialog)
	check("Remote fixture" in shown and "first" in shown and "fourth" in shown and "$2" in shown, "Server header, names and ids are drawn: %s" % [shown])
	check(not dialog.exclusive and not dialog.unresizable, "Non-modal and resizable")
	check("add-server" in dialog.view.hit_keys() and "+ Add server" in shown, "Desktop offers Add server")
	dialog.view.click("add-server")
	pump()
	check(manager_opened[0], "Add server invokes the normal workspace manager")
	dialog.view.click("session-%s-$2" % peer.url)
	pump()
	await settle()
	check(peer.switched == "$2", "Selection uses session_switch on the owning peer")
	check(dialog.visible and root.has_focus(), "Switching focuses the owning workspace and leaves the list open")
	await check_switch_feedback(dialog, peer)
	dialog.view.click("new-%s" % peer.url)
	pump()
	await settle()
	check(peer.created == 1, "The header's + creates a session on that server")
	dialog.view.click("server-%s" % peer.url)
	await settle()
	check(not "first" in texts(dialog) and "Remote fixture" in texts(dialog), "Clicking the header folds its sessions")
	dialog.view.click("server-%s" % peer.url)
	await settle()
	check("first" in texts(dialog), "Clicking again unfolds")
	var saved := {"url": "wss://saved.example", "name": "Saved fixture"}
	var save_error := preload("res://scenes/remote/ClientAuthentication.gd").save_connection(saved)
	await settle()
	check(save_error.is_empty() and has_text(dialog, "Saved fixture"), "Saving a connection immediately refreshes the Sessions mod")
	peer.connected = false
	peer.changed.emit()
	await settle()
	check(("connect-%s" % peer.url) in dialog.view.hit_keys() and "Connect" in texts(dialog) and not "first" in texts(dialog), "Disconnected servers offer Connect instead of stale sessions")
	peer.connected = true
	peer.changed.emit()
	dialog.set_compact(true)
	await settle()
	shown = texts(dialog)
	check("1" in shown and "4" in shown and not "first" in shown and not "add-server" in dialog.view.hit_keys(), "Compact rows show real session IDs and no footer action: %s" % [shown])
	dialog.set_compact(false)
	await settle()
	var rect := Rect2i(dialog.position, dialog.size)
	dialog.set_bottom_inset(260)
	await process_frame
	check(dialog.title_reachable() and dialog.position.y + int(dialog.floating_title_height()) <= dialog._available().end.y, "Keyboard inset keeps the title reachable above the keyboard")
	dialog.set_bottom_inset(0)
	await process_frame
	check(Rect2i(dialog.position, dialog.size) == rect, "Removing the inset restores geometry")
	dialog.grab_focus()
	dialog.close_requested.emit()
	await settle()
	check(not is_instance_valid(dialog) and root.has_focus(), "Closing Sessions returns focus to the owner")
	finish("SESSIONS_DIALOG")
