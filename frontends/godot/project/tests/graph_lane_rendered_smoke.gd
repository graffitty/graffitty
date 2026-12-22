extends SceneTree
## Rendered return-lane readability and zoom stability of the real AgentGraphOverlay.
##
##     GRAFFITTY_GRAPH_FIXTURE=<graph_fixture> godot --rendering-driver d3d12 --path . --script res://tests/graph_lane_rendered_smoke.gd -- --out=<dir>
##
## Two layouts with 8 return wires each:
## - chain: nine tiled panes in a row, each sending to its left neighbour
##   (8 destinations, shared bottom edge);
## - fan-in: eight panes in a row sending to one pane on their left.
## For each, around the zoom where the port banks compact:
## - readability: collinear overlap between different links' horizontal and
##   vertical runs, in screen pixels (lanes closer than SEPARATION px count);
## - stability under +-2% zoom jitter: frames where the routed sheet geometry
##   changes (a teleport), and the largest screen jump beyond pure zoom.
## Writes PNG captures and a JSON summary to --out. Exits 1 if a check fails.
const Graph := preload("res://tests/support/ServerGraph.gd")
const Overlay := preload("res://scenes/AgentGraphOverlay.gd")
const SEPARATION := 6.0
const WINDOW := Vector2i(1600, 1000)
var failures: Array[String] = []
var out_dir := ""
var summary := {}

func _initialize() -> void:
	for arg in OS.get_cmdline_user_args():
		if arg.begins_with("--out="): out_dir = arg.trim_prefix("--out=")
	if out_dir.is_empty(): out_dir = OS.get_user_data_dir().path_join("graph-lane-rendered")
	DirAccess.make_dir_recursive_absolute(out_dir)
	root.size = WINDOW
	call_deferred("run")

func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)

func layout(kind: String) -> Dictionary:
	var rects := {}
	var edges := []
	if kind == "chain":
		for i in 9: rects["t%d" % (i + 1)] = Rect2(i * 170.0, 0, 150, 160)
		for i in range(1, 9): edges.append({"from": "t%d" % (i + 1), "to": "t%d" % i, "send": true})
	else:
		rects["t1"] = Rect2(0, 0, 150, 160)
		for i in 8: rects["t%d" % (i + 2)] = Rect2(220 + i * 170.0, 0, 150, 160)
		for i in 8: edges.append({"from": "t%d" % (i + 2), "to": "t1", "send": true})
	return {"rects": rects, "edges": edges}

## Axis-aligned runs (h or v) of a polyline at least 4 units long.
static func runs(points: PackedVector2Array) -> Array:
	var out := []
	for i in range(1, points.size()):
		var a := points[i - 1]
		var b := points[i]
		if absf(a.y - b.y) < 0.01 and absf(a.x - b.x) >= 4.0: out.append(["h", a.y, minf(a.x, b.x), maxf(a.x, b.x)])
		elif absf(a.x - b.x) < 0.01 and absf(a.y - b.y) >= 4.0: out.append(["v", a.x, minf(a.y, b.y), maxf(a.y, b.y)])
	return out

## Total and worst pairwise collinear overlap (screen px) between different links.
static func overlap(links: Array, scale: float) -> Dictionary:
	var per := []
	for link in links: per.append(runs(link.points))
	var total := 0.0
	var worst := 0.0
	var pairs := 0
	for i in per.size():
		for j in range(i + 1, per.size()):
			var shared := 0.0
			for r in per[i]:
				for s in per[j]:
					if r[0] != s[0] or absf(r[1] - s[1]) * scale >= SEPARATION: continue
					shared += maxf(0.0, minf(r[3], s[3]) - maxf(r[2], s[2])) * scale
			if shared > 0.0: pairs += 1
			total += shared
			worst = maxf(worst, shared)
	return {"total_px": total, "worst_pair_px": worst, "overlapping_pairs": pairs,
		"min_same_line_gap_px": same_line_gap(per, scale), "crossings": crossings(per)}

## The smallest end-to-start gap (screen px) between collinear runs of
## different links that do not overlap: where separate lanes at one height may
## still read as one continuous line. INF when no two runs share a line.
static func same_line_gap(per: Array, scale: float) -> float:
	var gap := INF
	for i in per.size():
		for j in range(i + 1, per.size()):
			for r in per[i]:
				for s in per[j]:
					if r[0] != s[0] or absf(r[1] - s[1]) * scale >= SEPARATION: continue
					var between := maxf(r[2], s[2]) - minf(r[3], s[3])
					if between > 0.0: gap = minf(gap, between * scale)
	return gap

## Places where one link's vertical run crosses another link's horizontal run.
static func crossings(per: Array) -> int:
	var count := 0
	for i in per.size():
		for j in per.size():
			if i == j: continue
			for v in per[i]:
				if v[0] != "v": continue
				for h in per[j]:
					if h[0] != "h": continue
					if v[1] > h[2] + 0.5 and v[1] < h[3] - 0.5 and h[1] > v[2] + 0.5 and h[1] < v[3] - 0.5: count += 1
	return count

func capture(name: String) -> void:
	await process_frame
	await process_frame
	var image := root.get_texture().get_image()
	if image != null: image.save_png(out_dir.path_join(name + ".png"))

func run() -> void:
	if not ClassDB.class_has_method(&"SceneGeometry", &"port_bank_compact"):
		push_error("Requires the SceneGeometry extension with port_bank_compact")
		quit(2)
		return
	var background := ColorRect.new()
	background.color = Color(0.08, 0.09, 0.11)
	background.size = WINDOW
	root.add_child(background)
	for kind in ["chain", "fan-in"]:
		await scenario(kind)
	var file := FileAccess.open(out_dir.path_join("summary.json"), FileAccess.WRITE)
	file.store_string(JSON.stringify(summary, "  "))
	file.close()
	print("renderer=%s driver=%s out=%s" % [RenderingServer.get_video_adapter_name(), OS.get_environment("GODOT_RENDERING_DRIVER"), out_dir])
	print("RESULT failures=%d" % failures.size())
	quit(1 if not failures.is_empty() else 0)

func scenario(kind: String) -> void:
	var spec := layout(kind)
	var graph := Graph.new()
	var nodes := {}
	for key in spec.rects: nodes[key] = {"provider": "codex"}
	graph.nodes = nodes
	for edge in spec.edges: graph.connect_nodes(edge)
	var parent := Control.new()
	parent.size = WINDOW
	root.add_child(parent)
	var overlay := Overlay.new()
	overlay.size = WINDOW
	parent.add_child(overlay)
	overlay.tools.overlay = overlay
	overlay.graph = graph
	var rects: Dictionary = spec.rects
	var origin := Vector2(60, 120)
	var at := func(zoom: float) -> void:
		overlay.sync(rects, graph.edges.values(), func(p): return origin + p * zoom, true, rects)
	# The zoom where the source banks compact, approached from above.
	var high := 1.2
	var low := 0.05
	at.call(high)
	var spread_compact: bool = not overlay.compact_nodes.is_empty()
	for i in 22:
		var mid := (high + low) * 0.5
		at.call(1.2)
		at.call(mid)
		if overlay.compact_nodes.is_empty(): high = mid
		else: low = mid
	var threshold := (high + low) * 0.5
	var result := {"links": graph.edges.size(), "threshold_zoom": threshold, "compact_at_1_2": spread_compact}
	check(graph.edges.size() >= 8, "%s: at least 8 links (%d)" % [kind, graph.edges.size()])
	# Readability at 1x, just above and just below the threshold.
	for probe in [["1x", 1.0], ["above", threshold * 1.03], ["below", threshold * 0.97]]:
		at.call(1.2)
		at.call(probe[1])
		var sheet := overlap(overlay.sheet_links, probe[1])
		var returns := overlay.sheet_links.filter(func(l): return Vector2(l.a).x - 20.0 > Vector2(l.b).x).size()
		result["readability_" + probe[0]] = sheet.merged({"zoom": probe[1], "return_links": returns, "compact": overlay.compact_nodes.size()})
		# Association: every link starts at its own output socket and ends at
		# its own input socket, so a trunk always belongs to its wire.
		var associated := true
		for link in overlay.sheet_links:
			var points: PackedVector2Array = link.points
			if points.is_empty() or points[0].distance_to(link.a) > 0.5 or points[-1].distance_to(link.b) > 0.5: associated = false
		check(associated, "%s %s: every route runs from its own output to its own input" % [kind, probe[0]])
		await capture("%s-%s" % [kind, probe[0]])
	# +-2% jitter around the threshold, starting spread.
	at.call(threshold * 1.15)
	var previous_sheet: Array = overlay.sheet_links.map(func(l): return l.points)
	var previous_screen: Array = overlay.links.map(func(l): return l.points)
	var previous_zoom := threshold * 1.15
	var teleports := 0
	var compact_flips := 0
	var compact := not overlay.compact_nodes.is_empty()
	var worst_jump := 0.0
	for frame in 60:
		var zoom := threshold * (1.0 + 0.02 * sin(frame * 0.9))
		at.call(zoom)
		var now := not overlay.compact_nodes.is_empty()
		if now != compact: compact_flips += 1
		compact = now
		var sheet: Array = overlay.sheet_links.map(func(l): return l.points)
		if sheet != previous_sheet: teleports += 1
		# Screen motion beyond what the zoom change alone moves a sheet point.
		var screen: Array = overlay.links.map(func(l): return l.points)
		if screen.size() == previous_screen.size():
			for i in screen.size():
				var a: PackedVector2Array = previous_screen[i]
				var b: PackedVector2Array = screen[i]
				if a.size() != b.size(): continue
				for k in a.size():
					var expected := origin + (a[k] - origin) * (zoom / previous_zoom)
					worst_jump = maxf(worst_jump, b[k].distance_to(expected))
		previous_sheet = sheet
		previous_screen = screen
		previous_zoom = zoom
		if frame % 15 == 0: await process_frame
	result["jitter"] = {"frames": 60, "compact_flips": compact_flips, "sheet_route_changes": teleports, "worst_screen_jump_px": worst_jump}
	await capture("%s-jitter-end" % kind)
	summary[kind] = result
	print("%s %s" % [kind, JSON.stringify(result)])
	check(compact_flips <= 1, "%s: compact flips at most once under +-2%% zoom (%d)" % [kind, compact_flips])
	check(teleports <= 1, "%s: routed geometry changes at most once under +-2%% zoom (%d)" % [kind, teleports])
	var above: Dictionary = result["readability_above"]
	var below: Dictionary = result["readability_below"]
	# Regression guards, measured 2026-12-19 on this layout: separate lanes at
	# one height stay visibly apart, and the shared-lane plan adds no crossings.
	var crossing_limit := 13 if kind == "chain" else 0
	for probe_name in ["above", "below"]:
		var probe_result: Dictionary = result["readability_" + probe_name]
		check(float(probe_result.min_same_line_gap_px) >= 24.0,
			"%s %s: collinear runs of different links are >= 24 px apart (%.0f px)" % [kind, probe_name, float(probe_result.min_same_line_gap_px)])
		check(int(probe_result.crossings) <= crossing_limit,
			"%s %s: at most %d crossings (%d)" % [kind, probe_name, crossing_limit, int(probe_result.crossings)])
	check(float(above.total_px) == 0.0 and float(below.total_px) == 0.0,
		"%s: no two links share a run closer than %d px around the threshold (above %.0f px, below %.0f px)" % [kind, int(SEPARATION), float(above.total_px), float(below.total_px)])
	parent.queue_free()
	await process_frame
	graph.free()
