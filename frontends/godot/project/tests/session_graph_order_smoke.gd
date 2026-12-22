extends "res://tests/session_graph_landing_smoke.gd"

## Fly Away's arrival draws its Main View and selection outlines blurred,
## the graph sharp over them, and the panes over both. Runs the real flat-2d
## session transition; test_session_effects.py --case graph-order checks pixels.

func _layers(transition: Node, meta: String) -> Array:
	return transition.get_children().filter(func(node): return node.has_meta(meta))

# CanvasItems under one parent draw by z_index, then tree order.
func _draws_before(a: CanvasItem, b: CanvasItem) -> bool:
	return a.z_index < b.z_index or (a.z_index == b.z_index and a.get_index() < b.get_index())

func _blurred(node: Node) -> bool:
	for item in node.find_children("*", "CanvasItem", true, false):
		if item.material is ShaderMaterial:
			var blur = item.material.get_shader_parameter("depth_blur")
			if blur != null and float(blur) > 0.0: return true
	return false

func _check_structure(world: Node, transition: Node2D) -> void:
	var outlines := _layers(transition, "border_layer")
	var graph := _layers(transition, "graph_layer")
	var panes: Array = transition.pane_groups.filter(func(group): return not group.has_meta("border_layer") and not group.has_meta("workspace_chrome"))
	check(transition.depth_mode, "Fly Away's arrival takes the depth path")
	check(not outlines.is_empty(), "Arrival captures the Main View or selection outline")
	check(not graph.is_empty(), "Arrival captures the graph")
	check(not panes.is_empty(), "Arrival captures the panes")
	var ordered := true
	for outline in outlines:
		for layer in graph: ordered = ordered and _draws_before(outline, layer)
	for layer in graph:
		for pane in panes: ordered = ordered and _draws_before(layer, pane)
	check(ordered, "Draw order: outlines, then graph, then panes")
	var pane_panels: Array = transition.panels.filter(func(item): return panes.any(func(pane): return pane.is_ancestor_of(item)))
	if pane_panels.is_empty():
		check(false, "Pane panels exist")
		return
	var blur := float(pane_panels[0].material.get_shader_parameter("depth_blur"))
	var alpha := float(pane_panels[0].material.get_shader_parameter("depth_alpha"))
	check(blur > 0.45 or not world.effect_control.allows("camera.dof"), "Mid-arrival panes blur (%.2f)" % blur)
	check(alpha > 0.05 and alpha < 0.95, "Mid-arrival panes are half faded (%.2f)" % alpha)
	var outlines_blur := true
	for outline in outlines:
		for sprite in outline.get_children():
			outlines_blur = outlines_blur and sprite in transition.panels \
				and is_equal_approx(float(sprite.material.get_shader_parameter("depth_blur")), blur) \
				and is_equal_approx(float(sprite.material.get_shader_parameter("depth_alpha")), alpha)
	check(outlines_blur, "Outlines blur and fade exactly like the panes")
	var graph_sharp := true
	for layer in graph:
		graph_sharp = graph_sharp and not _blurred(layer) and is_equal_approx(layer.modulate.a, alpha) \
			and not transition.panels.any(func(item): return layer.is_ancestor_of(item))
	check(graph_sharp, "The graph fades with the panes and never blurs")

# Same frame four times: only the arriving outlines and graph are toggled.
func _frames(transition: Node2D, prefix: String) -> void:
	var outlines := _layers(transition, "border_layer")
	var graph := _layers(transition, "graph_layer")
	for frame in [["full", true, true], ["outlines", true, false], ["graph", false, true], ["neither", false, false]]:
		for outline in outlines: outline.visible = frame[1]
		for layer in graph: layer.visible = frame[2]
		await RenderingServer.frame_post_draw
		await RenderingServer.frame_post_draw
		root.get_texture().get_image().save_png(evidence.path_join(prefix + frame[0] + ".png"))
	for node in outlines + graph: node.visible = true

func _check_wire_reveal() -> void:
	# Two segments share one clock. Only the marker inside the connected
	# portion should paint, even after reversing the motion.
	var target := SubViewport.new()
	target.size = Vector2i(240, 64)
	target.disable_3d = true
	target.transparent_bg = true
	target.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	root.add_child(target)
	var drawing := preload("res://scenes/GraphWireLayer.gd").new()
	drawing.frozen = true
	drawing.sheet_coordinates = true
	target.add_child(drawing)
	var path := PackedVector2Array([Vector2(20, 32), Vector2(70, 32), Vector2(220, 32)])
	drawing.stroke(drawing, path, PackedVector2Array(), Color.WHITE, 2.0, "solid")
	drawing.end_wires()
	for at in [0.25, 0.75]:
		drawing.marker_fraction = at
		drawing.circle(Vector2(20 + 200 * at, 32), 6.0, Color.RED)
	for fraction in [1.0, 0.5, 0.0, 0.5, 1.0]:
		drawing.set_connected(fraction)
		await RenderingServer.frame_post_draw
		await RenderingServer.frame_post_draw
		var pixels := target.get_texture().get_image()
		for x in [45, 95, 145, 195]:
			check((pixels.get_pixel(x, 32).a > 0.2) == (x < 20 + 200 * fraction), "Wire prefix at %s, x=%s" % [fraction, x])
		for x in [70, 170]:
			check((pixels.get_pixel(x, 36).a > 0.2) == (x < 20 + 200 * fraction), "Queue marker at %s, x=%s" % [fraction, x])
	target.queue_free()

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1":
		quit(2)
		return
	root.size = Vector2i(1200, 800)
	await _check_wire_reveal()
	client = preload("res://scenes/SharedWorkspace.gd").new()
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session", "--plugin=flat-2d"])
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "Fixture attaches")
		quit(1)
		return
	var host: Node = client.host
	check(host.switch_world("flat-2d"), "Open flat-2d")
	await create_timer(.5).timeout
	host.set_session_transition_effect("none")
	await prepare(host, "beta", -2400)
	await prepare(host, "alpha", 2000, 1.0)
	host.set_session_transition_effect("fly_away")
	await client.connection.request_action("session_switch", {"name":"beta"})
	var world: Node = host.world
	if not await until(func(): return world.tab_fx_t >= 0.0 and not world.tab_fx_preparing and is_instance_valid(world._transition_in)):
		check(false, "Fly Away arrival prepared")
		quit(1)
		return
	world.set_process(false)
	var transition: Node2D = world._transition_in
	var start: float = world._tab_arrival_start()
	var span: float = world._tab_arrival_duration()
	world.tab_fx_t = start + span * 0.5
	world._update_transition_2d(0.0)
	_check_structure(world, transition)
	# Nearly landed: opaque enough that the top layer decides each pixel, unblurred.
	world.tab_fx_t = minf(start + span * 0.97, world.tab_fx_dur - 0.001)
	world._update_transition_2d(0.0)
	await _frames(transition, "2d-fly_away-order-")
	world.set_process(true)
	check(await until(func(): return world.tab_fx_t < 0.0 and not is_instance_valid(world._transition_in)), "Fly Away arrival lands")
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)
