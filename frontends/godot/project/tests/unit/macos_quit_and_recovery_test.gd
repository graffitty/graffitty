extends "res://tests/unit/test_case.gd"
## Regression tests for macOS Quit routing, recoverable close dialogs,
## safe native menu retirement, and display-topology recovery.

const AppScript := preload("res://scenes/TerminalApplication.gd")
const DialogLayout := preload("res://scenes/DialogActionLayout.gd")
const WindowScale := preload("res://scenes/WindowScale.gd")
const MacDialogTitle := preload("res://scenes/MacDialogTitle.gd")
const MonitorSubtabs := preload("res://scenes/MonitorSubtabs.gd")


class StubConnection extends Node:
	var connected := true
	var url := "shared://local"
	var disconnected_count := 0

	func disconnect_remote() -> void:
		disconnected_count += 1
		connected = false


class StubClient extends Node:
	var connection: StubConnection
	var federated := false
	var settings := {"shared_local": true}
	var saved_views := 0
	var allow_kill_server := true
	var host: Node = null

	func _init(local_server := true) -> void:
		allow_kill_server = local_server
		connection = StubConnection.new()
		connection.url = "shared://local" if local_server else "wss://remote.example"
		settings = {"shared_local": local_server}

	func _can_close_local_server() -> bool:
		return allow_kill_server and connection.connected and connection.url == "shared://local"

	func _save_view() -> void:
		saved_views += 1

	func close_ssh_tunnel() -> void:
		pass


class StubBackend extends RefCounted:
	var is_remote := true


class StubHost extends Node:
	var session_backend := StubBackend.new()
	var close_dialog: AcceptDialog = null
	var chromiums := {}
	var sessions := {}
	var owned_menus: Array[RID] = []
	var native_menu_items: Array[Dictionary] = []

	func session_has_running_process(_id: int) -> bool:
		return false

	func get_tabs() -> Array:
		return []


func test_application_quit_supersedes_open_close_dialog_and_reuses_quit_dialog() -> void:
	var root: Window = Engine.get_main_loop().root
	var app: Node = AppScript.new()
	root.add_child(app)

	var client_a := StubClient.new(true)
	var client_b := StubClient.new(false)
	var host_a := StubHost.new()
	var host_b := StubHost.new()
	host_a.set_meta("desktop_client", client_a)
	host_b.set_meta("desktop_client", client_b)
	client_a.host = host_a
	client_b.host = host_b
	root.add_child(client_a)
	root.add_child(client_b)
	root.add_child(host_a)
	root.add_child(host_b)
	app.hosts.append(host_a)
	app.hosts.append(host_b)

	# Parked presentation should also have its view saved on Quit.
	var parked_client := StubClient.new(false)
	root.add_child(parked_client)
	var parked_view: RefCounted = app.desktop_presentation(parked_client)
	parked_view.parked = true

	# Pre-open a per-window close dialog on host_a (simulating an exclusive dialog).
	var existing := ConfirmationDialog.new()
	root.add_child(existing)
	host_a.close_dialog = existing

	app.request_quit()
	expect(host_a.close_dialog == null, "Quit should supersede an open per-window close dialog")
	expect(is_instance_valid(app._quit_dialog), "Quit should open one application-owned confirmation dialog")
	expect(app._quit_dialog.title == "Quit Graffitty?", "Quit dialog title mismatch: %s" % app._quit_dialog.title)
	expect(app._quit_dialog.ok_button_text == "Detach and Quit", "Quit OK button mismatch: %s" % app._quit_dialog.ok_button_text)
	expect(client_a.saved_views == 1 and client_b.saved_views == 1 and parked_client.saved_views == 1,
		"Quit should save views across all active and parked presentations")

	# Repeat Quit while dialog is open must recover/reuse the same dialog, not spawn a second one.
	var first_dialog: ConfirmationDialog = app._quit_dialog
	app.request_quit()
	expect(app._quit_dialog == first_dialog, "Repeat Quit must reuse the existing Quit dialog")

	# Verify _quitting blocks survivor-promotion helpers.
	app._quitting = true
	expect(app.is_native_quit_dispatching(), "is_native_quit_dispatching should be true while quitting")
	app.retire_empty_host(host_a, true)
	expect(host_a in app.hosts, "retire_empty_host must be a no-op during committed Quit")

	if is_instance_valid(first_dialog):
		first_dialog.exclusive = false
		first_dialog.free()
	if is_instance_valid(existing):
		existing.exclusive = false
		existing.free()
	for node in [host_a, host_b, client_a, client_b, parked_client, app]:
		if is_instance_valid(node): node.free()


func test_application_quit_remote_only_omits_kill_server() -> void:
	var root: Window = Engine.get_main_loop().root
	var app: Node = AppScript.new()
	root.add_child(app)

	var remote_client := StubClient.new(false)
	var host := StubHost.new()
	host.set_meta("desktop_client", remote_client)
	remote_client.host = host
	root.add_child(remote_client)
	root.add_child(host)
	app.hosts.append(host)

	app.request_quit()
	expect(is_instance_valid(app._quit_dialog), "Remote-only Quit should open a confirmation dialog")
	expect(app._quit_dialog.ok_button_text == "Detach and Quit", "Remote-only Quit should offer Detach and Quit")
	var found_kill := false
	for btn in app._quit_dialog.find_children("*", "Button", true, false):
		if btn.text == "Kill Server":
			found_kill = true
	expect(not found_kill, "Remote-only Quit must not offer Kill Server")

	app._quit_dialog.exclusive = false
	app._quit_dialog.free()
	for node in [host, remote_client, app]:
		if is_instance_valid(node): node.free()


func test_kill_confirmation_reopens_quit_when_local_disconnects_before_deferred_commit() -> void:
	var root: Window = Engine.get_main_loop().root
	var app: Node = AppScript.new()
	root.add_child(app)
	var local := StubClient.new(true)
	var remote := StubClient.new(false)
	for client in [local, remote]:
		client.add_child(client.connection)
		root.add_child(client)
		var host := StubHost.new()
		client.add_child(host)
		client.host = host
		host.set_meta("desktop_client", client)
		app.hosts.append(host)
	app.request_quit()
	var prompt: ConfirmationDialog = app._quit_dialog
	expect(prompt.dialog_text.contains("Kill Server"), "The connected local owner offers the explicit Kill action")
	prompt.hide()
	# The headless unit runner may create the window before its first visibility signal.
	app._quit_dialog_hidden(prompt)
	local.connection.connected = false
	app._commit_quit(true, local)
	var refreshed: ConfirmationDialog = app._quit_dialog
	expect(is_instance_valid(refreshed) and refreshed != prompt and refreshed.ok_button_text == "Detach and Quit"
		and not refreshed.dialog_text.contains("Kill Server"), "Quit presents the remaining remote session after the local owner disappears")
	expect(not app._quitting and not app._closing and remote.connection.connected, "The remote session stays available for the user's choice")
	if is_instance_valid(refreshed) and refreshed != prompt: refreshed.free()
	if is_instance_valid(prompt): prompt.free()
	app.free()
	local.free()
	remote.free()

func test_window_scale_native_owner_and_dialog_recovery_handle_root_and_offscreen() -> void:
	var root: Window = Engine.get_main_loop().root
	expect(WindowScale.native_owner(root) == root, "WindowScale.native_owner(root) must return root safely")

	var dialog := ConfirmationDialog.new()
	root.add_child(dialog)
	MacDialogTitle.cancel_drag(dialog)
	expect(DialogLayout.recover_dialog(dialog), "recover_dialog should return true for a live dialog")
	expect(dialog.visible, "recover_dialog should ensure the dialog is visible")
	dialog.exclusive = false
	dialog.free()


func test_display_topology_detects_same_count_replacement_and_bumps_generation() -> void:
	var root: Window = Engine.get_main_loop().root
	var app: Node = AppScript.new()
	root.add_child(app)

	var gen_before: int = app._display_topology_generation
	app._on_display_topology_changed()
	expect(app._display_topology_generation == gen_before + 1, "Display topology change should increment generation")

	var subtabs := MonitorSubtabs.new()
	subtabs.app = app
	subtabs._topology_generation = app._display_topology_generation
	# Simulate a same-count screen replacement with different geometry.
	subtabs._topology = [[Vector2i(9999, 9999), Vector2i(1920, 1080), Rect2i(9999, 9999, 1920, 1080), 2.0]]
	subtabs.starting = true
	subtabs.transferring = true
	expect(subtabs._topology_changed(), "MonitorSubtabs must detect topology replacement even while starting/transferring")

	# Also verify generation bump triggers detection even when snapshots match.
	subtabs._topology = app.current_display_topology()
	app._on_display_topology_changed()
	expect(subtabs._topology_changed(), "MonitorSubtabs must detect app topology generation bumps")

	subtabs.free()
	app.queue_free()


func test_native_menu_retirement_and_open_check_are_safe() -> void:
	var root: Window = Engine.get_main_loop().root
	var app: Node = AppScript.new()
	root.add_child(app)

	expect(not app.any_native_menu_open(), "No native menu should be open in headless test")
	var items: Array[Dictionary] = [{"menu": RID(), "tag": "retired-test-item"}]
	var owned: Array[RID] = [RID()]
	app.retire_native_menu(items, owned)
	expect(app._pending_native_menu_removals.is_empty(), "Invalid/closed retired menu entries should flush cleanly")

	app.queue_free()
