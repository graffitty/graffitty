extends "res://tests/unit/test_case.gd"
## A tile landing from a dock slide sorts its body at its rest size, however
## close its last slide frame came (WorkspacePane.settle_layout()).
##
## Containers sort only inside the tree, and tests/run.gd runs before its
## root enters it: tests/pane_settle_layout_smoke.gd runs the check_ case.

const Pane := preload("res://scenes/WorkspacePane.gd")

## The pane's column as WorkspacePane._ready() builds it, without a host.
class ColumnPane extends Pane:
	func _ready() -> void:
		set_process(false)
		set_process_input(false)
		var column := VBoxContainer.new()
		column.add_theme_constant_override('separation', 0)
		add_child(column)
		column.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		header_row.custom_minimum_size.y = 30
		column.add_child(header_row)
		body.size_flags_vertical = Control.SIZE_EXPAND_FILL
		column.add_child(body)


func test_a_pane_without_its_column_settles_to_nothing() -> void:
	var pane := Pane.new()
	pane.size = Vector2(784, 474)
	pane.settle_layout()
	expect(pane.body.get_parent() == null, "an unready pane has no column")
	expect(pane.body.size == Vector2.ZERO, "settling it leaves the body alone: %s" % pane.body.size)
	pane.header.free()
	pane.free()


## Needs `root` inside the tree: tests/pane_settle_layout_smoke.gd.
func check_a_tile_landing_within_the_resize_tolerance_sorts_its_body_at_rest(root: Node) -> void:
	var pane := ColumnPane.new()
	root.add_child(pane)
	var column := pane.body.get_parent() as Container
	if column == null:
		expect(false, "the pane's column is built in the tree")
		pane.header.free()
		pane.free()
		return
	# The last slide frame, then the rest 0.004 px past it.
	pane.size = Vector2(783.996, 473.996)
	column.notification(Container.NOTIFICATION_SORT_CHILDREN)
	expect(pane.body.size == Vector2(783, 443), "a slide frame sorts in whole pixels: %s" % pane.body.size)
	pane.size = Vector2(784, 474)
	expect(
		pane.body.size == Vector2(783, 443),
		"precondition: Godot neither re-anchors nor re-sorts within its tolerance: %s" % pane.body.size
	)
	pane.settle_layout()
	expect(column.size == pane.size, "the column takes the rest size: %s" % column.size)
	expect(pane.body.size == Vector2(784, 444), "the body fills the landed tile: %s" % pane.body.size)
	# A second settle at rest changes nothing.
	pane.settle_layout()
	expect(pane.body.size == Vector2(784, 444), "settling again keeps the body: %s" % pane.body.size)
	pane.header.free()
	pane.free()
