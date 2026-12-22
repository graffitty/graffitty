extends "res://tests/mods_fixture.gd"

const PaneAddress := preload("res://scenes/PaneAddress.gd")
## A finger on a panel list scrolls it; a tap without movement activates the row.
## Touch goes through the viewport, as the sidebar docking does.

func touch(point: Vector2, down: bool) -> void:
	var event := InputEventScreenTouch.new()
	event.index = 0
	event.position = point
	event.pressed = down
	root.push_input(event, true)

func drag(from: Vector2, to: Vector2, steps := 6) -> void:
	touch(from, true)
	await process_frame
	for i in range(1, steps + 1):
		var motion := InputEventScreenDrag.new()
		motion.index = 0
		motion.position = from.lerp(to, float(i) / steps)
		motion.relative = (to - from) / steps
		root.push_input(motion, true)
		await process_frame
	touch(to, false)
	await settle()

func run() -> void:
	var sidecar := "--sidecar" in OS.get_cmdline_user_args()
	setup(not sidecar)
	Input.emulate_mouse_from_touch = not sidecar
	var rows := []
	# Long enough that a flick glides mid-list rather than into its end.
	for i in 120: rows.append({"id": "test-%d" % i, "key": PaneAddress.key(i), "title": "Agent %d" % i, "provider": "pi", "status": "idle", "section": "Idle", "at": 0, "focused": false, "pinned": false, "remote": "", "session": ""})
	app.agents.rows = rows
	app.agents.changed.emit()
	var dialog: Window = PanelWindow.open(host, "agents")
	await settle()
	if sidecar:
		space.commit(dialog._desktop, space.plan(dialog._desktop, Vector2(1, 100)))
	else:
		dialog.size = Vector2i(280, 300)
	await settle()
	check(dialog.load_error.is_empty(), "Agents mod loads in the panel")
	var view: Control = dialog.view
	var list: Rect2 = view.hit_rect("ag-list")
	check(list.size.y > 0 and view.scroll_offset("ag-list") == 0, "List starts at the top")
	var origin: Vector2 = view.get_global_transform_with_canvas() * list.get_center()
	var window_origin := Vector2.ZERO if sidecar else Vector2(dialog.position)
	await drag(window_origin + origin, window_origin + origin - Vector2(0, 120))
	check(view.scroll_offset("ag-list") > 0, "Dragging a finger across rows scrolls the list")
	check(view.scroll_offset("ag-list") > 125, "A flick keeps gliding past where the finger lifted")
	# A touch on a gliding list brakes it; it is not a tap on the row beneath.
	touch(window_origin + origin, true)
	await process_frame
	touch(window_origin + origin, false)
	pump()
	await settle()
	var rested: float = view.scroll_offset("ag-list")
	await settle()
	check(view.scroll_offset("ag-list") == rested, "The list rests once the glide ends")
	check(app.agents.focused.is_empty(), "A scroll is not a tap: no row was focused")
	var sparse_start := window_origin + origin
	touch(sparse_start, true)
	for distance in [25, 50]:
		OS.delay_msec(50)
		var motion := InputEventScreenDrag.new()
		motion.position = sparse_start - Vector2(0, distance)
		motion.relative = Vector2(0, -25)
		root.push_input(motion, true)
	touch(sparse_start - Vector2(0, 50), false)
	view.render_now()
	var sparse_lift: float = view.scroll_offset("ag-list")
	var deadline := Time.get_ticks_msec() + 500
	while view.scroll_offset("ag-list") <= sparse_lift + 5 and Time.get_ticks_msec() < deadline:
		await process_frame
	check(view.scroll_offset("ag-list") > sparse_lift + 5, "Moves arriving 50 ms apart still launch a mid-list flick")
	touch(sparse_start, true)
	touch(sparse_start, false)
	await settle()
	# The first row fully inside the list after the glide.
	var tapped := ""
	var row := Rect2()
	for i in 120:
		var candidate: Rect2 = view.hit_rect("ag-test-%d" % i)
		if candidate.size.y > 0 and list.encloses(candidate):
			tapped = "test-%d" % i
			row = candidate
			break
	if check(not tapped.is_empty(), "A row is on screen after scrolling"):
		var at: Vector2 = window_origin + (view.get_global_transform_with_canvas() * row.get_center())
		touch(at, true)
		await process_frame
		touch(at, false)
		pump()
		await settle()
		check(app.agents.focused == tapped, "A tap without movement focuses the row once")
	var before: float = view.scroll_offset("ag-list")
	await drag(window_origin + origin, window_origin + origin + Vector2(0, 400))
	check(view.scroll_offset("ag-list") == 0 and before > 0, "Dragging back down returns to the top without overshooting")
	# Let the previous pull at the top edge spring back before measuring a new flick.
	await create_timer(0.75).timeout
	# A slow frame after touchdown leaves only one move beyond the drag
	# threshold. The earlier small move still supplies a velocity sample.
	var start := window_origin + origin
	touch(start, true)
	OS.delay_msec(50)
	for distance in [6, 70]:
		var motion := InputEventScreenDrag.new()
		motion.position = start - Vector2(0, distance)
		motion.relative = Vector2(0, -6 if distance == 6 else -64)
		root.push_input(motion, true)
		OS.delay_msec(12)
	touch(start - Vector2(0, 70), false)
	view.render_now()
	var lifted: float = view.scroll_offset("ag-list")
	app.agents.rows[0].status = "working"
	app.agents.changed.emit()
	deadline = Time.get_ticks_msec() + 500
	while view.scroll_offset("ag-list") <= lifted + 5 and Time.get_ticks_msec() < deadline:
		await process_frame
	check(view.scroll_offset("ag-list") > lifted + 5, "A short flick keeps gliding through an agent status refresh")
	if sidecar:
		var panel: Control = dialog._desktop
		var edge := panel.get_global_rect()
		var at_edge := Vector2(edge.end.x, edge.get_center().y)
		await drag(at_edge, at_edge + Vector2(60, 0))
		check(panel.size.x > edge.size.x, "A finger resizes a docked desktop panel")
	dialog.queue_free()
	await settle()
	finish("LIST_TOUCH_SCROLL")
