extends "res://tests/unit/test_case.gd"
const Service := preload("res://scenes/SystemNotifications.gd")
class API extends Node:
	var available: Array[int] = [1, 2, 3]
	var visited: Array[int] = []
	func inspect_terminal(id: int) -> Dictionary:
		visited.append(id)
		return {"result":{}} if id in available else {"error":"closed"}
class App extends Node:
	var agent_api: Node

class UnsupportedService extends Service:
	var spawned := false
	func native_supported() -> bool: return false
	func _spawn_helper() -> Dictionary:
		spawned = true
		return {}
class TerminalStub extends Control:
	var replies: Array[String] = []
	func send_text(text: String) -> void: replies.append(text)

func test_unsupported_platform_does_not_spawn_desktop_helper() -> void:
	var service := UnsupportedService.new()
	var terminal := TerminalStub.new()
	service.bind_notification(3, "done", {}, "this_pane")
	service._show(3, terminal, {"id":"done", "close_report":true})
	expect(not service.spawned and service.pending.is_empty(), "Unsupported native notifications start no desktop process")
	expect(service.focus_bindings.is_empty(), "Unsupported notifications release their focus bindings")
	expect(terminal.replies == [Service.Protocol.reply("done", "close")], "Close reporting does not leave the sender waiting")
	terminal.free()
	service.free()

func test_original_sender_and_closed_pane_fallbacks() -> void:
	var service := Service.new()
	var app := App.new()
	var api := API.new()
	app.agent_api = api
	service.application = app
	var event := {"source":"t2", "origin":{"source":"t1"}, "payload":{"pane_uid":999}}
	var targets: Array = service.bind_notification(3, "event", event, "original_sender").focus_targets
	expect(targets == ["t1", "t2", "t3"], "Stored origin precedes relay and receiver; payload UID cannot override provenance")
	var job := {"id":3, "request":{"focus_targets":targets}}
	for expected in [1, 2, 3]:
		api.visited.clear()
		service._focus_notification(job)
		expect(api.visited[-1] == expected, "Closed sources fall back to the next available pane")
		api.available.erase(expected)
	expect(service.bind_notification(3, "previous", event, "previous_sender").focus_targets == ["t2", "t3"], "Previous sender skips origin")
	expect(service.bind_notification(3, "self", event, "this_pane").focus_targets == ["t3"], "Receiver remains selectable")
	expect(service.bind_notification(3, "missing", {}, "original_sender").focus_targets == ["t3"], "Missing provenance falls back to receiver")
	service.free()
	api.free()
	app.free()

class SharedService extends Service:
	var sent: Array[Dictionary] = []
	func native_supported() -> bool: return true
	func _start_helper() -> bool: return true
	func _send(message: Dictionary) -> void: sent.append(message)

func _request(id: String) -> Dictionary:
	return {"id": id, "focus": false, "report": true, "close_report": true, "buttons": [], "timeout": 0,
		"icon_names": [], "app_name": "", "icon": PackedByteArray()}

func _service() -> SharedService:
	var service := SharedService.new()
	var app := App.new()
	app.agent_api = API.new()
	app.agent_api.set("runtime_directory", OS.get_temp_dir())
	service.application = app
	return service

func _free(service: SharedService) -> void:
	service.application.agent_api.free()
	service.application.free()
	service.free()

func test_one_helper_shows_every_notification_and_reports_each_by_id() -> void:
	var service := _service()
	var terminal := TerminalStub.new()
	for index in 40: service._show(3, terminal, _request("n%d" % index))
	expect(service.pending.size() == 40 and service.sent.size() == 40, "Every notification shows at once, with no slot limit")
	expect(service.sent.all(func(m): return m.has("show")), "Each one is a show request to the shared helper")
	var second: Dictionary = service.pending[1]
	service._receive([{"native_id": second.native_id, "clicked": true, "button": 0}])
	expect(service.pending.size() == 39 and second not in service.pending, "An outcome ends only its own notification")
	expect(terminal.replies == [Service.Protocol.reply("n1", "", ""), Service.Protocol.reply("n1", "close")], "The click reaches the sender that asked for it")
	service._receive([{"native_id": "unknown", "clicked": true}])
	expect(service.pending.size() == 39, "An outcome for a finished notification is ignored")
	terminal.free()
	_free(service)

func test_closing_and_updating_send_close_by_id() -> void:
	var service := _service()
	var terminal := TerminalStub.new()
	service._show(3, terminal, _request("a"))
	var first: Dictionary = service.pending[0]
	service._show(3, terminal, _request("a"))
	expect(service.sent[-1] == {"close": first.native_id}, "An update closes the shown one by its id")
	expect(service.pending.size() == 1, "The update waits for the close")
	service._receive([{"native_id": first.native_id, "clicked": false}])
	expect(service.pending.size() == 1 and service.pending[0].native_id != first.native_id, "The update then shows as its own notification")
	expect(terminal.replies.is_empty(), "A replaced notification reports nothing")
	terminal.free()
	_free(service)

func test_a_helper_that_exits_ends_its_notifications() -> void:
	var service := _service()
	var terminal := TerminalStub.new()
	service._show(3, terminal, _request("a"))
	service._show(3, terminal, _request("b"))
	service._helper_exited()
	expect(service.pending.is_empty() and service.helper.is_empty(), "Nothing waits on a helper that is gone")
	expect(terminal.replies == [Service.Protocol.reply("a", "close"), Service.Protocol.reply("b", "close")], "Each sender hears its notification closed")
	terminal.free()
	_free(service)
