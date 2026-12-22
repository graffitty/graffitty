extends SceneTree
## A live window switches to scene-only world packs and keeps its work.
##
## Packs hold only an authored scene; the kit comes from this build. The
## workspace (tabs, panes) and the shell process must survive each switch,
## and a pack built for an older kit is refused with the world kept.
## Run by tests/godot/test_world_pack_switch.py.
var failures: Array[String] = []


func check(ok: bool, message: String) -> bool:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)
	return ok


func wait_for(condition: Callable, seconds := 20.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000)
	while not condition.call() and Time.get_ticks_msec() < deadline: await process_frame
	return condition.call()


func _initialize() -> void:
	run.call_deferred()


## A world folder `<cache>/<id>` holding a pack of `files` (res:// path ->
## file contents or a source res:// path) and its manifest; returns the folder.
func make_pack(id: String, entry: String, files: Dictionary) -> String:
	var directory := OS.get_cache_dir().path_join("graffitty-pack-switch-%d" % OS.get_process_id())
	var folder := directory.path_join(id)
	DirAccess.make_dir_recursive_absolute(folder)
	var pack := folder.path_join(id + ".pck")
	var packer := PCKPacker.new()
	packer.pck_start(pack)
	for target in files:
		var source: String = files[target]
		if not source.begins_with("res://"):
			var written := directory.path_join(target.get_file())
			FileAccess.open(written, FileAccess.WRITE).store_string(source)
			source = written
		packer.add_file(target, source)
	packer.flush()
	FileAccess.open(folder.path_join(id + ".json"), FileAccess.WRITE).store_string(JSON.stringify({"api": 1, "id": id, "entry": entry}))
	return folder


func run() -> void:
	OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "0")
	root.size = Vector2i(1280, 800)
	root.add_child(load("res://scenes/terminal.tscn").instantiate())
	var app: Node = root.get_node("TerminalApplication")
	var ready := func(): return app.hosts.size() == 1 and app.hosts[0].session_backend.connection.connected and not app.hosts[0].sessions.is_empty() and app.hosts[0].world != null
	if not check(await wait_for(ready, 60.0), "The window attaches to its server"):
		quit(1)
		return
	var host: Node = app.hosts[0]
	var id: int = host.active_session_id
	var pid: int = host.sessions[id].term.get_shell_pid()
	if not check(pid > 0, "The shell reports a real process id (%d) before any switch" % pid):
		quit(1)
		return
	var panes: Array = host.workspace_view.pane_rects.keys()
	var tabs: int = host.workspace_layout.tabs.size()
	var kept := func(): return is_instance_valid(host.workspace_view) and host.sessions.has(id) \
		and host.sessions[id].term.get_shell_pid() == pid and host.workspace_view.pane_rects.keys() == panes and host.workspace_layout.tabs.size() == tabs
	var starter := make_pack("starter-kit-packed", "res://worlds/starter-kit-packed/world.tscn", {"res://worlds/starter-kit-packed/world.tscn": "res://tests/fixtures/StarterWorld.tscn"})
	check(host.switch_world(starter), "A scene-only pack loads with the kit from this build")
	await create_timer(.5).timeout
	var world: Node = host.world
	check(host.current_world_id() == "starter-kit-packed" and world.get_script() == preload("res://scenes/TerminalWorld3D.gd"), "The pack's scene runs on the shared kit")
	check(world.authored_surface_count == 2, "Nested spaces are discovered without world glue")
	check(await wait_for(kept, 5.0), "The workspace and the live shell (pid %d) survive the switch" % pid)
	# The second desk is turned; its default pose already faces it.
	var desk: TerminalSurface3D = world.get_node("Spaces/SecondDesk")
	check(desk.forward.is_equal_approx(-desk.global_basis.z.normalized()), "Front-facing views look straight at their screens")
	var custom := make_pack("custom-kit-packed", "res://worlds/custom-kit-packed/world.tscn", {"res://worlds/custom-kit-packed/world.tscn": "res://tests/fixtures/CustomWorldKit.tscn"})
	check(host.switch_world(custom), "A pack with scene-authored replacements loads")
	await create_timer(.5).timeout
	check(host.world.fx_env == host.world.get_node("Environment").environment, "Its authored environment is adopted")
	check(await wait_for(kept, 5.0), "The workspace and shell survive the second switch")
	var stale := make_pack("stale-kit-packed", "res://worlds/stale-kit-packed/world.tscn", {
		"res://worlds/stale-kit-packed/Stale.gd": "extends \"res://scenes/TerminalWorld3D.gd\"\n@export_dir var asset_directory := \"\"\n",
		"res://worlds/stale-kit-packed/world.tscn": "[gd_scene load_steps=2 format=3]\n\n[ext_resource type=\"Script\" path=\"res://worlds/stale-kit-packed/Stale.gd\" id=\"1\"]\n\n[node name=\"Stale\" type=\"Node3D\"]\nscript = ExtResource(\"1\")\n",
	})
	check(not host.switch_world(stale) and host.current_world_id() == "custom-kit-packed", "A pack built for an older kit is refused and the previous world is restored")
	check(await wait_for(kept, 5.0), "The workspace and shell survive the refusal")
	check(host.switch_world("flat-3d"), "Switching back to Flat 3D works")
	await create_timer(.5).timeout
	check(await wait_for(kept, 5.0), "The workspace and shell survive the way back")
	print("WORLD_PACK_SWITCH_DONE")
	quit(0 if failures.is_empty() else 1)
