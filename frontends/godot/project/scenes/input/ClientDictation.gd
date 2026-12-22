extends Node
## Device-local provider. No host RPC or credentials fallback on failure.
signal changed(text: String)
signal finished
signal failed(message: String)
const Store := preload("res://scenes/remote/CredentialStore.gd")
const PROVIDERS := ["gemini", "openai"]
var protocol: RefCounted = ClassDB.instantiate("ClientDictationProtocol")
var transcript := ""
var active := false
var stopping := false
var next_poll := 0

static func preference_path() -> String:
	return preload("res://graffitty/paths.gd").stdpath("config").path_join("client-dictation.conf")

static func selected_provider() -> String:
	var config := ConfigFile.new()
	var err := config.load(preference_path())
	if err == ERR_FILE_NOT_FOUND: return "server"
	if err != OK: return ""
	return str(config.get_value("dictation", "provider", ""))

static func selected_model(selected: String) -> String:
	var config := ConfigFile.new()
	var options: PackedStringArray = ClassDB.instantiate("ClientDictationProtocol").models(selected)
	if options.is_empty(): return ""
	if config.load(preference_path()) == OK:
		var saved := str(config.get_value("models", selected, ""))
		if saved in options: return saved
	return options[0]

static func credential(store: Store = Store.new()) -> Dictionary:
	var selected := selected_provider()
	if selected == "server": return {"password": ""}
	if selected not in PROVIDERS: return {"error": "Invalid provider"}
	var result := store.credential("get", "client-dictation-" + selected)
	if str(result.get("password", "")).is_empty(): return {"error": "Missing key"}
	return {"provider": selected, "model": selected_model(selected), "password": result.password}

static func save_selection(selected: String, value: String, selected_id: String, store: Store = Store.new()) -> bool:
	if selected == "server":
		var previous := selected_provider()
		if previous in PROVIDERS and store.credential("delete", "client-dictation-" + previous).has("error"):
			return false
	elif selected in PROVIDERS:
		if selected_id not in ClassDB.instantiate("ClientDictationProtocol").models(selected): return false
		var account := "client-dictation-" + selected
		if value.is_empty():
			if str(store.credential("get", account).get("password", "")).is_empty(): return false
		elif store.credential("set", account, value).has("error"):
			return false
	else:
		return false
	var config := ConfigFile.new()
	config.load(preference_path())
	if selected in PROVIDERS: config.set_value("models", selected, selected_id)
	config.set_value("dictation", "provider", selected)
	var path := preference_path()
	DirAccess.make_dir_recursive_absolute(path.get_base_dir())
	return config.save(path + ".tmp") == OK and DirAccess.rename_absolute(path + ".tmp", path) == OK

func start(config: Dictionary) -> void:
	var provider := str(config.get("provider", ""))
	var key := str(config.get("password", ""))
	if config.has("error") or provider not in PROVIDERS or key.is_empty():
		failed.emit(tr("Check the API key saved on this device."))
		return
	active = true
	_check(protocol.begin_live(provider, str(config.get("model", "")), key))

func _check(message: String) -> void:
	if message.is_empty(): return
	cancel()
	failed.emit(tr(message))

func accept(pcm: PackedByteArray) -> void:
	if active and not stopping: _check(protocol.append_live(pcm))

func stop() -> void:
	if not active or stopping: return
	stopping = true
	_check(protocol.finish_live())

func _process(_delta: float) -> void:
	if not active or Time.get_ticks_msec() < next_poll: return
	next_poll = Time.get_ticks_msec() + 50
	var result: Dictionary = protocol.poll_live()
	if result.has("error"):
		_check(result.error)
		return
	if transcript != result.text:
		transcript = result.text
		changed.emit(transcript)
	if active and result.done:
		cancel()
		finished.emit()

func cancel() -> void:
	if not active: return
	active = false
	protocol.cancel_live()

func _exit_tree() -> void:
	cancel()
