extends Node2D
## Established links and selection glow live on the canvas, before the panes.
## Input/editing chrome stays in AgentGraphOverlay's screen-space layer.
var overlay: Control
var unproject: Callable
var frozen := false
var include_selection := true
var markers_only := false
var sockets_only := false
var sheet_coordinates := false
var draw_count := 0
var commands: Array = []
var selection_commands: Array = []
var _wire_entries := {}
var _used_entries := {}
var _ribbon_styles: Array = []
var _ribbon_texture: ImageTexture

# Batch by source so LivePaneDrag can carry a pane's outgoing wires together.
var _batches := {}
var _dirty_sources := {}
var _snapshot_strokes := {}
var _wire_lengths := [PackedFloat32Array(), PackedFloat32Array()]
var _connected := 1.0
var marker_fraction := 0.0
var _marker_thresholds := PackedFloat32Array()
var _threshold_command_count := -1
var _visible_count := -1
var _threshold_rebuilds := 0
var _first_failure_fraction := INF
var marker_redraw_requests := 0

func _sync_marker_thresholds() -> void:
	if _threshold_command_count == commands.size(): return
	_threshold_command_count = commands.size()
	var unique := {}
	_first_failure_fraction = INF
	for command in commands:
		if command.size() >= 3:
			unique[float(command[2])] = true
			if command[0] == &"_draw_failure_trail":
				_first_failure_fraction = minf(_first_failure_fraction, float(command[2]))
	var sorted := PackedFloat32Array()
	sorted.resize(unique.size())
	var idx := 0
	for key in unique:
		sorted[idx] = key
		idx += 1
	sorted.sort()
	_marker_thresholds = sorted
	_threshold_rebuilds += 1

func _visible_bucket(value: float) -> int:
	if value <= 0.0 or commands.is_empty(): return 0
	_sync_marker_thresholds()
	return _marker_thresholds.bsearch(value, false)

# Clip retained strokes by distance from their output. Marker commands refer
# to the same normalized path, including when retirement reverses an arrival.
# Redraw when a marker appears or disappears, or a visible trail changes length.
func set_connected(value: float) -> bool:
	value = clampf(value, 0.0, 1.0)
	if _connected == value: return false
	if _visible_count < 0 or _threshold_command_count != commands.size():
		_visible_count = _visible_bucket(_connected)
	_connected = value
	for batch in _batches.values():
		batch.material.set_shader_parameter("connected", value)
	# Live wires keep each path's arrows and ribbons in retained entries,
	# which clip their own commands and redraw only when that changes.
	if not frozen:
		for record in _wire_entries.values():
			if is_instance_valid(record.layer): record.layer.set_connected(value)
	# A live marker layer clips while it draws (_paint), so it redraws.
	if not frozen and markers_only:
		queue_redraw()
		return true
	var next_visible := _visible_bucket(value)
	if next_visible != _visible_count or value >= _first_failure_fraction:
		_visible_count = next_visible
		marker_redraw_requests += 1
		queue_redraw()
	return true

var _zoom := 1.0
var _instances := PackedFloat32Array()
var _strips := {}

# GraphStroke reads raw sRGB stroke colors; an HDR 2D viewport expects linear.
func _linear_output() -> bool:
	return is_inside_tree() and get_viewport().use_hdr_2d

func _sync_color_space() -> void:
	var linear := _linear_output()
	for batch in _batches.values():
		if batch.material.get_shader_parameter("linear_output") != linear:
			batch.material.set_shader_parameter("linear_output", linear)

func set_wire_zoom(value: float) -> void:
	if value == _zoom: return
	_zoom = value
	for batch in _batches.values():
		batch.material.set_shader_parameter("zoom", value)

static func _pattern_code(pattern: String) -> int:
	return 2 if pattern == "dotted" else 1 if pattern == "dashed" else 0

func stroke(entry: Node2D, path: PackedVector2Array, cubic: PackedVector2Array, color: Color, width: float, pattern: String) -> void:
	var records: PackedFloat32Array = preload("res://scenes/GraphLinkGeometry.gd")._core().wire_instances(
		path, cubic, color, width, _pattern_code(pattern))
	if frozen:
		# A snapshot moves together. Keep its shader and curve data independent
		# of changes to the live graph while the two sessions overlap.
		if records.is_empty(): return
		if _snapshot_strokes.is_empty(): _snapshot_strokes["snapshot"] = [PackedFloat32Array(), PackedFloat32Array()]
		var kind := 1 if records[15] < 0.0 else 0
		var total := records[-6] + absf(records[-5])
		for i in range(0, records.size(), 20):
			_wire_lengths[kind].append(total)
		_snapshot_strokes["snapshot"][kind].append_array(records)
		_dirty_sources["snapshot"] = true
		return
	entry._instances = records
	_dirty_sources[entry.get_meta(&"wire_pane")] = true

func _flush_strokes() -> void:
	if _dirty_sources.is_empty(): return
	var groups := _snapshot_strokes if frozen else {}
	for record in _wire_entries.values():
		var entry: Node2D = record.layer
		var pane: String = entry.get_meta(&"wire_pane")
		if not _dirty_sources.has(pane) or entry._instances.is_empty(): continue
		if not groups.has(pane): groups[pane] = [PackedFloat32Array(), PackedFloat32Array()]
		var kind := 1 if entry._instances[15] < 0.0 else 0
		groups[pane][kind].append_array(entry._instances)
	for pane in _dirty_sources:
		if _batches.has(pane):
			_batches[pane].queue_free()
			_batches.erase(pane)
		if not groups.has(pane): continue
		var batch: Node2D = get_script().new()
		batch.frozen = true
		batch.set_meta(&"wire_pane", pane)
		var shader := ShaderMaterial.new()
		shader.shader = preload("res://scenes/GraphStroke.gdshader")
		shader.set_shader_parameter("zoom", _zoom)
		shader.set_shader_parameter("connected", _connected)
		shader.set_shader_parameter("linear_output", _linear_output())
		var data: PackedFloat32Array = groups[pane][0]
		var curves := data.size() / 20
		data.append_array(groups[pane][1])
		shader.set_shader_parameter("curve_count", curves)
		var count := data.size() / 20
		var columns := mini(count, 256)
		var rows := ceili(count / 256.0)
		data.resize(rows * columns * 20)
		var image := Image.create_from_data(columns * 5, rows, false, Image.FORMAT_RGBAF, data.to_byte_array())
		shader.set_shader_parameter("strokes", ImageTexture.create_from_image(image))
		batch.material = shader
		if curves > 0: _add_strip(batch, data, 0, curves, false)
		if count > curves: _add_strip(batch, data, curves, count - curves, true)
		add_child(batch)
		move_child(batch, 0)
		_batches[pane] = batch
	_dirty_sources.clear()
	_snapshot_strokes.clear()
	_wire_lengths = [PackedFloat32Array(), PackedFloat32Array()]

# VERTEX.x is t for cubics and 2 + t for straight segments.
func _add_strip(batch: Node2D, data: PackedFloat32Array, first: int, count: int, linear: bool) -> void:
	if not _strips.has(linear):
		var strip := ArrayMesh.new()
		var vertices := PackedVector2Array()
		var steps := 1 if linear else 30
		for i in steps + 1:
			var t := float(i) / steps + (2.0 if linear else 0.0)
			vertices.append(Vector2(t, -1))
			vertices.append(Vector2(t, 1))
		var arrays := []
		arrays.resize(Mesh.ARRAY_MAX)
		arrays[Mesh.ARRAY_VERTEX] = vertices
		strip.add_surface_from_arrays(Mesh.PRIMITIVE_TRIANGLE_STRIP, arrays)
		_strips[linear] = strip
	var mesh := MultiMesh.new()
	mesh.transform_format = MultiMesh.TRANSFORM_2D
	mesh.mesh = _strips[linear]
	mesh.use_custom_data = frozen
	mesh.instance_count = count
	var bounds := Rect2(Vector2(data[first * 20], data[first * 20 + 1]), Vector2.ZERO)
	for i in count:
		mesh.set_instance_transform_2d(i, Transform2D.IDENTITY)
		if frozen:
			mesh.set_instance_custom_data(i, Color(_wire_lengths[1 if linear else 0][i], 0, 0, 0))
		var start := (first + i) * 20
		for j in range(start, start + 8, 2):
			bounds = bounds.expand(Vector2(data[j], data[j + 1]))
	bounds = bounds.grow(128)
	mesh.custom_aabb = AABB(Vector3(bounds.position.x, bounds.position.y, -1), Vector3(bounds.size.x, bounds.size.y, 2))
	batch.commands.append([&"draw_multimesh", [mesh, null]])

# Each wire is its own retained canvas item. A pane drag updates only changed
# entries; untouched wires keep their GPU draw commands (including dotted ones).
func begin_wires() -> void:
	_used_entries.clear()

func wire_entry(key: String, signature: Array, pane := "") -> Node2D:
	if frozen: return self
	_used_entries[key] = true
	if _wire_entries.has(key):
		var old: Node2D = _wire_entries[key].layer
		if _wire_entries[key].signature == signature and old.get_meta(&"wire_pane") == pane: return null
		if not old._instances.is_empty():
			_dirty_sources[old.get_meta(&"wire_pane")] = true
			old._instances.clear()
		old.set_meta(&"wire_pane", pane)
	if not _wire_entries.has(key):
		var layer: Node2D = get_script().new()
		layer.set_meta(&"wire_pane", pane)
		layer.frozen = true
		layer.sheet_coordinates = sheet_coordinates
		layer.unproject = unproject
		# A wire routed mid-arrival shows the same drawn part as the others.
		layer._connected = _connected
		add_child(layer)
		_wire_entries[key] = {"layer": layer, "signature": []}
	var entry: Dictionary = _wire_entries[key]
	entry.signature = signature.duplicate(true)
	entry.layer.commands.clear()
	entry.layer.queue_redraw()
	return entry.layer

func end_wires() -> void:
	if frozen:
		_flush_strokes()
		return
	for key in _wire_entries.keys():
		if not _used_entries.has(key):
			var old: Node2D = _wire_entries[key].layer
			if not old._instances.is_empty(): _dirty_sources[old.get_meta(&"wire_pane")] = true
			old.queue_free()
			_wire_entries.erase(key)
	_flush_strokes()

func project_stems(project: Callable, dim: Callable) -> void:
	if frozen or not project.is_valid(): return
	for key in _wire_entries:
		if not str(key).begins_with("stem:"): continue
		var entry: Dictionary = _wire_entries[key]
		var path: PackedVector2Array = entry.signature[0]
		entry.layer.modulate.a = dim.call(project.call(path[0]), project.call(path[-1]))

func wire_draw_count() -> int:
	var count := 0
	for entry in _wire_entries.values(): count += entry.layer.draw_count
	return count

# Record already-unprojected geometry before a tab changes the live graph.
func still_copy(with_selection := true, with_markers := false) -> Node2D:
	var copy := get_script().new() as Node2D
	copy.unproject = unproject
	copy.frozen = true
	copy.include_selection = with_selection
	copy.sheet_coordinates = sheet_coordinates
	copy.set_wire_zoom(_zoom)
	if is_instance_valid(overlay):
		if not markers_only: overlay.draw_established_links(copy)
		if markers_only or with_markers:
			copy.sheet_coordinates = false
			overlay.draw_markers(copy)
	copy._sync_marker_thresholds()
	return copy

## Whether painters must tag each marker's path fraction (marker_fraction):
## a still copy, or a live layer drawing only part of each path (a Push/Pull
## arrival). A fully drawn live layer skips the route lookups.
func clips_markers() -> bool:
	return frozen or _connected < 1.0


## A live paint shows when its path fraction is within the drawn part.
func _live_paint_visible() -> bool:
	return _connected >= 1.0 or (_connected > 0.0 and marker_fraction <= _connected)


func _paint(method: StringName, args: Array) -> void:
	if frozen:
		_threshold_command_count = -1
		_visible_count = -1
		commands.append([method, args, marker_fraction])
	else:
		# Only the marker layer redraws as the drawn part grows (set_connected).
		if markers_only and not _live_paint_visible(): return
		if method == &"draw_style_box":
			selection_commands.append([method, [args[0].duplicate(), args[1]]])
		callv(method, args)


func _draw() -> void:
	var profiled_started := Time.get_ticks_usec()
	_draw_body()
	preload("res://graffitty/frame_profile.gd").add("GraphWireLayer._draw", Time.get_ticks_usec() - profiled_started)


func _command_visible(command: Array) -> bool:
	return command.size() < 3 or (_connected > 0.0 and float(command[2]) <= _connected)


func _draw_body() -> void:
	draw_count += 1
	_sync_color_space()
	if frozen:
		for command in commands:
			if _command_visible(command):
				callv(command[0], command[1])
	else:
		selection_commands.clear()
		marker_fraction = 0.0
		if is_instance_valid(overlay):
			if sockets_only: overlay.draw_sockets(self)
			elif markers_only: overlay.draw_markers(self)
			else: overlay.draw_established_links(self)

func point(value: Vector2) -> Vector2:
	return unproject.call(value) if not sheet_coordinates and unproject.is_valid() else value

func points(values: PackedVector2Array) -> PackedVector2Array:
	if sheet_coordinates: return values
	var result := PackedVector2Array()
	for value in values: result.append(point(value))
	return result

func local_width(at: Vector2, width: float) -> float:
	return maxf(0.01, point(at).distance_to(point(at + Vector2(width, 0))))

## Pane decorations already use sheet coordinates; preserve their full shape.
func sheet_style_box(style: StyleBox, rect: Rect2) -> void:
	_paint("draw_style_box", [style.duplicate() if frozen else style, rect])

## Captured trails change length even between two marker thresholds.
func _draw_failure_trail(route: PackedVector2Array, color: Color, width: float) -> void:
	var shown := route if _connected >= 1.0 else SceneGeometry.revealed_path(route, _connected)
	if shown.size() >= 2: draw_polyline(shown, color, width, true)


## Both the marker center and the optional removed wire are already on the sheet.
func sheet_failure(center: Vector2, unit: float, alpha: float, removed_wire: PackedVector2Array) -> void:
	if removed_wire.size() >= 2:
		_paint("_draw_failure_trail", [removed_wire, Color(1.0, 0.45, 0.45, 0.15 * alpha), unit])
	for diagonal: Vector2 in [Vector2(4, 4) * unit, Vector2(4, -4) * unit]:
		_paint("draw_line", [center - diagonal, center + diagonal, Color("14212a"), 4.5 * unit, true])
		_paint("draw_line", [center - diagonal, center + diagonal, Color("ff8585", alpha), 2.0 * unit, true])


func polyline(values: PackedVector2Array, color: Color, width := 1.0, antialiased := true) -> void:
	if values.size() < 2: return
	_paint("draw_polyline", [points(values), color, local_width(values[values.size() / 2], width), antialiased])

# One route, with a repeating texture carrying every member's color and style.
# No parallel offset paths or per-member path finding are needed.
func patterned_ribbon(values: PackedVector2Array, styles: Array, width: float, pattern_scale: float) -> void:
	if values.size() < 2 or styles.is_empty(): return
	var core := preload("res://scenes/GraphLinkGeometry.gd")._core()
	if _ribbon_styles != styles:
		# Preserve Image.set_pixel's exact RGBA8 conversion once per member.
		var palette := Image.create(styles.size(), 1, false, Image.FORMAT_RGBA8)
		var patterns := PackedByteArray()
		for member in styles.size():
			palette.set_pixel(member, 0, styles[member][0])
			patterns.append(_pattern_code(styles[member][1]))
		var image: Image = core.ribbon_image(palette.get_data(), patterns)
		_ribbon_texture = ImageTexture.create_from_image(image)
		_ribbon_styles = styles.duplicate(true)
	texture_repeat = CanvasItem.TEXTURE_REPEAT_ENABLED
	var path := points(values)
	var total := 0.0
	for i in range(1, values.size()): total += values[i].distance_to(values[i - 1])
	var period: float = core.ribbon_period(total, styles.size(), pattern_scale)
	var distance := 0.0
	for i in range(1, path.size()):
		var delta := path[i] - path[i - 1]
		if delta.length_squared() < 0.000001: continue
		var normal := delta.normalized().orthogonal() * local_width(values[i], width) * 0.5
		var start := distance / period
		distance += values[i].distance_to(values[i - 1])
		var end := distance / period
		if frozen: marker_fraction = distance / maxf(total, 0.0001)
		_paint("draw_polygon", [PackedVector2Array([path[i - 1] + normal, path[i] + normal, path[i] - normal, path[i - 1] - normal]), PackedColorArray([Color.WHITE]), PackedVector2Array([Vector2(start, 0), Vector2(end, 0), Vector2(end, 1), Vector2(start, 1)]), _ribbon_texture])


	marker_fraction = 0.0

func multiline(values: PackedVector2Array, color: Color, width := 1.0, antialiased := true) -> void:
	if values.size() < 2 or values.size() % 2 != 0: return
	_paint("draw_multiline", [points(values), color, local_width(values[0], width), antialiased])

func polygon(values: PackedVector2Array, color: Color) -> void:
	if values.size() < 3: return
	var vertices := points(values)
	var origin := vertices[0]
	if not origin.is_finite(): return
	for i in vertices.size():
		if not vertices[i].is_finite(): return
		vertices[i] -= origin
	var double_area := 0.0
	for i in vertices.size():
		double_area += vertices[i].cross(vertices[(i + 1) % vertices.size()])
	if absf(double_area) < 0.000001: return
	# Small pulse rings far from the canvas origin lose triangulation precision.
	# Work near zero; a ring crossing the projection horizon can also collapse,
	# so never submit that degenerate geometry to the canvas renderer.
	if Geometry2D.triangulate_polygon(vertices).is_empty(): return
	_paint("draw_set_transform", [origin])
	_paint("draw_colored_polygon", [vertices, color])
	_paint("draw_set_transform", [Vector2.ZERO])

func line(a: Vector2, b: Vector2, color: Color, width := 1.0, antialiased := true) -> void:
	_paint("draw_line", [point(a), point(b), color, local_width((a + b) * 0.5, width), antialiased])

# One local scale sample avoids unprojecting a whole polygon per socket.
func socket_dot(at: Vector2, color: Color) -> void:
	var center := point(at)
	if not center.is_finite(): return
	var radius := center.distance_to(point(at + Vector2(4.0, 0.0)))
	if is_finite(radius) and radius > 0.0:
		_paint("draw_circle", [center, radius, color, true, -1.0, true])


static var _circle_unit := PackedVector2Array()

static func _unit_circle() -> PackedVector2Array:
	if _circle_unit.is_empty():
		_circle_unit.resize(32)
		for i in 32:
			_circle_unit[i] = Vector2.from_angle(TAU * i / 32.0)
	return _circle_unit

func circle(at: Vector2, radius: float, color: Color, _filled := true, _width := -1.0, _antialiased := true) -> void:
	# Unproject the circumference as well as the center, preserving screen-space
	# pulse shape under the world's perspective projection and keeping distant
	# pulses triangulated at a local origin via polygon().
	var unit := _unit_circle()
	var ring := PackedVector2Array()
	ring.resize(unit.size())
	for i in unit.size(): ring[i] = at + unit[i] * radius
	polygon(ring, color)

func arc(at: Vector2, radius: float, start: float, end: float, count: int, color: Color, width := 1.0, antialiased := true) -> void:
	if count < 2: return
	var ring := PackedVector2Array()
	ring.resize(count)
	for i in count: ring[i] = at + Vector2.from_angle(lerpf(start, end, float(i) / (count - 1))) * radius
	polyline(ring, color, width, antialiased)


func symbol(at: Vector2, spec: Dictionary, color: Color) -> void:
	var icons := preload("res://scenes/NodeIcon.gd")
	var texture: Texture2D = icons.texture(spec)
	if texture != null:
		_paint("draw_texture_rect", [texture, Rect2(point(at - Vector2(10, 10)), Vector2.ONE * local_width(at, 20)), false])
	else:
		var font: Font = icons.font(spec)
		var size := maxi(1, roundi(local_width(at, 18)))
		var text: String = spec.get("text", "")
		var extent := font.get_string_size(text, HORIZONTAL_ALIGNMENT_LEFT, -1, size)
		var baseline := point(at) + Vector2(-extent.x * 0.5, (font.get_ascent(size) - font.get_descent(size)) * 0.5)
		_paint("draw_string_outline", [font, baseline, text, HORIZONTAL_ALIGNMENT_LEFT, -1, size, 3, Color("14212a")])
		_paint("draw_string", [font, baseline, text, HORIZONTAL_ALIGNMENT_LEFT, -1, size, color])
