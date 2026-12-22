extends SceneTree

class PreviewClient extends Node:
	var host: Node
	var connection: Node

class ReadyPeer extends Node:
	var workspace := "$1"
	func session_view_ready(_workspace: String) -> bool: return true

class ParkedView extends "res://scenes/remote/DesktopPresentation.gd":
	var restored_in: Window
	func restore(target: Window, _refresh := true) -> bool:
		restored_in = target
		parked = false
		return true

func _initialize() -> void:
	run.call_deferred()

func run() -> void:
	var case := preload("res://tests/unit/test_case.gd").new()
	var errors := preload("res://tests/run.gd").ErrorCapture.new()
	OS.add_logger(errors)
	var app := preload("res://scenes/TerminalApplication.gd").new()
	var window := Window.new()
	window.visible = false
	root.add_child(window)
	var standalone := Node.new()
	window.add_child(standalone)
	var strip := Control.new()
	standalone.add_child(strip)
	case.expect(standalone.get_window() == window, "Drag originates in the fixture window")
	app.hosts.append(standalone)
	app.drag = {"source": standalone, "strip": strip, "kind": "tab", "touch_finger": 0}
	app._drag_input(InputEventKey.new(), window)
	case.expect(app.desktop_presentations.is_empty(), "Handling a drag does not register its standalone window")
	var client := PreviewClient.new()
	window.add_child(client)
	client.host = Node.new()
	client.add_child(client.host)
	var session_drag := preload("res://scenes/session/SessionPanelDrag.gd")
	session_drag.reveal(app, window, client)
	case.expect(app.desktop_presentations.size() == 1 and app.desktop_presentations[0].client == client,
		"Revealing the preview registers only the desktop client")
	case.expect(app.session_hosts() == [standalone, client.host], "Both session hosts remain enumerable")
	# Exercise the application's restore routing independently of parking a real transport.
	var saved := ParkedView.new()
	saved.client = client
	saved.window = window
	saved.parked = true
	app.desktop_presentations.assign([saved])
	client.connection = ReadyPeer.new()
	client.add_child(client.connection)
	app.present_desktop_client(client, false)
	case.expect(saved.restored_in == window and app.desktop_presentations == [saved],
		"Restoring a client skips standalone siblings and selects the original window")
	app.drag.clear()
	app.free()
	window.free()
	case.failures.append_array(errors.take())
	for failure in case.failures: print("FAIL ", failure)
	print("STANDALONE_DRAG failures=", case.failures.size())
	quit(0 if case.failures.is_empty() else 1)
