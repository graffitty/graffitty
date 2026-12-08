extends SceneTree
const Service := preload("res://scenes/AppNotifications.gd")
const Overlay := preload("res://scenes/NotificationOverlay.gd")
var failures: Array[String] = []

class Host extends Node:
	var application: Dictionary
	var pane_focus := "t1"
	func focus_pane(_key: String) -> void: pass

func _initialize() -> void: _run.call_deferred()

# A localized notice whose argument must stay literal.
func notice(service: Node, owner: Node, path: String, event_id := "") -> Dictionary:
	var source := "Server font download failed: %s"
	return service.post(tr("Rename Pane"), tr(source) % path, owner, "info", 12.0, event_id,
		{"title": "Rename Pane", "body": source, "args": [path]})

func check(ok: bool, message: String) -> void:
	print("PASS " if ok else "FAIL ", message)
	if not ok: failures.append(message)

func snapshot(name: String) -> void:
	if DisplayServer.get_name() == "headless": return
	RenderingServer.force_draw(false)
	root.get_texture().get_image().save_png(OS.get_environment("GRAFFITTY_NOTIFICATION_EVIDENCE").path_join(name + ".png"))

func _run() -> void:
	root.size = Vector2i(430, 900)
	root.content_scale_size = Vector2i(430, 900)
	root.content_scale_factor = 1
	var service := Service.new()
	root.add_child(service)
	var host := Host.new()
	host.application = {"notifications": service}
	root.add_child(host)
	var input := LineEdit.new()
	input.position = Vector2(20, 650)
	input.size = Vector2(250, 40)
	root.add_child(input)
	input.grab_focus()
	var overlay := Overlay.new()
	overlay.host = host
	host.add_child(overlay)
	var language := root.get_node("Localization")
	for locale in language.locales:
		language.set_language(locale, false)
		notice(service, host, "~/.config/graffitty/fonts")
		check(overlay.cards[0].modulate.a == 0, locale + " starts transparent")
		# Step the real tween deterministically; cold GPU compilation can make
		# the first rendered frame longer than the complete entrance animation.
		overlay.cards[0].animation.pause()
		overlay.cards[0].animation.custom_step(0.1)
		check(overlay.cards[0].modulate.a > 0 and overlay.cards[0].modulate.a < 1, locale + " fades through intermediate opacity")
		overlay.cards[0].animation.play()
		await overlay.cards[0].animation.finished
		await process_frame
		check(input.has_focus(), locale + " toast leaves typing focus alone")
		check(root.get_visible_rect().encloses(overlay.cards[0].get_global_rect()), locale + " toast fits phone viewport")
		if locale == "en-US": snapshot("phone-notification")
		overlay.open_history()
		await process_frame
		await process_frame
		check(overlay.history_open() and overlay.history_panel.is_visible_in_tree(), locale + " history opens in its dockable window")
		check(overlay.history_list.get_child_count() == 1, locale + " history includes its notice")
		if locale == "en-US": snapshot("phone-history")
		overlay.close_history()
		service.clear_history()
		await create_timer(0.3).timeout
		input.grab_focus()
	# Both a visible toast and its already-open history keep source messages,
	# so switching servers translates them without touching the supplied path.
	language.set_language("en-US", false)
	var literal_path := "~/.config/Settings %s [b]/fonts"
	notice(service, host, literal_path)
	overlay.open_history()
	for locale in ["ko", "ja"]:
		language.set_language(locale, false)
		await process_frame
		var toast = overlay.cards[0]
		var history = overlay.history_list.get_child(0)
		check(toast.title.text == tr("Rename Pane") and toast.title.text != "Rename Pane", locale + " updates the visible toast title")
		check(history.title.text == toast.title.text and history.body.text == toast.body.text, locale + " updates existing history and toast together")
		check(toast.body.text.ends_with(literal_path) and not toast.body.text.contains("download failed"), locale + " translates the body while preserving the literal path")
	overlay.close_history()
	service.clear_history()
	await create_timer(0.3).timeout
	language.set_language("en-US", false)
	for index in 5: service.post("Notice %d" % index, "Queued notices keep their history.", host)
	await create_timer(0.4).timeout
	check(overlay.cards.size() == 3 and overlay.queue.size() == 2, "A burst queues excess cards without losing history")
	root.size = Vector2i(430, 350)
	root.content_scale_size = Vector2i(430, 350)
	await create_timer(0.3).timeout
	check(overlay.cards.size() == 1 and overlay.queue.size() == 4, "A smaller viewport queues cards instead of clipping the stack")
	service.clear_history()
	await create_timer(0.3).timeout
	check(overlay.cards.is_empty() and overlay.queue.is_empty(), "Clear dismisses active and queued cards")
	root.size = Vector2i(430, 900)
	root.content_scale_size = Vector2i(430, 900)
	service.post("Swipe", "Drag right to dismiss.", host)
	await create_timer(0.4).timeout
	var card = overlay.cards[0]
	var top: float = card.title.get_global_rect().get_center().y - card.title.get_combined_minimum_size().y * 0.5 - card.get_global_rect().position.y
	var bottom: float = card.get_global_rect().end.y - card.body.get_global_rect().end.y
	check(absf(top - bottom) <= 3.0, "Toast title padding matches its bottom padding (%.1f vs %.1f)" % [top, bottom])
	# Real input through the engine, one frame per step: the card must follow
	# the pointer during the drag, not only animate after release.
	var follow := []
	var drag := func(distance: float) -> void:
		var start: Vector2 = card.get_global_rect().get_center()
		var origin: float = card.position.x
		var press := InputEventMouseButton.new()
		press.button_index = MOUSE_BUTTON_LEFT
		press.pressed = true
		press.position = start
		press.global_position = start
		Input.parse_input_event(press)
		await process_frame
		for step in 4:
			var move := InputEventMouseMotion.new()
			move.position = start + Vector2(distance * (step + 1) / 4.0, 0)
			move.global_position = move.position
			move.relative = Vector2(distance / 4.0, 0)
			move.button_mask = MOUSE_BUTTON_MASK_LEFT
			Input.parse_input_event(move)
			await process_frame
			follow.append(card.position.x - origin)
		var release := press.duplicate()
		release.pressed = false
		release.position = start + Vector2(distance, 0)
		release.global_position = release.position
		Input.parse_input_event(release)
		await process_frame
	check(card.is_in_group(&"touch_chrome"), "A touch on a toast stays with the toast instead of panning the workspace")
	var resting: float = card.position.x
	await create_timer(0.4).timeout
	await drag.call(-60.0)
	await create_timer(0.4).timeout
	check(overlay.cards.has(card) and absf(card.position.x - resting) < 1.0, "Dragging a toast left springs it back")
	follow.clear()
	await drag.call(card.size.x * 0.5)
	check(follow.size() == 4 and follow[1] > 0.2 * card.size.x and follow[3] > follow[1], "A dragged toast follows the pointer before release (%s)" % [follow])
	check(card.leaving, "Dragging a toast right past a third of its width dismisses it")
	await create_timer(0.4).timeout
	check(overlay.cards.is_empty(), "A swiped toast leaves the stack")
	language.set_language("fr", false)
	root.size = Vector2i(430, 900)
	root.content_scale_size = root.size
	var client := preload("res://scenes/remote/RemoteClient.gd").new()
	client.notifications = service
	client.host = host
	client.connection.display_name = "Office"
	client.connection.connected = true
	client.connection.storage_changed.connect(client._refresh_storage)
	client.connection._receive({"type": "storage_status", "status": {"checkpoint": "full", "recovery": "full"}})
	await create_timer(0.35).timeout
	var storage = overlay.cards[0]
	check(storage.title.text == tr("Storage full") and storage.body.text.contains(tr("Session recovery")) and storage.retry_button.visible,
		"French storage notification names the failed save and offers Retry")
	check(root.get_visible_rect().encloses(storage.get_global_rect()), "Storage notification fits the phone viewport")
	snapshot("phone-storage-notification")
	overlay.open_history()
	client.connection._receive({"type": "storage_status", "status": {}})
	await create_timer(0.3).timeout
	check(overlay.cards.is_empty() and not overlay.history_list.get_child(0).retry_button.visible,
		"Saving successfully dismisses the card and retires Retry in history")
	service.clear_history()
	client.connection.free()
	client.connection = preload("res://scenes/remote/FederatedConnection.gd").new()
	client.federated = true
	client.connection.storage_changed.connect(client._refresh_storage)
	for i in 15:
		var peer := preload("res://scenes/remote/RemoteConnection.gd").new()
		peer.display_name = "Office %d" % (i + 1)
		client.connection.connections.append(peer)
		client.connection.add_child(peer)
		peer.storage_changed.connect(client.connection.storage_changed.emit)
		peer.connected = true
		peer._network_failed("Connection closed")
		peer._network_failed("Retry failed")
	client.host = null
	client._exit_tree()
	client.free()
	await process_frame
	var grouped = overlay.history_list.get_child(0)
	check(overlay.cards.size() == 1 and overlay.queue.is_empty() and overlay.cards[0].body.text.contains("Office 15"), "Fifteen disconnects update one workspace notification")
	check(overlay.history_list.get_child_count() == 1 and grouped.count_label.text == "(×15)",
		"Fifteen disconnects update one visible history card")
	check(grouped.title.text == tr("Server disconnected") and grouped.body.text.contains("Office 15"),
		"The translated history card identifies affected servers")
	overlay.close_history()
	service.clear_history()
	host.queue_free()
	service.queue_free()
	input.queue_free()
	await process_frame
	print("NOTIFICATIONS_PASS" if failures.is_empty() else "NOTIFICATIONS_FAIL")
	quit(0 if failures.is_empty() else 1)
