extends SceneTree
## The runner sends two AppKit termination requests to this test process.

const Fixture := preload("res://tests/unit/macos_quit_and_recovery_test.gd")

class Application extends "res://scenes/TerminalApplication.gd":
	func _ready() -> void:
		ClassDB.class_call_static(&"NativeWindowFrame", &"watch_macos_lifecycle", get_instance_id())

	func update_frame_limit() -> void:
		pass

	func request_quit() -> void:
		print("REQUEST native quit")
		super.request_quit()

func _initialize() -> void:
	auto_accept_quit = false
	run.call_deferred()

func run() -> void:
	var app := Application.new()
	root.add_child(app)
	if "--empty" in OS.get_cmdline_user_args():
		print("READY native quit")
		return
	var client := Fixture.StubClient.new(false)
	root.add_child(client)
	client.add_child(client.connection)
	var host := Fixture.StubHost.new()
	client.add_child(host)
	host.set_meta("desktop_client", client)
	client.host = host
	app.hosts.append(host)
	print("READY native quit")
	for accept in [false, true]:
		while not is_instance_valid(app._quit_dialog) or not app._quit_dialog.visible:
			await process_frame
		if accept:
			print("CONFIRM native quit")
			app._quit_dialog.get_ok_button().pressed.emit()
		else:
			print("CANCEL native quit")
			app._quit_dialog.get_cancel_button().pressed.emit()
			await process_frame
			if app._quitting or not client.connection.connected:
				printerr("Cancel did not preserve the session")
				quit(1)
				return
			print("CANCELED native quit")
