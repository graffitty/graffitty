extends "res://tests/unit/test_case.gd"
## A pack built against an older world kit fails with a rebuild message,
## not "Plugin must expose a host property".
const Host := preload("res://scenes/TerminalHost.gd")


func test_stale_world_pack_asks_for_a_rebuild() -> void:
	var directory := cache_directory().path_join("graffitty-stale-pack-%d" % OS.get_process_id())
	DirAccess.make_dir_recursive_absolute(directory)
	# The world script redeclares what the kit now owns, as old Bistro did.
	var script_path := directory.path_join("Stale.gd")
	FileAccess.open(script_path, FileAccess.WRITE).store_string("extends \"res://scenes/TerminalWorld3D.gd\"\n@export_dir var asset_directory := \"\"\n")
	var scene_path := directory.path_join("world.tscn")
	FileAccess.open(scene_path, FileAccess.WRITE).store_string("[gd_scene load_steps=2 format=3]\n\n[ext_resource type=\"Script\" path=\"res://worlds/stale-kit-test/Stale.gd\" id=\"1\"]\n\n[node name=\"Stale\" type=\"Node3D\"]\nscript = ExtResource(\"1\")\n")
	# A documented kit pattern: the entry inherits the world's own base scene.
	var inherited_path := directory.path_join("inherited.tscn")
	FileAccess.open(inherited_path, FileAccess.WRITE).store_string("[gd_scene load_steps=2 format=3]\n\n[ext_resource type=\"PackedScene\" path=\"res://worlds/stale-kit-test/world.tscn\" id=\"1\"]\n\n[node name=\"Inherited\" instance=ExtResource(\"1\")]\n")
	var pack := directory.path_join("stale.pck")
	var packer := PCKPacker.new()
	packer.pck_start(pack)
	packer.add_file("res://worlds/stale-kit-test/Stale.gd", script_path)
	packer.add_file("res://worlds/stale-kit-test/world.tscn", scene_path)
	packer.add_file("res://worlds/stale-kit-test/inherited.tscn", inherited_path)
	packer.flush()
	expect(ProjectSettings.load_resource_pack(pack, false), "The test pack mounts")
	expected_errors.append_array([
		"Parse Error: The member \"asset_directory\" already exists in parent class res://scenes/TerminalWorld3D.gd.",
		"Failed to load script \"res://worlds/stale-kit-test/Stale.gd\" with error \"Parse error\".",
	])
	var host: Node = Host.new()
	var script: Script = Host.world_entry_script(load("res://worlds/stale-kit-test/world.tscn"))
	expect(script != null and not script.can_instantiate(), "The entry's world script is found and does not compile")
	expect(host._instantiate_world("res://worlds/stale-kit-test/world.tscn") == null, "The stale world is not loaded")
	script = Host.world_entry_script(load("res://worlds/stale-kit-test/inherited.tscn"))
	expect(script != null and script.resource_path == "res://worlds/stale-kit-test/Stale.gd" and not script.can_instantiate(), "An inherited entry scene finds the base scene's broken script")
	expect(host._instantiate_world("res://worlds/stale-kit-test/inherited.tscn") == null, "The inherited stale world is not loaded")
	var kit: Script = Host.world_entry_script(load("res://tests/fixtures/StarterWorld.tscn"))
	expect(kit == preload("res://scenes/TerminalWorld3D.gd") and kit.can_instantiate(), "A scene-only world inheriting the kit resolves to the kit script")
	host.free()
