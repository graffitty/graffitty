extends "res://tests/session_effects_smoke.gd"
## Rendered: an arriving pane's title fades in with its terminal background
## and hands off to the live title without a jump. Run against a disposable
## server with alpha/beta sessions (tests/godot/test_session_effects.py
## --case title-pixels). Frames and measurements go to GRAFFITTY_TEST_EVIDENCE.
## A mode whose fixture is not valid (a session not painted, no title glyphs)
## is reported as such and never compared.
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var records: Array = []

func settled(host: Node) -> bool:
	return not host.session_switch_in_progress and host.world.tab_fx_t < 0.0 and not host.world.tab_fx_preparing

func check_valid(ok: bool, message: String) -> bool:
	check(ok, message)
	return ok

## Shows `name` in Main View with freshly painted text, and returns the window
## rects of its focused pane's title and a patch of its terminal background;
## empty when the fixture is not valid.
func prepare(host: Node, name: String) -> Dictionary:
	await client.connection.request_action("session_switch", {"name": name})
	if not await until(func(): return settled(host) and host.active_terminal() != null):
		check(false, "Fixture: %s settles" % name)
		return {}
	var view: Control = host.workspace_view
	if view.overview: view.show_main()
	# This session's own terminal must show a fresh marker: unique per call, so
	# an earlier mode's output never counts. The marker's output line (not the
	# echoed command) is what proves the shell ran.
	var id: int = host.active_session_id
	var term: Node = host.sessions[id].term
	var marker := "TITLE%d" % Time.get_ticks_usec()
	var painted := func(): return printed(term, marker)
	# A shell still starting (profile, then prompt) drops keys typed before
	# its prompt, and a profile may pause before drawing it: wait for quiet
	# output first.
	if not await shell_ready(term):
		check(false, "Fixture: %s shell becomes ready" % name)
		return {}
	# Two input routes to the same Session.input: the client's raw binary
	# `input` packet (what typing uses), then the JSON `text` action as a
	# positive control. Each route is tried for 30 s; the server's own
	# history after each one shows whether the shell received it.
	var command := shell_command("", marker) + char(13)
	var route := ""
	for kind in ["binary input", "json text"]:
		for attempt in 6:
			if kind == "binary input": client.connection.send_input(id, command.to_utf8_buffer())
			else: client.connection.send_action("text", id, {"text": command})
			if await until(painted, 5.0):
				route = kind
				break
		var history := await server_history(id)
		print("Fixture route %s for %s: client shows marker=%s, server history has marker=%s" % [kind, name, not route.is_empty(), marker in history])
		if not route.is_empty(): break
	var ran := not route.is_empty()
	if ran and route != "binary input":
		check(false, "Fixture: %s accepted only the %s route, not typed (binary) input" % [name, route])
	if not ran:
		var connection: Node = client.connection
		print("Fixture input route: connection %s connected=%s wire=%s owners=%s" % [connection.get_script().resource_path if connection.get_script() else connection.get_class(),
			connection.get("connected"), connection.wire_id(id) if connection.has_method("wire_id") else "?", connection.get("owners").keys() if connection.get("owners") is Dictionary else "-"])
		# The server's own copy of the pane: tells "input never reached the
		# shell" from "the shell ran it but this client's replica did not show it".
		var server := await server_history(id)
		print("Fixture server-side history for %s: marker %s; %s" % [name, "present" if marker in server else "absent", server.right(240).replace(char(10), " | ")])
		var text := str(term.get_text(false).get("text", ""))
		(await frame_image()).save_png(evidence.path_join("fixture-%s-unpainted.png" % name))
		FileAccess.open(evidence.path_join("fixture-%s-text.txt" % name), FileAccess.WRITE).store_string(text)
		var holding: Array = Array(text.split(char(10))).filter(func(line): return marker in line)
		check(false, "Fixture: %s paints its marker (pane %d, active %d, %d lines hold it: %s; tail: %s)" % [name, id, host.active_session_id,
			holding.size(), str(holding).left(300), text.right(160).replace(char(10), " | ")])
		return {}
	check(true, "Fixture: %s paints its marker" % name)
	await create_timer(.6).timeout
	var key: String = host.pane_focus
	var title: Label = view.pane_titles.get(key)
	if title == null or not title.visible:
		check(false, "Fixture: %s shows its pane title" % name)
		return {}
	var origin := view.get_global_rect().position
	var title_rect: Rect2 = view.title_screen_rect(title)
	title_rect.position += origin
	var pane: Control = view.panes[key]
	var body: Rect2 = view.control_screen_rect(pane.body)
	body.position += origin
	# Mid-body, away from the text rows: background only.
	var patch := Rect2(body.position + body.size * Vector2(.55, .35), body.size * Vector2(.3, .2))
	# Logical canvas rects to the window texture's pixels (content scale).
	var final := root.get_final_transform()
	title_rect = Rect2(final * title_rect.position, title_rect.size * final.get_scale())
	patch = Rect2(final * patch.position, patch.size * final.get_scale())
	print("Rects for %s: title %s patch %s (window texture %s)" % [name, title_rect, patch, root.get_texture().get_size()])
	return {"key": key, "title": title_rect, "patch": patch}

## A command line for the fixture shell (GRAFFITTY_TITLE_TEXT_SHELL: pwsh,
## cmd or a POSIX sh) that clears the screen, optionally colours the text
## background ("magenta"), and prints `marker` as a line of its own.
static func shell_command(colour: String, marker: String) -> String:
	match OS.get_environment("GRAFFITTY_TITLE_TEXT_SHELL"):
		"cmd": return "cls & %secho %s" % ["color 5F & " if colour == "magenta" else "", marker]
		"pwsh", "powershell": return ("cls; Write-Host '%s' -BackgroundColor Magenta -ForegroundColor White" % marker) if colour == "magenta" else "cls; echo %s" % marker
		_: return ("clear; printf '\\033[45;97m%%s\\033[0m\\n' %s" % marker) if colour == "magenta" else "clear; echo %s" % marker

## The server's own text of pane `id` (its `history` action), independent of
## this client's replica; "" when it does not answer within 5 s.
func server_history(id: int) -> String:
	var reply := {"text": null}
	var receive := func(session: int, text: String):
		if session == id: reply.text = text
	client.connection.history_received.connect(receive)
	client.connection.send_action("history", id)
	await until(func(): return reply.text != null, 5.0)
	client.connection.history_received.disconnect(receive)
	return str(reply.text) if reply.text != null else ""

## A starting shell (on this host, a PowerShell profile that takes seconds)
## drops keys typed before its prompt. Ready once its output has not changed
## for 2.5 s; false after `seconds`.
func shell_ready(term: Node, seconds := 60.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000.0)
	var last := ""
	var since := Time.get_ticks_msec()
	while Time.get_ticks_msec() < deadline:
		var text := str(term.get_text(false).get("text", ""))
		if text != last:
			last = text
			since = Time.get_ticks_msec()
		elif not text.strip_edges().is_empty() and Time.get_ticks_msec() - since >= 2500:
			return true
		await process_frame
	return false

## Whether the shell printed `marker` as a line of its own (its output, not
## the echoed command line, which carries other text).
static func printed(term: Node, marker: String) -> bool:
	for line in str(term.get_text(false).get("text", "")).split(char(10)):
		if line.strip_edges() == marker: return true
	return false

## Frames waited for without one being drawn (see frame_image).
var undrawn_frames := 0

## A timestamped phase marker on stderr, which is unbuffered: the last one in
## a killed run's log names where it stopped.
func phase(text: String) -> void:
	printerr("PHASE %d ms: %s" % [Time.get_ticks_msec(), text])

func _draw_requested() -> void:
	pass

## The next drawn frame, bounded: wait up to 2 s for frame_post_draw. With
## nothing changing, low-processor mode may draw no frame at all; that is
## logged and counted (never hidden), and one frame is then drawn on request.
func frame_image(label := "", idle := false) -> Image:
	var drawn := {"yes": false}
	var mark := func(): drawn.yes = true
	RenderingServer.frame_post_draw.connect(mark, CONNECT_ONE_SHOT)
	# An idle phase changes nothing on purpose: ask for one frame the way the
	# app does (RenderUpdates.before_draw draws one even in low-processor mode).
	if idle: preload("res://scenes/RenderUpdates.gd").before_draw(_draw_requested)
	var deadline := Time.get_ticks_msec() + 2000
	while not drawn.yes and Time.get_ticks_msec() < deadline: await process_frame
	if not drawn.yes:
		RenderingServer.frame_post_draw.disconnect(mark)
		undrawn_frames += 1
		phase("no frame drawn within 2 s%s (low_processor=%s); drawing one on request" % [" for " + label if not label.is_empty() else "", OS.low_processor_usage_mode])
		RenderingServer.force_draw(false)
	return root.get_texture().get_image()

## The title's glyph pixels at rest: bright pixels in its rect.
static func glyphs(image: Image, rect: Rect2) -> PackedVector2Array:
	var mask := PackedVector2Array()
	var area := Rect2i(rect).intersection(Rect2i(Vector2i.ZERO, image.get_size()))
	for y in range(area.position.y, area.end.y):
		for x in range(area.position.x, area.end.x):
			if image.get_pixel(x, y).get_luminance() > .55: mask.append(Vector2(x, y))
	return mask

## How much of the resting title shows: the share of its glyph pixels that
## are bright in `image`. Debris flying elsewhere in the rect cannot raise it.
static func title_shown(image: Image, mask: PackedVector2Array) -> float:
	var lit := 0
	for point in mask:
		if image.get_pixel(int(point.x), int(point.y)).get_luminance() > .55: lit += 1
	return float(lit) / maxf(mask.size(), 1)

static func mean(image: Image, rect: Rect2) -> Color:
	var sum := Color(0, 0, 0, 0)
	var area := Rect2i(rect).intersection(Rect2i(Vector2i.ZERO, image.get_size()))
	var n := 0
	for y in range(area.position.y, area.end.y, 2):
		for x in range(area.position.x, area.end.x, 2):
			sum += image.get_pixel(x, y)
			n += 1
	return sum / maxf(n, 1)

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
	var host: Node = client.host
	# GRAFFITTY_TITLE_TEXT_CASE: "title" (default) or "drag"; GRAFFITTY_TITLE_TEXT_MODE
	# limits the run to one mode label (for example "3d-fly_away") to fit its budget.
	if OS.get_environment("GRAFFITTY_TITLE_TEXT_CASE") == "drag": await run_drag(host)
	else: await run_titles(host)
	client.queue_free()
	await process_frame
	quit(0 if failures.is_empty() else 1)

## Sample the whole composition. The title can stay legible even when a
## clipped white polygon covers most of the scenery behind it.
func white_coverage(image: Image) -> float:
	var white := 0
	var samples := 0
	for y in range(0, image.get_height(), 16):
		for x in range(0, image.get_width(), 16):
			var pixel := image.get_pixel(x, y)
			if pixel.a > 0.9 and minf(pixel.r, minf(pixel.g, pixel.b)) > 0.97:
				white += 1
			samples += 1
	return float(white) / maxi(samples, 1)

func record_white_peak(image: Image, label: String, baseline: float, peak: float) -> float:
	var coverage := white_coverage(image)
	if coverage > peak and coverage > baseline + 0.2:
		image.save_png(evidence.path_join(label + "-white-peak.png"))
	return maxf(coverage, peak)

func run_titles(host: Node) -> void:
	var modes := [["flat-2d", "fly_away"], ["flat-2d", "fly_away_and_in"], ["flat-3d", "fly_away"], ["flat-3d", "fly_away_and_in"]]
	if authored_world() != "": modes = [[authored_world(), "fly_away"], [authored_world(), "fly_away_and_in"]]
	for mode in modes:
		var path: String = mode[0]
		var effect: String = mode[1]
		var label := world_label(path) + effect
		if not selected(label): continue
		if not check_valid(await open_world(host, path), label + ": world " + path + " opens"): continue
		host.set_session_transition_effect("none")
		var arriving := await prepare(host, "beta")
		if not check_valid(not arriving.is_empty(), label + ": fixture valid for the arriving session"): continue
		var arrival_id: int = host.active_session_id
		var resting := await frame_image()
		resting.save_png(evidence.path_join(label + "-resting.png"))
		var departing := await prepare(host, "alpha")
		if not check_valid(not departing.is_empty(), label + ": fixture valid for the departing session"): continue
		if OS.get_environment("GRAFFITTY_TITLE_DEEP_ZOOM") == "1":
			var view: Control = host.workspace_view
			view.overview = true
			view.navigation_zoom = 0.25
			view.navigation_center = Vector2(700, 550)
			view._apply_navigation()
			await create_timer(0.7).timeout
			view.save_navigation()
			check(is_equal_approx(view.navigation_zoom, 0.25), label + ": departs at 25% zoom")
		var departure_id: int = host.active_session_id
		var before := await frame_image()
		var baseline := maxf(white_coverage(before), white_coverage(resting))
		var peak := 0.0
		var mask := glyphs(resting, arriving.title)
		if not check_valid(mask.size() > 200, label + ": the arriving title has glyph pixels at rest (%d)" % mask.size()): continue
		var live_patch := mean(resting, arriving.patch)
		var away_patch := mean(before, arriving.patch)
		host.set_session_transition_effect(effect)
		# Capture draws while the server replies and the outgoing sheet is frozen.
		var preparation := {"draws": 0, "peak": 0.0}
		var sample := func():
			preparation.draws += 1
			preparation.peak = record_white_peak(root.get_texture().get_image(), label + "-preparing", baseline, preparation.peak)
		RenderingServer.frame_post_draw.connect(sample)
		await client.connection.request_action("session_switch", {"name": "beta"})
		var world: Node = host.world
		var ready := func():
			return world.tab_fx_t >= 0.0 and not world.tab_fx_preparing and (is_instance_valid(world._transition_in) if path == "flat-2d" else not world.tab_fx_in.is_empty())
		var prepared := await until(ready)
		RenderingServer.frame_post_draw.disconnect(sample)
		peak = preparation.peak
		phase("%s preparation sampled %d draws, white peak %.3f" % [label, preparation.draws, peak])
		if not prepared:
			check(false, label + ": arrival prepared")
			continue
		world.set_process(false)
		var frames: Array = []
		var step := 0
		while world.tab_fx_t < world.tab_fx_dur:
			world._process(minf(1.0 / 60, world.tab_fx_dur - world.tab_fx_t))
			var image := await frame_image()
			peak = record_white_peak(image, label, baseline, peak)
			frames.append({"phase": "flight", "t": world.tab_fx_t, "title": title_shown(image, mask), "patch": mean(image, arriving.patch)})
			if step % 6 == 0: image.save_png(evidence.path_join("%s-flight-%03d.png" % [label, step]))
			step += 1
		var landed := await frame_image()
		peak = record_white_peak(landed, label, baseline, peak)
		landed.save_png(evidence.path_join(label + "-landed.png"))
		frames.append({"phase": "landed", "t": world.tab_fx_t, "title": title_shown(landed, mask), "patch": mean(landed, arriving.patch)})
		world.set_process(true)
		for index in 10:
			var image := await frame_image()
			peak = record_white_peak(image, label, baseline, peak)
			if index < 3: image.save_png(evidence.path_join("%s-live-%d.png" % [label, index]))
			var title: Label = host.workspace_view.pane_titles.get(arriving.key)
			frames.append({"phase": "live", "t": world.tab_fx_t, "title": title_shown(image, mask), "patch": mean(image, arriving.patch),
				"title_visible": title != null and title.visible})
		# Background presence: 0 where the departing view showed, 1 at rest.
		var span := Vector3(live_patch.r - away_patch.r, live_patch.g - away_patch.g, live_patch.b - away_patch.b)
		for f in frames:
			var c: Color = f.patch
			var d := Vector3(c.r - away_patch.r, c.g - away_patch.g, c.b - away_patch.b)
			f.background = d.dot(span) / maxf(span.length_squared(), 1e-6) if span.length() > .02 else -1.0
			f.erase("patch")
		# Opt-in per world: some scenery legitimately brightens during flight.
		if path == authored_world() and OS.get_environment("GRAFFITTY_TITLE_WHITE_FLASH") == "1":
			check(peak <= baseline + 0.2, label + ": no large white flash (peak %.3f, baseline %.3f)" % [peak, baseline])
		records.append({"mode": label, "glyph_pixels": mask.size(), "preparation": preparation, "white_peak": peak, "white_baseline": baseline, "background_span": span.length(), "frames": frames})
		FileAccess.open(evidence.path_join("title-fade.json"), FileAccess.WRITE).store_string(JSON.stringify(records, "\t"))
		# The handoff: the last assembled frame and the first live frames show the same title.
		var handoff: Array = frames.filter(func(f): return f.phase != "flight")
		var jumps := []
		for i in range(1, handoff.size()):
			jumps.append(absf(handoff[i].title - handoff[i - 1].title))
		check(jumps.max() < .25, label + ": no title jump across the live handoff (largest step %.2f of the resting title)" % jumps.max())
		check(handoff.back().title > .8 and handoff.back().get("title_visible", false), label + ": the live title shows after the handoff")
		check(await until(func(): return settled(host)), label + ": switch settles")
		if OS.get_environment("GRAFFITTY_TITLE_DEEP_ZOOM") == "1":
			await check_interrupted_flight(host, label, baseline, departure_id, arrival_id)

## Exercise stale sheets when the camera reverses before a session lands.
func check_interrupted_flight(host: Node, label: String, baseline: float, departure_id: int, arrival_id: int) -> void:
	var world: Node = host.world
	var stats := {"draws": 0, "peak": 0.0}
	var sample := func():
		stats.draws += 1
		stats.peak = record_white_peak(root.get_texture().get_image(), label + "-interrupted", baseline, stats.peak)
	RenderingServer.frame_post_draw.connect(sample)
	for target in ["alpha", "beta", "alpha"]:
		await client.connection.request_action("session_switch", {"name": target})
		var expected := departure_id if target == "alpha" else arrival_id
		var moving := await until(func():
			return host.active_session_id == expected and not world.tab_fx_preparing \
				and world.tab_fx_t >= world.tab_fx_dur * 0.3 and world.tab_fx_t < world.tab_fx_dur)
		if not moving:
			check(false, label + ": reached mid-flight toward " + target)
			break
	await client.connection.request_action("session_switch", {"name": "beta"})
	var landed := await until(func(): return settled(host) and host.active_session_id == arrival_id)
	RenderingServer.frame_post_draw.disconnect(sample)
	check(landed and stats.draws > 0, label + ": interrupted flight settles after %d draws" % stats.draws)
	check(stats.peak <= baseline + 0.2, label + ": no large white flash during interruptions (peak %.3f)" % stats.peak)


func selected(label: String) -> bool:
	var only := OS.get_environment("GRAFFITTY_TITLE_TEXT_MODE")
	return only.is_empty() or only == label

## Paints a magenta block of text in this session's own terminal and waits
## for its output line; empty when the shell never ran it (fixture invalid).
func paint_block(host: Node, id: int) -> String:
	var term: Node = host.sessions[id].term
	var marker := "DRAG%d" % Time.get_ticks_usec()
	var command := shell_command("magenta", marker)
	if not await shell_ready(term): return ""
	for attempt in 12:
		client.connection.send_input(id, (command + char(13)).to_utf8_buffer())
		if await until(func(): return printed(term, marker), 5.0): return marker
	return ""

## Magenta text-background pixels inside `pane`'s body on screen: the terminal
## text the fixture painted, as it is actually drawn.
## `pane`'s body in the window texture's pixels (exact bounds, content scale).
func body_area(view: Control, pane: Control, image: Image) -> Rect2i:
	var body: Rect2 = view.control_screen_rect(pane.body)
	body.position += view.get_global_rect().position
	var final := root.get_final_transform()
	return Rect2i(Rect2(final * body.position, body.size * final.get_scale())).intersection(Rect2i(Vector2i.ZERO, image.get_size()))

static func distance(a: Color, b: Color) -> float:
	return Vector3(a.r - b.r, a.g - b.g, a.b - b.b).length()

## The block's colour as this renderer draws it (the terminal palette and
## background opacity change it): the mean of the body pixels that changed
## between the frame before painting and the painted one. Alpha 0: none did.
func block_colour(area: Rect2i, blank: Image, painted: Image) -> Color:
	var sum := Color(0, 0, 0, 0)
	var n := 0
	for y in range(area.position.y, area.end.y, 2):
		for x in range(area.position.x, area.end.x, 2):
			var c := painted.get_pixel(x, y)
			if distance(c, blank.get_pixel(x, y)) > .15:
				sum += c
				n += 1
	if n < 50: return Color(0, 0, 0, 0)
	var mean := sum / n
	mean.a = 1.0
	return mean

## Pixels of the block's colour inside `pane`'s body on screen: the painted
## terminal background as it is actually drawn.
func block_pixels(view: Control, pane: Control, image: Image, colour: Color) -> int:
	var area := body_area(view, pane, image)
	var count := 0
	for y in range(area.position.y, area.end.y, 2):
		for x in range(area.position.x, area.end.x, 2):
			if distance(image.get_pixel(x, y), colour) < .08: count += 1
	return count

## The dragged terminal's rendering state: what decides whether text shows.
func terminal_state(host: Node, id: int) -> Dictionary:
	var pair: Dictionary = host.sessions[id]
	var vp: SubViewport = pair.vp
	return {"vp_active": preload("res://scenes/TerminalViewportUpdates.gd").is_active(vp), "render_active": pair.term.is_render_active(),
		"painted": pair.term.is_render_snapshot_ready(), "live_users": int(vp.get_meta("terminal_live_users", 0)),
		"drag_visible": vp.get_meta("terminal_drag_visible", false), "viewport": vp.size}

## Drag a terminal pane across its tab, drop it, then switch sessions away and
## back: its text must stay drawn at every step. Valid only once the block is
## painted and visible before the drag.
func run_drag(host: Node) -> void:
	var app: Node = host.application
	# Drag targets come from the scripted pointer, not the OS: on a desktop
	# another window may be in front of this one, and the OS lookup would turn
	# the move into a transfer that snaps the pane back (as other drag smokes).
	app.scripted_pointer = true
	var drag_records: Array = []
	var modes := [["flat-2d", "fly_away", false], ["flat-3d", "fly_away_and_in", false], ["flat-2d", "fly_away", true], ["flat-3d", "fly_away_and_in", true]]
	if authored_world() != "": modes = [[authored_world(), "fly_away_and_in", false], [authored_world(), "fly_away_and_in", true]]
	for mode in modes:
		var path: String = mode[0]
		var effect: String = mode[1]
		var repeat: bool = mode[2]
		var label := world_label(path) + ("drag-repeat-" if repeat else "drag-") + effect
		if not selected(label): continue
		if not check_valid(await open_world(host, path), label + ": world " + path + " opens"): continue
		host.set_session_transition_effect("none")
		await client.connection.request_action("session_switch", {"name": "alpha"})
		if not check_valid(await until(func(): return settled(host) and host.active_terminal() != null), label + ": fixture settles on alpha"): continue
		var view: Control = host.workspace_view
		if view.overview: view.show_main()
		var id: int = host.active_session_id
		var key: String = host.pane_focus
		var tab: int = host.workspace_layout.active
		# A floating window at a known place, so the drag moves it freely.
		var tree: Dictionary = host.workspace_layout.tab(tab).tree
		tree.tiling = false
		tree.physics = false
		var area: Rect2 = view.content_rect()
		var item: Dictionary = preload("res://scenes/WorkspaceLayout.gd").find(tree, key)
		item.rect = Rect2(area.position + Vector2(40, 40), area.size * .55)
		view.refresh()
		host.session_backend.commit_workspace(host)
		await create_timer(.6).timeout
		var blank := await frame_image("before paint", true)
		var marker := await paint_block(host, id)
		if not check_valid(not marker.is_empty(), label + ": fixture paints the magenta block"): continue
		await create_timer(.4).timeout
		var pane: Control = view.panes[key]
		var painted_frame := await frame_image("painted", true)
		painted_frame.save_png(evidence.path_join(label + "-painted.png"))
		var colour := block_colour(body_area(view, pane, painted_frame), blank, painted_frame)
		if not check_valid(colour.a > 0.0, label + ": painting changed the body's pixels (block colour %s)" % colour): continue
		print("%s: block colour %s in body %s" % [label, colour, body_area(view, pane, painted_frame)])
		var resting := block_pixels(view, pane, painted_frame, colour)
		if not check_valid(resting > 50, label + ": the block is drawn before the drag (%d px)" % resting): continue
		var frames: Array = []
		var record := func(phase: String, image: Image):
			var state := terminal_state(host, id)
			state.phase = phase
			# Departing pieces still flying over the live sheet (Fly away retires
			# them after the handoff): they can cover the block by design.
			var world: Node = host.world
			state.departing = (world._transition_stale.size() + (1 if is_instance_valid(world._transition_out) else 0)) if "_transition_stale" in world else world.tab_fx_stale.size() + world.tab_fx_out.size()
			state.shown = float(block_pixels(view, view.panes[key], image, colour)) / resting
			frames.append(state)
			return state
		# The drag: header press, 24 pointer steps with real frames, drop.
		var start: Vector2 = view.pane_rects[key].position
		var handle: Vector2 = start + Vector2(40, 12)
		phase(label + ": begin_header_drag")
		pane.begin_header_drag(view.canvas_root.get_global_transform() * handle)
		pane._dragging = true
		view.moving = key
		for step in 24:
			var landing := handle + Vector2(12, 6) * (step + 1)
			var screen: Vector2 = app.screen_point(host.get_window(), view.window_point(landing))
			view.pointer_screen = screen
			phase(label + ": drag step %d _drag_to" % step)
			pane._drag_to(screen, landing - handle)
			phase(label + ": drag step %d frame" % step)
			var undrawn_before := undrawn_frames
			var image := await frame_image("drag %d" % step)
			var state: Dictionary = record.call("drag", image)
			state.position = view.pane_rects[key].position
			state.transfer = pane._transfer
			state.drawn = undrawn_frames == undrawn_before
			if step == 12: image.save_png(evidence.path_join(label + "-dragging.png"))
		var dragged: Array = frames.filter(func(f): return f.phase == "drag")
		check(not dragged.back().transfer and (dragged.back().position - start).length() > 100,
			label + ": the drag moves the pane locally (moved %s, transfer %s)" % [dragged.back().position - start, dragged.back().transfer])
		check(dragged.all(func(f): return f.drawn), label + ": every drag step draws a frame by itself (%d of %d did)" % [dragged.filter(func(f): return f.drawn).size(), dragged.size()])
		phase(label + ": finish_window_move")
		view.finish_window_move(key)
		pane._cancel_drag()
		phase(label + ": dropped")
		for index in 20:
			var image := await frame_image("dropped %d" % index, true)
			record.call("dropped", image)
			if index == 19: image.save_png(evidence.path_join(label + "-dropped.png"))
		# Switch away and back with the effect on, stepping the arrival.
		host.set_session_transition_effect(effect)
		for incoming in ["beta", "alpha"]:
			phase(label + ": switch to " + incoming)
			await client.connection.request_action("session_switch", {"name": incoming})
			if not await until(func(): return settled(host) and host.active_session_id == (id if incoming == "alpha" else host.active_session_id), 30.0):
				check(false, label + ": switch to %s settles" % incoming)
				break
		phase(label + ": returned frames")
		# Until the departing pieces have retired and 5 more frames show the
		# settled sheet, at most 120 frames.
		var after_retired := 0
		for index in 120:
			var image := await frame_image("returned %d" % index, true)
			var state: Dictionary = record.call("returned", image)
			if index < 4: image.save_png(evidence.path_join(label + "-returned-%d.png" % index))
			if state.departing == 0: after_retired += 1
			if after_retired >= 5:
				image.save_png(evidence.path_join(label + "-returned-settled.png"))
				break
		check(after_retired >= 5, label + ": the departing pieces retire after the switch back (still %d after 120 frames)" % frames.back().departing)
		phase(label + ": done (%d undrawn frames)" % undrawn_frames)
		drag_records.append({"mode": label, "resting_px": resting, "undrawn_frames": undrawn_frames, "frames": frames})
		FileAccess.open(evidence.path_join("drag-text.json"), FileAccess.WRITE).store_string(JSON.stringify(drag_records, "\t"))
		for phase in ["drag", "dropped", "returned"]:
			# Returned: only the settled frames (no departing pieces) are
			# asserted; frames still under the retiring pieces are reported.
			# Frames with departing pieces in flight are reported, not asserted:
			# those pieces may cover the block by design.
			var seen: Array = frames.filter(func(f): return f.phase == phase and f.departing == 0)
			var covered: Array = frames.filter(func(f): return f.phase == phase and f.departing > 0)
			var lowest: float = seen.map(func(f): return f.shown).min() if not seen.is_empty() else 0.0
			check(not seen.is_empty() and lowest > .8, label + ": text stays drawn while %s (lowest %.2f of resting over %d frames; %d frames with departing pieces, lowest %s)" % [
				phase, lowest, seen.size(), covered.size(), "%.2f" % covered.map(func(f): return f.shown).min() if not covered.is_empty() else "-"])
		var last: Dictionary = frames.back()
		check(last.vp_active and last.render_active and last.painted and last.live_users == 0 and not last.drag_visible,
			label + ": the terminal ends live and painted with no leftover holds (%s)" % [last])
		if repeat: await drag_cycles(host, label, id, key, colour, resting)

## GRAFFITTY_TITLE_TEXT_WORLD: an installed authored world id (for example
## "bistro") whose modes replace the flat ones.
static func authored_world() -> String:
	return OS.get_environment("GRAFFITTY_TITLE_TEXT_WORLD")

static func world_label(path: String) -> String:
	return {"flat-2d": "2d-", "flat-3d": "3d-"}.get(path, path + "-")

## Opens `path` and waits until it is the displayed world, at most 60 s: an
## authored pack is copied on a worker first (switch_world returns false
## until the copy is ready), so it is asked again until it loads.
func open_world(host: Node, path: String) -> bool:
	var deadline := Time.get_ticks_msec() + 60000
	while Time.get_ticks_msec() < deadline:
		if host.switch_world(path) or host.current_world_id() == path: break
		await create_timer(.5).timeout
	await create_timer(.8).timeout
	print("World for %s: %s" % [path, host.current_world_id()])
	return host.world != null and (path.begins_with("flat-") or host.current_world_id() == path)

## Three bounded cycles: drag 12 steps, drop, switch away and interrupt that
## flight by switching back after 6 frames, then wait until the sheet is
## settled. Each settled cycle must show the text and leave the terminal live.
func drag_cycles(host: Node, label: String, id: int, key: String, colour: Color, resting: int) -> void:
	var app: Node = host.application
	var view: Control = host.workspace_view
	var world: Node = host.world
	for cycle in 3:
		phase("%s: cycle %d drag" % [label, cycle])
		var pane: Control = view.panes[key]
		var handle: Vector2 = view.pane_rects[key].position + Vector2(40, 12)
		pane.begin_header_drag(view.canvas_root.get_global_transform() * handle)
		pane._dragging = true
		view.moving = key
		var direction := Vector2(-10, 5) if cycle % 2 == 0 else Vector2(10, -5)
		for step in 12:
			var landing := handle + direction * (step + 1)
			var screen: Vector2 = app.screen_point(host.get_window(), view.window_point(landing))
			view.pointer_screen = screen
			pane._drag_to(screen, landing - handle)
			await frame_image("cycle %d drag %d" % [cycle, step])
		view.finish_window_move(key)
		pane._cancel_drag()
		phase("%s: cycle %d interrupted switch" % [label, cycle])
		await client.connection.request_action("session_switch", {"name": "beta"})
		for frame in 6: await frame_image("cycle %d away %d" % [cycle, frame], true)
		await client.connection.request_action("session_switch", {"name": "alpha"})
		var back := await until(func(): return settled(host) and host.active_session_id == id, 30.0)
		var settled_frames := 0
		var lowest := 2.0
		var image: Image
		for frame in 120:
			image = await frame_image("cycle %d back %d" % [cycle, frame], true)
			var departing: int = (world._transition_stale.size() + (1 if is_instance_valid(world._transition_out) else 0)) if "_transition_stale" in world else world.tab_fx_stale.size() + world.tab_fx_out.size()
			if departing > 0: continue
			settled_frames += 1
			lowest = minf(lowest, float(block_pixels(view, view.panes[key], image, colour)) / resting)
			if settled_frames >= 5: break
		image.save_png(evidence.path_join("%s-cycle-%d.png" % [label, cycle]))
		var state := terminal_state(host, id)
		check(back and settled_frames >= 5 and lowest > .95,
			"%s: cycle %d, after an interrupted switch the settled text shows (lowest %.2f over %d settled frames)" % [label, cycle, lowest if lowest <= 1.5 else 0.0, settled_frames])
		check(state.vp_active and state.render_active and state.painted and state.live_users == 0 and not state.drag_visible,
			"%s: cycle %d leaves the terminal live and painted with no holds (%s)" % [label, cycle, state])
