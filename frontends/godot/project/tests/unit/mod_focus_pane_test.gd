extends "res://tests/unit/test_case.gd"

class Agents extends Node:
	var focused: Array = []
	func focus_key(host_id: int, key: String) -> void: focused.append([host_id, key])

class Application extends Node:
	var agents := Agents.new()
	var hosts: Array = []


## Agents panel sub-rows and the resource monitor click with FocusPane. It must
## pan like prefix navigation, not only move keyboard focus to an offscreen pane.
func test_focus_pane_reveals_through_agent_selection() -> void:
	var app := Application.new()
	var service := preload("res://scenes/mods/ModService.gd").new()
	service.application = app
	service.run(null, "FocusPane", {"host": 42, "key": "t7"})
	expect(app.agents.focused == [[42, "t7"]], "FocusPane uses the same reveal as agent selection: %s" % [app.agents.focused])
	service.free()
	app.agents.free()
	app.free()


class PaneHost extends Node:
	var workspace_layout := preload("res://scenes/WorkspaceLayout.gd").new()
	var pane_focus := "c2"
	func pane_title(key: String) -> String: return "Pane " + key
	func is_chromium_pane(key: String) -> bool: return key.begins_with("c")


## Public pane addresses are `tN` (terminal) and `cN` (Chromium), across tabs.
func test_mod_pane_inventory_identifies_public_pane_kinds() -> void:
	var host := PaneHost.new()
	host.workspace_layout.tabs.append({"tree": {"windows": [{"pane": "t1"}, {"pane": "c2"}]}})
	host.workspace_layout.tabs.append({"tree": {"windows": [{"pane": "t3"}]}})
	var service := preload("res://scenes/mods/ModService.gd").new()
	var panes: Array = service._panes(host)
	var rows := panes.map(func(p): return [p.key, p.kind, p.title, p.focused])
	expect(rows == [
		["t1", "terminal", "Pane t1", false],
		["c2", "chromium", "Pane c2", true],
		["t3", "terminal", "Pane t3", false],
	], "Mods receive each public pane kind, title and focus: %s" % [rows])
	service.free()
	host.free()
