extends "res://tests/unit/test_case.gd"
## One layout (and graph sync) per frame while Cmd+B slides the docks and the
## server answers this window's area claim (graph_dock_slide_sync smoke):
## - a topology install leaves its layout to _refresh_body(), which lays the
##   pass out once, after fonts and chromiums; the shared move follows it;
## - a sliding dock transition samples before the session transport, so the
##   topology refresh lays out the newest docks and stands in for the view's
##   queued dock refresh. A capture hold keeps the default order.
const Client := preload("res://scenes/remote/RemoteClient.gd")
const Transition := preload("res://scenes/DockVisibilityTransition.gd")
const WorkspaceLayout := preload("res://scenes/WorkspaceLayout.gd")
const ServerWorkspace := preload("res://scenes/session/ServerWorkspace.gd")


class Calls extends RefCounted:
	var entries := []


## RemoteClient reads the graph tools as a Node.
class Tools extends Node:
	var tab_id := -1
	var before := {}


class Links extends RefCounted:
	var tools := Tools.new()


class View extends Node:
	var calls: Calls
	var agent_links := Links.new()
	var moves: Array[Dictionary] = []
	func held_layout(_tab: Dictionary) -> Dictionary: return {}
	func drop_tile_resize(_tab: int) -> void: pass
	func animate_shared_move(previous: Dictionary) -> void:
		moves.append(previous)
		calls.entries.append("move")
	func lay_out_then_shared_move(lay_out: Callable, previous: Dictionary) -> void:
		lay_out.call()
		animate_shared_move(previous)


class World extends RefCounted:
	func _surface_for_session(_id: int) -> int: return 0


class Checkpoints extends RefCounted:
	var importing := false


class Application extends RefCounted:
	var checkpoints := Checkpoints.new()
	var tiling_default := true
	func reserve_id(_id: int) -> void: pass


class Backend extends RefCounted:
	var is_remote := true
	func presentation_layout(_tab: int, canonical: Dictionary) -> Dictionary: return canonical


class Host extends Node:
	var calls: Calls
	var workspace_layout := WorkspaceLayout.new()
	var pane_focus := "t1"
	var layout_transaction := false
	var session_switch_in_progress := false
	var sessions := {}
	var world := World.new()
	var workspace_view: View
	var session_backend := Backend.new()
	var application := Application.new()
	func is_terminal_pane(key: String) -> bool: return key.begins_with("t")
	func set_tabs(_definitions: Array) -> void: pass
	func select_workspace(_id: int, _instant := false) -> void: calls.entries.append("select")
	func _refresh_workspace_layout() -> void: calls.entries.append("refresh")


## Tab 1 with panes t1 and t2 side by side; `split` moves the divider.
func _canonical(split: float) -> Dictionary:
	return {"enabled": false, "focused": "t1", "windows": [
		{"key": "t1", "rect": [0.0, 0.0, split, 300.0]},
		{"key": "t2", "rect": [split, 0.0, 800.0 - split, 300.0]}]}


func _state(split: float) -> Dictionary:
	return {"tabs": [{"id": 1, "title": "", "canonical_layout": _canonical(split)}],
		"panes": [{"id": 1, "tab": 1, "title": "a"}, {"id": 2, "tab": 1, "title": "b"}],
		"workspace_state": {}}


func _client() -> Client:
	var calls := Calls.new()
	var host := Host.new()
	host.calls = calls
	host.workspace_view = View.new()
	host.workspace_view.calls = calls
	var tab := ServerWorkspace.decode_tab(1, _canonical(400.0))
	tab.id = 1
	host.workspace_layout.tabs.assign([tab])
	host.workspace_layout.active = 1
	var client := Client.new()
	client.host = host
	return client


func _free(client: Client) -> void:
	client.host.workspace_view.agent_links.tools.free()
	client.host.workspace_view.free()
	client.host.free()
	for node in [client.remember, client.view_save_timer, client.connection, client.dialog,
			client.empty_session, client.endpoint, client.secret, client.status]:
		node.free()
	client.free()


func test_a_topology_install_leaves_one_layout_to_its_pass() -> void:
	var client := _client()
	var calls: Calls = client.host.calls
	client._install_layout(_state(500.0), true)
	expect(calls.entries.is_empty(), "The install itself lays nothing out (%s)" % [calls.entries])
	expect(client.pending_shared_move is Dictionary and client.pending_shared_move.tree.windows[0].rect.size.x == 400.0,
		"The install leaves the tab as it was for the shared move")
	client._lay_out_topology()
	expect(calls.entries == ["refresh", "move"], "The pass lays out once, then starts the shared move (%s)" % [calls.entries])
	expect(client.pending_shared_move == null, "The shared move starts once")
	client._lay_out_topology()
	expect(calls.entries == ["refresh", "move", "refresh"], "A later layout carries no stale shared move (%s)" % [calls.entries])
	_free(client)


func test_a_focus_changing_install_still_selects_and_moves_at_once() -> void:
	var client := _client()
	var calls: Calls = client.host.calls
	# A session switch reselects the tab, which lays it out itself.
	client.host.session_switch_in_progress = true
	client._install_layout(_state(500.0), true)
	expect(calls.entries == ["select", "move"], "The reselection lays out and the move follows (%s)" % [calls.entries])
	expect(client.pending_shared_move == null, "Nothing is left for the pass's layout")
	_free(client)


func test_a_sliding_transition_samples_before_the_transport_and_a_hold_does_not() -> void:
	var transition := Transition.new()
	var transport := Node.new()
	expect(transition.process_priority == transport.process_priority, "At rest the transition keeps the default order")
	transition._slide()
	expect(transition.process_priority < transport.process_priority and transition.is_processing(),
		"A slide samples the docks before the session transport")
	transition._workspace = SubViewport.new()
	transition._hold()
	expect(transition.process_priority == transport.process_priority,
		"A capture hold reads layout_settled() after this frame's topology")
	transition._workspace.free()
	transition.free()
	transport.free()
