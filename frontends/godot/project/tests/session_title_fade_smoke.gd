extends "res://tests/session_effects_smoke.gd"
## Pane titles arrive inside the session flight and fade in with the pane
## backing. They must not pop in when the live sheet returns.
##
## Live titles stay hidden while a switch flies, and a hidden label never
## draws. The arrival copy mirrors the live title's mod, so it must publish
## the current text before the copy is taken.

const PROBE := "Title fade probe"


func title_copies(node: Node, live: Array) -> Array:
	var found: Array = []
	for child in node.get_children():
		if child is Label and child.name == "PaneTitle" and not live.has(child): found.append(child)
		found.append_array(title_copies(child, live))
	return found


func mod_view(node: Node) -> Node:
	for child in node.get_children():
		if child.is_class("ModView"): return child
		var nested := mod_view(child)
		if nested != null: return nested
	return null


## The mod paints this label's own text (or its ellipsized start).
func paints(title: Label) -> bool:
	var view := mod_view(title)
	var text := title.text
	if view == null or text.is_empty(): return false
	view.render_now()
	return Array(view.texts()).any(shows.bind(text))


## Diagnostics for a title copy that does not paint its text.
func describe(title: Label) -> String:
	var view := mod_view(title)
	var texts: PackedStringArray = view.texts() if view != null else PackedStringArray()
	return "%s size=%s mod=%s texts=%s path=%s" % [title.text, title.size, view.size if view != null else Vector2.ZERO, texts, title.get_path()]


func shows(run: String, text: String) -> bool:
	return run == text or (run.ends_with("…") and text.begins_with(run.trim_suffix("…")))


## Deterministic root cause: copy a hidden title right after its text changed.
func probe_hidden_title(host: Node, path: String) -> void:
	var view: Control = host.workspace_view
	var title: Label = view.pane_titles.get(host.pane_focus)
	check(title != null and mod_view(title) != null, path + " focused pane has a mod-painted title")
	if title == null: return
	var original := title.text
	title.visible = false
	title.text = PROBE
	var copy: Control = view.panes[host.pane_focus].still_copy()
	var copied := title_copies(copy, [])
	check(copied.size() == 1 and copied[0].text == PROBE and paints(copied[0]),
		path + " a hidden title's copy paints its current text")
	copy.free()
	title.text = original
	view._update_compact_headers()
	await process_frame


func arrival_ready(world: Node, path: String) -> bool:
	if world.tab_fx_t < 0.0 or world.tab_fx_preparing: return false
	return is_instance_valid(world._transition_in) if path == "flat-2d" else not world.tab_fx_in.is_empty()


## Title copies in the arrival only. A departure copy mirrors a title whose
## pane may already be gone; it rendered once, before the switch.
func arrival_titles(world: Node, path: String, view: Control) -> Array:
	var live: Array = view.pane_titles.values()
	var captures: Array = []
	if path == "flat-2d":
		captures = world._transition_in.captures
	else:
		var textures: Array = world.tab_fx_in.map(func(layer): return layer._material().get_shader_parameter("terminal_tex"))
		captures = view.canvas.get_children().filter(func(node): return node is SubViewport and textures.has(node.get_texture()))
	var found: Array = []
	for capture in captures:
		if is_instance_valid(capture): found.append_array(title_copies(capture, live))
	return found.filter(func(title): return title.visible)


## Unset uniforms read back as null; use the shader's default.
func uniform(sprite: CanvasItem, name: String, fallback: float) -> float:
	var value: Variant = sprite.material.get_shader_parameter(name)
	return fallback if value == null else float(value)


## 2D: each captured title strip shares its pane group's backing fade.
func check_2d_fade(world: Node, label: String) -> void:
	var layer: Node = world._transition_in
	var strips := 0
	var matched := 0
	var fading := 0
	for capture in layer.captures:
		if not is_instance_valid(capture) or title_copies(capture, []).is_empty(): continue
		for sprite in layer.panels:
			if sprite.texture != capture.get_texture(): continue
			strips += 1
			var group: Node = sprite.get_parent()
			if not layer.pane_groups.has(group): continue
			var backing: Sprite2D = group.get_child(0)
			var progress := uniform(sprite, "progress", 0.0)
			var alpha := uniform(sprite, "depth_alpha", 1.0)
			if is_equal_approx(progress, uniform(backing, "progress", 0.0)) \
				and is_equal_approx(alpha, uniform(backing, "depth_alpha", 1.0)):
				matched += 1
			var shown := (1.0 - progress) * alpha
			if shown > 0.0 and shown < 1.0: fading += 1
	check(strips > 0, label + " arrival has a title strip panel")
	check(matched == strips, "%s titles share their pane backing's fade (%d/%d)" % [label, matched, strips])
	check(fading == strips, "%s titles are partly faded in late in the arrival (%d/%d)" % [label, fading, strips])


func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1":
		printerr("Requires an isolated session-effects fixture")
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
	var host: Node = client.host
	var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
	# beta is first shown by the flat-2d arrival: its titles are new then.
	for path in ["flat-2d", "flat-3d"]:
		check(host.switch_world(path), "Open world " + path)
		await create_timer(0.5).timeout
		var world: Node = host.world
		var view: Control = host.workspace_view
		await until(func(): return view.pane_titles.values().any(func(title): return title.visible), 4.0)
		await probe_hidden_title(host, path)
		# Fly Away and In fades backings; Fly Away's arrival dollies in depth.
		for step in [["fly_away_and_in", "beta"], ["fly_away_and_in", "alpha"], ["fly_away", "beta"], ["fly_away", "alpha"]]:
			host.set_session_transition_effect(step[0])
			var incoming: String = step[1]
			var label := "%s %s to %s" % [path, step[0], incoming]
			var result: Dictionary = await client.connection.request_action("session_switch", {"name": incoming})
			check(result.get("type") != "error", label + " switches")
			if not await until(arrival_ready.bind(world, path)):
				check(false, label + " arrival becomes ready")
				continue
			# First arrival frame: the live titles are hidden and have not drawn.
			var titles := arrival_titles(world, path, view)
			check(not titles.is_empty(), label + " arrival captures pane titles")
			var blank: Array = titles.filter(func(title): return not paints(title)).map(describe)
			check(blank.is_empty(), label + " arrival titles paint their text (blank: %s)" % [blank])
			if path == "flat-2d":
				world.set_process(false)
				world.tab_fx_t = world._tab_arrival_start() + world._tab_arrival_duration() * 0.85
				world._update_transition_2d(0.0)
				check_2d_fade(world, label)
				await RenderingServer.frame_post_draw
				if not evidence.is_empty():
					root.get_texture().get_image().save_png(evidence.path_join("%s-%s-%s-late.png" % [path, step[0], incoming]))
				world.set_process(true)
			check(await until(func(): return world.tab_fx_t < 0.0 and not world.tab_fx_preparing), label + " arrival lands")
			await create_timer(0.5).timeout
	client.queue_free()
	await process_frame
	print("SESSION_TITLE_FADE_PASS" if failures.is_empty() else "SESSION_TITLE_FADE_FAIL: " + str(failures))
	quit(0 if failures.is_empty() else 1)
