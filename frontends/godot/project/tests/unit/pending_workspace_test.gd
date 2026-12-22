extends "res://tests/unit/test_case.gd"
const Backend := preload("res://scenes/session/RemoteSessionBackend.gd")
const Workspace := preload("res://scenes/session/ServerWorkspace.gd")
class Transport extends Node:
	signal acknowledged(message: Dictionary)
	signal state_changed(message: String)
	signal changed
	var connected := true
	var topology: Dictionary = {}
	var topology_received_revision := 1
	var sent: Array[Dictionary] = []
	var server_fonts := {"ready": true}
	func wire_id(id: int) -> int: return id
	func send_action(_kind: String, _id: int, values: Dictionary) -> int:
		sent.append(values.duplicate(true))
		return 40 + sent.size()
class Host extends Node:
	var layout_transaction := false
	var current_plugin := "bistro"
	var application := {"checkpoints":{"importing":false}}
	var workspace_layout := {"active":1,"tabs":[{"id":1,"focused":"t1","tree":{"windows":[{"pane":"t1","rect":Rect2(8,42,1000,700)}]}}]}
	# No view: the tab's focused pane is the one on screen.
	var workspace_view: Node = null
func fixture() -> Dictionary:
	var host := Host.new()
	var transport := Transport.new()
	transport.topology = {"authoritative_layout":true,"workspace_revision":1,"workspace_state":{"layout":{"tabs":{"1":Workspace.encode_tab(host.workspace_layout.tabs[0])}},"tabs":{"1":{"world":"flat","area":[0,34,1024,734]}},"active":1,"order":[1]}}
	var backend := Backend.new(transport)
	return {"host":host,"transport":transport,"backend":backend}
func test_world_choice_is_local_even_with_legacy_owner_metadata() -> void:
	var f := fixture()
	f.backend.commit_workspace(f.host)
	expect(f.transport.sent.is_empty() and not f.backend.work_pending(), "Choosing a world creates no owner edit")
	f.host.current_plugin = "flat-2d"
	f.backend.commit_workspace(f.host)
	expect(f.transport.sent.is_empty(), "Changing the world again remains entirely local")
	f.host.free(); f.transport.free()

func revision_conflict(f: Dictionary) -> void:
	f.transport.topology.workspace_revision += 1
	f.backend._workspace_ack({"type": "error", "request": f.backend.pending_edit,
		"message": "Workspace revision conflict: expected 1, current 2",
		"workspace_state": f.transport.topology.workspace_state})

func test_stale_activation_keeps_queued_drop_placement() -> void:
	var f := fixture()
	# Activation of the intermediate transferred tab is already in flight.
	f.backend.pending_edit = 40
	var pane: Dictionary = f.host.workspace_layout.tabs[0].tree.windows[0]
	pane.rect.position = Vector2(740, 443)
	pane.stashed = true
	f.backend.commit_workspace(f.host)
	revision_conflict(f)
	expect(f.transport.sent.size() == 1, "Rejected activation still sends the queued drop")
	if not f.transport.sent.is_empty():
		var placed: Dictionary = f.transport.sent[0].edit.layout.windows[0]
		expect(placed.rect[0] == 740 and placed.rect[1] == 443 and placed.stashed,
			"The exact preview position and stash classification survive the conflict")
	f.host.free(); f.transport.free()

func test_layout_revision_retry_keeps_latest_queued_placement() -> void:
	var f := fixture()
	var pane: Dictionary = f.host.workspace_layout.tabs[0].tree.windows[0]
	pane.rect.position.x = 500
	f.backend.commit_workspace(f.host)
	pane.rect.position.x = 740
	f.backend.commit_workspace(f.host)
	revision_conflict(f)
	expect(f.transport.sent.size() == 2, "Unrelated owner revision retries the pending layout")
	if f.transport.sent.size() == 2:
		expect(f.transport.sent[1].edit.layout.windows[0].rect[0] == 740,
			"Retry rebases the newest gesture against the rejected operation's original base")
	f.host.free(); f.transport.free()

## Another client moved the same pane first: its move stands, and this
## client is told its own move was dropped.
func test_layout_revision_retry_keeps_another_clients_newer_placement() -> void:
	var f := fixture()
	var rejected := [0]
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	f.host.workspace_layout.tabs[0].tree.windows[0].rect.position.x = 740
	f.backend.commit_workspace(f.host)
	f.transport.topology.workspace_state.layout.tabs["1"].windows[0].rect[0] = 300
	revision_conflict(f)
	expect(rejected[0] == 1, "The dropped move is reported")
	expect(f.transport.sent.size() == 1 and not f.backend.work_pending(), "Nothing overwrites the newer placement")
	f.host.free(); f.transport.free()

func test_layout_ack_does_not_change_the_local_world_or_send_it_to_owner() -> void:
	var f := fixture()
	f.host.workspace_layout.tabs[0].tree.windows[0].rect.size.x = 640
	f.backend.commit_workspace(f.host)
	expect(not f.transport.sent[0].edit.settings.has("world"), "Layout edits exclude the frontend world")
	f.host.current_plugin = "flat-2d"
	f.backend.commit_workspace(f.host)
	f.transport.topology.workspace_state.layout.tabs["1"] = f.transport.sent[0].edit.layout.duplicate(true)
	f.backend._workspace_ack({"type":"ack","request":41})
	expect(f.host.current_plugin == "flat-2d", "An older layout acknowledgement cannot change the selected renderer")
	for message in f.transport.sent:
		expect(not message.edit.settings.has("world"), "Subsequent edits also omit legacy world metadata")
	f.host.free(); f.transport.free()

func test_cancelled_geometry_is_an_explicit_reversal_of_in_flight_and_queued_resizes() -> void:
	var f := fixture()
	f.host.current_plugin = "flat"
	var pane: Dictionary = f.host.workspace_layout.tabs[0].tree.windows[0]
	var original: Rect2 = pane.rect
	pane.rect.size.x = 640
	f.backend.commit_workspace(f.host)
	var accepted: Dictionary = f.transport.sent[0].edit.layout.duplicate(true)
	pane.rect.size.x = 500
	f.backend.commit_workspace(f.host)
	pane.rect = original
	f.backend.commit_workspace(f.host)
	f.transport.topology.workspace_state.layout.tabs["1"] = accepted
	f.backend._workspace_ack({"type":"ack","request":41})
	expect(f.transport.sent.size() == 2, "Cancelling to an older canonical rectangle remains a queued edit")
	expect(f.transport.sent[1].edit.layout.windows[0].rect == [8.0,42.0,1000.0,700.0], "The cancellation reverses the accepted resize instead of becoming a no-op during rebasing")
	f.host.free(); f.transport.free()

func test_layout_barrier_ignores_unrelated_pane_operations() -> void:
	var f := fixture()
	f.backend.pending_operations[999] = true # An unrelated operation can outlive the layout.
	var completion := {"passed": false}
	f.backend.queued_edits["barrier:1"] = {"op": "barrier", "completion": completion}
	f.backend._send_workspace_edit()
	expect(completion.passed and f.backend.work_pending(), "Filetree's layout barrier passes while unrelated work remains pending")
	expect(f.transport.sent.is_empty(), "A local barrier does not invent a server edit")
	f.host.free(); f.transport.free()

func test_layout_barrier_waits_for_prior_ack_but_not_new_geometry() -> void:
	var f := fixture()
	f.host.workspace_layout.tabs[0].tree.windows[0].rect.position.x = 500
	f.backend.commit_workspace(f.host)
	var completion := {"passed": false}
	f.backend.queued_edits["barrier:1"] = {"op": "barrier", "completion": completion}
	f.backend._send_workspace_edit()
	expect(not completion.passed, "Filetree cannot overtake the earlier layout edit")
	f.host.workspace_layout.tabs[0].tree.windows[0].rect.position.x = 600
	f.backend.commit_workspace(f.host)
	f.transport.topology.workspace_state.layout.tabs["1"] = f.transport.sent[0].edit.layout.duplicate(true)
	f.backend._workspace_ack({"type":"ack", "request":41})
	expect(completion.passed and f.backend.work_pending(), "Later physics edits do not starve the already queued filetree action")
	f.host.free(); f.transport.free()

func test_graph_geometry_round_trips_and_maps_federated_endpoints() -> void:
	var graph := {"routes": {"t1/out>t2/in": ["t1", "t1/out>t2/in"]}, "reroutes": {"t1": {"position": Vector2(330, -20)}, "t1/out>t2/in": {"position": Vector2.ZERO}}}
	var wire := Workspace.encode_graph(graph)
	expect(Workspace.decode_graph(wire) == graph, "Canvas positions survive the wire representation")
	var mapped: Dictionary = Workspace.map_value(wire, func(id): return id + 100)
	expect(mapped.routes.has("t101/out>t102/in"), "Federated graph route keys map both endpoints")
	expect(mapped.routes["t101/out>t102/in"] == graph.routes["t1/out>t2/in"], "Waypoints named like panes or edges keep their identities")
	expect(mapped.reroutes == wire.reroutes, "Every waypoint still refers to the same geometry")
	expect(Workspace.map_value(mapped, func(id): return id - 100) == wire, "Namespace translation round-trips graph geometry")

func test_final_graph_commit_preserves_other_clients_different_node_move() -> void:
	var f := fixture()
	var original := {"routes": {"t1/out>t1/in": ["a", "b"]}, "reroutes": {"a": {"position": Vector2.ZERO}, "b": {"position": Vector2.ZERO}}}
	var group: Dictionary = f.host.workspace_layout.tabs[0]
	group.graph_visual = original.duplicate(true)
	f.transport.topology.workspace_state.layout.tabs["1"].graph_visual = Workspace.encode_graph(original)
	# The other client commits b while our local drag of a is still held.
	f.transport.topology.workspace_state.layout.tabs["1"].graph_visual.reroutes.b.position = [300, 400]
	group.graph_visual.reroutes.a.position = Vector2(100, 200)
	group._graph_base = original
	f.backend.commit_workspace(f.host)
	expect(f.transport.sent.size() == 1, "Release sends one graph edit")
	if not f.transport.sent.is_empty():
		var graph: Dictionary = f.transport.sent[0].edit.layout.graph_visual
		expect(graph.reroutes.a.position == [100.0, 200.0], "The local final position is committed")
		expect(graph.reroutes.b.position == [300.0, 400.0], "A concurrent different-node move is retained")
	f.host.free(); f.transport.free()

class GraphView extends Node:
	var agent_links: Node
class GraphHost extends Host:
	pass

func test_graph_drag_preview_is_not_sent_by_incidental_commit() -> void:
	var f := fixture()
	var host := GraphHost.new()
	host.workspace_layout = f.host.workspace_layout
	f.host.free()
	var view := GraphView.new()
	var overlay := preload("res://scenes/AgentGraphOverlay.gd").new()
	view.agent_links = overlay
	# Use the actual tool type to exercise the same gesture snapshot guard.
	var group: Dictionary = host.workspace_layout.tabs[0]
	var original := {"routes": {"t1/out>t1/in": ["a"]}, "reroutes": {"a": {"position": Vector2.ZERO}}}
	group.graph_visual = original.duplicate(true)
	f.transport.topology.workspace_state.layout.tabs["1"].graph_visual = Workspace.encode_graph(original)
	overlay.tools.tab_id = 1
	overlay.tools.before = {"visual": original.duplicate(true)}
	host.workspace_view = view
	for index in 20:
		group.graph_visual.reroutes.a.position = Vector2(index * 10, 50)
		f.backend.commit_workspace(host)
	expect(f.transport.sent.is_empty(), "Twenty drag samples cause no workspace messages")
	overlay.tools.before.clear()
	group._graph_base = original
	f.backend.commit_workspace(host)
	expect(f.transport.sent.size() == 1, "Releasing publishes exactly one final edit")
	host.free(); view.free(); overlay.free(); f.transport.free()

class ResizeView extends GraphView:
	var resizing := false
	func resizing_window() -> bool: return resizing

func test_pane_resize_preview_is_not_sent_by_incidental_commit() -> void:
	var f := fixture()
	var host := GraphHost.new()
	host.workspace_layout = f.host.workspace_layout
	f.host.free()
	var view := ResizeView.new()
	host.workspace_view = view
	var window: Dictionary = host.workspace_layout.tabs[0].tree.windows[0]
	var original: Rect2 = window.rect
	# A phone's terminal resize reply can trigger a metadata commit mid-drag.
	view.resizing = true
	window.rect = Rect2(original.position, original.size + Vector2(30, 30))
	f.backend.commit_workspace(host)
	expect(f.transport.sent.is_empty(), "An incidental commit during an edge drag publishes no preview")
	# A pinch cancellation restores the rectangle the owner already has.
	view.resizing = false
	window.rect = original
	f.backend.commit_workspace(host)
	expect(f.transport.sent.is_empty(), "A cancelled edge drag leaves nothing to publish")
	window.rect = Rect2(original.position, original.size + Vector2(30, 30))
	f.backend.commit_workspace(host)
	expect(f.transport.sent.size() == 1, "Releasing an edge drag publishes its final rectangle")
	host.free(); view.free(); f.transport.free()

func test_federation_commits_to_owning_transport_with_its_revision() -> void:
	var f := fixture()
	var federation := preload("res://scenes/remote/FederatedConnection.gd").new()
	federation.connections.append(f.transport)
	federation.owners[1] = f.transport
	federation.connected = true
	var backend := Backend.new(federation)
	f.host.workspace_layout.tabs[0].tree.windows[0].rect.position = Vector2(500, 300)
	backend.commit_workspace(f.host)
	expect(f.transport.sent.size() == 1, "Federated pane moves reach their server")
	if not f.transport.sent.is_empty():
		expect(f.transport.sent[0].expected_revision == 1, "Revision belongs to the owning transport")
		expect(f.transport.sent[0].edit.layout.windows[0].rect[0] == 500, "Final node position is shared")
	f.host.free(); f.transport.free(); federation.free()

func test_federation_preserves_each_servers_canonical_layout() -> void:
	var f := fixture()
	f.transport.topology.tabs = [{"id": 1, "title": "One", "layout": {}}]
	f.transport.topology.panes = [{"id": 1, "tab": 1}]
	var federation := preload("res://scenes/remote/FederatedConnection.gd").new()
	federation.connections.append(f.transport)
	federation.labels[f.transport] = "Server"
	federation._merge()
	expect(federation.topology.tabs[0].canonical_layout == f.transport.topology.workspace_state.layout.tabs["1"], "Combined clients receive the owning server's layout")
	expect(federation.topology.panes[0].authoritative_layout, "Grid changes cannot replace shared pane geometry")
	f.host.free(); f.transport.free(); federation.free()


func deliver(f: Dictionary) -> void:
	if f.backend.pending_edit < 0: return
	var payload: Dictionary = f.transport.sent[-1]
	var state: Dictionary = f.transport.topology.workspace_state
	if int(payload.expected_revision) == int(f.transport.topology.workspace_revision):
		if payload.edit.op == "tab": state.layout.tabs[str(payload.edit.tab)] = payload.edit.layout.duplicate(true)
		f.transport.topology.workspace_revision += 1
		f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": {"revision": f.transport.topology.workspace_revision}})
	else:
		f.backend._workspace_ack({"type": "error", "request": f.backend.pending_edit,
			"message": "Workspace revision conflict: expected %d, current %d" % [payload.expected_revision, f.transport.topology.workspace_revision],
			"workspace_state": state})
	present(f)


## What the client shows after an owner update, as RemoteClient applies it,
## then records as the base of the next edit.
## `held` is what a held gesture edits (WorkspaceView.held_layout): its
## preview stays on screen (RemoteClient.keep_held_preview).
func present(f: Dictionary, held := {}) -> void:
	var canonical: Dictionary = f.transport.topology.workspace_state.layout.tabs["1"]
	var shown: Dictionary = f.backend.presentation_layout(1, canonical)
	var decoded: Dictionary = Workspace.decode_tab(1, shown)
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	var previous_tree: Dictionary = tab.tree.duplicate(true)
	tab.tree = decoded.tree
	tab.focused = decoded.focused
	if not held.is_empty(): preload("res://scenes/remote/RemoteClient.gd").keep_held_preview(previous_tree, tab.tree, held)
	f.backend.note_presented(1, Workspace.encode_tab(tab), held)


func owner_change(f: Dictionary, change: Callable) -> void:
	change.call(f.transport.topology.workspace_state.layout.tabs["1"])
	f.transport.topology.workspace_revision += 1
	present(f)


func local_window(f: Dictionary, pane: String) -> Dictionary:
	for window in f.host.workspace_layout.tabs[0].tree.windows:
		if window.pane == pane: return window
	return {}


func owner_window(f: Dictionary, pane: String) -> Dictionary:
	for window in f.transport.topology.workspace_state.layout.tabs["1"].windows:
		if str(window.key) == pane: return window
	return {}


func drain(f: Dictionary) -> void:
	for i in 20:
		if f.backend.pending_edit < 0 and f.backend.queued_edits.is_empty(): return
		deliver(f)
		f.backend._send_workspace_edit()


func add_owner_pane(layout: Dictionary, key: String, x: float) -> void:
	layout.windows.append({"key": key, "shown": true, "stashed": false, "graph_floating": false, "rect": [x, 42.0, 300.0, 300.0]})


func test_second_move_after_owner_split_survives() -> void:
	var f := fixture()
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	owner_change(f, func(layout): add_owner_pane(layout, "t2", 520))
	expect(local_window(f, "t1").rect.position.x == 500, "The client keeps showing the move")
	local_window(f, "t1").rect.position.x = 740
	f.backend.commit_workspace(f.host)
	drain(f)
	expect(owner_window(f, "t1").rect[0] == 740.0 and not owner_window(f, "t2").is_empty(), "The second move reaches the owner with the split pane")
	f.host.free(); f.transport.free()


func test_reversed_move_after_owner_split_survives() -> void:
	var f := fixture()
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	owner_change(f, func(layout): add_owner_pane(layout, "t2", 520))
	# Back to where the owner still has it: an absolute target, not a no-op.
	local_window(f, "t1").rect.position.x = 8
	f.backend.commit_workspace(f.host)
	drain(f)
	expect(owner_window(f, "t1").rect[0] == 8.0, "The reversal wins over the in-flight move")
	f.host.free(); f.transport.free()


func test_owner_move_of_one_pane_keeps_a_stash_of_another() -> void:
	var f := fixture()
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	# The owner splits and also moves t1.
	owner_change(f, func(layout):
		add_owner_pane(layout, "t2", 520)
		layout.windows[0].rect[1] = 90)
	var t2 := local_window(f, "t2")
	t2.stashed = true
	t2.rect = Rect2(1300, 80, 320, 200)
	f.backend.commit_workspace(f.host)
	drain(f)
	expect(owner_window(f, "t2").stashed and owner_window(f, "t2").rect[0] == 1300.0, "The stash of t2 survives the owner's t1 move")
	expect(owner_window(f, "t1").rect[1] == 90.0 and owner_window(f, "t1").rect[0] == 8.0, "The owner's newer t1 move stands")
	f.host.free(); f.transport.free()


func test_retry_keeps_an_in_flight_claim() -> void:
	var f := fixture()
	f.backend.fit_main_view = true
	f.transport.topology.tabs = [{"id": 1, "size_owner": "other"}]
	f.backend.claiming[1] = {"rect": Rect2(0, 34, 800, 600), "revision": -1, "sent": false, "at": Time.get_ticks_msec()}
	f.backend.commit_workspace(f.host)
	expect(f.transport.sent.size() == 1 and f.transport.sent[0].get("claim", false), "The Main View claim is in flight")
	# A move queues behind it; the claim then meets a revision conflict.
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	revision_conflict(f)
	expect(f.transport.sent.size() == 2 and f.transport.sent[1].get("claim", false), "The retry still claims Main")
	if f.transport.sent.size() == 2:
		expect(f.transport.sent[1].edit.settings.area == [0.0, 34.0, 800.0, 600.0] and f.transport.sent[1].edit.layout.windows[0].rect[0] == 500.0, "It carries the claimed area and the move")
	f.host.free(); f.transport.free()


## Bridge test of the Rust replay: random interleavings of local moves,
## reversals and stashes with owner splits, closes and moves (of the same and
## other panes) and lost revisions. Every local operation on a surviving pane
## reaches the owner unless the owner moved that pane in between; then the
## owner's move stands and a conflict is reported.
func test_random_interleavings_keep_every_local_operation_on_surviving_panes() -> void:
	for round in 150:
		var f := fixture()
		var rejected := [0]
		f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
		# Panes whose pending local move met a newer owner move, until the user
		# moves them again (a new change from what they then saw).
		var contested := {}
		var expected := {"t1": {"x": 8.0, "stashed": false}}
		var next_pane := 2
		for step in 14:
			var panes: Array = f.transport.topology.workspace_state.layout.tabs["1"].windows.map(func(w): return str(w.key))
			var roll := rng.randi_range(0, 9)
			var pane: String = panes[rng.randi_range(0, panes.size() - 1)]
			if roll <= 3 and not local_window(f, pane).is_empty():
				var x: float = [8.0, 500.0, 740.0][rng.randi_range(0, 2)] # Reversals included.
				local_window(f, pane).rect.position.x = x
				f.backend.commit_workspace(f.host)
				expected[pane].x = x
				contested.erase(pane)
			elif roll == 4 and not local_window(f, pane).is_empty():
				var stashed: bool = not local_window(f, pane).get("stashed", false)
				local_window(f, pane).stashed = stashed
				f.backend.commit_workspace(f.host)
				expected[pane].stashed = stashed
			elif roll == 5:
				var key := "t%d" % next_pane
				next_pane += 1
				var x := float(rng.randi_range(0, 900))
				owner_change(f, func(layout): add_owner_pane(layout, key, x))
				expected[key] = {"x": x, "stashed": false}
			elif roll == 6 and panes.size() > 1:
				owner_change(f, func(layout): layout.windows = layout.windows.filter(func(w): return str(w.key) != pane))
				expected.erase(pane)
			elif roll == 7:
				var x := float(rng.randi_range(0, 900))
				# The owner's move stands unless a local move of that pane is pending.
				var pending := false
				for op in pending_ops(f): pending = pending or (op.get("kind") == "window" and op.get("pane") == pane and op.get("field") == "rect")
				owner_change(f, func(layout):
					for w in layout.windows: if str(w.key) == pane: w.rect[0] = x)
				# The owner's newer move wins over a pending local one.
				expected[pane].x = x
				if pending: contested[pane] = true
			else:
				deliver(f)
				f.backend._send_workspace_edit()
		drain(f)
		var ok: bool = not f.backend.work_pending()
		for pane in expected:
			var owner := owner_window(f, pane)
			ok = ok and not owner.is_empty() and owner.rect[0] == expected[pane].x and owner.stashed == expected[pane].stashed
		ok = ok and (contested.is_empty() or rejected[0] > 0)
		if not expect(ok, "Round %d: the owner has every local operation or reported the conflict (%s, owner %s)" % [round, expected, f.transport.topology.workspace_state.layout.tabs["1"].windows]):
			f.host.free(); f.transport.free()
			return
		f.host.free(); f.transport.free()


func pending_ops(f: Dictionary) -> Array:
	var ops: Array = f.backend.pending_tab_edit.get("ops", []).duplicate()
	ops.append_array(f.backend.queued_edits.get("tab:1", {}).get("ops", []))
	return ops


func test_a_claim_always_carries_this_windows_area() -> void:
	var f := fixture()
	f.backend.fit_main_view = true
	f.transport.topology.tabs = [{"id": 1, "size_owner": "other"}]
	# This window's area already equals the owner's.
	f.backend.claiming[1] = {"rect": Rect2(0, 34, 1024, 734), "revision": -1, "sent": false, "at": Time.get_ticks_msec()}
	f.backend.commit_workspace(f.host)
	# A competing client resizes Main meanwhile; the claim meets a conflict.
	f.transport.topology.workspace_state.tabs["1"].area = [0, 34, 480, 860]
	revision_conflict(f)
	expect(f.transport.sent.size() == 2 and f.transport.sent[1].get("claim", false), "The retry still claims")
	if f.transport.sent.size() == 2:
		expect(f.transport.sent[1].edit.settings.area == [0.0, 34.0, 1024.0, 734.0], "The claim sizes Main to this window, not the competitor's 480x860")
	f.host.free(); f.transport.free()


func test_balance_sizes_after_an_in_flight_gap_edit_is_sent() -> void:
	var f := fixture()
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 488, 700)})
	tab.tree.tiling = true
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1", "weight": 1.6}, {"pane": "t2", "weight": 0.4}]}
	f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
	f.backend.note_presented(1, Workspace.encode_tab(tab))
	# A gap edit is in flight.
	tab.tree.tiling_gap = 16.0
	f.backend.commit_workspace(f.host)
	# Balance Sizes edits the live tile dictionary in place.
	tab.tree.tiles.children[0].weight = 1.0
	tab.tree.tiles.children[1].weight = 1.0
	f.backend.commit_workspace(f.host)
	deliver(f)
	f.backend._send_workspace_edit()
	deliver(f)
	var tiles: Dictionary = f.transport.topology.workspace_state.layout.tabs["1"].tiles
	expect(tiles.children[0].get("weight", 1.0) == 1.0 and tiles.children[1].get("weight", 1.0) == 1.0, "The balanced sizes reach the owner (%s)" % [tiles])
	f.host.free(); f.transport.free()


func test_a_dropped_tile_operation_is_reported() -> void:
	var f := fixture()
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 488, 700)})
	tab.tree.tiling = true
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
	f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
	f.backend.note_presented(1, Workspace.encode_tab(tab))
	var rejected := [0]
	var messages := []
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	f.transport.state_changed.connect(func(message): messages.append(message))
	# The user resizes the tiles; the owner re-tiles first.
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1", "weight": 1.5}, {"pane": "t2", "weight": 0.5}]}
	f.backend.commit_workspace(f.host)
	f.transport.topology.workspace_state.layout.tabs["1"].tiles = {"axis": "v", "children": [{"pane": "t2"}, {"pane": "t1"}]}
	revision_conflict(f)
	expect(rejected[0] == 1 and messages.any(func(m): return "tiles" in m), "The dropped tile change reaches the user (%s)" % [messages])
	f.host.free(); f.transport.free()


func test_move_then_owner_split_then_stash_keeps_both() -> void:
	var f := fixture()
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	# The owner splits from its own pre-move layout.
	owner_change(f, func(layout): add_owner_pane(layout, "t2", 520))
	expect(local_window(f, "t1").rect.position.x == 500, "The in-flight move stays on screen")
	var t2 := local_window(f, "t2")
	t2.stashed = true
	t2.rect = Rect2(1300, 80, 320, 200)
	f.backend.commit_workspace(f.host)
	drain(f)
	expect(owner_window(f, "t1").rect[0] == 500.0 and owner_window(f, "t2").stashed, "Both the move and the stash reach the owner")
	f.host.free(); f.transport.free()


func test_switching_split_axis_during_an_in_flight_move_is_sent() -> void:
	var f := fixture()
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 488, 700)})
	tab.tree.tiling = true
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
	f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
	f.backend.note_presented(1, Workspace.encode_tab(tab))
	# A move is in flight; then the split flips to vertical in place.
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	tab.tree.tiles.axis = "v"
	f.backend.commit_workspace(f.host)
	revision_conflict(f)
	drain(f)
	expect(f.transport.topology.workspace_state.layout.tabs["1"].tiles.axis == "v", "The vertical split reaches the owner, not the horizontal base")
	f.host.free(); f.transport.free()


func test_reversal_shows_when_the_owner_applied_the_first_move_before_its_ack() -> void:
	var f := fixture()
	var rejected := [0]
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	local_window(f, "t1").rect.position.x = 500
	f.backend.commit_workspace(f.host)
	local_window(f, "t1").rect.position.x = 8
	f.backend.commit_workspace(f.host)
	# The owner applied the in-flight move; its update arrives before the ack.
	owner_change(f, func(layout): layout.windows[0].rect[0] = 500.0)
	expect(local_window(f, "t1").rect.position.x == 8 and rejected[0] == 0, "The reversal stays on screen, with no conflict reported")
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": {"revision": f.transport.topology.workspace_revision}})
	f.backend._send_workspace_edit()
	drain(f)
	expect(owner_window(f, "t1").rect[0] == 8.0 and rejected[0] == 0, "The reversal reaches the owner")
	f.host.free(); f.transport.free()


## An owner update arrives mid-drag: RemoteClient keeps the held preview on
## screen, and the base stays where the drag began.
func present_holding(f: Dictionary, pane: String) -> void:
	present(f, {"windows": [pane], "fields": ["physics_anchor"]})


func test_a_drag_spanning_an_owner_update_is_sent() -> void:
	for release_x in [300.0, 450.0]:
		var f := fixture()
		var rejected := [0]
		f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
		local_window(f, "t1").rect.position.x = 300 # Drag preview, not committed.
		add_owner_pane(f.transport.topology.workspace_state.layout.tabs["1"], "t2", 900)
		f.transport.topology.workspace_revision += 1
		present_holding(f, "t1")
		local_window(f, "t1").rect.position.x = release_x
		f.backend.commit_workspace(f.host) # Release.
		drain(f)
		expect(owner_window(f, "t1").rect[0] == release_x and rejected[0] == 0, "Releasing at %s moves t1 there, with no conflict" % release_x)
		f.host.free(); f.transport.free()


## t24 and t22: a divider drag spans an owner change of the same split. The
## drag rebuilds its preview from the tiles it began with (WorkspaceView
## _update_tile_resize); on release the owner's split stands, and this
## client is told its resize was dropped.
func test_a_divider_drag_spanning_an_owner_split_change_reports_a_conflict() -> void:
	for owner_tiles in [{"axis": "v", "children": [{"pane": "t1"}, {"pane": "t2"}]},
			{"axis": "h", "children": [{"pane": "t1", "weight": 1.6}, {"pane": "t2", "weight": 0.4}]}]:
		var f := fixture()
		var tab: Dictionary = f.host.workspace_layout.tabs[0]
		tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 488, 700)})
		tab.tree.tiling = true
		tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
		f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
		f.backend.note_presented(1, Workspace.encode_tab(tab))
		var rejected := [0]
		f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
		var before: Dictionary = tab.tree.tiles.duplicate(true) # The drag begins.
		# The owner's change arrives mid-drag and is shown.
		f.transport.topology.workspace_state.layout.tabs["1"].tiles = owner_tiles.duplicate(true)
		f.transport.topology.workspace_revision += 1
		var canonical: Dictionary = f.transport.topology.workspace_state.layout.tabs["1"]
		tab.tree = Workspace.decode_tab(1, f.backend.presentation_layout(1, canonical)).tree
		f.backend.note_presented(1, Workspace.encode_tab(tab), {"windows": [], "fields": ["tiles"]})
		# The next motion rebuilds the horizontal tiles; then release at 40/60.
		var dragged: Dictionary = before.duplicate(true)
		dragged.children[0].weight = 0.8
		dragged.children[1].weight = 1.2
		tab.tree.tiles = dragged
		f.backend.commit_workspace(f.host)
		drain(f)
		var tiles: Dictionary = f.transport.topology.workspace_state.layout.tabs["1"].tiles
		expect(tiles == owner_tiles and rejected[0] == 1, "The owner's split stands and the dropped resize is reported (%s, %d)" % [tiles, rejected[0]])
		f.host.free(); f.transport.free()


## t24 and t22: two moves queued behind an in-flight request, neither sent;
## another client moves the pane to the first value meanwhile. That move is
## someone else's: it stands and the conflict is reported.
func test_a_value_only_queued_here_is_not_this_clients_write() -> void:
	for first in [300.0, 500.0]:
		var f := fixture()
		var rejected := [0]
		f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
		f.host.workspace_layout.tabs[0].tree.tiling_gap = 12.0
		f.backend.commit_workspace(f.host) # In flight.
		local_window(f, "t1").rect.position.x = first
		f.backend.commit_workspace(f.host)
		local_window(f, "t1").rect.position.x = first + 300
		f.backend.commit_workspace(f.host)
		owner_change(f, func(layout): layout.windows[0].rect[0] = first)
		drain(f)
		expect(owner_window(f, "t1").rect[0] == first and rejected[0] == 1,
			"Another client's move to %s stands and is reported (owner %s, %d)" % [first, owner_window(f, "t1").rect[0], rejected[0]])
		f.host.free(); f.transport.free()


## t23: stash then unstash queued behind an in-flight request; another
## client stashes the pane meanwhile. Its stash stands.
func test_a_queued_stash_and_unstash_keeps_another_clients_stash() -> void:
	var f := fixture()
	var rejected := [0]
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	f.host.workspace_layout.tabs[0].tree.tiling_gap = 12.0
	f.backend.commit_workspace(f.host) # In flight.
	local_window(f, "t1").stashed = true
	f.backend.commit_workspace(f.host)
	local_window(f, "t1").stashed = false
	f.backend.commit_workspace(f.host)
	owner_change(f, func(layout): layout.windows[0].stashed = true)
	drain(f)
	expect(owner_window(f, "t1").get("stashed", false) and rejected[0] == 1, "The other client's stash stands and is reported")
	f.host.free(); f.transport.free()


## t24 #4: while t1 is held, the owner moves t2 to 1234; t1 is released;
## the owner moves t2 back to 900 before the release lands. Only t1 is held,
## so t2's base followed the owner: the retry leaves t2 at 900.
func test_a_held_drag_holds_only_its_own_pane() -> void:
	var f := fixture()
	add_owner_pane(f.transport.topology.workspace_state.layout.tabs["1"], "t2", 900)
	f.transport.topology.workspace_revision += 1
	present(f)
	var rejected := [0]
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	local_window(f, "t1").rect.position.x = 300 # Drag preview.
	f.transport.topology.workspace_state.layout.tabs["1"].windows[1].rect[0] = 1234.0
	f.transport.topology.workspace_revision += 1
	present_holding(f, "t1")
	local_window(f, "t1").rect.position.x = 450
	f.backend.commit_workspace(f.host) # Release.
	f.transport.topology.workspace_state.layout.tabs["1"].windows[1].rect[0] = 900.0
	f.transport.topology.workspace_revision += 1 # The release meets a revision conflict.
	drain(f)
	expect(owner_window(f, "t1").rect[0] == 450.0, "The drag lands")
	expect(owner_window(f, "t2").rect[0] == 900.0 and rejected[0] == 0, "t2 stays where the owner put it last (%s)" % owner_window(f, "t2").rect[0])
	f.host.free(); f.transport.free()


## t23: drag a divider, then an unrelated owner update replaces the shown
## tree, then release without moving again. The update keeps the divider's
## preview (RemoteClient.keep_held_preview), so the resize is committed.
func test_a_divider_released_after_an_owner_update_keeps_its_resize() -> void:
	var f := fixture()
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 488, 700)})
	tab.tree.tiling = true
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
	f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
	f.backend.note_presented(1, Workspace.encode_tab(tab))
	var rejected := [0]
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	# The drag's last motion.
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1", "weight": 0.8}, {"pane": "t2", "weight": 1.2}]}
	# An unrelated owner update (the gap) arrives and is shown.
	f.transport.topology.workspace_state.layout.tabs["1"].gap = 12.0
	f.transport.topology.workspace_revision += 1
	present(f, {"windows": [], "fields": ["tiles"]})
	tab = f.host.workspace_layout.tabs[0]
	expect(is_equal_approx(float(tab.tree.tiles.children[0].get("weight", 1.0)), 0.8), "The preview stays on screen")
	f.backend.commit_workspace(f.host) # Release, no further motion.
	drain(f)
	var tiles: Dictionary = f.transport.topology.workspace_state.layout.tabs["1"].tiles
	expect(is_equal_approx(float(tiles.children[0].get("weight", 1.0)), 0.8) and rejected[0] == 0, "The resize reaches the owner (%s)" % [tiles])
	expect(f.transport.topology.workspace_state.layout.tabs["1"].gap == 12.0, "The owner's gap stands")
	f.host.free(); f.transport.free()


class HeldPane extends RefCounted:
	var _dragging := false
	var _resizing := false


## t24 #3: RemoteClient reads what a gesture holds from the tab it is about
## to replace, so a header drag is still found after the tabs are cleared.
func test_a_held_header_drag_is_found_in_the_replaced_tab() -> void:
	var View := preload("res://scenes/WorkspaceView.gd")
	var dragged := HeldPane.new()
	dragged._dragging = true
	var tab := {"id": 1, "tree": {"windows": [{"pane": "t1", "rect": Rect2(0, 0, 10, 10)}, {"pane": "t2", "rect": Rect2(20, 0, 10, 10)}]}}
	var held: Dictionary = View.held_fields(tab, {"t1": dragged, "t2": HeldPane.new()}, {}, "")
	expect(held.windows == ["t1"] and "physics_anchor" in held.fields, "The dragged pane and its anchor are held (%s)" % [held])
	expect(View.held_fields({"id": 2, "tree": {"windows": []}}, {"t1": dragged}, {}, "").is_empty(), "Another tab holds nothing")
	expect(View.held_fields(tab, {}, {"tab": 1}, "").fields == ["tiles"], "A divider drag holds the tiles")


## t17: t1 is dragged; the owner moves t2 520 -> 600, shown here; t1 is
## released at 100; the owner moves t2 back to 520 before it lands. The
## retry sends no t2 change: t2 stays at 520.
func test_a_released_drag_does_not_resend_an_owner_move_it_only_showed() -> void:
	var f := fixture()
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 300, 300)})
	f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
	f.backend.note_presented(1, Workspace.encode_tab(tab))
	owner_window(f, "t2").rect[0] = 600.0
	f.transport.topology.workspace_revision += 1
	present_holding(f, "t1")
	local_window(f, "t1").rect.position.x = 100
	f.backend.commit_workspace(f.host) # Release.
	expect(not f.backend.pending_tab_edit.get("ops", []).any(func(op): return op.get("pane", "") == "t2"), "The release carries no t2 change")
	owner_window(f, "t2").rect[0] = 520.0
	revision_conflict(f)
	drain(f)
	expect(owner_window(f, "t2").rect[0] == 520.0 and owner_window(f, "t1").rect[0] == 100.0, "t2 stays at 520, t1 lands at 100")
	f.host.free(); f.transport.free()


## t23: a rect-only drag of t1; the owner turns t1's graph_floating on,
## shown here, then off again before the release lands. The release sends
## only the rect, so the owner's last choice stands.
func test_a_held_drag_holds_only_its_windows_rect() -> void:
	var f := fixture()
	f.backend.note_presented(1, Workspace.encode_tab(f.host.workspace_layout.tabs[0]))
	local_window(f, "t1").rect.position.x = 300 # Drag preview.
	owner_window(f, "t1").graph_floating = true
	f.transport.topology.workspace_revision += 1
	present_holding(f, "t1")
	expect(local_window(f, "t1").get("graph_floating", false), "The owner's switch shows mid-drag")
	local_window(f, "t1").rect.position.x = 450
	f.backend.commit_workspace(f.host) # Release.
	expect(not f.backend.pending_tab_edit.get("ops", []).any(func(op): return op.get("field", "") == "graph_floating"), "The release carries only the rect")
	owner_window(f, "t1").graph_floating = false
	revision_conflict(f)
	drain(f)
	expect(owner_window(f, "t1").rect[0] == 450.0 and not owner_window(f, "t1").graph_floating, "The drag lands; graph_floating stays off")
	f.host.free(); f.transport.free()


## t24: a divider is held; the owner adds a tiled pane, shown here; the
## release comes with no further motion. The preview is kept, and the
## resize meets the owner's new split: reported, never silently lost.
func test_a_divider_released_after_the_owner_adds_a_pane_reports_it() -> void:
	var f := fixture()
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	tab.tree.windows.append({"pane": "t2", "rect": Rect2(520, 42, 488, 700)})
	tab.tree.tiling = true
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
	f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
	f.backend.note_presented(1, Workspace.encode_tab(tab))
	var rejected := [0]
	f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
	tab.tree.tiles = {"axis": "h", "children": [{"pane": "t1", "weight": 0.8}, {"pane": "t2", "weight": 1.2}]}
	var owner: Dictionary = f.transport.topology.workspace_state.layout.tabs["1"]
	add_owner_pane(owner, "t3", 900)
	owner.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}, {"pane": "t3"}]}
	f.transport.topology.workspace_revision += 1
	present(f, {"windows": [], "fields": ["tiles"]})
	tab = f.host.workspace_layout.tabs[0]
	expect(is_equal_approx(float(tab.tree.tiles.children[0].get("weight", 1.0)), 0.8), "The preview stays on screen")
	f.backend.commit_workspace(f.host) # Release, no further motion.
	drain(f)
	expect(rejected[0] == 1 and owner.tiles.children.size() == 3, "The owner's split stands and the dropped resize is reported")
	# A pane the held tiles name is closed: the preview cannot be kept.
	var Client := preload("res://scenes/remote/RemoteClient.gd")
	var shown := {"windows": [{"pane": "t1", "rect": Rect2(0, 0, 10, 10)}], "tiles": {"pane": "t1"}}
	expect(not Client.keep_held_preview({"tiles": {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}}, shown, {"windows": [], "fields": ["tiles"]}), "Tiles naming a closed pane are not kept")
	f.host.free(); f.transport.free()


## t22 and t17: t1 is resized; the owner stashes it, shown here; the resize
## is released; the owner unstashes it before the release lands. Only the
## rect is held, so the retry does not stash it again.
func test_a_held_resize_does_not_resend_an_owner_stash() -> void:
	var f := fixture()
	f.backend.note_presented(1, Workspace.encode_tab(f.host.workspace_layout.tabs[0]))
	local_window(f, "t1").rect.size.x = 700 # Resize preview.
	owner_window(f, "t1").stashed = true
	f.transport.topology.workspace_revision += 1
	present(f, {"windows": ["t1"], "fields": []})
	f.backend.commit_workspace(f.host) # Release.
	expect(not f.backend.pending_tab_edit.get("ops", []).any(func(op): return op.get("field", "") == "stashed"), "The release carries only the rect")
	owner_window(f, "t1").stashed = false
	revision_conflict(f)
	drain(f)
	expect(owner_window(f, "t1").rect[2] == 700.0 and not owner_window(f, "t1").stashed, "The resize lands; t1 stays unstashed")
	f.host.free(); f.transport.free()


## What RemoteClient shows mid-drag: the owner's layout with the held
## preview kept and this window's own focus kept over the owner's.
func present_holding_own_focus(f: Dictionary, pane: String) -> void:
	var focus: String = f.host.workspace_layout.tabs[0].focused
	present_holding(f, pane)
	var tab: Dictionary = f.host.workspace_layout.tabs[0]
	if not local_window(f, focus).is_empty(): tab.focused = focus
	f.backend.note_presented(1, Workspace.encode_tab(tab), {"windows": [pane], "fields": ["physics_anchor"]})


## GPUI's stash_drop case 2 on Godot's path: a stashed pane is dragged to a
## free stashed spot while an unrelated focus change commits a newer owner
## revision, either mid-drag or between the release's send and its ack.
## The drop keeps its stashed spot, the release sends no focus, and the
## owner's focus change stands. Nothing is reported as a conflict.
func test_a_stashed_drag_spanning_an_owner_focus_change_keeps_both() -> void:
	for focus_after_send in [false, true]:
		var f := fixture()
		var rejected := [0]
		f.backend.workspace_rejected.connect(func(): rejected[0] += 1)
		var tab: Dictionary = f.host.workspace_layout.tabs[0]
		tab.tree.windows.append({"pane": "t2", "rect": Rect2(1300, 42, 300, 300), "stashed": true})
		tab.tree.windows.append({"pane": "t3", "rect": Rect2(1300, 400, 300, 300), "stashed": true})
		f.transport.topology.workspace_state.layout.tabs["1"] = Workspace.encode_tab(tab).duplicate(true)
		f.backend.note_presented(1, Workspace.encode_tab(tab))
		local_window(f, "t2").rect.position = Vector2(1700, 800) # Drag preview.
		if not focus_after_send:
			f.transport.topology.workspace_state.layout.tabs["1"].focused = "t3"
			f.transport.topology.workspace_revision += 1
			present_holding_own_focus(f, "t2")
			expect(local_window(f, "t2").rect.position == Vector2(1700, 800), "The owner's focus revision keeps the drag preview")
		local_window(f, "t2").rect.position = Vector2(1750, 820)
		f.backend.commit_workspace(f.host) # Release.
		var ops: Array = f.backend.pending_tab_edit.get("ops", [])
		expect(not ops.any(func(op): return op.get("field", "") == "focused"), "The release sends no focus (%s)" % focus_after_send)
		expect(ops.any(func(op): return op.get("pane", "") == "t2" and op.get("field", "") == "rect"), "The release sends t2's drop (%s)" % focus_after_send)
		if focus_after_send:
			f.transport.topology.workspace_state.layout.tabs["1"].focused = "t3"
			revision_conflict(f)
		drain(f)
		var t2: Dictionary = owner_window(f, "t2")
		expect(t2.rect[0] == 1750.0 and t2.rect[1] == 820.0 and t2.stashed, "t2 keeps its stashed drop spot (%s)" % focus_after_send)
		expect(str(f.transport.topology.workspace_state.layout.tabs["1"].focused) == "t3", "The owner's focus change stands (%s)" % focus_after_send)
		expect(rejected[0] == 0, "Nothing is reported as a conflict (%s)" % focus_after_send)
		f.host.free(); f.transport.free()
