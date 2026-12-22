extends "res://tests/unit/test_case.gd"
## WorkspaceView's side of a Cmd+B tile slide (WorkspaceView.tile_slide):
## - the graph overlay learns which panes float (they only move with the
##   area) and which one is dragged (it stays under the pointer), and leaves
##   placing the ports to the graph sync refresh() runs next;
## - an unchanged map (navigated mid-slide, the tiles frozen) is reused, so
##   the overlay keeps its mapped wires and ports instead of redoing them on
##   every refresh;
## - area claims wait for a sliding Main View only, not for a freeze;
## - a drag mid-slide targets the tile shown under the pointer, and its drop
##   outline shows where the tiles show.
const View := preload("res://scenes/WorkspaceView.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")
const Graph := preload("res://tests/support/ServerGraph.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const VIEWPORT := Vector2(1280, 790)
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom


## Records what the view tells the overlay.
class RecordingOverlay extends Overlay:
	var calls: Array = []
	func set_tile_slide(slide: RefCounted, floating: Array = [], held: Array = [], place := true) -> void:
		calls.append({"slide": slide, "floating": floating, "held": held, "place": place})
		super(slide, floating, held, place)


class SlidingView extends View:
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, 42 + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2:
		return workspace_region().layout_rect()


## Two tiles side by side, a floating window and a dragged one, over
## content_rect().
func _lay_out(view: SlidingView) -> void:
	var area := view.content_rect()
	var half := floorf((area.size.x - 8.0) * .5)
	view.pane_rects.clear()
	view.pane_rects["t1"] = Rect2(area.position, Vector2(half, area.size.y))
	view.pane_rects["t2"] = Rect2(area.position + Vector2(half + 8.0, 0), Vector2(area.size.x - half - 8.0, area.size.y))
	view.pane_rects["t9"] = Rect2(area.position + Vector2(200, 120), Vector2(320, 240))
	view.pane_rects["t5"] = Rect2(area.position + Vector2(500, 300), Vector2(320, 200))


## refresh() in Main View: the camera, the layout, then the tiles as shown.
func _refresh(view: SlidingView) -> void:
	var frame := view.main_frame()
	view._show_main_frame(frame)
	_lay_out(view)
	view._update_tile_slide(frame.get("tile_slide", false))


## A view halfway through Cmd+B hiding the docks (`from` to `to`), with t5
## dragged.
func _sliding_view(from := DOCKS, to := Vector4.ZERO) -> SlidingView:
	var view := SlidingView.new()
	view.size = VIEWPORT
	var original: Control = view.agent_links
	view.agent_links = RecordingOverlay.new()
	original.free()
	view._main_tiles.assign(["t1", "t2"])
	view.moving = "t5"
	view.dock_insets = from
	_refresh(view)
	view.set_dock_insets(to)
	view.set_slide_insets(from)
	_refresh(view)
	view.set_slide_insets(from.lerp(to, .5))
	_refresh(view)
	return view


func _free(view: SlidingView) -> void:
	view.agent_links.free()
	view.free()


func test_the_overlay_learns_floating_and_dragged_panes_and_places_ports_once() -> void:
	var view := _sliding_view()
	var calls: Array = view.agent_links.calls
	expect(view.tile_slide != null, "Fixture: halfway, the tiles slide")
	var last: Dictionary = calls[-1]
	expect(last.slide == view.tile_slide, "The overlay maps through the view's slide")
	expect(last.floating == ["t9"], "Floating panes only move with the area (%s)" % [last.floating])
	expect(last.held == ["t5"], "The dragged pane stays where sync puts it (%s)" % [last.held])
	expect(not last.place, "refresh() syncs the graph next: the overlay does not place its ports first")
	expect(view.shown_rect("t5") == view.pane_rects.t5, "The dragged pane shows as laid out (%s)" % view.shown_rect("t5"))
	expect(view.shown_rect("t9").size == view.pane_rects.t9.size, "A floating pane keeps its size (%s)" % view.shown_rect("t9"))
	# Hiding: the tiles lay out at the new edge (x = 0) and show halfway, where
	# the left dock's edge is now; padding keeps its width.
	var halfway: float = DOCKS.x * .5 + view.pane_rects.t1.position.x
	expect(is_equal_approx(view.shown_rect("t1").position.x, halfway), "A tile shows in the docks' moving area (%s, want x %s)" % [view.shown_rect("t1"), halfway])
	_free(view)


func test_a_freeze_reuses_the_map_and_releases_area_claims() -> void:
	var view := _sliding_view()
	expect(view.holds_area_claim(), "Sliding, the landing claims the area")
	var slide: RefCounted = view.tile_slide
	var calls: int = view.agent_links.calls.size()
	var shown := view.shown_rect("t1")
	# A pan or pinch mid-slide: navigated, Main View stops following the docks.
	view.overview = true
	view.set_slide_insets(DOCKS * .25)
	for refresh in 3:
		_lay_out(view)
		view._update_tile_slide(false)
	expect(view.tile_slide == slide, "The frozen tiles keep the same map")
	expect(view.agent_links.calls.size() == calls, "The overlay is not told again (%d calls, was %d)" % [view.agent_links.calls.size(), calls])
	expect(view.shown_rect("t1") == shown, "The tiles stay where they show (%s, was %s)" % [view.shown_rect("t1"), shown])
	expect(not view.holds_area_claim(), "A freeze does not hold area claims")
	# Back in Main View at rest: the tiles show as laid out.
	view.overview = false
	view.set_slide_insets(null)
	_refresh(view)
	expect(view.tile_slide == null and not view.holds_area_claim(), "At rest nothing is mapped or held")
	expect(view.agent_links.calls[-1].slide == null, "The overlay shows the layout again")
	_free(view)


## `place` false leaves the ports where the last sync put them; the sync that
## follows places them through the slide.
func test_set_tile_slide_without_placing_leaves_ports_for_the_sync() -> void:
	var tiled := {"t1": Rect2(12, 54, 626, 730), "t2": Rect2(646, 54, 622, 730)}
	var graph := Graph.new()
	graph.nodes = {"t1": {"provider": "codex"}, "t2": {"provider": "codex"}}
	graph.connect_nodes({"from": "t1", "to": "t2", "send": true})
	var parent := Control.new()
	var overlay := Overlay.new()
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	var project := func(p): return p
	overlay.sync(tiled, graph.edges.values(), project, true, tiled)
	var socket: Button = overlay.sockets(true)[overlay.sheet_links[0].from_socket]
	var before := socket.position
	var slide: RefCounted = Layout._core().tile_slide(Rect2(8, 50, 1264, 738), Rect2(316, 50, 908, 738), tiled)
	overlay.set_tile_slide(slide, [], [], false)
	expect(socket.position == before, "Not placed yet (%s, was %s)" % [socket.position, before])
	overlay.sync(tiled, graph.edges.values(), project, true, tiled)
	socket = overlay.sockets(true)[overlay.sheet_links[0].from_socket]
	expect(socket.position.distance_to(before) > 1.0, "The sync places the port through the slide (%s, was %s)" % [socket.position, before])
	parent.free()
	graph.free()


## Mid-slide the pointer is over the tiles as shown. A drop targets the tile
## shown under it, not the one laid out there: in both directions, a point
## where the two disagree.
func test_a_drop_targets_the_tile_shown_under_the_pointer() -> void:
	# Hiding: the shown t1 still reaches over the laid-out t2.
	var view := _sliding_view()
	var t1 := view.shown_rect("t1")
	var point := Vector2(t1.end.x - 4, t1.get_center().y)
	expect(view.pane_rects.t2.has_point(point), "Fixture: laid out, t2 is under %s" % point)
	expect(view.pane_rects.t1.has_point(view.laid_point(point)), "Hiding, the drop lands in t1 (%s)" % view.laid_point(point))
	_free(view)
	# Showing: the shown t2 already reaches over the laid-out t1.
	view = _sliding_view(Vector4.ZERO, DOCKS)
	var t2 := view.shown_rect("t2")
	point = Vector2(t2.position.x + 4, t2.get_center().y)
	expect(view.pane_rects.t1.has_point(point), "Fixture: laid out, t1 is under %s" % point)
	expect(view.pane_rects.t2.has_point(view.laid_point(point)), "Showing, the drop lands in t2 (%s)" % view.laid_point(point))
	_free(view)
	# At rest a point is its own layout point.
	view = SlidingView.new()
	expect(view.laid_point(point) == point, "At rest the pointer is not mapped")
	_free(view)


## The drop outline shows where the tiles show. Free windows, the carried
## pane too, hold where they show: the layout keeps them without the area's
## remaining shift (laid_rect), and the outline puts them back.
func test_a_drop_preview_outlines_the_tiles_as_shown() -> void:
	var view := _sliding_view()
	var carried: Rect2 = view.pane_rects.t5
	var plan := {
		"tree": {"tiling": true, "tiles": {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}},
		"rectangles": {"t1": view.pane_rects.t1, "t2": view.pane_rects.t2, "t9": view.pane_rects.t9, "t5": view.laid_rect(carried)},
		"incoming": ["t5"],
	}
	var shown: Dictionary = view.shown_plan(plan)
	expect(shown.rectangles.t1 == view.shown_rect("t1"), "A tile's outline is the tile as shown (%s)" % shown.rectangles.t1)
	expect(shown.rectangles.t2 == view.shown_rect("t2"), "So is its neighbour's (%s)" % shown.rectangles.t2)
	expect(shown.rectangles.t9 == view.shown_rect("t9"), "A floating outline moves with the area (%s)" % shown.rectangles.t9)
	expect(shown.rectangles.t5.is_equal_approx(carried), "The carried pane's outline stays under the pointer (%s, held %s)" % [shown.rectangles.t5, carried])
	expect(plan.rectangles.t1 == view.pane_rects.t1, "The plan itself keeps the layout for release")
	_free(view)


## A free window dropped mid-slide stays where it shows: recorded without the
## remaining shift, it shows there again as a floating window.
func test_a_free_drop_mid_slide_keeps_its_place() -> void:
	var view := _sliding_view()
	var held := Rect2(400, 200, 320, 240)
	var laid := view.laid_rect(held)
	expect(laid.position != held.position, "Fixture: the free windows show shifted (%s)" % laid)
	expect(laid.size == held.size, "Its size is kept (%s)" % laid)
	expect(view.tile_slide.floating(laid).is_equal_approx(held), "Dropped, it shows where it was held (%s)" % view.tile_slide.floating(laid))
	_free(view)
	view = SlidingView.new()
	expect(view.laid_rect(held) == held, "At rest a held rect is its layout")
	_free(view)


## A proposed split shows with the gap it will have: the outline maps the
## plan's own tiles, not the current ones.
func test_a_split_preview_keeps_its_gap() -> void:
	var view := _sliding_view()
	var t2: Rect2 = view.pane_rects.t2
	var half := floorf((t2.size.x - 8.0) * .5)
	var plan := {
		"tree": {"tiling": true, "tiles": {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}, {"pane": "t3"}]}},
		"rectangles": {
			"t1": view.pane_rects.t1,
			"t2": Rect2(t2.position, Vector2(half, t2.size.y)),
			"t3": Rect2(t2.position + Vector2(half + 8.0, 0), Vector2(t2.size.x - half - 8.0, t2.size.y)),
		},
		"incoming": ["t3"],
	}
	var shown: Dictionary = view.shown_plan(plan)
	var gap: float = shown.rectangles.t3.position.x - shown.rectangles.t2.end.x
	expect(is_equal_approx(gap, 8.0), "The new gap keeps its width (%s)" % gap)
	expect(is_equal_approx(shown.rectangles.t2.position.x - shown.rectangles.t1.end.x, 8.0), "So does the old one")
	_free(view)


## Status strips avoid the ports where they show: a tile's port maps with the
## tiles, a floating pane's moves with the area, a held pane's stays.
func test_status_strips_see_ports_where_they_show() -> void:
	var tiled := {"t1": Rect2(12, 54, 626, 730), "t2": Rect2(646, 54, 622, 730)}
	var slide: RefCounted = Layout._core().tile_slide(Rect2(8, 50, 1264, 738), Rect2(316, 50, 908, 738), tiled)
	var overlay := Overlay.new()
	overlay.set_tile_slide(slide, ["t9"], ["t5"], false)
	var anchor := Vector2(638, 400)
	expect(overlay.shown_anchor("t1", anchor) == slide.point(anchor), "A tile's port maps with the tiles (%s)" % overlay.shown_anchor("t1", anchor))
	expect(overlay.shown_anchor("t9", anchor) == anchor + slide.floating(Rect2()).position, "A floating pane's port moves with the area (%s)" % overlay.shown_anchor("t9", anchor))
	expect(overlay.shown_anchor("t5", anchor) == anchor, "A held pane's port stays (%s)" % overlay.shown_anchor("t5", anchor))
	overlay.set_tile_slide(null)
	expect(overlay.shown_anchor("t1", anchor) == anchor, "At rest a port is at its anchor")
	overlay.free()
