extends "res://tests/unit/test_case.gd"

const Inspector := preload("res://scenes/GraphQueueInspector.gd")

class PendingReply extends RefCounted:
	signal completed(response: Dictionary)
	var id: int
	var method: String
	var params: Dictionary

	func resolve(response: Dictionary) -> void:
		completed.emit(response)

class FakeGraph extends "res://scenes/AgentGraph.gd":
	var calls: Array[Dictionary] = []
	var sync_responses: Dictionary = {}
	var defer_mode := false
	var pending_replies: Array[PendingReply] = []

	func dispatch(id: int, method: String, params: Dictionary) -> Dictionary:
		calls.append({"id": id, "method": method, "params": params.duplicate(true)})
		if defer_mode:
			var reply := PendingReply.new()
			reply.id = id
			reply.method = method
			reply.params = params.duplicate(true)
			pending_replies.append(reply)
			var response: Dictionary = await reply.completed
			return response
		var event_id := str(params.get("event_id", ""))
		if sync_responses.has(event_id):
			return sync_responses[event_id]
		return {"error": {"message": "unavailable"}}

func _seed_events(graph: FakeGraph, edge_key: String, revision: int, specs: Array) -> void:
	var events: Array = []
	var pending_count := 0
	for spec in specs:
		var row: Dictionary = spec
		var is_pending := bool(row.get("pending", true))
		if is_pending: pending_count += 1
		events.append({
			"event_id": str(row.event_id),
			"edge_revision": revision,
			"source": "t1",
			"target": "t2",
			"edge": edge_key,
			"kind": "message",
			"queued_at": 100.0,
			"updated_at": 105.0,
			"status": "queued in Graffitty" if is_pending else "sent to receiver",
			"pending": is_pending,
			"transitions": [{"at": 100.0, "status": "queued in Graffitty"}],
			"run_id": "run-1",
		})
	var by_edge := {
		edge_key: {
			"total": events.size(),
			"pending": pending_count,
			"delete_scope": {"created_revision": revision, "pending_token": "queued", "history_token": "finished"},
			"by_revision": {
				str(revision): {"total": events.size(), "pending": pending_count},
			},
		},
	}
	graph.queue_log.import_snapshot(null, {"events": events, "pending": pending_count, "omitted": 0, "by_edge": by_edge})

func _make_inspector(graph: FakeGraph, edge_key: String) -> AcceptDialog:
	var inspector := Inspector.new()
	inspector._ready()
	inspector._bind_graph(graph)
	inspector.edge_key = edge_key
	inspector.visible = true
	inspector.refresh(true)
	return inspector

func _find_item(inspector: AcceptDialog, event_id: String) -> TreeItem:
	var root: TreeItem = inspector.events.get_root()
	if root == null: return null
	var item: TreeItem = root.get_first_child()
	while item != null:
		if str(item.get_metadata(0)) == event_id:
			return item
		item = item.get_next()
	return null

func test_expand_fetches_on_demand_with_exact_contract_for_pending_and_history() -> void:
	var graph := FakeGraph.new()
	var key := "t1/out>t2/in"
	graph.edges[key] = {"from": "t1", "from_port": "out", "to": "t2", "to_port": "in", "revision": 7, "created_revision": 5}
	_seed_events(graph, key, 5, [
		{"event_id": "p1", "pending": true},
		{"event_id": "h1", "pending": false},
	])
	graph.sync_responses["p1"] = {
		"result": {
			"event_id": "p1",
			"text": "Pending plain text\nSecond line",
			"payload": {"zeta": 2, "alpha": [1, true]},
			"content": null,
			"truncated": false,
		},
	}
	graph.sync_responses["h1"] = {
		"result": {
			"event_id": "h1",
			"text": "History plain text",
			"payload": {"done": true},
			"content": null,
			"truncated": false,
		},
	}
	var inspector := _make_inspector(graph, key)
	expect(graph.calls.is_empty(), "Collapsed rows must not fetch message bodies on open or refresh")
	expect(not inspector.message_panel.visible, "Message panel stays hidden while rows are collapsed")

	# Pending row expansion
	var pending_item := _find_item(inspector, "p1")
	expect(pending_item != null and pending_item.collapsed, "Pending row starts collapsed")
	pending_item.collapsed = false
	expect(graph.calls.size() == 1, "Expanding pending row dispatches one graph.queue.message request")
	var call_p: Dictionary = graph.calls[0]
	expect(int(call_p.id) == 1 and str(call_p.method) == "graph.queue.message", "Uses source pane dispatch for graph.queue.message")
	var param_keys: Array = call_p.params.keys()
	param_keys.sort()
	expect(
		param_keys == ["created_revision", "event_id", "from", "from_port", "to", "to_port"],
		"Params match exact edge fields plus event_id without pending or selection: %s" % [param_keys],
	)
	expect(
		call_p.params.from == "t1"
		and call_p.params.from_port == "out"
		and call_p.params.to == "t2"
		and call_p.params.to_port == "in"
		and int(call_p.params.created_revision) == 5
		and call_p.params.event_id == "p1",
		"Edge fields and event_id are passed accurately",
	)
	expect(inspector.message_panel.visible, "Message panel shows when pending row expands")
	expect(inspector.message_heading.visible and inspector.message_heading.text == "Message", "Message heading uses exact label")
	expect(inspector.message_text.visible and inspector.message_text.text == "Pending plain text\nSecond line", "Plain text body renders")
	expect(
		not inspector.message_text.editable
		and inspector.message_text.selecting_enabled
		and inspector.message_text.wrap_mode == TextEdit.LINE_WRAPPING_BOUNDARY
		and not inspector.message_text.scroll_fit_content_height,
		"Plain text field is read-only, selectable, wrapped, and safely scrolled",
	)
	expect(inspector.payload_heading.visible and inspector.payload_heading.text == "Payload", "Payload heading uses exact label")
	expect(
		inspector.payload_text.visible
		and "\n  \"alpha\":" in inspector.payload_text.text
		and "\"zeta\": 2" in inspector.payload_text.text
		and not inspector.payload_text.editable
		and inspector.payload_text.selecting_enabled
		and not inspector.payload_text.scroll_fit_content_height,
		"Payload renders formatted readable JSON in a safe read-only selectable view",
	)
	expect(not inspector.message_status.visible, "Non-truncated loaded message hides status line")

	# Collapse hides panel; re-expanding uses cache without duplicate RPC
	pending_item.collapsed = true
	expect(not inspector.message_panel.visible, "Collapsing row hides message panel")
	pending_item.collapsed = false
	expect(graph.calls.size() == 1 and inspector.message_panel.visible, "Re-expanding cached row avoids redundant RPC")

	# History row expansion
	inspector._change_tab(false)
	expect(not inspector.message_panel.visible, "Switching to history starts collapsed with panel hidden")
	var history_item := _find_item(inspector, "h1")
	expect(history_item != null and history_item.collapsed, "History row starts collapsed")
	history_item.collapsed = false
	expect(graph.calls.size() == 2, "Expanding history row dispatches graph.queue.message on demand")
	var call_h: Dictionary = graph.calls[1]
	expect(not call_h.params.has("pending") and call_h.params.event_id == "h1", "History request omits pending and passes event_id")
	expect(inspector.message_text.text == "History plain text" and "\"done\": true" in inspector.payload_text.text, "History row renders message and formatted payload")

	inspector._disconnect_graph()
	inspector.free()
	graph.free()

func test_message_states_truncated_unavailable_and_content_formatting() -> void:
	var graph := FakeGraph.new()
	var key := "t1/out>t2/in"
	graph.edges[key] = {"from": "t1", "from_port": "out", "to": "t2", "to_port": "in", "revision": 3, "created_revision": 3}
	_seed_events(graph, key, 3, [
		{"event_id": "trunc", "pending": true},
		{"event_id": "err", "pending": true},
		{"event_id": "content_only", "pending": true},
		{"event_id": "mismatch", "pending": true},
	])
	graph.sync_responses["trunc"] = {
		"result": {"event_id": "trunc", "text": "Cut off body", "payload": null, "content": null, "truncated": true},
	}
	graph.sync_responses["err"] = {"error": {"message": "not stored"}}
	graph.sync_responses["content_only"] = {
		"result": {"event_id": "content_only", "text": "", "payload": null, "content": [{"type": "text", "text": "block"}], "truncated": false},
	}
	graph.sync_responses["mismatch"] = {
		"result": {"event_id": "other", "text": "Wrong event", "payload": null, "content": null, "truncated": false},
	}
	var inspector := _make_inspector(graph, key)

	# Truncated
	_find_item(inspector, "trunc").collapsed = false
	expect(inspector.message_text.visible and inspector.message_text.text == "Cut off body", "Truncated message still shows available text")
	expect(not inspector.payload_text.visible, "Null payload hides Payload section")
	expect(inspector.message_status.visible and inspector.message_status.text == "Message truncated", "Truncated flag shows exact label")

	# Unavailable + retry on collapse/re-expand
	var err_item := _find_item(inspector, "err")
	err_item.collapsed = false
	expect(inspector.message_status.visible and inspector.message_status.text == "Message unavailable", "Error response shows Message unavailable")
	expect(not inspector.message_text.visible and not inspector.payload_text.visible, "Unavailable hides text and payload fields")
	err_item.collapsed = true
	graph.sync_responses["err"] = {
		"result": {"event_id": "err", "text": "Recovered", "payload": null, "content": null, "truncated": false},
	}
	err_item.collapsed = false
	expect(inspector.message_text.visible and inspector.message_text.text == "Recovered", "Re-expanding after unavailable retries fetch")

	# Structured content JSON
	_find_item(inspector, "content_only").collapsed = false
	expect(not inspector.message_text.visible and inspector.payload_text.visible, "Structured content without text displays under Payload")
	expect("\n  {" in inspector.payload_text.text and "\"type\": \"text\"" in inspector.payload_text.text, "Structured content formats as readable JSON")

	# Mismatched event_id rejected
	_find_item(inspector, "mismatch").collapsed = false
	expect(inspector.message_status.visible and inspector.message_status.text == "Message unavailable", "Mismatched event_id is rejected as unavailable")
	expect(not inspector.message_text.visible, "Mismatched event body is never shown")

	# Same rules as the shared Rust formatter (graph_inspector::message_details).
	var echoed := Inspector.parse_message_result({"result": {"event_id": "e", "text": "Hello", "payload": "Hello", "content": [], "truncated": false}}, "e")
	expect(bool(echoed.ok) and echoed.text == "Hello" and echoed.payload_json.is_empty(), "A payload equal to the text is not repeated under Payload")
	var same := Inspector.parse_message_result({"result": {"event_id": "e", "text": "", "payload": {"k": 1}, "content": {"k": 1}, "truncated": false}}, "e")
	expect(bool(same.ok) and not ("\"content\"" in str(same.payload_json)), "Content equal to the payload is shown once")
	var emptied := Inspector.parse_message_result({"result": {"event_id": "e", "text": "", "payload": null, "content": [], "truncated": true}}, "e")
	expect(bool(emptied.ok) and bool(emptied.truncated), "A body trimmed to nothing still reports truncation")

	inspector._disconnect_graph()
	inspector.free()
	graph.free()

func test_concurrency_guards_prevent_stale_or_out_of_order_message_overwrite() -> void:
	var graph := FakeGraph.new()
	graph.defer_mode = true
	var key := "t1/out>t2/in"
	graph.edges[key] = {"from": "t1", "from_port": "out", "to": "t2", "to_port": "in", "revision": 2, "created_revision": 2}
	_seed_events(graph, key, 2, [
		{"event_id": "a", "pending": true},
		{"event_id": "b", "pending": true},
		{"event_id": "c", "pending": true},
		{"event_id": "d", "pending": true},
		{"event_id": "h", "pending": false},
	])
	var inspector := _make_inspector(graph, key)

	# Out-of-order replies: expand a, expand b, resolve b first, then stale a
	var item_a := _find_item(inspector, "a")
	var item_b := _find_item(inspector, "b")
	item_a.collapsed = false
	expect(inspector.message_panel.visible and inspector.message_status.text == "Loading…", "In-flight expand shows Loading…")
	item_b.collapsed = false
	expect(graph.pending_replies.size() == 2, "Two concurrent message requests are in flight")
	var reply_a: PendingReply = graph.pending_replies[0]
	var reply_b: PendingReply = graph.pending_replies[1]
	reply_b.resolve({"result": {"event_id": "b", "text": "Body B", "payload": null, "content": null, "truncated": false}})
	expect(inspector.message_text.text == "Body B", "Active row B displays its loaded body")
	reply_a.resolve({"result": {"event_id": "a", "text": "Body A", "payload": null, "content": null, "truncated": false}})
	expect(inspector.selected == "b" and inspector.message_text.text == "Body B", "Late reply for row A does not overwrite active row B")
	item_a.select(0)
	inspector._select()
	expect(inspector.message_text.text == "Body A" and graph.calls.size() == 2, "Selecting already-expanded row A shows cached Body A without refetch")

	# Collapse before reply arrives discards stale response
	var item_c := _find_item(inspector, "c")
	item_c.collapsed = false
	var reply_c: PendingReply = graph.pending_replies[2]
	item_c.collapsed = true
	expect(not inspector.message_panel.visible, "Collapsing while loading hides panel immediately")
	reply_c.resolve({"result": {"event_id": "c", "text": "Body C", "payload": null, "content": null, "truncated": false}})
	expect(not inspector.message_panel.visible and not inspector._message_cache.has("c"), "Stale reply for collapsed row is ignored")

	# Tab switch invalidates in-flight request
	var item_d := _find_item(inspector, "d")
	item_d.collapsed = false
	var reply_d: PendingReply = graph.pending_replies[3]
	inspector._change_tab(false)
	reply_d.resolve({"result": {"event_id": "d", "text": "Body D", "payload": null, "content": null, "truncated": false}})
	expect(not inspector.message_panel.visible and not inspector._message_cache.has("d"), "Stale reply after tab switch is ignored")

	# Connection revision replacement invalidates in-flight request
	var item_h := _find_item(inspector, "h")
	item_h.collapsed = false
	var reply_h: PendingReply = graph.pending_replies[4]
	graph.edges[key].created_revision = 9
	graph.edges[key].revision = 9
	_seed_events(graph, key, 9, [{"event_id": "h", "pending": false}])
	inspector.refresh(true)
	reply_h.resolve({"result": {"event_id": "h", "text": "Old rev body", "payload": null, "content": null, "truncated": false}})
	expect(not inspector.message_panel.visible and not inspector._message_cache.has("h") and graph.calls.size() == 5, "Stale reply from previous connection revision is ignored without auto-fetching")

	inspector._disconnect_graph()
	inspector.free()
	graph.free()
