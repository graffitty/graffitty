extends AcceptDialog

const View := preload("res://scenes/remote/SubtabView.gd")
var group: Node
var count := SpinBox.new()
var error := Label.new()

func _ready() -> void:
	title = tr("Number of Windows")
	ok_button_text = tr("Apply")
	dialog_hide_on_ok = false
	transient = true
	var box := VBoxContainer.new()
	add_child(box)
	count.min_value = 1
	count.max_value = 64
	count.value = group.window_count
	box.add_child(count)
	box.add_child(error)
	add_cancel_button(tr("Cancel"))
	canceled.connect(queue_free)
	confirmed.connect(apply)

func apply() -> void:
	var wanted := int(count.value)
	var peer: Node = group.clients[group.primary]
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
