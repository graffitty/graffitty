extends Window
## Desktop connection controller over the same responsive pages/cards as Android.
## Native window placement and local-session return remain desktop responsibilities.
const Authentication := preload("res://scenes/remote/ClientAuthentication.gd")
const Page := preload("res://scenes/remote/ConnectionPage.gd")
const MacDialogTitle := preload("res://scenes/MacDialogTitle.gd")
const Card := preload("res://scenes/remote/ServerCard.gd")
var credential_store := Authentication.Store.new()
var application: Node
var client: Node
var entries: Array = []
var selected := {}
var editing := {}
var editing_profile := ""
var chooser := preload("res://scenes/remote/ServerBrowserPage.gd").new()
var form := Page.new()
var editor := preload("res://scenes/remote/ServerEditor.gd").new()
var status: Label = chooser.status
var new_window := Button.new()
var confirmation := ConfirmationDialog.new()
var open_when_ready := false
var connect_all := Button.new()
var keep_manager_open := false
var _pending_connections: Array[Dictionary] = []
var _connecting_queue := false
var _attempted_passwords: Dictionary[String, String] = {}
var cards: Array[Dictionary] = []
var _ssh_logs := {}
var _ssh_launches := {}
var _ssh_status := {}
var _ssh_prompts := {}

func _init() -> void:
	visible = false
	transient = true
	exclusive = false
	unresizable = false
	min_size = Vector2i(320, 280)

func _ready() -> void:
	add_to_group(&"server_order_views")
	title = "Servers"
	preload("res://scenes/UIAccent.gd").install()
	add_child(chooser)
	size_changed.connect(_fit_page)
	chooser.visibility_changed.connect(_fit_page)
	connect_all.text = "Connect all"
	connect_all.custom_minimum_size = Vector2(112, 48)
	Page.style_button(connect_all)
	chooser.status_row.add_child(connect_all)
	connect_all.pressed.connect(_connect_all)
	chooser.add_requested.connect(func(): _edit({}))
	chooser.back.text = "Done"
	chooser.footer_actions.alignment = BoxContainer.ALIGNMENT_END
	chooser.back.show()
	chooser.canceled.connect(hide)
	form.title = "Add server"
	form.ok_button_text = "Save and connect"
	add_child(form)
	editor.ssh_enabled = true
	form.body.add_child(editor)
	new_window.text = "Open in new window"
	new_window.custom_minimum_size.y = 48
	Page.style_button(new_window)
	new_window.pressed.connect(_save.bind(true))
	form.body.add_child(new_window)
	editor.submitted.connect(form.confirmed.emit)
	form.confirmed.connect(_save.bind(false))
	form.canceled.connect(_cancel_edit)
	form.hide()
	confirmation.dialog_text = "Remove this saved server and its remembered password? The computer's terminals will keep running."
	confirmation.ok_button_text = "Remove saved server"
	confirmation.cancel_button_text = "Keep server"
	confirmation.confirmed.connect(_forget)
	add_child(confirmation)
	close_requested.connect(hide)
	visibility_changed.connect(func():
		if not visible:
			editor.token.clear()
			open_when_ready = false
			confirmation.hide()
			for row in cards: row.card.actions.hide())
	get_node("/root/Localization").changed.connect(_refresh_status)
	MacDialogTitle.attach(self, Page.BACKGROUND)

func _fit_page() -> void:
	# Below the title bar Graffitty draws on macOS; 0 elsewhere.
	var top := MacDialogTitle.height(self)
	for page in [chooser, form]: page.offset_top = top
	if chooser.visible:
		chooser.set_deferred("size", get_visible_rect().size - Vector2(0, top))

func present(source: Node) -> void:
	if not is_embedded():
		current_screen = source.get_window().current_screen
		content_scale_factor = source.get_window().content_scale_factor
	bind_client(source)
	_refresh_list()
	_cancel_edit()
	if not visible: popup_centered_clamped(Vector2i(Vector2(840, 620) * content_scale_factor), 0.9)

func bind_client(source: Node) -> void:
	if client == source: return
	client = source
	var refresh := func(_message = ""):
		if client == source: _refresh_status()
	source.connection.state_changed.connect(refresh)
	source.connection.changed.connect(func():
		if client != source: return
		_refresh_status()
		if open_when_ready and is_instance_valid(source.host) and source.connection.connected:
			open_when_ready = false
			hide()
	, CONNECT_DEFERRED)
	source.connection.authenticated.connect(func():
		if client != source: return
		_refresh_list()
	, CONNECT_DEFERRED)

func saved_servers_reordered() -> void:
	_refresh_list()

func _server_order_error(_error: String) -> void:
	status.text = tr("Could not reorder servers.")

func _refresh_list() -> void:
	var previous_focus := gui_get_focus_owner()
	for child in chooser.rows.get_children():
		if child is Card and child.actions.visible: child.actions.hide()
		child.hide()
		child.queue_free()
	cards.clear()
	var loaded := Authentication.read_connections()
	var by_url := {}
	var saved_urls := PackedStringArray()
	for entry in loaded.get("connections", []):
		var url := str(entry.url)
		saved_urls.append(url)
		if not by_url.has(url): by_url[url] = entry
	var extra_urls := PackedStringArray()
	# Unsaved active connections remain visible without persisting credentials.
	if is_instance_valid(client) and not client.settings.get("shared_local", false):
		var active_url := Authentication.profile_url(client.settings)
		if not active_url.is_empty():
			extra_urls.append(active_url)
			if not by_url.has(active_url):
				var row: Dictionary = client.settings.duplicate(true)
				row.url = active_url
				by_url[active_url] = row
	var merged: PackedStringArray = ClassDB.class_call_static("RemoteClientCore", "merge_saved_order", saved_urls, extra_urls)
	entries = []
	for url in merged:
		if by_url.has(url): entries.append(by_url[url])
	for entry in entries:
		var settings: Dictionary = entry.duplicate(true)
		settings.erase("token")
		var card := Card.new()
		chooser.rows.add_child(card)
		cards.append({"settings": settings, "card": card})
		if _ssh_prompts.has(settings.url):
			var prompt: Control = _ssh_prompts[settings.url]
			prompt.reparent(card.content, false)
			if is_instance_valid(previous_focus) and prompt.is_ancestor_of(previous_focus):
				previous_focus.grab_focus()
		if str(settings.url).begins_with("ssh://"):
			var log_view = _ssh_logs.get(settings.url)
			if not is_instance_valid(log_view):
				log_view = preload("res://scenes/remote/SshConnectionLog.gd").new()
				card.content.add_child(log_view)
				_ssh_logs[settings.url] = log_view
			else:
				log_view.reparent(card.content, false)
		card.update_identity(settings)
		card.activated.connect(func(): _queue_connection(settings))
		card.edited.connect(func(): _edit(settings))
		card.disconnected.connect(func(): selected = settings; _disconnect())
		card.remove_requested.connect(func():
			selected = settings
			confirmation.popup_centered()
			confirmation.get_cancel_button().grab_focus())
		var open_new := Button.new()
		open_new.text = "Open in new window"
		open_new.custom_minimum_size.y = 48
		open_new.clip_text = true
		Card._style_action(open_new)
		open_new.pressed.connect(func(): card.actions.hide(); selected = settings; _open(true))
		card.action.get_parent().add_child(open_new)
		preload("res://scenes/remote/ServerReorder.gd").install(card.select, str(settings.url), _server_order_error, card)
	chooser.empty.visible = entries.is_empty()
	_refresh_status()
	if loaded.has("error"): status.text = str(loaded.error)

func _is_current() -> bool:
	return is_instance_valid(client) and not client.settings.get("shared_local", false) and Authentication.profile_url(client.settings) == selected.get("url")

func _connected_client(settings: Dictionary) -> Node:
	for candidate in get_tree().get_nodes_in_group("shared_presentations"):
		if not candidate.is_queued_for_deletion() and not candidate.federated and Authentication.profile_url(candidate.settings) == settings.get("url") and candidate.connection.connected:
			return candidate
	return null

## What a connection to `url` is doing while it starts, already translated
## ("Preparing remote server…"); empty when it is not starting. The Sessions
## panel shows it in place of Connect.
func progress(url: String) -> String:
	if _ssh_launches.has(url): return tr(str(_ssh_status.get(url, "Connecting…")))
	for candidate in get_tree().get_nodes_in_group("shared_presentations"):
		if candidate.is_queued_for_deletion() or candidate.federated: continue
		if Authentication.profile_url(candidate.settings) == url and candidate.connection.enabled and not candidate.connection.connected:
			return tr("Connecting…")
	return ""

func _refresh_status() -> void:
	# The Sessions panel mirrors each server's start-up progress.
	if application != null and application.get("mods") != null: application.mods.queue_refresh()
	if not is_instance_valid(client): return
	var saved := Authentication.saved_connections()
	var connected_count := entries.filter(func(entry): return _connected_client(entry) != null).size()
	status.text = tr("%d of %d servers connected") % [connected_count, entries.size()]
	connect_all.disabled = entries.is_empty()
	for row in cards:
		var connected := _connected_client(row.settings)
		var current: bool = not client.settings.get("shared_local", false) and Authentication.profile_url(client.settings) == row.settings.url
		var card: Card = row.card
		var state := "connected" if connected != null else "disconnected"
		if current:
			state = "connected" if client.connection.connected else ("connecting" if client.connection.enabled else "error")
		var url := str(row.settings.url)
		if _ssh_launches.has(url): state = "connecting"
		elif _ssh_status.has(url) and connected == null: state = "error"
		card.update_state(state, current or connected != null)
		if _ssh_status.has(url) and (state in ["error", "connecting"] or _ssh_prompts.has(url)):
			card.status.text = tr(str(_ssh_status[url]))
		elif current:
			get_node("/root/Localization").text(card.status, client.connection.status_source, client.connection.status_args, &"text", true)
		else:
			card.status.text = tr("Connected") if connected != null else tr("Ready to connect")
		# Disconnect belongs to this window; another window's connection is not ours.
		card.disconnect_button.disabled = not current
		card.remove.disabled = not saved.any(func(entry): return entry.url == row.settings.url)

func _edit(entry: Dictionary, prefill := true) -> void:
	if not visible: popup_centered_clamped(Vector2i(Vector2(840, 620) * content_scale_factor), 0.9)
	_load_editor(entry, prefill)
	open_when_ready = false
	chooser.hide()
	form.title = "Add server" if editing.is_empty() else "Edit server"
	form.show()
	editor.endpoint.grab_focus()

func _load_editor(entry: Dictionary, prefill := true) -> void:
	editing = entry.duplicate(true)
	editing_profile = Authentication.saved_profile_url(entry)
	editor.load_settings(editing)
	if prefill and not editing.is_empty():
		var url: String = editing.url
		var retry: String = _attempted_passwords[url] if _attempted_passwords.has(url) else _password(editing)
		editor.prefill_password(retry)

func _cancel_edit() -> void:
	editor.token.clear()
	editing = {}
	editing_profile = ""
	form.hide()
	chooser.show()

func _input(event: InputEvent) -> void:
	if not visible or not event.is_action_pressed("ui_cancel") or confirmation.visible: return
	var focus := gui_get_focus_owner()
	if focus is LineEdit and focus.has_ime_text(): return
	set_input_as_handled()
	if form.visible: _cancel_edit()
	else: hide()

func _password(settings: Dictionary) -> String:
	var connected := _connected_client(settings)
	if connected != null and not str(settings.url).begins_with("ssh://"): return str(connected.connection.token)
	if _attempted_passwords.has(settings.url): return _attempted_passwords[settings.url]
	if is_instance_valid(client) and client.settings.get("url") == settings.url and not client.connection.token.is_empty():
		return str(client.connection.token)
	if settings.get("remember", false):
		var result := Authentication.password(settings.url, str(settings.get("credential_id", "")), credential_store)
		if result.has("error"): status.text = str(result.error)
		return str(result.get("password", ""))
	return ""

func _save(in_new_window: bool) -> void:
	var settings: Dictionary = editor.settings()
	var ssh := str(settings.url).begins_with("ssh://")
	var address_error := "" if ssh else Authentication.normalize_address(settings)
	if not address_error.is_empty():
		editor.form_status.text = address_error
		return
	var password: String = editor.password_for_submission()
	if not ssh and password.is_empty():
		editor.form_status.text = "Enter the current password shown on the computer."
		return
	if editing.get("url") == settings.url:
		settings = editing.merged(settings, true)
	if not editing.is_empty() and editing.url != settings.url and editing_profile != settings.url and entries.any(func(entry): return entry.url == settings.url):
		editor.form_status.text = tr("That connection already exists.")
		return
	var insert_only: bool = editing_profile.is_empty() and not editing.is_empty()
	var error := Authentication.save_connection(settings, editing_profile, insert_only)
	if not error.is_empty():
		editor.form_status.text = error
		return
	if not editing.is_empty() and editing.url != settings.url:
		# The move is committed even if credential cleanup needs a retry.
		editing_profile = settings.url
		error = Authentication.clear_password(editing.url, str(editing.get("credential_id", "")), credential_store)
		if not error.is_empty():
			editor.form_status.text = error
			return
	if not editing.is_empty() and editing.url != settings.url: _attempted_passwords.erase(editing.url)
	selected = settings.duplicate(true)
	keep_manager_open = false
	_cancel_edit()
	_refresh_list()
	if ssh:
		_attempted_passwords[settings.url] = password
		_connect_ssh(settings, in_new_window)
	else:
		_connect(settings, password, in_new_window)

func _queue_connection(settings: Dictionary) -> void:
	if _connected_client(settings) != null:
		selected = settings
		keep_manager_open = false
		_open(false)
		return
	_pending_connections.append(settings.duplicate(true))
	_drain_connections()

func _drain_connections() -> void:
	if _connecting_queue: return
	_connecting_queue = true
	while not _pending_connections.is_empty():
		# An authenticated server may have no sessions and therefore no host.
		while is_instance_valid(client) and not client.connection.connected and client.connection.enabled:
			await get_tree().process_frame
		selected = _pending_connections.pop_front()
		keep_manager_open = true
		await _open(false)
	keep_manager_open = false
	_connecting_queue = false

func _connect_all() -> void:
	var by_url := {}
	var ordered := PackedStringArray()
	var connected := PackedStringArray()
	for entry in entries:
		var url := str(entry.url)
		ordered.append(url)
		if not by_url.has(url): by_url[url] = entry
		if _connected_client(entry) != null: connected.append(url)
	var queue: PackedStringArray = ClassDB.class_call_static("RemoteClientCore", "connect_order", ordered, connected)
	for url in queue:
		if by_url.has(url): _pending_connections.append(by_url[url].duplicate(true))
	_drain_connections()
	if chooser.visible: hide()

func _open(in_new_window: bool) -> void:
	if keep_manager_open and not in_new_window and _connected_client(selected) != null: return
	if _is_current() and client.connection.connected and not in_new_window:
		hide()
		client._remote_sessions_changed(true)
		return
	var connected := _connected_client(selected)
	if connected != null and not in_new_window:
		application.present_desktop_client(connected)
		bind_client(connected)
		hide()
		connected._remote_sessions_changed(true)
		return
	if str(selected.url).begins_with("ssh://"):
		await _connect_ssh(selected.duplicate(true), in_new_window)
		return
	var password := _password(selected)
	if password.is_empty():
		if not visible: present(client)
		_edit(selected, false)
		grab_focus()
		editor.token.grab_focus()
		return
	_connect(selected, password, in_new_window, false)

static func _ssh_arguments(profile: Dictionary) -> PackedStringArray:
	var args := PackedStringArray(["remote", "connect", "--stdio"])
	for option in [["initial_session", "--workspace"], ["alias", "--alias"]]:
		var value := str(profile.get(option[0], ""))
		if not value.is_empty(): args.append_array([option[1], value])
	args.append(str(profile.url).trim_prefix("ssh://"))
	return args

func _connect_ssh(profile: Dictionary, in_new_window: bool) -> void:
	var url := str(profile.url)
	if _ssh_launches.has(url): return
	var started_hidden := not visible
	_ssh_launches[url] = true
	_ssh_status[url] = "Checking SSH connection…"
	_refresh_status()
	var args := _ssh_arguments(profile)
	var tunnel := preload("res://scenes/remote/SshTunnel.gd").new()
	add_child(tunnel)
	var log_line := func(line: String):
		if is_instance_valid(_ssh_logs.get(url)): _ssh_logs[url].append_line(line)
	tunnel.diagnostic.connect(log_line)
	tunnel.progress.connect(func(message: String):
		_ssh_status[url] = message
		log_line.call(tr(message))
		_refresh_status())
	tunnel.prompt_changed.connect(_ssh_prompt_changed.bind(url, tunnel))
	tunnel.start(args)
	var response: Array = await tunnel.prepared
	_ssh_launches.erase(url)
	var settings: Dictionary = response[0]
	if settings.is_empty() or Authentication.profile_url(settings) != url:
		tunnel.queue_free()
		_ssh_status[url] = "SSH connection canceled." if response[1] == -2 else "SSH connection failed."
		log_line.call(tr(_ssh_status[url]))
		if not visible:
			if not started_hidden: present(client)
			elif response[1] != -2 and is_instance_valid(client.host) and client.host.notification_overlay != null:
				client.host.notification_overlay.post(url, tr(_ssh_status[url]))
		_refresh_status()
		return
	_ssh_status.erase(url)
	_refresh_status()
	for field in ["name", "remember", "chromium_stream"]:
		if profile.has(field): settings[field] = profile[field]
	var password := str(_attempted_passwords.get(url, ""))
	if str(settings.get("token", "")).is_empty() and not password.is_empty(): settings.token = password
	var next: Node = application.open_remote_server(client, settings, in_new_window)
	tunnel.reparent(next)
	next.ssh_tunnel = tunnel
	next.connection.authenticated.connect(func(): log_line.call(tr("Connected")))
	tunnel.ended.connect(func():
		if next.ssh_tunnel != tunnel: return
		next.connection.disconnect_remote()
		_ssh_status[url] = "SSH connection failed."
		log_line.call(tr(_ssh_status[url]))
		_refresh_status())
	if not in_new_window:
		bind_client(next)
		open_when_ready = not keep_manager_open
		_refresh_list()

func _ssh_prompt_changed(url: String, tunnel: Node) -> void:
	if _ssh_prompts.has(url):
		var previous: Control = _ssh_prompts[url]
		previous.hide()
		previous.queue_free()
		_ssh_prompts.erase(url)
	if tunnel.prompt.is_empty():
		if _ssh_launches.has(url): _ssh_status[url] = "Connecting…"
		else: _ssh_status.erase(url)
		_refresh_status()
		return
	if not visible: present(client)
	elif form.visible: _cancel_edit()
	_ssh_status[url] = "Signing in…"
	for row in cards:
		if row.settings.url != url: continue
		var box := VBoxContainer.new()
		box.add_theme_constant_override("separation", 8)
		var question := preload("res://scenes/remote/SshPromptLabel.gd").new()
		question.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
		box.add_child(question)
		var controls := HBoxContainer.new()
		controls.name = "Controls"
		controls.add_theme_constant_override("separation", 8)
		box.add_child(controls)
		var input := preload("res://scenes/SecretInput.gd").new()
		input.name = "Answer"
		input.custom_minimum_size.y = 42
		input.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		question.configure(tunnel.prompt, input)
		input.secret = true
		controls.add_child(input)
		var cancel := Button.new()
		cancel.name = "Cancel"
		cancel.icon = Card.Icons.close()
		cancel.tooltip_text = "Cancel"
		cancel.accessibility_name = tr("Cancel")
		Page.style_button(cancel)
		Card.style_danger(cancel)
		controls.add_child(cancel)
		var submit := Button.new()
		submit.name = "Submit"
		submit.icon = Card._icon("enter")
		submit.tooltip_text = "Continue"
		submit.accessibility_name = tr("Continue")
		Page.style_button(submit, true)
		for button: Button in [cancel, submit]:
			button.icon_alignment = HORIZONTAL_ALIGNMENT_CENTER
			button.add_theme_constant_override("icon_max_width", 20)
			button.custom_minimum_size = Vector2(44, 42)
		controls.add_child(submit)
		var answer := func():
			var value := input.text
			input.clear()
			tunnel.answer(value)
		submit.pressed.connect(answer)
		input.text_submitted.connect(func(_value): answer.call())
		cancel.pressed.connect(tunnel.cancel)
		_ssh_prompts[url] = box
		row.card.content.add_child(box)
		row.card.content.move_child(box, 1)
		_focus_ssh_prompt(url)
		break
	_refresh_status()

func _focus_ssh_prompt(url: String) -> void:
	var input: LineEdit = _ssh_prompts[url].get_node("Controls/Answer")
	grab_focus()
	input.grab_focus()
	_scroll_to_ssh_prompt.call_deferred(url)

func _scroll_to_ssh_prompt(url: String) -> void:
	if _ssh_prompts.has(url):
		chooser.row_scroll.ensure_control_visible(_ssh_prompts[url].get_node("Controls/Answer"))

## Connect a saved server from the Sessions panel. This window appears only
## when the server is unknown or has no usable password.
func connect_server(source: Node, url: String) -> void:
	keep_manager_open = false
	bind_client(source)
	_refresh_list()
	for row in cards:
		if row.settings.url != url: continue
		selected = row.settings
		if _ssh_prompts.has(url):
			if not visible: present(source)
			elif form.visible: _cancel_edit()
			_focus_ssh_prompt(url)
			return
		if _connected_client(selected) == null:
			for candidate in get_tree().get_nodes_in_group("shared_presentations"):
				# An attempt already under way keeps running.
				if not candidate.is_queued_for_deletion() and not candidate.federated and Authentication.profile_url(candidate.settings) == url and candidate.connection.enabled: return
		_open(false)
		return
	present(source)

func _connect(settings: Dictionary, password: String, in_new_window: bool, update_credentials := true) -> void:
	_attempted_passwords[settings.url] = password
	var connection_settings := settings.duplicate(true)
	connection_settings.token = password
	var next: Node = application.open_remote_server(client, connection_settings, in_new_window)
	# Opening an existing profile reuses its password. Only Save edits the vault.
	if is_instance_valid(next) and not update_credentials: next.credential_update_pending = false
	if not in_new_window:
		bind_client(next)
		open_when_ready = not keep_manager_open
		if keep_manager_open and visible: grab_focus()
		_refresh_status()

func _disconnect() -> void:
	if client.local_return != null and is_instance_valid(client.local_return.client):
		var saved: Node = client.local_return.client
		client.detach()
		application.present_desktop_client(saved)
		bind_client(saved)
		hide()
	else:
		client.close_ssh_tunnel()
		client.connection.disconnect_remote()
		client._release_host()
		open_when_ready = false
		_refresh_status()

func _forget() -> void:
	var error := Authentication.remove_connection(selected)
	if not error.is_empty():
		status.text = error
		return
	_ssh_logs.erase(selected.url)
	_attempted_passwords.erase(selected.url)
	for candidate in get_tree().get_nodes_in_group("shared_presentations"):
		if not candidate.federated and Authentication.profile_url(candidate.settings) == selected.url:
			candidate.settings.forgotten = true
			candidate.settings.remember = false
			candidate.remember.button_pressed = false
	selected = {}
	_refresh_list()
