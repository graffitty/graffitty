extends "res://tests/session_effects_smoke.gd"
## A window resize during Cmd+B changes the server's Main area at most once,
## straight to the area the window settles at: no claim at the old size or
## with the old docks, and no second claim to correct one.
##
## Four cases, each one Cmd+B (hide, show, hide, show) with one resize between
## two odd window sizes (a 2x screen then lays out half pixels):
## - main-before-capture: Main View, the resize in the toggle's frame, before
##   the slide captures its first frame;
## - main-mid-slide: Main View, the resize two frames into the slide's motion;
## - zoomed-out-before-capture, zoomed-out-mid-slide: the same from Overview.
##
## Judged here, per case: the server's area for the tab (its topology, every
## frame) changes at most once; this window starts at most one area claim;
## in Main View the area it lands at is this window's fit (whole logical px).
## tests/godot/test_dock_slide_resize.py also counts the server log's claims
## in each case's wall-clock window (dock-resize.json: t0, t1).
##
## Run with tests/godot/test_dock_slide_resize.py (private server, real
## window). Exit 0 pass, 1 fail, 2 cannot judge.
## DOCK_RESIZE_SIZES=WxH,WxH sets the two sizes (default 1501x683,1387x611);
## DOCK_RESIZE_PLUGIN=<world> attaches with that world (default: the user's).

const HostActions := preload("res://scenes/HostActions.gd")
const ListDockSpace := preload("res://scenes/ListDockSpace.gd")
const Backend := preload("res://scenes/session/RemoteSessionBackend.gd")
## Quiet time after a case settles in which a late correcting claim would show.
const QUIET_S := 1.5
## Longest a case may take to settle.
const SETTLE_S := 8.0
## Frames into the slide's motion before a mid-slide resize.
const MID_SLIDE_FRAMES := 2

var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var cases: Array = []
var cannot_judge: Array[String] = []


func finish(code: int) -> void:
	if not evidence.is_empty():
		FileAccess.open(evidence.path_join("dock-resize.json"), FileAccess.WRITE).store_string(JSON.stringify(cases, "  "))
	if is_instance_valid(client): client.queue_free()
	await process_frame
	await process_frame
	quit(code)


func sizes() -> Array:
	var setting := OS.get_environment("DOCK_RESIZE_SIZES")
	if setting.is_empty(): setting = "1501x683,1387x611"
	var found := []
	for part in setting.split(","):
		var wh := part.strip_edges().to_lower().split("x")
		if wh.size() != 2 or not wh[0].is_valid_int() or not wh[1].is_valid_int(): return []
		found.append(Vector2i(int(wh[0]), int(wh[1])))
	return found if found.size() == 2 else []


## The server's Main area for the active tab, as its topology has it.
func server_area(host: Node) -> Array:
	var connection: Variant = host.session_backend.connection
	if connection == null or not "topology" in connection: return []
	var tab := str(host.workspace_layout.active)
	return Array(connection.topology.get("workspace_state", {}).get("tabs", {}).get(tab, {}).get("area", []))


## Claims this window has started: tab -> when (ms) and the area claimed.
func claims_now(host: Node) -> Dictionary:
	var found := {}
	var claiming: Dictionary = host.session_backend.claiming
	for id in claiming:
		var claim: Dictionary = claiming[id]
		var rect: Rect2 = claim.get("rect", Rect2())
		found[int(id)] = {"at": int(claim.get("at", 0)), "rect": [rect.position.x, rect.position.y, rect.size.x, rect.size.y]}
	return found


func busy(host: Node, space: Control) -> bool:
	var view: Control = host.workspace_view
	var tween: Variant = view.get("_inspect_tween")
	return is_instance_valid(space._slide) or is_instance_valid(view.get("_fit_reflow")) \
			or (tween != null and tween.is_running()) or not host.session_backend.layout_settled(host) \
			or not host.session_backend.claiming.is_empty()


## Waits until nothing moves or waits on the server, then QUIET_S more.
func settle(host: Node, space: Control) -> bool:
	if not await until(func(): return not busy(host, space), SETTLE_S): return false
	await create_timer(QUIET_S).timeout
	return not busy(host, space)


func enter_mode(host: Node, space: Control, mode: String) -> bool:
	var view: Control = host.workspace_view
	if mode == "main" and view.overview: HostActions.run(host, "FitToMainView")
	elif mode == "zoomed-out" and not view.overview: HostActions.run(host, "Overview")
	if not await until(func(): return view.overview == (mode == "zoomed-out")): return false
	return await settle(host, space)


func resize_case(host: Node, space: Control, mode: String, timing: String, target: Vector2i) -> void:
	var label := "%s-%s" % [mode, timing]
	var view: Control = host.workspace_view
	if not await enter_mode(host, space, mode):
		cannot_judge.append("%s: did not settle in %s" % [label, mode])
		return
	var record := {"case": label, "mode": mode, "timing": timing, "hide": not space.panels_hidden,
			"window_before": [root.size.x, root.size.y], "requested": [target.x, target.y], "frames": []}
	var areas: Array = [server_area(host)]
	var claims: Array = []
	var seen_claims := {}
	record.t0 = Time.get_unix_time_from_system()
	HostActions.run(host, "ToggleSidePanels")
	var slide_started := is_instance_valid(space._slide)
	record.slide_started = slide_started
	var resized := false
	if timing == "before-capture":
		root.size = target
		resized = true
	var moving_frames := 0
	var deadline := Time.get_ticks_msec() + int(SETTLE_S * 1000.0)
	while Time.get_ticks_msec() < deadline:
		await process_frame
		var slide: Variant = space._slide
		if not resized and is_instance_valid(slide):
			if slide.get("_path") != null: moving_frames += 1
			if moving_frames >= MID_SLIDE_FRAMES:
				root.size = target
				resized = true
		var area := server_area(host)
		if area != areas[-1]: areas.append(area)
		var now := claims_now(host)
		for id in now:
			var key := "%d@%d" % [id, now[id].at]
			if not seen_claims.has(key):
				seen_claims[key] = true
				claims.append(now[id])
		record.frames.append({"ms": Time.get_ticks_msec(), "window": [root.size.x, root.size.y], "slide": is_instance_valid(slide),
				"moving": is_instance_valid(slide) and slide.get("_path") != null, "overview": view.overview, "area": area})
		if resized and not busy(host, space): break
	if not resized:
		cannot_judge.append("%s: the slide %s before the resize" % [label, "never started" if not slide_started else "ended"])
		record.skipped = true
		cases.append(record)
		await settle(host, space)
		return
	var settled := await settle(host, space)
	# Anything that changed during the quiet time counts too.
	var last := server_area(host)
	if last != areas[-1]: areas.append(last)
	var late := claims_now(host)
	for id in late:
		if not seen_claims.has("%d@%d" % [id, late[id].at]): claims.append(late[id])
	record.t1 = Time.get_unix_time_from_system()
	var fit: Rect2 = view.window_fit_rect()
	record.merge({"settled": settled, "window_after": [root.size.x, root.size.y], "areas": areas, "claims": claims,
			"fit": [fit.position.x, fit.position.y, fit.size.x, fit.size.y], "final_area": last,
			"owner": host.session_backend.size_owner(host.workspace_layout.active), "overview": view.overview})
	cases.append(record)
	if not settled:
		check(false, "%s: settles within %.0f s" % [label, SETTLE_S])
		return
	check(areas.size() <= 2, "%s: the server's area changes at most once (%s)" % [label, areas])
	check(claims.size() <= 1, "%s: one area claim at most (%d: %s)" % [label, claims.size(), claims])
	if mode == "main" and last.size() == 4:
		check(Backend._same_rect(Rect2(last[0], last[1], last[2], last[3]), fit),
				"%s: Main View lands at this window's fit (server %s, fit %s)" % [label, last, fit])
	print("%s: window %s -> %s (asked %s), areas %s, claims %d, owner %s" % [
			label, record.window_before, record.window_after, record.requested, areas, claims.size(), record.owner])


func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1" or DisplayServer.get_name() == "headless":
		printerr("Requires a windowed renderer and an isolated session-effects fixture")
		quit(2)
		return
	var pair := sizes()
	if pair.is_empty():
		printerr("DOCK_RESIZE_SIZES must be WxH,WxH")
		quit(2)
		return
	root.size = pair[0]
	await process_frame
	await process_frame
	print("Window %s requested, %s applied" % [pair[0], root.size])
	client = preload("res://scenes/SharedWorkspace.gd").new()
	var launch := PackedStringArray(["--workspace=alpha", "--attach-session"])
	if not OS.get_environment("DOCK_RESIZE_PLUGIN").is_empty(): launch.append("--plugin=" + OS.get_environment("DOCK_RESIZE_PLUGIN"))
	client.launch_args = launch
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "the fixture attaches")
		await finish(2)
		return
	var host: Node = client.host
	var space: Control = ListDockSpace.for_window(host.get_window())
	if space.panels_hidden: HostActions.run(host, "ToggleSidePanels")
	if space._reserved == Vector4.ZERO: HostActions.run(host, "OpenPanel", {"name": "sessions"})
	await until(func(): return not is_instance_valid(space._slide) and space._reserved != Vector4.ZERO and not host.workspace_view.pane_rects.is_empty())
	if space._reserved == Vector4.ZERO:
		check(false, "Cannot judge: no dock to slide in window %s" % root.size)
		await finish(2)
		return
	var target := 1
	for mode in ["main", "zoomed-out"]:
		for timing in ["before-capture", "mid-slide"]:
			await resize_case(host, space, mode, timing, pair[target])
			target = 1 - target
	for reason in cannot_judge: print("CANNOT JUDGE " + reason)
	if not failures.is_empty(): await finish(1)
	elif cases.filter(func(record): return not record.get("skipped", false)).is_empty(): await finish(2)
	else: await finish(0)
