extends "res://tests/session_title_fade_smoke.gd"
## Rendered, private server (tests/godot/cross_window_drag_text_e2e.py): a pane
## with painted text moves between two windows on DIFFERENT sessions through
## TerminalApplication's live pane drag (begin_pane_drag, update_drag steps that
## present LivePaneDrag in the receiving window, finish_drag), first window 1 ->
## window 2, then back. After each drop the receiving window switches sessions
## away and back. The text must stay drawn at every step, and LivePaneDrag must
## hand the terminal back: no drag preview, drag visibility or live hold left.
## Reuses session_title_fade_smoke's paint and pixel helpers (t13's file, not
## edited). A step whose fixture is not valid is reported, never compared.
const DesktopView := preload("res://scenes/remote/DesktopPresentation.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")

var resting := 0
var colour := Color(0, 0, 0, 0)
var summary: Array = []


func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1":
		quit(2)
		return
	root.size = Vector2i(1200, 800)
	client = preload("res://scenes/SharedWorkspace.gd").new()
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session", "--plugin=flat-2d"])
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "Fixture attaches")
		quit(1)
		return
	await run_cross_window(client.host)
	FileAccess.open(evidence.path_join("cross-summary.json"), FileAccess.WRITE).store_string(JSON.stringify(summary, "  "))
	print("CROSS_WINDOW_DRAG_TEXT_%s" % ("PASS" if failures.is_empty() else "FAIL"))
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)


## `pane`'s body in `window`'s texture pixels (its own content scale).
func window_body(view: Control, pane: Control, image: Image, window: Window) -> Rect2i:
	var body: Rect2 = view.control_screen_rect(pane.body)
	body.position += view.get_global_rect().position
	var final := window.get_final_transform()
	return Rect2i(Rect2(final * body.position, body.size * final.get_scale())).intersection(Rect2i(Vector2i.ZERO, image.get_size()))


func window_pixels(view: Control, pane: Control, image: Image, window: Window) -> int:
	var area := window_body(view, pane, image, window)
	var count := 0
	for y in range(area.position.y, area.end.y, 2):
		for x in range(area.position.x, area.end.x, 2):
			if distance(image.get_pixel(x, y), colour) < .08: count += 1
	return count


## The next drawn frame of `window`, bounded (low-processor mode may draw none).
func window_image(window: Window) -> Image:
	var drawn := {"yes": false}
	var mark := func(): drawn.yes = true
	RenderingServer.frame_post_draw.connect(mark, CONNECT_ONE_SHOT)
	preload("res://scenes/RenderUpdates.gd").before_draw(_draw_requested)
	var deadline := Time.get_ticks_msec() + 2000
	while not drawn.yes and Time.get_ticks_msec() < deadline: await process_frame
	if not drawn.yes:
		RenderingServer.frame_post_draw.disconnect(mark)
		RenderingServer.force_draw(false)
	return window.get_texture().get_image()


## The moved pane in `host`, measured and checked.
func verify(label: String, host: Node, key: String, id: int) -> void:
	var view: Control = host.workspace_view
	var pane: Control = view.panes[key]
	var window: Window = host.get_window()
	var image := await window_image(window)
	image.save_png(evidence.path_join("cross-%s.png" % label))
	var shown := float(window_pixels(view, pane, image, window)) / resting
	var state := terminal_state(host, id)
	var record := {"label": label, "shown": shown, "in_drag_preview": pane.in_drag_preview, "state": str(state)}
	summary.append(record)
	print("CROSS %s: %s" % [label, record])
	check(shown > 0.3, "%s: the moved pane's text is drawn (%.2f of resting)" % [label, shown])
	check(not pane.in_drag_preview, "%s: no drag preview is left on the pane" % label)
	check(not state.drag_visible and state.live_users == 0, "%s: no drag visibility or live hold is left (%s)" % [label, state])
	check(state.vp_active and state.painted, "%s: the terminal renders (%s)" % [label, state])


## Drag `key` from `from` over `to` (different sessions) through the live pane
## drag, drop it there, verify, then switch `to` away and back and verify again.
func transfer(label: String, from: Node, to: Node, key: String, id: int) -> bool:
	var app: Node = from.application
	var view: Control = from.workspace_view
	var pane: Control = view.panes.get(key)
	if not check_valid(pane != null, label + ": the pane is shown in its source window"): return false
	var start: Vector2 = app.screen_point(from.get_window(), view.window_point(view.pane_rects[key].get_center()))
	var finish: Vector2 = app.screen_point(to.get_window(), to.workspace_view.get_global_rect().get_center())
	app.begin_pane_drag(from, pane, key)
	var presented := false
	for step in 24:
		app.update_drag(start.lerp(finish, float(step + 1) / 24.0))
		await window_image(to.get_window())
		presented = presented or (is_instance_valid(app.live_pane_drag) and app.live_pane_drag.receiver == to.workspace_view)
	print("CROSS %s: drop mode %s, LivePaneDrag presented in the receiver %s" % [label, app.drag.get("mode", -1), presented])
	check(presented, label + ": the drag presented LivePaneDrag in the receiving window")
	check(app.finish_drag(finish), label + ": finish_drag takes the drop")
	var landed := await until(func(): return to.workspace_layout.containing(key) >= 0 and to.sessions.has(id) and to.workspace_view.panes.has(key), 20.0)
	if not check_valid(landed, label + ": the pane lands in the receiving window (a different session)"): return false
	await until(func(): return settled(to), 10.0)
	await create_timer(1.0).timeout
	await verify(label + "-dropped", to, key, id)
	# The receiving window switches sessions away and back.
	var connection: Node = DesktopView.owner_of(to).connection
	var home := str(connection.workspace)
	var away := "beta" if home != "beta" else "alpha"
	await connection.request_action("session_switch", {"name": away})
	await until(func(): return settled(to), 15.0)
	await create_timer(.5).timeout
	await connection.request_action("session_switch", {"name": home})
	if not check_valid(await until(func(): return settled(to) and to.workspace_view.panes.has(key), 20.0), label + ": the receiver switches back to the pane's session"): return false
	await create_timer(1.0).timeout
	await verify(label + "-switched-back", to, key, id)
	return true


func run_cross_window(first: Node) -> void:
	var app: Node = first.application
	# Targets come from the scripted pointer: the OS lookup could pick another window.
	app.scripted_pointer = true
	# A window behind others counts as unfocused and is capped (inactive_max_fps).
	app.max_fps = 0
	app.inactive_max_fps = 0
	app.update_frame_limit()
	await client.connection.request_action("session_switch", {"name": "alpha"})
	if not check_valid(await until(func(): return settled(first) and first.active_terminal() != null), "Fixture settles on alpha"): return
	var view: Control = first.workspace_view
	if view.overview: view.show_main()
	# Two panes, so the dragged one leaves a tab behind in window 1.
	var split: Dictionary = await client.connection.request_action("create", {"kind": "pane", "session": first.active_session_id})
	if not check_valid(split.has("created"), "Fixture splits the tab"): return
	var id := int(split.created)
	var key: String = PaneAddress.key(id)
	if not check_valid(await until(func(): return view.panes.has(key) and first.sessions.has(id), 15.0), "The new pane shows"): return
	await create_timer(.8).timeout
	var blank := await frame_image("before paint", true)
	var marker := await paint_block(first, id)
	if not check_valid(not marker.is_empty(), "Fixture paints the magenta block"): return
	await create_timer(.4).timeout
	var painted := await frame_image("painted", true)
	painted.save_png(evidence.path_join("cross-0-painted.png"))
	colour = block_colour(body_area(view, view.panes[key], painted), blank, painted)
	if not check_valid(colour.a > 0.0, "Painting changed the body pixels (block colour %s)" % colour): return
	resting = block_pixels(view, view.panes[key], painted, colour)
	if not check_valid(resting > 50, "The block is drawn before the drag (%d px)" % resting): return
	print("CROSS resting %d px, colour %s" % [resting, colour])
	# Window 2: the app's own new window, on a new (different) session.
	if not check_valid(await app.open_session_window(first), "A second window opens"): return
	if not check_valid(await until(func(): return app.hosts.size() >= 2, 15.0), "Window 2 has a host"): return
	var second: Node = app.hosts.filter(func(h): return h != first)[0]
	if not check_valid(await until(func(): return second.workspace_view != null and settled(second), 15.0), "Window 2 settles"): return
	second.get_window().position = first.get_window().position + Vector2i(first.get_window().size.x + 20, 0)
	await create_timer(1.0).timeout
	check(str(DesktopView.owner_of(second).connection.workspace) != str(client.connection.workspace), "The windows show different sessions")
	if await transfer("1to2", first, second, key, id):
		await transfer("2to1", second, first, key, id)
