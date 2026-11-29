extends "../../../../tests/llm-e2e/replay/replay.gd"


func play() -> void:
	await camera_at_rest()
	var graph: Node = app.agent_api.graph
	var first: int = host.active_session_id
	var previous: Array = host.sessions.keys()
	host.create_terminal_window(PaneAddress.key(first))
	await owner_at_rest()
	var creation_deadline := Time.get_ticks_msec() + 10000
	while host.sessions.keys() == previous and Time.get_ticks_msec() < creation_deadline:
		await hold(0.1)
	var added: Array = host.sessions.keys().filter(func(id): return id not in previous)
	if not check(added.size() == 1, "The sender and receiver use separate fixture panes"): return
	var second: int = int(added[0])
	await hold(2.0)
	var mode := OS.get_environment("GRAFFITTY_CODEX_TEST_MODE")
	var work := OS.get_environment("GRAFFITTY_CODEX_TEST_WORK")
	if work.is_empty():
		check(false, "Run through tests/agents/codex_hooks_e2e.py MODE --graph")
		return
	var target := PaneAddress.key(second)
	var source := PaneAddress.key(first)
	host.sessions[second].term.send_text("cd '%s'; cod%s 'Say OK'\r" % [work, " --no-daemon" if mode == "local" else (" -c 'default_permissions=\":danger-full-access\"'" if mode == "overrides" else "")])
	var deadline := Time.get_ticks_msec() + 30000
	while Time.get_ticks_msec() < deadline:
		var state: Dictionary = graph.nodes.get(target, {})
		if state.has("session_id") and state.get("status") == "idle":
			break
		await hold(0.2)
	var state: Dictionary = graph.nodes.get(target, {})
	check(state.get("provider") == "codex", "Alias launches the real Codex executable and PID detection finds it")
	check(state.has("session_id"), "PID evidence identifies the thread without hooks")
	check(not state.has("launch_context"), "No Graffitty launch context or proxy")
	if not state.has("session_id"):
		print("DISCOVERY_STATE ", state)
		print(host.sessions[second].term.get_text(false))
		return
	check(not state.has("provider_home"), "Snapshots keep the provider home private")
	var command: Array = []
	OS.execute("ps", ["-p", str(int(state.pid)), "-o", "args="], command)
	check(not command.is_empty() and not "--remote" in str(command[0]), "Codex launch arguments are not rewritten")
	var session_id: String = state.session_id
	# Daemon shells may have no pane variables, or stale variables from another
	# pane. Both must resolve the current Codex thread rather than the emitter.
	for context_case in ["absent", "stale", "unbound"]:
		var clear_context: bool = context_case == "absent"
		var requested_thread: String = "11111111-1111-4111-8111-111111111111" if context_case == "unbound" else session_id
		var output := work.path_join("context-%s.json" % context_case)
		var unset := "-u GRAFFITTY_SOCKET -u GRAFFITTY_TOKEN -u GRAFFITTY_BIN -u GRAFFITTY_CODEX_CONTEXT" if clear_context else "-u GRAFFITTY_CODEX_CONTEXT"
		host.sessions[first].term.send_text("env %s CODEX_THREAD_ID='%s' gft graph adjacent > '%s'\r" % [unset, requested_thread, output])
		deadline = Time.get_ticks_msec() + 30000
		var response: Variant = null
		while Time.get_ticks_msec() < deadline:
			if FileAccess.file_exists(output):
				var text := FileAccess.get_file_as_string(output)
				if not text.strip_edges().is_empty():
					response = JSON.parse_string(text)
					if response != null: break
			await hold(0.2)
		if context_case == "unbound":
			check(response is Dictionary and response.get("error", {}).get("code") == "missing_context", "Unknown threads never fall back to inherited pane credentials")
		else:
			check(response is Dictionary and response.get("result", {}).get("self") == target, "Thread routing selects the correct pane with %s environment" % ("absent" if clear_context else "another pane's"))

	await graph.dispatch(first, "agent.event", {"provider": "adapter", "event": "SessionStart"})
	await graph.dispatch(first, "agent.register", {"inputs": [], "outputs": [{"id": "send", "mode":"send"}]})
	await graph.dispatch(first, "graph.connect", {"from": source, "to": target, "send": true})
	host.sessions[second].term.paste_text("unfinished draft")
	var sent: Dictionary = await graph.dispatch(first, "graph.send", {"to": target, "text": "Do not inject into the terminal"})
	if not check(sent.has("result"), "Fixture sends a graph event: " + str(sent.get("error", ""))): return
	var event_id: String = sent.result.event_id
	deadline = Time.get_ticks_msec() + 10000
	while graph.receipts.is_empty() and Time.get_ticks_msec() < deadline:
		await hold(0.2)
	check(not graph.receipts.is_empty(), "Native delivery resolves explicitly")
	if not graph.receipts.is_empty():
		check(graph.receipts[-1].get("status") == "queued in Codex", "Native queue accepts the message")
	var rollout_files: Array = []
	OS.execute("/usr/bin/find", [OS.get_environment("CODEX_HOME").path_join("sessions"), "-name", "*-" + session_id + ".jsonl"], rollout_files)
	var transcript := str(rollout_files[0]).strip_edges() if not rollout_files.is_empty() else ""
	var delivered := false
	deadline = Time.get_ticks_msec() + 25000
	while Time.get_ticks_msec() < deadline:
		if FileAccess.file_exists(transcript):
			for line in FileAccess.get_file_as_string(transcript).split("\n", false):
				var record: Variant = JSON.parse_string(line)
				if record is Dictionary and record.get("type") == "event_msg":
					var item: Dictionary = record.payload.get("item", {})
					if item.get("type") == "UserMessage" and str(item.get("client_id", "")).replace("-", "") == event_id: delivered = true
		if delivered and (mode == "daemon" or graph.queue_log.entries.get(event_id, {}).get("status") == "received in conversation"): break
		await hold(0.2)
	check(delivered, "The original Codex thread records the matching provider message ID")
	if mode != "daemon":
		check(graph.queue_log.entries.get(event_id, {}).get("status") == "received in conversation", "The hookless receiver confirms this graph event")
	check("unfinished draft" in host.sessions[second].term.get_text(false).get("text", ""), "Discovery and native delivery preserve the input draft")

	# Exit only the test-owned TUI and inspect its real native resume guidance.
	host.sessions[second].term.send_text(String.chr(21))
	await hold(0.3)
	host.sessions[second].term.send_text("/quit")
	await hold(0.3)
	host.sessions[second].term.send_text("\r")
	deadline = Time.get_ticks_msec() + 10000
	var screen := ""
	while Time.get_ticks_msec() < deadline:
		screen = host.sessions[second].term.get_text(false).get("text", "")
		if "codex resume " in screen: break
		await hold(0.2)
	check("codex resume " in screen and session_id in screen, "Native exit recommends the same session without a proxy socket")
	check(not "--remote" in screen and not "/tmp/codex-" in screen, "Resume guidance is portable outside Graffitty")
	if mode != "daemon":
		check(not "Disconnected from this task" in screen, "Embedded Codex keeps its normal exit semantics")
