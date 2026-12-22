extends "res://tests/unit/test_case.gd"
## Another client releasing a tab's area changes only its size owner. That
## owner decides the laid-out area and the 3D page (WorkspaceView
## sheet_page_region), so the topology must lay the workspace out again; the
## sheet otherwise kept the old owner's page until the next Cmd+B refit it.
const Client := preload("res://scenes/remote/RemoteClient.gd")


func _state(owner: String) -> Dictionary:
	return {"workspace_state": {"revision": 4, "tabs": {"1": {"area": [0, 34, 480, 860]}}},
		"tabs": [{"id": 1, "title": "alpha", "size_owner": owner}],
		"panes": [{"id": 7, "tab": 1, "title": "zsh"}], "chromiums": []}


func test_a_size_owner_change_lays_the_workspace_out() -> void:
	for change in [["other", "none"], ["other", "self"], ["none", "other"]]:
		expect(Client.workspace_layout_signature(_state(change[0])) != Client.workspace_layout_signature(_state(change[1])),
				"The owner %s -> %s is a geometry change" % change)


func test_titles_still_do_not_lay_it_out() -> void:
	var before := _state("other")
	var after := _state("other")
	after.tabs[0].title = "beta"
	after.panes[0].title = "vim"
	after.workspace_state.revision = 5
	expect(Client.workspace_layout_signature(before) == Client.workspace_layout_signature(after),
			"Titles and revisions under the same owner reinstall nothing")
