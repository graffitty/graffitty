extends AcceptDialog
## Delivery history for one wire, with selected-run and new-run budgets.
const Targets := preload("res://scenes/PaneTargets.gd")
const Ports := preload("res://scenes/GraphPorts.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const SURFACE := Color("#20242d")
const SECONDARY := Color("#aeb7c6")
const DEFAULT_SIZE := Vector2i(1100, 720)
var graph: Node
var edge_key := ""
var _edge_created_revision := -1
var summary := Label.new()
var empty := Label.new()
var expanded := {}
var events := Tree.new()
const Icons := preload("res://scenes/PaneIcons.gd")
const DANGER := preload("res://scenes/UIAccent.gd").DANGER
var history_tab := Button.new()
var settings := VBoxContainer.new()
var confirm_pause := ConfirmationDialog.new()
var pause_revision := -1
var bulk := Button.new()
var confirm_delete := ConfirmationDialog.new()
var checked := {}
var delete_params := {}
var showing_pending := true
var _choose_initial_tab := true
var error_message := Label.new()
var pending_tab := Button.new()
var paused := CheckButton.new()
var run_budget := HFlowContainer.new()
var run_usage_label := Label.new()
var budget_scope := OptionButton.new()
var limit_editor := LineEdit.new()
var apply_limit_button := Button.new()
var reset_count_button := Button.new()
var budget_note := Label.new()
var stop_editor := preload("res://scenes/GraphConnectionStopEditor.gd").new()
var selected_run := ""
var _budget_run := ""
var _limit_dirty := false
var _default_scope := false
var _journal: RefCounted
var _refresh_pending := false
var last_snapshot: Dictionary = {}
var rows: Array = []
var _row_ids: Array = []
var selected := ""
var message_panel := PanelContainer.new()
var message_status := Label.new()
var message_heading := Label.new()
var message_text := TextEdit.new()
var payload_heading := Label.new()
var payload_text := TextEdit.new()
var _message_cache := {}
var _message_in_flight := {}
var _message_generation := 0
var _message_token := 0
var _message_revision := -1

func _surface(color: Color, padding: int, outline := false) -> StyleBoxFlat:
	var style := StyleBoxFlat.new()
	style.bg_color = color
	style.set_corner_radius_all(12)
	style.set_content_margin_all(padding)
	if outline:
		style.set_border_width_all(1)
		style.border_color = Color("#393f4a")
	return style

func _ready() -> void:
	title = "Queue Inspector"
	exclusive = false
	unresizable = false
	size = DEFAULT_SIZE
	get_ok_button().text = "Close"
	var margins := MarginContainer.new()
	for side in ["left", "right", "top", "bottom"]:
		margins.add_theme_constant_override("margin_" + side, 18)
	add_child(margins)
	var layout := VBoxContainer.new()
	layout.add_theme_constant_override("separation", 10)
	margins.add_child(layout)
	summary.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	summary.add_theme_color_override("font_color", SECONDARY)
	layout.add_child(summary)
	var card := PanelContainer.new()
	card.add_theme_stylebox_override("panel", _surface(SURFACE, 8, true))
	card.size_flags_vertical = Control.SIZE_EXPAND_FILL
	layout.add_child(card)
	var column := VBoxContainer.new()
	column.add_theme_constant_override("separation", 4)
	card.add_child(column)
	var toolbar := HBoxContainer.new()
	column.add_child(toolbar)
	for button in [pending_tab, history_tab]:
		button.toggle_mode = true
		button.custom_minimum_size.y = 40
		button.add_theme_stylebox_override("normal", _surface(SURFACE, 8))
		button.add_theme_stylebox_override("pressed", _surface(Color("#414059"), 8))
		button.add_theme_stylebox_override("hover_pressed", _surface(Color("#414059"), 8))
		toolbar.add_child(button)
	toolbar.add_spacer(false)
	pending_tab.pressed.connect(_change_tab.bind(true))
	history_tab.pressed.connect(_change_tab.bind(false))
	bulk.flat = true
	bulk.icon = Icons.trash()
	for state in ["font_color", "font_hover_color", "font_pressed_color", "icon_normal_color", "icon_hover_color", "icon_pressed_color"]:
		bulk.add_theme_color_override(state, DANGER)
	toolbar.add_child(bulk)
	bulk.pressed.connect(_ask_delete)
	column.add_child(HSeparator.new())
	column.add_child(events)
	var settings_panel := PanelContainer.new()
	settings_panel.add_theme_stylebox_override("panel", _surface(SURFACE, 12, true))
	layout.add_child(settings_panel)
	var section := VBoxContainer.new()
	section.add_theme_constant_override("separation", 6)
	settings_panel.add_child(section)
	var settings_toggle := Button.new()
	settings_toggle.text = "Connection settings"
	settings_toggle.toggle_mode = true
	settings_toggle.alignment = HORIZONTAL_ALIGNMENT_LEFT
	settings_toggle.flat = true
	settings_toggle.add_theme_stylebox_override("pressed", _surface(SURFACE, 4))
	settings_toggle.icon = events.get_theme_icon("arrow_collapsed", "Tree")
	settings_toggle.toggled.connect(func(open): settings_toggle.icon = events.get_theme_icon("arrow" if open else "arrow_collapsed", "Tree"))
	settings_toggle.toggled.connect(settings.set_visible)
	section.add_child(settings_toggle)
	section.add_child(settings)
	settings.add_theme_constant_override("separation", 8)
	settings.add_child(HSeparator.new())
	settings.hide()
	paused.size_flags_horizontal = Control.SIZE_SHRINK_BEGIN
	paused.text = "Pause connection"
	paused.tooltip_text = "Paused connections do not read, send, or report turn completions. Pausing cancels pending messages; resuming applies to future messages."
	paused.toggled.connect(_pause_toggled)
	settings.add_child(paused)
	run_budget.add_theme_constant_override("h_separation", 10)

	run_budget.add_child(run_usage_label)
	budget_scope.add_item("Selected run")
	budget_scope.add_item("New runs")
	budget_scope.item_selected.connect(_scope_selected)
	run_budget.add_child(budget_scope)
	var limit_label := Label.new()
	limit_label.text = "Limit"
	run_budget.add_child(limit_label)
	limit_editor.custom_minimum_size.x = 120
	limit_editor.max_length = 19
	limit_editor.virtual_keyboard_type = LineEdit.KEYBOARD_TYPE_NUMBER
	limit_editor.text_changed.connect(_limit_edited)
	limit_editor.text_submitted.connect(func(_value): _apply_run_limit())
	run_budget.add_child(limit_editor)
	apply_limit_button.text = "Apply"
	apply_limit_button.pressed.connect(_apply_run_limit)
	run_budget.add_child(apply_limit_button)
	reset_count_button.text = "Reset count"
	reset_count_button.tooltip_text = "Reset only this run's count. Queued messages and delivery history are preserved."
	reset_count_button.pressed.connect(_reset_run_count)
	run_budget.add_child(reset_count_button)
	settings.add_child(run_budget)
	budget_note.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	# Seed wrapping widths before the first container pass; a zero-width label
	# otherwise forces the popup to grow by thousands of pixels on first open.
	budget_note.size.x = DEFAULT_SIZE.x - 16
	settings.add_child(budget_note)
	stop_editor.size.x = DEFAULT_SIZE.x - 16
	settings.add_child(stop_editor)
	stop_editor.status.size.x = DEFAULT_SIZE.x - 16
	_update_run_budget(true)
	empty.text = "No pending messages."
	empty.hide()
	column.add_child(empty)
	empty.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	message_panel.add_theme_stylebox_override("panel", _surface(Color("#181b22"), 10, true))
	message_panel.hide()
	var message_box := VBoxContainer.new()
	message_box.add_theme_constant_override("separation", 6)
	message_panel.add_child(message_box)
	message_status.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	message_status.size.x = DEFAULT_SIZE.x - 64
	message_status.add_theme_color_override("font_color", SECONDARY)
	message_status.hide()
	message_box.add_child(message_status)
	message_heading.add_theme_color_override("font_color", SECONDARY)
	message_heading.hide()
	message_box.add_child(message_heading)
	_configure_readonly_text(message_text)
	message_text.hide()
	message_box.add_child(message_text)
	payload_heading.add_theme_color_override("font_color", SECONDARY)
	payload_heading.hide()
	message_box.add_child(payload_heading)
	_configure_readonly_text(payload_text)
	payload_text.hide()
	message_box.add_child(payload_text)
	column.add_child(message_panel)
	layout.add_child(error_message)
	error_message.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	error_message.hide()
	add_child(confirm_pause)
	confirm_pause.ok_button_text = "Pause connection"
	confirm_pause.confirmed.connect(func():
		if graph != null and graph.edges.get(edge_key, {}).get("created_revision", -1) == pause_revision: _apply_pause(true))
	add_child(confirm_delete)
	confirm_delete.ok_button_text = "Delete"
	confirm_delete.confirmed.connect(_submit_delete)
	events.columns = 2
	events.hide_root = true
	events.select_mode = Tree.SELECT_ROW
	events.add_theme_stylebox_override("panel", _surface(SURFACE, 4))
	for state in ["selected", "selected_focus", "cursor", "cursor_unfocused"]:
		events.add_theme_stylebox_override(state, _surface(Color("#303442"), 0))
	events.add_theme_constant_override("v_separation", 6)
	events.add_theme_constant_override("h_separation", 8)
	events.add_theme_constant_override("button_margin", 10)
	events.add_theme_constant_override("draw_guides", 1)
	events.add_theme_color_override("guide_color", Color("#353a45"))
	events.add_theme_constant_override("draw_relationship_lines", 0)
	events.set_column_expand(1, false)
	events.set_column_custom_minimum_width(1, 148)
	events.custom_minimum_size.y = 80
	events.size_flags_vertical = Control.SIZE_EXPAND_FILL
	events.item_selected.connect(_select)
	events.item_edited.connect(_check_item)
	events.item_collapsed.connect(_expand_item)
	events.button_clicked.connect(_row_delete)
	visibility_changed.connect(_queue_refresh)

func inspect(target_graph: Node, key: String) -> void:
	_bind_graph(target_graph)
	edge_key = key
	_edge_created_revision = -1
	stop_editor.bind_graph(graph, key)
	selected = ""
	selected_run = ""
	checked.clear()
	expanded.clear()
	_reset_messages()
	error_message.hide()
	confirm_delete.hide()
	confirm_pause.hide()
	_choose_initial_tab = true
	_default_scope = false
	_limit_dirty = false
	last_snapshot.clear()
	_sync_paused()
	# A native dialog maps logical units to backing pixels; request the logical size.
	popup_centered_clamped(Vector2i(Vector2(DEFAULT_SIZE) * content_scale_factor), 0.9)
	refresh(true)

func _bind_graph(target: Node) -> void:
	if graph == target: return
	_disconnect_graph()
	graph = target
	if not is_instance_valid(graph): return
	_journal = graph.queue_log
	_journal.changed.connect(_journal_changed)
	graph.changed.connect(_graph_changed)
	graph.run_usage_changed.connect(_run_usage_changed)
	graph.default_run_limit_changed.connect(_default_run_limit_changed)
	graph.tree_exiting.connect(_graph_exiting)

func _disconnect_graph() -> void:
	if is_instance_valid(_journal) and _journal.changed.is_connected(_journal_changed):
		_journal.changed.disconnect(_journal_changed)
	_journal = null
	if is_instance_valid(graph):
		if graph.changed.is_connected(_graph_changed): graph.changed.disconnect(_graph_changed)
		if graph.run_usage_changed.is_connected(_run_usage_changed): graph.run_usage_changed.disconnect(_run_usage_changed)
		if graph.default_run_limit_changed.is_connected(_default_run_limit_changed): graph.default_run_limit_changed.disconnect(_default_run_limit_changed)
		if graph.tree_exiting.is_connected(_graph_exiting): graph.tree_exiting.disconnect(_graph_exiting)
	_reset_messages()

func _exit_tree() -> void:
	_disconnect_graph()

func _graph_exiting() -> void:
	_disconnect_graph()
	graph = null
	_queue_refresh()

func _journal_changed(edge: String) -> void:
	if edge == edge_key: _queue_refresh()

func _graph_changed() -> void:
	if is_instance_valid(graph) and graph.edges.has(edge_key) and graph.edges[edge_key].get("created_revision", 0x7fffffffffffffff) != _edge_created_revision:
		_queue_refresh()
	if visible and not last_snapshot.is_empty() and is_instance_valid(graph):
		_update_summary(last_snapshot)
	_sync_paused()

func _sync_paused() -> void:
	var edge: Dictionary = graph.edges.get(edge_key, {}) if is_instance_valid(graph) else {}
	paused.disabled = edge.is_empty()
	paused.set_pressed_no_signal(bool(edge.get("muted", false)))

func _pause_toggled(value: bool) -> void:
	if value and int(last_snapshot.get("pending", 0)) > 0:
		_sync_paused()
		pause_revision = _edge_created_revision
		confirm_pause.dialog_text = tr("Pause connection and cancel %d pending messages?") % last_snapshot.pending
		confirm_pause.popup_centered()
		return
	_apply_pause(value)

func _apply_pause(value: bool) -> void:
	if not is_instance_valid(graph) or not graph.edges.has(edge_key):
		_sync_paused()
		return
	var edge: Dictionary = graph.edges[edge_key].duplicate()
	edge.muted = value
	var result: Dictionary = graph.connect_nodes(edge)
	if result.has("error"): _set_budget_note(str(result.error.get("message", result.error)))
	_sync_paused()

func _run_usage_changed(run_id: String) -> void:
	if visible and selected_run == run_id:
		_update_run_budget()

func _default_run_limit_changed() -> void:
	if visible and _editing_default(): _update_run_budget()

func _editing_default() -> bool:
	return _default_scope or selected_run.is_empty()

func _scope_selected(index: int) -> void:
	_default_scope = index == 1
	_update_run_budget(true)

func _edited_limit() -> int:
	var text := limit_editor.text.strip_edges()
	if not text.is_valid_int(): return 0
	var limit := text.to_int()
	# Detect overflow as well as zero/negative values; retain exact integer limits.
	if limit <= 0 or str(limit) != text.trim_prefix("+").lstrip("0"): return 0
	return limit

func _limit_edited(_text: String) -> void:
	# Keep edits to this field as a draft for new runs in the current scope.
	# A first delivery can arrive mid-edit and must leave the draft's target alone.
	if _editing_default(): _default_scope = true
	_limit_dirty = true
	_update_run_budget()

func _update_run_budget(force_editor := false) -> void:
	var defaults := _editing_default()
	var usage := preload("res://scenes/AgentGraph.gd").RunUsage.new()
	if is_instance_valid(graph):
		usage = graph.default_run_usage(edge_key) if defaults else graph.run_usage(selected_run, edge_key)
	var available: bool = usage.available
	run_usage_label.text = tr("Messages queued %d/%d") % [usage.count, usage.limit]
	run_usage_label.tooltip_text = "Starting budget for new runs across all connections." if defaults else "Total accepted messages across every connection in the selected run."
	budget_scope.select(1 if defaults else 0)
	budget_scope.set_item_disabled(0, selected_run.is_empty())
	budget_scope.disabled = not is_instance_valid(graph)
	budget_scope.tooltip_text = tr("New runs sets the default across all connections. Selected run: %s") % selected_run if not selected_run.is_empty() else "Set the default before the first message is queued."
	var scope_key := "" if defaults else selected_run
	if force_editor or _budget_run != scope_key or not _limit_dirty or not available:
		limit_editor.text = str(usage.limit)
		_limit_dirty = false
	_budget_run = scope_key
	limit_editor.editable = available
	apply_limit_button.disabled = not available or _edited_limit() <= 0
	reset_count_button.disabled = defaults or not available or int(usage.count) == 0
	if not available:
		_set_budget_note("This run is no longer available. Choose New runs to set the default." if is_instance_valid(graph) else "Graph is no longer available.")
	elif _edited_limit() <= 0:
		_set_budget_note("Enter a positive whole-number limit.")
	else:
		_set_budget_note("")

func _set_budget_note(message: String) -> void:
	budget_note.text = message
	budget_note.visible = not message.is_empty()

func _apply_run_limit() -> void:
	if not is_instance_valid(graph) or _edited_limit() <= 0: return
	var result: Dictionary = await graph.set_default_run_limit(_edited_limit(), edge_key) if _editing_default() else await graph.set_run_limit(selected_run, _edited_limit(), edge_key)
	if result.has("error"):
		_set_budget_note(str(result.error.message))
		return
	_update_run_budget(true)

func _reset_run_count() -> void:
	if not is_instance_valid(graph) or _editing_default(): return
	var result: Dictionary = await graph.reset_run_count(selected_run, edge_key)
	if result.has("error"):
		_set_budget_note(str(result.error.message))
		return
	_update_run_budget()

func _queue_refresh() -> void:
	if not visible or _refresh_pending: return
	_refresh_pending = true
	_flush_refresh.call_deferred()

func _flush_refresh() -> void:
	if not _refresh_pending: return
	_refresh_pending = false
	if visible: refresh()

static func clock(value: Variant, full := false) -> String:
	var seconds := float(value)
	var text := Time.get_datetime_string_from_unix_time(int(seconds), true)
	return (text if full else text.substr(11)) + " UTC"

static func status_label(status: String) -> String:
	for prefix in ["failed: ", "cancel failed: ", "cancellation pending: ", "cancelled: ", "waiting: "]:
		if status.begins_with(prefix):
			return String(TranslationServer.translate(prefix + "%s")) % String(TranslationServer.translate(status.trim_prefix(prefix)))
	return String(TranslationServer.translate(status))

func refresh(force := false) -> void:
	_refresh_pending = false
	if not is_instance_valid(graph):
		summary.text = "Graph is no longer available."
		selected_run = ""
		_update_run_budget(true)
		return
	if graph.edges.has(edge_key):
		_edge_created_revision = int(graph.edges[edge_key].get("created_revision", 0x7fffffffffffffff))
	if _edge_created_revision != _message_revision:
		expanded.clear()
		checked.clear()
		_row_ids.clear()
		_reset_messages()
		_message_revision = _edge_created_revision
	var snapshot: Dictionary = graph.queue_log.snapshot(edge_key, _edge_created_revision)
	_update_summary(snapshot)
	_update_run_budget()
	if not force and snapshot == last_snapshot: return
	last_snapshot = snapshot
	if _choose_initial_tab:
		showing_pending = snapshot.pending > 0 or snapshot.events.is_empty()
		_choose_initial_tab = false
	rows = snapshot.events.filter(func(row): return row.pending == showing_pending)
	var finished := int(snapshot.events.size() + snapshot.omitted - snapshot.pending)
	pending_tab.text = tr("Pending (%d)") % snapshot.pending
	history_tab.text = tr("History (%d)") % finished
	pending_tab.set_pressed_no_signal(showing_pending)
	history_tab.set_pressed_no_signal(not showing_pending)
	empty.text = "No pending messages." if showing_pending else "No history."
	empty.visible = rows.is_empty()
	var ids := rows.map(func(row): return row.event_id)
	var rebuild := ids != _row_ids or events.get_root() == null
	if rebuild:
		events.clear()
		events.create_item()
		_row_ids = ids
	var root := events.get_root()
	var existing := root.get_first_child()
	var chosen: TreeItem
	for row in rows:
		var item := events.create_item(root) if rebuild else existing
		if not rebuild: existing = existing.get_next()
		item.set_metadata(0, row.event_id)
		item.set_cell_mode(0, TreeItem.CELL_MODE_CHECK)
		item.set_editable(0, true)
		item.set_checked(0, checked.has(row.event_id))
		var status := str(row.status)
		item.set_text(0, status_label(status))
		if status.begins_with("failed") or "unconfirmed" in status or status.begins_with("cancel failed"):
			item.set_custom_color(0, DANGER)
		else: item.clear_custom_color(0)
		item.set_custom_minimum_height(38)
		item.set_custom_color(1, SECONDARY)
		item.set_text(1, clock(row.queued_at if showing_pending else row.updated_at).trim_suffix(" UTC"))
		item.set_tooltip_text(1, clock(row.queued_at if showing_pending else row.updated_at, true))
		if rebuild:
			item.add_button(1, Icons.trash(), 0, false, tr("Delete"))
			item.set_button_color(1, 0, DANGER)
			item.set_button_disabled(1, 0, not graph.edges.has(edge_key))
			item.collapsed = not expanded.has(row.event_id)
		if force or rebuild or item.get_metadata(1) != row:
			item.set_metadata(1, row)
			_render_details(item)
		if row.event_id == selected: chosen = item
	for id in expanded.keys():
		if not ids.has(id):
			expanded.erase(id)
			_message_in_flight.erase(id)
	for id in checked.keys():
		if not ids.has(id): checked.erase(id)
	if chosen == null: chosen = root.get_first_child()
	if chosen != null:
		chosen.select(0)
		_select()
	else:
		selected = ""
		selected_run = ""
		_update_run_budget(true)
	_render_message_panel()
	_update_delete()

func _update_summary(snapshot: Dictionary) -> void:
	var connected: bool = graph.edges.has(edge_key)
	var from := edge_key.get_slice(">", 0)
	var to := edge_key.get_slice(">", 1)
	summary.text = "%s / %s → %s / %s" % [Targets.label(Ports.node_id(from)), Ports.port_id(from), Targets.label(Ports.node_id(to)), Ports.port_id(to)]
	if not connected: summary.text += tr(" · connection removed")
	if snapshot.omitted > 0: summary.text += tr(" · %d omitted") % snapshot.omitted

func _expand_item(item: TreeItem) -> void:
	if item.get_parent() != events.get_root() or not item.get_metadata(1) is Dictionary: return
	var id := str(item.get_metadata(0))
	if item.collapsed:
		expanded.erase(id)
		_message_in_flight.erase(id)
		var cached: Variant = _message_cache.get(id, null)
		if cached is Dictionary and not bool((cached as Dictionary).get("ok", false)):
			_message_cache.erase(id)
	else:
		expanded[id] = true
		selected = id
		item.select(0)
	_render_details(item)
	_sync_message_panel()

func _render_details(item: TreeItem) -> void:
	for child in item.get_children(): child.free()
	if item.collapsed:
		events.create_item(item)
		return
	var row: Dictionary = item.get_metadata(1)
	for change in row.transitions:
		_detail(item, "%s   %s" % [clock(change.at, true), status_label(str(change.status))])
	_detail(item, str(row.kind))
	_detail(item, tr("Run") + " · " + str(row.run_id))
	_detail(item, tr("Event") + " · " + str(row.event_id))

func _detail(parent: TreeItem, text: String) -> void:
	var line := events.create_item(parent)
	line.set_text(0, text)
	line.set_expand_right(0, true)
	line.set_tooltip_text(0, text)

func _select() -> void:
	var item := events.get_selected()
	if item == null: return
	if item.get_parent() != events.get_root(): item = item.get_parent()
	selected = str(item.get_metadata(0))
	for row in rows:
		if row.event_id == selected:
			selected_run = str(row.run_id)
			_update_run_budget()
			_sync_message_panel()
			return
	_render_message_panel()

func _change_tab(pending: bool) -> void:
	showing_pending = pending
	checked.clear()
	expanded.clear()
	_message_generation += 1
	_message_in_flight.clear()
	refresh(true)

func _tab_count() -> int:
	if last_snapshot.is_empty(): return 0
	return last_snapshot.pending if showing_pending else last_snapshot.events.size() + last_snapshot.omitted - last_snapshot.pending

func _delete_token() -> String:
	var counts: Dictionary = last_snapshot.get("by_edge", {}).get(edge_key, {})
	var scope: Dictionary = counts.get("delete_scope", {})
	if int(scope.get("created_revision", -1)) != _current_edge_revision(): return ""
	return str(scope.get("pending_token" if showing_pending else "history_token", ""))

func _update_delete() -> void:
	bulk.text = tr("Delete all") if checked.is_empty() else tr("Delete selected (%d)") % checked.size()
	var count := _tab_count()
	bulk.disabled = count == 0 or not is_instance_valid(graph) or not graph.edges.has(edge_key) or (checked.is_empty() and _delete_token().is_empty())

func _check_item() -> void:
	var item := events.get_edited()
	if item == null or item.get_parent() != events.get_root(): return
	var id := str(item.get_metadata(0))
	if item.is_checked(0): checked[id] = true
	else: checked.erase(id)
	_update_delete()

func _row_delete(item: TreeItem, _column: int, _id: int, mouse: int) -> void:
	if mouse != MOUSE_BUTTON_LEFT: return
	_prepare_delete([str(item.get_metadata(0))])
	_submit_delete()

func _edge_params() -> Dictionary:
	if not is_instance_valid(graph) or not graph.edges.has(edge_key): return {}
	var edge: Dictionary = graph.edges[edge_key]
	return {
		"from": edge.get("from", ""),
		"to": edge.get("to", ""),
		"from_port": edge.get("from_port", ""),
		"to_port": edge.get("to_port", ""),
		"created_revision": _current_edge_revision(),
	}

func _current_edge_revision() -> int:
	if _edge_created_revision >= 0: return _edge_created_revision
	if is_instance_valid(graph) and graph.edges.has(edge_key):
		return int(graph.edges[edge_key].get("created_revision", -1))
	return -1

func _message_params(event_id: String) -> Dictionary:
	if event_id.is_empty(): return {}
	var params := _edge_params()
	if params.is_empty() or int(params.created_revision) < 0: return {}
	params["event_id"] = event_id
	return params

func _configure_readonly_text(field: TextEdit) -> void:
	field.editable = false
	field.selecting_enabled = true
	field.wrap_mode = TextEdit.LINE_WRAPPING_BOUNDARY
	field.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	field.scroll_smooth = true
	field.scroll_fit_content_height = false
	field.highlight_current_line = false
	field.caret_blink = false
	field.deselect_on_focus_loss_enabled = false
	field.drag_and_drop_selection_enabled = false
	field.middle_mouse_paste_enabled = false
	field.virtual_keyboard_enabled = false
	field.emoji_menu_enabled = false
	field.focus_mode = Control.FOCUS_CLICK
	field.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
	field.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	field.size_flags_vertical = Control.SIZE_EXPAND_FILL
	field.custom_minimum_size.y = 96
	for state in ["normal", "read_only", "focus"]:
		field.add_theme_stylebox_override(state, _surface(Color("#151820"), 8, true))

static func _has_json_value(value: Variant) -> bool:
	if value == null: return false
	if value is String: return not (value as String).is_empty()
	if value is Dictionary: return not (value as Dictionary).is_empty()
	if value is Array: return not (value as Array).is_empty()
	return true

static func _format_json(value: Variant) -> String:
	return JSON.stringify(value, "  ", true)

static func parse_message_result(result: Dictionary, expected_event_id := "") -> Dictionary:
	if result.has("error"):
		return {"ok": false}
	var body: Variant = result.get("result", null)
	if not (body is Dictionary):
		return {"ok": false}
	var data: Dictionary = body
	var returned_id := str(data.get("event_id", ""))
	if not expected_event_id.is_empty() and not returned_id.is_empty() and returned_id != expected_event_id:
		return {"ok": false, "mismatch": true}
	var raw_text: Variant = data.get("text", "")
	var text := str(raw_text) if raw_text != null else ""
	var payload: Variant = data.get("payload", null)
	var content: Variant = data.get("content", null)
	# Same rules as graph_inspector::message_details: never repeat the text as its payload.
	var has_payload: bool = _has_json_value(payload) and not (payload is String and not text.is_empty() and payload == text)
	var has_content: bool = _has_json_value(content) and not (has_payload and typeof(content) == typeof(payload) and content == payload)
	var payload_json := ""
	if text.is_empty() and not has_payload and content is String and has_content:
		text = str(content)
		has_content = false
	if has_payload and has_content:
		payload_json = _format_json({"payload": payload, "content": content})
	elif has_payload:
		payload_json = _format_json(payload)
	elif has_content:
		payload_json = _format_json(content)
	var truncated := bool(data.get("truncated", false))
	if text.is_empty() and payload_json.is_empty() and not truncated:
		return {"ok": false}
	return {
		"ok": true,
		"event_id": returned_id if not returned_id.is_empty() else expected_event_id,
		"text": text,
		"payload_json": payload_json,
		"truncated": truncated,
	}

func _reset_messages() -> void:
	_message_generation += 1
	_message_cache.clear()
	_message_in_flight.clear()
	_message_revision = -1
	_render_message_panel()

func _active_expanded_id() -> String:
	if not selected.is_empty() and expanded.has(selected):
		return selected
	return ""

func _sync_message_panel() -> void:
	var active_id := _active_expanded_id()
	if active_id.is_empty():
		message_panel.hide()
		return
	if _message_cache.has(active_id) or _message_in_flight.has(active_id):
		_render_message_panel()
		return
	_fetch_message(active_id)

func _fetch_message(event_id: String) -> void:
	var params := _message_params(event_id)
	var source_id := PaneAddress.id(str(params.get("from", ""))) if not params.is_empty() else -1
	if params.is_empty() or source_id < 0:
		_message_cache[event_id] = {"ok": false}
		_render_message_panel()
		return
	_message_token += 1
	var token := _message_token
	var generation := _message_generation
	var request_edge := edge_key
	var request_revision := int(params.created_revision)
	_message_in_flight[event_id] = token
	_render_message_panel()
	var raw: Variant = await graph.dispatch(source_id, "graph.queue.message", params)
	if is_queued_for_deletion() or not is_instance_valid(graph): return
	if generation != _message_generation or edge_key != request_edge or _current_edge_revision() != request_revision:
		return
	if int(_message_in_flight.get(event_id, -1)) != token:
		return
	_message_in_flight.erase(event_id)
	var result: Dictionary = raw if raw is Dictionary else {}
	var parsed := parse_message_result(result, event_id)
	if bool(parsed.get("mismatch", false)):
		_message_cache[event_id] = {"ok": false}
		_render_message_panel()
		return
	_message_cache[event_id] = parsed
	_render_message_panel()

func _render_message_panel() -> void:
	var active_id := _active_expanded_id()
	if active_id.is_empty():
		message_panel.hide()
		return
	message_panel.show()
	message_heading.text = tr("Message")
	payload_heading.text = tr("Payload")
	if _message_in_flight.has(active_id):
		message_status.text = tr("Loading…")
		message_status.show()
		message_heading.hide()
		message_text.hide()
		payload_heading.hide()
		payload_text.hide()
		return
	var entry: Variant = _message_cache.get(active_id, null)
	if not (entry is Dictionary) or not bool((entry as Dictionary).get("ok", false)):
		message_status.text = tr("Message unavailable")
		message_status.show()
		message_heading.hide()
		message_text.hide()
		payload_heading.hide()
		payload_text.hide()
		return
	var body: Dictionary = entry
	var text_str := str(body.get("text", ""))
	var payload_str := str(body.get("payload_json", ""))
	var has_text := not text_str.is_empty()
	var has_payload := not payload_str.is_empty()
	var truncated := bool(body.get("truncated", false))
	var field_height := 88 if (has_text and has_payload) else 128
	message_heading.visible = has_text
	message_text.visible = has_text
	if has_text:
		message_text.custom_minimum_size.y = field_height
		if message_text.text != text_str:
			message_text.text = text_str
			message_text.scroll_vertical = 0
	payload_heading.visible = has_payload
	payload_text.visible = has_payload
	if has_payload:
		payload_text.custom_minimum_size.y = field_height
		if payload_text.text != payload_str:
			payload_text.text = payload_str
			payload_text.scroll_vertical = 0
	if truncated:
		message_status.text = tr("Message truncated")
		message_status.show()
	else:
		message_status.hide()

func _prepare_delete(ids: Array) -> void:
	delete_params.clear()
	var params := _edge_params()
	if params.is_empty(): return
	params["pending"] = showing_pending
	if ids.is_empty():
		var token := _delete_token()
		if token.is_empty(): return
		params["all_count"] = _tab_count()
		params["all_token"] = token
	else: params["event_ids"] = ids
	delete_params = params

func _ask_delete() -> void:
	_prepare_delete(checked.keys())
	if delete_params.is_empty(): return
	var count := checked.size()
	if count == 0:
		count = _tab_count()
	confirm_delete.dialog_text = tr("Delete %d pending messages?") % count if showing_pending else tr("Delete %d history entries?") % count
	confirm_delete.popup_centered()

func _submit_delete() -> void:
	if delete_params.is_empty(): return
	var params := delete_params
	delete_params = {}
	var result: Dictionary = await graph.dispatch(PaneAddress.id(str(params.from)), "graph.queue.delete", params)
	if result.has("error"):
		# The hidden label has no layout width before its first error.
		error_message.size.x = summary.size.x
		error_message.text = tr(str(result.error.message))
		error_message.show()
	else: error_message.hide()

func _notification(what: int) -> void:
	if what == NOTIFICATION_TRANSLATION_CHANGED and is_node_ready():
		refresh(true)
