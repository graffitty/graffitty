extends "res://tests/unit/test_case.gd"

class Host extends "res://scenes/TerminalHost.gd":
	func session_has_running_process(_id: int) -> bool:
		return true


func test_filetree_close_does_not_warn_about_detached_viewer() -> void:
	for kind in ["tree", "editor", "terminal"]:
		var host := Host.new()
		var term := Node.new()
		term.set_meta("is_filetree", kind == "tree")
		term.set_meta("filetree_owner", -1 if kind == "terminal" else 7)
		host.sessions[1] = {"term": term}
		host._tab_definitions.append({"id": 1})
		host.workspaces[1] = {"chromiums": [] if kind == "editor" else [2]}
		host.request_close_terminal(1)
		var dialog: ConfirmationDialog = host.close_dialog
		var expected := "Close Filetree?" if kind == "tree" else "Close terminal pane?"
		expect(dialog.title == expected, kind + " identifies the correct target")
		var browser := host.tr("Close this terminal pane and its attached chromiums? Running processes and unsaved chromium state will be lost.")
		expect((dialog.dialog_text == browser) == (kind == "terminal"), kind + " warns only about browsers that close")
		term.free()
		host.free()
