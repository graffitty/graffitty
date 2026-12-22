extends SceneTree
## Run godot --headless --script frontends/gpui/assets/status_zoom_icon.gd from the repo root.
##
## Bakes the status line's icons as Godot's mod view draws them on a 2x display:
## the SVG rasterized white at twice its point size, saved as is. Averaging
## pixels here would mix transparent black into the edges and darken them.
func _initialize() -> void:
	var dest := get_script().resource_path.get_base_dir() as String
	var ok := bake_icon(dest.path_join("../../godot/project/mods/icons/zoom-in.svg"), 24, 16, dest.path_join("zoom-in.png"))
	var apple := dest.path_join("../../godot/project/scenes/icons/os-macos.svg")
	ok = ok and bake_icon(apple, 40, 16, dest.path_join("os-macos.png"))
	ok = ok and bake_icon(apple, 40, 14, dest.path_join("os-macos-14.png"))
	quit(0 if ok else 1)

func bake_icon(source_path: String, source_size: int, points: int, output: String) -> bool:
	var source := FileAccess.get_file_as_string(source_path).replace("currentColor", "#ffffff")
	var raster := Image.new()
	if raster.load_svg_from_string(source, 2.0 * points / source_size) != OK:
		return false
	raster.convert(Image.FORMAT_RGBA8)
	return raster.save_png(output) == OK
