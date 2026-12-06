extends Node
## OpenSSH runs under the desktop CLI. Only this pipe receives its login prompts.
signal prepared(settings: Dictionary, exit_code: int)
signal progress(message: String)
signal diagnostic(line: String)
signal ended
signal prompt_changed
var prompt := ""
var _prompt_id := ""
var _process_info := {}
var _packets := PackedByteArray()
var _stderr_line := PackedByteArray()
var _ready_sent := false

func start(args: PackedStringArray) -> void:
	process_mode = PROCESS_MODE_ALWAYS
	_process_info = OS.execute_with_pipe(preload("res://graffitty/executables.gd").cli(), args, false)
	if _process_info.is_empty(): _finish.call_deferred(-1)

func _process(_delta: float) -> void:
	if _process_info.is_empty(): return
	var alive := OS.is_process_running(_process_info.pid)
	var chunk: PackedByteArray = _process_info.stderr.get_buffer(8192)
	if not chunk.is_empty():
		_stderr_line.append_array(chunk)
		var end := _stderr_line.find(10)
		while end >= 0:
			diagnostic.emit(_stderr_line.slice(0, end).get_string_from_utf8().trim_suffix("\r"))
			_stderr_line = _stderr_line.slice(end + 1)
			end = _stderr_line.find(10)
		if _stderr_line.size() > 32768: _stderr_line = _stderr_line.slice(-32768)
	var data: PackedByteArray = _process_info.stdio.get_buffer(8192)
	_packets.append_array(data)
	var newline := _packets.find(10)
	while newline >= 0:
		var parser := JSON.new()
		var valid := parser.parse(_packets.slice(0, newline).get_string_from_utf8()) == OK
		var packet: Variant = parser.data if valid else null
		_packets = _packets.slice(newline + 1)
		if not packet is Dictionary:
			_finish(-1)
			return
		if packet.has("status"):
			progress.emit(str(packet.status))
		elif packet.has("prompt") and packet.has("id"):
			prompt = str(packet.prompt)
			_prompt_id = str(packet.id)
			prompt_changed.emit()
		elif not _ready_sent and packet.get("connections") is Array and packet.connections.size() == 1 and packet.connections[0] is Dictionary:
			_ready_sent = true
			prepared.emit(packet.connections[0], 0)
		else:
			_finish(-1)
			return
		newline = _packets.find(10)
	if _packets.size() > 65536:
		_finish(-1)
	elif not alive and chunk.is_empty() and data.is_empty() and not _process_info.is_empty():
		_finish(OS.get_process_exit_code(_process_info.pid))

func answer(value: String) -> void:
	if _process_info.is_empty() or _prompt_id.is_empty(): return
	_process_info.stdio.store_line(JSON.stringify({"id": _prompt_id, "answer": value}))
	prompt = ""
	_prompt_id = ""
	prompt_changed.emit()

func cancel() -> void:
	_finish(-2)

func _finish(code: int) -> void:
	if not _stderr_line.is_empty():
		diagnostic.emit(_stderr_line.get_string_from_utf8())
		_stderr_line.clear()
	close()
	if _ready_sent:
		ended.emit()
	else:
		_ready_sent = true
		prepared.emit({}, code)

func close() -> void:
	set_process(false)
	for key in ["stdio", "stderr"]:
		if _process_info.has(key): _process_info[key].close()
	_process_info.clear()
	if not _prompt_id.is_empty():
		prompt = ""
		_prompt_id = ""
		prompt_changed.emit()

func _notification(what: int) -> void:
	if what == NOTIFICATION_PREDELETE: close()
