extends Node

const RemoteBackend := preload("res://scenes/session/RemoteSessionBackend.gd")
const DesktopView := preload("res://scenes/remote/DesktopPresentation.gd")

const PaneAddress := preload("res://scenes/PaneAddress.gd")
## Version-1 checkpoint import/export translates presentations into owner actions.
## The Checkpoints menu lists saved history directly, like tmux-restore-agents.
signal history_changed
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const Badge := preload("res://scenes/AgentStatusBadge.gd")
const HISTORY_REFRESH_SECONDS := 60.0
## How often the selected server is compared with the one `history` lists.
const SELECTION_CHECK_SECONDS := 0.5
## The server runs its CLI for at most 120 s per checkpoint request.
const SERVER_TIMEOUT_MSEC := 130000
var application: Node
## Saved checkpoints per tag, newest first: {path, saved_at, windows, tabs, panes},
## as listed by the selected server (`history_connection`).
var history: Dictionary = {"manual": [], "auto": []}
## The connection whose server `history` came from; command-line restores go to it.
var history_connection: Node
## Every connected server's history, in window order, for the Resume menus:
## `{connection, local, label, history: {manual, auto}}`. Mobile lists only
## remote servers. A menu restore goes to the entry's own `connection`.
var machines: Array[Dictionary] = []
signal _machine_listed
var _history_loading := false
var _history_labels := ""
var _history_clock := Timer.new()
var _selection_clock := Timer.new()
var worker: Thread
var document: Dictionary = { }
var importing := false
var restored_ids: Dictionary = {}
var restored_tabs: Dictionary = {}
## The session each saved window was restored into, in saved order. Only the
## first has a window.
var restored_sessions: Array = []
var startup_loaded := false
var busy := false
var capturing := false
## The last reason an import step failed, for the restore receipt.
var failure := ""


static func encode(value: Variant) -> Variant:
	if value is Vector2:
		return { "vec2": [value.x, value.y] }
	if value is Rect2:
		return { "rect2": [value.position.x, value.position.y, value.size.x, value.size.y] }
	if value is Dictionary:
		var result := { }
		for key in value:
			result[key] = encode(value[key])
		return result
	if value is Array:
		return value.map(encode)
	return value


static func decode(value: Variant) -> Variant:
	if value is Dictionary:
		if value.has("vec2"):
			return Vector2(float(value.vec2[0]), float(value.vec2[1]))
		if value.has("rect2"):
			var r: Array = value.rect2
			return Rect2(float(r[0]), float(r[1]), float(r[2]), float(r[3]))
		var result := { }
		for key in value:
			result[key] = decode(value[key])
		return result
	if value is Array:
		return value.map(decode)
	return value


func capture() -> Dictionary:
	if busy or capturing:
		return { "error": { "message": "Checkpoint action already in progress" } }
	capturing = true
	var response := await _capture_windows()
	capturing = false
	return response


func _capture_windows() -> Dictionary:
	var windows: Array = []
	for host in application.hosts.duplicate():
		if not is_instance_valid(host):
			return {"error": {"message": "Window closed while saving the checkpoint"}}
		var panes: Array = []
		# Unvisited terminal replicas need not contain an OSC 7 checkpoint yet.
		# Obtain process state from the owner, then add this frontend's presentation.
		var owned := {}
		var browsers := {}
		for definition in host.get_terminal_tabs():
			var id := int(definition.id)
			if not owned.has(id):
				# A native window can present tabs from several session owners.
				var checkpoint := await _ask_owner(host, id, owned, browsers)
				if checkpoint.has("error"):
					return checkpoint
			if not owned.has(id):
				return {"error": {"message": "Pane closed while saving the checkpoint"}}
			panes.append(owned[id].duplicate(true))
		# Only self-owned chromiums outlive every terminal of a window, and
		# restore reopens chromiums through one, so such a window is not saved.
		if panes.is_empty():
			continue
		# A chromium is saved as its pages and profile, not its page state.
		var chromiums: Array = []
		var terminals := {}
		for pane in panes:
			if not pane.has("filetree"):
				terminals[int(pane.id)] = true
		for tab in host.workspace_layout.tabs:
			for key in Layout.keys(tab.tree):
				var id := PaneAddress.id(key)
				if not host.chromiums.has(id):
					continue
				if not browsers.has(id):
					return {"error": {"message": "Pane closed while saving the checkpoint"}}
				var chromium: Dictionary = browsers[id].duplicate(true)
				# It reopens through its owner only when that terminal is saved here too.
				if chromium.get("owner") != null and not terminals.has(int(chromium.owner)):
					chromium.owner = null
				chromiums.append(chromium)
		var window: Window = host.get_window()
		windows.append(
			{
				"tabs": encode(host.workspace_layout.tabs),
				"panes": panes,
				"active": host.workspace_layout.active,
				"plugin": host.current_plugin,
				"position": [window.position.x, window.position.y],
				"size": [window.size.x, window.size.y],
				"mode": window.mode,
				"graph": graph_checkpoint(host.session_backend.connection.topology.get("graph", {}), panes),
				"chromiums": chromiums,
			}
		)
	if windows.is_empty():
		return { "error": { "message": "No terminal layout to save" } }
	return { "result": { "version": 1, "windows": windows } }


## A connection can be freed while a call waits on it, when its window closes
## or its session is killed.
##
## Godot then silently drops that call and every caller awaiting it, which
## would leave a save or restore waiting forever.
##
## So this long-lived node runs the call apart and stops waiting on a freed
## connection, answering `closed` instead. It resumes as soon as the reply
## lands; each frame in the tree it also checks the connection still exists.
func _guarded(connection: Node, call: Callable, closed: Dictionary) -> Dictionary:
	var state := {"done": false, "value": closed}
	var waker := RefCounted.new()
	waker.add_user_signal("settled")
	var run := func():
		state.value = await call.call()
		state.done = true
		waker.emit_signal("settled")
	run.call()
	if state.done: return state.value
	if not is_instance_valid(connection): return closed
	var pending_connection := weakref(connection) as WeakRef
	var check := func():
		if pending_connection.get_ref() == null: waker.emit_signal("settled")
	var tree := get_tree() if is_inside_tree() else null
	if tree != null: tree.process_frame.connect(check)
	await Signal(waker, "settled")
	if tree != null and tree.process_frame.is_connected(check): tree.process_frame.disconnect(check)
	return state.value if state.done else closed


func _remote(connection: Node, id: int, method: String, params: Dictionary) -> Dictionary:
	return await _guarded(connection, func(): return await connection.remote_call(id, method, params),
		{"error": {"code": "remote_error", "message": "Session connection closed"}})


## An owner checkpoint lists every pane and chromium of its session.
func _ask_owner(host: Node, id: int, owned: Dictionary, browsers: Dictionary) -> Dictionary:
	var checkpoint: Dictionary = await _remote(host.session_backend.connection,
		id, "session.capture", {"layout": true})
	if checkpoint.has("error"):
		return checkpoint
	if not is_instance_valid(host):
		return {"error": {"message": "Window closed while saving the checkpoint"}}
	var transport := _transport(host.session_backend.connection, id)
	for window in checkpoint.result.windows:
		for pane in window.panes:
			_local_ids(pane, transport)
			owned[int(pane.id)] = pane
		for chromium in window.chromiums:
			_local_ids(chromium, transport)
			browsers[int(chromium.id)] = chromium
	return checkpoint


## The transport that answered for `id`: a federated connection's owner of it.
static func _transport(connection: Object, id: int) -> Object:
	var owners: Variant = connection.get("owners")
	if owners is Dictionary:
		return owners.get(id, connection.get("selected"))
	return connection


## A capture names panes by the server's numeric IDs, which the reply mapping
## leaves alone. A namespaced transport (several servers, or a managed remote)
## shows them under local IDs, as its topology does. Map them, or every pane of
## the window would read as closed.
static func _local_ids(entry: Dictionary, transport: Object) -> void:
	if transport == null or not transport.has_method("local_id"):
		return
	for field in ["id", "spawned_by", "owner"]:
		if entry.get(field) != null:
			entry[field] = transport.local_id(int(entry[field]))
	if entry.get("filetree") is Dictionary and entry.filetree.get("owner") != null:
		entry.filetree.owner = transport.local_id(int(entry.filetree.owner))


static func graph_checkpoint(graph: Dictionary, panes: Array) -> Dictionary:
	var keys: Array = panes.map(func(pane): return PaneAddress.key(int(pane.id)))
	var nodes: Array = []
	for node in graph.get("nodes", []):
		if node.get("node") in keys:
			nodes.append({"node": node.node, "manifest": node.get("manifest", {"inputs": [], "outputs": []}).duplicate(true)})
	var edges: Array = graph.get("edges", []).filter(func(edge): return edge.from in keys and edge.to in keys).duplicate(true)
	for edge in edges: edge.erase("revision")
	# A stopped provider can lose its advertised ports while retaining its links.
	for node in nodes:
		for edge in edges:
			if edge.to == node.node and not node.manifest.inputs.any(func(port): return port.id == edge.to_port):
				node.manifest.inputs.append({"id": edge.to_port})
			if edge.from == node.node and not node.manifest.outputs.any(func(port): return port.id == edge.from_port):
				var mode := "turn_completed" if edge.get("turn_completed", false) else ("send" if edge.get("send", false) else "read")
				node.manifest.outputs.append({"id": edge.from_port, "mode": mode})
	return {"nodes": nodes, "edges": edges, "run_messages": int(graph.get("limits", {}).get("run_messages", 10000))}


## Start the restore a window was opened for: `--restore-checkpoint=` in its
## launch arguments (`application.restore_checkpoint`), or in the app's
## command line for the first window.
func prepare_startup(host: Node) -> void:
	var client: Node = DesktopView.owner_of(host)
	var args: Variant = client.get("launch_args") if client != null else null
	if args == null:
		if startup_loaded:
			return
		startup_loaded = true
		args = OS.get_cmdline_user_args()
	else:
		# Restore once, not again when this window's host is rebuilt.
		client.launch_args = PackedStringArray(Array(args).filter(func(arg): return not str(arg).begins_with("--restore-checkpoint=")))
	for arg in args:
		if arg.begins_with("--restore-checkpoint="):
			var path: String = arg.trim_prefix("--restore-checkpoint=")
			var parsed = JSON.parse_string(FileAccess.get_file_as_string(path))
			if (
				not parsed is Dictionary or parsed.get("version") != 1
				or not parsed.get("windows") is Array or parsed.windows.is_empty()
				or not parsed.windows.all(func(window): return window is Dictionary and window.get("chromiums") is Array)
			):
				if parsed is Dictionary and parsed.get("receipt") is String:
					document = {"receipt": parsed.receipt}
				_abort_import("Invalid checkpoint")
				return
			document = parsed
			importing = true
			_import_shared.call_deferred(host)
			return


static func spawn_options(pane: Dictionary) -> Dictionary:
	var options := {}
	if not str(pane.get("cwd", "")).is_empty(): options.cwd = str(pane.cwd)
	if pane.get("shell") is Dictionary:
		options.shell = pane.shell.program
		options.args = pane.shell.args
		options.login = pane.shell.login
	if pane.has("restore_shell"):
		if pane.get("shell") is Dictionary: options.checkpoint_shell = pane.shell
		options.erase("args")
		options.shell = str(pane.restore_shell)
		# Windows panes run PowerShell on their prepared script.
		if pane.get("restore_args") is Array:
			options.args = pane.restore_args.map(func(arg): return str(arg))
		options.login = false
		options.shell_integration = false
	return options

## The saved tab of every pane placed in one, by pane ID.
static func saved_tabs(saved_document: Dictionary) -> Dictionary:
	var tabs := {}
	for saved in saved_document.windows:
		for original in decode(saved.tabs):
			for key in Layout.keys(original.tree):
				tabs[PaneAddress.id(str(key))] = int(original.id)
	return tabs


## What a restored pane asks the server for so that `%N` still names it: its
## saved ID and, when it opens its tab, the tab's.
##
## The server keeps each one that nothing live has, and gives the others new
## IDs after `through`, the largest saved one.
##
## A checkpoint from outside the local history is only a layout, so its panes
## take new IDs.
static func saved_identity(saved_document: Dictionary, pane: Dictionary, opens_tab: bool) -> Dictionary:
	if not saved_document.get("keep_ids", false): return {}
	var identity := {"id": int(pane.id), "through": 0}
	for saved in saved_document.windows:
		for entry in saved.panes + saved.tabs:
			identity.through = maxi(identity.through, int(entry.id))
	var tab: Variant = saved_tabs(saved_document).get(int(pane.id))
	if opens_tab and tab != null: identity.tab = int(tab)
	return identity


func _tab_of(connection: Node, pane: int) -> int:
	for info in connection.topology.panes:
		if int(info.id) == pane: return int(info.tab)
	return -1


func _checked(connection: Node, kind: String, values: Dictionary) -> Dictionary:
	var response: Dictionary = await _guarded(connection, func(): return await connection.request_action(kind, values),
		{"type": "error", "message": "Session connection closed"})
	if response.get("type") == "error":
		failure = str(response.get("message", "Owner operation failed"))
		push_error("Checkpoint import: " + failure)
	return response


## A failed import reports its reason at once, instead of leaving the CLI
## waiting for a receipt that never arrives.
func _abort_import(message := "") -> void:
	if not message.is_empty():
		failure = message
		push_error("Checkpoint import: " + message)
	importing = false
	_receipt({"ok": false, "error": failure if not failure.is_empty() else "Checkpoint import failed"})
	document.clear()


func _receipt(result: Dictionary) -> void:
	if not document.has("receipt"):
		return
	var file := FileAccess.open(str(document.receipt), FileAccess.WRITE)
	if file != null:
		file.store_string(JSON.stringify(result))
		file.close()

func _import_shared(first: Node) -> void:
	var connection: Node = first.session_backend.connection
	var client: Node = DesktopView.owner_of(first)
	var seed: int = first.active_session_id if client.settings.get("restore_seed", false) else -1
	if not await _import_sessions(connection, seed, func(tabs): return await _split_session(first, tabs), client.settings):
		return
	_present_window(first, document.windows[0], func(id): return id)
	importing = false
	# Claim the shared main area after the restored window finishes layout.
	# Import suppresses resize claims. An existing client may also have
	# used its initial attach claim before the restore began.
	first.session_backend.claim_area(first)
	_receipt({"ok": true, "panes": restored_ids, "tabs": restored_tabs, "sessions": restored_sessions})
	document.clear()


## Recreate `document`'s panes, tabs, sessions, browsers and graph wiring on
## `connection`'s server. `seed`, when not -1, is the session's existing pane
## that becomes the first restored one. `split` moves tabs into a new session
## and returns its ID; `link_options` attaches to it. False after an abort.
func _import_sessions(connection: Node, seed: int, split: Callable, link_options: Dictionary) -> bool:
	var initial := true
	var homes := saved_tabs(document)
	# The first restored pane of each saved tab; later ones open beside it.
	var openers := {}
	for saved in document.windows:
		for pane in saved.panes:
			if pane.has("filetree"): continue
			var id: int
			var home: Variant = homes.get(int(pane.id))
			if initial and seed >= 0:
				id = seed
				if home != null: restored_tabs[home] = _tab_of(connection, seed)
			else:
				# Each pane opens in its own tab at once, under its saved IDs:
				# gathering single-pane tabs afterwards could not keep a tab's ID.
				var joins: bool = home != null and openers.has(home)
				var request := {"kind": "pane" if joins else "tab", "spawn": spawn_options(pane)}
				if joins: request.session = openers[home]
				request.merge(saved_identity(document, pane, not joins))
				var created := await _checked(connection, "create", request)
				if created.get("type") == "error": _abort_import(); return false
				id = int(created.created)
				if not joins and home != null: restored_tabs[home] = int(created.tab)
			if home != null and not openers.has(home): openers[home] = id
			initial = false
			restored_ids[int(pane.id)] = id
			await _remote(connection, id, "window.set_title", {"title": str(pane.get("title", ""))})
			if pane.has("font_size"):
				await _checked(connection, "font_size", {"session": id, "size": int(pane.font_size), "remember": false})
	# Filetrees are fresh connected Neovim panes, opened only after their owners.
	for saved in document.windows:
		for pane in saved.panes:
			if not pane.has("filetree"): continue
			var owner := int(restored_ids[int(pane.filetree.owner)])
			var toggle := {"root": str(pane.filetree.root)}
			if document.get("keep_ids", false): toggle.pane_id = int(pane.id)
			var reply: Dictionary = await _remote(connection, owner, "filetree.toggle", toggle)
			if reply.has("error"):
				_abort_import(str(reply.error.get("message", "Filetree failed to open")))
				return false
			var id := PaneAddress.id(str(reply.result.pane))
			restored_ids[int(pane.id)] = id
			await _remote(connection, id, "window.set_title", {"title": str(pane.get("title", ""))})
			if pane.has("font_size"):
				await _checked(connection, "font_size", {"session": id, "size": int(pane.font_size), "remember": false})
	await _checked(connection, "sync", {})
	# A chromium joins its owner's session, and a tab moves to another window
	# only together with its chromiums' owners.
	#
	# Chromiums therefore open once the windows have split; a window holding them
	# completes its tabs then.
	for saved in document.windows:
		for original in decode(saved.tabs):
			var keys: Array = Layout.keys(original.tree).filter(func(key): return restored_ids.has(PaneAddress.id(key)))
			if keys.is_empty(): continue
			var first_id := int(restored_ids[PaneAddress.id(str(keys[0]))])
			var id := _tab_of(connection, first_id)
			restored_tabs[int(original.id)] = id
			for key in keys.slice(1):
				var target := int(restored_ids[PaneAddress.id(str(key))])
				if _tab_of(connection, target) == id: continue
				var reply := await _checked(connection, "regroup", {"pane": PaneAddress.key(target), "tab": id})
				if reply.get("type") == "error": _abort_import(); return false
			await _checked(connection, "sync", {})
			if saved.chromiums.is_empty() and not await _complete_tab(connection, first_id, saved, original):
				_abort_import(); return false
	await _checked(connection, "sync", {})
	var order: Array = []
	for saved in document.windows:
		for tab in saved.tabs:
			if restored_tabs.has(int(tab.id)): order.append(int(restored_tabs[int(tab.id)]))
	var reordered := await _checked(connection, "workspace_edit", {"expected_revision": int(connection.topology.workspace_revision),
		"edit": {"op": "reorder", "tabs": order}})
	if reordered.get("type") == "error": _abort_import(); return false
	await _checked(connection, "sync", {})
	# Only the first saved session gets a window. Every later one becomes a
	# running session without a window, reachable from the Sessions menu: its
	# tabs move into a new session, and a connection that shows nothing
	# finishes it there (chromiums, layout, graph wiring).
	var links: Array = [connection]
	var hidden: Array = []
	restored_sessions = [str(connection.workspace)]
	for saved in document.windows.slice(1):
		var tabs: Array = []
		for tab in saved.tabs:
			if restored_tabs.has(int(tab.id)): tabs.append(int(restored_tabs[int(tab.id)]))
		var session: String = await split.call(tabs)
		var link: Node = null if session.is_empty() else await _session_link(link_options, session)
		if link == null:
			_close_links(hidden)
			_abort_import("could not restore a saved session")
			return false
		hidden.append(link)
		links.append(link)
		restored_sessions.append(session)
	for i in links.size():
		if not await _open_chromiums(links[i], document.windows[i]):
			_close_links(hidden)
			_abort_import(); return false
	var ids := {}
	for old in restored_ids: ids[PaneAddress.key(int(old))] = PaneAddress.key(int(restored_ids[old]))
	for i in links.size():
		var saved: Dictionary = document.windows[i]
		var spawned: Array = []
		for pane in saved.panes:
			if pane.get("spawned_by") != null and restored_ids.has(int(pane.id)) and restored_ids.has(int(pane.spawned_by)):
				spawned.append({"pane": int(pane.id), "spawned_by": int(pane.spawned_by), "dies_with_parent": bool(pane.get("dies_with_parent", false))})
		if saved.has("graph") or not spawned.is_empty():
			var graph: Variant = saved.graph.duplicate(true) if saved.has("graph") else null
			if graph is Dictionary and graph.has("run_messages"): graph.run_messages = int(graph.run_messages)
			var reply := await _checked(links[i], "restore_graph", {"graph": graph, "ids": ids, "spawned": spawned})
			if reply.get("type") == "error":
				_close_links(hidden)
				_abort_import(); return false
		if i > 0 or not link_options.get("shared_local", false):
			# The owner remembers which tab a windowless session shows first.
			await _checked(links[i], "sync", {})
			var shown := await _checked(links[i], "workspace_edit", {"expected_revision": int(links[i].topology.workspace_revision),
				"edit": {"op": "activate", "tab": int(restored_tabs[int(saved.active)])}})
			if shown.get("type") == "error":
				_close_links(hidden)
				_abort_import(); return false
	_close_links(hidden)
	return true


## Show restored `saved` in `first`: its world, navigation, active tab and
## window frame. `local_tab` maps a server tab ID to `first`'s own.
func _present_window(first: Node, saved: Dictionary, local_tab: Callable) -> void:
	first.switch_world(str(saved.get("plugin", "")))
	# Navigation belongs to this frontend, not the owner's tiling schema.
	for tab in saved.tabs:
		if tab.has("navigation"):
			first.workspace_layout.tab(int(local_tab.call(int(restored_tabs[int(tab.id)]))))["navigation"] = tab.navigation.duplicate(true)
	var active := int(local_tab.call(int(restored_tabs[int(saved.active)])))
	first.select_workspace(active, true)
	var window: Window = first.get_window()
	preload("res://scenes/NativeWindowFrame.gd").resize_window(window, Vector2i(int(saved.size[0]), int(saved.size[1])))
	preload("res://scenes/NativeWindowFrame.gd").move_window(window, Vector2i(int(saved.position[0]), int(saved.position[1])))
	window.mode = int(saved.get("mode", Window.MODE_WINDOWED))
	first._refresh_workspace_layout()
	first.workspace_view.restore_navigation(active)
	first.workspace_view._apply_navigation()


## Move a saved session's restored tabs out of the restore window into one
## new session that no window shows. Returns its ID, or "" on failure.
func _split_session(first: Node, tabs: Array) -> String:
	if not is_instance_valid(first) or not is_instance_valid(first.session_backend):
		return ""
	var client: Node = DesktopView.owner_of(first)
	var backend := first.session_backend as RemoteBackend
	if backend == null: return ""
	var connection: Node = backend.connection
	var still_attached := func() -> bool:
		return is_instance_valid(first) and is_instance_valid(client) and is_instance_valid(connection) \
			and first.session_backend == backend and backend.connection == connection and DesktopView.owner_of(first) == client
	var deadline := Time.get_ticks_msec() + 10000
	while true:
		if not still_attached.call(): return ""
		if not backend.work_pending(): break
		if Time.get_ticks_msec() >= deadline: return ""
		await get_tree().process_frame
	# The window drops the moved tabs once, from the topology after the last move.
	client.transferring = true
	client.applying = true
	var session := ""
	for tab in tabs:
		var request := {"tab": int(tab)}
		if not session.is_empty(): request.destination = session
		var moved := await _checked(connection, "session_transfer", request)
		if moved.get("type") == "error" or not still_attached.call():
			session = ""
			break
		session = str(moved.workspace)
	if is_instance_valid(client): application._finish_transfer(client)
	return session


## A connection to `session` that presents nothing, for finishing its restore.
## `options` are a local window's settings, or a remote server's
## {"url", "token"}: the server the restore runs on.
func _session_link(options: Dictionary, session: String) -> Node:
	var link: Node = preload("res://scenes/remote/RemoteConnection.gd").new()
	link.presents = false
	add_child(link)
	if options.get("shared_local", false):
		var shared: Dictionary = options.duplicate(true)
		shared.workspace = session
		var capabilities: Dictionary = shared.get_or_add("capabilities", {})
		for field in ["new_session", "workspace_fallback", "saved"]: capabilities.erase(field)
		capabilities.require_workspace = true
		link.connect_shared(shared)
	else:
		# A network connection selects its session after authenticating.
		link.preferred_session = session
		link.connect_remote(str(options.get("url", "")), str(options.get("token", "")))
	var attached := func() -> bool: return link.connected and str(link.workspace) == session
	var deadline := Time.get_ticks_msec() + 10000
	while not attached.call() and link.enabled and Time.get_ticks_msec() < deadline:
		await get_tree().process_frame
	if not attached.call():
		failure = "could not attach to a restored session"
		_close_links([link])
		return null
	await _checked(link, "sync", {})
	return link


func _close_links(links: Array) -> void:
	for link in links:
		if is_instance_valid(link):
			link.disconnect_remote()
			link.queue_free()

## Lay out a saved tab and set its title once all of its panes exist.
## The caller is any terminal of the tab's session.
func _complete_tab(connection: Node, caller: int, saved: Dictionary, original: Dictionary) -> bool:
	var id := int(restored_tabs[int(original.id)])
	var group: Dictionary = preload("res://scenes/session/ServerWorkspace.gd").map_value(original, func(old): return restored_ids[int(old)])
	group.id = id
	var layout := preload("res://scenes/session/ServerWorkspace.gd").encode_tab(group)
	var settings := {"area": original.get("area", [0, 34, int(saved.size[0]), maxi(1, int(saved.size[1]) - 34)])}
	var reply := await _checked(connection, "workspace_edit", {"expected_revision": int(connection.topology.workspace_revision),
		"edit": {"op": "tab", "tab": id, "layout": layout, "settings": settings}})
	if reply.get("type") == "error": return false
	if not str(original.get("title", "")).is_empty():
		await _remote(connection, caller, "tab.set_title", {"id": id, "title": str(original.title)})
	return true


## A window's chromiums open on its own connection, through their owner or
## the window's first terminal, then take their places in its saved tabs.
func _open_chromiums(connection: Node, saved: Dictionary) -> bool:
	if saved.chromiums.is_empty(): return true
	var creator := -1
	for pane in saved.panes:
		if creator < 0 and not pane.has("filetree"): creator = int(restored_ids[int(pane.id)])
	# Template copies go first: a template can be a profile that another
	# saved chromium reopens and locks.
	var chromiums: Array = saved.chromiums.filter(func(chromium): return chromium.get("profile_template") != null)
	chromiums.append_array(saved.chromiums.filter(func(chromium): return chromium.get("profile_template") == null))
	var opened := {}
	for chromium in chromiums:
		var owner := creator if chromium.get("owner") == null else int(restored_ids[int(chromium.owner)])
		var id := await _open_chromium(connection, owner, chromium)
		if id < 0: return false
		restored_ids[int(chromium.id)] = id
		opened[PaneAddress.key(int(chromium.id))] = true
	await _checked(connection, "sync", {})
	var tabs: Array = decode(saved.tabs)
	for original in tabs:
		# A browser-only move leaves the owner in place. A tab of only
		# chromiums is new: its first chromium's move creates it.
		var tab: Variant = restored_tabs.get(int(original.id))
		for key in Layout.keys(original.tree).filter(func(key): return opened.has(key)):
			var move := {"pane": PaneAddress.key(int(restored_ids[PaneAddress.id(key)])), "tab": tab, "browser_only": true}
			if tab == null and document.get("keep_ids", false): move.new_tab = int(original.id)
			var reply := await _checked(connection, "regroup", move)
			if reply.get("type") == "error": return false
			tab = int(reply.tab)
		restored_tabs[int(original.id)] = tab
	# Opening a chromium in its owner's tab disturbed that layout too.
	for original in tabs:
		await _checked(connection, "sync", {})
		if not await _complete_tab(connection, creator, saved, original): return false
	await _checked(connection, "sync", {})
	var reply := await _checked(connection, "workspace_edit", {"expected_revision": int(connection.topology.workspace_revision),
		"edit": {"op": "reorder", "tabs": saved.tabs.map(func(tab): return int(restored_tabs[int(tab.id)]))}})
	return reply.get("type") != "error"


## Reopen the saved Chromium pages with fresh page state.
## Use temporary storage if the saved profile is missing or held by
## a live Chromium instance.
func _open_chromium(connection: Node, owner: int, saved: Dictionary) -> int:
	var urls: Array = saved.urls
	var params := {"url": str(urls[0])}
	if document.get("keep_ids", false):
		params.id = int(saved.id)
		var through := int(saved.id)
		for window in document.windows:
			for chromium in window.chromiums:
				through = maxi(through, int(chromium.id))
		params.through = through
	for field in ["profile", "profile_template"]:
		if saved.get(field) != null: params[field] = str(saved[field])
	var reply: Dictionary = await _remote(connection, owner, "chromium.create", params)
	if reply.has("error") and (params.has("profile_template") or not str(params.get("profile", "")).is_empty()):
		push_warning("Checkpoint import: %s; reopening the chromium with a temporary profile" % str(reply.error.get("message", "")))
		params.erase("profile_template")
		params.profile = ""
		reply = await _remote(connection, owner, "chromium.create", params)
	if reply.has("error"):
		failure = str(reply.error.get("message", "Chromium failed to open"))
		push_error("Checkpoint import: " + failure)
		return -1
	var key := str(reply.result.chromium)
	# Commands queue until the browser is ready, as for a restart. A new tab
	# becomes selected, so the first page, the saved selection, is reselected.
	for url in urls.slice(1):
		await _remote(connection, owner, "chromium.command", {"chromium": key, "action": "tab-new", "args": {"url": str(url)}})
	if urls.size() > 1:
		await _remote(connection, owner, "chromium.command", {"chromium": key, "action": "tab-select", "args": {"chromium_id": 1}})
	if not str(saved.get("title", "")).is_empty():
		await _remote(connection, owner, "chromium.set_title", {"chromium": key, "title": str(saved.title)})
	return PaneAddress.id(key)


func finish_host(host: Node, saved: Dictionary) -> void:
	# Reapply saved presentation through the owner, retaining the live session.
	host.switch_world(str(saved.get("plugin", "")))
	for pane in saved.panes:
		var id := int(pane.id)
		if pane.has("font_size"):
			host.session_backend.connection.send_action("font_size", id, {"size": int(pane.font_size), "remember": false})
	for group in decode(saved.tabs):
		var current: Dictionary = host.workspace_layout.tab(int(group.id))
		if not current.is_empty():
			current.tree = group.tree
			current.focused = group.focused
	host.select_workspace(int(saved.active), true)
	host.session_backend.commit_workspace(host)


## Mobile lists remote servers' histories too; it has no local one.
func _ready() -> void:
	_history_clock.wait_time = HISTORY_REFRESH_SECONDS
	_history_clock.autostart = true
	_history_clock.timeout.connect(refresh_history)
	add_child(_history_clock)
	_selection_clock.wait_time = SELECTION_CHECK_SECONDS
	_selection_clock.autostart = true
	_selection_clock.timeout.connect(_check_selection)
	add_child(_selection_clock)
	refresh_history()


## Directly under Sessions: Save checkpoint, then
## one submenu per tag listing every saved checkpoint as "<age> ago, N
## sessions, N tabs, N panes".
##
## Restored sessions appear in Sessions without changing the current window.
func menu_entries() -> Array[Dictionary]:
	var entries: Array[Dictionary] = [
		{ "label": "Sessions::Save checkpoint", "action": "SaveCheckpoint" },
	]
	var now := Time.get_unix_time_from_system()
	# A session transfer or a closed window frees its connection before the
	# next listing; list a machine only while some window still reaches it.
	var shown: Array[Dictionary] = []
	for machine in machines:
		if _machine_connection(machine) != null: shown.append(machine)
	var names := machine_menu_names(shown)
	for item in [["manual", "Resume manual checkpoint"], ["auto", "Resume auto checkpoint"]]:
		var tag: String = item[0]
		var prefix: String = "Sessions::" + item[1] + "::"
		if shown.is_empty():
			entries.append({ "label": prefix + "No checkpoints", "command_line": false, "action": Callable(), "enabled": func(_h): return false })
			continue
		for index in shown.size():
			var machine: Dictionary = shown[index]
			var under: String = prefix + names[index] + "::"
			var saved: Array = machine.history.get(tag, [])
			if saved.is_empty():
				entries.append({ "label": under + "No checkpoints", "command_line": false, "action": Callable(), "enabled": func(_h): return false })
				continue
			for checkpoint in saved:
				var path := str(checkpoint.path)
				entries.append({
					"label": under + describe_checkpoint(checkpoint, now),
					"literal_label": true,
					"command_line": false,
					# Resolved on click: the menu can outlive the connection it listed.
					"action": func(h): restore_on(h, _machine_connection(machine), tag, path),
				})
	return entries


## The connection that listed `machine`, else another window's connection to
## the same running server (url, token and epoch). Null once none is left.
func _machine_connection(machine: Dictionary) -> Node:
	var listed: Variant = machine.get("connection")
	if is_instance_valid(listed): return listed
	var server: Variant = machine.get("server")
	if not server is Dictionary or str(server.get("epoch", "")) == "": return null
	for target in save_targets():
		if server_identity(target.connection) == server: return target.connection
	return null


## What `same_server` compares, kept with a listing that can outlive its connection.
static func server_identity(connection: Node) -> Dictionary:
	var epoch: Variant = connection.get("epoch")
	return {"url": str(connection.url), "token": str(connection.get("token")), "epoch": "" if epoch == null else str(epoch)}


## One submenu name per machine: "This Computer" (translated by the menu),
## else the server's name. A repeated name gets " (2)", " (3)", …
func machine_menu_names(listed: Array[Dictionary]) -> Array[String]:
	var names: Array[String] = []
	for machine in listed:
		var base: String = "This Computer" if machine.get("local", false) else str(machine.get("label", "?")).replace("::", ":")
		var name := base
		var copy := 1
		while name in names:
			copy += 1
			name = "%s (%d)" % [base, copy]
		names.append(name)
	return names


## Restore `path` from the machine the user chose in the menu. A missing or
## disconnected machine restores nothing; it never falls back to another server.
func restore_on(host: Node, connection: Node, tag: String, path: String) -> void:
	await menu_action(host, {"action": "RestoreCheckpoint", "tag": tag, "checkpoint": path, "connection": connection})


## Saved checkpoints newest first across `tag` ("manual", "auto", or "" for both).
func ordered_history(tag := "") -> Array[Dictionary]:
	var tags: Array = [tag] if tag in ["manual", "auto"] else ["manual", "auto"]
	var items: Array[Dictionary] = []
	for current in tags:
		for item in history.get(current, []):
			if item is Dictionary and item.has("path"):
				var copy: Dictionary = item.duplicate()
				copy["tag"] = current
				items.append(copy)
	if tags.size() > 1:
		items.sort_custom(func(a, b):
			var ta := float(a.get("saved_at", 0.0))
			var tb := float(b.get("saved_at", 0.0))
			if ta != tb:
				return ta > tb
			return str(a.get("tag", "")) == "manual" and str(b.get("tag", "")) != "manual")
	return items


## "4 sessions, 20 tabs, 20 panes": summary without elapsed time, for save confirmation.
func describe_checkpoint_counts(checkpoint: Dictionary) -> String:
	return tr("%d sessions, %d tabs, %d panes, %d agents") % [
		int(checkpoint.get("windows", 0)),
		int(checkpoint.get("tabs", 0)),
		int(checkpoint.get("panes", 0)),
		int(checkpoint.get("agents", 0)),
	]


## "52d ago, 4 sessions, 20 tabs, 20 panes": a Graffitty window is a session.
func describe_checkpoint(checkpoint: Dictionary, now: float) -> String:
	# A checkpoint file written by hand can have no save time.
	var saved_at: Variant = checkpoint.get("saved_at")
	return tr("%s ago, %d sessions, %d tabs, %d panes, %d agents") % [
		Badge.elapsed(now - float(saved_at if saved_at != null else now)),
		int(checkpoint.get("windows", 0)), int(checkpoint.get("tabs", 0)), int(checkpoint.get("panes", 0)),
		int(checkpoint.get("agents", 0)),
	]


## The window whose server checkpoints are saved on, listed from and
## restored from: the focused window, else the newest one.
func selected_host() -> Node:
	var chosen: Node = null
	if application == null: return chosen
	for host in application.hosts:
		if not is_instance_valid(host) or host.is_queued_for_deletion(): continue
		chosen = host
		if host.is_inside_tree() and host.get_window().has_focus(): break
	return chosen


## Re-read both histories from the selected server; rebuild menus only when
## the visible labels change (a minute passing, a save, a trimmed history, or
## another server selected).
func refresh_history() -> void:
	if _history_loading: return
	_history_loading = true
	var listed: Array[Dictionary] = []
	var pending := [0]
	for target in save_targets():
		var machine := {"connection": target.connection, "server": server_identity(target.connection), "local": target.local, "label": target.label, "history": {"manual": [], "auto": []}}
		listed.append(machine)
		pending[0] += 1
		_list_machine(machine, pending)
	while pending[0] > 0: await _machine_listed
	_history_loading = false
	var live: Array[Dictionary] = []
	for machine in listed:
		if is_instance_valid(machine.connection): live.append(machine)
	_history_loaded(live)


## Ask one machine for its history; an error or a lost server lists nothing.
func _list_machine(machine: Dictionary, pending: Array) -> void:
	var connection: Node = machine.connection
	var reply: Dictionary = await _guarded(connection, func(): return await connection.request_action("checkpoint_info", {"history_only": true}, SERVER_TIMEOUT_MSEC), {})
	machine.history = listed_history(reply)
	pending[0] -= 1
	_machine_listed.emit()


## `checkpoint_info`'s lists; an error lists nothing.
static func listed_history(reply: Dictionary) -> Dictionary:
	var result := {}
	for tag in ["manual", "auto"]:
		var listed: Variant = reply.get(tag) if reply.get("type") != "error" else null
		result[tag] = (listed if listed is Array else []).filter(func(item): return item is Dictionary and item.get("path") is String)
	return result


## `listed` holds every machine's history. `history` is the selected
## window's server, for the command line.
func _history_loaded(listed: Array[Dictionary]) -> void:
	machines = listed
	var selected := server_connection(selected_host())
	var chosen: Variant = null
	for machine in machines:
		if same_server(machine.connection, selected): chosen = machine
	history_connection = chosen.connection if chosen != null else null
	history = (chosen.history if chosen != null else {"manual": [], "auto": []}).duplicate()
	var now := Time.get_unix_time_from_system()
	var labels := str(history_connection.get_instance_id() if history_connection != null else 0) + "\n"
	var names := machine_menu_names(machines)
	for index in machines.size():
		labels += "@" + names[index] + "\n"
		for tag in ["manual", "auto"]:
			for checkpoint in machines[index].history[tag]:
				labels += tag + ":" + str(checkpoint.path) + ":" + describe_checkpoint(checkpoint, now) + "\n"
	if labels == _history_labels: return
	_history_labels = labels
	history_changed.emit()


## Another window took focus, or a server connected or left: list again.
func _check_selection() -> void:
	if _history_loading: return
	var listed := machines.map(func(machine): return machine.connection)
	var connected := save_targets().map(func(target): return target.connection)
	var selected := server_connection(selected_host())
	# A closed window can free the previous connection between refreshes.
	var moved := is_instance_valid(selected) != is_instance_valid(history_connection)
	if is_instance_valid(selected) and is_instance_valid(history_connection):
		moved = not same_server(selected, history_connection)
	if moved or listed != connected:
		refresh_history()


## Whether `a` and `b` reach the same running server with the same
## credentials: one address, one server epoch (a restarted server has a new
## one) and one token.
static func same_server(a: Node, b: Node) -> bool:
	return (
		is_instance_valid(a) and is_instance_valid(b)
		and (a == b or (a.get("epoch") != null and str(a.get("epoch")) != ""))
		and str(a.url) == str(b.url) and str(a.get("token")) == str(b.get("token"))
		and str(a.get("epoch")) == str(b.get("epoch"))
	)


## A world name the server keeps: at most 100 bytes, no control characters
## (Rust `char::is_control`: U+0000-U+001F and U+007F-U+009F).
static func shown_plugin(plugin: String) -> bool:
	if plugin.to_utf8_buffer().size() > 100: return false
	for i in plugin.length():
		var code := plugin.unicode_at(i)
		if code < 0x20 or (code >= 0x7f and code <= 0x9f): return false
	return true


## A save target: a connected server, once, in window order. Mobile has no
## local server or CLI, so it lists remote servers only.
func save_targets() -> Array[Dictionary]:
	var targets: Array[Dictionary] = []
	for host in _presentation_hosts():
		var connection := server_connection(host)
		if connection == null or targets.any(func(target): return same_server(target.connection, connection)): continue
		var local := _is_local(connection)
		if local and OS.has_feature("mobile"): continue
		targets.append({"connection": connection, "local": local, "label": tr("This Computer") if local else server_label(connection)})
	return targets


static func server_label(connection: Node) -> String:
	for name in [connection.get("display_name"), connection.get("server_alias"), connection.get("server_hostname"), connection.get("url")]:
		if name is String and not name.is_empty(): return name
	return "?"


static func _is_local(connection: Node) -> bool:
	return str(connection.get("url")).begins_with("shared://")


static func server_connection(host: Node) -> Node:
	if not is_instance_valid(host) or not "session_backend" in host or host.session_backend == null: return null
	var connection: Variant = host.session_backend.get("connection")
	if not (connection is Node and is_instance_valid(connection) and connection.get("connected") == true): return null
	return connection


## Every window's host, including parked desktop views.
func _presentation_hosts() -> Array:
	var result: Array = []
	if application == null: return result
	for host in application.hosts:
		if is_instance_valid(host): result.append(host)
	var views: Variant = application.get("desktop_presentations")
	for view in views if views is Array else []:
		if not view.parked or not is_instance_valid(view.client): continue
		var host: Node = view.client.get("host")
		if is_instance_valid(host) and host not in result: result.append(host)
	return result


func _presentation_window(host: Node) -> Window:
	var client: Node = DesktopView.owner_of(host)
	var view: RefCounted = application.desktop_presentation(client) if is_instance_valid(client) and application.has_method("desktop_presentation") else null
	var window: Window = view.window if view != null and view.parked and is_instance_valid(view.window) else host.get_window()
	return window if is_instance_valid(window) else null


## `checkpoint_save`'s `shown`: how this client shows `connection`'s
## sessions. Tab ids are the server's; the server fits them to its capture.
static func shown_windows(hosts: Array, connection: Node, window_of: Callable) -> Array:
	var windows := []
	for host in hosts:
		var own := server_connection(host)
		if not same_server(own, connection): continue
		var window: Window = window_of.call(host)
		if window == null: continue
		var tabs := []
		var navigation := {}
		for tab in host.workspace_layout.tabs:
			var wire := int(own.wire_id(int(tab.id)))
			if wire < 0: continue
			tabs.append(wire)
			if tab.get("navigation") is Dictionary:
				navigation[str(wire)] = encode(tab.navigation)
		if tabs.is_empty(): continue
		var shown := {"tabs": tabs, "position": [window.position.x, window.position.y],
			"size": [window.size.x, window.size.y], "mode": clampi(int(window.mode), 0, 4), "navigation": navigation}
		var active := int(host.workspace_layout.active)
		if active >= 0 and host.workspace_layout.tabs.any(func(tab): return int(tab.id) == active):
			shown.active = int(own.wire_id(active))
		# A world folder path can exceed what the server keeps.
		var plugin := str(host.get("current_plugin"))
		if not plugin.is_empty() and shown_plugin(plugin): shown.plugin = plugin
		windows.append(shown)
		if windows.size() >= 64: break
	return windows


## Save on `connection`: the server captures its sessions and replies with
## the file it wrote, `{receipt: {path, windows, tabs, panes, agents}}`.
func request_save(connection: Node) -> Dictionary:
	if busy or capturing: return {"type": "error", "message": "Checkpoint failed"}
	capturing = true
	var hosts := _presentation_hosts().filter(func(candidate): return same_server(server_connection(candidate), connection))
	var deadline := Time.get_ticks_msec() + 5000
	for candidate in hosts:
		while is_instance_valid(candidate) and candidate.session_backend != null and candidate.session_backend.work_pending() and Time.get_ticks_msec() < deadline:
			await get_tree().process_frame
	capturing = false
	if not is_instance_valid(connection) or not connection.connected:
		return {"type": "error", "message": "Server is not connected"}
	busy = true
	var shown := shown_windows(hosts.filter(is_instance_valid), connection, _presentation_window)
	var reply: Dictionary = await _guarded(connection, func(): return await connection.request_action("checkpoint_save", {"shown": shown}, SERVER_TIMEOUT_MSEC),
		{"type": "error", "message": "Session owner disconnected or timed out"})
	busy = false
	# A listed server's history gained a file: list again.
	var listed := (is_instance_valid(history_connection) and same_server(connection, history_connection)) \
		or machines.any(func(machine): return same_server(_machine_connection(machine), connection))
	if saved_receipt(reply) != null and listed: refresh_history()
	return reply


## The receipt of a successful `checkpoint_save` reply, else null.
static func saved_receipt(reply: Dictionary) -> Variant:
	var receipt: Variant = reply.get("receipt")
	return receipt if reply.get("type") == "ack" and receipt is Dictionary and receipt.get("path") is String else null


func save_on_server(host: Node, connection: Node) -> void:
	var reply := await request_save(connection)
	if not is_instance_valid(host): return
	var receipt: Variant = saved_receipt(reply)
	if receipt != null: show_saved_result(host, receipt)
	else: show_result(host, reply_error(reply))


static func reply_error(reply: Dictionary) -> String:
	var error: Variant = reply.get("error")
	if error is Dictionary and str(error.get("message", "")) != "": return str(error.message)
	return str(reply.get("message", "Checkpoint failed"))


## Save checkpoint: choose a connected server, see what its save would hold,
## then save there. One server still shows its preview.
func open_save_dialog(host: Node) -> void:
	if busy or capturing: return
	var targets := save_targets()
	if targets.is_empty():
		show_result(host, "Server is not connected")
		return
	save_form(host, targets).popup_centered()


## The Save form on `host`, counting the first of `targets`; not yet shown.
func save_form(host: Node, targets: Array[Dictionary]) -> ConfirmationDialog:
	var dialog := ConfirmationDialog.new()
	dialog.min_size = Vector2i(380, 0)
	host.localization.text(dialog, "Save checkpoint", [], "title")
	dialog.ok_button_text = tr("Save")
	dialog.cancel_button_text = tr("Cancel")
	var column := VBoxContainer.new()
	var heading := Label.new()
	host.localization.text(heading, "Server", [], "text")
	var servers := OptionButton.new()
	servers.name = "Servers"
	for target in targets: servers.add_item(target.label)
	var preview := Label.new()
	preview.name = "Preview"
	preview.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	var result := Label.new()
	result.name = "Result"
	result.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	for node in [heading, servers, preview, result]: column.add_child(node)
	dialog.add_child(column)
	# The receipt stays in the form; Cancel closes it.
	dialog.dialog_hide_on_ok = false
	host.add_child(dialog)
	# Every switch or save bumps this; replies for an older one are dropped.
	var generation := [0]
	var count := func(index: int):
		generation[0] += 1
		var asked: int = generation[0]
		result.text = ""
		preview.text = tr("Counting…")
		var reply: Dictionary = await targets[index].connection.request_action("checkpoint_info", {}, SERVER_TIMEOUT_MSEC)
		if not is_instance_valid(preview) or asked != generation[0]: return
		preview.text = preview_text(reply)
	servers.item_selected.connect(count)
	dialog.confirmed.connect(func():
		var target: Dictionary = targets[servers.selected]
		generation[0] += 1
		var asked: int = generation[0]
		dialog.get_ok_button().disabled = true
		servers.disabled = true
		result.text = tr("Saving…")
		var reply := await request_save(target.connection)
		if not is_instance_valid(result): return
		dialog.get_ok_button().disabled = false
		servers.disabled = false
		if asked == generation[0]: result.text = saved_text(target.label, reply))
	dialog.canceled.connect(dialog.queue_free)
	count.call(0)
	return dialog


## The Save form's receipt: the chosen server, then the file it wrote there.
func saved_text(server: String, reply: Dictionary) -> String:
	var receipt: Variant = saved_receipt(reply)
	if receipt == null: return "%s\n%s" % [server, tr(reply_error(reply))]
	return "\n".join([tr("Checkpoint saved"), server, describe_checkpoint_counts(receipt), str(receipt.path)])


## The Save form's preview from a `checkpoint_info` reply.
func preview_text(reply: Dictionary) -> String:
	if reply.get("type") != "ack": return tr(reply_error(reply))
	var preview: Variant = reply.get("preview")
	return describe_checkpoint_counts(preview) if preview is Dictionary else tr("unavailable")


func menu_action(host: Node, entry: Dictionary) -> void:
	if busy or capturing or importing:
		return
	if entry.action == "SaveCheckpoint":
		if entry.get("choose", false):
			open_save_dialog(host)
			return
		# The window's own server saves, local or remote.
		var own := server_connection(host)
		if own == null:
			show_result(host, "Server is not connected")
			return
		await save_on_server(host, own)
		return
	# A menu entry names its machine; the command line uses the selected one.
	var chosen: Variant = entry.get("connection") if entry.has("connection") else history_connection
	if not is_instance_valid(chosen) or not chosen.connected:
		show_result(host, "Server is not connected")
		return
	var connection: Node = chosen
	if not _is_local(connection):
		await _restore(host, connection, str(entry.get("tag", "manual")), str(entry.get("checkpoint", "")))
		return
	var args := PackedStringArray(["checkpoint"])
	# Restore on the owner without changing any open window's session.
	args.append_array(["restore", "--checkpoint", str(entry.get("checkpoint", "0"))])
	args.append_array(["--tag", str(entry.get("tag", "manual"))])
	busy = true
	worker = Thread.new()
	worker.start(
		func():
			var result: Dictionary = preload("res://graffitty/executables.gd").run_cli(args)
			_complete.call_deferred(host, int(result.code), str(result.output), str(result.errors)),
	)


func _complete(host: Node, code: int, output: String, errors: String) -> void:
	worker.wait_to_finish()
	worker = null
	busy = false
	if code != 0 and is_instance_valid(host):
		show_result(host, errors if not errors.strip_edges().is_empty() else output)


## Restore a checkpoint the selected server listed, on that server: its
## history holds `path`, and the server prepares it for its own processes.
func _restore(host: Node, connection: Node, tag: String, path: String) -> void:
	busy = true
	var reply: Dictionary = await _guarded(connection, func(): return await connection.request_action("checkpoint_restore", {"tag": tag, "path": path}, SERVER_TIMEOUT_MSEC),
		{"type": "error", "message": "Session owner disconnected or timed out"})
	busy = false
	var prepared: Variant = reply.get("document")
	if reply.get("type") == "error" or not prepared is Dictionary:
		if is_instance_valid(host): show_result(host, str(reply.get("message", "Could not restore the checkpoint")))
		return
	if not is_instance_valid(connection) or not is_instance_valid(host): return
	await restore_remote(host, connection, prepared)


## Import on a separate connection so the current selection stays put.
func restore_remote(source: Node, connection: Node, prepared: Dictionary) -> void:
	if (
		prepared.get("version") != 1 or not prepared.get("windows") is Array or prepared.windows.is_empty()
		or not prepared.windows.all(func(window): return window is Dictionary and window.get("chromiums") is Array and window.get("panes") is Array)
	):
		show_result(source, "Could not restore the checkpoint")
		return
	document = prepared.duplicate(true)
	# The receipt is a file on the server for its own CLI, not for this app.
	document.erase("receipt")
	restored_ids.clear()
	restored_tabs.clear()
	restored_sessions.clear()
	failure = ""
	importing = true
	var options := {"url": str(connection.url), "token": str(connection.token)}
	var link: Node = await _session_link(options, str(connection.workspace))
	var created := {}
	var owners: Array = document.windows[0].panes.filter(func(pane): return not pane.has("filetree"))
	if link != null:
		var request := {"name": "restore-" + Crypto.new().generate_random_bytes(12).hex_encode()}
		if not owners.is_empty():
			request.spawn = spawn_options(owners[0])
			var identity := saved_identity(document, owners[0], true)
			if not identity.is_empty(): request.saved = identity
		created = await _checked(link, "session_new", request)
	var session := str(created.get("id", ""))
	var seeded := func() -> bool:
		return is_instance_valid(link) and not session.is_empty() and str(link.workspace) == session and not link.topology.panes.is_empty()
	var deadline := Time.get_ticks_msec() + 10000
	while link != null and created.get("type") != "error" and not seeded.call() and Time.get_ticks_msec() < deadline:
		await get_tree().process_frame
	if not seeded.call():
		_fail_remote(source, [link])
		return
	var seed := int(link.topology.panes[0].id) if not owners.is_empty() else -1
	if not await _import_sessions(link, seed, func(tabs): return await _split_link(link, tabs), options):
		_fail_remote(source, [link])
		return
	_close_links([link])
	importing = false
	document.clear()


func _fail_remote(source: Node, links: Array) -> void:
	_close_links(links)
	importing = false
	document.clear()
	if is_instance_valid(source): show_result(source, "Could not restore the checkpoint")


## Move restored tabs on `connection` into one new session that no window
## shows. Returns its ID, or "" on failure.
func _split_link(connection: Node, tabs: Array) -> String:
	var session := ""
	for tab in tabs:
		var request := {"tab": int(tab)}
		if not session.is_empty(): request.destination = session
		var moved := await _checked(connection, "session_transfer", request)
		if moved.get("type") == "error" or not is_instance_valid(connection): return ""
		session = str(moved.workspace)
	return session


func format_saved_message(saved: Dictionary) -> String:
	var lines := PackedStringArray([tr("Checkpoint saved")])
	if saved.has("windows") or saved.has("tabs") or saved.has("panes"):
		lines.append(describe_checkpoint_counts(saved))
	var path := str(saved.get("path", ""))
	if not path.is_empty():
		lines.append(path)
	return "\n".join(lines)


func show_saved_result(host: Node, saved: Dictionary) -> void:
	var dialog := AcceptDialog.new()
	dialog.min_size = Vector2i(360, 0)
	host.localization.text(dialog, "Checkpoints", [], "title")
	dialog.dialog_text = format_saved_message(saved)
	host.add_child(dialog)
	dialog.confirmed.connect(dialog.queue_free)
	dialog.canceled.connect(dialog.queue_free)
	dialog.popup_centered()


func show_result(host: Node, message: String, args: Array = []) -> void:
	var dialog := AcceptDialog.new()
	dialog.min_size = Vector2i(360, 0)
	host.localization.text(dialog, "Checkpoints", [], "title")
	host.localization.text(dialog, message, args, "dialog_text")
	host.add_child(dialog)
	dialog.confirmed.connect(dialog.queue_free)
	dialog.canceled.connect(dialog.queue_free)
	dialog.popup_centered()


func _exit_tree() -> void:
	if worker != null:
		worker.wait_to_finish()
