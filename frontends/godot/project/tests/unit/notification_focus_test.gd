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

class CountingService extends Service:
	var launched: Array[String] = []
	func native_supported() -> bool: return true
	func _launch(id: int, terminal: Control, request: Dictionary) -> void:
		launched.append(request.id)
		pending.append({"id": id, "native_id": request.id, "expires": 0, "terminal": weakref(terminal), "request": request, "icon_path": ""})

func _request(id: String) -> Dictionary:
	return {"id": id, "focus": false, "report": false, "close_report": true}

func test_the_oldest_notification_makes_room_at_the_limit() -> void:
	var service := CountingService.new()
	var terminal := TerminalStub.new()
	for index in Service.LIMIT: service._show(3, terminal, _request("n%d" % index))
	expect(service.pending.size() == Service.LIMIT, "The limit's worth of notifications are open")
	service._show(3, terminal, _request("new"))
	var oldest: Dictionary = service.pending[0]
	expect(oldest.get("closing", false) and service.pending.size() == Service.LIMIT, "The oldest is asked to close; no extra helper starts yet")
	expect("new" not in service.launched, "The new one waits for the slot")
	service._show(3, terminal, _request("newer"))
	expect(service.pending[1].get("closing", false) and not service.pending[2].get("closing", false), "A second arrival takes the next oldest")
	service._show(3, terminal, _request("new"))
	expect(not service.pending[2].get("closing", false), "An update to a waiting notification takes no further slot")
	service._finished(oldest, {"clicked": true})
	service.pending[5].closing = true
	service._show(3, terminal, _request("third"))
	expect(service.pending[5].has("successor") and not service.pending[2].get("closing", false), "A slot already closing is used before an unread one is closed")
	expect(service.launched[-1] == "new" and service.pending.size() == Service.LIMIT, "The new one shows once the slot is free")
	expect(terminal.replies == [Service.Protocol.reply("n0", "close")], "The one that made room reports a close, not a click")
	terminal.free()
	service.free()
