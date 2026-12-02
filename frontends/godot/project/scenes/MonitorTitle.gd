extends Timer
## Native windows can cross between equally scaled monitors without a DPI or
## resize signal. Keep the monitor label in sync with the current output.
var base_title := ""
var last_title := ""
var subtab := ""
var assigned_screen := -1
var arrangement_index := -1

static func watch(window: Window) -> Timer:
	if window.has_meta(&"monitor_title"): return window.get_meta(&"monitor_title")
	var label: Timer = load("res://scenes/MonitorTitle.gd").new()
	window.set_meta(&"monitor_title", label)
	window.add_child(label, false, Node.INTERNAL_MODE_BACK)
	label.base_title = window.title
	label.wait_time = 0.4
	label.timeout.connect(label.refresh)
	label.start()
	label.refresh()
	return label

func refresh() -> void:
	var window := get_window()
	if window.title != last_title: base_title = window.title
	var screen := assigned_screen if DisplayServer.get_name() == "Wayland" and assigned_screen >= 0 else window.current_screen
	if arrangement_index >= 0: screen = arrangement_index
	last_title = "%s — %s" % [base_title, tr("Monitor %d") % (screen + 1)]
	if not subtab.is_empty(): last_title += " — " + subtab
	if window.title != last_title: window.title = last_title
