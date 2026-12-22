extends "res://tests/session_effects_smoke.gd"
## Terminal text survives repeated session-switch interruptions and a pane
## drag right after them. Each session paints a coloured block; the window's
## pixels must keep showing the destination's block, never a frozen or blank
## pane.

const Layout := preload("res://scenes/WorkspaceLayout.gd")
const COLORS := {"alpha": "255;0;255", "beta": "0;255;255"}
const RECT := Rect2(140, 140, 640, 400)
## Frames between switch requests: before the topology arrives, mid-flight
## and near the landing.
const GAPS := [1, 3, 8, 20, 2]
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var reference := {}


func settled(host: Node) -> bool:
	var world: Node = host.world
	return not host.session_switch_in_progress and world.tab_fx_t < 0.0 and not world.tab_fx_preparing


func showing(host: Node, name: String) -> bool:
	var terminal: Node = host.active_terminal()
	return settled(host) and terminal != null and ("MARK_" + name) in str(terminal.get_text(false).get("text", ""))


## Sampled pixels of `name`'s block in the presented window.
func marked(name: String, label := "") -> int:
	await RenderingServer.frame_post_draw
	var image := root.get_texture().get_image()
	if not label.is_empty() and not evidence.is_empty():
		image.save_png(evidence.path_join(label + ".png"))
	var magenta := name == "alpha"
	var count := 0
	for y in range(0, image.get_height(), 4):
		for x in range(0, image.get_width(), 4):
			var p := image.get_pixel(x, y)
			if p.b > .63 and ((p.r > .63 and p.g < .4) if magenta else (p.g > .63 and p.r < .4)): count += 1
	return count


## Float the session's pane at RECT and paint its block after the resize.
func prepare(host: Node, name: String) -> void:
	await client.connection.request_action("session_switch", {"name": name})
	if not await until(func(): return settled(host) and host.active_terminal() != null):
		check(false, "Prepare " + name)
		return
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	group.tree["tiling"] = false
	group.tree["physics"] = false
	var pane: Dictionary = Layout.find(group.tree, host.pane_focus)
	pane["rect"] = RECT
	pane["stashed"] = false
	host.workspace_view.refresh()
	host.session_backend.commit_workspace(host)
	await create_timer(.7).timeout
	client.connection.send_input(host.active_session_id, ("PS1=''; printf '\\033[2J\\033[H\\033[?25l\\033[48;2;%sm\\033[4;6H                    \\033[5;6H                    \\033[6;6H                    \\033[7;6H                    \\033[0m\\033[12;1HMARK_%s'\r" % [COLORS[name], name]).to_utf8_buffer())
	check(await until(showing.bind(host, name)), "Paint marker in " + name)
	await create_timer(.4).timeout
	reference[name] = await marked(name, "reference-" + name)
	check(reference[name] > 40, "%s block is visible before switching (%d samples)" % [name, reference[name]])


## Request switches without waiting for each to land.
func interrupt(host: Node, label: String, last: String) -> void:
	var names := ["beta", "alpha"] if last == "beta" else ["alpha", "beta"]
	for index in GAPS.size():
		client.connection.request_action("session_switch", {"name": names[index % 2]})
		for frame in GAPS[index]: await process_frame
	await client.connection.request_action("session_switch", {"name": last})
	check(await until(showing.bind(host, last), 20.0), label + " lands on " + last)
	await create_timer(1.0).timeout
	var world: Node = host.world
	check(world.session_transition_capture.is_empty(), label + " releases every departure capture")
	var seen := await marked(last, label + "-landed")
	check(seen >= reference[last] * .6, "%s shows %s's terminal text after interruptions (%d of %d)" % [label, last, seen, reference[last]])


## The destination is bound but its flight is still on screen.
func in_flight(host: Node, name: String) -> bool:
	var terminal: Node = host.active_terminal()
	return not settled(host) and terminal != null and ("MARK_" + name) in str(terminal.get_text(false).get("text", ""))


## Interrupt, then drag the destination pane while its arrival still flies
## and drop it before the landing. The landed pane shows its text where it
## was dropped, and no departure capture is left holding the ink.
func drag_in_flight(host: Node, label: String, last: String) -> void:
	var first := "alpha" if last == "beta" else "beta"
	client.connection.request_action("session_switch", {"name": first})
	for frame in 3: await process_frame
	client.connection.request_action("session_switch", {"name": last})
	var caught := false
	for frame in 600:
		await process_frame
		if in_flight(host, last):
			caught = true
			break
		if showing(host, last): break
	check(caught, label + " binds " + last + " before its flight lands")
	if not caught: return
	var view: Control = host.workspace_view
	var key: String = host.pane_focus
	var pane: Control = view.panes[key]
	var start: Rect2 = view.pane_rects[key]
	view.anchor_physics_pane(key)
	view.moving = key
	pane._dragging = true
	for step in 6:
		view.set_window_rect(key, host.workspace_layout.clamp_window_position(Rect2(start.position + Vector2(step * 4, step * 2), start.size)))
		await process_frame
	view.finish_window_move(key)
	pane._dragging = false
	check(await until(showing.bind(host, last), 20.0), label + " lands after a mid-flight drag")
	await create_timer(1.0).timeout
	check(host.world.session_transition_capture.is_empty(), label + " releases the capture after a mid-flight drag")
	var landed := await marked(last, label + "-flight-dropped")
	check(landed >= reference[last] * .85, "%s shows text where the mid-flight drag dropped it (%d of %d)" % [label, landed, reference[last]])
	view.set_window_rect(key, RECT)
	host.session_backend.commit_workspace(host)
	await create_timer(.5).timeout


## Move the pane through the canvas as a local drag does, then drop it.
## Main View is zoomed in: small canvas steps keep the block on screen.
func drag(host: Node, label: String, name: String) -> void:
	var view: Control = host.workspace_view
	var key: String = host.pane_focus
	var pane: Control = view.panes[key]
	var start: Rect2 = view.pane_rects[key]
	view.anchor_physics_pane(key)
	view.moving = key
	pane._dragging = true
	var lowest := 1 << 30
	for step in 10:
		var rect := Rect2(start.position + Vector2(step * 4, step * 2), start.size)
		view.set_window_rect(key, host.workspace_layout.clamp_window_position(rect))
		await process_frame
		lowest = mini(lowest, await marked(name, "%s-drag-%d" % [label, step] if step % 3 == 0 else ""))
	view.finish_window_move(key)
	pane._dragging = false
	await create_timer(.8).timeout
	var dropped := await marked(name, label + "-dropped")
	check(lowest >= reference[name] * .85, "%s keeps terminal text while dragging (lowest %d of %d)" % [label, lowest, reference[name]])
	check(dropped >= reference[name] * .85, "%s keeps terminal text after the drop (%d of %d)" % [label, dropped, reference[name]])
	# Restore the floating rectangle for the next run.
	view.set_window_rect(key, RECT)
	host.session_backend.commit_workspace(host)
	await create_timer(.5).timeout


func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1":
		printerr("Requires an isolated session-effects fixture")
		quit(2)
		return
	root.size = Vector2i(1200, 800)
	client = preload("res://scenes/SharedWorkspace.gd").new()
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session", "--plugin=flat-3d"])
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "Fixture attaches")
		quit(1)
		return
	var host: Node = client.host
	for path in ["flat-3d", "flat-2d"]:
		check(host.switch_world(path), "Open " + path)
		await create_timer(.5).timeout
		host.set_session_transition_effect("none")
		for name in ["beta", "alpha"]: await prepare(host, name)
		for effect in ["fly_away_and_in", "fly_away"]:
			host.set_session_transition_effect(effect)
			for last in ["beta", "alpha"]:
				var label := "%s-%s-%s" % [path, effect, last]
				await interrupt(host, label, last)
				await drag(host, label, last)
				await drag_in_flight(host, label, last)
	client.queue_free()
	await process_frame
	print("SESSION_INTERRUPT_DRAG_PASS" if failures.is_empty() else "SESSION_INTERRUPT_DRAG_FAIL: " + str(failures))
	quit(0 if failures.is_empty() else 1)
