extends Node
## Each slot owns a Main View. Empty views have a local tab identity until
## the server assigns a live tab to the slot.
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Desktop := preload("res://scenes/remote/DesktopPresentation.gd")
const Screen := preload("res://scenes/ScreenSpace.gd")

const View := preload("res://scenes/remote/SubtabView.gd")
var clients := {}
var windows := {}
var families := []
var active := 0
var primary := 0 # Window index of the client that started the mode.
var app: Node
var workspace: String
var previous_workspace: String
var switching_session := false
var following := {}
var failed_follows := {}
var resizing_session := false
var failed_resize := []
var transferring := false
var stopping := false
var slot_count := 0
var window_count := 2
var screens := [] # Physical outputs in slot order, starting with the owner's.
var assignments := {}
var dialog: Window
var last_revision := -1
var next_inventory_check := 0
var starting := true
var _topology: Array = []
var _topology_generation := -1

static func available(host: Node) -> bool:
	if host.get_window().has_meta(&"monitor_subtabs"): return true
	var client := Desktop.owner_of(host)
	return is_instance_valid(host.workspace_view) and is_instance_valid(client) and client.get("primary_presentation") == true and not client.federated

static func settings(host: Node) -> void:
	if not available(host): return
	var window: Window = host.get_window()
	if window.has_meta(&"monitor_subtabs"):
		window.get_meta(&"monitor_subtabs").arrange()
		return
	var existing: Window = window.get_node_or_null("SubtabSettings")
	if is_instance_valid(existing) and not existing.is_queued_for_deletion():
		existing.grab_focus()
		return
	var editor := preload("res://scenes/SubtabArrangement.gd").new()
	editor.host = host
	editor.open_on(window)

static func toggle(host: Node) -> void:
	var window: Window = host.get_window()
	if window.has_meta(&"monitor_subtabs"):
		window.get_meta(&"monitor_subtabs").stop()
		return
	if not available(host): return
	var group: Node = load("res://scenes/MonitorSubtabs.gd").new()
	window.add_child(group)
	group.start(host, Desktop.owner_of(host))

func start(host: Node, client: Node) -> void:
	app = host.application
	var owner: Window = host.get_window()
	workspace = client.connection.workspace
	if workspace != client.subtab_camera_workspace:
		client.subtab_cameras.clear()
		client.subtab_window_slots.clear()
	assignments = client.subtab_window_slots
	client.subtab_camera_workspace = workspace
	_topology = app.current_display_topology()
	_topology_generation = app._display_topology_generation
	screens.append(owner.current_screen)
	for i in DisplayServer.get_screen_count():
		if i != owner.current_screen: screens.append(i)
	var snapshot: Dictionary = client.connection.topology.workspace_state
	var saved_slots: int = View.layout(snapshot).get("positions", []).size()
	window_count = int(client.get_meta(&"subtab_window_count", maxi(2, saved_slots if saved_slots else screens.size())))
	var selected: int = host.workspace_layout.active
	_add_window(primary, owner, client)
	_store_cameras()
	if View.layout(snapshot).get("positions", []).size() < window_count:
		var response := await View.resize(client.connection, window_count)
		if response.get("type") == "error" and View.layout(client.connection.topology.workspace_state).get("positions", []).size() < window_count:
			push_warning(str(response.message))
			stop()
			return
	if stopping: return
	if _topology_changed():
		stop(true)
		return
	_read_layout()
	active = maxi(0, family_of(selected))
	starting = false
	# Reopening can assign the primary a different slot without any server change.
	# Build that slot's tabs before selecting its saved family.
	if not families.is_empty(): client._refresh(view_id(active, slot_for(primary)))
	_refresh_slots()

func _add_window(slot: int, window: Window, peer: Node) -> void:
	clients[slot] = peer
	windows[slot] = window
	window.set_meta(&"monitor_subtabs", self)
	if slot != primary:
		window.add_child(peer)
		peer.detached.connect(stop)
		window.show()
	peer.connection.session_switched.connect(_session_changed.bind(peer))

func _session_changed(client: Node) -> void:
	var session: String = client.connection.workspace
	if following.get(client) == session:
		following.erase(client)
		if session != workspace: switching_session = true
		elif not switching_session and client != clients[primary]:
			var index: Variant = clients.find_key(client)
			if index != null:
				client.presentation_tabs = View.tabs(clients[primary].connection.topology.workspace_state, slot_for(int(index)) + 1)
				if not families.is_empty() and client.connection.session_view_ready(workspace):
					client.topology_signature = ""
					client._refresh(view_id(active, slot_for(int(index))))
		return
	if stopping or session == workspace: return
	if client.connection.session_restored:
		# A reconnect may restore a different session if its old one ended.
		# Only the primary chooses a fallback when the group's own session is gone.
		if client != clients[primary] or client.connection.available_sessions.any(func(row): return row.id == workspace): return
	elif client.connection.last_session.is_empty(): return
	_select_workspace(session)

func _select_workspace(session: String) -> void:
	previous_workspace = workspace
	workspace = session
	switching_session = true
	failed_follows.clear()
	failed_resize.clear()
	last_revision = -1
	next_inventory_check = 0
	for other in clients.values():
		other.subtab_cameras.clear()
		other.subtab_camera_workspace = session
	_follow_windows()

func _follow_session(client: Node, session: String, attempt: Array) -> void:
	following[client] = session
	var reply: Dictionary = await client.connection.request_action("session_switch", {"name":session})
	if stopping or not is_instance_valid(client) or client not in clients.values(): return
	if reply.get("type") == "error" and following.get(client) == session:
		following.erase(client)
		failed_follows[client] = attempt
		push_warning(str(reply.message))
		if client == clients[primary] and workspace == session and client.connection.connected and client.connection.session_view_ready(client.connection.workspace):
			_select_workspace(client.connection.workspace)

## A slow secondary follows independently. The primary supplies the slot layout.
func _follow_windows() -> void:
	for client in clients.values():
		var peer: Node = client.connection
		if peer.workspace == workspace or not peer.connected or peer.workspace.is_empty() or following.has(client): continue
		var attempt := [workspace, peer.transport_generation, peer.catalog_revision]
		if failed_follows.get(client) != attempt: _follow_session(client, workspace, attempt)

func _update_session() -> void:
	var connection: Node = clients[primary].connection
	if resizing_session or not connection.connected or not connection.session_view_ready(workspace): return
	var snapshot: Dictionary = connection.topology.workspace_state
	var slots := window_count
	for i in windows: slots = maxi(slots, slot_for(i) + 1)
	if View.layout(snapshot).get("positions", []).size() < slots:
		var attempt := [workspace, connection.transport_generation, snapshot.revision, slots]
		if attempt == failed_resize: return
		resizing_session = true
		var reply := await View.resize(connection, slots)
		resizing_session = false
		if stopping: return
		if reply.get("type") == "error":
			if workspace != attempt[0] or connection.transport_generation != attempt[1] or not connection.session_view_ready(workspace):
				return
			if connection.topology.get("workspace_state", {}).get("revision") != attempt[2]:
				return
			failed_resize = attempt
			push_warning(str(reply.message))
			if connection.available_sessions.any(func(row): return row.id == previous_workspace):
				_select_workspace(previous_workspace)
				previous_workspace = "" # A rejected fallback must not switch the group back again.
			else:
				# Keep presenting the destination's available slots after the failed resize.
				switching_session = false
		return
	switching_session = false
	families.clear()
	_read_layout()
	var preferred: int = clients[primary].view_state.active_tab(connection)
	if preferred < 0 and snapshot.get("active") != null:
		preferred = int(snapshot.active)
	if preferred < 0 and is_instance_valid(clients[primary].host):
		preferred = clients[primary].host.workspace_layout.active
	active = maxi(0, family_of(preferred))
	for i in windows:
		var client: Node = clients[i]
		if not client.connection.session_view_ready(workspace): continue
		var tab := -1 if families.is_empty() else view_id(active, slot_for(i))
		client.topology_signature = ""
		client._refresh(tab)
	_refresh_slots()

## The main Godot window owns the dock and cannot be freed independently.
## When it closes, seat it where the next surviving view was.
func close_view(window: Window) -> void:
	if stopping or window not in windows.values(): return
	if transferring or starting:
		var retry := close_view.bind(window)
		if not get_tree().process_frame.is_connected(retry): get_tree().process_frame.connect(retry, CONNECT_ONE_SHOT)
		return
	if windows.size() == 1:
		var peer: Node = clients[primary]
		stop()
		peer.request_close_window()
		return
	_store_cameras()
	var index := int(windows.find_key(window))
	if index == primary:
		index = 1
		var survivor: Window = windows[index]
		assignments[primary] = slot_for(index)
		window.mode = Window.MODE_WINDOWED
		window.current_screen = survivor.current_screen
		window.size = survivor.size
		preload("res://scenes/NativeWindowFrame.gd").move_window(window, survivor.position)
		window.mode = survivor.mode
	var closed: Window = windows[index]
	_return_panels(closed)
	clients[index].presentation_tabs.clear()
	closed.hide()
	closed.queue_free()
	for i in range(index, windows.size() - 1):
		assignments[i] = slot_for(i + 1)
		windows[i] = windows[i + 1]
		clients[i] = clients[i + 1]
	var last := windows.size() - 1
	windows.erase(last)
	clients.erase(last)
	assignments.erase(last)
	window_count = windows.size()
	clients[primary].set_meta(&"subtab_window_count", window_count)
	if is_instance_valid(dialog): dialog.count.value = window_count
	_read_layout()
	for peer in clients.values():
		peer.topology_signature = ""
		peer._refresh()
	_refresh_slots()
	if window_count == 1:
		if is_instance_valid(dialog):
			dialog.enabled.set_pressed_no_signal(false)
			dialog.group = null
			dialog = null
		stop()

func _open_slot(slot: int) -> void:
	var screen_count := DisplayServer.get_screen_count()
	if screen_count <= 0: return
	var window := Window.new()
	window.visible = false
	window.force_native = true
	window.set_meta(&"monitor_dock_state_path", "")
	window.initial_position = Window.WINDOW_INITIAL_POSITION_ABSOLUTE
	var raw_screen: int = screens[slot] if slot < screens.size() else screens[0]
	var screen := clampi(raw_screen, 0, screen_count - 1)
	var usable := DisplayServer.screen_get_usable_rect(screen)
	window.size = Vector2i(Vector2(usable.size) * 0.8)
	window.position = usable.position + (usable.size - window.size) / 2
	add_child(window)
	window.current_screen = screen
	window.position = usable.position + (usable.size - window.size) / 2
	var peer: Node = app._session_client(clients[primary], workspace, false, -1)
	peer.subtab_camera_workspace = workspace
	peer.subtab_cameras = clients[primary].subtab_cameras.duplicate(true)
	peer.presentation_tabs = View.tabs(clients[primary].connection.topology.workspace_state, slot_for(slot) + 1)
	_add_window(slot, window, peer)
	window.current_screen = screen
	window.position = usable.position + (usable.size - window.size) / 2
	preload("res://scenes/WindowScale.gd").watch(window, app.ui_scale)

func _read_layout() -> void:
	if switching_session: return
	var snapshot: Dictionary = clients[primary].connection.topology.workspace_state
	var shared := View.layout(snapshot)
	if shared.is_empty(): return
	last_revision = int(snapshot.revision)
	slot_count = shared.positions.size()
	var previous := -1 if families.is_empty() else int(families[active].values()[0])
	families.clear()
	for row: Array in shared.families:
		var family := {}
		for i in row.size():
			if row[i] != null: family[i] = int(row[i])
		families.append(family)
	var retained := family_of(previous)
	if retained >= 0: active = retained
	active = clampi(active, 0, maxi(0, families.size() - 1))
	for i in windows.keys():
		if i == primary: continue
		if i >= slot_count or i >= window_count:
			clients[i].presentation_tabs.clear()
			_return_panels(windows[i])
			windows[i].hide()
			windows[i].queue_free()
			windows.erase(i)
			clients.erase(i)
	for i in mini(window_count, slot_count):
		if not windows.has(i): _open_slot(i)
	for i in assignments.keys():
		if i not in clients or assignments[i] >= slot_count: assignments.erase(i)
	var used := {}
	for i in clients:
		var slot := slot_for(i)
		if used.has(slot):
			for candidate in slot_count:
				if not used.has(candidate) and candidate not in assignments.values():
					slot = candidate
					break
			assignments[i] = slot
		used[slot] = true
		if i != primary: clients[i].presentation_tabs = View.tabs(snapshot, slot + 1)

func family_of(id: int) -> int:
	for i in families.size():
		if id in families[i].values(): return i
		if id < -1 and int((-2 - id) / 64) in families[i].values(): return i
	return -1

func slot_for(window_index: int) -> int:
	return assignments.get(window_index, window_index)

func _store_cameras() -> void:
	var cameras := {}
	for peer in clients.values():
		if not is_instance_valid(peer.host): continue
		if peer.host.layout_root.visible: peer.host.workspace_view.save_navigation()
		for tab in peer.host.workspace_layout.tabs:
			if tab.has("navigation"): cameras[int(tab.id)] = tab.navigation.duplicate(true)
	for peer in clients.values():
		peer.subtab_cameras.merge(cameras, true)

func select_subtab(window: Window, family: int, slot: int) -> void:
	if switching_session: return
	if family < 0 or family >= families.size() or slot < 0 or slot >= slot_count: return
	var current: int = windows.find_key(window)
	var old := slot_for(current)
	if old != slot:
		_store_cameras()
		for i in windows:
			if slot_for(i) == slot:
				assignments[i] = old
				break
		assignments[current] = slot
		_read_layout()
		for peer in clients.values():
			peer.topology_signature = ""
			peer._refresh()
	select_family(family)

func slot_title(family: int, slot: int) -> String:
	var id := int(families[family].get(slot, -1))
	var title := "-"
	if id >= 0:
		for peer in clients.values():
			if not is_instance_valid(peer.host): continue
			for item in peer.host.get_tabs(true):
				if int(item.id) == id: return View.titled_label(family, slot, str(item.title))
		for tab in clients[primary].connection.topology.tabs:
			if int(tab.id) == id: title = str(tab.title)
	return View.titled_label(family, slot, title)

func select_family(index: int) -> void:
	if index < 0 or index >= families.size(): return
	active = index
	_refresh_slots()

func view_id(family: int, slot: int) -> int:
	var row: Dictionary = families[family]
	if row.has(slot): return row[slot]
	return View.empty_id(int(row.values()[0]), slot)

func _refresh_slots() -> void:
	if switching_session or families.is_empty(): return
	for i in windows:
		var peer: Node = clients[i]
		var window: Window = windows[i]
		var label := preload("res://scenes/MonitorTitle.gd").watch(window)
		label.assigned_screen = screens[i] if i < screens.size() else screens[0]
		label.arrangement_index = i
		label.subtab = View.label(active, slot_for(i))
		label.refresh()
		if not peer.connection.session_view_ready(workspace): continue
		var tab := view_id(active, slot_for(i))
		if is_instance_valid(peer.host):
			peer.host.layout_root.show()
			if peer.host.workspace_layout.active != tab and not peer.host.workspace_layout.tab(tab).is_empty():
				peer.host.select_workspace(tab, true)
			peer.host.workspace_view.tab_bar._queue_refresh()

func _topology_changed() -> bool:
	if app != null and _topology_generation >= 0 and app._display_topology_generation != _topology_generation:
		return true
	var current: Array = app.current_display_topology() if app != null else []
	return current != _topology

func _process(_delta: float) -> void:
	if stopping: return
	if app != null and _topology_generation >= 0 and app._display_topology_generation != _topology_generation:
		stop(true)
		return
	var now := Time.get_ticks_msec()
	if now >= next_inventory_check and _topology_changed():
		stop(true)
		return
	if starting or transferring: return
	if not switching_session and now < next_inventory_check: return
	next_inventory_check = now + 150
	_follow_windows()
	if switching_session:
		_update_session()
		return
	var snapshot: Dictionary = clients[primary].connection.topology.get("workspace_state", {})
	var changed := int(snapshot.get("revision", -1)) != last_revision
	if changed: _read_layout()
	if families.is_empty(): return
	for i in windows:
		var peer: Node = clients[i]
		if not is_instance_valid(peer.host) or not peer.connection.session_view_ready(workspace): continue
		var tab := view_id(active, slot_for(i))
		if peer.host.workspace_layout.active != tab:
			changed = true
		elif tab >= 0 and Desktop.owner_of(peer.host) == peer:
			_fit_reassigned_tab(peer.host, tab)
	if changed: _refresh_slots()

## Swapping slots moves the group's size claim with the tab. A different
## device keeps its claim until input arrives in the receiving window.
func _fit_reassigned_tab(host: Node, tab: int) -> void:
	var backend = host.session_backend
	if backend.size_owner(tab) != "other" or not backend.fit_main_view: return
	if backend.drives_area(tab) or backend.work_pending(): return
	for peer in clients.values():
		if not is_instance_valid(peer.host) or peer.host == host or Desktop.owner_of(peer.host) != peer: continue
		if not peer.connection.session_view_ready(workspace) or peer.host.workspace_layout.active == tab: continue
		if peer.host.session_backend.size_owner(tab) == "self":
			backend.claim_area(host, [tab])
			return

func dock_window_at(point: Vector2, floating: Window) -> Window:
	var top := DisplayServer.get_window_at_screen_position(Vector2i(point))
	var candidates := windows.values()
	candidates.reverse()
	for window: Window in candidates:
		if window.visible and window.get_window_id() == top: return window
	# The panel being carried can be the topmost native window.
	if top == floating.get_window_id() or app.scripted_pointer:
		for window: Window in candidates:
			if window.visible and window.mode != Window.MODE_MINIMIZED and Rect2i(window.position, window.size).has_point(Vector2i(point)):
				return window
	return null

func _return_panels(window: Window) -> void:
	if not window.has_meta(&"list_dock_space"): return
	var from: Control = window.get_meta(&"list_dock_space")
	from.show_preview({})
	var dest := preload("res://scenes/ListDockSpace.gd").for_window(windows[primary])
	for panel: Control in from.panels.duplicate():
		var side: String = panel.side
		panel.clear_dock_preview()
		panel.transfer_to(dest)
		if not side.is_empty() and not dest.dock_default(panel, side): panel.dialog.float_native()

func arrange() -> void:
	if starting or stopping: return
	if is_instance_valid(dialog) and not dialog.is_queued_for_deletion():
		dialog.grab_focus()
		return
	dialog = preload("res://scenes/SubtabArrangement.gd").new()
	dialog.group = self
	dialog.host = clients[primary].host
	dialog.open_on(windows[primary])

func destination(pane: Control, pointer: Vector2) -> int:
	var hit: Node = app._window_at(pointer)
	if not is_instance_valid(hit): return -1
	if hit.get_window() == pane.get_window() and hit.workspace_layout.active == hit.workspace_layout.containing(pane.key): return -1
	var index: Variant = windows.find_key(hit.get_window())
	if index == null or not hit.workspace_view.viewport_content_rect().has_point(Screen.into(hit.workspace_view, pointer)): return -1
	return slot_for(index)

func created_tab(peer: Node, pane: int) -> void:
	var index: Variant = clients.find_key(peer)
	if index == null or stopping: return
	var slot := slot_for(index)
	if slot > 0:
		var reply: Dictionary = await peer.connection.request_action("regroup", {"pane": PaneAddress.key(pane), "subtab": slot + 1})
		if reply.get("type") == "error":
			push_warning(str(reply.message))
			return
	if stopping: return
	await clients[primary].connection.request_action("sync")
	if stopping: return
	_read_layout()
	var state: Dictionary = clients[primary].connection.topology
	var family := family_of(peer.pane_tab(state, pane))
	if family >= 0: select_family(family)

func drop_group(host: Node, key: String, target: int, anchor: int, placement: Dictionary, live: Node2D, receiver: Node) -> void:
	await move_group(host, key, target, placement, anchor)
	if is_instance_valid(live): live.finish()
	if is_instance_valid(receiver) and receiver.get_window().has_focus() and receiver.workspace_layout.containing(key) == receiver.workspace_layout.active:
		receiver.focus_pane(key)

func move_group(host: Node, key: String, target: int, placement := {}, anchor := -1) -> void:
	if transferring or stopping or switching_session: return
	var source: int = windows.find_key(host.get_window())
	var source_tab: int = host.workspace_layout.containing(key)
	if anchor == -1: anchor = source_tab
	var family := family_of(anchor)
	if family < 0: return
	_store_cameras()
	var before := {}
	before[target] = view_id(family, target)
	if family_of(source_tab) == family: before[slot_for(source)] = source_tab
	transferring = true
	var request := {"pane": key, "tab": anchor, "subtab": target + 1}
	if not placement.is_empty(): request.placement = placement
	var reply: Dictionary = await clients[source].connection.request_action("regroup", request)
	if not stopping and reply.get("type") != "error":
		# The full topology can arrive before the action reply. Only request a
		# sync when the primary still shows the pane at its previous location.
		var owner: Node = clients[primary].connection
		var destination := int(reply.tab)
		var full_revision: int = owner.topology_received_revision
		var current_revision := int(owner.topology.get("workspace_revision", -1))
		var presented_tab: int = clients[primary].pane_tab(owner.topology, PaneAddress.id(key))
		if source_tab == destination or full_revision != current_revision or presented_tab != destination:
			await owner.request_action("sync")
			if stopping:
				transferring = false
				return
		_read_layout()
		var arrived := family_of(int(reply.tab))
		if arrived >= 0: active = arrived
		if not families.is_empty():
			for slot in before:
				var next := view_id(active, slot)
				var camera: Dictionary = clients[primary].subtab_cameras.get(before[slot], {})
				if next != before[slot] and not camera.is_empty():
					for peer in clients.values(): peer.subtab_cameras[next] = camera.duplicate(true)
	elif not stopping: push_warning(str(reply.message))
	transferring = false
	if stopping: return
	for i in clients:
		var tab := -1 if families.is_empty() else view_id(active, slot_for(i))
		clients[i]._refresh(tab)
	_refresh_slots()

func stop(topology_changed := false) -> void:
	if stopping: return
	stopping = true
	if not topology_changed:
		while transferring: await get_tree().process_frame
	_store_cameras()
	if is_instance_valid(dialog): dialog.queue_free()
	for i in windows:
		var window: Window = windows[i]
		if not is_instance_valid(window): continue
		window.remove_meta(&"monitor_subtabs")
		if i != primary:
			clients[i].presentation_tabs.clear()
			_return_panels(window)
			window.hide()
		else:
			var label := preload("res://scenes/MonitorTitle.gd").watch(window)
			label.arrangement_index = -1
			label.subtab = ""
			label.refresh()
	queue_free()
	var peer: Node = clients[primary]
	peer.topology_signature = ""
	peer._refresh.call_deferred()
	if is_instance_valid(app):
		app.recover_window_reachability()
