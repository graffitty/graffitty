extends FoldableContainer

const MAX_CHARACTERS := 32768
const MAX_HEIGHT := 180
const Card := preload("res://scenes/remote/ServerCard.gd")
const DesktopText := preload("res://scenes/DesktopText.gd")
var escapes := RegEx.new()
var output := preload("res://scenes/SelectableText.gd").new()

func _init() -> void:
	title = "Connection log"
	folded = true
	hide()
	escapes.compile(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))")
	add_theme_font_size_override("font_size", DesktopText.size(14))
	for panel in ["title_panel", "title_collapsed_panel", "title_hover_panel", "title_collapsed_hover_panel"]:
		var header := Card._surface(Color("37333f") if "hover" in panel else Color("2e2c34"), 6, 7)
		if "collapsed" not in panel:
			header.corner_radius_bottom_left = 0
			header.corner_radius_bottom_right = 0
		add_theme_stylebox_override(panel, header)
	var body := Card._surface(Color("19191e"), 6, 10)
	body.corner_radius_top_left = 0
	body.corner_radius_top_right = 0
	add_theme_stylebox_override("panel", body)
	var mono := SystemFont.new()
	mono.font_names = PackedStringArray(["Menlo", "Consolas", "DejaVu Sans Mono", "monospace"])
	output.view.add_theme_font_override("font", mono)
	output.view.add_theme_font_size_override("font_size", DesktopText.size(13))
	output.set_font_color(Color("dad6e2"))
	output.view.add_theme_constant_override("line_spacing", 3)
	output.view.mouse_force_pass_scroll_events = false
	add_child(output)

func append_line(line: String) -> void:
	line = escapes.sub(line, "", true)
	var bar := output.view.get_v_scroll_bar()
	output.follow_end = bar.value >= bar.max_value - bar.page - 0.01
	var history := output.text
	var suffix := line if history.is_empty() else "\n" + line
	if history.length() + suffix.length() > MAX_CHARACTERS:
		history = (history + suffix).right(MAX_CHARACTERS)
		output.text = history.substr(history.find("\n") + 1)
	else:
		var last := output.view.get_line_count() - 1
		output.view.insert_text(suffix, last, output.view.get_line(last).length(), false, false)
		output.view.clear_undo_history()
	output.custom_minimum_size.y = clampi(output.view.get_total_visible_line_count() * output.view.get_line_height() + 8, 44, MAX_HEIGHT)
	show()
