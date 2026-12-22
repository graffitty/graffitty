extends "res://tests/unit/test_case.gd"
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const Pane := preload("res://scenes/WorkspacePane.gd")
const ServerWorkspace := preload("res://scenes/session/ServerWorkspace.gd")

class Backend extends RefCounted:
	var edits: Array[Dictionary] = []
	func commit_workspace(host: Node) -> void:
		edits.append(ServerWorkspace.encode_tab(host.workspace_layout.tab(1)))

class App extends RefCounted:
	var drag := {}

class View extends "res://scenes/WorkspaceView.gd":
	func content_rect() -> Rect2: return Rect2(40, 80, 1200, 720)
	func refresh() -> void:
		pane_rects.clear()
		Layout.arrange(host.workspace_layout.tab(1).tree, content_rect(), pane_rects)

class Host extends Node:
	signal ui_changed
	var workspace_layout := Layout.new()
	var workspace_view := View.new()
	var session_backend := Backend.new()
	var application := App.new()
	var prefix_commands := preload("res://scenes/WorkspacePrefix.gd").new()
	var pane_focus := "t1"
	var layout_transaction := false
	var close_hint := "Ctrl+Shift+W"
	func is_terminal_pane(_key: String) -> bool: return true
	func shortcut_text(action: String) -> String:
		return close_hint if action == "ClosePane" else prefix_commands.shortcut_label(action)
	func _init() -> void:
		workspace_view.host = self
		add_child(workspace_view)
		prefix_commands.host = self
		prefix_commands.settings = preload("res://graffitty/config.gd").PrefixSettings.new()

func fixture(tiling := true) -> Host:
	var host := Host.new()
	host.workspace_layout.add(1, {
		"tiling": tiling, "tiling_gap": 8.0,
		"windows": [
			{"pane": "t1", "rect": Rect2(100, 120, 400, 300)},
			{"pane": "t2", "rect": Rect2(-500, 900, 320, 240)},
			{"pane": "t3", "rect": Rect2(600, 500, 320, 240)},
		],
		"tiles": {"axis": "h", "children": [
			{"pane": "t1", "weight": 3.0},
			{"axis": "v", "weight": 1.0, "children": [
				{"pane": "t2", "weight": 4.0}, {"pane": "t3", "weight": 1.0},
			]},
		]},
	})
	host.workspace_view.refresh()
	return host

func test_resize_to_fit_main_balances_and_commits_shared_layout() -> void:
	var host := fixture()
	var view := host.workspace_view
	view.overview = true
	view.navigation_center = Vector2(1500, 900)
	view.navigation_zoom = .4
	view.resize_to_fit_main()
	var rects := view.pane_rects
	expect(is_equal_approx(rects["t1"].size.x, rects["t2"].size.x), "Outer split is even")
	expect(is_equal_approx(rects["t2"].size.y, rects["t3"].size.y), "Nested split is even")
	expect(view.overview and view.navigation_center == Vector2(1500, 900) and view.navigation_zoom == .4, "Resizing does not change the camera")
	expect(host.pane_focus == "t1", "Focus stays on the original pane")
	expect(host.session_backend.edits.size() == 1, "Geometry is committed through the shared workspace backend")
	var committed := host.session_backend.edits[0]
	expect(committed.enabled and not committed.tiles.children[0].has("weight"), "Committed tiles retain mode and lose custom weights")
	host.free()

func test_resize_to_fit_main_menu_targets_clicked_free_pane_without_rejoining() -> void:
	for mode in ["floating", "stashed", "graph_floating"]:
		var host := fixture(mode != "floating")
		var tree: Dictionary = host.workspace_layout.tab(1).tree
		var selected := Layout.find(tree, "t2")
		if mode != "floating": selected[mode] = true
		var before := tree.duplicate(true)
		var pane := Pane.new()
		pane.host = host
		pane.key = "t2"
		pane._title_menu_action(7)
		var expected: Rect2 = before.windows[1].rect
		expected.size = Layout.tiling_area(tree, host.workspace_view.content_rect()).size
		expect(selected.rect == expected, "Menu resizes the clicked pane in place: " + mode)
		expect(tree.tiling == before.tiling and selected.get(mode) == before.windows[1].get(mode), "Mode and membership are preserved: " + mode)
		expect(Layout.find(tree, "t1").rect == before.windows[0].rect, "Unselected pane keeps its size")
		expect(host.pane_focus == "t1", "Menu dispatch targets its pane, not the current focus")
		expect(host.session_backend.edits.size() == 1, "Free pane geometry is shared too")
		pane.free()
		host.free()

func _matches_row(menu: PopupMenu, id: int, label: String, hint: String) -> bool:
	var index := menu.get_item_index(id)
	var data: Variant = menu.get_item_metadata(index)
	var actual: String = data.get("hint", "") if data is Dictionary else ""
	return menu.get_item_text(index) == label and actual == hint


func test_resize_to_fit_main_menu_hint_follows_prefix_rebinding() -> void:
	var host := fixture()
	var pane := Pane.new()
	pane.host = host
	pane.title_menu.add_item("Resize pane to fit Main View", 7)
	pane.title_menu.add_item("Close pane", 0)
	pane._update_title_menu_hints()
	expect(_matches_row(pane.title_menu, 0, "Close pane", "Ctrl+Shift+W"), "Close shows Android client binding, not Meta W")
	host.close_hint = "Ctrl+Q"
	pane._update_title_menu_hints()
	expect(_matches_row(pane.title_menu, 0, "Close pane", "Ctrl+Q"), "Close hint follows custom bindings")
	host.close_hint = ""
	pane._update_title_menu_hints()
	expect(_matches_row(pane.title_menu, 0, "Close pane", ""), "Unbound Close has no misleading shortcut")
	var hint: String = host.prefix_commands.shortcut_label("ResizePaneToFitMainView")
	expect(_matches_row(pane.title_menu, 7, "Resize pane to fit Main View", hint), "Menu shows the default prefix sequence")
	pane.header.tiled = true
	pane._update_title_menu_hints()
	expect(_matches_row(pane.title_menu, 7, "Balance tile sizes", hint), "Tiled menus name the balance operation")
	pane.header.tiled = false
	host.prefix_commands.settings.key = KEY_B | KEY_MASK_CTRL
	host.prefix_commands.settings.bindings = {KEY_Q: "ResizePaneToFitMainView"}
	pane._update_title_menu_hints()
	hint = host.prefix_commands.shortcut_label("ResizePaneToFitMainView")
	expect(_matches_row(pane.title_menu, 7, "Resize pane to fit Main View", hint), "Menu reflects remapped prefix and action")
	host.prefix_commands.settings.key = KEY_NONE
	pane._update_title_menu_hints()
	expect(_matches_row(pane.title_menu, 7, "Resize pane to fit Main View", ""), "Disabled prefix has no misleading hint")
	pane.free()
	host.free()

func test_resize_to_fit_main_ignores_missing_hidden_and_busy_panes() -> void:
	var host := fixture()
	var view := host.workspace_view
	view.resize_to_fit_main("t99")
	Layout.find(host.workspace_layout.tab(1).tree, "t2").shown = false
	view.resize_to_fit_main("t2")
	view.moving = "t1"
	view.resize_to_fit_main()
	view.moving = ""
	view.tile_resize = {"tab": 1}
	view.resize_to_fit_main()
	view.tile_resize = {}
	host.application.drag = {"pane": "t1"}
	view.resize_to_fit_main()
	host.application.drag = {}
	host.layout_transaction = true
	view.resize_to_fit_main()
	expect(host.session_backend.edits.is_empty(), "No edits interrupt a gesture, transaction, or invalid target")
	host.free()


func test_expanded_tile_keeps_covered_status_readable_and_inert() -> void:
	var host := fixture()
	var view := host.workspace_view
	view._main_tiles.assign(["t1", "t2"])
	view._expansion_key = "t1"
	view._expansion_blur = 1.0
	var strip := Control.new()
	view.canvas_root.add_child(strip)
	view.status_strips["t2"] = strip
	view._update_strip_depth("t2")
	expect(strip.visible and strip.get_parent() is CanvasGroup, "Covered status stays on the sheet with its own blur")
	# The strip holds no Expand, so it stays inert. The covered pane's own header
	# keeps only Expand live: tests/pane_header_covered_input_smoke.gd routes real
	# taps through it, and checks the body, empty header and Close stay blocked.
	expect(strip.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_DISABLED, "The covered strip cannot take input")
	view._expansion_blur = 0.0
	view._update_strip_depth("t2")
	expect(strip.get_parent() == view.canvas_root, "Restoring the layout removes the filter")
	host.free()


# Expand moved from t1 to the covered t2: t1 frosts and t2 clears on the shared
# edge progress. Each matches a plain Expand or restore at the same coverage.
func test_moved_expand_keeps_depth_continuous_for_both_sheets() -> void:
	var host := fixture()
	var view := host.workspace_view
	var core := Layout._core()
	view._main_tiles.assign(["t1", "t2", "t3"])
	view._expanded_tile = "t2"
	view._expansion_key = "t2"
	view._expansion_previous = "t1"
	view._swap_depths = {"t1": 0.0, "t2": 1.0}
	view._expansion_blur = 1.0
	view._expansion_started_usec = 1
	view._expansion_fraction = 0.0
	expect(view._background_depth("t1") == 0.0 and view._background_depth("t2") == 1.0 and view._background_depth("t3") == 1.0,
		"The first frame keeps every tile's depth")
	expect(view.animating_expansion("t1") and view.animating_expansion("t2") and not view.animating_expansion("t3") and not view.animating_expansion(""),
		"Both sheets hold their grids while they move")
	var strip := Control.new()
	view.canvas_root.add_child(strip)
	view.status_strips["t2"] = strip
	view._update_strip_depth("t2")
	expect(strip.get_parent() is CanvasGroup and strip.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED,
		"The new sheet's status keeps its filter on the first frame and takes input")
	var frosting := 0.0
	var clearing := 1.0
	var steady := true
	for step in range(1, 21):
		var progress := step / 20.0
		view._expansion_fraction = progress
		var frosted: float = view._background_depth("t1")
		var cleared: float = view._background_depth("t2")
		steady = steady and frosted > frosting and cleared < clearing
		steady = steady and is_equal_approx(frosted, core.expansion_fade(progress, 0.0, true))
		steady = steady and is_equal_approx(cleared, core.expansion_fade(progress, 1.0, false))
		steady = steady and view._background_depth("t3") == 1.0
		frosting = frosted
		clearing = cleared
	expect(steady, "Depth follows coverage in both directions and never jumps")
	expect(frosting == 1.0 and clearing == 0.0, "The last frame lands at the resting depths")
	view._expansion_started_usec = -1
	view._expansion_previous = ""
	view._swap_depths = {}
	expect(view._background_depth("t1") == 1.0 and view._background_depth("t2") == 0.0, "Landing keeps the same depths")
	host.free()


func test_balance_command_uses_main_tiles_even_with_floating_focus() -> void:
	var host := fixture()
	var view := host.workspace_view
	view._main_tiles.assign(["t1", "t2", "t3"])
	host.pane_focus = "outside"
	view.balance_tile_sizes()
	expect(is_equal_approx(view.pane_rects.t1.size.x, view.pane_rects.t2.size.x), "Balance targets the tiled split")
	expect(host.pane_focus == "outside", "Balancing preserves focus")
	host.free()
