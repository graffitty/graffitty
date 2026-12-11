extends SceneTree

const Authentication := preload("res://scenes/remote/ClientAuthentication.gd")
const URL := "ssh://fixture"

func _initialize() -> void:
	run.call_deferred()

func run() -> void:
	var local: Node = load("res://scenes/terminal.tscn").instantiate()
	root.add_child(local)
	var deadline := Time.get_ticks_msec() + 55000
	while not is_instance_valid(local.host) or not local.connection.connected:
		if Time.get_ticks_msec() >= deadline:
			printerr("Local workspace did not open"); quit(1); return
		await process_frame
	var error := Authentication.save_connection({"url": URL, "name": "Development server"})
	if not error.is_empty():
		printerr(error); quit(1); return
	var app := root.get_node("TerminalApplication")
	var manager: Window = app.servers_window(local)
	var prompted := OS.get_environment("GFT_TEST_REQUIRE_PASSWORD") == "yes"
	var opened := []
	manager.visibility_changed.connect(func():
		if manager.visible: opened.append(true))
	app.mods.run(local.host, "ConnectServer", {"server": URL})
	var answered := false
	var progress_shown := false
	while Time.get_ticks_msec() < deadline:
		# The Sessions panel shows the start-up progress in place of Connect.
		for group in app.mods.get_meta(&"session_groups", []):
			if group.id == URL and not str(group.get("progress", "")).is_empty(): progress_shown = true
		if manager.visible and not answered:
			if not prompted or not manager._ssh_prompts.has(URL):
				printerr("Servers opened without an SSH challenge"); quit(1); return
			var field: LineEdit = manager._ssh_prompts[URL].get_node("Controls/Answer")
			if not field.is_visible_in_tree() or not field.has_focus() or not field.secret:
				printerr("SSH password field did not receive focus"); quit(1); return
			manager.hide()
			app.mods.run(local.host, "ConnectServer", {"server": URL})
			if not manager.visible or not field.has_focus():
				printerr("Connect did not reopen the pending password field"); quit(1); return
			manager.push_text_input("fixture-password")
			var enter := InputEventKey.new()
			enter.keycode = KEY_ENTER
			enter.pressed = true
			manager.push_input(enter, true)
			answered = true
		if manager.client != local and manager.client.connection.connected and is_instance_valid(manager.client.host) and not manager.visible:
			var groups: Array = app.session_groups(Authentication.saved_connections(), true)
			if not groups.any(func(group): return group.id == URL and group.connected and group.name == "Development server" and not group.sessions.is_empty()):
				printerr("Connected Sessions group lost the saved server name or session"); quit(1); return
			if not progress_shown:
				printerr("Sessions never showed the SSH start-up progress"); quit(1); return
			if answered != prompted or opened.is_empty() == prompted:
				printerr("Unexpected password dialog history"); quit(1); return
			print("PASS Sessions Connect, password required = ", prompted)
			quit(0); return
		await create_timer(.025).timeout
	printerr("Sessions Connect timed out"); quit(1)
