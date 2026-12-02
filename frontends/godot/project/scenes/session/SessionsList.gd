extends RefCounted

const DesktopView := preload("res://scenes/remote/DesktopPresentation.gd")
## Presentation model only; server-provided named sessions remain authoritative.
const Authentication := preload("res://scenes/remote/ClientAuthentication.gd")
const Names := preload("res://scenes/remote/ConnectionName.gd")

static func icon_path(group: Dictionary) -> String:
	var platform := str(group.get("platform", ""))
	return "res://scenes/icons/%s.svg" % ("os-" + platform if platform in ["macos", "windows", "linux"] else "monitor")

## The Sessions group of `peer` in a window. A transient SSH tunnel groups by
## its saved profile, not by its local tunnel URL.
static func group_id(client: Node, connection: Node, peer: Node) -> String:
	if client != null and "settings" in client and client.settings.get("transient", false) and connection == peer:
		return Authentication.profile_url(client.settings)
	return peer.url

## Agent catalogs: one per connected transport scope (URL + epoch), including
## hostless parked clients. Scopes never merge like Sessions groups do, so each
## keeps `attached[session]`, the window to open instead of switching another,
## and `peers`, every connection whose catalog can update the scope.
static func agent_scopes(hosts: Array, parked_clients: Array = []) -> Array:
	var views: Array = []
	for host in _candidates(hosts):
		if not is_instance_valid(host) or host.is_queued_for_deletion() or not "session_backend" in host: continue
		var backend: RefCounted = host.session_backend
		if not backend.is_remote or not "connection" in backend or not is_instance_valid(backend.connection): continue
		var connection: Node = backend.connection
		for peer in connection.connections if "connections" in connection else [connection]:
			views.append([host, DesktopView.owner_of(host), connection, peer])
	for client in parked_clients: views.append([null, client, client.connection, client.connection])
	var scopes := {}
	for view in views:
		var host: Node = view[0]
		var client: Node = view[1]
		var peer: Node = view[3]
		if not is_instance_valid(peer) or not peer.connected: continue
		var key := group_id(client, view[2], peer)
		if key.is_empty(): continue
		var route := {"host": host, "peer": peer, "client": client if is_instance_valid(client) and client.get("federated") == false else null, "rank": _route_rank(host)}
		var scope := [peer.url, peer.epoch]
		if not scopes.has(scope):
			var local := key == "shared://local"
			scopes[scope] = route.merged({"id": key, "local": local, "connected": true, "attached": {}, "peers": [],
				"name": "This computer" if local else Names.display({"name": peer.display_name if "display_name" in peer else "", "hostname": peer.server_hostname if "server_hostname" in peer else "", "url": key})})
		var entry: Dictionary = scopes[scope]
		if peer not in entry.peers: entry.peers.append(peer)
		# Equal windows: the latest represents the scope, as in the Sessions list.
		if route.rank >= entry.rank: entry.merge(route, true)
		var session := str(peer.workspace)
		if not entry.attached.has(session) or route.rank >= entry.attached[session].rank: entry.attached[session] = route
	return scopes.values()

## Presented windows route first, then parked windows, then hostless parked clients.
static func _route_rank(host: Node) -> int:
	if not is_instance_valid(host): return 0
	return 1 if host.get("presentation_active") == false else 2

static func _candidates(hosts: Array) -> Array:
	var candidates := hosts.duplicate()
	for host in hosts:
		if not is_instance_valid(host): continue
		var client: Node = DesktopView.owner_of(host)
		if client != null and "local_return" in client and client.local_return != null and is_instance_valid(client.local_return.client):
			var parked: Node = client.local_return.client.host
			if parked not in candidates: candidates.append(parked)
	return candidates

## `hidden` hosts hold a session without any window showing it.
static func collect(hosts: Array, saved: Array, include_local := false, hidden: Array = [], parked_clients: Array = []) -> Array:
	var groups := {}
	for host in _candidates(hosts):
		if not is_instance_valid(host) or host.is_queued_for_deletion() or not "session_backend" in host: continue
		var backend: RefCounted = host.session_backend
		if not backend.is_remote or not "connection" in backend: continue
		var connection: Node = backend.connection
		if not is_instance_valid(connection): continue
		var client: Node = DesktopView.owner_of(host)
		var peers: Array = connection.connections if "connections" in connection else [connection]
		# A window showing several servers views one of them: its active tab's.
		var viewed: Node = connection
		if "owners" in connection:
			viewed = connection.owners.get(host.workspace_layout.active if host.get("workspace_layout") != null else -1, connection.selected)
		for peer in peers:
			if not is_instance_valid(peer): continue
			var key := group_id(client, connection, peer)
			if key.is_empty(): continue
			var local := key == "shared://local"
			if not groups.has(key):
				groups[key] = {"id": key, "local": local, "name": "This computer" if local else Names.display({"name": peer.display_name if "display_name" in peer else "", "hostname": peer.server_hostname if "server_hostname" in peer else "", "url": key}), "connected": false, "sessions": [], "peer": peer, "host": host}
			var group: Dictionary = groups[key]
			group.connected = group.connected or peer.connected
			if peer.connected or not group.has("platform"):
				group.platform = peer.server_platform if "server_platform" in peer else ""
			if not peer.connected: continue
			group.peer = peer
			group.host = host
			var desktop: Node = client if is_instance_valid(client) and "federated" in client and not client.federated else null
			group.client = desktop
			for value in peer.available_sessions:
				var session := str(value.id)
				var existing := -1
				for i in group.sessions.size():
					if group.sessions[i].id == session: existing = i
				var attached: bool = session == peer.workspace
				var label := preload("res://scenes/session/SessionLabel.gd").name_of(value)
				# Attached: a connection holds this session. Viewing: a window shows it
				# now; `viewers` are those windows, so each highlights only its own.
				var shown: bool = attached and peer == viewed and host not in hidden
				var row := {"id": session, "name": label, "peer": peer, "host": host, "client": desktop, "attached": attached, "viewing": shown, "viewers": [host] if shown else []}
				if existing < 0: group.sessions.append(row)
				else:
					var viewers: Array = group.sessions[existing].viewers + row.viewers
					if row.viewing or (attached and not group.sessions[existing].viewing): group.sessions[existing] = row
					group.sessions[existing].viewers = viewers
					group.sessions[existing].viewing = not viewers.is_empty()
	for client in parked_clients:
		var peer: Node = client.connection
		if not peer.connected: continue
		var key: String = Authentication.profile_url(client.settings) if client.settings.get("transient", false) else peer.url
		if groups.has(key) and groups[key].connected: continue
		var local := key == "shared://local"
		var rows := []
		for descriptor in peer.available_sessions:
			rows.append({"id":str(descriptor.id), "name":preload("res://scenes/session/SessionLabel.gd").name_of(descriptor),
				"peer":peer, "host":null, "client":client, "attached":descriptor.id == peer.workspace, "viewing":false, "viewers":[]})
		groups[key] = {"id":key,"local":local,"name":"This computer" if local else Names.display({"name":peer.display_name,"hostname":peer.server_hostname,"url":key}),
			"connected":true,"sessions":rows,"peer":peer,"client":client,"host":null,"platform":peer.server_platform}
	for settings in saved:
		var key := str(settings.get("url", ""))
		if key.is_empty() or (not include_local and key.begins_with("ssh://")): continue
		if groups.has(key):
			if str(groups[key].get("platform", "")).is_empty(): groups[key].platform = settings.get("platform", "")
			continue
		groups[key] = {"id": key, "local": false, "name": Names.display(settings), "platform": settings.get("platform", ""), "connected": false, "sessions": [], "peer": null, "host": null}
	if include_local and not groups.has("shared://local"):
		# A computer with no open local presentation can still create a session.
		# Do not invent a connected transport or a list of sessions.
		groups["shared://local"] = {"id": "shared://local", "local": true, "name": "This computer", "platform": OS.get_name().to_lower(), "connected": false, "sessions": [], "peer": null, "host": null}
	var order := []
	for settings in saved:
		var url := str(settings.get("url", ""))
		if not order.has(url): order.append(url)
	var result: Array = groups.values()
	result.sort_custom(func(a, b):
		if a.local != b.local: return a.local
		var ai := order.find(a.id)
		var bi := order.find(b.id)
		if ai != bi: return ai >= 0 and (bi < 0 or ai < bi)
		var by_name: int = a.name.naturalnocasecmp_to(b.name)
		return by_name < 0 if by_name != 0 else a.id < b.id)
	return result


## The public sessions list as `window` sees it: `viewing` is the session that
## window shows. With no window, every session some window shows.
static func rows(groups: Array, saved_urls: Array, window: Node) -> Array:
	var result := []
	for group in groups:
		var sessions := []
		for row in group.sessions:
			sessions.append({"id": row.id, "name": row.name, "viewing": row.viewing if window == null else window in row.viewers})
		result.append({"id": group.id, "name": group.name, "local": group.local, "connected": group.connected,
			"platform": str(group.get("platform", "")), "saved": saved_urls.has(group.id), "sessions": sessions})
	return result
