extends "res://tests/unit/test_case.gd"
## The area the panes lay out in after a detent snap into Main View, then a
## gesture out again before the owner answers this window's claim.
##
## Main View lays the panes out in this window's area and claims it. Navigated,
## RemoteSessionBackend.content_rect cannot fit, so it fell back to the area the
## server last applied: the panes went back to the old size, then to the new
## one on the reply, two visible changes for one claim. Each refresh here reads
## the area as WorkspaceView.refresh() does (content_rect, then
## sync_window_area). The area must change at most once, to what the owner
## decides; another owner's area is never masked; nothing new is sent.
## The camera side (corner kept): navigated_area_reply_test.gd.
const Backend := preload("res://scenes/session/RemoteSessionBackend.gd")
const Workspace := preload("res://scenes/session/ServerWorkspace.gd")
const FIT := Rect2(0, 34, 1280, 766) # Main View after Cmd+B hid the docks
const SERVER := Rect2(308, 34, 924, 730) # The area applied before
const PHONE := Rect2(0, 34, 412, 846) # Another client's


class Transport extends Node:
	signal acknowledged(message: Dictionary)
	signal layout_applied(edit: int)
	signal state_changed(message: String)
	signal changed
	var connected := true
	var topology: Dictionary = {}
	var topology_generation := 0
	var topology_received_revision := 1
	var sent: Array[Dictionary] = []
	func wire_id(id: int) -> int: return id
	func report_main_activity() -> void: pass
	func send_action(_kind: String, _id: int, values: Dictionary) -> int:
		sent.append(values.duplicate(true))
		return 40 + sent.size()


class View extends Control:
	var fit := FIT
	var visible_area := FIT
	var panes := {}
	var pane_rects := {}
	var overview := false
	## Whether a Cmd+B slide holds this window's area claims until the docks
	## land (WorkspaceView.holds_area_claim); false at rest.
	var holds_claim := false
	func holds_area_claim() -> bool: return holds_claim
	func window_fit_rect() -> Rect2: return fit
	func viewport_content_rect() -> Rect2: return visible_area


class LayoutStub extends RefCounted:
	var active := 1
	var tabs := [{"id": 1, "focused": "t1",
		"tree": {"windows": [{"pane": "t1", "rect": Rect2(8, 42, 1000, 700)}]}}]
	func containing(_key: String) -> int: return 1


class Host extends Node:
	var sessions := {}
	var layout_transaction := false
	var application := {"checkpoints": {"importing": false}}
	var workspace_view := View.new()
	var workspace_layout := LayoutStub.new()
	func is_terminal_pane(_key: String) -> bool: return true


## This window owns the tab at SERVER; its Main View now fits FIT.
func _fixture() -> Dictionary:
	var host := Host.new()
	host.workspace_view.size = Vector2(1280, 800)
	var transport := Transport.new()
	var area := [SERVER.position.x, SERVER.position.y, SERVER.size.x, SERVER.size.y]
	transport.topology = {"authoritative_layout": true, "workspace_revision": 1,
		"tabs": [{"id": 1, "size_owner": "self"}],
		"workspace_state": {"revision": 1, "layout": {"tabs": {"1": Workspace.encode_tab(host.workspace_layout.tabs[0])}},
			"tabs": {"1": {"area": area}}, "active": 1, "order": [1]}}
	var backend := Backend.new(transport)
	backend.fit_main_view = true
	return {"host": host, "transport": transport, "backend": backend, "areas": []}


func _release(f: Dictionary) -> void:
	f.host.workspace_view.free()
	f.host.free()
	f.transport.free()


## One WorkspaceView.refresh(): lay out, then offer the window's area.
func _refresh(f: Dictionary) -> Rect2:
	var area: Rect2 = f.backend.content_rect(f.host, f.host.workspace_view.viewport_content_rect())
	f.areas.append(area)
	f.backend.sync_window_area(f.host)
	return area


func _changes(f: Dictionary) -> int:
	var count := 0
	for i in range(1, f.areas.size()):
		if f.areas[i] != f.areas[i - 1]: count += 1
	return count


## The owner's topology, as every client receives it.
func _topology(f: Dictionary, owner: String, area: Rect2) -> void:
	var state: Dictionary = f.transport.topology.workspace_state
	f.transport.topology.tabs = [{"id": 1, "size_owner": owner}]
	state.tabs["1"].area = [area.position.x, area.position.y, area.size.x, area.size.y]
	f.transport.topology_generation += 1
	f.transport.topology_received_revision = int(state.revision)


## The snap: Main View lays out FIT and claims it; then a gesture leaves.
func _snap_then_leave(f: Dictionary, label: String) -> void:
	expect(_refresh(f) == FIT, "%s: Main View lays out this window's area" % label)
	# The refresh offers the new area (sync_window_area); Main View's own
	# claim paths (_claim_fit_area, typing) take it otherwise.
	if f.transport.sent.is_empty(): f.backend.claim_area(f.host)
	var claims: Array = f.transport.sent.filter(func(message): return message.get("claim", false))
	expect(claims.size() == 1 and f.backend.pending_edit >= 0, "%s: fixture: Main View claims it (%d sent)" % [label, f.transport.sent.size()])
	f.host.workspace_view.overview = true
	for pending in 2:
		expect(_refresh(f) == FIT, "%s: pending refresh %d keeps the area Main View laid out (%s)" % [label, pending + 1, f.areas.back()])


func _sent_nothing_more(f: Dictionary, label: String) -> void:
	for i in 3: _refresh(f)
	f.backend.note_activity(f.host)
	expect(f.transport.sent.size() == 1, "%s: navigated, nothing more is sent (%d)" % [label, f.transport.sent.size()])


## The owner applies the claim: acknowledgement first, its topology later.
func test_an_acknowledged_claim_changes_nothing() -> void:
	var f := _fixture()
	_snap_then_leave(f, "acknowledged")
	var state: Dictionary = f.transport.topology.workspace_state
	state.revision += 1
	f.transport.topology.workspace_revision = state.revision
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": state})
	expect(_refresh(f) == FIT, "acknowledged: before its topology, the area stays (%s)" % f.areas.back())
	_topology(f, "self", FIT)
	expect(_refresh(f) == FIT, "acknowledged: the topology confirms it")
	expect(f.backend.claiming.is_empty(), "acknowledged: the claim settles")
	_sent_nothing_more(f, "acknowledged")
	expect(_changes(f) == 0, "acknowledged: the panes never change size (%s)" % [f.areas])
	_release(f)


## The owner refuses the edit: the panes go back to its area, once.
func test_a_refused_claim_changes_once_to_the_owners_area() -> void:
	var f := _fixture()
	_snap_then_leave(f, "refused")
	f.backend._workspace_ack({"type": "error", "request": f.backend.pending_edit, "message": "Workspace edit failed"})
	expect(_refresh(f) == SERVER, "refused: the owner's area shows (%s)" % f.areas.back())
	_sent_nothing_more(f, "refused")
	expect(_changes(f) == 1, "refused: one change (%s)" % [f.areas])
	_release(f)


## Another client takes the tab while the claim is out: its area shows at
## once, before and after this window's acknowledgement.
func test_another_owner_is_never_masked() -> void:
	var f := _fixture()
	_snap_then_leave(f, "other owner")
	var state: Dictionary = f.transport.topology.workspace_state
	state.revision += 1
	f.transport.topology.workspace_revision = state.revision
	_topology(f, "other", PHONE)
	expect(_refresh(f) == PHONE, "other owner: its area shows while the claim is out (%s)" % f.areas.back())
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": state})
	expect(_refresh(f) == PHONE, "other owner: and after the acknowledgement")
	_sent_nothing_more(f, "other owner")
	expect(_changes(f) == 1, "other owner: one change (%s)" % [f.areas])
	_release(f)


## No answer: the panes keep the area Main View laid out.
func test_no_answer_keeps_the_area() -> void:
	var f := _fixture()
	_snap_then_leave(f, "no answer")
	_sent_nothing_more(f, "no answer")
	expect(_changes(f) == 0 and f.areas.back() == FIT, "no answer: no change (%s)" % [f.areas])
	_release(f)


## Follow Server and Overview without a claim of this window's lay out the
## server's area, as before.
func test_without_this_windows_claim_overview_shows_the_servers_area() -> void:
	var f := _fixture()
	f.host.workspace_view.overview = true
	expect(_refresh(f) == SERVER and f.transport.sent.is_empty(), "Overview entered without a claim shows the server's area")
	_release(f)
	var following := _fixture()
	following.backend.fit_main_view = false
	expect(_refresh(following) == SERVER, "Follow Server lays out the server's area in Main View")
	following.host.workspace_view.overview = true
	expect(_refresh(following) == SERVER and following.transport.sent.is_empty(), "and in Overview")
	_release(following)


## A Cmd+B slide holds this window's claims (holds_area_claim): its refreshes
## keep the area and send nothing; the landing refresh sends what a window
## that never slid sends.
func test_a_slide_holding_claims_sends_on_landing_only() -> void:
	var control := _fixture()
	_refresh(control)
	var expected: Array = control.transport.sent.duplicate(true)
	_release(control)
	var f := _fixture()
	f.host.workspace_view.holds_claim = true
	for i in 3:
		expect(_refresh(f) == FIT, "held refresh %d keeps the area (%s)" % [i + 1, f.areas.back()])
	expect(f.transport.sent.is_empty(), "Nothing is sent while the slide holds claims (%s)" % [f.transport.sent])
	f.host.workspace_view.holds_claim = false
	expect(_refresh(f) == FIT, "The landing keeps the area (%s)" % f.areas.back())
	expect(f.transport.sent.size() == expected.size() and f.transport.sent.filter(func(m): return m.get("claim", false)).size() \
			== expected.filter(func(m): return m.get("claim", false)).size(),
			"The landing sends what a window that never slid sends (%s vs %s)" % [f.transport.sent, expected])
	_release(f)
