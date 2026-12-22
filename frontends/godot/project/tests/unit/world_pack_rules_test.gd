extends "res://tests/unit/test_case.gd"
## A world pack holds only its own res://worlds/<id>/ files, never shadows
## another pack, provides each world once, and is refused once it changes on
## disk after mounting (mounted packs cannot be replaced).
const Host := preload("res://scenes/TerminalHost.gd")


## The world folder `<directory>/<name>` holding `<name>.pck` and `<name>.json`.
func make_pack(directory: String, name: String, id: String, files: Array, alignment := 32, marker := "") -> String:
	var folder := directory.path_join(name)
	DirAccess.make_dir_recursive_absolute(folder)
	var source := directory.path_join("source.txt")
	FileAccess.open(source, FileAccess.WRITE).store_string(name if marker.is_empty() else marker)
	var scene := directory.path_join("world.tscn")
	FileAccess.open(scene, FileAccess.WRITE).store_string("[gd_scene format=3]\n\n[node name=\"World\" type=\"Node3D\"]\n")
	var pack := Host.world_pack(folder)
	var packer := PCKPacker.new()
	packer.pck_start(pack, alignment)
	packer.add_file("res://worlds/%s/world.tscn" % id, scene)
	# An entry is a res:// path (holding a marker file) or [path, source file].
	for path in files:
		if path is Array: packer.add_file(path[0], path[1])
		else: packer.add_file(path, source)
	packer.flush()
	FileAccess.open(pack.get_basename() + ".json", FileAccess.WRITE).store_string(JSON.stringify({"api": Host.API_VERSION, "id": id, "entry": "res://worlds/%s/world.tscn" % id}))
	return folder


## Whether packs in `directory` mount from an instant clone (APFS). Elsewhere
## (Windows, ext4, another volume) a world waits for a worker's full copy.
func clones_in(directory: String) -> bool:
	var pack := Host.world_pack(make_pack(directory.path_join("clone-probe"), "clone-probe", "clone-probe", []))
	var copy: Dictionary = ClassDB.class_call_static("WorldPack", "snapshot", ProjectSettings.globalize_path(pack), directory.path_join("clone-probe-copies"), true)
	if copy.has("path"): DirAccess.remove_absolute(copy.path)
	return not copy.get("needs_copy", false) and not copy.has("error")


## Opens `pack` as a world does: {entry, waited, longest_us}. With clones the
## first call mounts or refuses it. Without, the first call starts the
## worker's copy and returns "" (`_pack_waiting`), and later calls mount or
## refuse it once the copy is made. `longest_us` is the longest single call:
## the time the window would be blocked.
func open_pack(host: Node, pack: String) -> Dictionary:
	var started := Time.get_ticks_usec()
	var entry: String = host._plugin_entry(pack)
	var longest := Time.get_ticks_usec() - started
	var waited: bool = entry.is_empty() and host._pack_waiting == pack
	if waited:
		var state := {"entry": "", "longest": longest}
		eventually(func():
			var call_started := Time.get_ticks_usec()
			state.entry = host._plugin_entry(pack)
			state.longest = maxi(int(state.longest), Time.get_ticks_usec() - call_started)
			return not str(state.entry).is_empty() or host._pack_waiting != pack)
		entry = state.entry
		longest = state.longest
	return {"entry": entry, "waited": waited, "longest_us": longest}


## A clone-capable file system mounts at once; otherwise the world waited.
func expect_opened(opened: Dictionary, clones: bool, entry: String, message: String) -> void:
	expect(opened.entry == entry, message)
	expect(opened.waited != clones, "%s: %s" % [message, "mounted at once from a clone" if clones else "waited for its worker copy"])


## Sets `path`'s modification time to `unix` seconds on Windows, which has no
## `touch`, through PowerShell (part of every Windows). True when it took.
static func set_windows_modified_time(path: String, unix: int) -> bool:
	var quoted := ProjectSettings.globalize_path(path).replace("'", "''")
	var command := "[System.IO.File]::SetLastWriteTimeUtc('%s', [DateTimeOffset]::FromUnixTimeSeconds(%d).UtcDateTime)" % [quoted, unix]
	OS.execute("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", command])
	return FileAccess.get_modified_time(path) == unix


func test_packs_stay_in_their_world_folder() -> void:
	var root := cache_directory().path_join("graffitty-pack-rules-%d" % OS.get_process_id())
	var host: Node = Host.new()
	host.world_pack_copies = root.path_join("copies")
	var clones := clones_in(root)
	var first := make_pack(root.path_join("a"), "rule-a", "rule-a", ["res://worlds/rule-a/data.json", "res://.godot/imported/rule-a-shared.ctex"])
	expect_opened(open_pack(host, first), clones, "res://worlds/rule-a/world.tscn", "A pack within its own folder loads")
	expect(host._plugin_entry(first) == "res://worlds/rule-a/world.tscn", "Loading it again reuses the mount")
	expect(host._plugin_entry(first + "/") == "res://worlds/rule-a/world.tscn", "A trailing separator names the same folder")
	expect(host._plugin_entry(Host.world_pack(first)).is_empty(), "The pack itself is refused: a world is selected by its folder")
	var misnamed := make_pack(root.path_join("h"), "rule-h", "other-h", [])
	expect(host._plugin_entry(misnamed).is_empty(), "A folder not named after its manifest id is refused")
	expect(not host.mounted_packs.has(Host.world_pack(misnamed)), "and its pack is not mounted")
	var outside := make_pack(root.path_join("b"), "rule-out", "rule-out", ["res://scenes/TerminalHost.gd"])
	expect(host._plugin_entry(outside).is_empty(), "A pack holding a host path is refused")
	var twin := make_pack(root.path_join("c"), "rule-a", "rule-a", [])
	expect(host._plugin_entry(twin).is_empty(), "The same world from a second pack path is refused")
	var shadow := make_pack(root.path_join("d"), "rule-d", "rule-d", ["res://.godot/imported/rule-a-shared.ctex"])
	expect(host._plugin_entry(shadow).is_empty(), "A pack shadowing another pack's file is refused")
	var imported := ""
	for name in DirAccess.get_files_at("res://.godot/imported"):
		if name.ends_with(".ctex"):
			imported = "res://.godot/imported/" + name
			break
	expect(not imported.is_empty(), "The host has an imported texture to collide with")
	var host_copy := make_pack(root.path_join("e"), "rule-e", "rule-e", [imported])
	expect(host._plugin_entry(host_copy).is_empty(), "A pack shadowing a host import with other content is refused")
	var same := make_pack(root.path_join("f"), "rule-f", "rule-f", [[imported, ProjectSettings.globalize_path(imported)]])
	expect_opened(open_pack(host, same), clones, "res://worlds/rule-f/world.tscn", "An identical copy of a host import (the project the pack was built in) loads")
	var same_again := make_pack(root.path_join("g"), "rule-g", "rule-g", [[imported, ProjectSettings.globalize_path(imported)]])
	expect_opened(open_pack(host, same_again), clones, "res://worlds/rule-g/world.tscn", "A second world with the same identical host copy loads: the host still provides it (t24)")
	var copies := DirAccess.get_files_at(host.world_pack_copies)
	expect(copies.size() == host.mounted_packs.size(), "Only mounted packs were copied: refused ones left nothing (%d copies, %d mounted)" % [copies.size(), host.mounted_packs.size()])
	# Reinstalled in place while running, same length and timestamp: its new
	# content cannot be mounted.
	var first_pack := Host.world_pack(first)
	var before_bytes := FileAccess.get_file_as_bytes(first_pack)
	var time := FileAccess.get_modified_time(first_pack)
	var reference := root.path_join("a/time.ref")
	if OS.get_name() != "Windows": OS.execute("touch", ["-r", first_pack, reference])
	var rebuilt := make_pack(root.path_join("a2"), "rule-a", "rule-a", ["res://worlds/rule-a/data.json", "res://.godot/imported/rule-a-shared.ctex"], 32, "rule-b")
	DirAccess.rename_absolute(Host.world_pack(rebuilt), first_pack)
	if OS.get_name() == "Windows": expect(set_windows_modified_time(first_pack, time), "Restored the pack timestamp")
	else: OS.execute("touch", ["-r", reference, first_pack])
	var after_bytes := FileAccess.get_file_as_bytes(first_pack)
	expect(after_bytes.size() == before_bytes.size(), "The reinstalled pack keeps the length")
	expect(after_bytes != before_bytes, "The reinstalled pack has different bytes")
	expect(FileAccess.get_modified_time(first_pack) == time, "The reinstalled pack keeps the timestamp")
	expect(host._plugin_entry(first).is_empty(), "A pack whose content changed on disk is refused until restart")
	expect(eventually(func(): return host._plugin_entry(first).is_empty() and host.mounted_packs[first_pack].has("source_fingerprint")), "and stays refused once both hashes are known")
	expect(FileAccess.get_file_as_string("res://worlds/rule-a/data.json") == "rule-a", "The mounted world still reads the bytes it was mounted with (t24 #5)")
	host.free()


## Waits for `condition` with a generous deadline, never a fixed sleep.
func eventually(condition: Callable, seconds := 20.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000)
	while Time.get_ticks_msec() < deadline:
		if condition.call(): return true
		OS.delay_msec(5)
	return condition.call()


## The whole pack's bytes are its identity: a changed payload under an intact
## directory (t24), or the same files repacked at another alignment (t22),
## is refused while the old pack is mounted.
func test_a_changed_pack_is_refused_whatever_changed() -> void:
	var root := cache_directory().path_join("graffitty-pack-bytes-%d" % OS.get_process_id())
	var host: Node = Host.new()
	host.world_pack_copies = root.path_join("copies")
	var clones := clones_in(root)
	var payload := make_pack(root.path_join("p"), "bytes-p", "bytes-p", ["res://worlds/bytes-p/data.json"])
	expect_opened(open_pack(host, payload), clones, "res://worlds/bytes-p/world.tscn", "The pack loads")
	var payload_pack := Host.world_pack(payload)
	var directory := ClassDB.class_call_static("WorldPack", "contents", payload_pack) as Dictionary
	var time := FileAccess.get_modified_time(payload_pack)
	var reference := root.path_join("p/time.ref")
	if OS.get_name() != "Windows": OS.execute("touch", ["-r", payload_pack, reference])
	var file := FileAccess.open(payload_pack, FileAccess.READ_WRITE)
	file.seek(file.get_length() - 1)
	var last := file.get_8()
	file.seek(file.get_length() - 1)
	file.store_8(last ^ 1)
	file.close()
	if OS.get_name() == "Windows": expect(set_windows_modified_time(payload_pack, time), "Restored the pack timestamp")
	else: OS.execute("touch", ["-r", reference, payload_pack])
	var after := ClassDB.class_call_static("WorldPack", "contents", payload_pack) as Dictionary
	expect(after.paths == directory.paths and after.md5 == directory.md5, "The directory is intact")
	expect(FileAccess.get_modified_time(payload_pack) == time, "The timestamp is restored")
	expect(host._plugin_entry(payload).is_empty(), "A changed payload is refused until restart")

	var aligned := make_pack(root.path_join("q"), "bytes-q", "bytes-q", ["res://worlds/bytes-q/data.json"], 32)
	expect_opened(open_pack(host, aligned), clones, "res://worlds/bytes-q/world.tscn", "The 32-byte aligned pack loads")
	var repacked := make_pack(root.path_join("r"), "bytes-q", "bytes-q", ["res://worlds/bytes-q/data.json"], 4096)
	DirAccess.rename_absolute(Host.world_pack(repacked), Host.world_pack(aligned))
	expect(host._plugin_entry(aligned).is_empty(), "The same files repacked at 4096-byte alignment are refused until restart")
	expect(host._plugin_entry(aligned).is_empty(), "and stay refused")
	host.free()


## t19: mounting a large pack does not hash it on this thread. The copy's
## hash runs on a worker; an unchanged touch is accepted once it is known.
func test_mounting_a_large_pack_does_not_wait_for_its_hash() -> void:
	var root := cache_directory().path_join("graffitty-pack-large-%d" % OS.get_process_id())
	DirAccess.make_dir_recursive_absolute(root)
	var payload := root.path_join("payload.bin")
	var out := FileAccess.open(payload, FileAccess.WRITE)
	var chunk := PackedByteArray()
	chunk.resize(8 << 20)
	for i in 24: out.store_buffer(chunk) # 192 MB
	out.close()
	var folder := make_pack(root.path_join("l"), "large-l", "large-l", [["res://worlds/large-l/payload.bin", payload]])
	var pack := Host.world_pack(folder)
	var host: Node = Host.new()
	host.world_pack_copies = root.path_join("copies")
	var clones := clones_in(root)
	var opened := open_pack(host, folder)
	var mounting: int = opened.longest_us
	var pending: bool = not host.mounted_packs.get(pack, {}).has("fingerprint")
	var started := Time.get_ticks_usec()
	var hashed := ClassDB.class_call_static("WorldPack", "contents", pack) as Dictionary
	var hashing := Time.get_ticks_usec() - started
	expect_opened(opened, clones, "res://worlds/large-l/world.tscn", "The pack mounts")
	expect(pending, "The pack mounts with its hash still running")
	expect(mounting * 2 < hashing, "Mounting (%d us) takes well under hashing the pack (%d us)" % [mounting, hashing])
	expect(eventually(func(): return not Host._finished_hash(host.mounted_packs[pack], "fingerprint", "fingerprint_job").is_empty()), "The hash finishes on its worker")
	expect(host.mounted_packs[pack].fingerprint == hashed.fingerprint, "It hashes the bytes that were mounted")
	if OS.get_name() == "Windows":
		expect(set_windows_modified_time(pack, int(Time.get_unix_time_from_system()) + 2), "The pack is touched without a change")
	else:
		OS.execute("touch", [pack])
	expect(eventually(func(): return host._plugin_entry(folder) == "res://worlds/large-l/world.tscn"), "A touch without a change loads again once checked")
	host.free()
	DirAccess.remove_absolute(payload)


## t19: without a clone (another volume, ext4, Windows) the copy is made on
## a worker; the world waits instead of the window freezing, then loads.
## t17: a removed installed pack keeps its loaded copy, with no hash jobs.
func test_a_full_copy_waits_and_a_removed_pack_keeps_its_copy() -> void:
	var root := cache_directory().path_join("graffitty-pack-copy-%d" % OS.get_process_id())
	var host: Node = Host.new()
	host.world_pack_copies = root.path_join("copies")
	host.world_pack_clones = false
	var folder := make_pack(root.path_join("c"), "copy-c", "copy-c", ["res://worlds/copy-c/data.json"])
	var pack := Host.world_pack(folder)
	expect(host._plugin_entry(folder).is_empty() and host._pack_waiting == folder, "The world waits for its copy, by its folder")
	expect(eventually(func(): return host._plugin_entry(folder) == "res://worlds/copy-c/world.tscn"), "and loads once the copy is made")
	expect(DirAccess.get_files_at(host.world_pack_copies).size() == 1, "One copy, of the mounted pack")
	var manifest: String = host._plugin_manifest(folder)
	FileAccess.open(manifest, FileAccess.WRITE).store_string('{"id":"replacement"}')
	host.current_plugin = folder
	expect(host.current_world_id() == "copy-c", "A changed manifest cannot rename the loaded world")
	expect(host._plugin_entry(folder) == "res://worlds/copy-c/world.tscn", "The mounted entry survives manifest edits")
	DirAccess.remove_absolute(manifest)
	expect(host._plugin_entry(folder) == "res://worlds/copy-c/world.tscn", "The mounted entry survives manifest removal")
	DirAccess.remove_absolute(pack)
	var jobs: int = ClassDB.class_call_static("WorldPack", "job_count")
	for i in 5: expect(host._plugin_entry(folder) == "res://worlds/copy-c/world.tscn", "A removed pack's loaded copy still serves its world")
	expect(host.mounted_packs[pack].get("removed", false), "The removal is noted")
	expect(ClassDB.class_call_static("WorldPack", "job_count") <= jobs, "and starts no hash jobs")
	host.free()

