extends RefCounted

## `tiling.view` and `tiling.focus` change this window's view only, so the
## window answers them. The server owns the shared layout commands.
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")
const DIRECTIONS := ["left", "right", "up", "down"]


static func error(code: String, message: String) -> Dictionary:
	return { "error": { "code": code, "message": message } }


static func neighbor(rects: Dictionary, key: String, direction: String) -> String:
	if not direction in DIRECTIONS: return ""
	return preload("res://scenes/PaneNeighbors.gd").find(rects, key, direction)


static func dispatch(
	host: Node,
	terminal_id: int,
	method: String,
	params: Dictionary,
) -> Dictionary:
	if host.workspace_view == null:
		return error("unsupported_layout", "This world has not opted into TerminalSpace")
	var id: int = host.workspace_layout.containing(PaneAddress.key(terminal_id))
	var group: Dictionary = host.workspace_layout.tab(id)
	if group.is_empty():
		return error("no_tab", "The calling terminal has no tab")
	if host.workspace_layout.active != id:
		return error("inactive_tab", "Select the calling tab first")
	var view: Control = host.workspace_view
	if method == "tiling.view":
		var mode = params.get("mode", "")
		if not mode in ["main", "overview"]:
			return error("invalid_params", "Expected main or overview")
		if mode == "main":
			view.show_main(false, false, true)
		else:
			view.show_overview()
	elif method == "tiling.focus":
		var direction = params.get("direction", "")
		if not direction is String or not direction in DIRECTIONS:
			return error("invalid_params", "Expected left, right, up or down")
		var tree: Dictionary = group.tree
		if not tree.get("tiling", false):
			return error("not_tiled", "Use tiling layout tiles first")
		var rects := { }
		Layout.tile_rectangles(tree.get("tiles", { }), view.content_rect(), rects)
		var target := neighbor(rects, group.focused, direction)
		if target.is_empty():
			return error("no_neighbor", "No tiled pane in that direction")
		host.focus_pane(target)
	else:
		return error("unknown_method", "Unknown tiling command")
	return { "result": { "tab": id, "focused": host.pane_focus, "view": "overview" if view.is_overview() else "main" } }
