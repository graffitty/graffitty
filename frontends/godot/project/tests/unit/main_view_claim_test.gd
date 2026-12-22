extends "res://tests/unit/test_case.gd"
## The client used last sizes the shared main area; others letterbox it.
const Backend := preload("res://scenes/session/RemoteSessionBackend.gd")
const Workspace := preload("res://scenes/session/ServerWorkspace.gd")
const FIT := Rect2(0, 34, 1280, 766)
const SERVER := Rect2(0, 34, 1024, 734)
const PHONE := Rect2(0, 34, 412, 846)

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
	var activity := 0
	func wire_id(id: int) -> int: return id
	func report_main_activity() -> void: activity += 1
	func send_action(_kind: String, _id: int, values: Dictionary) -> int:
		sent.append(values.duplicate(true))
		return 40 + sent.size()

class View extends Control:
	## What this window offers the main area, and what is visible of it.
	var fit := Rect2(0, 34, 1280, 766)
	var visible_area := Rect2(0, 34, 1280, 766)
	var panes := {}
	var pane_rects := {}
	var overview := false
	## Whether a Cmd+B slide holds this window's area claims until the docks
	## land (WorkspaceView.holds_area_claim); false at rest.
	var holds_claim := false
	func holds_area_claim() -> bool: return holds_claim
	func window_fit_rect() -> Rect2: return fit
	func viewport_content_rect() -> Rect2: return visible_area

class Federation extends Node:
	signal acknowledged(message: Dictionary)
	var connections: Array[Node] = []
	var owners: Dictionary = {}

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


class PaneStub extends Control:
	var body := Control.new()
	func _init() -> void:
		size = Vector2(1000, 700)
		body.size = Vector2(976, 650)

class TerminalStub extends Control:
	var grid := Vector2i(80, 24)
	func get_grid_size() -> Vector2i: return grid


func test_arrival_waits_for_claim_topology_resize_and_matching_scene() -> void:
	var f := fixture("other")
	f.backend.sync_window_area(f.host)
	# A transition's first frame reports the switch as input.
	f.backend.note_activity(f.host)
	expect(not f.backend.transition_layout_ready(f.host), "An unacknowledged claim cannot supply arrival geometry")
	f.transport.topology.workspace_state.revision += 1
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": f.transport.topology.workspace_state})
	expect(not f.backend.transition_layout_ready(f.host), "The claim acknowledgement still needs the new topology")
	topology(f, "self", FIT)
	var terminal := TerminalStub.new()
	var pane := Control.new()
	f.host.sessions[1] = {"term": terminal}
	f.host.workspace_view.panes["t1"] = pane
	f.transport.topology.panes = [{"id": 1, "tab": 1, "columns": 100, "rows": 30}]
	expect(not f.backend.transition_layout_ready(f.host), "A painted old grid cannot stand in for the resized scene")
	terminal.grid = Vector2i(100, 30)
	f.backend.pending_operations[55] = {"resize": 1}
	expect(not f.backend.transition_layout_ready(f.host), "A newer pane resize must finish before arrival")
	f.backend._workspace_ack({"type": "ack", "request": 55})
	f.backend.pending_operations[56] = {"resize": 2}
	f.backend.queued_edits["tab:2"] = {"op": "tab", "tab": 2}
	expect(f.backend.transition_layout_ready(f.host), "Matching destination geometry proceeds without waiting on other tabs")
	terminal.free()
	pane.free()
	release(f)


func fixture(owner: String, fit := true) -> Dictionary:
	var host := Host.new()
	host.workspace_view.size = Vector2(1280, 800)
	var transport := Transport.new()
	var area := [SERVER.position.x, SERVER.position.y, SERVER.size.x, SERVER.size.y]
	transport.topology = {"authoritative_layout": true, "workspace_revision": 1,
		"tabs": [{"id": 1, "size_owner": owner}],
		"workspace_state": {"revision": 1, "layout": {"tabs": {"1": Workspace.encode_tab(host.workspace_layout.tabs[0])}},
			"tabs": {"1": {"area": area.duplicate()}}, "active": 1, "order": [1]}}
	var backend := Backend.new(transport)
	backend.fit_main_view = fit
	return {"host": host, "transport": transport, "backend": backend}


func release(f: Dictionary) -> void:
	f.host.workspace_view.free()
	f.host.free()
	f.transport.free()


static func rect_of(area: Array) -> Rect2:
	return Rect2(area[0], area[1], area[2], area[3])


func claims(f: Dictionary) -> Array:
	return f.transport.sent.filter(func(message): return message.get("claim", false))


## A topology from the owner, as each client receives it.
func topology(f: Dictionary, owner: String, area: Rect2) -> void:
	var value := [area.position.x, area.position.y, area.size.x, area.size.y]
	f.transport.topology.tabs = [{"id": 1, "size_owner": owner}]
	f.transport.topology.workspace_state.tabs["1"].area = value.duplicate()
	f.transport.topology_generation += 1
	f.transport.topology_received_revision = int(f.transport.topology.workspace_state.revision)


## The owner applies the last edit. Its acknowledgement patches workspace
## state first; the topology naming the new owner follows.
func accept(f: Dictionary, owner := "self") -> void:
	var message: Dictionary = f.transport.sent.back()
	var state: Dictionary = f.transport.topology.workspace_state
	state.revision += 1
	state.tabs["1"].area = message.edit.settings.area.duplicate()
	f.transport.topology.workspace_revision = state.revision
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": state})
	topology(f, owner, rect_of(message.edit.settings.area))


func test_layout_settles_only_on_its_own_layout_applied() -> void:
	var f := fixture("other")
	f.backend.sync_window_area(f.host)
	f.backend.note_activity(f.host)
	var request: int = f.backend.pending_edit
	expect(request >= 0 and not f.backend.layout_settled(f.host), "A sent claim is not settled")
	accept(f)
	expect(not f.backend.layout_settled(f.host), "The reply alone does not mean the resized terminals arrived")
	f.transport.layout_applied.emit(request - 1)
	expect(not f.backend.layout_settled(f.host), "A stale acknowledgement does not settle the claim")
	f.transport.layout_applied.emit(request + 7)
	expect(not f.backend.layout_settled(f.host), "Another edit's acknowledgement does not settle the claim")
	f.transport.layout_applied.emit(request)
	expect(f.backend.layout_settled(f.host), "Its own layout_applied settles the claim")
	release(f)


func test_a_refused_edit_does_not_wait_for_layout_applied() -> void:
	var f := fixture("other")
	f.backend.sync_window_area(f.host)
	f.backend.note_activity(f.host)
	var request: int = f.backend.pending_edit
	f.backend._workspace_ack({"type": "error", "request": request, "message": "Workspace edit failed"})
	expect(f.backend.layout_settled(f.host), "No layout_applied follows an error, so nothing is pending")
	release(f)


func test_attaching_with_fit_claims_the_main_area_for_this_window() -> void:
	var f := fixture("none")
	f.backend.sync_window_area(f.host)
	expect(claims(f).size() == 1, "A fitting client claims the main area when it attaches")
	if claims(f).size() == 1:
		expect(rect_of(claims(f)[0].edit.settings.area) == FIT, "The claim carries this window's main area")
	expect(f.backend.content_rect(f.host, SERVER) == FIT, "The claiming window lays out at its own size before the owner confirms")
	accept(f)
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.size() == 1 and f.backend.claiming.is_empty(), "A confirmed claim settles without repeating")
	expect(f.backend.content_rect(f.host, SERVER) == FIT, "The owner keeps laying out at its own size")
	release(f)


## Mid-slide the tiles show the final layout over the old grids: a claim
## then would reflow the terminals mid-flight. The landing refresh claims
## the area once.
func test_a_cmd_b_slide_claims_once_on_landing() -> void:
	var f := fixture("none")
	f.host.workspace_view.holds_claim = true
	f.backend.sync_window_area(f.host)
	f.backend.sync_window_area(f.host)
	expect(claims(f).is_empty(), "Nothing is claimed while the tiles slide")
	f.host.workspace_view.holds_claim = false
	f.backend.sync_window_area(f.host)
	expect(claims(f).size() == 1, "The landing claims the main area once")
	if claims(f).size() == 1:
		expect(rect_of(claims(f)[0].edit.settings.area) == FIT, "The claim carries this window's main area")
	release(f)


## Another layout edit mid-slide (a focus change, physics) must not carry the
## landing area: the owner would reflow the PTYs mid-slide. The landing claim
## is the one server layout that does.
func test_an_edit_mid_slide_keeps_the_area_for_the_landing_claim() -> void:
	var f := fixture("self")
	topology(f, "self", FIT)
	f.backend.follow.claimed()
	f.backend.sync_window_area(f.host)
	var landing := Rect2(0, 34, 1440, 866)
	var landing_area := [landing.position.x, landing.position.y, landing.size.x, landing.size.y]
	var carries_landing := func(message: Dictionary) -> bool:
		return message.get("edit", {}).get("settings", {}).get("area", []) == landing_area
	f.host.workspace_view.holds_claim = true
	f.host.workspace_view.fit = landing
	f.host.workspace_layout.tabs[0].focused = "t2"
	f.backend.commit_workspace(f.host)
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.filter(carries_landing).is_empty(), "Mid-slide no edit carries the landing area (%s)" % [f.transport.sent])
	# The owner applies the focus edit before the docks land.
	if f.backend.pending_edit >= 0: accept(f)
	f.host.workspace_view.holds_claim = false
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.filter(carries_landing).size() == 1, "The landing sends it once (%s)" % [f.transport.sent])
	release(f)


func test_a_claim_stays_provisional_until_the_topology_names_its_owner() -> void:
	var f := fixture("other")
	f.backend.note_activity(f.host)
	var state: Dictionary = f.transport.topology.workspace_state
	state.revision += 1
	f.transport.topology.workspace_revision = state.revision
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": state})
	f.backend.sync_window_area(f.host)
	expect(f.backend.content_rect(f.host, FIT) == SERVER, "An acknowledgement alone cannot reflow the frame while the other client owns the tab")
	release(f)


func test_claim_accepts_topology_before_its_batched_acknowledgement() -> void:
	var f := fixture("other")
	f.backend.note_activity(f.host)
	f.transport.topology.workspace_state.revision += 1
	topology(f, "self", FIT)
	expect(not f.backend.transition_layout_ready(f.host), "Topology alone still waits for the claim acknowledgement")
	f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": f.transport.topology.workspace_state})
	expect(f.backend.transition_layout_ready(f.host), "Confirmed topology releases arrival immediately when the batched acknowledgement arrives")
	expect(f.backend.claiming.is_empty(), "No extra topology or timeout is needed")
	release(f)


func test_following_clients_letterbox_and_never_claim() -> void:
	var f := fixture("other", false)
	f.backend.sync_window_area(f.host)
	f.backend.note_activity(f.host)
	f.host.workspace_view.fit = PHONE
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.is_empty(), "Follow Server never resizes the shared main area, even when this window changes")
	expect(f.backend.content_rect(f.host, FIT) == SERVER, "A following window letterboxes the server's area")
	release(f)


func test_input_on_this_client_takes_the_area_back() -> void:
	var f := fixture("other")
	f.backend.follow.claimed()
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.is_empty(), "A refresh never takes the area from the client used last")
	expect(f.backend.content_rect(f.host, FIT) == SERVER, "Until then this window letterboxes the other client's area")
	f.backend.note_activity(f.host)
	expect(claims(f).size() == 1, "Input here claims the area")
	if claims(f).size() == 1:
		expect(rect_of(claims(f)[0].edit.settings.area) == FIT, "The claim carries this window's size")
	f.backend.note_activity(f.host)
	expect(f.transport.sent.size() == 1, "Further input does not repeat an outstanding claim")
	release(f)


func test_repeated_claims_keep_the_owners_area_until_handoff() -> void:
	var f := fixture("other")
	topology(f, "other", PHONE)
	for attempt in 3:
		f.backend.note_activity(f.host)
		expect(f.backend.content_rect(f.host, FIT) == PHONE, "Pending input keeps the current owner's pane frame")
		f.backend._workspace_ack({"type": "ack", "request": f.backend.pending_edit, "workspace_state": f.transport.topology.workspace_state})
		expect(f.backend.content_rect(f.host, FIT) == PHONE, "A declined handoff leaves the same frame")
	expect(claims(f).size() == 3, "Each input can retry the handoff")
	f.backend.note_activity(f.host)
	accept(f)
	expect(f.backend.content_rect(f.host, FIT) == FIT, "The frame fits this window after ownership transfers")
	release(f)


func test_attaching_or_resizing_never_takes_another_clients_area() -> void:
	var f := fixture("other")
	f.backend.sync_window_area(f.host)
	f.host.workspace_view.fit = Rect2(0, 34, 1440, 866)
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.is_empty(), "An idle window attaching or resizing leaves the area of the client used last")
	expect(f.backend.content_rect(f.host, FIT) == SERVER, "It letterboxes that area until input here")
	release(f)


func test_resizing_the_owner_refits_its_area() -> void:
	var f := fixture("self")
	topology(f, "self", FIT)
	f.backend.follow.claimed()
	f.backend.sync_window_area(f.host)
	f.host.workspace_view.fit = Rect2(0, 34, 1440, 866)
	f.backend.sync_window_area(f.host)
	expect(claims(f).size() == 1, "Resizing the owning window refits its area")
	if claims(f).size() == 1:
		expect(rect_of(claims(f)[0].edit.settings.area) == Rect2(0, 34, 1440, 866), "The claim carries the new window size")
	release(f)


func test_the_soft_keyboard_reclaims_the_available_area() -> void:
	var f := fixture("self")
	topology(f, "self", FIT)
	f.backend.follow.claimed()
	f.backend.sync_window_area(f.host)
	f.host.workspace_view.visible_area = Rect2(0, 34, 1280, 400)
	f.host.workspace_view.fit = f.host.workspace_view.visible_area
	f.backend.sync_window_area(f.host)
	expect(claims(f).size() == 1, "Opening the keyboard on the owner claims the reduced usable area")
	if claims(f).size() == 1:
		expect(rect_of(claims(f)[0].edit.settings.area) == Rect2(0, 34, 1280, 400), "The keyboard claim carries the area above the IME")
	release(f)


func test_manager_claims_keep_each_servers_revision_and_acknowledgement_separate() -> void:
	var first := fixture("none")
	var second := fixture("none")
	# Two connections can use the same request number while their workspace
	# revisions and mapped tab IDs are unrelated.
	second.transport.topology.workspace_revision = 73
	second.transport.topology.tabs[0].id = 2
	var snapshot: Dictionary = second.transport.topology.workspace_state
	snapshot.layout.tabs["2"] = snapshot.layout.tabs["1"]
	snapshot.layout.tabs.erase("1")
	snapshot.tabs["2"] = snapshot.tabs["1"]
	snapshot.tabs.erase("1")
	snapshot.active = 2
	snapshot.order = [2]
	var second_tab: Dictionary = second.host.workspace_layout.tabs[0].duplicate(true)
	second_tab.id = 2
	first.host.workspace_layout.tabs.append(second_tab)
	var federation := Federation.new()
	federation.connections.assign([first.transport, second.transport])
	federation.owners = {1: first.transport, 2: second.transport}
	var backend := Backend.new(federation)
	backend.sync_window_area(first.host)
	expect(claims(first).size() == 1 and second.transport.sent.is_empty(), "Only the visible server receives an attach claim")
	backend.note_activity(first.host)
	expect(second.transport.sent.is_empty(), "Background connections receive no input claims")
	first.host.workspace_layout.active = 2
	backend.sync_window_area(first.host)
	expect(claims(first)[0].expected_revision == 1 and claims(second)[0].expected_revision == 73, "Each claim uses its own server revision")
	expect(claims(first)[0].edit.tab == 1 and claims(second)[0].edit.tab == 2, "Each claim targets only its owning tab")
	expect(first.transport.sent.size() == 1 and second.transport.sent.size() == 1, "Area claims do not reorder or activate another server's tabs")
	first.transport.acknowledged.emit({"type": "ack", "request": 41, "workspace_state": {"revision": 2}})
	expect(backend.area_backends[first.transport].pending_edit == -1, "First server acknowledgement settles its edit")
	expect(backend.area_backends[second.transport].pending_edit == 41, "An equal request number on another server remains pending")
	second.transport.acknowledged.emit({"type": "ack", "request": 41, "workspace_state": {"revision": 74}})
	expect(not backend.work_pending(), "Both server edits complete independently")
	backend.fit_main_view = false
	first.host.workspace_layout.active = 2
	snapshot.tabs["2"].area = [PHONE.position.x, PHONE.position.y, PHONE.size.x, PHONE.size.y]
	expect(backend.content_rect(first.host, FIT) == PHONE, "Following a federated tab reads its owning server's canonical area")
	federation.free()
	release(first)
	release(second)


func test_a_newer_claim_elsewhere_is_not_fought() -> void:
	var f := fixture("none")
	f.backend.sync_window_area(f.host)
	accept(f)
	f.backend.sync_window_area(f.host)
	topology(f, "other", PHONE)
	f.backend.sync_window_area(f.host)
	expect(f.transport.sent.size() == 1, "The previous owner does not push its size back")
	expect(f.backend.content_rect(f.host, FIT) == PHONE, "It letterboxes the newer claim")
	release(f)


func test_a_claim_vacated_by_reconnecting_is_resumed_but_a_taken_one_is_not() -> void:
	var f := fixture("none")
	f.backend.sync_window_area(f.host)
	accept(f)
	f.backend.sync_window_area(f.host)
	# The connection dropped; the owner released the claim but kept the area.
	topology(f, "none", FIT)
	f.host.workspace_view.fit = Rect2(0, 34, 1280, 700)
	f.backend.fit_main_view = false
	f.backend.sync_window_area(f.host)
	f.backend.fit_main_view = true
	f.backend.sync_window_area(f.host)
	expect(claims(f).size() == 2, "A claim only this client's disconnection vacated is taken back")
	var other := fixture("none")
	other.backend.sync_window_area(other.host)
	accept(other)
	other.backend.sync_window_area(other.host)
	topology(other, "other", PHONE)
	other.backend.sync_window_area(other.host)
	topology(other, "none", PHONE)
	other.backend.sync_window_area(other.host)
	expect(claims(other).size() == 1, "Another client's departure hands nothing over: the area stays as left")
	release(f)
	release(other)


func test_a_claim_overrides_an_area_set_meanwhile_instead_of_conflicting() -> void:
	var f := fixture("other")
	f.backend.follow.claimed()
	f.backend.pending_edit = 40
	f.backend.note_activity(f.host)
	# Another client's claim lands first and advances the owner revision.
	topology(f, "other", PHONE)
	f.transport.topology.workspace_revision += 1
	f.transport.topology.workspace_state.revision += 1
	f.backend._workspace_ack({"type": "error", "request": 40,
		"message": "Workspace revision conflict: expected 1, current 2",
		"workspace_state": f.transport.topology.workspace_state})
	expect(claims(f).size() == 1, "The latest activity is still sent after the revision moved")
	if claims(f).size() == 1:
		expect(rect_of(claims(f)[0].edit.settings.area) == FIT, "It replaces the area set meanwhile")
	expect(f.backend.work_pending() and not f.backend.claiming.is_empty(), "No conflict is reported for the area")
	release(f)


func test_switching_to_fit_takes_the_area_immediately() -> void:
	var f := fixture("other", false)
	f.backend.follow.claimed()
	f.backend.set_fit_main_view(f.host, true)
	expect(claims(f).size() == 1, "Choosing Fit to This Window claims at once")
	f.backend.set_fit_main_view(f.host, false)
	expect(f.backend.claiming.is_empty() and f.backend.content_rect(f.host, FIT) == SERVER, "Choosing Follow Server stops sizing and letterboxes")
	release(f)


func test_newer_owner_settles_claim_without_a_geometry_refresh() -> void:
	var f := fixture("none")
	f.backend.sync_window_area(f.host)
	accept(f)
	# Metadata-only topology no longer reinstalls the entire workspace layout.
	# A later owner must win even if sync_window_area has not run again.
	topology(f, "other", PHONE)
	expect(f.backend.content_rect(f.host, SERVER) == PHONE, "A newer owner supersedes an acknowledged provisional claim immediately")
	f.backend.commit_workspace(f.host)
	expect(f.transport.sent.size() == 1, "An unrelated UI refresh cannot overwrite the newer owner's area")
	release(f)

func test_an_unconfirmed_claim_never_resizes_the_owners_terminals() -> void:
	var f := fixture("other")
	f.backend.follow.claimed()
	var pane := PaneStub.new()
	f.host.workspace_view.panes["t1"] = pane
	f.host.workspace_view.pane_rects["t1"] = Rect2(8, 42, 1000, 700)
	var terminal := TerminalStub.new()
	f.host.sessions[1] = {"term": terminal}
	f.backend.sync_pane_grid(f.host, "t1")
	expect(f.transport.sent.is_empty(), "A passive client leaves the owner's terminal grid alone")
	f.backend.note_activity(f.host)
	f.backend.sync_pane_grid(f.host, "t1")
	expect(f.transport.sent.all(func(message): return not message.has("width")), "A claim the server may refuse leaves the owner's grids alone")
	accept(f)
	f.backend.sync_pane_grid(f.host, "t1")
	expect(f.transport.sent.any(func(message): return message.has("width")), "Once this window owns the tab, its layout sizes the grids")
	terminal.free()
	pane.body.free()
	pane.free()
	release(f)


func test_input_on_the_owner_holds_the_area_and_never_claims_again() -> void:
	var f := fixture("self")
	f.backend.follow.claimed()
	f.backend.note_activity(f.host)
	expect(f.transport.activity == 1 and claims(f).is_empty(), "The owner reports its input instead of claiming")
	var other := fixture("other")
	other.backend.follow.claimed()
	other.backend.note_activity(other.host)
	expect(other.transport.activity == 0 and claims(other).size() == 1, "A non-owner claims and reports no hold")
	release(f)
	release(other)


func test_only_discrete_input_claims_main_view() -> void:
	var Host := preload("res://scenes/TerminalHost.gd")
	var key := InputEventKey.new(); key.pressed = true
	var click := InputEventMouseButton.new(); click.pressed = true; click.button_index = MOUSE_BUTTON_LEFT
	var wheel := InputEventMouseButton.new(); wheel.pressed = true; wheel.button_index = MOUSE_BUTTON_WHEEL_DOWN
	var touch := InputEventScreenTouch.new(); touch.pressed = true
	var pan := InputEventPanGesture.new()
	var drag := InputEventScreenDrag.new()
	var held := InputEventMouseMotion.new(); held.button_mask = MOUSE_BUTTON_MASK_LEFT
	var hover := InputEventMouseMotion.new()
	for event in [key, click, touch]:
		expect(Host._user_activity(event) == Host.Activity.CLAIM, "%s claims" % event.get_class())
	for event in [wheel, pan, drag, held]:
		expect(Host._user_activity(event) == Host.Activity.HOLD, "%s only holds" % event.get_class())
	expect(Host._user_activity(hover) == Host.Activity.NONE, "Hovering is not activity")


func test_a_drag_keeps_the_owners_hold_but_never_claims() -> void:
	var owner := fixture("self")
	owner.backend.follow.claimed()
	owner.backend.note_activity(owner.host, false)
	expect(owner.transport.activity == 1 and claims(owner).is_empty(), "A drag on the owner keeps its hold")
	var other := fixture("other")
	other.backend.follow.claimed()
	for i in 5: other.backend.note_activity(other.host, false)
	expect(claims(other).is_empty(), "A drag on another client never takes the area mid-gesture")
	other.backend.note_activity(other.host)
	expect(claims(other).size() == 1, "A press does")
	release(owner)
	release(other)


func test_overview_blocks_fit_until_a_pane_is_back_in_main() -> void:
	var f := fixture("other")
	f.backend.follow.claimed()
	f.host.workspace_layout.tabs[0].focused = ""
	f.backend.sync_window_area(f.host)
	f.backend.note_activity(f.host)
	f.backend.commit_workspace(f.host)
	expect(f.transport.sent.is_empty(), "Input in Overview leaves the shared area alone")
	expect(f.backend.content_rect(f.host, FIT) == SERVER, "Overview letterboxes the shared area")
	f.host.workspace_layout.tabs[0].focused = "t1"
	f.backend.note_activity(f.host)
	expect(claims(f).size() == 1, "Input with a pane in Main takes the area, whatever pane another client focuses")
	release(f)


func test_a_fit_to_main_view_knows_when_it_reflows_the_main_area() -> void:
	var f := fixture("self")
	expect(f.backend.main_refit_needed(f.host), "The owner returning to Main View with another window size claims a new area")
	topology(f, "self", FIT)
	expect(not f.backend.main_refit_needed(f.host), "An area already fitted to this window needs no reflow")
	f.host.workspace_view.fit = Rect2(0, 34, 1052, 766)
	expect(f.backend.main_refit_needed(f.host), "Docks changed while away from Main View: arriving claims the new area")
	f.host.workspace_view.overview = true
	expect(f.backend.main_refit_needed(f.host), "Asked from Overview, before the camera arrives")
	f.host.workspace_view.overview = false
	f.backend.claim_area(f.host)
	expect(not f.backend.main_refit_needed(f.host), "Once claimed, the pending area is the fitted one")
	release(f)
	var other := fixture("other")
	expect(other.backend.main_refit_needed(other.host), "Zooming to Main View is input: it takes another client's area")
	release(other)
	var following := fixture("self", false)
	expect(not following.backend.main_refit_needed(following.host), "Follow Server never claims")
	release(following)


func test_a_fit_claim_holds_until_its_own_layout_applied() -> void:
	var f := fixture("self")
	f.backend.claim_area(f.host)
	var request: int = f.backend.pending_edit
	expect(claims(f).size() == 1 and rect_of(claims(f)[0].edit.settings.area) == FIT, "The fit claims this window's area")
	accept(f)
	expect(not f.backend.layout_settled(f.host), "The reply alone does not release the fit's hold")
	f.transport.layout_applied.emit(request + 1)
	expect(not f.backend.layout_settled(f.host), "Another edit's acknowledgement does not release it")
	f.transport.layout_applied.emit(request)
	expect(f.backend.layout_settled(f.host), "Its own layout_applied releases it")
	release(f)
