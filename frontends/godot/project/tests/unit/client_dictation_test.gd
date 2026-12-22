extends "res://tests/unit/test_case.gd"
const Client := preload("res://scenes/input/ClientDictation.gd")

class MemoryStore extends "res://scenes/remote/CredentialStore.gd":
	var keys := {}
	func credential(operation: String, account: String, password := "") -> Dictionary:
		match operation:
			"set": keys[account] = password
			"delete": keys.erase(account)
		return {"password": keys.get(account, "")}

func test_provider_selection_and_separate_credentials() -> void:
	var store := MemoryStore.new()
	assert(Client.save_selection("gemini", "fixture-google", "gemini-3.5-transcribe-live", store))
	assert(Client.save_selection("openai", "fixture-openai", "gpt-live-transcribe", store))
	assert(Client.credential(store) == {"provider":"openai", "model":"gpt-live-transcribe", "password":"fixture-openai"})
	assert(Client.save_selection("gemini", "", "gemini-3.5-transcribe-live", store))
	assert(Client.credential(store).password == "fixture-google")
	assert(Client.save_selection("server", "", "", store))
	assert(Client.credential(store).password == "")
	assert(not Client.save_selection("gemini", "", "gemini-3.5-transcribe-live", store))
	assert(Client.save_selection("openai", "", "gpt-live-transcribe", store))
	assert(not Client.save_selection("openrouter", "router-key", "openai/gpt-transcribe", store))
	assert(not Client.save_selection("openai", "", "gpt-transcribe", store))
	assert(not Client.save_selection("gemini", "", "gemini-2.5-flash", store))
	assert(Client.credential(store).model == "gpt-live-transcribe")
	store.keys.clear()
	assert(Client.credential(store).has("error"))
	assert(Client.save_selection("server", "", "", store))

func test_provider_protocol_and_settings_load() -> void:
	var protocol: RefCounted = ClassDB.instantiate("ClientDictationProtocol")
	assert(protocol.models("openrouter").is_empty())
	assert(protocol.models("gemini") == PackedStringArray(["gemini-transcribe-live-1", "gemini-3.5-transcribe-live"]))
	assert(protocol.models("openai") == PackedStringArray(["gpt-live-transcribe"]))
	assert(not protocol.begin_live("openai", "gpt-transcribe", "fixture").is_empty())
	assert(not protocol.append_live(PackedByteArray([0, 0])).is_empty())
	assert(protocol.poll_live().has("error"))
	protocol.cancel_live()
	var dialog := preload("res://scenes/input/ClientDictationSettings.gd").new()
	dialog._ready()
	assert(dialog.provider.item_count == 2)
	assert(dialog.provider.get_item_text(1) == "OpenAI")
	dialog.key.text = "fixture"
	dialog.provider.select(1)
	dialog.provider.item_selected.emit(1)
	assert(dialog.key.text.is_empty())
	assert(dialog.model.item_count == 1)
	assert(dialog.model.get_item_text(0) == "gpt-live-transcribe")
	dialog.provider.select(0)
	dialog.provider.item_selected.emit(0)
	assert(dialog.model.item_count == 2)
	assert(dialog.model.get_item_text(0) == "gemini-transcribe-live-1")
	assert(dialog.model.get_item_text(1) == "gemini-3.5-transcribe-live")
	dialog.free()

func test_desktop_edit_menu_lists_client_dictation_with_the_input_settings() -> void:
	# Opening the dialog needs a live tree: status_line_smoke.gd covers it.
	var host := preload("res://scenes/TerminalHost.gd").new()
	var labels: Array = host._workspace_menu_entries().map(func(entry): return entry.label)
	host.free()
	var touch := preload("res://scenes/input/InteractionProfile.gd").touch_controls()
	expect(labels.count("Edit::Client-side Dictation…") == (0 if touch else 1),
		"Desktop Edit has Client-side Dictation… once; touch menus omit it: %s" % [labels])
	if not touch:
		var bell := labels.find("Edit::Terminal Bell…")
		var row := labels.find("Edit::Client-side Dictation…")
		expect(bell >= 0 and row > bell and labels.slice(bell + 1, row).all(func(label): return not str(label).begins_with("Edit::")),
			"Client-side Dictation… follows the other Edit settings: %s" % [labels])
