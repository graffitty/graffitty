extends SceneTree
## Writes the command line's rows to `GRAFFITTY_COMMAND_ROWS` as JSON: label,
## untranslated title and whether the row is listed only once typed. The GPUI
## frontend's list test compares its own rows with this output.


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	var wrapper = preload("res://scenes/terminal.tscn").instantiate()
	root.add_child(wrapper)
	while wrapper.host == null:
		await process_frame
	# Compare source labels even when the Mac uses a different language.
	root.get_node("Localization").set_language("en-US", false)
	var model = preload("res://scenes/CommandLineModel.gd").new()
	model.host = wrapper.host
	# Session rows are listed once the server connection is up.
	var commands: Array = []
	for frame in 600:
		commands = model._commands()
		if commands.any(func(row): return row.label == "NewSession"):
			break
		await process_frame
	var rows := []
	for row in commands:
		var parts: PackedStringArray = str(row.entry.label).split("::")
		var title: String = row.title if row.get("alias", false) else parts[-1]
		rows.append({"label": row.label, "title": title, "typed": row.get("alias", false)})
	var file := FileAccess.open(OS.get_environment("GRAFFITTY_COMMAND_ROWS"), FileAccess.WRITE)
	file.store_string(JSON.stringify(rows))
	file.close()
	quit()
