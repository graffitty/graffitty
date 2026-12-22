extends "res://tests/unit/test_case.gd"
## `[world] path`, power worlds and SwitchWorld menu items accept a world id.
const Host := preload("res://scenes/TerminalHost.gd")
const UserConfig := preload("res://config/UserConfig.gd")


func test_values_without_a_separator_or_pck_suffix_are_world_ids() -> void:
	for value in ["bistro", "flat-3d", "my_world"]:
		expect(Host.is_world_id(value), value + " is a world id")
	for value in ["", "/w/bistro", "/w/bistro.pck", "bistro.pck", "bistro.PCK", "worlds/bistro", "C:\\w\\bistro"]:
		expect(not Host.is_world_id(value), "'%s' is not a world id" % value)


func test_a_world_folder_names_its_pack_and_manifest() -> void:
	expect(Host.world_pack("/w/bistro") == "/w/bistro/bistro.pck", "The pack is <folder>/<id>.pck")
	expect(Host.world_pack("/w/bistro/") == "/w/bistro/bistro.pck", "A trailing separator names the same folder")
	expect(Host.world_pack("") == "", "An empty value has no pack")
	var host = Host.new()
	expect(host._plugin_manifest("/w/bistro") == "/w/bistro/bistro.json", "The manifest is <folder>/<id>.json")
	for value in ["/w/bistro/bistro.pck", "~/bistro.pck", "bistro.PCK"]:
		expect(host._plugin_entry(value).is_empty(), "A pack path is refused: " + value)
	host._pack_waiting = "/no/such/world"
	expect(host._plugin_entry("/no/such/world").is_empty(), "A folder without its pack is refused")
	expect(host._pack_waiting.is_empty(), "A missing pack stops a pending copy retry")
	host.free()


func test_discovered_world_ids_resolve_to_their_path() -> void:
	var previous := OS.get_environment("XDG_DATA_HOME")
	var data := cache_directory().path_join("graffitty-world-id-%d" % OS.get_process_id())
	var folder := data.path_join("graffitty/worlds/test-id-world")
	DirAccess.make_dir_recursive_absolute(folder)
	FileAccess.open(folder.path_join("test-id-world.pck"), FileAccess.WRITE).store_string("")
	FileAccess.open(folder.path_join("test-id-world.json"), FileAccess.WRITE).store_string(
		JSON.stringify({ "api": Host.API_VERSION, "id": "test-id-world", "name": "Test" }))
	OS.set_environment("XDG_DATA_HOME", data)
	var extra := folder.get_base_dir().path_join("aaa-pack")
	DirAccess.make_dir_recursive_absolute(extra)
	FileAccess.open(extra.path_join("aaa-pack.pck"), FileAccess.WRITE).store_string("")
	FileAccess.open(extra.path_join("aaa-pack.json"), FileAccess.WRITE).store_string(
		JSON.stringify({"api": Host.API_VERSION, "id": "aaa-pack", "name": "Zebra"}))
	# A folder not named after its manifest id is not listed.
	var misnamed := folder.get_base_dir().path_join("renamed")
	DirAccess.make_dir_recursive_absolute(misnamed)
	FileAccess.open(misnamed.path_join("renamed.pck"), FileAccess.WRITE).store_string("")
	FileAccess.open(misnamed.path_join("renamed.json"), FileAccess.WRITE).store_string(
		JSON.stringify({"api": Host.API_VERSION, "id": "other", "name": "Renamed"}))
	var host = Host.new()
	var names: Array = host.available_worlds().map(func(world): return world.name)
	expect(names == (["Flat 2D", "Flat 3D"] if OS.has_feature("mobile") else ["Flat 2D", "Flat 3D", "Test", "Zebra"]), "Built-in flat worlds come first, then installed display names in alphabetical order")
	expect(Host.default_world() == "flat-2d", "An unconfigured workspace starts in Flat 2D")
	expect(host.resolve_world("flat-3d") == "flat-3d", "Flat 3D can still be selected explicitly")
	expect(host.resolve_world("test-id-world") == folder, "An id resolves to the discovered world folder")
	expect(host.resolve_world("flat-2d") == "flat-2d", "Built-in ids stay as they are")
	expect(host.resolve_world(folder) == folder, "Folder paths stay as they are")
	expect(host.resolve_world(folder + "/") == folder, "A trailing separator names the same folder")
	expect(host.resolve_world("no-such-world").is_empty(), "An unknown id resolves to nothing")
	host.current_plugin = folder
	expect(host.current_world_id() == "test-id-world", "The loaded world folder reports its manifest id")
	for path in [folder, folder + "/", "test-id-world"]:
		expect(host.menu_entry_state({"label": "View::World::Test", "action": "SwitchWorld", "path": path}).checked, "A SwitchWorld item for %s is ticked" % path)
	var configured: Array[Dictionary] = [{"label": "View::World::Mine", "action": "SwitchWorld", "path": folder + "/"}]
	var installed: Array[Dictionary] = [{"label": "View::World::Test", "action": "SwitchWorld", "path": folder}]
	var merged := Host.merge_menu_entries(configured, installed)
	expect(merged.size() == 1 and merged[0].label == "View::World::Mine", "A configured folder replaces the installed world's item")
	host.current_plugin = "flat-3d"
	expect(host.current_world_id() == "flat-3d", "A built-in world is its own id")
	host.free()
	OS.set_environment("XDG_DATA_HOME", previous)
	for file in ["test-id-world.pck", "test-id-world.json"]:
		DirAccess.remove_absolute(folder.path_join(file))
	for file in ["aaa-pack.pck", "aaa-pack.json"]:
		DirAccess.remove_absolute(extra.path_join(file))
	for file in ["renamed.pck", "renamed.json"]:
		DirAccess.remove_absolute(misnamed.path_join(file))
	for directory in [extra, misnamed, folder, folder.get_base_dir(), data.path_join("graffitty"), data]:
		DirAccess.remove_absolute(directory)


## A world folder `<root>/<folder>` holding `<folder>.pck` and a manifest.
func _world(root: String, folder: String, manifest: Dictionary, pack := true) -> void:
	var path := root.path_join(folder)
	DirAccess.make_dir_recursive_absolute(path)
	if pack:
		FileAccess.open(path.path_join(folder + ".pck"), FileAccess.WRITE).store_string("")
	FileAccess.open(path.path_join(folder + ".json"), FileAccess.WRITE).store_string(JSON.stringify(manifest))


func test_runtime_roots_come_first_and_the_first_valid_id_wins() -> void:
	var base := cache_directory().path_join("graffitty-runtime-roots-%d" % OS.get_process_id())
	var first := base.path_join("first")
	var second := base.path_join("second")
	var standard := base.path_join("data/worlds")
	var api := Host.API_VERSION
	_world(first, "garden", { "api": api, "id": "garden", "name": "First Garden" })
	_world(second, "garden", { "api": api, "id": "garden", "name": "Second Garden" })
	# Invalid in the first root, so the second root's copy is the world.
	_world(first, "harbour", { "api": api, "id": "elsewhere", "name": "Misnamed Harbour" })
	_world(second, "harbour", { "api": api, "id": "harbour", "name": "Harbour" })
	_world(first, "tower", { "api": api + 1, "id": "tower", "name": "Future Tower" })
	_world(standard, "tower", { "api": api, "id": "tower", "name": "Tower" })
	# Runtime roots win over the standard folder too.
	_world(standard, "garden", { "api": api, "id": "garden", "name": "Installed Garden" })
	# Not worlds: no pack, a nested folder, a built-in id.
	_world(first, "loose", { "api": api, "id": "loose", "name": "Loose" }, false)
	_world(first.path_join("group"), "deep", { "api": api, "id": "deep", "name": "Deep" })
	_world(second, "flat-3d", { "api": api, "id": "flat-3d", "name": "Fake Flat" })
	_world(first, ".staging", { "api": api, "id": ".staging" })
	_world(first, "archive.PCK", { "api": api, "id": "archive.PCK" })
	var roots := PackedStringArray([first + "/", base.path_join("missing"), second, standard])
	var worlds := Host.discover_worlds(roots)
	var found := {}
	for world in worlds:
		found[world.id] = world
	expect(found.keys().size() == 3 and found.has_all(["garden", "harbour", "tower"]), "Only immediate, valid world folders count: %s" % [found.keys()])
	expect(found.get("garden", {}).get("path") == first.path_join("garden") and found.get("garden", {}).get("name") == "First Garden", "The first root's valid world wins")
	expect(found.get("harbour", {}).get("path") == second.path_join("harbour"), "An invalid copy does not hide a later valid one")
	expect(found.get("tower", {}).get("path") == standard.path_join("tower"), "The standard folder comes after the runtime roots")
	expect(worlds.map(func(world): return world.name) == ["First Garden", "Harbour", "Tower"], "Worlds are listed by name")
	remove_tree(base)


func test_world_roots_end_with_the_standard_worlds_folder() -> void:
	var roots := Host.world_roots(PackedStringArray([client_toml("world-roots", "[world]\nruntime_dirs = ['/a/worlds', '/b/worlds']\n")]))
	expect(roots == PackedStringArray(["/a/worlds", "/b/worlds", UserConfig.stdpath("data").path_join("worlds")]), "Configured roots in order, then <data>/worlds: %s" % [roots])
	roots = Host.world_roots(PackedStringArray([client_toml("no-world-roots", "")]))
	expect(roots == PackedStringArray([UserConfig.stdpath("data").path_join("worlds")]), "Without runtime_dirs only <data>/worlds")

func test_configured_folder_pins_only_its_own_world() -> void:
	# Configured world paths refuse `..` parts. A HOME such as `<repo>/../home`
	# puts them in the cache directory, so name the folder without them.
	var base := cache_directory().simplify_path().path_join("graffitty-pinned-world-%d" % OS.get_process_id())
	var local := base.path_join("local")
	var installed := base.path_join("installed")
	_world(local, "moon", { "api": Host.API_VERSION, "id": "moon", "name": "Pinned" })
	_world(local, "sibling", { "api": Host.API_VERSION, "id": "sibling" })
	_world(installed, "moon", { "api": Host.API_VERSION, "id": "moon", "name": "Installed" })
	var folder := local.path_join("moon")
	var args := PackedStringArray([client_toml("pinned-world", "[world]\npath = '%s/'\n" % folder)])
	var explicit := PackedStringArray(UserConfig.resolved(args).world_folders)
	var roots := PackedStringArray([installed])
	var worlds := Host.discover_worlds(roots, explicit)
	expect(worlds.size() == 1 and worlds[0].name == "Pinned" and worlds[0].path == folder, "Only the configured world overrides the installed copy")
	DirAccess.remove_absolute(folder.path_join("moon.json"))
	worlds = Host.discover_worlds(roots, explicit)
	expect(worlds.size() == 1 and worlds[0].name == "Installed", "Missing metadata leaves the installed world available")
	remove_tree(base)
