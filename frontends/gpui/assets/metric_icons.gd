extends SceneTree
## From the repository root, run godot --headless --script frontends/gpui/assets/metric_icons.gd
func _initialize() -> void:
	var dest: String = get_script().resource_path.get_base_dir()
	var atlas := Image.create_empty(512, 480, false, Image.FORMAT_RGBA8)
	var names := ["cpu", "ram"]
	for index in names.size():
		var svg := FileAccess.get_file_as_string(dest.path_join("../../../assets/icons/%s.svg" % names[index]))
		for side in [32, 64, 128, 256]:
			var raster := Image.new()
			if raster.load_svg_from_string(svg, float(side) / 32.) != OK:
				quit(1)
				return
			atlas.blit_rect(raster, Rect2i(0, 0, side, side), Vector2i(index * side, side - 32))
	quit(0 if atlas.save_png(dest.path_join("metric_icons.png")) == OK else 1)
