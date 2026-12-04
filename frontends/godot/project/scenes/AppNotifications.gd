extends Node
## In-app notices only. Engine diagnostics and desktop OSC notifications keep
## their existing routes. History is shared by all windows for this app session.
signal posted(entry: Dictionary)
signal updated(entry: Dictionary)
signal cleared
const DEFAULT_TIMEOUT := 8.0
const MAX_HISTORY := 1000
var history: Array[Dictionary] = []
var serial := 0
var _seen: Dictionary = {}

func post(title: String, body: String, owner: Node, level := "info", timeout := DEFAULT_TIMEOUT, event_id := "", localization: Dictionary = {}) -> Dictionary:
	if not event_id.is_empty() and _seen.has(event_id): return _seen[event_id]
	serial += 1
	var entry := {"id": serial, "title": title.left(200), "body": body.left(16384),
		"level": level if level in ["info", "success", "warning", "error"] else "info",
		"time": Time.get_datetime_string_from_system(false, true),
		"owner": owner.get_instance_id() if is_instance_valid(owner) else 0,
		"timeout": clampf(timeout, 1.0, 60.0), "event_id": event_id, "localization": localization.duplicate(true)}
	_record(entry)
	return entry

func _record(entry: Dictionary) -> void:
	history.append(entry)
	if not entry.event_id.is_empty(): _seen[entry.event_id] = entry
	if history.size() > MAX_HISTORY: _seen.erase(history.pop_front().event_id)
	posted.emit(entry)

## Group simultaneous disconnects into one workspace and history card.
func record_disconnect(server_name: String, owner: Node) -> void:
	const KEY := "server-disconnects"
	var entry: Dictionary = _seen.get(KEY, {})
	var fresh := entry.is_empty()
	if fresh:
		serial += 1
		entry = {"id": serial, "event_id": KEY, "owner": 0, "timeout": DEFAULT_TIMEOUT,
			"title": "Server disconnected", "localization": {"title": "Server disconnected"},
			"level": "warning", "count": 0, "servers": PackedStringArray()}
	var servers: PackedStringArray = entry.servers
	if not server_name.is_empty() and not servers.has(server_name):
		servers.append(server_name)
	entry.servers = servers
	entry.body = ", ".join(servers)
	entry.owner = owner.get_instance_id()
	entry.count += 1
	entry.time = Time.get_datetime_string_from_system(false, true)
	if fresh:
		_record(entry)
	else:
		history.erase(entry)
		history.append(entry)
		updated.emit(entry)

func update_storage(peer: Node, server_name: String, owner: Node) -> void:
	var entry: Dictionary = peer.storage_notice
	var faults: Dictionary = peer.storage_status
	if peer.lost_connection or faults.is_empty():
		if not entry.is_empty():
			entry.resolved = true
			peer.storage_notice = {}
			updated.emit(entry)
		return
	if not is_instance_valid(owner): return
	if not entry.is_empty() and entry.faults == faults: return
	var fresh := entry.is_empty() or not history.has(entry)
	if fresh:
		serial += 1
		entry = {"id": serial, "event_id": "", "owner": owner.get_instance_id(),
			"timeout": DEFAULT_TIMEOUT, "level": "warning", "body": server_name,
			"time": Time.get_datetime_string_from_system(false, true),
			"retry": peer.request_action.bind("storage_retry"), "resolved": false}
		peer.storage_notice = entry
	entry.faults = faults.duplicate()
	entry.title = "Storage full" if faults.values().has("full") else "Storage quota exceeded"
	entry.localization = {"title": entry.title}
	if fresh: _record(entry)
	else: updated.emit(entry)

func clear_history() -> void:
	history.clear()
	_seen.clear()
	cleared.emit()

## One history entry and toast per transfer, updated from server acknowledgments.
func upload_progress(progress: Dictionary, owner: Node, pane: int) -> void:
	var key := "upload:%d:%d:%s" % [owner.get_instance_id(), pane, progress.id]
	var active := str(progress.state) == "receiving"
	var source := "Uploading file" if active else ("Upload complete" if str(progress.state) == "complete" else "Upload failed")
	var level := "info" if active else ("success" if str(progress.state) == "complete" else "error")
	var entry: Dictionary = _seen.get(key, {})
	var fresh := entry.is_empty()
	if fresh:
		# Populate before emitting so even a one-chunk transfer has its bar.
		serial += 1
		entry = {"id": serial, "time": Time.get_datetime_string_from_system(false, true), "owner": owner.get_instance_id(), "event_id": key}
		_seen[key] = entry
		history.append(entry)
		if history.size() > MAX_HISTORY: _seen.erase(history.pop_front().event_id)
	entry.merge({"title": source, "body": str(progress.name).left(255), "level": level,
		"timeout": DEFAULT_TIMEOUT, "localization": {"title": source},
		"progress": progress.duplicate(true), "active": active, "pane": pane}, true)
	if fresh: posted.emit(entry)
	else: updated.emit(entry)

func fail_uploads(owner: Node, pane := -1) -> void:
	if not is_instance_valid(owner): return
	for entry in history:
		if entry.owner != owner.get_instance_id() or not entry.get("active", false): continue
		if pane >= 0 and int(entry.get("pane", -1)) != pane: continue
		var progress: Dictionary = entry.progress.duplicate(true)
		progress.state = "failed"
		upload_progress(progress, owner, int(entry.pane))
