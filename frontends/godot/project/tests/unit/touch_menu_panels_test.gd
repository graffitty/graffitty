extends "res://tests/unit/test_case.gd"
## The touch ⋯ View menu labels its panel toggles `── Panels ──` (GPUI's
## mobile_menu_items parity); desktop and native menus keep plain separators.
const Host := preload("res://scenes/TerminalHost.gd")
const TouchMenu := preload("res://scenes/input/TouchMenu.gd")


func _row(label: String) -> int:
	for index in Host.WORKSPACE_MENU_SPECS.size():
		if Host.WORKSPACE_MENU_SPECS[index][0] == label: return index
	return -1


func test_view_menu_groups_the_panel_toggles_under_a_panels_heading() -> void:
	var specs: Array = Host.WORKSPACE_MENU_SPECS
	var agents := _row("View::Agents Panel")
	var status_line := _row("View::Status Line")
	expect(agents > 0 and status_line > agents, "The panel toggles are in the View menu")
	var above: Array = specs[agents - 1]
	expect(above[1] == "Separator" and above.size() > 2 and above[2] == "Panels",
		"A separator headed Panels sits right above Agents: %s" % [above])
	expect(specs[agents - 2][0] == "View::Show All Tabs", "Show All Tabs stays above the group")
	# GPUI's order; Sessions Panel is added after Agents Panel by _workspace_menu_entries.
	var order := ["View::Agents Panel", "View::Pane Status Panel", "View::Resource Monitor Panel",
		"View::Messages Panel", "View::Notifications Panel", "View::Status Line"]
	var rows: Array = order.map(_row)
	expect(rows == range(agents, agents + order.size()), "The panel toggles follow GPUI's order: %s" % [rows])
	var below: Array = specs[status_line + 1]
	expect(below[1] == "Separator" and below.size() == 2, "A plain separator closes the group: %s" % [below])
	expect(specs[status_line + 2][0] == "View::Fit to Pane", "Fit to Pane follows the group")
	var labels := {}
	for spec in specs:
		if spec[1] == "Separator":
			# A separator names only its menu: no leaf text to translate or show.
			expect(spec[0].ends_with("::"), "Separator label has no leaf: %s" % spec[0])
			continue
		expect(not labels.has(spec[0]), "Command labels stay unique (merge_menu_entries matches by label): %s" % spec[0])
		labels[spec[0]] = true


func test_only_touch_menus_label_the_separator() -> void:
	var headed := {"label": "View::", "action": "Separator", "heading": "Panels"}
	var plain := {"label": "View::", "action": "Separator", "heading": ""}
	expect(Host.separator_label(headed, true) == "Panels", "Touch shows the Panels heading")
	expect(Host.separator_label(headed, false) == "", "Desktop floating and native menus keep a plain line")
	expect(Host.separator_label(plain, true) == "", "An unheaded separator stays plain on touch")
	expect(Host.separator_label({"label": "x", "action": "Separator"}, true) == "", "Configured separators without a heading stay plain")


func test_touch_menu_renders_the_labelled_separator_as_a_heading() -> void:
	var model := PopupMenu.new()
	model.add_item("Show All Tabs")
	model.add_separator("Panels")
	model.add_check_item("Agents")
	model.add_check_item("Status Line")
	model.add_separator()
	model.add_item("Fit to Pane")
	var menu := TouchMenu.new()
	menu.model = model
	menu._build()
	var children := menu.rows.get_children()
	expect(children.size() == 6, "Four rows, one heading and one plain separator: %d" % children.size())
	var heading: Node = children[1]
	expect(heading is HBoxContainer and heading.name == "Heading", "The labelled separator is a heading row")
	if heading is HBoxContainer:
		var parts := heading.get_children()
		expect(parts.size() == 3 and parts[0] is HSeparator and parts[1] is Label and parts[2] is HSeparator,
			"── Panels ──: a rule, the label and a rule")
		if parts.size() == 3 and parts[1] is Label:
			expect(parts[1].text == model.tr("Panels"), "The heading uses the translated Panels string")
		expect(heading.mouse_filter == Control.MOUSE_FILTER_IGNORE, "The heading takes no input")
		for part in parts:
			expect(part.mouse_filter == Control.MOUSE_FILTER_IGNORE, "No part of the heading takes input")
	expect(children[4] is HSeparator, "The closing separator stays a plain line")
	expect(menu.buttons.size() == 4 and menu.indices == [0, 2, 3, 5],
		"Only commands are selectable rows; the heading and separator are skipped: %s" % [menu.indices])
	expect(menu.buttons[1].text == "Agents", "Agents is the first row under the heading")
	menu.free()
	model.free()
