extends AcceptDialog

const View := preload("res://scenes/remote/SubtabView.gd")
const Desktop := preload("res://scenes/remote/DesktopPresentation.gd")
var host: Node
var group: Node
var enabled := CheckBox.new()
var count := SpinBox.new()
var error := Label.new()

func open_on(window: Window) -> void:
	name = "SubtabSettings"
	window.add_child(self)
	popup_centered_clamped(Vector2i(Vector2(320, 175) * content_scale_factor), 0.9)

func _ready() -> void:
	title = tr("Multi-Monitor")
	ok_button_text = tr("Apply")
	dialog_hide_on_ok = false
	transient = true
	var box := VBoxContainer.new()
	add_child(box)
	enabled.text = tr("Multi-Monitor")
	enabled.button_pressed = is_instance_valid(group)
	box.add_child(enabled)
	var row := HBoxContainer.new()
	box.add_child(row)
	var label := Label.new()
	label.text = tr("Number of Windows")
	row.add_child(label)
	count.min_value = 1
	count.max_value = 64
	var peer := Desktop.owner_of(host)
	var saved: Array = View.layout(peer.connection.topology.workspace_state).get("positions", [])
	count.value = group.window_count if group else peer.get_meta(&"subtab_window_count", maxi(2, saved.size() if not saved.is_empty() else DisplayServer.get_screen_count()))
	row.add_child(count)
	enabled.toggled.connect(func(on: bool):
		if on and count.value == 1: count.value = 2)
	box.add_child(error)
	add_cancel_button(tr("Cancel"))
	canceled.connect(queue_free)
	confirmed.connect(apply)

func apply() -> void:
	if get_ok_button().disabled or not is_instance_valid(host): return
	var wanted := int(count.value)
	var peer := Desktop.owner_of(host)
	if not is_instance_valid(group) or not enabled.button_pressed:
		peer.set_meta(&"subtab_window_count", wanted)
		hide()
		if is_instance_valid(group): group.stop()
		elif enabled.button_pressed: load("res://scenes/MonitorSubtabs.gd").toggle(host)
		queue_free()
		return
	var slots := wanted
	for i in mini(wanted, group.window_count):
		slots = maxi(slots, group.slot_for(i) + 1)
	# A closed window's populated subtab remains available in the tab menu.
	for family: Array in View.layout(peer.connection.topology.workspace_state).families:
		for slot in range(wanted, family.size()):
			if family[slot] != null: slots = maxi(slots, slot + 1)
	if slots != group.slot_count:
		get_ok_button().disabled = true
		var result := await View.resize(peer.connection, slots)
		if not is_instance_valid(group) or group.stopping: return
		get_ok_button().disabled = false
		if result.get("type") == "error":
			error.text = tr(str(result.message))
			return
	group._store_cameras()
	group.window_count = wanted
	peer.set_meta(&"subtab_window_count", wanted)
	group._read_layout()
	group._refresh_slots()
	queue_free()
