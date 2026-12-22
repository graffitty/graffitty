extends RefCounted

const DesktopView := preload("res://scenes/remote/DesktopPresentation.gd")
## Presentation routing for drags onto the Sessions panel. Regroup/transfer
## validation and process ownership stay on the server.
##
## Holding over a session swaps the window to it in one frame, once it can
## draw; the view it replaces stays connected. Federated/mobile clients use a
## temporary preview presentation during the hover and switch their federated
## transport to the destination once the drop completes.
const ScreenSpace := preload("res://scenes/ScreenSpace.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const SessionsList := preload("res://scenes/session/SessionsList.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")


static func _source_peer(app: Node, source: Node, tab_id := -1) -> Node:
	if not is_instance_valid(source) or not "session_backend" in source or source.session_backend == null: return null
	if not source.session_backend.is_remote or not "connection" in source.session_backend: return null
	var connection: Node = source.session_backend.connection
	if not is_instance_valid(connection): return null
	if "owners" in connection:
		var id := tab_id
		if id < 0: id = int(app.drag.get("id", source.workspace_layout.active if source.get("workspace_layout") != null else -1))
		return connection.owners.get(id, connection.selected)
	return connection


static func _is_federated(source: Node) -> bool:
	if not is_instance_valid(source): return false
	var owner: Node = DesktopView.owner_of(source)
	return is_instance_valid(owner) and owner.get("federated") == true


static func _desktop_swap(app: Node, source: Node) -> bool:
	return app.opens_windows() and is_instance_valid(source) and not _is_federated(source)


static func _same_session(peer: Node, session: String) -> bool:
	if not is_instance_valid(peer) or session.is_empty(): return false
	if session == peer.workspace: return true
	if "available_sessions" in peer:
		for row in peer.available_sessions:
			var sid := str(row.get("id", ""))
			var sname := str(row.get("name", ""))
			if (sid == peer.workspace or sname == peer.workspace) and (sid == session or sname == session):
				return true
	return false


static func hit(app: Node, point: Vector2, source: Node, tab_id := -1) -> Dictionary:
	for panel in app.get_tree().get_nodes_in_group("panel_window"):
		if panel.mod_name != "sessions" or not is_instance_valid(panel.view): continue
		var view: Control = panel.view
		if not view.is_visible_in_tree() or not ScreenSpace.shown(view).has_point(point): continue
		if DisplayServer.get_name() != "headless" and not app.scripted_pointer and app.opens_windows():
			var window_id := DisplayServer.get_window_at_screen_position(Vector2i(point))
			var carried_window: bool = app.drag.get("window_drag", false) and window_id == source.get_window().get_window_id()
			if window_id != view.get_window().get_window_id() and not carried_window: continue
		var local := ScreenSpace.into(view, point)
		var groups: Array = app.mods.get_meta(&"session_groups", [])
		for group in groups:
			for row in group.sessions:
				var key := "session-%s-%s" % [group.id, row.id]
				if view.hit_rect(key).has_point(local): return {"server": group.id, "session": row.id, "key": key}
			for key in ["server-" + group.id, "new-" + group.id, "empty-" + group.id]:
				if view.hit_rect(key).has_point(local): return {"server": group.id, "session": "", "key": key}
		# Blank list space creates on the source server, never on another server.
		if view.hit_rect("list").has_point(local):
			var peer := _source_peer(app, source, tab_id)
			if is_instance_valid(peer) and peer.connected:
				return {"server": SessionsList.group_id(peer), "session": "", "key": "list"}
		return {"server": "", "session": "", "key": ""}
	return {}


static func update(app: Node, point: Vector2) -> bool:
	var target := hit(app, point, app.drag.source, int(app.drag.get("id", -1))) if DesktopView.client_of(app.drag.source) != null else {}
	if target.is_empty():
		app.drag.erase("session_drop")
		app.drag.erase("session_hover")
		app.set_meta(&"session_drag_wanted", null)
		publish(app, {})
		return false
	var source: Node = app.drag.source
	var peer := _source_peer(app, source)
	var valid: bool = is_instance_valid(peer) and peer.connected and target.server == SessionsList.group_id(peer)
	app._clear_drop_hints()
	app._hover_tab(null, -1)
	if is_instance_valid(app.drag_preview): app.drag_preview.hide()
	if app.drag.kind == "tab": app.drag.strip.set_drag_external(true)
	app.drag.mode = app.DragMode.BLOCKED
	app.drag.target = null
	if not valid:
		app.drag.erase("session_drop")
		publish(app, {})
		return true
	if app.drag.get("window_drag", false):
		app.drag.window_drag = false
		app.drag.strip.window_drag = false
	app.drag.session_drop = target
	publish(app, target)
	var identity: String = target.server + "\n" + target.session
	if app.drag.get("session_hover", "") != identity:
		app.drag.session_hover = identity
		app.set_meta(&"session_drag_wanted", null)
		if not target.session.is_empty(): app.schedule_drag_hover()
	elif not target.session.is_empty() and app.drag.get("hover_ready", false):
		# This attaches a presentation, not a shell or a transcript process.
		var window := stage(app, source)
		var client := presentation(app, source, target.session)
		app.set_meta(&"session_drag_wanted", client)
		# A session still connecting has nothing to draw; settle() swaps it in.
		if is_instance_valid(client.host): reveal(app, window, client)
	return true


static func publish(app: Node, target: Dictionary) -> void:
	var text := JSON.stringify(target)
	if app.get_meta(&"session_drop_hint", "") == text: return
	app.set_meta(&"session_drop_hint", text)
	if app.mods != null and app.mods.host != null:
		app.mods.host.publish("sessions_drop", text)


static func presentation(app: Node, source: Node, session: String) -> Node:
	var peer := _source_peer(app, source)
	if _same_session(peer, session): return DesktopView.owner_of(source)
	for candidate in app.session_hosts():
		if not is_instance_valid(candidate) or not app._compatible_shared_hosts(source, candidate): continue
		var owner: Node = DesktopView.owner_of(candidate)
		if owner.get("federated") == true: continue
		var view: RefCounted = app.desktop_presentation(owner)
		if not view.parked and candidate.get_window() != source.get_window(): continue
		if _same_session(candidate.session_backend.connection, session): return owner
	var previews: Array = app.get_meta(&"session_drag_presentations", [])
	for client in previews:
		if is_instance_valid(client) and str(client.settings.get("workspace", client.settings.get("initial_session", ""))) == session:
			return client
	var client: Node = load("res://scenes/remote/RemoteClient.gd").new()
	var federated := _is_federated(source)
	if federated:
		client.set_meta(&"federated_drag_preview", true)
		client.settings = {
			"url": peer.url,
			"token": peer.token,
			"initial_session": session,
			"startup_world": source.current_plugin,
			"capabilities": {"require_workspace": true},
		}
		client.connection.namespace_ids = peer.namespace_ids
	else:
		client.settings = DesktopView.owner_of(source).settings.duplicate(true)
		if client.settings.get("shared_local", false): client.settings.workspace = session
		else: client.settings.initial_session = session
		client.settings.get_or_add("capabilities", {}).erase("new_session")
		client.settings.capabilities.require_workspace = true
		if not client.settings.get("shared_local", false):
			client.settings.url = peer.url
			client.settings.token = peer.token
		client.local_return = DesktopView.owner_of(source).local_return
	client.managed = true
	client.server_epoch = peer.epoch
	client.connection.epoch = peer.epoch
	client.connection.local_ids = peer.local_ids
	var window := stage(app, source)
	previews.append(client)
	app.set_meta(&"session_drag_presentations", previews)
	# Deferred: the client is still building its host when it reports one.
	client.host_ready.connect(func(): settle.call_deferred(app, window, client), CONNECT_ONE_SHOT)
	window.add_child(client)
	return client


## The window whose view a dragged-over session replaces.
static func stage(app: Node, source: Node) -> Window:
	var origin: Node = app.get_meta(&"session_drag_origin", DesktopView.owner_of(source))
	app.set_meta(&"session_drag_origin", origin)
	var view: RefCounted = app.desktop_presentation(origin)
	return view.window if view.parked else origin.get_window()


## A newly connected session takes the window only while it is still the one
## held; otherwise it waits off screen like every other retained session.
static func settle(app: Node, window: Window, client: Node) -> void:
	if not is_instance_valid(client) or not is_instance_valid(client.host) or not is_instance_valid(window): return
	if app.has_meta(&"session_drag_wanted") and app.get_meta(&"session_drag_wanted") == client: reveal(app, window, client)
	else: app.desktop_presentation(client).park(client, true)


static func reveal(app: Node, window: Window, client: Node) -> void:
	for candidate in app.hosts.duplicate():
		var owner := DesktopView.client_of(candidate)
		if owner != null and owner != client and candidate.get_window() == window:
			app.desktop_presentation(owner).park(owner, true)
	var view: RefCounted = app.desktop_presentation(client)
	if view.parked:
		view.restore(window)
	if app.mods != null: app.mods.queue_refresh()


static func _dispose_preview(app: Node, preview: Node) -> void:
	if not is_instance_valid(preview): return
	if is_instance_valid(preview.host):
		app.hosts.erase(preview.host)
	var kept_views: Array = []
	for view in app.desktop_presentations:
		if view.client != preview: kept_views.append(view)
	app.desktop_presentations = kept_views
	if is_instance_valid(preview.connection):
		preview.connection.disconnect_remote()
	preview.queue_free()


static func _restore_federated_origin(app: Node, origin: Node, window: Window, refresh := false) -> void:
	if not is_instance_valid(origin): return
	for candidate in app.hosts.duplicate():
		var owner := DesktopView.client_of(candidate)
		if owner != null and owner != origin and candidate.get_window() == window:
			app.desktop_presentation(owner).park(owner, true)
	var view: RefCounted = app.desktop_presentation(origin)
	if view.parked:
		view.restore(window, refresh)
	var origin_host: Variant = origin.get("host")
	if is_instance_valid(origin_host) and "workspace_view" in origin_host and origin_host.workspace_view != null and origin_host.workspace_view.mobile_pointer != null:
		origin_host.workspace_view.mobile_pointer.gestures.cancel()


static func clear(app: Node, keep: Node = null) -> void:
	publish(app, {})
	var keep_owner: Node = DesktopView.owner_of(keep) if is_instance_valid(keep) and not ("connection" in keep) else keep
	var origin: Node = app.get_meta(&"session_drag_origin") if app.has_meta(&"session_drag_origin") else null
	app.remove_meta(&"session_drag_origin")
	var previews: Array = app.get_meta(&"session_drag_presentations", [])
	# Retain desktop session presentations for subsequent switching; temporary
	# federated previews are disposed once the drag settles or cancels.
	app.set_meta(&"session_drag_presentations", [])
	app.set_meta(&"session_drag_wanted", null)
	if is_instance_valid(origin) and not is_instance_valid(keep_owner):
		if origin.get("federated") == true:
			var view: RefCounted = app.desktop_presentation(origin)
			var window: Window = view.window if view.parked else origin.get_window()
			_restore_federated_origin(app, origin, window, false)
		else:
			app.present_desktop_client(origin, false)
	for preview in previews:
		if is_instance_valid(preview) and preview != keep_owner and preview.get_meta(&"federated_drag_preview", false):
			_dispose_preview(app, preview)


## After a tab or pane drops directly into a hover-opened federated preview
## (tab bar or merge into a tab), switch the federated transport to that
## destination session, restore the federated presentation, and free the preview.
static func settle_federated_preview(app: Node, source: Node, target: Node, peer: Node, focus_wire := -1, moved := true) -> void:
	if not is_instance_valid(source) or not is_instance_valid(target): return
	var preview: Node = DesktopView.owner_of(target)
	if not is_instance_valid(preview) or not preview.get_meta(&"federated_drag_preview", false): return
	var origin: Node = DesktopView.owner_of(source)
	var window: Window = target.get_window()
	if not moved:
		_restore_federated_origin(app, origin, window, false)
		_dispose_preview(app, preview)
		if app.mods != null: app.mods.queue_refresh()
		return
	var pending_until := Time.get_ticks_msec() + 5000
	while is_instance_valid(target) and target.session_backend.work_pending() and Time.get_ticks_msec() < pending_until:
		await app.get_tree().process_frame
	var target_workspace := str(preview.connection.workspace) if is_instance_valid(preview.connection) else ""
	var locked := is_instance_valid(origin) and "transferring" in origin
	if locked:
		origin.transferring = true
		origin.applying = true
	if is_instance_valid(peer) and peer.connected and not target_workspace.is_empty() and not _same_session(peer, target_workspace):
		if focus_wire >= 0 and is_instance_valid(source):
			source.set_meta("session_switch_focus", focus_wire)
		var switched: Dictionary = await peer.request_action("session_switch", {"name": target_workspace})
		if switched.get("type") == "error":
			push_warning(str(switched.get("message", "Could not switch session")))
		else:
			var ready_by := Time.get_ticks_msec() + 10000
			while is_instance_valid(peer) and peer.connected and not peer.session_view_ready(target_workspace) and Time.get_ticks_msec() < ready_by:
				await app.get_tree().process_frame
	_restore_federated_origin(app, origin, window, false)
	_dispose_preview(app, preview)
	_release_single_window(app, origin, peer, locked)


static func finish(app: Node) -> void:
	var state: Dictionary = app.drag.duplicate()
	var source: Node = state.source
	var destination: Dictionary = state.session_drop
	var client: Node = null
	if _desktop_swap(app, source) and not destination.session.is_empty():
		client = presentation(app, source, destination.session)
	elif _is_federated(source):
		for candidate in app.hosts:
			var owner: Node = DesktopView.owner_of(candidate)
			if is_instance_valid(owner) and owner.get_meta(&"federated_drag_preview", false):
				client = owner
				break
	app._end_drag(client)
	commit.call_deferred(app, state, client)


static func commit(app: Node, state: Dictionary, client: Node) -> void:
	var source: Node = state.source
	if not is_instance_valid(source): return
	if not _desktop_swap(app, source):
		await _commit_single_window(app, state, client)
		return
	var window := stage(app, source)
	app.remove_meta(&"session_drag_origin")
	var id: int = state.id
	var key: String = state.get("pane", "")
	var rectangles: Dictionary = state.get("rectangles", {})
	if state.session_drop.session.is_empty():
		if state.kind == "pane" and Layout.keys(source.workspace_layout.tab(id).tree).size() > state.get("keys", []).size():
			if not await app.move_pane(source, source, key, -1, "", "right", true, rectangles): return
			id = source.workspace_layout.containing(key)
		var response: Dictionary = await app._transfer_tab(source, id)
		app._finish_transfer(DesktopView.owner_of(source))
		if response.get("type") == "error":
			if id != state.id and is_instance_valid(source):
				await source.session_backend.connection.request_action("regroup", {"pane": key, "tab": state.id, "restore": true})
			return
		DesktopView.owner_of(source)._refresh()
		client = presentation(app, source, str(response.workspace))
		var ready_by := Time.get_ticks_msec() + 10000
		while is_instance_valid(client) and not is_instance_valid(client.host) and Time.get_ticks_msec() < ready_by:
			await app.get_tree().process_frame
		if is_instance_valid(client) and is_instance_valid(client.host): reveal(app, window, client)
		clear(app, client)
		return
	var deadline := Time.get_ticks_msec() + 10000
	while is_instance_valid(client) and (not client.connection.connected or not is_instance_valid(client.host)) and Time.get_ticks_msec() < deadline:
		await app.get_tree().process_frame
	if not is_instance_valid(client) or not client.connection.connected or not is_instance_valid(client.host): return
	reveal(app, window, client)
	clear(app, client)
	var target: Node = client.host
	if state.kind == "tab":
		if source != target: await app.move_workspace(source, target, id)
	else: await app.move_pane(source, target, key, -1, "", "right", true, rectangles)
	if is_instance_valid(target): target.get_window().grab_focus()


## Single-window and federated clients hold one connection per server: transfer
## on that peer and switch it to the destination session, then restore the
## federated presentation and dispose any hover preview.
static func _commit_single_window(app: Node, state: Dictionary, preview: Node = null) -> void:
	var source: Node = state.source
	var id: int = state.id
	var key: String = state.get("pane", "")
	var rectangles: Dictionary = state.get("rectangles", {})
	var owner: Node = DesktopView.owner_of(source)
	var window: Window = preview.host.get_window() if is_instance_valid(preview) and is_instance_valid(preview.host) else stage(app, source)
	app.remove_meta(&"session_drag_origin")
	var peer := _source_peer(app, source, id)
	if not is_instance_valid(peer) or not peer.connected:
		_restore_federated_origin(app, owner, window, false)
		_dispose_preview(app, preview)
		return
	var destination := str(state.session_drop.get("session", ""))
	if _same_session(peer, destination):
		_restore_federated_origin(app, owner, window, false)
		_dispose_preview(app, preview)
		var current_tab: Dictionary = source.workspace_layout.tab(id)
		if state.kind == "pane" and not current_tab.is_empty() and Layout.keys(current_tab.tree).size() > state.get("keys", []).size():
			await app.move_pane(source, source, key, -1, "", "right", true, rectangles)
		return
	var source_tab: Dictionary = source.workspace_layout.tab(id)
	if source_tab.is_empty():
		_restore_federated_origin(app, owner, window, false)
		_dispose_preview(app, preview)
		return
	if state.kind == "pane" and Layout.keys(source_tab.tree).size() > state.get("keys", []).size():
		if not await app.move_pane(source, source, key, -1, "", "right", true, rectangles):
			_restore_federated_origin(app, owner, window, false)
			_dispose_preview(app, preview)
			return
		if not is_instance_valid(source):
			_dispose_preview(app, preview)
			return
		id = source.workspace_layout.containing(key)
		peer = _source_peer(app, source, id)
		if id < 0 or not is_instance_valid(peer) or not peer.connected:
			_restore_federated_origin(app, owner, window, false)
			_dispose_preview(app, preview)
			return
		source_tab = source.workspace_layout.tab(id)
	var pending_until := Time.get_ticks_msec() + 10000
	while is_instance_valid(source) and source.session_backend.work_pending() and Time.get_ticks_msec() < pending_until:
		await app.get_tree().process_frame
	if not is_instance_valid(source) or source.session_backend.work_pending() or not is_instance_valid(peer) or not peer.connected:
		_restore_federated_origin(app, owner, window, false)
		_dispose_preview(app, preview)
		return
	var focus_wire := -1
	if state.kind == "pane" and not key.is_empty():
		focus_wire = peer.wire_id(PaneAddress.id(key))
	else:
		var tab_keys: Array = Layout.keys(source_tab.get("tree", {}))
		if not tab_keys.is_empty(): focus_wire = peer.wire_id(PaneAddress.id(str(tab_keys[0])))
	var locked := is_instance_valid(owner) and "transferring" in owner
	if locked:
		if owner.transferring:
			_restore_federated_origin(app, owner, window, false)
			_dispose_preview(app, preview)
			return
		owner.transferring = true
		owner.applying = true
	var request := {"tab": id}
	if not destination.is_empty(): request.destination = destination
	var response: Dictionary = await peer.request_action("session_transfer", request)
	if response.get("type") == "error":
		var message := str(response.get("message", "Tab transfer failed"))
		if id != state.id and is_instance_valid(source) and is_instance_valid(peer) and peer.connected:
			await peer.request_action("regroup", {"pane": key, "tab": state.id, "restore": true})
		if message != "Source and destination sessions are identical":
			push_warning(message)
		_restore_federated_origin(app, owner, window, false)
		_dispose_preview(app, preview)
		_release_single_window(app, owner, peer, locked)
		return
	var target_workspace := str(response.get("workspace", destination))
	if not target_workspace.is_empty() and is_instance_valid(peer) and peer.connected:
		if focus_wire >= 0 and is_instance_valid(source):
			source.set_meta("session_switch_focus", focus_wire)
		var switched: Dictionary = await peer.request_action("session_switch", {"name": target_workspace})
		if switched.get("type") == "error":
			push_warning(str(switched.get("message", "Could not switch session")))
		else:
			var ready_by := Time.get_ticks_msec() + 10000
			while is_instance_valid(peer) and peer.connected and not peer.session_view_ready(target_workspace) and Time.get_ticks_msec() < ready_by:
				await app.get_tree().process_frame
	_restore_federated_origin(app, owner, window, false)
	_dispose_preview(app, preview)
	_release_single_window(app, owner, peer, locked)


static func _release_single_window(app: Node, owner: Node, peer: Node, locked: bool) -> void:
	if locked and is_instance_valid(owner):
		owner.transferring = false
		owner.applying = false
		owner.topology_signature = ""
		owner.workspace_signature = ""
		if "switching_peer" in owner and owner.switching_peer == peer:
			owner.switching_topology_generation = -1
		if owner.connection.connected: owner._refresh()
	if app.mods != null: app.mods.queue_refresh()
