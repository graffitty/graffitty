extends "res://tests/unit/test_case.gd"
const TerminalConfig := preload("res://graffitty/terminal_config.gd")
const Loader := preload("res://config/UserConfig.gd")


func _matches(regex: RegEx, text: String) -> Array:
	var found: Array = []
	for item in regex.search_all(text):
		found.append(item.get_string())
	return found


func test_default_hyperlink_pattern_uses_native_default_and_validates() -> void:
	var native_pattern: String = ClassDB.class_call_static("Terminal", "default_hyperlink_pattern")
	expect(not native_pattern.is_empty(), "Terminal.default_hyperlink_pattern exposes the shared Rust default")
	expect(TerminalConfig.default_hyperlink_pattern() == native_pattern, "TerminalConfig delegates to Terminal.default_hyperlink_pattern")
	var config := TerminalConfig.new()
	var expected := PackedStringArray([native_pattern])
	expect(config.hyperlink_patterns == expected, "Default hyperlink_patterns uses the single native default")
	expect(config.compiled_advanced().hyperlink_patterns == expected, "compiled_advanced preserves the native default")
	expect(config.validate().is_empty(), "Default TerminalConfig validates cleanly through Terminal.validate_pattern")


func test_default_hyperlink_pattern_compiles_in_godot_regex_smoke() -> void:
	var regex := RegEx.new()
	expect(regex.compile(TerminalConfig.new().hyperlink_patterns[0]) == OK, "Default hyperlink pattern compiles cleanly")
	expect(regex.get_group_count() == 0, "Default hyperlink pattern has no capture groups so hover cells match the URI")
	var cases := [
		["[Rust](https://en.wikipedia.org/wiki/Rust_(programming_language))", ["https://en.wikipedia.org/wiki/Rust_(programming_language)"]],
		["See 'https://short.invalid/test.' and ~~https://example.invalid/old~~", ["https://short.invalid/test", "https://example.invalid/old"]],
		["['https://en.wikipedia.org/wiki/O'Reilly','https://example.invalid/it's']", ["https://en.wikipedia.org/wiki/O'Reilly", "https://example.invalid/it's"]],
		["https://example.invalid/~user/file https://example.invalid/~", ["https://example.invalid/~user/file", "https://example.invalid/~"]],
		["[http://[::1]:8080/path]", ["http://[::1]:8080/path"]],
	]
	for entry in cases:
		var got := _matches(regex, str(entry[0]))
		expect(got == entry[1], "Smoke case %s -> expected %s, got %s" % [entry[0], str(entry[1]), str(got)])
	for non_url in ["", "https://", "https://.", "https://[]", "https://~"]:
		expect(regex.search(non_url) == null, "Non-URL must not match: " + non_url)


func test_explicit_hyperlink_patterns_override_defaults_unchanged() -> void:
	var custom := PackedStringArray([r"https://\S+"])
	var config := TerminalConfig.new()
	config.hyperlink_patterns = custom
	expect(config.validate().is_empty(), "Explicit arbitrary hyperlink pattern validates")
	expect(config.compiled_advanced().hyperlink_patterns == custom, "Explicit hyperlink_patterns pass through unchanged")
	expect(config.copy().hyperlink_patterns == custom, "copy() preserves explicit hyperlink_patterns")
	var args := PackedStringArray(["--no-config", client_toml("custom-links", "[terminal]\nhyperlink_patterns = [\"https://\\\\S+\"]\n")])
	var loaded = Loader.terminal_config(args)
	expect(loaded.hyperlink_patterns == custom, "client.toml hyperlink_patterns replaces the built-in default verbatim")
