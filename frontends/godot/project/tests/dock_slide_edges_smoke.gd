extends "res://tests/session_effects_smoke.gd"
## Cmd+B in Main View: the shown tiles' outer edges ride the docks' moving
## edges on every side (crates/workspace-core/src/tile_slide.rs), their
## content stays at 1x anchored at each tile's top-left and clipped to it,
## the camera stays put and terminals resize at most once.
##
## Cases: the left sidebar folded to its rail and expanded, one tile and two
## side-by-side tiles, hiding and showing the docks; and a show reversed
## mid-slide, which lands where it began without resizing a terminal or
## claiming the area. No area claim goes out mid-slide in any case, and the
## same tiles at rest always have the same terminal viewports.
##
## Screens: the cases run on the primary screen (a shell's output), then the
## expanded ones again (alt-*) on the alternate screen (DECSET 1049), as a
## full-screen app draws. The primary screen reflows on a resize, so after
## the landing its resize snapshot may show it cleared until the program's
## next packet (SLIDE_REFLOW, allowed there only); the alternate screen does
## not reflow, so any blank frame there fails. The marker the terminal held
## must not vanish from it at a resize or a hold's hand-over after the
## landing either (SLIDE_MARKER_LOST): that is the resize snapshot shown in
## place of the program's repaint, never a reflow. While a grid is held, the
## window keeps its last frame at the held grid, so a resize snapshot without
## the marker is allowed in the terminal only if that frame still draws it
## (SLIDE_MARKER_HELD). The release is strict: the terminal holds the marker
## and the window draws it (`marker_fate`).
##
## Each terminal repaints solid magenta, so its content's rendered extent is
## found in the window image. Tile frames are the pane controls as drawn
## (view_point). Run with tests/godot/test_graph_dock_slide_sync.py --smoke
## edges. Exit 0 pass, 1 fail, 2 cannot judge. Writes dock-slide-edges.json
## (numbers only) to GRAFFITTY_TEST_EVIDENCE.
##
## A blank frame stays a failure. SLIDE_BLANK then tells its source apart,
## per terminal: the terminal's own texture also lacks magenta ("terminal":
## it drew something else, with the scene packets that frame and its
## subscription and render state), or the texture is magenta but the window
## shows none over the tile ("composite": the pane or world did not draw it).
## The fixture's own paint packets keep the grid size; a packet with another
## size is a reflow, and a resubscription brings a server snapshot.
##
## Grids: the wire grid (the PTY's, from the packets) may change mid-slide
## only as a change already due at rest arrives (a claim open, or the server's
## area moved since the terminal's last resize); the landing claim brings
## at most one more. The shown grid (the one the terminal draws, held by
## TerminalViewportUpdates.hold_grid while they differ) stays the rest's
## mid-slide, a held terminal draws no frame at another grid, and the hold
## releases after the landing within SlideGridHold.TIMEOUT_MSEC
## (SLIDE_HOLD reports the delay): one visible resize, at the owner's grid,
## with no blank frame through the release. Each case records until every
## hold releases (at most LIMIT_FRAMES), so a hold that never releases
## fails. Mid-slide the server's area is the rest's or an area claimed
## before the slide; SLIDE_AREA prints any other change.
##
## Expanded Main View runs twice: right after the sidebar unfolds, as a user
## toggles (split-expanded-fold-then-hide), and once the unfold's claim and
## grid have settled (split-expanded-hide-again).

const HostActions := preload("res://scenes/HostActions.gd")
const ListDockSpace := preload("res://scenes/ListDockSpace.gd")
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const SlideGridHold := preload("res://scenes/SlideGridHold.gd")
## Logical px a tile's outline may part from the moving main rect beyond its
## resting gap: rounding only (tile_slide is exact at the docks' edges).
const TILE_PX := 2.0
## Logical px content may part from where it belongs in its tile: the grid's
## cell remainder at a clipping edge.
const EDGE_PX := 24.0
## Logical px the gap between two tiles may change (tile_slide keeps it).
const GAP_PX := 4.0
const TAIL_FRAMES := 4
const LIMIT_FRAMES := 240
const SAMPLE := [0.3, 0.5, 0.7]
const NAMES := ["left", "right", "top", "bottom"]

var trace: Array = []
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
var _host: Node
var _view: Control
var _space: Control
## Scene packets received per terminal id since the last sample:
## [revision, columns, rows] each (RemoteConnection.terminal_received).
var _packets := {}
## The screen the terminals paint on: "primary" or "alternate" (paint_terminals).
var _screen := "primary"
## Each terminal id's latest PTY grid, [columns, rows], from its packets.
var _grids := {}
## The server's area when each terminal id's wire grid last changed.
var _grid_area := {}
## Frames a held grid may outlast SlideGridHold.TIMEOUT_MSEC: the poll's frame
## and the frame that draws the release.
const HOLD_SLACK_MSEC := 100
## Drawable text each paint puts on row 3, column 3 (cyan on magenta).
const MARKER := "GFTMARK"
## Logical px from a tile's top-left searched for the marker's cyan pixels.
const MARKER_BAND := Vector2(240, 220)

func magenta(color: Color) -> bool:
	return color.r - color.g > 0.25 and color.b - color.g > 0.25

func median(values: Array) -> float:
	var found := values.filter(func(v): return v >= 0.0)
	if found.is_empty(): return -1.0
	found.sort()
	return found[int(found.size() / 2.0)]

## Pixels [first, last + 1) of magenta along row `fixed` (`horizontal`) or
## column `fixed`, between `from` and `to`; [-1, -1] if none.
func scan(image: Image, fixed: int, from: int, to: int, horizontal: bool) -> Array:
	var hit := func(i: int) -> bool: return magenta(image.get_pixel(i, fixed) if horizontal else image.get_pixel(fixed, i))
	var first := -1
	for i in range(from, to):
		if hit.call(i):
			first = i
			break
	if first < 0: return [-1, -1]
	for i in range(to - 1, first - 1, -1):
		if hit.call(i): return [first, i + 1]
	return [-1, -1]

## `key`'s magenta extent in the window image, logical px: [left, right,
## top, bottom], -1 where none shows. Rows and columns cross the tile's own
## frame and run out to the neighbouring frames (or the window edge), so
## content past its tile, in the gap, counts too.
func tile_content(image: Image, scale: Vector2, key: String, frames: Dictionary) -> Array:
	var f: Array = frames[key]
	var lo := Vector2.ZERO
	var hi := Vector2(image.get_size()) / scale
	for other in frames:
		if other == key: continue
		var o: Array = frames[other]
		if o[2] < f[3] and o[3] > f[2]:
			if o[1] <= f[0]: lo.x = maxf(lo.x, o[1])
			if o[0] >= f[1]: hi.x = minf(hi.x, o[0])
		if o[0] < f[1] and o[1] > f[0]:
			if o[3] <= f[2]: lo.y = maxf(lo.y, o[3])
			if o[2] >= f[3]: hi.y = minf(hi.y, o[2])
	var w := image.get_width()
	var h := image.get_height()
	var x_from := clampi(int(lo.x * scale.x), 0, w)
	var x_to := clampi(int(ceil(hi.x * scale.x)), 0, w)
	var y_from := clampi(int(lo.y * scale.y), 0, h)
	var y_to := clampi(int(ceil(hi.y * scale.y)), 0, h)
	var lefts := []
	var rights := []
	var tops := []
	var bottoms := []
	for t in SAMPLE:
		var row := scan(image, clampi(int(lerpf(f[2], f[3], t) * scale.y), 0, h - 1), x_from, x_to, true)
		lefts.append(row[0] / scale.x if row[0] >= 0 else -1.0)
		rights.append(row[1] / scale.x if row[1] >= 0 else -1.0)
		var column := scan(image, clampi(int(lerpf(f[0], f[1], t) * scale.x), 0, w - 1), y_from, y_to, false)
		tops.append(column[0] / scale.y if column[0] >= 0 else -1.0)
		bottoms.append(column[1] / scale.y if column[1] >= 0 else -1.0)
	return [median(lefts), median(rights), median(tops), median(bottoms)]

## The main rect at the docks' drawn edges, window logical px.
func main_rect(insets: Vector4) -> Rect2:
	var bounds: Rect2 = _space.bounds()
	var rect := Rect2(bounds.position + Vector2(insets.x, insets.z), (bounds.size - Vector2(insets.x + insets.y, insets.z + insets.w)).max(Vector2.ONE))
	var parent: Node = _space.get_parent()
	var xform: Transform2D = parent.get_global_transform_with_canvas() if parent is CanvasItem else Transform2D.IDENTITY
	return xform * rect

func drawn_insets() -> Vector4:
	if is_instance_valid(_space._slide): return _space._slide._visual
	return Vector4.ZERO if _space.panels_hidden else _space._reserved

## A pane's frame as drawn, window logical px: [left, right, top, bottom].
func frame_edges(key: String) -> Array:
	var pane: Control = _view.panes[key]
	var to_window := _view.get_global_transform_with_canvas()
	var a: Vector2 = to_window * _view.view_point(pane.position)
	var b: Vector2 = to_window * _view.view_point(pane.position + pane.size)
	return [a.x, b.x, a.y, b.y]

## The union of the frames: the tiles' outer edges.
func outer(frames: Dictionary) -> Array:
	var edges := [INF, -INF, INF, -INF]
	for key in frames:
		var f: Array = frames[key]
		edges = [minf(edges[0], f[0]), maxf(edges[1], f[1]), minf(edges[2], f[2]), maxf(edges[3], f[3])]
	return edges

func gaps(main: Rect2, edges: Array) -> Array:
	return [edges[0] - main.position.x, main.end.x - edges[1], edges[2] - main.position.y, main.end.y - edges[3]]

func terminals() -> Array:
	return _view.pane_rects.keys().filter(func(key): return _host.is_terminal_pane(key))

func viewport_sizes() -> Dictionary:
	var sizes := {}
	for key in terminals():
		var pair: Dictionary = _host.sessions.get(PaneAddress.id(key), {})
		if not pair.is_empty(): sizes[key] = pair.vp.size
	return sizes

func cyan(color: Color) -> bool:
	return color.g > 0.6 and color.b > 0.6 and color.r < 0.4

## Whether the window shows cyan marker pixels in `key`'s tile, near its
## top-left (MARKER_BAND, rows every 3 and columns every 2 logical px).
func marker_drawn(image: Image, scale: Vector2, f: Array) -> bool:
	var w := image.get_width()
	var h := image.get_height()
	var left: float = f[0]
	var right: float = f[1]
	var top: float = f[2]
	var bottom: float = f[3]
	var y: float = top + 2.0
	while y < minf(bottom, top + MARKER_BAND.y):
		var x: float = left + 2.0
		while x < minf(right, left + MARKER_BAND.x):
			if cyan(image.get_pixel(clampi(int(x * scale.x), 0, w - 1), clampi(int(y * scale.y), 0, h - 1))): return true
			x += 2.0
		y += 3.0
	return false

func rgb(color: Color) -> Array:
	return [snappedf(color.r, .01), snappedf(color.g, .01), snappedf(color.b, .01)]

## Records each scene packet's revision and grid; reads the packet's header
## only, never the commit.
func watch_packets() -> void:
	client.connection.terminal_received.connect(func(id: int, frame: Dictionary, _data: PackedByteArray) -> void:
		if not frame.has("native"): return
		if not _packets.has(id): _packets[id] = []
		_packets[id].append([int(frame.get("revision", -1)), int(frame.get("columns", -1)), int(frame.get("rows", -1))])
		var grid := [int(frame.get("columns", -1)), int(frame.get("rows", -1))]
		if _grids.get(id) != grid: _grid_area[id] = server_area()
		_grids[id] = grid
	)

## Where `key`'s pixels come from this frame: the window's colour at its
## tile's centre, its terminal texture's own centre colour, the packets
## since the last sample, and its subscription and render state.
func terminal_probe(image: Image, scale: Vector2, key: String, frames: Dictionary) -> Dictionary:
	var id := PaneAddress.id(key)
	var f: Array = frames[key]
	var at := Vector2i((Vector2((f[0] + f[1]) / 2.0, (f[2] + f[3]) / 2.0) * scale).floor()).clamp(Vector2i.ZERO, image.get_size() - Vector2i.ONE)
	var probe := {"window": rgb(image.get_pixelv(at)), "packets": _packets.get(id, []),
			"subscribed": id in client.connection.subscriptions, "grid": _grids.get(id, []), "grid_area": _grid_area.get(id, []),
			"term_grid": [], "held": [], "own": [], "vp": [], "render": [], "pane": [],
			"text": false, "marker_drawn": marker_drawn(image, scale, f)}
	_packets.erase(id)
	var pair: Dictionary = _host.sessions.get(id, {})
	if not pair.is_empty() and is_instance_valid(pair.vp):
		var vp: SubViewport = pair.vp
		probe.vp = [vp.size.x, vp.size.y, vp.render_target_update_mode]
		if vp.has_meta("terminal_held_grid"):
			var held: Vector2i = vp.get_meta("terminal_held_grid")
			probe.held = [held.x, held.y]
		var own := vp.get_texture().get_image()
		if own != null and not own.is_empty(): probe.own = rgb(own.get_pixelv(own.get_size() / 2))
	if not pair.is_empty() and is_instance_valid(pair.term):
		probe.render = [pair.term.is_render_active(), pair.term.is_render_snapshot_ready()]
		var grid: Vector2i = pair.term.get_grid_size()
		probe.term_grid = [grid.x, grid.y]
		# The terminal's own content (read-only): the marker it holds.
		probe.text = str(pair.term.get_text(false).get("text", "")).contains(MARKER)
	var pane: Control = _view.panes.get(key)
	if is_instance_valid(pane): probe.pane = [pane.is_visible_in_tree(), snappedf(pane.modulate.a, .01), snappedf(pane.self_modulate.a, .01)]
	return probe

## Why `key` shows no content on `row`: "gone", "terminal" or "composite"
## (the header), with the probe.
func blank_source(row: Dictionary, key: String) -> String:
	if not row.content.has(key) or not row.probes.has(key): return "gone"
	var probe: Dictionary = row.probes[key]
	var own: Array = probe.own
	if own.is_empty(): return "terminal (no texture) %s" % [probe]
	if magenta(Color(own[0], own[1], own[2])): return "composite %s" % [probe]
	return "terminal %s" % [probe]

## Whether `area` is one of `areas`, to half a pixel (claims are Rect2).
func area_in(area: Array, areas: Array) -> bool:
	return areas.any(func(other: Array) -> bool:
		if other.size() != area.size(): return false
		for i in area.size():
			if absf(float(area[i]) - float(other[i])) > .5: return false
		return true
	)

## The grid `probe`'s terminal shows: the held one while it waits, else its own.
func shown_grid(probe: Dictionary) -> Array:
	return probe.held if not probe.held.is_empty() else probe.term_grid

## The areas this window's open claims ask for, [x, y, w, h] each.
func claim_rects() -> Array:
	var backend: RefCounted = _host.session_backend
	var all: Array = [backend]
	if backend.has_method("_area_backends"): all.append_array(backend._area_backends())
	var rects := []
	for b in all:
		if not "claiming" in b: continue
		for id in b.claiming:
			var rect: Rect2 = b.claiming[id].rect
			rects.append([rect.position.x, rect.position.y, rect.size.x, rect.size.y])
	return rects

## How the marker fares on `probe` after `previous`, after the landing on the
## primary screen: "" kept (or not judged), "held" when the terminal lost it
## to a resize snapshot while the window keeps the held grid's last frame
## (its viewport frozen, TerminalViewportUpdates) with the marker drawn, and
## "lost" for anything else: the marker gone from a held frame, from the
## terminal at a resize, or missing from the terminal or window on release.
static func marker_fate(primary: bool, sliding: bool, previous: Dictionary, probe: Dictionary, reflowing: bool) -> String:
	if not primary or sliding: return ""
	var held: Array = probe.get("held", [])
	var vp: Array = probe.get("vp", [])
	if not previous.get("held", []).is_empty() and held.is_empty():
		return "" if probe.get("text", false) and probe.get("marker_drawn", false) else "lost"
	var frozen: bool = not held.is_empty() and held != probe.get("term_grid", []) \
			and vp.size() > 2 and int(vp[2]) == SubViewport.UPDATE_DISABLED
	if frozen and not probe.get("text", true):
		return "held" if probe.get("marker_drawn", false) else "lost"
	if previous.get("text", false) and not probe.get("text", true) and reflowing: return "lost"
	return ""

## `marker_fate` on dedges252's one-expanded-show t1 (frames 23 to 26: the
## resize snapshot at 45 x 17 without the marker while the 76 x 19 frame is
## held, the program's repaint, the release) and on the losses it must catch.
func check_marker_fate() -> void:
	var probe := func(text: bool, drawn: bool, held: Array, grid: Array, mode: int) -> Dictionary:
		return {"text": text, "marker_drawn": drawn, "held": held, "term_grid": grid, "vp": [1568, 888, mode]}
	var still: Dictionary = probe.call(true, true, [76, 19], [76, 19], SubViewport.UPDATE_ALWAYS)
	var snapshot: Dictionary = probe.call(false, true, [76, 19], [45, 17], SubViewport.UPDATE_DISABLED)
	var repaint: Dictionary = probe.call(true, true, [76, 19], [45, 17], SubViewport.UPDATE_DISABLED)
	var released: Dictionary = probe.call(true, true, [], [45, 17], SubViewport.UPDATE_ALWAYS)
	var cases := [
		["held snapshot, marker drawn", true, false, still, snapshot, true, "held"],
		["held snapshot again", true, false, snapshot, snapshot, false, "held"],
		["repaint while held", true, false, snapshot, repaint, true, ""],
		["release after the repaint", true, false, repaint, released, false, ""],
		["held snapshot, marker gone from the window", true, false, still,
				probe.call(false, false, [76, 19], [45, 17], SubViewport.UPDATE_DISABLED), true, "lost"],
		["snapshot drawn though held", true, false, still,
				probe.call(false, true, [76, 19], [45, 17], SubViewport.UPDATE_ALWAYS), true, "lost"],
		["release onto the snapshot", true, false, snapshot,
				probe.call(false, true, [], [45, 17], SubViewport.UPDATE_ALWAYS), false, "lost"],
		["release, marker not drawn", true, false, repaint,
				probe.call(true, false, [], [45, 17], SubViewport.UPDATE_ALWAYS), false, "lost"],
		["unheld resize snapshot", true, false, released,
				probe.call(false, true, [], [40, 17], SubViewport.UPDATE_ALWAYS), true, "lost"],
		["mid-slide", true, true, still, snapshot, true, ""],
		["alternate screen", false, false, still, snapshot, true, ""],
	]
	var wrong := []
	for c in cases:
		var fate: String = marker_fate(c[1], c[2], c[3], c[4], c[5])
		if fate != c[6]: wrong.append("%s: %s, expected %s" % [c[0], fate, c[6]])
	check(wrong.is_empty(), "marker_fate: %d cases (wrong: %s)" % [cases.size(), wrong])

## Prints SLIDE_BLANK for each terminal blank on `frames` (of `rows`, after
## `rest`) and returns "frame key source" for each. A source is followed by
## "after-resize" when that frame's last packet brought a new PTY grid: the
## server's resize snapshot is on screen before the program repainted.
func blank_sources(label: String, rest: Dictionary, rows: Array, frames: Array) -> Array:
	var sources := []
	for n in rows.size():
		var row: Dictionary = rows[n]
		if row.frame not in frames: continue
		var before: Dictionary = rest if n == 0 else rows[n - 1]
		for key in rest.content:
			if row.content.has(key) and not row.content[key].has(-1.0): continue
			var source := blank_source(row, key)
			var packets: Array = row.probes[key].packets if row.probes.has(key) else []
			var wire: Array = before.probes[key].grid if before.probes.has(key) else []
			var resized: bool = not packets.is_empty() and [packets[-1][1], packets[-1][2]] != wire
			var tag: String = " after-resize" if resized else ""
			sources.append("%d %s %s%s" % [row.frame, key, source.get_slice(" ", 0), tag])
			print("SLIDE_BLANK %s frame %d %s%s (%s): %s" % [label, row.frame, key, tag, "sliding" if row.sliding else "landed", source])
	return sources

func sample(label: String, frame: int) -> Dictionary:
	var image := root.get_texture().get_image()
	var scale := Vector2(image.get_size()) / root.get_visible_rect().size
	var main := main_rect(drawn_insets())
	var frames := {}
	for key in terminals(): frames[key] = frame_edges(key)
	var tiles := outer(frames)
	var content := {}
	for key in frames: content[key] = tile_content(image, scale, key, frames)
	var probes := {}
	for key in frames: probes[key] = terminal_probe(image, scale, key, frames)
	var sorted: Array = frames.values()
	sorted.sort_custom(func(a, b): return a[0] < b[0])
	var split_gap: float = sorted[1][0] - sorted[0][1] if sorted.size() == 2 else -1.0
	var world: Node = _host.world
	return {"case": label, "frame": frame, "ms": Time.get_ticks_msec(), "sliding": is_instance_valid(_space._slide), "scale": scale.x,
			"held_any": probes.values().any(func(p): return not p.held.is_empty()), "claim_rects": claim_rects(),
			"main": [main.position.x, main.end.x, main.position.y, main.end.y], "tiles": tiles,
			"tile_gap": gaps(main, tiles), "frames": frames, "content": content, "probes": probes, "split_gap": split_gap,
			"pane_scales": _view.panes.values().filter(func(p): return p.visible).map(func(p): return p.scale.x),
			"viewports": viewport_sizes(), "tile_sliding": _view.tile_slide != null,
			"claims": claim_stamps(), "server_area": server_area(),
			"area": [_view.content_rect().position.x, _view.content_rect().position.y, _view.content_rect().size.x, _view.content_rect().size.y],
			"camera": world.projection_key() if is_instance_valid(world) and world.has_method("projection_key") else null}

## Main View's area as the server holds it for the active tab, [] if unknown.
func server_area() -> Array:
	var backend: RefCounted = _host.session_backend
	if not "connection" in backend or backend.connection == null: return []
	var id: int = _host.workspace_layout.active
	var transport: Object = backend.connection.owners.get(id) if "owners" in backend.connection else backend.connection
	if transport == null or not "topology" in transport: return []
	return transport.topology.get("workspace_state", {}).get("tabs", {}).get(str(id), {}).get("area", [])

## The area claims this window has open, one stamp each (backend, tab, sent
## at). A claim lasts until the owner's topology confirms it, frames later.
func claim_stamps() -> Array:
	var backend: RefCounted = _host.session_backend
	var all: Array = [backend]
	if backend.has_method("_area_backends"): all.append_array(backend._area_backends())
	var stamps := []
	for b in all:
		if not "claiming" in b: continue
		for id in b.claiming: stamps.append([b.get_instance_id(), int(id), int(b.claiming[id].at)])
	return stamps

## Whether a sample misses a terminal or any edge of its content.
func blank_row(row: Dictionary, count: int) -> bool:
	return row.content.size() != count or row.content.values().any(func(c): return c.has(-1.0))

## One Cmd+B slide and its tail; `reverse_at` > 0 presses Cmd+B again on
## that frame, mid-slide.
## Tiles at rest (frames and scale, as JSON) -> {viewports, case} first seen.
var _rest_viewports := {}

func slide_case(label: String, reverse_at := -1) -> bool:
	await RenderingServer.frame_post_draw
	var rest := sample(label, 0)
	if rest.content.values().any(func(c): return c.has(-1.0)):
		check(false, "Cannot judge %s: no magenta terminal at rest %s" % [label, rest.content])
		return false
	trace.append(rest)
	HostActions.run(_host, "ToggleSidePanels")
	if not is_instance_valid(_space._slide):
		check(false, "%s: Cmd+B starts a dock slide" % label)
		return false
	var rows := []
	var frame := 0
	var quiet := 0
	while quiet < TAIL_FRAMES and frame < LIMIT_FRAMES:
		await RenderingServer.frame_post_draw
		frame += 1
		var row := sample(label, frame)
		rows.append(row)
		trace.append(row)
		# Through the landing and every held grid's release.
		quiet = 0 if row.sliding or row.held_any else quiet + 1
		if frame == reverse_at:
			if not row.sliding:
				check(false, "Cannot judge %s: the slide ended before frame %d" % [label, reverse_at])
				return false
			HostActions.run(_host, "ToggleSidePanels")
	check(frame < LIMIT_FRAMES, "%s: the slide ends within %d frames" % [label, LIMIT_FRAMES])
	check(not rows[-1].held_any, "%s: every held grid releases within %d frames (still held at the end: %s)" % [
			label, LIMIT_FRAMES, rows[-1].probes.keys().filter(func(k): return not rows[-1].probes[k].held.is_empty())])
	for i in 4:
		var worst_tile := 0.0
		var tile_frame := -1
		for row in rows:
			var tile: float = row.tile_gap[i] - rest.tile_gap[i]
			if absf(tile) > absf(worst_tile):
				worst_tile = tile
				tile_frame = row.frame
		print("%s %s: outline worst %+.1f px (%+.0f physical) on frame %d" % [label, NAMES[i], worst_tile, worst_tile * float(rest.scale), tile_frame])
		check(absf(worst_tile) <= TILE_PX, "%s: the tiles' %s outline rides the docks' edge (worst %+.1f px, frame %d)" % [label, NAMES[i], worst_tile, tile_frame])
	# A terminal that goes blank (a reflow's clear) or vanishes mid-slide.
	var blank := rows.filter(func(row): return row.sliding and blank_row(row, rest.content.size())).map(func(row): return row.frame)
	var sources := blank_sources(label, rest, rows, blank)
	check(blank.is_empty(), "%s: every terminal shows its content in every frame of the slide (blank on frames %s; %s)" % [label, blank, sources])
	# Each tile's content at rest, before the slide, sets its insets and its
	# grid's span. Mid-slide each grid keeps that size at 1x: anchored at its
	# tile's left/top, it ends at that span or where the shown tile clips it
	# (the tile's background beyond it while a tile grows).
	for key in rest.content:
		var rc: Array = rest.content[key]
		var rf: Array = rest.frames[key]
		var inset := [rc[0] - rf[0], rf[1] - rc[1], rc[2] - rf[2], rf[3] - rc[3]]
		var span := [rc[1] - rc[0], rc[3] - rc[2]]
		for i in 4:
			var worst := 0.0
			var worst_frame := -1
			for row in rows:
				# The landing resize: content then fits the final layout.
				if not row.sliding or not row.content.has(key) or row.content[key].has(-1.0): continue
				var c: Array = row.content[key]
				var f: Array = row.frames[key]
				var error: float
				if i == 0 or i == 2:
					error = (c[i] - f[i]) - inset[i]
				else:
					error = c[i] - minf(c[i - 1] + span[0 if i == 1 else 1], f[i] - inset[i])
				if absf(error) > absf(worst):
					worst = error
					worst_frame = row.frame
			print("%s %s %s: content worst %+.1f px on frame %d" % [label, key, NAMES[i], worst, worst_frame])
			check(absf(worst) <= EDGE_PX, "%s: %s's %s content stays 1x, anchored and clipped to its tile (worst %+.1f px, frame %d)" % [label, key, NAMES[i], worst, worst_frame])
	var camera_moved := rows.filter(func(row): return row.camera != rest.camera).map(func(row): return row.frame)
	check(rest.camera == null or camera_moved.is_empty(), "%s: the camera stays put (moved on frames %s)" % [label, camera_moved])
	var scaled := rows.filter(func(row): return row.pane_scales.any(func(s): return not is_equal_approx(s, 1.0))).map(func(row): return row.frame)
	check(scaled.is_empty(), "%s: no pane is scaled (frames %s)" % [label, scaled])
	var resizes := 0
	for n in rows.size():
		var before: Dictionary = rest.viewports if n == 0 else rows[n - 1].viewports
		if rows[n].viewports != before: resizes += 1
	var mid_slide := []
	for n in rows.size():
		var before: Dictionary = rest.viewports if n == 0 else rows[n - 1].viewports
		if rows[n].sliding and rows[n].viewports != before: mid_slide.append(rows[n].frame)
	check(resizes <= 1, "%s: terminals resize in at most one frame (%d)" % [label, resizes])
	# The same tiles at rest have the same terminal viewports, however the
	# slide that laid them out went.
	for row: Dictionary in [rest, rows[-1]]:
		var layout := JSON.stringify([row.frames, row.scale])
		if not _rest_viewports.has(layout): _rest_viewports[layout] = {"viewports": row.viewports, "case": label}
		else:
			var seen: Dictionary = _rest_viewports[layout]
			check(row.viewports == seen.viewports, "%s: the same tiles rest at the same terminal sizes (frame %d: %s; %s: %s)" % [label, row.frame, row.viewports, seen.case, seen.viewports])
	check(mid_slide.is_empty(), "%s: no terminal resizes mid-slide (frames %s)" % [label, mid_slide])
	# The owner resizes the PTYs for a claimed area: only the landing claims.
	var claimed := func(row: Dictionary) -> bool: return row.claims.any(func(c): return c not in rest.claims)
	var mid_claims := rows.filter(func(row): return row.tile_sliding and claimed.call(row)).map(func(row): return row.frame)
	check(mid_claims.is_empty(), "%s: no area claim goes out mid-slide (frames %s)" % [label, mid_claims])
	# Mid-slide the server's area is the rest's or one claimed before the
	# slide: no new area edit goes out early.
	var early_areas := []
	var previous_area: Array = rest.server_area
	for row in rows:
		if row.sliding and row.server_area != previous_area and not claimed.call(row):
			print("SLIDE_AREA %s frame %d: the server's area %s -> %s with no new claim (open at rest: %s)" % [
					label, row.frame, previous_area, row.server_area, rest.claim_rects])
		if row.sliding and not area_in(row.server_area, [rest.server_area] + rest.claim_rects):
			early_areas.append("%d %s" % [row.frame, row.server_area])
		previous_area = row.server_area
	check(early_areas.is_empty(), "%s: mid-slide the server's area stays the rest's %s or one claimed before the slide %s (frames %s)" % [
			label, rest.server_area, rest.claim_rects, early_areas])
	# The landing: the first row with no slide; later claims are its own.
	var landing := rows.size()
	for n in rows.size():
		if not rows[n].sliding:
			landing = n
			break
	var landing_claim := rows.size()
	for n in rows.size():
		if claimed.call(rows[n]):
			landing_claim = n
			break
	for key in rest.probes:
		var at_rest: Dictionary = rest.probes[key]
		# Wire grid changes: one due at rest (a claim open, or the area moved
		# since this terminal's last resize), then one after the landing claim.
		var due: bool = not rest.claims.is_empty() or (not at_rest.grid_area.is_empty() and at_rest.grid_area != rest.server_area)
		var before_claim := []
		var after_claim := []
		var wire: Array = at_rest.grid
		for n in rows.size():
			var probe: Dictionary = rows[n].probes.get(key, {})
			if probe.is_empty() or probe.grid == wire: continue
			var change: String = "%d %s->%s" % [rows[n].frame, wire, probe.grid]
			if n >= landing_claim: after_claim.append(change)
			else: before_claim.append(change)
			wire = probe.grid
		check(before_claim.size() <= (1 if due else 0) and after_claim.size() <= 1,
				"%s: %s's PTY grid changes only as claimed (due at rest %s; before the landing claim %s, after it %s)" % [
				label, key, due, before_claim, after_claim])
		# The shown grid stays the rest's mid-slide; a held terminal at another
		# grid draws no frame.
		var regrid := []
		var drawn := []
		for row in rows:
			var probe: Dictionary = row.probes.get(key, {})
			if probe.is_empty(): continue
			if row.sliding and shown_grid(probe) != shown_grid(at_rest):
				regrid.append("%d %s" % [row.frame, shown_grid(probe)])
			if not probe.held.is_empty() and probe.term_grid != probe.held and not probe.vp.is_empty() \
					and int(probe.vp[2]) != SubViewport.UPDATE_DISABLED:
				drawn.append(row.frame)
		check(regrid.is_empty(), "%s: %s shows its rest grid %s through the slide (frames %s)" % [label, key, shown_grid(at_rest), regrid])
		check(drawn.is_empty(), "%s: %s, held at another grid, draws no frame (frames %s)" % [label, key, drawn])
		# One visible resize, after the landing, at the owner's grid.
		var shown := [shown_grid(at_rest)]
		for row in rows:
			if row.probes.has(key) and shown_grid(row.probes[key]) != shown[-1]: shown.append(shown_grid(row.probes[key]))
		var end: Dictionary = rows[-1].probes.get(key, {})
		check(shown.size() <= 2, "%s: %s's shown grid changes once at most (%s)" % [label, key, shown])
		check(not end.is_empty() and end.held.is_empty() and end.term_grid == end.grid,
				"%s: %s ends released at the owner's grid (%s)" % [label, key, end])
		# The hold's delay after the landing.
		var held_at := -1
		var released_at := -1
		for n in rows.size():
			var probe: Dictionary = rows[n].probes.get(key, {})
			if not probe.is_empty() and not probe.held.is_empty(): held_at = n
			elif held_at >= 0 and released_at < 0 and n > held_at: released_at = n
		if held_at >= 0 and landing < rows.size():
			var delay: int = int(rows[released_at].ms if released_at >= 0 else rows[-1].ms) - int(rows[landing].ms)
			print("SLIDE_HOLD %s %s: landed on frame %d, released on frame %d, %d ms after the landing" % [
					label, key, rows[landing].frame, rows[released_at].frame if released_at >= 0 else -1, delay])
			check(released_at >= 0 and delay <= SlideGridHold.TIMEOUT_MSEC + HOLD_SLACK_MSEC,
					"%s: %s's held grid releases within %d ms of the landing (%d ms)" % [label, key, SlideGridHold.TIMEOUT_MSEC + HOLD_SLACK_MSEC, delay])
	# Drawable text never disappears: in every frame, at rest, mid-slide and
	# through the release, text the terminal holds shows in the window.
	var lost_text := []
	for row in [rest] + rows:
		for key in row.probes:
			if row.probes[key].text and not row.probes[key].marker_drawn: lost_text.append("%d %s" % [row.frame, key])
	check(lost_text.is_empty(), "%s: text each terminal holds (%s) shows in every frame (missing on %s)" % [label, MARKER, lost_text])
	# No blank frame from the landing through the release either.
	var landing_blank := rows.filter(func(row): return not row.sliding and blank_row(row, rest.content.size())).map(func(row): return row.frame)
	var landing_sources := blank_sources(label, rest, rows, landing_blank)
	# The primary screen reflows on a resize: the server's resize snapshot may
	# show it cleared until the program's next packet. That alone is allowed
	# there (SLIDE_REFLOW); the alternate screen does not reflow, so it never is.
	var reflowing := {}
	var unexplained := []
	# The marker the terminal held vanishing from it at a resize or as its
	# hold hands over: the resize snapshot (or a clear split from its draw)
	# shown instead of the program's repaint (ResizeRepaint), never allowed.
	var marker_lost := []
	for n in rows.size():
		var row: Dictionary = rows[n]
		var before: Dictionary = rest if n == 0 else rows[n - 1]
		for key in rest.content:
			var probe: Dictionary = row.probes.get(key, {})
			var packets: Array = probe.get("packets", [])
			if not packets.is_empty():
				var wire: Array = before.probes[key].grid if before.probes.has(key) else []
				reflowing[key] = [packets[-1][1], packets[-1][2]] != wire
			var previous: Dictionary = before.probes.get(key, {})
			var handing_over: bool = not previous.get("held", []).is_empty() and probe.get("held", []).is_empty()
			var fate := marker_fate(_screen == "primary", row.sliding, previous, probe, reflowing.get(key, false))
			if fate == "held":
				print("SLIDE_MARKER_HELD %s frame %d %s: the resize snapshot lacks %s; the window keeps the held %s frame, marker drawn" % [
						label, row.frame, key, MARKER, probe.get("held", [])])
			elif fate == "lost":
				marker_lost.append("%d %s" % [row.frame, key])
				print("SLIDE_MARKER_LOST %s frame %d %s: the terminal held %s on frame %d and not now (%s)" % [
						label, row.frame, key, MARKER, before.frame, "hand-over" if handing_over else "resize snapshot"])
			if row.frame not in landing_blank or (row.content.has(key) and not row.content[key].has(-1.0)): continue
			var own_blank: bool = blank_source(row, key).begins_with("terminal ")
			# Text the terminal holds must show; a reflow may clear only what
			# it no longer holds, or the background of erased cells.
			var held_text: bool = probe.get("text", false)
			var text_shown: bool = probe.get("marker_drawn", false)
			var reflow: bool = _screen == "primary" and reflowing.get(key, false) and own_blank and (text_shown or not held_text)
			print("SLIDE_LANDING_BLANK %s frame %d %s: %s screen, terminal holds the marker %s, window draws it %s, resize snapshot %s -> %s" % [
					label, row.frame, key, _screen, held_text, text_shown, reflowing.get(key, false),
					"primary reflow" if reflow else "real blank"])
			if reflow and "%d %s" % [row.frame, key] in marker_lost: reflow = false
			if reflow:
				print("SLIDE_REFLOW %s frame %d %s: the primary screen's resize snapshot, before the program repainted" % [label, row.frame, key])
			else:
				unexplained.append("%d %s" % [row.frame, key])
	check(unexplained.is_empty(), "%s: every terminal shows its content after the landing, through the release (%s screen; blank %s; %s)" % [
			label, _screen, unexplained, landing_sources])
	check(marker_lost.is_empty(), "%s: no terminal loses its %s at a resize or hand-over after the landing (frames %s)" % [label, MARKER, marker_lost])
	if reverse_at > 0:
		var end: Dictionary = rows[-1]
		var claims := rows.filter(func(row): return claimed.call(row)).map(func(row): return row.frame)
		check(claims.is_empty(), "%s: landing where it began claims nothing (frames %s)" % [label, claims])
		check(resizes == 0, "%s: no terminal resizes at all (%d)" % [label, resizes])
		check(end.area == rest.area, "%s: Main View's area ends as it began (%s, was %s)" % [label, end.area, rest.area])
		check(end.server_area == rest.server_area, "%s: the server's area ends as it began (%s, was %s)" % [label, end.server_area, rest.server_area])
	if rest.split_gap >= 0.0:
		var worst_gap := 0.0
		for row in rows:
			if row.split_gap >= 0.0 and absf(row.split_gap - rest.split_gap) > absf(worst_gap): worst_gap = row.split_gap - rest.split_gap
		check(absf(worst_gap) <= GAP_PX, "%s: the gap between the tiles keeps its width (worst %+.1f px)" % [label, worst_gap])
	return true

func finish(code: int) -> void:
	if not evidence.is_empty():
		FileAccess.open(evidence.path_join("dock-slide-edges.json"), FileAccess.WRITE).store_string(JSON.stringify(trace, "  "))
	if is_instance_valid(client): client.queue_free()
	await process_frame
	await process_frame
	quit(code)

func cannot_judge(problem: String) -> void:
	check(false, "Cannot judge: " + problem)
	await finish(2)

## Repaint every terminal magenta every 50 ms, so a resize's new cells are
## too, with MARKER in cyan on row 3 from column 3: text the terminal holds
## (get_text) and must draw.
## On the primary screen (the shell's own), or with `alternate` on the
## alternate screen, as a full-screen app draws: Ctrl+C stops a loop already
## running, and DECSET 1049 switches before the loop.
func paint_terminals(alternate := false) -> void:
	# The marker goes in as two printf arguments, so the echoed command line
	# never holds it.
	var loop: String = "while :; do printf '\\033[48;2;255;0;255m\\033[2J\\033[3;3H\\033[38;2;0;255;255m%%s%%s\\033[39m' %s %s; sleep 0.05; done\r" % [
			MARKER.substr(0, 3), MARKER.substr(3)]
	if alternate:
		for key in terminals(): client.connection.send_input(PaneAddress.id(key), "\u0003".to_utf8_buffer())
		await create_timer(0.3).timeout
	for key in terminals():
		var command: String = "printf '\\033[?1049h'; " + loop if alternate else "clear; " + loop
		client.connection.send_input(PaneAddress.id(key), command.to_utf8_buffer())
	_screen = "alternate" if alternate else "primary"
	await create_timer(1.0).timeout

## Waits (at most `seconds`) until no area claim is open, no grid is held
## and no terminal's PTY grid has changed for 30 frames.
func grids_settle(seconds := 5.0) -> bool:
	var quiet := 0
	var grids: Dictionary = _grids.duplicate(true)
	var deadline := Time.get_ticks_msec() + int(seconds * 1000.0)
	while quiet < 30 and Time.get_ticks_msec() < deadline:
		await RenderingServer.frame_post_draw
		var held: bool = terminals().any(func(key):
			var pair: Dictionary = _host.sessions.get(PaneAddress.id(key), {})
			return not pair.is_empty() and is_instance_valid(pair.vp) and pair.vp.has_meta("terminal_held_grid")
		)
		quiet = quiet + 1 if claim_stamps().is_empty() and _grids == grids and not held else 0
		grids = _grids.duplicate(true)
	return quiet >= 30

## Hide, then show the docks, at the left sidebar's current width.
func both_ways(layout: String) -> bool:
	var width := "rail" if _space._reserved.x <= 64.0 else "expanded"
	for way in ["hide", "show"]:
		if not await slide_case("%s-%s-%s" % [layout, width, way]):
			return false
		await until(func(): return not is_instance_valid(_space._slide))
		await create_timer(1.0).timeout
	return true

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1" or DisplayServer.get_name() == "headless":
		printerr("Requires a windowed renderer and an isolated session-effects fixture")
		quit(2)
		return
	client = preload("res://scenes/SharedWorkspace.gd").new()
	var plugin := OS.get_environment("GRAFFITTY_GRAPH_SLIDE_PLUGIN")
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session"] + (["--plugin=" + plugin] if not plugin.is_empty() else []))
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		await cannot_judge("the fixture attaches")
		return
	_host = client.host
	_view = _host.workspace_view
	_space = ListDockSpace.for_window(_host.get_window())
	if terminals().size() != 1:
		await cannot_judge("one terminal pane, found %s" % [terminals()])
		return
	if _space.panels_hidden:
		HostActions.run(_host, "ToggleSidePanels")
	if _space._reserved == Vector4.ZERO:
		HostActions.run(_host, "OpenPanel", {"name": "sessions"})
	await until(func(): return not is_instance_valid(_space._slide) and _space._reserved != Vector4.ZERO)
	var group: Dictionary = _host.workspace_layout.tab(_host.workspace_layout.active)
	if not group.get("tree", {}).get("tiling", false): _view.toggle_tiling()
	await create_timer(1.0).timeout
	if _view.overview or _view.uses_navigation_camera():
		await cannot_judge("not in Main View")
		return
	if _space._reserved.x <= 0.0:
		await cannot_judge("no left dock to fold: %s" % _space._reserved)
		return
	check_marker_fate()
	watch_packets()
	await paint_terminals()
	# One tile, at both sidebar widths.
	for fold in 2:
		if not await both_ways("one"):
			await finish(2)
			return
		_space.toggle_fold("left")
		await until(func(): return not is_instance_valid(_space._slide))
		await create_timer(1.0).timeout
	# Two side-by-side tiles, at both widths.
	_view.split_window("h")
	if not await until(func(): return terminals().size() == 2):
		await cannot_judge("a second tile")
		return
	await create_timer(1.0).timeout
	await paint_terminals()
	for fold in 2:
		if not await both_ways("split"):
			await finish(2)
			return
		_space.toggle_fold("left")
		await until(func(): return not is_instance_valid(_space._slide))
		await create_timer(1.0).timeout
	# Expanded Main View: Cmd+B shows the docks, and again on frame 5, before
	# the landing would claim the area, hides them.
	if _space._reserved.x <= 64.0:
		_space.toggle_fold("left")
		await until(func(): return not is_instance_valid(_space._slide))
	# As a user toggles: Cmd+B right after the unfold, its claim still open.
	if not await slide_case("split-expanded-fold-then-hide"):
		await finish(2)
		return
	await until(func(): return not is_instance_valid(_space._slide) and _space.panels_hidden)
	HostActions.run(_host, "ToggleSidePanels")
	await until(func(): return not is_instance_valid(_space._slide) and not _space.panels_hidden)
	# Settled: no claim open and the PTY grids still for half a second.
	if not await grids_settle():
		await cannot_judge("the area claims and PTY grids settle before split-expanded-hide-again")
		return
	if not await slide_case("split-expanded-hide-again"):
		await finish(2)
		return
	await until(func(): return not is_instance_valid(_space._slide) and _space.panels_hidden)
	await create_timer(1.0).timeout
	if not await slide_case("split-expanded-show-reversed", 5):
		await finish(2)
		return
	# A full-screen app: the same expanded cases on the alternate screen,
	# where nothing reflows, so no frame may show it cleared.
	await until(func(): return not is_instance_valid(_space._slide) and _space.panels_hidden)
	await paint_terminals(true)
	if not await grids_settle():
		await cannot_judge("the alternate screen's grids settle")
		return
	for way in ["show", "hide"]:
		if not await slide_case("alt-split-expanded-" + way):
			await finish(2)
			return
		await until(func(): return not is_instance_valid(_space._slide))
		if not await grids_settle():
			await cannot_judge("the area claims and PTY grids settle after alt-split-expanded-" + way)
			return
	# As a user toggles: docks shown with the rail, unfold, Cmd+B at once.
	HostActions.run(_host, "ToggleSidePanels")
	await until(func(): return not is_instance_valid(_space._slide) and not _space.panels_hidden)
	if _space._reserved.x > 64.0:
		_space.toggle_fold("left")
		await until(func(): return not is_instance_valid(_space._slide))
	if not await grids_settle():
		await cannot_judge("the rail's claim and grids settle before alt-split-expanded-fold-then-hide")
		return
	_space.toggle_fold("left")
	await until(func(): return not is_instance_valid(_space._slide))
	if _space._reserved.x <= 64.0:
		await cannot_judge("the sidebar unfolds before alt-split-expanded-fold-then-hide: %s" % _space._reserved)
		return
	if not await slide_case("alt-split-expanded-fold-then-hide"):
		await finish(2)
		return
	await finish(0 if failures.is_empty() else 1)
