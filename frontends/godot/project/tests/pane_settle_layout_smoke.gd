extends SceneTree
## A landing tile's body sorts at its rest size (WorkspacePane.settle_layout()).
## Runs the unit case inside the tree, where containers sort.
var errors := preload("res://tests/run.gd").ErrorCapture.new()
func _initialize() -> void:
	OS.add_logger(errors)
	run.call_deferred()
func run() -> void:
	var original := Node.get_orphan_node_ids()
	var case := preload("res://tests/unit/pane_settle_layout_test.gd").new()
	case.check_a_tile_landing_within_the_resize_tolerance_sorts_its_body_at_rest(root)
	# The pane builds controls its stand-in column never adopts.
	for id in Node.get_orphan_node_ids():
		if id in original or not is_instance_id_valid(id): continue
		var node := instance_from_id(id) as Node
		if node != null and node.get_parent() == null: node.free()
	await process_frame
	case.failures.append_array(errors.take())
	for failure in case.failures: print("FAIL ", failure)
	print("PANE_SETTLE_LAYOUT failures=", case.failures.size())
	quit(0 if case.failures.is_empty() else 1)
