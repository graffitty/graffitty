extends SceneTree
## Requires two independent native displays.

class Application extends "res://scenes/TerminalApplication.gd":
	func _ready() -> void:
		pass

	func update_frame_limit() -> void:
		pass

func _initialize() -> void:
	run.call_deferred()

func run() -> void:
	if DisplayServer.get_screen_count() < 2:
		printerr("Two independent displays required")
		quit(2)
		return
	var app := Application.new()
	root.add_child(app)
	root.gui_embed_subwindows = false
	var target := (root.current_screen + 1) % DisplayServer.get_screen_count()
	var win := Window.new()
	win.hide()
	win.force_native = true
	win.title = "Graffitty display recovery test"
	app.add_child(win)
	var host := Node.new()
	win.add_child(host)
	app.hosts.append(host)
	win.show()
	var usable := DisplayServer.screen_get_usable_rect(target)
	win.current_screen = target
	win.size = Vector2i(480, 320)
	win.position = usable.position + Vector2i(160, 130)
	await create_timer(0.5).timeout
	for mode in [Window.MODE_WINDOWED, Window.MODE_MAXIMIZED, Window.MODE_WINDOWED, Window.MODE_FULLSCREEN, Window.MODE_WINDOWED]:
		win.mode = mode
		await create_timer(1.1).timeout
		var before := Rect2i(win.position, win.size)
		if win.mode != mode or win.current_screen != target or root.current_screen == target:
			printerr("Unexpected setup for mode ", mode, " on screen ", win.current_screen)
			quit(1)
			return
		app._on_display_topology_changed()
		await create_timer(0.25).timeout
		var after := Rect2i(win.position, win.size)
		if win.mode != mode or win.current_screen != target or before != after:
			printerr("Recovery moved or resized mode ", mode, " from ", before, " to ", after)
			quit(1)
			return
		print("PASS secondary screen ", target, " mode ", mode, " geometry ", after)
	app.hosts.clear()
	app.free()
	quit()
