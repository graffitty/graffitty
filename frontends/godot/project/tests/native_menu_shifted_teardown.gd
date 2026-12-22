extends SceneTree

class MenuHost extends "res://scenes/TerminalHost.gd":
	func _ready() -> void:
		pass
	func _exit_tree() -> void:
		pass
	func menu_entry_specs() -> Array[Dictionary]:
		return [
			{"label": "Help::Divider", "action": "Separator"},
			{"label": "Help::Test command", "action": func(_host): pass},
			{"label": "Window::Divider", "action": "Separator"},
			{"label": "Window::Test command", "action": func(_host): pass},
			{"label": "View::Overview", "action": func(_host): pass},
			{"label": "View::Agents Panel", "action": func(_host): pass},
			{"label": "View::Status Line", "action": func(_host): pass},
			{"label": "View::Fit to Pane", "action": func(_host): pass},
			{"label": "Audit owned menu::Divider", "action": "Separator"},
		]
	func menu_entry_state(_entry: Dictionary) -> Dictionary:
		return {"enabled": true, "checked": false}

func _initialize() -> void:
	call_deferred("run")

func run() -> void:
	if not NativeMenu.has_system_menu(NativeMenu.HELP_MENU_ID):
		print("Native Help menu unavailable")
		quit(1)
		return
	var app := preload("res://scenes/TerminalApplication.gd").new()
	var host := MenuHost.new()
	host.application = app
	app.hosts.append(host)
	root.add_child(host)
	var shared := [
		NativeMenu.get_system_menu(NativeMenu.HELP_MENU_ID),
		NativeMenu.get_system_menu(NativeMenu.WINDOW_MENU_ID),
	]
	var counts: Array[int] = []
	for menu: RID in shared:
		counts.append(NativeMenu.get_item_count(menu))
	host._build_menu()
	var owned: RID = host.native_menus.get("Audit owned menu", RID())
	var passed := owned.is_valid() and NativeMenu.get_item_count(owned) == 1
	var view: RID = host.native_menus.get("View", RID())
	# Only two separators surround the panel commands, including Status Line.
	passed = passed and view.is_valid() and NativeMenu.get_item_count(view) == 6
	passed = passed and NativeMenu.get_item_text(view, 2) == host.tr("Agents Panel")
	passed = passed and NativeMenu.get_item_text(view, 3) == host.tr("Status Line")
	var sentinel := "audit.foreign"
	for i in shared.size():
		var menu: RID = shared[i]
		# The shared menu accepts the command and omits the untaggable separator.
		passed = NativeMenu.get_item_count(menu) == counts[i] + 1 and passed
		NativeMenu.add_item(menu, "Foreign command", Callable(), Callable(), sentinel, KEY_NONE, 0)
	host._remove_menu()
	for i in shared.size():
		var menu: RID = shared[i]
		var kept := NativeMenu.find_item_index_with_tag(menu, sentinel)
		passed = kept >= 0 and NativeMenu.get_item_count(menu) == counts[i] + 1 and passed
		if kept >= 0:
			NativeMenu.remove_item(menu, kept)
	passed = not NativeMenu.has_menu(owned) and passed
	print("Native shifted menu teardown passed: ", passed)
	host.free()
	app.free()
	quit(0 if passed else 1)
