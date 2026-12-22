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
	var warnings: Array[String] = []
	func native_supported() -> bool: return true
	func _warning(message: String) -> void: warnings.append(message)
	func _start_helper() -> bool: return true
	func _send(message: Dictionary) -> void: sent.append(message)

class FailingService extends Service:
	var fixture := ""
	var completions: Array[Dictionary] = []
	var warnings: Array[String] = []
	func _spawn_helper() -> Dictionary:
		if OS.get_name() == "Windows":
			return OS.execute_with_pipe("powershell.exe", ["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", fixture])
		return OS.execute_with_pipe("/bin/sh", [fixture])
	func _finished(job: Dictionary, response: Dictionary, warn := true) -> void:
		completions.append(response.duplicate())
		super._finished(job, response, warn)
	func _warning(message: String) -> void: warnings.append(message)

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

func test_a_helper_exit_warns_once_and_still_ends_each_notification() -> void:
	var service := _service()
	var terminal := TerminalStub.new()
	for id in ["a", "b", "c"]: service._show(3, terminal, _request(id))
	var icon := OS.get_temp_dir().path_join("graffitty-notification-exit-test.png")
	var file := FileAccess.open(icon, FileAccess.WRITE)
	file.store_buffer(PackedByteArray([1]))
	file.close()
	service.pending[0].icon_path = icon
	service.pending[1].activation = 0
	service._close(service.pending[1])
	var replaced: String = service.pending[2].native_id
	service._show(3, terminal, _request("c"))
	service._helper_exited()
	expect(service.warnings.size() == 1 and service.warnings[0].contains("exit=unknown"), "One helper exit is one warning, not one per notification")
	expect(not FileAccess.file_exists(icon), "Its icon files are still removed")
	expect(terminal.replies == [Service.Protocol.reply("a", "close"), Service.Protocol.reply("b", "", ""), Service.Protocol.reply("b", "close")],
		"Close reports and activations still reach each sender")
	expect(service.pending.size() == 1 and service.pending[0].request.id == "c" and service.pending[0].native_id != replaced,
		"A pending update shows on the next helper")
	terminal.free()
	_free(service)

func test_notification_helper_uses_the_mac_bundle_launcher_only_in_the_installed_app() -> void:
	var launcher := "Contents/MacOS/Graffitty"
	var runtime := "Contents/MacOS/GraffittyRuntime"
	expect(Service._notification_binary("macOS", runtime, launcher, "gft", "") == launcher, "The installed app uses its launcher")
	expect(Service._notification_binary("macOS", runtime, launcher, "custom", "custom") == "custom", "Explicit overrides take priority")
	expect(Service._notification_binary("macOS", "Godot", "Godot", "gft", "") == "gft", "The Godot editor uses the CLI")
	expect(Service._notification_binary("Linux", runtime, launcher, "gft", "") == "gft", "Linux keeps its regular CLI")

## Runs one synthetic helper exiting `code` after a stderr line, with
## `ids` waiting on it, and returns once its exit has been handled.
func _fail_once(service: FailingService, terminal: TerminalStub, code: int, ids: Array) -> void:
	var extension := ".ps1" if OS.get_name() == "Windows" else ".sh"
	service.fixture = cache_directory().path_join("graffitty-notification-repeat-%d-%d%s" % [OS.get_process_id(), code, extension])
	var script := FileAccess.open(service.fixture, FileAccess.WRITE)
	if OS.get_name() == "Windows":
		script.store_string("[Console]::Error.Write('fixture failure'); exit %d\n" % code)
	else:
		script.store_string("printf 'fixture failure\\n' >&2\nexit %d\n" % code)
	script.close()
	for id in ids:
		service.pending.append({"id": 3, "native_id": id, "expires": 0, "terminal": weakref(terminal),
			"request": _request(id), "icon_path": ""})
	expect(service._start_helper(), "Synthetic failing helper starts")
	var deadline := Time.get_ticks_msec() + 10000
	while service.reader != null and service.reader.is_alive() and Time.get_ticks_msec() < deadline:
		OS.delay_msec(10)
	if service.reader != null and service.reader.is_alive(): OS.kill(service.helper.pid)
	service._helper_exited()
	DirAccess.remove_absolute(service.fixture)

func test_a_helper_failing_the_same_way_warns_once_and_a_new_reason_warns_again() -> void:
	var service := FailingService.new()
	var terminal := TerminalStub.new()
	_fail_once(service, terminal, 23, ["repeat-a"])
	_fail_once(service, terminal, 23, ["repeat-b", "repeat-c"])
	_fail_once(service, terminal, 24, ["repeat-d"])
	expect(service.completions.size() == 4, "Every waiting notification still completes with the exit error")
	expect(service.warnings.size() == 2, "The same exit reason warns once; a different one warns again: %s" % [service.warnings])
	expect(service.warnings.size() == 2 and service.warnings[0].contains("exit=23") and service.warnings[1].contains("exit=24"), "Each warning names its own exit status")
	expect(not service.warnings.any(func(w): return w.contains("fixture failure")), "No warning copies raw stderr")
	expect(terminal.replies.size() == 4, "Each waiting sender receives one close report")
	terminal.free()
	service.free()

class StartFailService extends FailingService:
	var start := false
	func native_supported() -> bool: return true
	func _spawn_helper() -> Dictionary: return super._spawn_helper() if start else {}

func _start_warnings(service: StartFailService) -> int:
	return service.warnings.filter(func(w): return w == "Could not start the native notification helper").size()

func test_a_helper_that_cannot_start_warns_once_until_one_starts() -> void:
	var service := StartFailService.new()
	var terminal := TerminalStub.new()
	for id in ["start-a", "start-b"]:
		service._launch(3, terminal, _request(id))
	expect(_start_warnings(service) == 1 and service.pending.is_empty(), "Repeated start failures warn once: %s" % [service.warnings])
	# A helper that does start resets the warning (it then exits on its own).
	service.start = true
	_fail_once(service, terminal, 25, [])
	service.start = false
	service._launch(3, terminal, _request("start-c"))
	expect(_start_warnings(service) == 2, "A failure after a successful start warns again: %s" % [service.warnings])
	terminal.free()
	service.free()

func test_failing_helper_drains_stderr_and_reports_one_bounded_reason() -> void:
	var service := FailingService.new()
	var terminal := TerminalStub.new()
	var extension := ".ps1" if OS.get_name() == "Windows" else ".sh"
	service.fixture = cache_directory().path_join("graffitty-notification-failure-%d%s" % [OS.get_process_id(), extension])
	var script := FileAccess.open(service.fixture, FileAccess.WRITE)
	if OS.get_name() == "Windows":
		script.store_string("[Console]::Error.Write(('x' * 100000) + [Environment]::NewLine + 'fixture failure'); exit 23\n")
	else:
		script.store_string("head -c 100000 /dev/zero | tr '\\0' x >&2\nprintf '\\nfixture failure\\n' >&2\nexit 23\n")
	script.close()
	for id in ["fixture-a", "fixture-b"]:
		service.pending.append({"id": 3, "native_id": id, "expires": 0, "terminal": weakref(terminal),
			"request": _request(id), "icon_path": ""})
	expect(service._start_helper(), "Synthetic failing helper starts")
	var deadline := Time.get_ticks_msec() + 10000
	while service.reader != null and service.reader.is_alive() and Time.get_ticks_msec() < deadline:
		OS.delay_msec(10)
	if service.reader != null and service.reader.is_alive(): OS.kill(service.helper.pid)
	while service.errors_reader != null and service.errors_reader.is_alive() and Time.get_ticks_msec() < deadline:
		OS.delay_msec(10)
	service._errors_lock.lock()
	var kept := service._errors[0].size()
	service._errors_lock.unlock()
	service._helper_exited()
	expect(kept > 0 and kept <= Service.ERROR_TAIL_BYTES and service._errors[0].is_empty(), "Stderr memory stays bounded and is cleared after reporting")
	expect(service.completions.size() == 2 and service.completions.all(func(response): return str(response.get("error", "")).contains("exit=23; reason=unclassified")), "Each pending job completes with a classified exit reason")
	expect(service.warnings.size() == 1 and not service.warnings[0].contains("fixture failure"), "One helper exit emits one warning without raw stderr")
	expect(terminal.replies == [Service.Protocol.reply("fixture-a", "close"), Service.Protocol.reply("fixture-b", "close")], "Each waiting sender receives one close report")
	DirAccess.remove_absolute(service.fixture)
	terminal.free()
	service.free()


## The warning a user sees is translated: the explanation comes from the
## catalog, and the exit detail is a stable diagnostic token, never stderr.
func test_a_helper_exit_warning_is_translated_around_a_stable_token() -> void:
	var service := FailingService.new()
	var terminal := TerminalStub.new()
	TranslationServer.set_locale("ko")
	_fail_once(service, terminal, 23, ["translated-a"])
	TranslationServer.set_locale("en_US")
	var expected := "시스템 알림: %s" % ("기본 알림 도우미가 올바른 응답 없이 종료되었습니다: %s" % "exit=23; reason=unclassified")
	expect(service.warnings == [expected], "The Korean warning wraps the stable exit token: %s" % [service.warnings])
	expect(not service.warnings.any(func(w): return w.contains("fixture failure")), "No warning copies raw stderr")
	DirAccess.remove_absolute(service.fixture)
	terminal.free()
	service.free()
