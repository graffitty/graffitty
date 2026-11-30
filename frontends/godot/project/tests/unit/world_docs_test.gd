extends "res://tests/unit/test_case.gd"
## Sample world manifests in the developer docs pass the loader's rule: the
## entry lies under res://worlds/<manifest id>/.


func test_sample_manifests_name_their_own_world_folder() -> void:
	var docs := ProjectSettings.globalize_path("res://").path_join("../../../docs/developers/worlds-and-plugins")
	var checked := 0
	var pattern := RegEx.create_from_string("\\{[^{}]*\"entry\"[^{}]*\\}")
	for name in DirAccess.get_files_at(docs):
		if not name.ends_with(".md"): continue
		var text := FileAccess.get_file_as_string(docs.path_join(name))
		for found in pattern.search_all(text):
			var manifest: Variant = JSON.parse_string(found.get_string())
			if not manifest is Dictionary or not manifest.has("id"): continue
			checked += 1
			expect(str(manifest.entry).begins_with("res://worlds/%s/" % manifest.id), "%s: entry %s lies under res://worlds/%s/" % [name, manifest.entry, manifest.id])
	expect(checked >= 2, "The docs' sample manifests were found (%d)" % checked)
