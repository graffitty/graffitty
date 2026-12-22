extends AcceptDialog
const Provider := preload("res://scenes/input/ClientDictation.gd")
var provider := OptionButton.new()
var model := OptionButton.new()
var key: LineEdit = preload("res://scenes/SecretInput.gd").new()
var message := Label.new()
## Why the dialog opened by itself, shown above the provider.
var reason := ""

func _ready() -> void:
	title = tr("Client-side dictation")
	min_size = Vector2i(540, 320)
	var column := VBoxContainer.new()
	add_child(column)
	if not reason.is_empty():
		var why := Label.new()
		why.text = tr(reason)
		why.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
		# Without a width, a wrapped label asks for one character per row
		# before its first layout, and the dialog opens that tall.
		why.custom_minimum_size.x = 500
		column.add_child(why)
	provider.add_item(tr("Gemini"))
	provider.add_item(tr("OpenAI"))
	var selected := Provider.PROVIDERS.find(Provider.selected_provider())
	provider.select(maxi(0, selected))
	provider.item_selected.connect(func(_index: int):
		_refresh_models()
		key.clear()
		message.text = "")
	column.add_child(provider)
	var caption := Label.new()
	caption.text = tr("Model")
	column.add_child(caption)
	model.fit_to_longest_item = false
	model.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	column.add_child(model)
	_refresh_models()
	key.placeholder_text = tr("API key")
	column.add_child(key)
	column.add_child(message)
	get_ok_button().text = tr("Save")
	add_cancel_button(tr("Cancel"))
	add_button(tr("Use server"), true, "server")
	dialog_hide_on_ok = false
	confirmed.connect(func():
		_save(Provider.PROVIDERS[provider.selected], key.text.strip_edges()))
	custom_action.connect(func(action: StringName):
		if action == &"server": _save("server", ""))
	visibility_changed.connect(func():
		if not visible: key.clear())

func _refresh_models() -> void:
	model.clear()
	var selected: String = Provider.PROVIDERS[provider.selected]
	var options: PackedStringArray = ClassDB.instantiate("ClientDictationProtocol").models(selected)
	for id in options: model.add_item(id)
	model.select(options.find(Provider.selected_model(selected)))

func _save(selected: String, value: String) -> void:
	if Provider.save_selection(selected, value, model.get_item_text(model.selected) if selected != "server" else ""):
		key.clear()
		hide()
	else:
		message.text = tr("Cannot save client dictation key")
