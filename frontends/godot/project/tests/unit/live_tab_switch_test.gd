extends "res://tests/unit/test_case.gd"
## Push/Pull tab switches draw both workspaces live: a LiveWorkspaceView draws
## the canvas's own items for each tab, and WorkspaceView.begin_live_switch
## keeps the departing tab's hidden panes drawing for its view only (input and
## focus stay with the real, hidden widgets). Session switches keep their
## retained snapshots. Outside the tree (tests/run.gd) these check the state
## each piece sets; the GPU smokes check the drawn frames.
const View := preload("res://scenes/WorkspaceView.gd")
const World := preload("res://scenes/TerminalWorld.gd")
const Effects := preload("res://scenes/Effects.gd")
const LiveView := preload("res://scenes/LiveWorkspaceView.gd")


## Records what the switch draws while hidden and gives back, without the
## overlay's graph (its copy needs a laid-out graph).
class SwitchView extends View:
	var drawn: Array = []
	var restored: Array = []
	func _copy_departing_graph() -> Array[Node2D]: return []
	func _draw_hidden(item: CanvasItem) -> void: drawn.append(item)
	func _restore_drawn(item: CanvasItem) -> void: restored.append(item)


## A departing graph copy: the wires (tagged as _copy_departing_graph tags
## them) and the sockets.
class GraphSwitchView extends SwitchView:
	var copies: Array[Node2D] = []
	func _copy_departing_graph() -> Array[Node2D]:
		var wires: Node2D = preload("res://scenes/GraphWireLayer.gd").new()
		wires.frozen = true
		wires.set_meta("graph_layer", "wires")
		var sockets: Node2D = preload("res://scenes/GraphWireLayer.gd").new()
		sockets.frozen = true
		copies.assign([wires, sockets])
		return copies.duplicate()


## A departing view, as begin_live_switch's owner sees it.
class Holder extends RefCounted:
	var view: Control
	var frozen := false
	func freeze() -> void:
		frozen = true
		view.end_live_switch(self)


class LiveWorld extends Node:
	var live := true
	var fly_dur := 0.0
	var tab_fx_t := .5
	func live_tab_switch() -> bool: return live


class Host extends Node:
	var world: Node
	var presentation_active := true


func _view() -> SwitchView:
	var view := SwitchView.new()
	for key in ["t1", "t2", "t3"]: view.panes[key] = Control.new()
	view.status_strips["t1"] = Control.new()
	return view


func _free(view: SwitchView) -> void:
	for key in view.panes: view.panes[key].free()
	for key in view.status_strips: view.status_strips[key].free()
	if is_instance_valid(view.host):
		if is_instance_valid(view.host.world): view.host.world.free()
		view.host.free()
	view.agent_links.free()
	view.free()


func _holder(view: SwitchView) -> Holder:
	var holder := Holder.new()
	holder.view = view
	return holder


func test_only_push_pull_tab_switches_are_live() -> void:
	var world := World.new()
	world.fx_cfg = Effects.new()
	world.fx_cfg.set_option("scene.tab_switch", "effect", "push_pull")
	expect(world.live_tab_switch(), "A Push/Pull tab switch is live")
	world.session_transition_active = true
	expect(not world.live_tab_switch(), "A session switch keeps its retained snapshots")
	world.session_transition_active = false
	world.fx_cfg.set_option("scene.tab_switch", "effect", "none")
	expect(not world.live_tab_switch(), "Without a tab effect nothing is shown live")
	world.free()


func test_a_live_view_draws_the_canvas_until_it_freezes() -> void:
	var view := _view()
	var area := Rect2(40, 30, 300, 200)
	var live: SubViewport = LiveView.create(view, area, 2.0, View.ARRIVING_LAYER)
	expect(live.world_2d == view.canvas.world_2d, "It draws the canvas's own items, not copies")
	expect(live.canvas_offset == Transform2D(0.0, -area.position) and live.size_2d_override == Vector2i(300, 200),
			"It frames its area in canvas pixels (%s, %s)" % [live.canvas_offset, live.size_2d_override])
	# Outside the tree it has no canvas yet: _enter_tree applies the offset.
	expect(live.canvas_transform == Transform2D.IDENTITY, "Nothing moves a canvas before the view enters the tree")
	expect(live.canvas_cull_mask == (1 | View.ARRIVING_LAYER), "It draws its tab and the items both tabs share")
	expect(live.canvas_cull_mask & View.MAIN_OUTLINE_LAYER == 0
			and View.MAIN_OUTLINE_LAYER & (1 | View.ARRIVING_LAYER | View.DEPARTING_LAYER) == 0,
			"Main View's outline stays out of both live views")
	expect(live.render_target_update_mode == SubViewport.UPDATE_ALWAYS, "It draws every frame")
	live.freeze()
	expect(live.render_target_update_mode == SubViewport.UPDATE_DISABLED, "Frozen, it keeps its last frame")
	var raster := live.size
	live.request_extent(Vector2(4000, 4000))
	live._raster_changed()
	expect(live.size == raster and live.render_target_update_mode == SubViewport.UPDATE_DISABLED,
			"A frozen frame is never resized or drawn again")
	live.free()
	_free(view)


func test_a_live_switch_draws_the_departing_panes_for_its_view_only() -> void:
	var view := _view()
	var holder := _holder(view)
	var mask := view.canvas.canvas_cull_mask
	view.begin_live_switch(["t1", "t2"], holder)
	expect(view.live_switch_active(), "The departing view holds the switch")
	expect(view.panes.t1.visibility_layer == View.DEPARTING_LAYER and view.panes.t2.visibility_layer == View.DEPARTING_LAYER
			and view.status_strips.t1.visibility_layer == View.DEPARTING_LAYER, "The departing panes and strips draw for the departing view")
	expect(view.panes.t3.visibility_layer == View.ARRIVING_LAYER, "The other panes draw for the arriving view")
	expect(view.agent_links.wire_layer.visibility_layer == View.ARRIVING_LAYER and view.agent_links.marker_layer.visibility_layer == View.ARRIVING_LAYER
			and view.chromium_links.wire_layer.visibility_layer == View.ARRIVING_LAYER, "The live graph is the arriving tab's")
	expect(view.canvas.canvas_cull_mask == mask & ~View.DEPARTING_LAYER, "The canvas itself skips the departing panes")
	expect(view.drawn.is_empty(), "Shown panes need nothing more (%s)" % [view.drawn])
	# The arriving tab installs: refresh() and the status layout hide them.
	view.panes.t1.hide()
	view.status_strips.t1.hide()
	view._apply_live_switch_layers()
	expect(view.drawn == [view.panes.t1, view.status_strips.t1], "Hidden departing panes and strips still draw (%s)" % [view.drawn])
	expect(not view.panes.t1.visible, "They stay hidden to input and focus")
	view.end_live_switch(_holder(view))
	expect(view.live_switch_active(), "Only the holder ends its switch")
	view.end_live_switch(holder)
	expect(not view.live_switch_active(), "The departing view lets the panes go")
	for key in view.panes:
		expect(view.panes[key].visibility_layer == 1, "%s draws on the canvas's layer again" % key)
	expect(view.status_strips.t1.visibility_layer == 1 and view.agent_links.wire_layer.visibility_layer == 1, "Strips and graph too")
	expect(view.canvas.canvas_cull_mask == mask, "The canvas draws every layer again")
	expect(view.restored == [view.panes.t1, view.status_strips.t1, view.panes.t2], "Departing items draw as their visibility says (%s)" % [view.restored])
	_free(view)


func test_a_newer_switch_freezes_the_previous_departure() -> void:
	var view := _view()
	var mask := view.canvas.canvas_cull_mask
	var first := _holder(view)
	var second := _holder(view)
	view.begin_live_switch(["t1"], first)
	view.begin_live_switch(["t3"], second)
	expect(first.frozen, "The previous departing view keeps its last frame")
	expect(view.panes.t1.visibility_layer == View.ARRIVING_LAYER and view.panes.t3.visibility_layer == View.DEPARTING_LAYER,
			"The newer switch's departing panes are held")
	expect(view.canvas.canvas_cull_mask == mask & ~View.DEPARTING_LAYER, "The canvas skips them")
	view.end_live_switch(second)
	expect(view.canvas.canvas_cull_mask == mask and not view.live_switch_active(), "Ending it restores the canvas")
	_free(view)


func test_push_pull_keeps_the_graph_and_strips_drawing_during_the_switch() -> void:
	for live in [true, false]:
		var view := _view()
		var host := Host.new()
		var world := LiveWorld.new()
		world.live = live
		host.world = world
		view.host = host
		view.set_connection_transition(true)
		var label := "Push/Pull" if live else "A session switch"
		expect(view.agent_links.wire_layer.visible == live and view.agent_links.marker_layer.visible == live
				and view.chromium_links.wire_layer.visible == live, "%s: the canvas's graph draws: %s" % [label, live])
		expect(is_equal_approx(view.status_strips.t1.modulate.a, 1.0 if live else 0.0), "%s: status strips draw: %s" % [label, live])
		expect(is_zero_approx(view.agent_links.modulate.a), "%s: the screen-space ports stay hidden" % label)
		view.set_connection_transition(false)
		expect(view.agent_links.wire_layer.visible and is_equal_approx(view.agent_links.modulate.a, 1.0), "%s: everything shows after the switch" % label)
		_free(view)


func test_the_live_area_covers_the_panes_within_the_dolly_reach() -> void:
	var visible := Rect2(0, 0, 400, 300)
	var rect: Rect2 = World.live_transition_rect(visible, [Rect2(10, 10, 100, 80), Rect2(200, 150, 100, 100)])
	expect(rect == Rect2(-54, -54, 418, 368), "The panes with their margin (%s)" % rect)
	var far: Rect2 = World.live_transition_rect(visible, [Rect2(-2000, -2000, 5000, 5000)])
	expect(far == Rect2(-200, -150, 800, 600), "Never beyond twice the visible span (%s)" % far)
	expect(not World.live_transition_rect(visible, []).has_area(), "No panes: nothing to draw")
	expect(not World.live_transition_rect(visible, [Rect2(5000, 5000, 10, 10)]).has_area(), "Panes out of reach: nothing to draw")


func test_a_hidden_pane_draws_its_whole_subtree() -> void:
	var pane := Control.new()
	var header := Control.new()
	var title := Label.new()
	var closed := Control.new()
	var tucked := Control.new()
	var nested := Control.new()
	var terminal := SubViewport.new()
	var ink := Control.new()
	pane.add_child(header)
	header.add_child(title)
	pane.add_child(closed)
	closed.hide()
	closed.add_child(nested)
	pane.add_child(tucked, false, Node.INTERNAL_MODE_BACK)
	pane.add_child(terminal)
	terminal.add_child(ink)
	pane.hide()
	var items: Array[CanvasItem] = View.hidden_draw_items(pane)
	# Hiding a node hides every descendant's canvas item, internal ones too.
	expect(items == [pane, header, tucked, title], "The pane, its shown children and theirs (%s)" % [items])
	expect(not closed in items and not nested in items, "Children hidden on their own stay hidden")
	expect(not ink in items, "A viewport draws its own canvas")
	pane.free()


func test_push_pull_keeps_headers_and_strips_laid_out_in_flight() -> void:
	for live in [true, false]:
		var view := _view()
		var host := Host.new()
		var world := LiveWorld.new()
		world.live = live
		host.world = world
		view.host = host
		var label := "Push/Pull" if live else "A session switch"
		expect(view._layout_settled(false) == live, "%s: titles and strips stay shown mid-switch: %s" % [label, live])
		expect(view._layout_settled(true), "%s: the arriving tab lays out once at the start" % label)
		world.fly_dur = .4
		expect(not view._layout_settled(false), "%s: a camera flight still holds the layout" % label)
		_free(view)


func test_push_pull_draws_and_retracts_the_live_graph_along_its_paths() -> void:
	var view := GraphSwitchView.new()
	for key in ["t1", "t2", "t3"]: view.panes[key] = Control.new()
	var live_wires: Node2D = view.agent_links.wire_layer
	var markers: Node2D = view.agent_links.marker_layer
	# Arriving: the live wires draw in from their outputs; indicators wait.
	var arriving: SubViewport = LiveView.create(view, Rect2(0, 0, 200, 100), 1.0, View.ARRIVING_LAYER)
	expect(not arriving.departing, "The arriving view draws the live graph")
	arriving.set_graph_connected(0.25)
	expect(is_equal_approx(live_wires._connected, 0.25) and is_equal_approx(view.chromium_links.wire_layer._connected, 0.25),
			"Live wires and owner links show a quarter of each path (%s)" % live_wires._connected)
	expect(is_equal_approx(markers._connected, 0.25) and markers.clips_markers(),
			"Live indicators keep animating, clipped to the drawn part (%s)" % markers._connected)
	markers.marker_fraction = 0.5
	expect(not markers._live_paint_visible(), "A pulse past the drawn part is not painted")
	markers.marker_fraction = 0.2
	expect(markers._live_paint_visible(), "A pulse on the drawn part is painted")
	markers.marker_fraction = 0.0
	view.release_live_graph(Node.new())
	expect(is_equal_approx(view.live_graph_connected(), 0.25), "Only the view drawing the graph gives it back")
	arriving.freeze()
	expect(is_equal_approx(view.live_graph_connected(), 1.0) and is_equal_approx(markers._connected, 1.0) and not markers.clips_markers(),
			"A frozen or finished arrival leaves the whole live graph showing, without route lookups")
	arriving.set_graph_connected(0.0)
	expect(is_equal_approx(view.live_graph_connected(), 1.0), "A frozen view no longer drives the graph")
	arriving.free()
	# Departing: its graph copies retract toward their outputs; sockets stay.
	var departing: SubViewport = LiveView.create(view, Rect2(0, 0, 200, 100), 1.0, View.DEPARTING_LAYER)
	expect(departing.departing, "The departing view draws its graph copies")
	departing.hold_departing(view, [])
	departing.set_graph_connected(0.4)
	expect(is_equal_approx(view.copies[0]._connected, 0.4) and is_equal_approx(view.copies[1]._connected, 1.0),
			"Departing wires show 40%% from their outputs; sockets stay whole (%s, %s)" % [view.copies[0]._connected, view.copies[1]._connected])
	expect(is_equal_approx(view.live_graph_connected(), 1.0), "The departure leaves the arriving live graph alone")
	view.set_live_graph_connected(_holder(view), true, 0.0)
	expect(is_equal_approx(view.copies[0]._connected, 0.4), "Only the holding view clips the departing copies")
	# TabTransition2D drives both with the shared graph timing (SceneTransitionFade).
	var arriving_again: SubViewport = LiveView.create(view, Rect2(0, 0, 200, 100), 1.0, View.ARRIVING_LAYER)
	var transition: Node2D = preload("res://scenes/TabTransition2D.gd").new()
	transition.live_views.append({"view": arriving_again})
	for progress in [1.0, 0.9, 0.1, 0.0]:
		transition.set_progress(progress)
		var expected: float = transition._fade.graph_alpha(progress)
		expect(is_equal_approx(view.live_graph_connected(), expected),
				"At progress %.1f the live graph shows %.3f of each path (%.3f)" % [progress, expected, view.live_graph_connected()])
	transition.free()
	arriving_again.free()
	departing.freeze()
	expect(not view.live_switch_active(), "Freezing the departure lets its graph copies go")
	departing.free()
	for key in view.panes: view.panes[key].free()
	view.agent_links.free()
	view.free()


func test_live_wire_arrows_show_once_half_the_path_is_drawn() -> void:
	var layer: Node2D = preload("res://scenes/GraphWireLayer.gd").new()
	var entry: Node2D = layer.wire_entry("t1>t2", [PackedVector2Array([Vector2.ZERO, Vector2(100, 0)])], "t1")
	expect(entry != layer and entry.frozen, "A live wire keeps its own retained entry")
	# As AgentGraphOverlay.draw_established_links tags the mid-path arrow.
	entry.marker_fraction = 0.5
	entry.polygon(PackedVector2Array([Vector2(45, -4), Vector2(55, 0), Vector2(45, 4)]), Color.WHITE)
	entry.marker_fraction = 0.0
	var arrow: Array = entry.commands.filter(func(command): return command[0] == &"draw_colored_polygon" or command[0] == &"draw_polygon")
	expect(not arrow.is_empty() and arrow.all(func(command): return is_equal_approx(command[2], 0.5)), "The arrow is tagged mid-path (%s)" % [arrow])
	layer.set_connected(0.25)
	expect(is_equal_approx(entry._connected, 0.25) and not arrow.any(func(command): return entry._command_visible(command)),
			"A quarter-drawn arriving wire hides its arrow")
	var later: Node2D = layer.wire_entry("t2>t3", [PackedVector2Array([Vector2.ZERO, Vector2(0, 100)])], "t2")
	expect(is_equal_approx(later._connected, 0.25), "A wire routed mid-arrival shows the same drawn part")
	layer.set_connected(0.75)
	expect(arrow.all(func(command): return entry._command_visible(command)), "Past halfway the arrow shows")
	layer.set_connected(1.0)
	expect(is_equal_approx(entry._connected, 1.0) and is_equal_approx(later._connected, 1.0), "A landed graph draws every arrow")
	layer.free()


func test_removed_wire_trail_grows_between_marker_thresholds() -> void:
	var layer: Node2D = preload("res://scenes/GraphWireLayer.gd").new()
	layer.frozen = true
	layer.marker_fraction = 0.2
	var path := PackedVector2Array([Vector2.ZERO, Vector2(10, 0), Vector2(10, 30)])
	layer.sheet_failure(Vector2(8, 0), 1.0, 1.0, path)
	var trail: Array = layer.commands[0]
	expect(trail[0] == &"_draw_failure_trail", "Detached trail is clipped at paint time")
	layer.set_connected(0.1)
	var hidden: int = layer.marker_redraw_requests
	layer.set_connected(0.15)
	expect(layer.marker_redraw_requests == hidden, "Hidden trails skip redraws")
	expect(not layer._command_visible(trail), "Failure waits for its marker")
	layer.set_connected(0.4)
	var redraws: int = layer.marker_redraw_requests
	layer.set_connected(0.5)
	expect(layer.marker_redraw_requests == redraws + 1, "Growing trail redraws between markers")
	var shown := SceneGeometry.revealed_path(trail[1][0], layer._connected)
	expect(shown == PackedVector2Array([Vector2.ZERO, Vector2(10, 0), Vector2(10, 10)]), "Trail stops halfway around the bend")
	layer.free()


func test_snapshot_layers_need_no_live_workspace_during_flight_or_interruption() -> void:
	var world := World.new()
	var snapshot := preload("res://scenes/CellShatter.gd").new()
	world.tab_fx_preparing = true
	world.tab_fx_in.append(snapshot)
	for frame in range(3):
		expect(world._terminal_presentation_frame(Vector2.ZERO) == null,
			"A retained session snapshot has no live cursor frame")
	world._freeze_transition_layer(snapshot)
	expect(not snapshot.has_meta("live_workspace"), "Retiring a snapshot needs no workspace")
	world.tab_fx_in.clear()
	snapshot.free()
	world.free()
