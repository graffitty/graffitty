extends SceneTree
## Pane path titles: the binary search keeps exactly the tail a
## one-character-at-a-time trim keeps, for every width and font.
const WorkspacePane := preload("res://scenes/WorkspacePane.gd")


func _initialize() -> void:
	var fonts: Array[Font] = [ThemeDB.fallback_font]
	for names in [["Helvetica Neue"], ["Menlo"], ["Times New Roman"], ["Apple SD Gothic Neo"]]:
		var font := SystemFont.new()
		font.font_names = PackedStringArray(names)
		fonts.append(font)
	var titles := ["/", "~", "/a", "~/project/graffitty", "/Users/Shared/gft/demo",
		"~/AVAWAVA/To/Ty/日本語/한국어/path with spaces",
		"/usr/local/lib/python3.12/site-packages/numpy/core/_multiarray_umath.so"]
	var mismatches := 0
	for font in fonts:
		for font_size in [10, 16, 22]:
			for title in titles:
				for budget in range(0, 600, 5):
					var expected := trim_one_by_one(title, font, font_size, budget)
					var actual := WorkspacePane.fit_path_title(title, font, font_size, budget)
					if actual != expected:
						mismatches += 1
						printerr("FAIL %s %d %d: %s != %s" % [title, font_size, budget, actual, expected])
	print("PASS pane title fit" if mismatches == 0 else "FAIL pane title fit: %d mismatches" % mismatches)
	quit(1 if mismatches else 0)


func trim_one_by_one(title: String, font: Font, font_size: int, budget: float) -> String:
	var full := title
	while title.length() > 1 and font.get_string_size(full, HORIZONTAL_ALIGNMENT_LEFT, -1, font_size).x > budget:
		title = title.substr(1)
		full = "…" + title
	return full
