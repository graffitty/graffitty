extends "res://tests/unit/test_case.gd"

const SessionDrag := preload("res://scenes/session/SessionPanelDrag.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const SessionsList := preload("res://scenes/session/SessionsList.gd")


class FakePeer extends Node:
	var url := "ws://server-a"
	var ssh_profile_url := ""
	var workspace := "$1"
	var connected := true
	var available_sessions := [{"id": "$1", "name": "main"}, {"id": "$2", "name": "work"}]


class FakeFederation extends Node:
	var owners := {}
	var selected: Node
	var connected := true


class FakeBackend extends RefCounted:
	var is_remote := true
	var connection: Node


class FakeClient extends Node:
	var federated := true
	var connection: Node


class FakeHost extends Node:
	var session_backend: RefCounted
	var workspace_layout := Layout.new()


class FakeApp extends Node:
	var allow_windows := false
	var drag := {}
	func opens_windows() -> bool:
		return allow_windows


func test_source_peer_resolves_federated_owner_and_ssh_group_id() -> void:
	var app := FakeApp.new()
	var peer_a := FakePeer.new()
	peer_a.url = "ws://server-a"
	var peer_b := FakePeer.new()
	peer_b.url = "ws://server-b"
	var federation := FakeFederation.new()
	federation.selected = peer_a
	federation.owners = {10: peer_a, 20: peer_b}
	var host := FakeHost.new()
	var backend := FakeBackend.new()
	backend.connection = federation
	host.session_backend = backend
	host.workspace_layout.add(10, {"windows": [Layout.leaf("t1")], "tiling": false})
	host.workspace_layout.add(20, {"windows": [Layout.leaf("t2")], "tiling": false})
	host.workspace_layout.active = 10

	expect(SessionDrag._source_peer(app, host, 10) == peer_a,
		"Federated _source_peer resolves tab 10 to peer_a without touching url on FederatedConnection")
	expect(SessionDrag._source_peer(app, host, 20) == peer_b,
		"Federated _source_peer resolves tab 20 to peer_b")
	app.drag = {"id": 20}
	expect(SessionDrag._source_peer(app, host) == peer_b,
		"Federated _source_peer falls back to active drag tab id")
	peer_a.ssh_profile_url = "ssh://prod-box"
	expect(SessionsList.group_id(SessionDrag._source_peer(app, host, 10)) == "ssh://prod-box",
		"SSH tunnel peers use ssh_profile_url as their Sessions panel group id")
	app.free()
	host.free()
	federation.free()
	peer_a.free()
	peer_b.free()


func test_desktop_swap_disabled_for_mobile_or_federated_clients() -> void:
	var app := FakeApp.new()
	var client := FakeClient.new()
	var host := FakeHost.new()
	client.add_child(host)

	app.allow_windows = false
	client.federated = true
	expect(not SessionDrag._desktop_swap(app, host), "Mobile federated client uses single-window transfer path")
	client.federated = false
	expect(not SessionDrag._desktop_swap(app, host), "Single-window non-federated client uses single-window transfer path")
	app.allow_windows = true
	client.federated = true
	expect(not SessionDrag._desktop_swap(app, host), "Federated client never spawns desktop presentation swaps")
	client.federated = false
	expect(SessionDrag._desktop_swap(app, host), "Desktop non-federated client keeps hover presentation swap path")
	client.free()
	app.free()


func test_same_session_matches_id_and_name() -> void:
	var peer := FakePeer.new()
	peer.workspace = "$1"
	expect(SessionDrag._same_session(peer, "$1"), "Matches identical session id")
	expect(SessionDrag._same_session(peer, "main"), "Matches session name resolving to the same session id")
	expect(not SessionDrag._same_session(peer, "$2"), "Different session id does not match")
	expect(not SessionDrag._same_session(peer, "work"), "Different session name does not match")
	expect(not SessionDrag._same_session(peer, ""), "Blank destination (new session) does not match")
	peer.free()
