extends "res://tests/unit/test_case.gd"

const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Pane := preload("res://scenes/WorkspacePane.gd")
const View := preload("res://scenes/WorkspaceView.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")

class App extends RefCounted:
	var drag := {}

class Backend extends RefCounted:
	var sizes: Array[Rect2] = []
	func resize_pane(_host: Node, _key: String, rect: Rect2) -> void: sizes.append(rect)

class Host extends Node:
	var pane_focus := "t1"
	var application := App.new()
	var session_backend := Backend.new()
	var workspace_layout := Layout.new()
	var workspace_view: Control
	var tiling_config := {"gap": 8.0}

class ProjectedView extends View:
	var projection := Vector2.ONE
	func window_point(point: Vector2) -> Vector2: return point * projection
	func content_rect() -> Rect2: return Rect2(0, 0, 1000, 600)
	func refresh() -> void:
		pane_rects.clear()
		Layout.arrange(host.workspace_layout.tab(1).tree, content_rect(), pane_rects)

func fixture(view: ProjectedView = null) -> ProjectedView:
	if view == null: view = ProjectedView.new()
	var host := Host.new()
	host.workspace_view = view
	view.host = host
	host.workspace_layout.add(1, {"windows": [{"pane": "t1"}, {"pane": "t2"}]})
	for index in 2:
		var pane := Pane.new()
		pane.host = host
		pane.key = PaneAddress.key((index + 1))
		pane.position = Vector2(100 + index * 430, 100)
		pane.size = Vector2(400, 300)
		view.panes[pane.key] = pane
		view.canvas_root.add_child(pane)
	return view

func test_resizing_across_main_boundary_preserves_geometry_and_membership() -> void:
	for tiling in [false, true]:
		for membership in ["floating", "stashed", "graph_floating"]:
			if tiling and membership == "floating": continue
			for origin in [Vector2(-20, 100), Vector2(620, 100), Vector2(100, -20), Vector2(100, 320)]:
				var view := fixture()
				view.overview = true
				view.navigation_center = Vector2(500, 300)
				view.navigation_zoom = .7
				var tree: Dictionary = view.host.workspace_layout.tab(1).tree
				tree.tiling = tiling
				var item := Layout.find(tree, "t1")
				item.rect = Rect2(origin, Vector2(400, 300))
				if membership != "floating": item[membership] = true
				view.refresh()
				var original := item.duplicate(true)
				var tiles: Dictionary = tree.get("tiles", {}).duplicate(true)
				var neighbor: Rect2 = view.pane_rects["t2"]
				var pane: Control = view.panes["t1"]
				pane._start_rect = original.rect
				for edge in [Vector2.LEFT, Vector2.RIGHT, Vector2.UP, Vector2.DOWN, Vector2(-1, -1), Vector2(1, -1), Vector2(-1, 1), Vector2.ONE]:
					pane._resize_edges = edge
					var wanted: Rect2 = pane._resize_rect(edge * 24.0)
					view.set_window_rect("t1", wanted, true)
					expect(view.pane_rects["t1"] == wanted, "Resize never fits a free pane back into Main: %s, tiling=%s, edge=%s" % [membership, tiling, edge])
					expect(item == original.merged({"rect": wanted}, true), "Resizing changes geometry, not stash or graph membership")
					expect(tree.get("tiles", {}) == tiles and view.pane_rects["t2"] == neighbor, "Resizing a free pane never changes the tiled tree or neighbors")
					expect(view.host.session_backend.sizes.back() == wanted, "Terminal sizing receives the exact requested geometry")
					view.set_window_rect("t1", original.rect, true)
					expect(item == original and view.pane_rects["t1"] == original.rect, "Cancellation restores geometry without changing membership")
				expect(view.overview and view.navigation_center == Vector2(500, 300) and view.navigation_zoom == .7, "Resizing never changes navigation")

func test_touch_targets_cover_every_edge_and_corner_without_covering_content() -> void:
	var extent := Vector2(400, 300)
	for zoom in [.25, .5, 1.0, 2.0]:
		var units: Vector2 = Vector2.ONE / zoom
		for direction in [Vector2.LEFT, Vector2.RIGHT, Vector2.UP, Vector2.DOWN, Vector2(-1, -1), Vector2(1, -1), Vector2(-1, 1), Vector2(1, 1)]:
			var edge: Vector2 = extent * (Vector2.ONE + direction) * .5
			expect(Pane.touch_resize_edges(edge + direction * 30.0 * units, extent, units) == direction, "All eight grips extend into empty canvas at constant screen size")
			expect(Pane.touch_resize_edges(edge + direction * 37.0 * units, extent, units) == Vector2.ZERO, "The expanded target has a bounded outer edge")
			expect(Pane.touch_resize_edges(edge - direction * 5.0 * units, extent, units) == direction, "The thin inside border is still grabbable")
		for direction in [Vector2.LEFT, Vector2.RIGHT, Vector2.UP, Vector2.DOWN]:
			var edge: Vector2 = extent * (Vector2.ONE + direction) * .5
			expect(Pane.touch_resize_edges(edge - direction * 9.0 * units, extent, units) == Vector2.ZERO, "Beyond the inside border, touches still belong to content")
		expect(Pane.touch_resize_edges(extent * .5, extent, units) == Vector2.ZERO, "Pane center stays interactive at every zoom")
	var tiny := Vector2(30, 20)
	expect(Pane.touch_resize_edges(tiny * .5, tiny, Vector2.ONE) == Vector2.ZERO, "Targets never swallow the entire interior of a tiny pane")

func test_real_pane_hit_testing_uses_projected_screen_size_and_preserves_mouse_grips() -> void:
	var view := fixture()
	var pane: Control = view.panes["t1"]
	for projection in [Vector2(.25, .5), Vector2(.5, .5), Vector2.ONE, Vector2(2, 1.5)]:
		view.projection = projection
		pane.scale = Vector2(1.2, .8)
		for direction in [Vector2.LEFT, Vector2.RIGHT, Vector2.UP, Vector2.DOWN]:
			var local: Vector2 = pane.size * (Vector2.ONE + direction) * .5 + direction * 30.0 / (projection * pane.scale)
			expect(pane._edge_at(local, true) == direction, "Camera and pane scaling leave the finger grip unchanged")
			expect(pane._edge_at(local) == Vector2.ZERO, "Mouse hits do not acquire the touch-only exterior zone")
		expect(pane._edge_at(Vector2(3, 100)) == Vector2.LEFT, "Existing mouse edge width is preserved")
		expect(pane._edge_at(pane.size - Vector2(10, 10)) == Vector2.ONE, "Existing mouse corner grip is preserved")

class ZoomedView extends ProjectedView:
	func view_point(point: Vector2) -> Vector2: return point * projection

func test_presentation_reserves_the_whole_top_strip_for_the_exit_pull_down() -> void:
	var view := ZoomedView.new()
	var host := Host.new()
	host.workspace_view = view
	view.host = host
	host.workspace_layout.add(1, {"windows": [{"pane": "t1"}]})
	var pane := Pane.new()
	pane.host = host
	pane.key = "t1"
	pane.position = Vector2(100, 100)
	pane.size = Vector2(400, 300)
	view.panes["t1"] = pane
	view.canvas_root.add_child(pane)
	expect(ChromiumPresentationPolicy.touch_top_height(640.0) == 56.0, "The shared touch band is 56 points on a normal pane")
	var grips := {
		Vector2(200, -10): Vector2.UP,
		Vector2(-10, -10): Vector2(-1, -1),
		Vector2(410, -10): Vector2(1, -1),
		Vector2(-10, 40): Vector2.LEFT,
		Vector2(410, 50): Vector2.RIGHT,
	}
	for point in grips:
		expect(pane._edge_at(point, true) == grips[point], "Outside presentation the top strip resizes: %s" % point)
	pane.presentation_mode = true
	for point in grips:
		expect(pane._edge_at(point, true) == Vector2.ZERO, "Presentation keeps top, upper corner and side grips inside 56 points for the pull-down: %s" % point)
	expect(pane._edge_at(Vector2(-10, 100), true) == Vector2.LEFT, "Side grips below the band still resize")
	expect(pane._edge_at(Vector2(200, 310), true) == Vector2.DOWN and pane._edge_at(Vector2(410, 310), true) == Vector2.ONE, "Bottom edge and corners still resize")
	expect(pane._edge_at(Vector2(3, 2)) == Vector2.ZERO and pane._edge_at(Vector2(3, 40)) == Vector2.ZERO, "Mouse top and upper side grips are reserved too")
	expect(pane._edge_at(Vector2(3, 100)) == Vector2.LEFT, "Mouse side grip below the band still resizes")
	view.projection = Vector2(2, 2)
	expect(pane._edge_at(Vector2(-5, 20), true) == Vector2.ZERO, "Zoomed in, the band covers 56 screen points: 28 pane units")
	expect(pane._edge_at(Vector2(-5, 40), true) == Vector2.LEFT, "Zoomed in, a side grip below 56 screen points still resizes")
	pane.presentation_mode = false
	expect(pane._edge_at(Vector2(-5, 20), true) == Vector2.LEFT, "Leaving presentation restores the upper side grip")
	view.free()
	host.free()

func test_presentation_top_strip_keeps_tiled_divider_grips_out() -> void:
	# The touch band is measured through view_point, as MobilePointer measures it.
	var view := fixture(ZoomedView.new())
	var tree: Dictionary = view.host.workspace_layout.tab(1).tree
	tree.tiling = true
	tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
	view.refresh()
	for key in ["t1", "t2"]:
		view.panes[key].position = view.pane_rects[key].position
		view.panes[key].size = view.pane_rects[key].size
	var divider: Dictionary = Layout.tile_dividers(tree.tiles, view.content_rect(), [], 8.0)[0]
	var pane: Control = view.panes["t2"]
	# Inside t2, within the finger grip of the divider on its left edge.
	var top := Vector2(divider.rect.get_center().x + 15.0, pane.position.y + 20.0)
	var lower := Vector2(top.x, pane.position.y + 120.0)
	expect(view.dividers_at(top, true).size() == 1, "Outside presentation the divider grip reaches the pane's top")
	pane.presentation_mode = true
	expect(view.dividers_at(top, true).is_empty(), "A presenting pane's top strip starts the exit pull-down, not a divider drag")
	expect(view.dividers_at(top).is_empty(), "Mouse divider grips leave the top strip too")
	expect(view.dividers_at(lower, true).size() == 1, "Below the strip the divider still resizes the tiles")
	expect(view.dividers_at(Vector2(divider.rect.get_center().x - 15.0, top.y), true).size() == 1,
		"The neighbouring tile keeps its side of the grip")
	pane.presentation_mode = false
	expect(view.dividers_at(top, true).size() == 1, "Leaving presentation restores the grip")

func test_exterior_targets_choose_nearest_edge_without_stealing_other_panes_content() -> void:
	var view := fixture()
	expect(view.resize_window_at(Vector2(510, 250), true) == "t1", "Closest edge wins in the gap, even when the other pane is in front")
	expect(view.resize_window_at(Vector2(520, 250), true) == "t2", "The opposite side of the gap picks the opposite pane")
	expect(view.resize_window_at(Vector2(510, 250)).is_empty(), "Mouse background is not a touch target")
	var front: Control = view.panes["t2"]
	front.position.x = 500
	expect(view.resize_window_at(Vector2(525, 250), true).is_empty(), "Expanded borders cannot steal a neighboring pane's content")
	front.position.x = 450
	expect(view.resize_window_at(Vector2(495, 250), true).is_empty(), "An obscured resize edge cannot grab through a front pane")
	front.hide()
	expect(view.resize_window_at(Vector2(495, 250), true) == "t1", "Hidden panes cannot block a visible resize edge")
	expect(view.resize_window_at(Vector2(1000, 800), true).is_empty(), "Distant background remains workspace navigation")

func test_focused_outline_accepts_mouse_resize() -> void:
	var view := fixture()
	view.agent_links.editing = true
	view.agent_links.tools.view = view
	view.agent_links.tools.overlay = view.agent_links
	view.agent_links.ports = {"t1": {}, "t2": {}}
	var pane: Control = view.panes.t1
	pane.scale = Vector2.ONE * 1.2
	view.panes.t2.position.x = 650
	for direction in [Vector2.LEFT, Vector2.RIGHT, Vector2.UP, Vector2.DOWN, Vector2(-1,-1), Vector2(1,-1), Vector2(-1,1), Vector2.ONE]:
		var edge: Vector2 = pane.size * (Vector2.ONE + direction) * .5
		var at: Vector2 = pane.get_transform() * (edge + direction * 8.0)
		expect(view.resize_window_at(at) == "t1", "The visible glow accepts mouse drags on all sides and corners")
		expect(pane._edge_at(pane.get_transform().affine_inverse() * at) == direction, "Cursor and drag use the matching resize direction")
		expect(view.resize_window_at(pane.get_transform() * (edge + direction * 12.0)).is_empty(), "Canvas beyond the glow stays free")
	view.host.pane_focus = "t2"
	expect(view.resize_window_at(Vector2(94, 250)).is_empty(), "Losing focus removes the exterior mouse target")
	view.host.pane_focus = "t1"
	view.panes.t2.position = Vector2(10, 120)
	expect(view.resize_window_at(Vector2(94, 250)).is_empty(), "Neighbor content keeps clicks under another pane's glow")
	view.agent_links.editing = false
	expect(view.resize_window_at(Vector2(586, 250)).is_empty(), "A hidden outline has no exterior grip")

func test_touch_tile_dividers_are_screen_sized_without_detaching_tiles() -> void:
	var view := fixture()
	var tree: Dictionary = view.host.workspace_layout.tab(1).tree
	tree.tiling = true
	tree.tiles = {"axis": "h", "children": [{"pane": "t1"}, {"pane": "t2"}]}
	var divider: Dictionary = Layout.tile_dividers(tree.tiles, view.content_rect(), [], 8.0)[0]
	for zoom in [.25, .5, 1.0, 2.0]:
		view.projection = Vector2.ONE * zoom
		var middle: Vector2 = divider.rect.get_center()
		for side in [-1, 1]:
			expect(view.dividers_at(middle + Vector2(side * 20.0 / zoom, 0), true).size() == 1, "Both sides of a tiled divider have a finger-sized target at every zoom")
			expect(view.dividers_at(middle + Vector2(side * 24.0 / zoom, 0), true).is_empty(), "Divider targets remain bounded and do not grow with zoom")
		expect(view.panes["t1"]._edge_at(Vector2(-10, 100), true) == Vector2.ZERO, "Tiled panes cannot be resized as floating windows")
	view.projection = Vector2.ONE
	expect(view.dividers_at(divider.rect.get_center() + Vector2(20, 0)).is_empty(), "Mouse divider hitboxes remain unchanged")

class StubHeader extends "res://scenes/PaneHeader.gd":
	var area := Rect2()
	func covers(sheet_point: Vector2) -> bool: return area.has_point(sheet_point)

func test_the_header_wins_over_a_tiling_divider() -> void:
	var view := fixture()
	view.host.workspace_layout.tab(1).tree.tiling = true
	view.refresh()
	for key in ["t1", "t2"]:
		view.panes[key].position = view.pane_rects[key].position
		view.panes[key].size = view.pane_rects[key].size
	var divider: Dictionary = Layout.tile_dividers(view.host.workspace_layout.tab(1).tree.tiles, view.content_rect(), [], 8.0)[0]
	# Inside the divider's 12-unit mouse grip, over the next tile's header.
	var point: Vector2 = Vector2(divider.rect.end.x + 6, view.pane_rects["t2"].position.y + 4) if divider.axis == "h" \
		else Vector2(view.pane_rects["t2"].position.x + 40, divider.rect.end.y + 6)
	expect(view.window_at(point) == "t2", "The point is on the neighboring tile")
	expect(not view.dividers_at(point).is_empty(), "Without a button there, the divider grip resizes")
	var header := StubHeader.new()
	header.area = Rect2(point - Vector2(2, 2), Vector2(4, 4))
	view.panes["t2"].header = header
	expect(view.dividers_at(point).is_empty(), "The title and buttons under the grip get the click and drag")
	header.free()
