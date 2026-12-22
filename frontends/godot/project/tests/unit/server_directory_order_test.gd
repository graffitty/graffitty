extends "res://tests/unit/test_case.gd"

const Manager := preload("res://scenes/remote/RemoteManager.gd")


class ConnectOrderManager extends "res://scenes/remote/RemoteManager.gd":
	var attempts: Array[String] = []
	var starts := 0
	## Stands in for remote-connections.json: never the user's saved servers.
	var saved_order := PackedStringArray()

	func _saved_order() -> PackedStringArray:
		return saved_order

	func open_connection(settings: Dictionary) -> Node:
		attempts.append(str(settings.url))
		return self

	func _start_connected_workspace() -> void:
		starts += 1

	func _open_workspace(_key: String, _fly := true, _pane := "") -> void:
		pass


func test_merge_saved_order_and_order_by_saved() -> void:
	var saved := PackedStringArray(["wss://b", "wss://a", "wss://b", ""])
	var discovered := PackedStringArray(["wss://a", "ws://extra-1", "wss://b", "ws://extra-2", ""])
	var merged: PackedStringArray = ClassDB.class_call_static("RemoteClientCore", "merge_saved_order", saved, discovered)
	expect(
		Array(merged) == ["wss://b", "wss://a", "ws://extra-1", "ws://extra-2"],
		"Saved order precedes discovered extras without duplicates or blanks"
	)

	var present := PackedStringArray(["ws://unsaved-1", "wss://a", "ws://unsaved-2", "wss://b", ""])
	var indices: PackedInt32Array = ClassDB.class_call_static(
		"RemoteClientCore",
		"order_by_saved",
		PackedStringArray(["wss://b", "wss://missing", "wss://a"]),
		present,
	)
	expect(Array(indices) == [3, 1, 0, 2, 4], "Saved cards sort first; unsaved cards keep relative order")


func test_connect_order_and_launch_connect_plan() -> void:
	var ordered := PackedStringArray(["wss://a", "wss://b", "wss://c", "wss://a", ""])
	var queue: PackedStringArray = ClassDB.class_call_static(
		"RemoteClientCore",
		"connect_order",
		ordered,
		PackedStringArray(["wss://b"]),
	)
	expect(Array(queue) == ["wss://a", "wss://c"], "connect_order skips already-connected servers and deduplicates")

	var saved := PackedStringArray(["ws://a:7183", "ssh://me@b", "ws://c:7183", "wss://d"])
	var recent := PackedStringArray(["wss://d", "ws://gone:7183", "ssh://me@b", "ws://c:7183"])
	var plan: Dictionary = ClassDB.class_call_static(
		"RemoteClientCore",
		"launch_connect_plan",
		saved,
		recent,
		PackedStringArray(["ws://c:7183"]),
	)
	expect(
		Array(plan.get("connect", PackedStringArray())) == ["wss://d", "ws://a:7183"],
		"Launch plan dials recent non-SSH servers first and skips already-connected entries"
	)
	expect(
		Array(plan.get("candidates", PackedStringArray())) == ["wss://d", "ws://c:7183"],
		"Already-connected recent server stays a restore candidate in newest-first order"
	)


func test_recent_connections_normalization_and_updates() -> void:
	var normalized: PackedStringArray = ClassDB.class_call_static(
		"RemoteClientCore",
		"normalize_recent_connections",
		PackedStringArray(["ws://a", "ws://b", "ws://a", "", "ws://c", "ws://d", "ws://e"]),
	)
	expect(Array(normalized) == ["ws://a", "ws://b", "ws://c", "ws://d"], "Recent list deduplicates and caps at 4")

	var updated: PackedStringArray = ClassDB.class_call_static(
		"RemoteClientCore",
		"update_recent_connections",
		normalized,
		"ws://c",
		true,
	)
	expect(Array(updated) == ["ws://c", "ws://a", "ws://b", "ws://d"], "Remembering promotes an existing server to front")

	var forgotten: PackedStringArray = ClassDB.class_call_static(
		"RemoteClientCore",
		"update_recent_connections",
		updated,
		"ws://a",
		false,
	)
	expect(Array(forgotten) == ["ws://c", "ws://b", "ws://d"], "Forgetting removes the server while preserving order")


func test_remote_manager_launch_dials_recent_first_and_skips_connected() -> void:
	var manager := ConnectOrderManager.new()
	manager.view_state = preload("res://scenes/remote/RemoteViewState.gd").new("", false)
	for url in ["ws://a:7183", "ws://b:7183", "ws://c:7183"]:
		manager.entries[url] = {"url": url, "remember": false}
		manager.states[url] = Manager.ConnectionState.new("disconnected", "", [])
	var existing := Node.new()
	manager.transports["ws://b:7183"] = existing
	manager.view_state.recent_connections.assign(["ws://c:7183", "ws://b:7183"])

	manager._restore_recent_connections()
	expect(
		manager.attempts == ["ws://c:7183", "ws://a:7183"],
		"Launch restore dials most-recent server before earlier saved entries and skips existing transports"
	)
	expect(
		Array(manager._restore_candidates) == ["ws://c:7183", "ws://b:7183"],
		"Restore candidates preserve newest-first order including already-connected recent server"
	)

	existing.free()
	manager.federation.free()
	manager.free()


func _manager(urls: Array) -> ConnectOrderManager:
	var manager := ConnectOrderManager.new()
	manager.view_state = preload("res://scenes/remote/RemoteViewState.gd").new("", false)
	for url in urls:
		manager.entries[url] = {"url": url, "remember": false}
		manager.states[url] = Manager.ConnectionState.new("disconnected", "", [])
	return manager


func test_remote_manager_launch_dials_the_rest_in_saved_order() -> void:
	# A launch-argument server enters `entries` before the saved ones, and the
	# user has reordered the saved servers since they were loaded.
	var manager := _manager(["ws://arg:7183", "ws://a:7183", "ws://b:7183", "ws://c:7183"])
	manager.saved_order = PackedStringArray(["ws://c:7183", "ws://a:7183", "ws://b:7183"])
	manager.view_state.recent_connections.assign(["ws://b:7183"])

	manager._restore_recent_connections()
	expect(
		manager.attempts == ["ws://b:7183", "ws://c:7183", "ws://a:7183", "ws://arg:7183"],
		"Launch restore dials recent first, then saved order, then unsaved entries"
	)

	manager.federation.free()
	manager.free()


func test_remote_manager_connect_all_follows_saved_order_and_skips_busy() -> void:
	var manager := _manager(["ws://unsaved:7183", "ws://a:7183", "ws://b:7183", "ws://c:7183", "ws://d:7183"])
	manager.saved_order = PackedStringArray(["ws://d:7183", "ws://b:7183", "ws://a:7183", "ws://c:7183"])
	manager.states["ws://b:7183"] = Manager.ConnectionState.new("connected", "", [])
	manager.states["ws://c:7183"] = Manager.ConnectionState.new("authenticating", "", [])

	manager._connect_all()
	expect(
		manager.attempts == ["ws://d:7183", "ws://a:7183", "ws://unsaved:7183"],
		"Connect all dials idle servers in saved order, then unsaved ones, skipping connected and busy"
	)
	expect(manager.starts == 1, "Connect all starts the connected workspace once")

	manager.federation.free()
	manager.free()


func test_remote_manager_reorders_cards_by_saved_order() -> void:
	var manager := _manager([])
	manager.saved_order = PackedStringArray(["ws://b:7183", "ws://a:7183"])
	var cards: Array[Control] = []
	for url in ["ws://a:7183", "ws://unsaved:7183", "ws://b:7183"]:
		var card := Control.new()
		card.set_meta(&"server_url", url)
		manager.rows.add_child(card)
		cards.append(card)

	manager.saved_servers_reordered()
	var order := manager.rows.get_children().filter(func(child): return child in cards).map(
		func(child): return str(child.get_meta(&"server_url")))
	expect(
		order == ["ws://b:7183", "ws://a:7183", "ws://unsaved:7183"],
		"Saved cards follow the saved order; an unsaved card stays after them"
	)

	for card in cards: card.free()
	manager.federation.free()
	manager.free()

