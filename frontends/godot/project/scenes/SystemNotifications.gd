extends Node

const PaneAddress := preload("res://scenes/PaneAddress.gd")
## Application-owned notification lifetimes and OSC 99 replies, scoped by emitter.
const Protocol := preload("res://scenes/NotificationProtocol.gd")
var application: Node
var pending: Array[Dictionary] = []
var protocols: Dictionary = {}
var serial := 0
var focus_bindings: Dictionary = {}
## One helper process shows every notification; a reader thread collects
## each one's outcome, keyed by native_id.
var helper: Dictionary = {}
var reader: Thread
var errors_reader: Thread
var _outcomes: Array[Dictionary] = []
var _outcomes_lock := Mutex.new()
const ERROR_TAIL_BYTES := 4096
var _errors: Array[PackedByteArray] = [PackedByteArray()]
var _errors_lock := Mutex.new()
## Helper exit reasons already warned about. Every notification starts a new
## helper after one exits, so a helper that fails the same way would warn once
## per notification; each distinct reason (exit status and category) warns once.
const WARNED_EXIT_LIMIT := 32
var _warned_exits: Dictionary = {}
## A helper that cannot start warns once until one starts again.
var _start_failure_warned := false

func native_supported() -> bool:
	# The helper is a desktop executable; Android/iOS have no native adapter.
	return OS.get_name() in ["macOS", "Windows", "Linux", "FreeBSD", "NetBSD", "OpenBSD", "BSD"]

func bind_notification(id: int, notification_id: String, event: Dictionary, mode: String) -> Dictionary:
	var targets: Array[String] = []
	var candidates: Array = []
	if mode == "original_sender": candidates.append(event.get("origin", {}).get("source", ""))
	if mode != "this_pane": candidates.append(event.get("source", ""))
	candidates.append(PaneAddress.key(id))
	for candidate in candidates:
		var key := str(candidate)
		if key.begins_with("t") and PaneAddress.id(key) > 0 and key not in targets: targets.append(key)
	if focus_bindings.size() >= 256: focus_bindings.erase(focus_bindings.keys()[0])
	focus_bindings["%d/%s" % [id, notification_id]] = {"targets": targets, "expires": Time.get_ticks_msec() + 30000}
	return {"focus_targets": targets}

func _focus_notification(job: Dictionary) -> void:
	for key in job.request.get("focus_targets", [PaneAddress.key(job.id)]):
		var result: Dictionary = application.agent_api.inspect_terminal(PaneAddress.id(str(key)))
		if not result.has("error"): return

func _owner(terminal: Control) -> Dictionary:
	for host in application.hosts:
		for id in host.sessions:
			if host.sessions[id].term == terminal: return {"id": id, "host": host}
	return {}

func _protocol(id: int) -> RefCounted:
	if not protocols.has(id): protocols[id] = Protocol.new()
	return protocols[id]

func notify(terminal: Control, title: String, body: String) -> void:
	var owner := _owner(terminal)
	if owner.is_empty(): return
	# Use an independent assembler so legacy messages cannot finish an OSC 99 draft.
	var protocol := Protocol.new()
	var draft: Dictionary = {}
	for part in [["title", title if not title.is_empty() else "Graffitty"], ["body", body]]:
		var bytes: PackedByteArray = str(part[1]).left(16384).to_utf8_buffer()
		for offset in range(0, bytes.size(), 1536):
			protocol.receive("p=%s:e=1:d=0;%s" % [part[0], Marshalls.raw_to_base64(bytes.slice(offset, offset + 1536))])
	draft = protocol.receive("d=1;")
	if not draft.is_empty(): _show(owner.id, terminal, draft)

func command(terminal: Control, packet: String) -> void:
	var owner := _owner(terminal)
	if owner.is_empty(): return
	var draft: Dictionary = _protocol(owner.id).receive(packet)
	if draft.is_empty(): return
	match draft.op:
		"?":
			if not native_supported():
				terminal.send_text(Protocol.reply(draft.id, "?", ""))
				return
			var capabilities := "a=focus,report:c=1:o=always,unfocused,invisible:p=title,body,icon,buttons,alive,close,?:s=system,silent,error,warn,warning,info,question:w=1"
			if OS.get_name() != "macOS": capabilities += ":u=0,1,2"
			terminal.send_text(Protocol.reply(draft.id, "?", capabilities))
		"alive":
			var ids: PackedStringArray = []
			for job in pending:
				if job.id == owner.id and not job.request.id.is_empty() and not job.get("closing", false): ids.append(job.request.id)
			terminal.send_text(Protocol.reply(draft.id, "alive", ",".join(ids)))
		"close":
			if draft.id.is_empty(): return
			for job in pending:
				if job.id == owner.id and job.request.id == draft.id:
					job.erase("replacement")
					_close(job)
		"show":
			var host: Node = owner.host
			var focused: bool = host.get_window().has_focus() and host.pane_focus == PaneAddress.key(owner.id)
			var visible: bool = host.get_window().has_focus() and host.get_window().mode != Window.MODE_MINIMIZED and host.workspace_layout.containing(PaneAddress.key(owner.id)) == host.workspace_layout.active
			if (draft.occasion == "unfocused" and focused) or (draft.occasion == "invisible" and visible): return
			_show(owner.id, terminal, draft)

func _close(job: Dictionary) -> void:
	if job.get("closing", false): return
	job.closing = true
	_send({"close": job.native_id})


func activate(native_id: String, button := 0) -> bool:
	for job in pending:
		if job.native_id != native_id or job.get("closing", false): continue
		var terminal: Node = job.terminal.get_ref()
		if terminal == null or _owner(terminal).is_empty(): return false
		if job.expires > 0 and Time.get_ticks_msec() >= job.expires: return false
		if button < 0 or button > job.request.buttons.size(): return false
		job.activation = button
		_close(job)
		return true
	return false


func dismiss(native_id: String) -> bool:
	for job in pending:
		if job.native_id == native_id and not job.get("closing", false):
			_close(job)
			return true
	return false


func _show(id: int, terminal: Control, request: Dictionary) -> void:
	var binding_key := "%d/%s" % [id, request.id]
	if focus_bindings.has(binding_key):
		request["focus_targets"] = focus_bindings[binding_key].targets
		focus_bindings.erase(binding_key)
	if not native_supported():
		if request.get("close_report", false): terminal.send_text(Protocol.reply(request.id, "close"))
		return
	if not request.id.is_empty():
		for job in pending:
			if job.id == id and job.request.id == request.id:
				job["replacement"] = request
				_close(job)
				return
	_launch(id, terminal, request)


## Asks the helper to show one notification.
func _launch(id: int, terminal: Control, request: Dictionary) -> void:
	serial += 1
	var wire := request.duplicate()
	wire["native_id"] = "graffitty-%d-%d" % [OS.get_process_id(), serial]
	var icon_path := ""
	var bytes: PackedByteArray = preload("res://scenes/NotificationIcons.gd").resolve(request.icon_names, request.app_name, request.icon)
	if not bytes.is_empty():
		var suffix := "png" if bytes.slice(0, 8) == PackedByteArray([137,80,78,71,13,10,26,10]) else ("jpg" if bytes.slice(0, 3) == PackedByteArray([255,216,255]) else ("gif" if bytes.slice(0, 3).get_string_from_ascii() == "GIF" else ""))
		if not suffix.is_empty():
			icon_path = application.agent_api.runtime_directory.path_join(wire.native_id + "." + suffix)
			var file := FileAccess.open(icon_path, FileAccess.WRITE)
			if file != null: file.store_buffer(bytes)
	wire.erase("icon")
	wire["icon_path"] = icon_path
	if not _start_helper():
		if not icon_path.is_empty(): DirAccess.remove_absolute(icon_path)
		if not _start_failure_warned: _warning("Could not start the native notification helper")
		_start_failure_warned = true
		return
	pending.append({"id": id, "native_id":wire.native_id, "expires":Time.get_ticks_msec()+int(request.timeout) if int(request.timeout)>0 else 0,
		"terminal": weakref(terminal), "request": request, "icon_path": icon_path})
	_send({"show": wire})

func _start_helper() -> bool:
	if not helper.is_empty(): return true
	helper = _spawn_helper()
	if helper.is_empty(): return false
	_start_failure_warned = false
	_errors[0] = PackedByteArray()
	errors_reader = Thread.new()
	errors_reader.start(_read_errors.bind(helper.stderr, _errors, _errors_lock))
	reader = Thread.new()
	reader.start(_read.bind(helper.stdio, _outcomes, _outcomes_lock))
	return true

func _send(message: Dictionary) -> void:
	if helper.is_empty(): return
	helper.stdio.store_line(JSON.stringify(message))
	helper.stdio.flush()

## On macOS the bundle launcher is gft with the app's notification identity.
## The CLI under Resources has no bundle identity of its own.
static func _notification_binary(platform: String, runtime: String, launcher: String, cli: String, override: String) -> String:
	if platform == "macOS" and override.is_empty() and runtime.get_file() == "GraffittyRuntime" and launcher.get_file() == "Graffitty":
		return launcher
	return cli


func _spawn_helper() -> Dictionary:
	var executables := preload("res://graffitty/executables.gd")
	var binary := _notification_binary(OS.get_name(), OS.get_executable_path(), executables.app(), executables.cli(), OS.get_environment("GRAFFITTY_BIN"))
	return OS.execute_with_pipe(binary, ["--desktop-notification"])

## Collects outcome lines until the helper's output ends. Quitting the app
## kills the helper, which ends its output like any other exit.
static func _read(pipe: FileAccess, outcomes: Array[Dictionary], lock: Mutex) -> void:
	while true:
		var line := pipe.get_line()
		if line.is_empty(): return
		var parsed: Variant = JSON.parse_string(line)
		if not parsed is Dictionary or not parsed.has("native_id"): continue
		lock.lock()
		outcomes.append(parsed)
		lock.unlock()

## Drain stderr independently of stdout so a full error pipe cannot block the
## helper. Retain only the tail and never copy its raw contents into logs.
static func _read_errors(pipe: FileAccess, errors: Array[PackedByteArray], lock: Mutex) -> void:
	while true:
		var chunk := pipe.get_buffer(4096)
		if chunk.is_empty() and pipe.get_error() != OK: return
		if chunk.is_empty():
			OS.delay_msec(2)
			continue
		lock.lock()
		var tail: PackedByteArray = errors[0]
		tail.append_array(chunk)
		if tail.size() > ERROR_TAIL_BYTES: tail = tail.slice(-ERROR_TAIL_BYTES)
		errors[0] = tail
		lock.unlock()

## Classify helper errors without copying stderr into warnings: platform errors
## can include notification titles, bodies, icon paths or other user data.
## Stable diagnostic tokens, the same in GPUI (notifications/system.rs), go
## inside the translated warning: `exit=<status>; reason=<kind>`.
static func _exit_detail(error_tail: PackedByteArray, exit_status: String) -> String:
	var error := error_tail.get_string_from_utf8().to_lower()
	var kind := "no-stderr"
	if not error.is_empty():
		kind = "permission-denied" if error.contains("permission denied") or error.contains("access is denied") else \
			"missing-library" if error.contains("library not loaded") or error.contains("shared libraries") or error.contains("dll was not found") else \
			"executable-unavailable" if error.contains("command not found") or error.contains("not recognized as an internal or external command") else \
			"invalid-input" if error.contains("invalid json") or error.contains("parse error") else "unclassified"
	return "exit=%s; reason=%s" % [exit_status, kind]

func _process(_dt: float) -> void:
	for key in focus_bindings.keys():
		if focus_bindings[key].expires < Time.get_ticks_msec(): focus_bindings.erase(key)
	var exited := reader != null and not reader.is_alive()
	_outcomes_lock.lock()
	var outcomes := _outcomes.duplicate()
	_outcomes.clear()
	_outcomes_lock.unlock()
	_receive(outcomes)
	if exited: _helper_exited()
	for id in protocols.keys():
		if application.host_for_workspace(id) == null:
			protocols.erase(id)
			for job in pending:
				if job.id == id: _close(job)

## Ends each notification the helper reported on.
func _receive(outcomes: Array) -> void:
	for outcome in outcomes:
		for job in pending:
			if job.native_id != outcome.native_id: continue
			var response: Dictionary = outcome.duplicate()
			response.erase("native_id")
			if not job.icon_path.is_empty(): DirAccess.remove_absolute(job.icon_path)
			_finished(job, response)
			break

## A helper that exits answers nothing more; its notifications end with an
## error and the next one starts a new helper.
func _helper_exited() -> void:
	if reader != null: reader.wait_to_finish()
	reader = null
	var detail := "exit=unknown; reason=no-stderr"
	if not helper.is_empty():
		var running := OS.is_process_running(helper.pid)
		var status := "running" if running else str(OS.get_process_exit_code(helper.pid))
		if running: OS.kill(helper.pid)
		if errors_reader != null: errors_reader.wait_to_finish()
		_errors_lock.lock()
		detail = _exit_detail(_errors[0], status)
		_errors[0] = PackedByteArray()
		_errors_lock.unlock()
	errors_reader = null
	helper = {}
	# Every pending notification still ends with this error and its close
	# report; only the warning is shown once per helper exit and per reason.
	var warn := not _warned_exits.has(detail)
	for job in pending.duplicate():
		if not job.icon_path.is_empty(): DirAccess.remove_absolute(job.icon_path)
		_finished(job, {"error": tr("Native notification helper exited without a valid response: %s") % detail}, warn)
		if warn and not job.has("replacement"):
			warn = false
			if _warned_exits.size() >= WARNED_EXIT_LIMIT: _warned_exits.erase(_warned_exits.keys()[0])
			_warned_exits[detail] = true

## Reports how a notification ended, or shows the update that replaced it.
func _finished(job: Dictionary, response: Dictionary, warn := true) -> void:
	if job.has("activation"): response = {"clicked":true,"button":job.activation}
	pending.erase(job)
	var terminal: Control = job.terminal.get_ref()
	if job.has("replacement"):
		if terminal != null: _show(job.id, terminal, job.replacement)
	else:
		if warn and response.has("error"): _warning(tr("System notification: %s") % str(response.error))
		var request: Dictionary = job.request
		if terminal != null:
			if response.get("clicked", false) and (not job.get("closing", false) or job.has("activation")):
				if request.focus: _focus_notification(job)
				if request.report:
					var button: int = response.get("button", 0)
					terminal.send_text(Protocol.reply(request.id, "", str(button) if button > 0 else ""))
			if request.close_report: terminal.send_text(Protocol.reply(request.id, "close"))

func _warning(message: String) -> void:
	push_warning(message)


func _exit_tree() -> void:
	if not helper.is_empty() and OS.is_process_running(helper.pid): OS.kill(helper.pid)
	if reader != null: reader.wait_to_finish()
	if errors_reader != null: errors_reader.wait_to_finish()
	for job in pending:
		if not job.icon_path.is_empty(): DirAccess.remove_absolute(job.icon_path)
	pending.clear()
