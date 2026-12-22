extends SceneTree
## Pane path titles: the binary search and interval cache keep exactly the tail a
## one-character-at-a-time trim keeps, for every width and font.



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
	var cache := PaneTitleCache.new()
	for font in fonts:
		for font_size in [10, 16, 22]:
			for title in titles:
				# Sweep forward and backward (zoom in + zoom out) through the same cache.
				for budget in range(0, 600, 5):
					var expected := trim_one_by_one(title, font, font_size, budget)
					var actual := PaneTitleCache.fit_path(title, font, font_size, budget)
					var cached := cache.fit(title, font, font_size, float(budget))
					if actual != expected or cached != expected:
						mismatches += 1
						printerr("FAIL %s %d %d: actual=%s cached=%s expected=%s" % [title, font_size, budget, actual, cached, expected])
				for budget in range(595, -1, -7):
					var expected := trim_one_by_one(title, font, font_size, budget)
					var cached := cache.fit(title, font, font_size, float(budget))
					if cached != expected:
						mismatches += 1
						printerr("FAIL rev %s %d %d: cached=%s expected=%s" % [title, font_size, budget, cached, expected])
			# Host-prefixed path and plain non-path titles stay exact across budgets.
			for budget in [0.0, 42.5, 117.25, 480.0]:
				var expected := trim_one_by_one("~/project/graffitty", font, font_size, budget)
				var cached := cache.fit("user@host:~/project/graffitty", font, font_size, budget)
				if cached != expected:
					mismatches += 1
					printerr("FAIL host %d %s: cached=%s expected=%s" % [font_size, str(budget), cached, expected])
				if cache.fit("plain title", font, font_size, budget) != "plain title":
					mismatches += 1
					printerr("FAIL plain %d %s" % [font_size, str(budget)])
	print("PASS pane title fit" if mismatches == 0 else "FAIL pane title fit: %d mismatches" % mismatches)
	quit(1 if mismatches else 0)


func trim_one_by_one(title: String, font: Font, font_size: int, budget: float) -> String:
	var full := title
	while title.length() > 1 and font.get_string_size(full, HORIZONTAL_ALIGNMENT_LEFT, -1, font_size).x > budget:
		title = title.substr(1)
		full = "…" + title
	return full
