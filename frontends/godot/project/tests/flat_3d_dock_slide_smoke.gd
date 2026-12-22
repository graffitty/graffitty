extends "res://tests/session_effects_smoke.gd"
## Cmd+B in Flat 3D Main View: the camera, lens, scenery and sheet offset stay
## put; only the tiles slide (WorkspaceView.tile_slide), with the top-left
## pane as shown (shown_rect) riding the docks' moving edge, and a point on
## the pane as shown maps to the screen and back to the same pane.
##
## Appearance: lighting, exposure, lens focus and the sheet's glass uniforms
## stay put too, and the 3D render outside the panes (backdrop and glass) keeps
## its colors. A rest baseline before each Cmd+B finds what moves on its own
## (weather, lightning, animation); that is reported, never judged.
##
## World camera: fixed world points (the sheet's corners as it rested, and
## points off the sheet: in front, behind, beside) project to the same pixel
## every frame (`camera_drift`, window px). The glass sheet as drawn now
## (`sheet_drift`, its corners) stays put too, except while typing bends it.
## Under another owner's fixed area, Main View moves the terminals across the
## glass (the drawn sheet offset) to fit the docks' area: that is the
## terminals' fitting,
## reported, not judged as camera motion.
##
## Run with tests/godot/test_dock_slide_3d.py (private server, real GPU).
## Exit 0 pass, 1 fail, 2 cannot judge. Writes dock-slide-3d.json to
## GRAFFITTY_TEST_EVIDENCE, plus a PNG per frame for the built-in world only
## (DOCK_SLIDE_FRAMES=1 or 0 overrides). DOCK_SLIDE_REST_S sets the baseline.
##
## Opt-in, each off by default (the default run is hide, show at the
## project's window size):
## - DOCK_SLIDE_WINDOW=WxH: this window's size before attaching.
## - DOCK_SLIDE_TYPING=1: type, then Cmd+B DOCK_SLIDE_TYPE_LEAD_MS (default
##   120) later. A control run types the same way without Cmd+B; the typing
##   camera may move, but Cmd+B must not move it further than the control.
##   Every typing run starts from the same state: the typed text erased, the
##   camera back at rest, its drift phase and shake seed restored. Keys, the
##   lead and every sample run on the camera's own clock (world.fx_time) from
##   the last key press, the lead included; a control records from that press
##   on, so a run is only compared inside a control's samples, never past
##   them. Two controls first show the typing camera repeats; one that does
##   not cannot judge Cmd+B.
## - DOCK_SLIDE_FIXED=1: a second client claims a Main View of the other
##   orientation (fixed, scaled here), then hide and show. Main View refits
##   the panes into the docks' area; the world camera must stay put.
## - DOCK_SLIDE_HANDOFF=1 (with DOCK_SLIDE_FIXED=1): from that held Main View,
##   Cmd+B hides the docks, Fit To All Panes leaves Main View, Cmd+B shows
##   them while zoomed out, Fit To Main View returns while the second client
##   stays active (its area kept: this window's claim is declined), then once
##   more after it goes quiet, when the claim is accepted (handoff_case). A
##   fit's reflow hold must show the frame from before it (window pixels, p99
##   within PIXEL_P99; PNGs per frame in the evidence). No visible frame jumps:
##   the world's fixed points and the corner pane step no farther than
##   HANDOFF_SPIKE times their neighbouring frames; frames a fit's reflow hold
##   covers are skipped, the pane judged across them. Nothing moves while
##   zoomed out; the first return lands where Main View started; hit tests
##   stay on the pane.
## - DOCK_SLIDE_REPLAY_ZOOMS=z1,z2,... (with DOCK_SLIDE_HANDOFF=1): replays
##   the claimed Fit To Main View's progress. Each frame the fit's tween is
##   paused and stepped to the next zoom (the frames of a recorded run), then
##   finished (replay_step).

const HostActions := preload("res://scenes/HostActions.gd")
const ListDockSpace := preload("res://scenes/ListDockSpace.gd")
## The built-in world: its frames may be saved. Any other is a private pack.
const BUILT_IN := "flat-3d"
## /255 limits for a frame's stable pixels outside the range they held at rest.
const PIXEL_P99 := 2
const PIXEL_MAX := 6
const PIXEL_MEAN := 0.5
## A pixel is stable when no channel spans more than this (/255) at rest.
const REST_SPAN := 2
## Rest baseline: at least this many frames and DOCK_SLIDE_REST_S seconds.
const REST_FRAMES := 20
const REST_S := 1.0
## The 3D render is reduced to this width before comparing.
const PIXEL_WIDTH := 192
## Window px around each pane left out of the pixel check: edge shadow, depth
## of field bleed, headers.
const PANE_MARGIN_PX := 16.0
## Fewer stable pixels outside the panes than this: pixels cannot be judged.
const MIN_PIXELS := 200
## Environment, camera attributes, lights, lens, world and sheet glass inputs.
const ENV_FIELDS := ["background_mode", "background_color", "background_energy_multiplier", "ambient_light_source",
	"ambient_light_color", "ambient_light_energy", "ambient_light_sky_contribution", "tonemap_mode", "tonemap_exposure",
	"tonemap_white", "glow_enabled", "glow_intensity", "glow_strength", "glow_bloom", "fog_enabled", "fog_density",
	"fog_light_color", "fog_light_energy", "volumetric_fog_enabled", "volumetric_fog_density", "adjustment_enabled",
	"adjustment_brightness", "adjustment_contrast", "adjustment_saturation", "ssao_enabled", "ssil_enabled",
	"ssr_enabled", "sdfgi_enabled"]
const ATTRIBUTE_FIELDS := ["exposure_multiplier", "auto_exposure_enabled", "frustum_focus_distance",
	"frustum_focal_length", "frustum_near", "frustum_far", "exposure_aperture", "exposure_shutter_speed"]
const LIGHT_FIELDS := ["visible", "light_energy", "light_indirect_energy", "light_color", "shadow_enabled"]
const LENS_FIELDS := ["focus_depth", "blur_radius", "depth_range", "defocus_weight", "screen_dof"]
const WORLD_FIELDS := ["tonemap_exposure", "ink_gain", "fx_typing", "fx_tilt_light_strength", "fx_tilt_light_min",
	"fx_tilt_light_max", "fx_tilt_light_color"]
const EFFECT_WEIGHTS := ["lighting", "sheet.gloss", "sheet.shadow", "camera.dof"]
## The sheet glass's uniforms that do not follow the panes (page_rect_*, page_clip_* do).
const SHEET_UNIFORMS := ["tilt_light_strength", "tilt_light_min", "tilt_light_max", "tilt_light_color", "tilt_rad",
	"tilt_warp", "tilt_shadow_color", "shadow_tint_strength", "curvature_rad", "pan", "zoom", "homography_row",
	"edge_margin", "edge_shadow", "edge_shadow_width", "corner_radius", "content_gloss", "plane_lift_factor"]
## Screen px the pane's corner may part from the docks' moving edge.
const TRACK_PX := 3.0
## Screen px the corner may step back against the slide.
const BACK_PX := 1.0
## Canvas px a screen -> canvas -> screen round trip may drift.
const ROUNDTRIP_PX := 0.5
## Frames recorded after the slide ends.
const TAIL_FRAMES := 6
## Window px a fixed world point may move on screen: the world camera is fixed.
const CAMERA_DRIFT_PX := 0.25
## Window px Cmd+B may add to the typing camera's own motion (control run).
const TYPING_DRIFT_PX := 1.0
const TYPE_TEXT := "echo dock"
## How long the typing control records past the lead, on the camera's clock.
const CONTROL_MS := 1500
## Camera-clock seconds between the burst's key presses.
const TYPE_KEY_GAP_S := .03
## Longest wait for the typing camera to return to its rest pixels once the
## ease has finished.
const TYPING_SETTLE_S := 6.0
## Camera-clock seconds past the effect's own settle time (an echoed key
## restarts the idle wait one round trip later).
const TYPING_SETTLE_MARGIN_S := 0.5
## Wall time may run this many times the camera clock's settle time before
## the clock counts as stalled.
const TYPING_CLOCK_STALL := 3.0
## Frames the camera, lens and scenery hold before a case after typing.
const STILL_FRAMES := 30
## handoff_case: a frame's step (window or view px) beyond this many times
## its larger neighbouring step, plus CAMERA_DRIFT_PX, is a jump.
const HANDOFF_SPIKE := 2.5
const LIMIT_FRAMES := 240

var trace: Array = []
## handoff_case: the second client, kept active (report_main_activity) while
## _owner_active, so that it keeps its fixed area.
var _owner: Node = null
var _owner_active := false
## DOCK_SLIDE_REPLAY_ZOOMS: the claimed fit's zooms still to replay, then
## whether to finish its tween; what each replayed frame stepped.
var _replay_zooms: Array = []
var _replay_finish := false
var _replay_log: Array = []
var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
## A private scenery pack: its lights and authored environment are watched
## (weather) but not judged, and no images are written by default.
var _scenery := false
var _lights: Array = []
## A scenery pack's own environment (TerminalWorld3D makes it fx_env).
var _pack_env: Variant = null

## Everything that would make the camera, lens or scenery move.
func lens_state(world: Node) -> Dictionary:
	var state := {}
	for name in ["cam", "ink_cam"]:
		var camera: Camera3D = world.get(name)
		if camera == null: continue
		state[name + ".transform"] = camera.global_transform
		state[name + ".projection"] = camera.projection
		state[name + ".fov"] = camera.fov
		state[name + ".size"] = camera.size
		state[name + ".frustum_offset"] = camera.frustum_offset
		state[name + ".near"] = camera.near
		state[name + ".far"] = camera.far
	for name in ["proj_eye", "proj_rect", "proj_right", "proj_up", "proj_forward", "terminal_lens_zoom",
			"_scenery_scales", "_scenery_moved_msec"]:
		state[name] = world.get(name)
	return state

func same(a: Variant, b: Variant) -> bool:
	if typeof(a) != typeof(b): return false
	match typeof(a):
		TYPE_FLOAT: return is_equal_approx(a, b)
		TYPE_VECTOR2, TYPE_VECTOR3, TYPE_VECTOR4, TYPE_TRANSFORM3D: return a.is_equal_approx(b)
	return a == b

## How far a lens field moved: the largest component change (a transform's
## origin or basis), or -1 when it cannot be measured.
func lens_delta(a: Variant, b: Variant) -> float:
	if typeof(a) != typeof(b): return -1.0
	match typeof(a):
		TYPE_FLOAT, TYPE_INT: return absf(float(b) - float(a))
		TYPE_VECTOR2, TYPE_VECTOR3, TYPE_VECTOR4: return (b - a).abs()[(b - a).abs().max_axis_index()]
		TYPE_TRANSFORM3D:
			var worst := 0.0
			for axis in 4:
				var d: Vector3 = (b.origin - a.origin) if axis == 3 else (b.basis[axis] - a.basis[axis])
				worst = maxf(worst, d.abs()[d.abs().max_axis_index()])
			return worst
	return -1.0

## The fields `moved` between two lens_state() reads, each with its largest
## component change and both values, for a report.
func lens_changes(before: Dictionary, now: Dictionary, moved: Array) -> Dictionary:
	var changes := {}
	for field in moved:
		changes[field] = "%.15f: %s -> %s" % [lens_delta(before[field], now.get(field)), var_to_str(before[field]), var_to_str(now.get(field))]
	return changes

func moved_fields(before: Dictionary, now: Dictionary) -> Array:
	return before.keys().filter(func(key): return not same(before[key], now.get(key)))

## Part A: everything else that colors the 3D render with the camera at rest.
## Keys starting "pack:" belong to a scenery pack (its weather): watched, not
## judged, and never printed with values. Pack nodes are numbered, not named.
func appearance_state(world: Node) -> Dictionary:
	var state := {}
	var env: Environment = world.get("fx_env")
	if env != null:
		var prefix := "pack:env." if _pack_env != null and _pack_env == env else "env."
		for field in ENV_FIELDS: state[prefix + field] = env.get(field)
	var attributes: Object = world.get("fx_attr")
	if attributes != null:
		for field in ATTRIBUTE_FIELDS: state["attributes." + field] = attributes.get(field)
	var camera: Camera3D = world.get("cam")
	if camera != null and camera.attributes != null and camera.attributes != attributes:
		for field in ATTRIBUTE_FIELDS: state["camera_attributes." + field] = camera.attributes.get(field)
	var effects: Object = world.get("terminal_effects")
	if effects != null:
		for field in LENS_FIELDS: state["lens." + field] = effects.get(field)
	for field in WORLD_FIELDS: state["world." + field] = world.get(field)
	var control: Object = world.get("effect_control")
	if control != null:
		for name in EFFECT_WEIGHTS: state["weight." + name] = control.weight(name)
	var material: ShaderMaterial = world.get("fx_mat")
	if material != null:
		for name in SHEET_UNIFORMS: state["sheet." + name] = material.get_shader_parameter(name)
	var key: Object = world.get("key_light")
	for i in _lights.size():
		if not is_instance_valid(_lights[i]): continue
		var light: Light3D = _lights[i]
		var prefix := "key_light." if light == key else ("pack:light%d." if _scenery else "light%d.") % i
		for field in LIGHT_FIELDS: state[prefix + field] = light.get(field)
		state[prefix + "transform"] = light.global_transform
	return state

## Fields that moved, without pack fields or those that moved at rest.
func judged(fields: Array, animated: Dictionary) -> Array:
	return fields.filter(func(field): return not str(field).begins_with("pack:") and not animated.has(field))

## Part B: the 3D render alone (no docks or 2D chrome), PIXEL_WIDTH wide, RGB8.
func render_frame(host: Node) -> Image:
	var viewport: SubViewport = host.world_viewport
	if not is_instance_valid(viewport): return null
	var image := viewport.get_texture().get_image()
	if image == null or image.is_empty() or image.is_compressed(): return null
	image.convert(Image.FORMAT_RGB8)
	var width := mini(PIXEL_WIDTH, image.get_width())
	image.resize(width, maxi(1, roundi(image.get_height() * float(width) / image.get_width())), Image.INTERPOLATE_BILINEAR)
	return image

## Each pane's projected bounds as shown (shown_rect) in render pixels,
## widened by PANE_MARGIN_PX, and those of the status strip drawn beside it
## on the sheet: both move with the terminal.
func pane_boxes(host: Node, size: Vector2i) -> Array:
	var view: Control = host.workspace_view
	var container: Control = host.world_container
	if not is_instance_valid(container) or container.size.x <= 0.0 or container.size.y <= 0.0: return []
	var to_container := container.get_global_transform_with_canvas().affine_inverse() * view.get_global_transform_with_canvas()
	var scale := Vector2(size) / container.size
	var boxes := []
	for key in view.pane_rects:
		var rect: Rect2 = view.shown_rect(key)
		var box := Rect2()
		var first := true
		# Corners and edge midpoints: a curved sheet bows between corners.
		for f in [Vector2(0, 0), Vector2(.5, 0), Vector2(1, 0), Vector2(1, .5), Vector2(1, 1), Vector2(.5, 1), Vector2(0, 1), Vector2(0, .5)]:
			var point: Vector2 = to_container * view.view_point(rect.position + rect.size * f)
			if not point.is_finite(): continue
			box = Rect2(point, Vector2.ZERO) if first else box.expand(point)
			first = false
		if first: continue
		box = box.grow(PANE_MARGIN_PX)
		boxes.append(Rect2(box.position * scale, box.size * scale))
	for key in view.status_strips:
		var strip: Control = view.status_strips[key]
		if not is_instance_valid(strip) or not strip.is_visible_in_tree(): continue
		var box := Rect2()
		var first := true
		for f in [Vector2(0, 0), Vector2(1, 0), Vector2(1, 1), Vector2(0, 1)]:
			var point: Vector2 = to_container * view.view_point(strip.get_transform() * (strip.size * f))
			if not point.is_finite(): continue
			box = Rect2(point, Vector2.ZERO) if first else box.expand(point)
			first = false
		if first: continue
		box = box.grow(PANE_MARGIN_PX)
		boxes.append(Rect2(box.position * scale, box.size * scale))
	return boxes

## Rest baseline before Cmd+B: each render pixel's channel range, which
## appearance fields move on their own, and where the panes are.
func rest_baseline(host: Node) -> Dictionary:
	var world: Node = host.world
	var rest_s := float(OS.get_environment("DOCK_SLIDE_REST_S")) if OS.get_environment("DOCK_SLIDE_REST_S").is_valid_float() else REST_S
	var last := appearance_state(world)
	var animated := {}
	var lo := PackedByteArray()
	var hi := PackedByteArray()
	var size := Vector2i.ZERO
	var frames := 0
	var started := Time.get_ticks_msec()
	while frames < REST_FRAMES or Time.get_ticks_msec() - started < int(rest_s * 1000.0):
		await RenderingServer.frame_post_draw
		var now := appearance_state(world)
		for field in moved_fields(last, now): animated[field] = true
		last = now
		var image := render_frame(host)
		if image == null:
			if Time.get_ticks_msec() - started > 10000: break
			continue
		var data := image.get_data()
		if frames == 0:
			size = image.get_size()
			lo = data.duplicate()
			hi = data.duplicate()
		elif image.get_size() == size:
			for i in data.size():
				var value := data[i]
				if value < lo[i]: lo[i] = value
				elif value > hi[i]: hi[i] = value
		frames += 1
	var stable := PackedByteArray()
	stable.resize(size.x * size.y)
	for p in stable.size():
		var i := p * 3
		stable[p] = 1 if hi[i] - lo[i] <= REST_SPAN and hi[i + 1] - lo[i + 1] <= REST_SPAN and hi[i + 2] - lo[i + 2] <= REST_SPAN else 0
	return {"lo": lo, "hi": hi, "size": size, "frames": frames, "stable": stable, "animated": animated,
			"appearance": last, "boxes": pane_boxes(host, size)}

## One recorded frame against the rest range, outside the panes at rest and
## now. Named metrics, in /255: max, p99, mean; shift is the signed mean RGB.
func pixel_metrics(rest: Dictionary, data: PackedByteArray, boxes: Array) -> Dictionary:
	var size: Vector2i = rest.size
	if data.size() != size.x * size.y * 3: return {"pixels": 0}
	var stable: PackedByteArray = rest.stable.duplicate()
	for box: Rect2 in rest.boxes + boxes:
		var area := Rect2i(Vector2i(box.position.floor()), Vector2i(box.size.ceil()) + Vector2i.ONE).intersection(Rect2i(Vector2i.ZERO, size))
		for y in range(area.position.y, area.end.y):
			for x in range(area.position.x, area.end.x): stable[y * size.x + x] = 0
	var lo: PackedByteArray = rest.lo
	var hi: PackedByteArray = rest.hi
	var histogram := PackedInt32Array()
	histogram.resize(256)
	var count := 0
	var total := 0.0
	var worst := 0
	var shift := Vector3.ZERO
	var over := Rect2i()
	var any_over := false
	for p in stable.size():
		if stable[p] == 0: continue
		var i := p * 3
		var d := 0
		for c in 3:
			d = maxi(d, maxi(data[i + c] - hi[i + c], lo[i + c] - data[i + c]))
		shift += Vector3(data[i] - (lo[i] + hi[i]) * .5, data[i + 1] - (lo[i + 1] + hi[i + 1]) * .5, data[i + 2] - (lo[i + 2] + hi[i + 2]) * .5)
		histogram[d] += 1
		count += 1
		total += d
		worst = maxi(worst, d)
		if d > PIXEL_MAX:
			var at := Rect2i(p % size.x, int(p / float(size.x)), 1, 1)
			over = at if not any_over else over.merge(at)
			any_over = true
	if count == 0: return {"pixels": 0}
	var p99 := 0
	var seen := 0
	for level in 256:
		seen += histogram[level]
		if seen >= ceili(count * 0.99):
			p99 = level
			break
	shift /= count
	return {"pixels": count, "max": worst, "p99": p99, "mean": total / count, "shift": [shift.x, shift.y, shift.z],
			"over_box": [over.position.x, over.position.y, over.size.x, over.size.y] if any_over else []}

func _rect_list(rect: Rect2) -> Array:
	return [rect.position.x, rect.position.y, rect.size.x, rect.size.y]

## The pane nearest the content's top-left corner: it rides the docks' edge.
func corner_pane(view: Control) -> String:
	var best := ""
	for key in view.pane_rects:
		var rect: Rect2 = view.pane_rects[key]
		if best.is_empty() or rect.position.x + rect.position.y < view.pane_rects[best].position.x + view.pane_rects[best].position.y:
			best = key
	return best

## The docks' edges on screen now.
func edges(space: Control) -> Vector4:
	if is_instance_valid(space._slide): return space._slide._visual
	return Vector4.ZERO if space.panels_hidden else space._reserved

## Fixed world points as the sheet rests now: its four corners (on the sheet
## plane) and three off it, which an eye that moved behind a compensating
## lens would still move: in front of the sheet's centre, behind it, and
## beside the sheet.
func anchors(world: Node) -> Dictionary:
	var camera: Camera3D = world.get("cam")
	var origin: Vector3 = world.uv_origin
	var du: Vector3 = world.uv_du
	var dv: Vector3 = world.uv_dv
	if camera == null or du == Vector3.ZERO or dv == Vector3.ZERO: return {}
	var centre := origin + (du + dv) * .5
	var normal := du.cross(dv).normalized()
	if normal.dot(camera.global_position - centre) < 0.0: normal = -normal
	var span := maxf(du.length(), dv.length())
	var eye := maxf((camera.global_position - centre).dot(normal), .001)
	return {"corners": [origin, origin + du, origin + dv, origin + du + dv],
			"off": [centre + normal * minf(span * .25, eye * .5), centre - normal * span * .5, origin + du * 1.25 + dv * .5]}

## `points` (a Dictionary from anchors()) on screen through the world camera
## now, in window px; a point behind the camera is left out (INF).
func projected(host: Node, points: Dictionary) -> Dictionary:
	var camera: Camera3D = host.world.get("cam")
	var viewport: SubViewport = host.world_viewport
	var container: Control = host.world_container
	var result := {}
	if camera == null or not is_instance_valid(viewport) or not is_instance_valid(container) or viewport.size.x <= 0: return result
	var scale := container.size * container.get_global_transform_with_canvas().get_scale() / Vector2(viewport.size)
	for group in points:
		var shown := []
		for point: Vector3 in points[group]:
			shown.append(Vector2.INF if camera.is_position_behind(point) else camera.unproject_position(point) * scale)
		result[group] = shown
	return result

## The farthest any point in each group moved between two projected() reads.
func drift(before: Dictionary, now: Dictionary) -> Dictionary:
	var result := {}
	for group in before:
		var worst := 0.0
		for i in before[group].size():
			var a: Vector2 = before[group][i]
			var b: Vector2 = now.get(group, [])[i] if i < now.get(group, []).size() else Vector2.INF
			if not a.is_finite() or not b.is_finite(): continue
			worst = maxf(worst, a.distance_to(b))
		result[group] = worst
	return result

## `samples` ([ms, projected()]) at `ms`, between the two nearest samples.
func sample_at(samples: Array, ms: float) -> Dictionary:
	if samples.is_empty(): return {}
	if ms <= samples[0][0]: return samples[0][1]
	for i in range(1, samples.size()):
		if ms > samples[i][0]: continue
		var a: Array = samples[i - 1]
		var b: Array = samples[i]
		var t: float = (ms - a[0]) / maxf(b[0] - a[0], .001)
		var result := {}
		for group in a[1]:
			var points := []
			for j in a[1][group].size():
				var p: Vector2 = a[1][group][j]
				var q: Vector2 = b[1].get(group, [])[j] if j < b[1].get(group, []).size() else p
				points.append(p.lerp(q, t) if p.is_finite() and q.is_finite() else Vector2.INF)
			result[group] = points
		return result
	return samples[-1][1]

## Real key presses into the focused terminal, TYPE_KEY_GAP_S apart on the
## camera's clock. Returns that clock (world.fx_time) at the last press: each
## typing run and control measures its time from it, so a slow first frame or
## a frame boundary inside the burst shifts no run against another.
func type_burst(host: Node) -> float:
	var world: Node = host.world
	var last := float(world.fx_time)
	for i in TYPE_TEXT.length():
		var letter := TYPE_TEXT[i]
		var event := InputEventKey.new()
		event.keycode = OS.find_keycode_from_string(letter.to_upper()) if letter != " " else KEY_SPACE
		event.unicode = letter.unicode_at(0)
		for pressed in [true, false]:
			event.pressed = pressed
			root.push_input(event.duplicate())
		# push_input handles the key now: the world stamps fx_last_key at this clock.
		last = float(world.fx_time)
		world.pointer_activity()
		if i + 1 < TYPE_TEXT.length():
			# A stall here shows as the lead's (typing_lead) or the control's span.
			var _gap: bool = await clock_wait(world, last, TYPE_KEY_GAP_S)
	return last

## Waits until the camera's clock runs `seconds` past `since`. False when it
## stalls: TYPING_CLOCK_STALL times that (at least 0.1 s) in wall time.
func clock_wait(world: Node, since: float, seconds: float) -> bool:
	var started := Time.get_ticks_msec()
	var cap := int(maxf(seconds, .1) * TYPING_CLOCK_STALL * 1000.0)
	while float(world.fx_time) - since < seconds:
		if Time.get_ticks_msec() - started > cap: return false
		world.pointer_activity()
		await process_frame
	return true

## Types, then waits the lead on the camera's clock. Returns the clock at the
## last key press, or NAN when the clock stalled.
func typing_lead(host: Node) -> float:
	var key: float = await type_burst(host)
	var led: bool = await clock_wait(host.world, key, typing_lead_ms() / 1000.0)
	return key if led else NAN

## Whether `samples` ([ms, ...]) reach `ms` on both sides: a time before the
## first sample or past the last would be extrapolated.
func control_covers(samples: Array, ms: float) -> bool:
	return not samples.is_empty() and ms >= samples[0][0] and ms <= samples[-1][0]

## Camera-clock seconds from a key until the typing ease rests exactly: the
## idle wait, then the leave ease, which halves its distance every tenth of
## leave_duration down to the world's 1e-6 snap (20 halvings).
func typing_settle_s(world: Node) -> float:
	return float(world.fx_idle_after) + float(world.fx_leave_duration) * 2.0 + TYPING_SETTLE_MARGIN_S

## The typing ease has finished. The private window is never focused: hover
## keeps its effect clock running, as a focused window's would. Waits on the
## effect's own clock (world.fx_time), which a slow frame advances by at most
## its step; a clock that stops advancing is reported, not waited out.
func settle_typing(world: Node) -> bool:
	var budget := typing_settle_s(world)
	var started := Time.get_ticks_msec()
	var clock: float = world.fx_time
	var at_rest := func(): return world.fx_time - world.fx_last_key >= world.fx_idle_after and world.fx_typing == 0.0
	while not at_rest.call() and float(world.fx_time) - clock < budget \
			and Time.get_ticks_msec() - started < int(budget * TYPING_CLOCK_STALL * 1000.0):
		world.pointer_activity()
		await process_frame
	if not at_rest.call():
		print("TYPING_SETTLE not at rest: typing %.6f, %.2f s since the last key on the camera's clock (idle after %.2f, leave %.2f); camera clock ran %.2f s in %.2f s wall (budget %.2f s)" % [
				world.fx_typing, float(world.fx_time) - float(world.fx_last_key), world.fx_idle_after, world.fx_leave_duration,
				float(world.fx_time) - clock, (Time.get_ticks_msec() - started) / 1000.0, budget])
	return at_rest.call()

## The typing control: type, then record the world camera without Cmd+B
## every frame from the last key press through the lead and CONTROL_MS past
## it, on the camera's clock (a stalled clock ends it in TYPING_CLOCK_STALL
## times that wall time). Returns [ms on the camera's clock since the last
## key press, projected()] samples: the run's frames, from its lead on, fall
## inside them.
func typing_control(host: Node, points: Dictionary) -> Array:
	var world: Node = host.world
	var key: float = await type_burst(host)
	var until := (typing_lead_ms() + CONTROL_MS) / 1000.0
	var started := Time.get_ticks_msec()
	var cap := int(until * TYPING_CLOCK_STALL * 1000.0)
	var samples := []
	while float(world.fx_time) - key < until and Time.get_ticks_msec() - started < cap:
		world.pointer_activity()
		await RenderingServer.frame_post_draw
		samples.append([(float(world.fx_time) - key) * 1000.0, projected(host, points), typing_trace(world)])
	return samples

## What the typing camera frames this frame, for the evidence: its clock, the
## visible rect and content rect the adaptive fit reads, the fit, the eased
## zoom and pan, and the dock shift of the base frame.
func typing_trace(world: Node) -> Dictionary:
	var cam: Object = world.get("fx_camera")
	if cam == null: return {}
	var target: Vector3 = cam.adaptive_target
	var content: Variant = world.get("_adaptive_content_rect")
	var shift: Vector2 = world.dock_camera_shift
	return {"fx_ms": float(world.fx_time) * 1000.0, "visible": _rect_list(cam.visible_rect),
			"content": _rect_list(content) if content is Rect2 else [], "adaptive_target": [target.x, target.y, target.z],
			"zoom": [cam.zoom, cam.target_zoom], "framing_pan": [cam.framing_pan.x, cam.framing_pan.y],
			"framing_tilt": [cam.framing_tilt.x, cam.framing_tilt.y], "dock_shift": [shift.x, shift.y]}

## The drawn camera and every input of its pose, exactly: at rest none may
## change. The scenery wakes on any exact camera change, so a pose input
## still easing below is_equal_approx keeps it redrawing.
func pose_inputs(world: Node) -> Dictionary:
	var state := {}
	var cam: Camera3D = world.get("cam")
	if cam != null:
		state["cam.transform"] = cam.global_transform
		state["cam.size"] = cam.size
		state["cam.frustum_offset"] = cam.frustum_offset
	for name in ["pose_eye", "pose_forward", "pose_up", "pose_half_x", "dock_camera_shift", "uv_origin", "uv_du",
			"uv_dv", "gesture_zoom", "fx_typing", "fx_curvature_deg", "proj_rect"]:
		state[name] = world.get(name)
	for owner in ["fx_camera", "navigation_camera"]:
		var controller: Object = world.get(owner)
		if controller == null: continue
		for field in ["zoom", "target_zoom", "pan", "render_pan", "framing_pan", "framing_tilt", "tilt",
				"animated_cursor", "drift_radius", "adaptive_target"]:
			state[owner + "." + field] = controller.get(field)
	return state

## Fields of pose_inputs() that changed exactly from `before`, counted into
## `creep` (field -> [frames changed, first value, latest value]).
func note_creep(creep: Dictionary, before: Dictionary, now: Dictionary) -> void:
	for field in now:
		if typeof(before.get(field)) == typeof(now[field]) and before.get(field) == now[field]: continue
		if not creep.has(field): creep[field] = [0, var_to_str(before.get(field)), ""]
		creep[field][0] += 1
		creep[field][2] = var_to_str(now[field])

## The typing ease finished, then the camera, lens and scenery equal to
## where they stood STILL_FRAMES frames ago, as a case compares them. Typing,
## or another client taking the area, leaves the camera easing for seconds; a
## later case must start from rest. Returns what still moves, or "".
func camera_comes_to_rest(world: Node, after := "after typing") -> String:
	if not await settle_typing(world): return "the typing ease finishes"
	var deadline := Time.get_ticks_msec() + int(rest_budget_s(world) * 1000)
	var anchor := lens_state(world)
	var still := 0
	var inputs := pose_inputs(world)
	var creep := {}
	# The last frame anything moved: what changed from the frame before, when.
	var last_change := {}
	var last_frame := -1
	var frame := 0
	while still < STILL_FRAMES:
		if Time.get_ticks_msec() >= deadline:
			print("POSE_CREEP %s: %s" % [after, creep])
			return "the camera, lens and scenery come to rest %s within %.1f s (last moved at frame %d of %d: %s; pose inputs changing exactly: %s)" % [
					after, rest_budget_s(world), last_frame, frame, last_change, creep.keys()]
		world.pointer_activity()
		await RenderingServer.frame_post_draw
		frame += 1
		var inputs_now := pose_inputs(world)
		note_creep(creep, inputs, inputs_now)
		inputs = inputs_now
		var now := lens_state(world)
		var moving := moved_fields(anchor, now)
		if moving.is_empty():
			still += 1
		else:
			still = 0
			last_change = lens_changes(anchor, now, moving)
			last_frame = frame
			anchor = now
	return ""

## Wall seconds the camera may take to come to rest once the typing ease has
## finished: the adaptive projection returns over the slower of its zoom
## eases (adaptive_zoom_in_seconds, 10 s by default, when the frustum
## narrows), which halves the distance every tenth of it down to its 1e-6
## settle (20 halvings), and never less than TYPING_SETTLE_S.
func rest_budget_s(world: Node) -> float:
	var cam: Object = world.get("fx_camera")
	if cam == null: return TYPING_SETTLE_S
	var slowest := maxf(float(cam.adaptive_zoom_in_seconds), float(cam.adaptive_zoom_out_seconds))
	return maxf(TYPING_SETTLE_S, slowest * 2.0 + TYPING_SETTLE_MARGIN_S)

## Backspaces over the burst, so the next typing run's cursor starts where
## this one's did.
func erase_burst(host: Node) -> void:
	for _letter in TYPE_TEXT:
		var event := InputEventKey.new()
		event.keycode = KEY_BACKSPACE
		for pressed in [true, false]:
			event.pressed = pressed
			root.push_input(event.duplicate())
		host.world.pointer_activity()
		await create_timer(.03).timeout

## The typing camera's state a run starts from, besides the cursor: its drift
## phase and shake seed carry over from run to run.
func typing_camera_state(world: Node) -> Dictionary:
	return {"drift_phase": world.fx_camera.drift_phase, "rng": world.fx_camera.rng}

## Puts the typing camera back where a run started: the text erased, the ease
## finished, the fixed points back on their rest pixels, the drift phase and
## shake seed restored. Returns what did not come back, or "".
func restore_typing(host: Node, points: Dictionary, camera_rest: Dictionary, state: Dictionary) -> String:
	var world: Node = host.world
	await erase_burst(host)
	if not await settle_typing(world): return "the typing ease finishes after a run"
	var deadline := Time.get_ticks_msec() + int(TYPING_SETTLE_S * 1000)
	var away := INF
	while true:
		var back := drift(camera_rest, projected(host, points))
		away = maxf(back.get("corners", 0.0), back.get("off", 0.0))
		if away <= CAMERA_DRIFT_PX or Time.get_ticks_msec() >= deadline: break
		world.pointer_activity()
		await RenderingServer.frame_post_draw
	if away > CAMERA_DRIFT_PX:
		return "the typing camera returns to rest after a run (%.3f px away, limit %.2f)" % [away, CAMERA_DRIFT_PX]
	world.fx_camera.drift_phase = state.drift_phase
	world.fx_camera.rng = state.rng
	return ""

## The farthest `run` strays from `control` at the same camera-clock time
## since the last key, over the run's samples `control` covers. Returns
## [px, ms, samples compared].
func typing_noise(control: Array, run: Array) -> Array:
	var worst_px := 0.0
	var worst_ms := -1.0
	var compared := 0
	for sample in run:
		var ms: float = sample[0]
		if not control_covers(control, ms): continue
		compared += 1
		var against := drift(sample_at(control, ms), sample[1])
		var px := maxf(against.get("corners", 0.0), against.get("off", 0.0))
		if px > worst_px:
			worst_px = px
			worst_ms = ms
	return [worst_px, worst_ms, compared]

func typing_lead_ms() -> int:
	var value := OS.get_environment("DOCK_SLIDE_TYPE_LEAD_MS")
	return int(value) if value.is_valid_int() else 120

## A second client claims Main View in the other orientation than this
## window: this window then shows another owner's fixed area, scaled.
## Returns the connection (kept until the run ends) or null.
func claim_fixed(host: Node) -> Node:
	var transport: Node = host.session_backend.connection
	var other: Node = preload("res://scenes/remote/RemoteConnection.gd").new()
	root.add_child(other)
	var options: Dictionary = transport.shared_options.duplicate(true)
	options.workspace = transport.workspace
	other.connect_shared(options)
	if not await until(func(): return other.connected and not other.topology.tabs.is_empty()):
		other.queue_free()
		return null
	var window := Vector2(root.size)
	var area := [0, 34, 480, 860] if window.x >= window.y else [0, 34, 860, 480]
	var tab: int = other.topology.tabs[0].id
	var snapshot: Dictionary = other.topology.workspace_state
	other.report_main_view(tab, str(snapshot.layout.tabs[str(tab)].focused))
	await create_timer(.3).timeout
	var reply: Dictionary = await other.request_action("workspace_edit", {"expected_revision": int(other.topology.workspace_revision), "claim": true,
		"edit": {"op": "tab", "tab": tab, "layout": snapshot.layout.tabs[str(tab)], "settings": {"area": area}}})
	var view: Control = host.workspace_view
	var shown := await until(func(): return view.content_rect().size.is_equal_approx(Vector2(area[2], area[3])))
	if reply.get("type") != "ack" or not shown:
		print("Fixed area not applied: reply %s, content %s" % [reply.get("type"), view.content_rect()])
		other.queue_free()
		return null
	return other

## Checks judged, or only reported, per mode. "local": everything. "fixed":
## Main View refits the panes (terminal fitting): their motion and the drawn
## sheet offset that carries them are reported; the world camera, the glass,
## lens, appearance and backdrop are judged. "typing": the typing camera moves
## and bends the glass on its own; Cmd+B is judged against the control.
func judges(mode: String, check_name: String) -> bool:
	match check_name:
		"track": return mode == "local"
		"sheet_offset": return mode != "fixed"
		"glass": return mode != "typing"
		"camera": return mode != "typing"
		"look": return mode != "typing"
	return true

## One toggle, frame by frame. Returns false when it cannot be judged.
func slide_case(label: String, host: Node, space: Control, mode := "local") -> bool:
	var view: Control = host.workspace_view
	var world: Node = host.world
	_scenery = host.current_world_id() != BUILT_IN
	_lights = world.find_children("*", "Light3D", true, false)
	var environments: Array = world.find_children("*", "WorldEnvironment", true, false) if _scenery else []
	_pack_env = environments[0].environment if not environments.is_empty() else null
	var frames_setting := OS.get_environment("DOCK_SLIDE_FRAMES")
	var save_frames := not evidence.is_empty() and (frames_setting == "1" if frames_setting in ["0", "1"] else not _scenery)
	if mode == "typing" and not await settle_typing(world):
		check(false, "%s: the typing ease finishes before the case" % label)
		return false
	var rest: Dictionary = await rest_baseline(host)
	# The world camera's fixed points, as the sheet rests before Cmd+B.
	var points := anchors(world)
	var camera_rest := projected(host, points)
	if camera_rest.is_empty():
		check(false, "%s: the world camera and sheet can be projected" % label)
		return false
	var control := []
	var noise := [0.0, -1.0, 0]
	# The camera's clock at the run's last key press (typing).
	var key_clock := NAN
	if mode == "typing":
		# Two controls from the same start: the typing camera's own repeat
		# error. Cmd+B is judged against the second, the run just before it.
		var start_state := typing_camera_state(world)
		var first: Array = await typing_control(host, points)
		var problem: String = await restore_typing(host, points, camera_rest, start_state)
		if problem.is_empty():
			control = await typing_control(host, points)
			problem = await restore_typing(host, points, camera_rest, start_state)
		if not problem.is_empty():
			check(false, "Cannot judge %s: %s" % [label, problem])
			return false
		var span: float = control[-1][0] if not control.is_empty() else 0.0
		if span < typing_lead_ms() + CONTROL_MS * .5:
			check(false, "Cannot judge %s: the typing camera's clock ran %.0f ms of a %d ms control" % [
					label, span, typing_lead_ms() + CONTROL_MS])
			return false
		noise = typing_noise(first, control)
		if not evidence.is_empty():
			var series := FileAccess.open(evidence.path_join("%s-control.json" % label), FileAccess.WRITE)
			if series != null:
				series.store_string(JSON.stringify({"first": first.map(func(sample): return {"ms": sample[0], "fx": sample[2]}),
						"control": control.map(func(sample): return {"ms": sample[0], "fx": sample[2]})}))
		print("%s: typing control repeat: two controls differ by %.3f px at %.0f ms since the last key (%d of %d frames inside %d)" % [
				label, noise[0], noise[1], noise[2], control.size(), first.size()])
		if noise[2] == 0:
			check(false, "Cannot judge %s: the two typing controls share no camera-clock time" % label)
			return false
		if noise[0] > TYPING_DRIFT_PX:
			check(false, "Cannot judge %s: the typing camera repeats within %.1f px without Cmd+B (two controls differ by %.3f px at %.0f ms)" % [
					label, TYPING_DRIFT_PX, noise[0], noise[1]])
			return false
		key_clock = await typing_lead(host)
		if is_nan(key_clock):
			check(false, "Cannot judge %s: the typing camera's clock stalled during the %d ms lead" % [label, typing_lead_ms()])
			return false
	# Typing frames past the control's samples: not judged, so reported.
	var typing_uncovered := 0
	var worst_camera := {"corners": 0.0, "off": 0.0}
	var worst_camera_frame := {}
	var worst_fitting := 0.0
	var worst_typing := 0.0
	var worst_typing_frame := -1
	var look: Dictionary = rest.appearance
	var last_look := look
	var animated: Dictionary = rest.animated
	var looks_moved := []
	var look_changes := {}
	var recorded := []
	var key := corner_pane(view)
	var start_edges := edges(space)
	var start: Vector2 = view.view_point(view.shown_rect(key).position)
	var worst_sheet := 0.0
	var lens := lens_state(world)
	var worst_track := 0.0
	var worst_roundtrip := 0.0
	var moved := []
	## Lens field -> [largest component change, frame, value then].
	var lens_worst := {}
	var backwards := ""
	var missed := ""
	var previous := start
	HostActions.run(host, "ToggleSidePanels")
	var toggled := Time.get_ticks_msec()
	if not is_instance_valid(space._slide):
		check(false, "%s: Cmd+B starts a dock slide" % label)
		return false
	var direction := Vector2.ZERO
	var quiet := 0
	var frame := 0
	while quiet < TAIL_FRAMES and frame < LIMIT_FRAMES:
		if mode == "typing": world.pointer_activity()
		await RenderingServer.frame_post_draw
		frame += 1
		var now := edges(space)
		# World camera: the fixed points on screen now, against rest (and,
		# typing, against the control at the same time after its lead).
		var camera_now := projected(host, points)
		var camera_drift := drift(camera_rest, camera_now)
		for group in worst_camera:
			if camera_drift.get(group, 0.0) > worst_camera[group]:
				worst_camera[group] = camera_drift[group]
				worst_camera_frame[group] = frame
		# Terminal fitting: the sheet as drawn now (its corners), camera included.
		var sheet_drift: float = drift({"corners": camera_rest.corners}, projected(host, anchors(world))).get("corners", 0.0)
		worst_fitting = maxf(worst_fitting, sheet_drift)
		var typing_drift := -1.0
		var typing_ms := -1.0
		if mode == "typing":
			typing_ms = (float(world.fx_time) - key_clock) * 1000.0
			if control_covers(control, typing_ms):
				var against := drift(sample_at(control, typing_ms), camera_now)
				typing_drift = maxf(against.get("corners", 0.0), against.get("off", 0.0))
				if typing_drift > worst_typing:
					worst_typing = typing_drift
					worst_typing_frame = frame
			else:
				typing_uncovered += 1
		var rect: Rect2 = view.shown_rect(key) if view.pane_rects.has(key) else Rect2()
		var corner: Vector2 = view.view_point(rect.position)
		worst_sheet = maxf(worst_sheet, view.drawn_sheet_offset().length())
		var expected := start + Vector2(now.x - start_edges.x, now.z - start_edges.z)
		var track := corner.distance_to(expected)
		worst_track = maxf(worst_track, track)
		if direction == Vector2.ZERO and expected.distance_to(start) > 0.5:
			direction = (expected - start).normalized()
		if direction != Vector2.ZERO and (corner - previous).dot(direction) < -BACK_PX and backwards.is_empty():
			backwards = "frame %d: %s -> %s" % [frame, previous, corner]
		previous = corner
		# Hit test: the shown pane's centre on screen maps back to that canvas
		# point (canvas_point_at: where the pane nodes are drawn).
		var center := rect.get_center()
		var screen: Vector2 = view.view_point(center)
		var back: Vector2 = view.canvas_point_at(screen)
		var roundtrip := back.distance_to(center)
		worst_roundtrip = maxf(worst_roundtrip, roundtrip)
		if (roundtrip > ROUNDTRIP_PX or not rect.has_point(back)) and missed.is_empty():
			missed = "frame %d: %s -> screen %s -> %s" % [frame, center, screen, back]
		var lens_now := lens_state(world)
		var changed := moved_fields(lens, lens_now)
		for field in changed:
			if field not in moved: moved.append(field)
			var delta := lens_delta(lens[field], lens_now[field])
			if not lens_worst.has(field) or delta > lens_worst[field][0]:
				lens_worst[field] = [delta, frame, lens_now[field]]
		# Part A against the rest state. A pack field that held still at rest
		# and moves now is weather (lightning): skip this frame's pixels. What
		# moved at rest already left its pixels out of the stable mask.
		var look_now := appearance_state(world)
		var stepped := moved_fields(last_look, look_now)
		last_look = look_now
		var weather := stepped.any(func(field): return str(field).begins_with("pack:") and not animated.has(field))
		var look_moved := judged(moved_fields(look, look_now), animated)
		for field in look_moved:
			if field in looks_moved: continue
			looks_moved.append(field)
			look_changes[field] = "%s -> %s (frame %d)" % [look[field], look_now.get(field), frame]
		var image := render_frame(host)
		recorded.append({"frame": frame, "weather": weather, "data": image.get_data() if image != null else PackedByteArray(),
				"boxes": pane_boxes(host, rest.size)})
		trace.append({"case": label, "frame": frame, "ms": Time.get_ticks_msec(), "sliding": is_instance_valid(space._slide),
				"edges": [now.x, now.y, now.z, now.w], "pane": [rect.position.x, rect.position.y, rect.size.x, rect.size.y],
				"layout_pane": _rect_list(view.pane_rects.get(key, Rect2())), "tile_slide": view.tile_slide != null,
				"sheet_offset": [view.drawn_sheet_offset().x, view.drawn_sheet_offset().y],
				"corner": [corner.x, corner.y], "expected": [expected.x, expected.y], "track": track,
				"roundtrip": roundtrip, "lens_moved": changed, "appearance_moved": look_moved, "weather": weather,
				"mode": mode, "camera_drift": camera_drift, "sheet_drift": sheet_drift, "typing_drift": typing_drift,
				"camera_held": view.call("_camera_held") if view.has_method("_camera_held") else null,
				"main_zoom": float(view.main_frame().zoom), "main_center": [view.main_frame().center.x, view.main_frame().center.y],
				"lens_changes": lens_changes(lens, lens_now, changed),
				"typing_ms": typing_ms, "toggled_ms": Time.get_ticks_msec() - toggled,
				"typing_fx": typing_trace(world) if mode == "typing" else {}})
		if save_frames:
			root.get_texture().get_image().save_png(evidence.path_join("%s-%03d.png" % [label, frame]))
		quiet = 0 if is_instance_valid(space._slide) else quiet + 1
	var travel := Vector2(edges(space).x - start_edges.x, edges(space).z - start_edges.z).length()
	check(frame < LIMIT_FRAMES, "%s: the slide ends within %d frames" % [label, LIMIT_FRAMES])
	check(travel > 4.0, "%s: the docks' left or top edge moved %.1f px" % [label, travel])
	print("%s (%s, window %s): world camera drift worst %.3f px at the sheet's corners (frame %s), %.3f px off the sheet (frame %s); terminal fitting (sheet as drawn) worst %.3f px" % [
			label, mode, root.size, worst_camera.corners, worst_camera_frame.get("corners", "-"), worst_camera.off,
			worst_camera_frame.get("off", "-"), worst_fitting])
	_report(judges(mode, "camera"), moved.is_empty(), "%s: camera, lens and scenery stay put (moved: %s)" % [label, moved])
	for field in moved:
		print("LENS_MOVED %s %s: largest component change %.15f at frame %d; before Cmd+B %s, then %s" % [
				label, field, lens_worst[field][0], lens_worst[field][1], var_to_str(lens[field]), var_to_str(lens_worst[field][2])])
	_report(judges(mode, "camera"), worst_camera.corners <= CAMERA_DRIFT_PX and worst_camera.off <= CAMERA_DRIFT_PX,
			"%s: the world camera stays fixed: fixed points move <= %.2f px (corners %.3f, off the sheet %.3f)" % [
			label, CAMERA_DRIFT_PX, worst_camera.corners, worst_camera.off])
	if mode == "typing":
		check(not control.is_empty() and worst_typing <= TYPING_DRIFT_PX,
				"%s: Cmd+B adds <= %.1f px to the typing camera's own motion (worst %.3f px, frame %d; control %d frames, repeat %.3f px)" % [
				label, TYPING_DRIFT_PX, worst_typing, worst_typing_frame, control.size(), noise[0]])
		check(typing_uncovered == 0, "Cannot judge %s: %d frames after Cmd+B fall outside the control's %.0f-%.0f ms since the last key" % [
				label, typing_uncovered, control[0][0] if not control.is_empty() else 0.0, control[-1][0] if not control.is_empty() else 0.0])
		# The next typing run starts from the cursor this one did.
		await erase_burst(host)
	_report(judges(mode, "sheet_offset"), worst_sheet < .01, "%s: the sheet stays at rest (offset up to %.2f px)" % [label, worst_sheet])
	_report(judges(mode, "glass"), worst_fitting <= CAMERA_DRIFT_PX,
			"%s: the glass sheet stays put: its corners move <= %.2f px (worst %.3f)" % [label, CAMERA_DRIFT_PX, worst_fitting])
	_report(judges(mode, "track"), worst_track <= TRACK_PX, "%s: the pane's corner rides the docks' edge (worst %.2f px)" % [label, worst_track])
	_report(judges(mode, "track"), backwards.is_empty(), "%s: the pane only moves with the slide %s" % [label, backwards])
	check(missed.is_empty(), "%s: hit test round trip stays on the pane (worst %.3f px) %s" % [label, worst_roundtrip, missed])
	var unjudged := animated.keys().filter(func(field): return not str(field).begins_with("pack:"))
	print("%s: rest baseline %d frames; moved on their own, not judged: %s; pack fields moving: %d" % [label, rest.frames,
			unjudged, animated.keys().filter(func(field): return str(field).begins_with("pack:")).size()])
	_report(judges(mode, "look"), looks_moved.is_empty(), "%s: lighting, exposure, lens focus and sheet glass stay put (moved: %s)" % [label, look_changes])
	if judges(mode, "look"): pixel_checks(label, rest, recorded)
	return true

## A judged check, or for this mode only reported (NOTE, never a failure).
func _report(judged_here: bool, ok: bool, message: String) -> void:
	if judged_here: check(ok, message)
	else: print("NOTE (not judged) %s %s" % ["ok" if ok else "differs", message])

## Part B: per frame, the render's stable pixels outside the panes stay in
## the range they held at rest. Weather frames are skipped and counted.
func pixel_checks(label: String, rest: Dictionary, recorded: Array) -> void:
	var worst := {"max": 0, "p99": 0, "mean": 0.0}
	var worst_frame := {}
	var judged_frames := 0
	var weather_frames := 0
	var fewest := -1
	for row in recorded:
		if row.weather:
			weather_frames += 1
			continue
		var metrics := pixel_metrics(rest, row.data, row.boxes)
		for item in trace:
			if item.case == label and item.frame == row.frame: item["pixels"] = metrics
		fewest = metrics.pixels if fewest < 0 else mini(fewest, metrics.pixels)
		if metrics.pixels < MIN_PIXELS: continue
		judged_frames += 1
		for name in worst:
			if metrics[name] > worst[name]:
				worst[name] = metrics[name]
				worst_frame[name] = {"frame": row.frame, "shift": metrics.shift, "over_box": metrics.over_box}
	print("%s: pixels judged in %d of %d frames (%d weather), fewest stable pixels %d at %d px wide; worst max %d p99 %d mean %.2f /255 %s" % [
			label, judged_frames, recorded.size(), weather_frames, fewest, rest.size.x, worst.max, worst.p99, worst.mean, worst_frame])
	if judged_frames == 0:
		print("%s: CANNOT JUDGE PIXELS: no frame had %d stable pixels outside the panes" % [label, MIN_PIXELS])
		return
	check(worst.max <= PIXEL_MAX, "%s: backdrop and glass pixel max change %d <= %d /255 %s" % [label, worst.max, PIXEL_MAX, worst_frame.get("max", {})])
	check(worst.p99 <= PIXEL_P99, "%s: backdrop and glass pixel p99 change %d <= %d /255 %s" % [label, worst.p99, PIXEL_P99, worst_frame.get("p99", {})])
	check(worst.mean <= PIXEL_MEAN, "%s: backdrop and glass pixel mean change %.2f <= %.1f /255 %s" % [label, worst.mean, PIXEL_MEAN, worst_frame.get("mean", {})])

## One handoff frame: the world camera's fixed points (window px), the corner
## pane's corners as drawn (view px) and the hit test at its centre.
func handoff_sample(host: Node, points: Dictionary, key: String, space: Control) -> Dictionary:
	var view: Control = host.workspace_view
	var rect: Rect2 = view.shown_rect(key) if view.pane_rects.has(key) else Rect2()
	var center := rect.get_center()
	var back: Vector2 = view.canvas_point_at(view.view_point(center))
	var zooming: bool = view._inspect_tween != null and view._inspect_tween.is_running()
	var reflow: bool = is_instance_valid(view._fit_reflow)
	var world: Node = host.world
	return {"camera": projected(host, points), "corners": [view.view_point(rect.position), view.view_point(rect.end)],
			"roundtrip": back.distance_to(center) if rect.has_point(back) else 1e6, "overview": view.overview,
			"moving": zooming or reflow or is_instance_valid(space._slide), "sheet_scale": view.drawn_sheet_scale(),
			# A fit's reflow hold shows the captured frame over the workspace.
			"holding": reflow and view._fit_reflow.holding(), "area": view.content_rect(),
			# Diagnostics: what the world camera is made of now.
			"inputs": {"navigation": [view.navigation_center.x, view.navigation_center.y, view.navigation_zoom],
				"world": [view.world_camera_center().x, view.world_camera_center().y, view.world_camera_zoom()],
				"camera": [world._navigation_camera_center().x, world._navigation_camera_center().y, world._navigation_camera_zoom()],
				"content": [view.drawn_sheet_offset().x, view.drawn_sheet_offset().y, view.drawn_sheet_scale()],
				"region": _rect_list(view.camera_region(false).rect()), "docks": [view.dock_insets.x, view.dock_insets.y, view.dock_insets.z, view.dock_insets.w],
				"navigation_camera": world.navigation_camera_active, "held": not view._camera_hold.is_empty(), "carried": not view._carried.is_empty(),
				"uses_navigation": view.uses_navigation_camera(), "main_frame": _frame_list(view.main_frame()),
				# Which controller frames the world: Main's typing camera or navigation's.
				"fx": _controller_list(world.fx_camera), "nav": _controller_list(world.navigation_camera),
				"fx_applied": [world.fx_cam_zoom, world.fx_cam_pan.x, world.fx_cam_pan.y, world.fx_cam_tilt.x, world.fx_cam_tilt.y, world.gesture_zoom],
				# The sheet's page on the wall (applied, and as it would be refit now),
				# the camera as displayed, and what else can frame it.
				"sheet_window": _rect_list(world._sheet_window_applied), "sheet_window_now": _rect_list(world._sheet_window()),
				"uv": [world.uv_origin.x, world.uv_origin.y, world.uv_origin.z, world.uv_du.length(), world.uv_dv.length()],
				"eye": [world.proj_eye.x, world.proj_eye.y, world.proj_eye.z], "lens": [world.proj_rect.x, world.proj_rect.y, world.proj_rect.z, world.proj_rect.w],
				# The same frame before the adaptive projection filter (pure reads).
				"unfiltered": _frame_eye_lens(world._unfitted_camera_fx_frame(world._camera_base_frame(world.pose_eye, world.pose_forward, world.pose_up, world.pose_half_x))),
				"flight": world.camera_motion.moving, "owner": str(host.session_backend.size_owner(host.workspace_layout.active)) if host.session_backend.has_method("size_owner") else ""},
			"timing": _timing(view, space, world)}

## Diagnostics: when a handoff sample was taken and the clocks its motion
## reads. The dock slide samples the wall clock (DockSlidePath, a
## motion::SlideClock fed Time.get_ticks_usec()); Zoom To Main's tween steps on
## process time (_pace_inspection); the camera on fx_time. `slide.seconds` and
## `inspect.clock_s` are what their last frame sampled (pure reads).
func _timing(view: Control, space: Control, world: Node) -> Dictionary:
	var timing := {"tick_us": Time.get_ticks_usec(), "process_frame": Engine.get_process_frames(),
			"dt": root.get_process_delta_time(), "fx_time": float(world.fx_time) if is_instance_valid(world) else -1.0,
			"zooming": view._inspecting(), "tile_slide": view.tile_slide != null, "slide_insets": _insets_list(view._slide_insets),
			"reflow": is_instance_valid(view._fit_reflow), "camera_held": not view._camera_hold.is_empty(),
			"main_zoom": {"weight": float(view._main_zoom.get("weight", -1.0)), "carried": view._main_zoom.has("carried"),
				"follows": bool(view._main_zoom.get("follows", false))} if not view._main_zoom.is_empty() else {}}
	if view._inspect_tween != null and view._inspect_tween.is_valid():
		timing["inspect"] = {"tween_s": view._inspect_tween.get_total_elapsed_time(), "clock_from": view._inspect_clock_from,
				"clock_time": view._inspect_clock_time, "clock_s": float(view._inspect_clock.elapsed())}
	var slide: Variant = space.get("_slide")
	if is_instance_valid(slide):
		var path: Variant = slide.get("_path")
		timing["slide"] = {"seconds": float(path.elapsed()) if path != null else -1.0, "started_us": slide.get("_started_usec"),
				"held_since_ms": slide.get("_held_since"), "captured": slide.get("_captured"),
				"visual": _insets_list(slide.get("_visual")), "target": _insets_list(slide.get("_target")), "layout": _insets_list(slide.get("_layout"))}
	return timing

## Diagnostics: insets as a list, empty when absent.
func _insets_list(value: Variant) -> Array:
	return [value.x, value.y, value.z, value.w] if value is Vector4 else []

## Diagnostics (not judged): the clocks behind judge_handoff's step `j` (the
## move from visible[j] to visible[j + 1]) and its neighbours. A late wall
## frame moves the slide's clock with the step; a jump of the geometry moves
## at a steady clock.
func print_step_timing(label: String, visible: Array, steps: Array, j: int, why: String) -> void:
	for k in range(maxi(j - 1, 0), mini(j + 2, steps.size())):
		var a: Dictionary = visible[k].get("timing", {})
		var b: Dictionary = visible[k + 1].get("timing", {})
		if a.is_empty() or b.is_empty(): continue
		var clock_ms := func(key: String, field: String) -> float:
			if not a.has(key) or not b.has(key) or float(a[key][field]) < 0.0 or float(b[key][field]) < 0.0: return NAN
			return (float(b[key][field]) - float(a[key][field])) * 1000.0
		print("%s: %s step %d %.2f px%s: wall %.1f ms over %d frames, dt %.4f s, slide clock %.1f ms (insets %s), fit clock %.1f ms, fx %.1f ms, zooming %s, held %s" % [
				label, why, k + 1, steps[k], " <-" if k == j else "", (int(b.tick_us) - int(a.tick_us)) / 1000.0,
				int(b.process_frame) - int(a.process_frame), float(b.dt), clock_ms.call("slide", "seconds"),
				b.get("slide", {}).get("visual", []), clock_ms.call("inspect", "clock_s"),
				(float(b.fx_time) - float(a.fx_time)) * 1000.0, b.zooming, b.camera_held])

## Diagnostics (not judged): where a pane corner turns back on an axis, by
## more than CAMERA_DRIFT_PX each way. One eased slide or fit never turns
## back; a second Cmd+B or a gesture may.
func print_reversals(label: String, visible: Array) -> void:
	for corner in 2:
		for axis in 2:
			var last := 0.0
			var last_frame := 0
			for i in range(1, visible.size()):
				var delta: float = Vector2(visible[i].corners[-1 if corner else 0])[axis] - Vector2(visible[i - 1].corners[-1 if corner else 0])[axis]
				if absf(delta) <= CAMERA_DRIFT_PX: continue
				if last != 0.0 and signf(delta) != signf(last):
					print("%s: the pane's %s corner turns back on %s at frame %d (%+.2f px, after %+.2f px at frame %d)" % [
							label, "far" if corner else "top-left", "xy"[axis], i, delta, last, last_frame])
				last = delta
				last_frame = i

## Diagnostics: a camera frame's eye and lens rect.
func _frame_eye_lens(frame: Dictionary) -> Array:
	if not frame.has("transform") or not frame.has("rect"): return []
	var eye: Vector3 = frame.transform.origin
	var lens: Vector4 = frame.rect
	return [eye.x, eye.y, eye.z, lens.x, lens.y, lens.z, lens.w]

## Diagnostics: a camera frame dictionary's centre and zoom.
func _frame_list(frame: Dictionary) -> Array:
	var center: Vector2 = frame.get("center", Vector2.INF)
	return [center.x, center.y, float(frame.get("zoom", 0.0))]

## Diagnostics: a TerminalCameraController's state, empty when absent.
func _controller_list(controller: Node) -> Dictionary:
	if not is_instance_valid(controller): return {}
	return {"zoom": [controller.zoom, controller.target_zoom], "pan": [controller.render_pan.x, controller.render_pan.y, controller.framing_pan.x, controller.framing_pan.y],
			"tilt": [controller.tilt.x, controller.tilt.y, controller.framing_tilt.x, controller.framing_tilt.y],
			"visible": _rect_list(controller.visible_rect), "follow": _rect_list(controller.follow_rect),
			"adaptive": controller.adaptive_enabled, "typing": controller.was_typing}

## The window as rendered now, PIXEL_WIDTH wide, RGB8.
func window_image() -> Image:
	var image := root.get_texture().get_image()
	if image == null or image.is_empty(): return null
	image.convert(Image.FORMAT_RGB8)
	image.resize(PIXEL_WIDTH, maxi(1, roundi(image.get_height() * float(PIXEL_WIDTH) / image.get_width())), Image.INTERPOLATE_BILINEAR)
	return image

## Per-channel change between two window_image()s, /255: max and p99.
func image_change(a: Image, b: Image) -> Dictionary:
	if a == null or b == null or a.get_size() != b.get_size(): return {"max": 255, "p99": 255}
	var x: PackedByteArray = a.get_data()
	var y: PackedByteArray = b.get_data()
	var histogram := PackedInt32Array()
	histogram.resize(256)
	for i in x.size(): histogram[absi(x[i] - y[i])] += 1
	var worst := 0
	var p99 := 0
	var seen := 0
	for level in 256:
		if histogram[level] == 0: continue
		worst = level
		seen += histogram[level]
		if seen < x.size() * .99: p99 = level + 1
	return {"max": worst, "p99": mini(p99, worst)}

## How far anything moved between two handoff samples (px).
func handoff_step(a: Dictionary, b: Dictionary) -> float:
	var worst := 0.0
	for moved in drift(a.camera, b.camera).values(): worst = maxf(worst, moved)
	for i in a.corners.size(): worst = maxf(worst, Vector2(a.corners[i]).distance_to(b.corners[i]))
	return worst

## Runs `action`, then samples every frame until the view is still for
## TAIL_FRAMES frames after its animations end. Returns the samples, the
## first one before `action`.
func handoff_motion(label: String, host: Node, points: Dictionary, key: String, space: Control, action: Callable) -> Array:
	var frames := [handoff_sample(host, points, key, space)]
	var frames_setting := OS.get_environment("DOCK_SLIDE_FRAMES")
	var save_frames := not evidence.is_empty() and (frames_setting == "1" if frames_setting in ["0", "1"] else not _scenery)
	var before := window_image()
	var held_change := {"max": 0, "p99": 0}
	var capture_change := {"max": -1, "p99": -1}
	if _owner_active and is_instance_valid(_owner): _owner.report_main_activity()
	action.call()
	var still := 0
	for frame in LIMIT_FRAMES:
		await process_frame
		if _owner_active and is_instance_valid(_owner): _owner.report_main_activity()
		var sample := handoff_sample(host, points, key, space)
		frames.append(sample)
		if sample.holding:
			# The reflow hold shows the frame from before the fit.
			var change := image_change(before, window_image())
			held_change = {"max": maxi(held_change.max, change.max), "p99": maxi(held_change.p99, change.p99)}
			var workspace: Variant = host.workspace_view._fit_reflow.get("_workspace")
			if capture_change.max < 0 and workspace is SubViewport and is_instance_valid(workspace):
				# Diagnostic: the hold's own capture, before the overlay draws it.
				var capture: Image = workspace.get_texture().get_image()
				if capture != null and not capture.is_empty():
					if save_frames: capture.save_png(evidence.path_join("%s-capture.png" % label))
					capture.convert(Image.FORMAT_RGB8)
					capture.resize(PIXEL_WIDTH, maxi(1, roundi(capture.get_height() * float(PIXEL_WIDTH) / capture.get_width())), Image.INTERPOLATE_BILINEAR)
					capture_change = image_change(before, capture)
		if save_frames: root.get_texture().get_image().save_png(evidence.path_join("%s-%03d.png" % [label, frame + 1]))
		var replaying := replay_step(host.workspace_view)
		still = still + 1 if not replaying and not sample.moving and handoff_step(frames[-2], sample) <= CAMERA_DRIFT_PX else 0
		var groups := drift(frames[-2].camera, sample.camera)
		trace.append({"case": label, "frame": frame + 1, "step": handoff_step(frames[-2], sample), "overview": sample.overview,
				"moving": sample.moving, "holding": sample.holding, "roundtrip": sample.roundtrip, "sheet_scale": sample.sheet_scale,
				"corner": [sample.corners[0].x, sample.corners[0].y], "camera_corners": groups.get("corners", 0.0),
				"camera_off": groups.get("off", 0.0), "area": _rect_list(sample.area), "inputs": sample.inputs,
				"far": [sample.corners[-1].x, sample.corners[-1].y], "timing": sample.timing})
		if still >= TAIL_FRAMES: break
	check(still >= TAIL_FRAMES, "%s: the view comes to rest within %d frames" % [label, LIMIT_FRAMES])
	var holds := frames.filter(func(sample): return sample.holding).size()
	if holds > 0:
		check(held_change.p99 <= PIXEL_P99, "%s: the reflow hold shows the frame from before it in %d frames (p99 %d <= %d /255, max %d; its capture alone p99 %d, max %d, not judged)" % [
				label, holds, held_change.p99, PIXEL_P99, held_change.max, capture_change.p99, capture_change.max])
	return frames

## DOCK_SLIDE_REPLAY_ZOOMS: steps the claimed fit's tween (paused) so that
## this frame shows the next recorded zoom; once they are spent, finishes it.
## Zooms the tween has already reached (within 1e-4) are skipped. The driver
## leaves out the recorded first visible zoom: the tween steps it itself.
## Returns whether it stepped.
func replay_step(view: Control) -> bool:
	if _replay_zooms.is_empty() and not _replay_finish: return false
	var tween: Tween = view._inspect_tween
	if tween == null or not tween.is_valid() or view._main_zoom.is_empty() or view._main_zoom.has("carried"): return false
	if is_instance_valid(view._fit_reflow) and view._fit_reflow.holding(): return false
	tween.pause()
	var seconds: float = view._inspection.seconds()
	var elapsed := tween.get_total_elapsed_time()
	if _replay_zooms.is_empty():
		_replay_finish = false
		_replay_log.append({"finish": elapsed})
		tween.custom_step(seconds - elapsed + 0.001)
		return true
	var goal: Dictionary = view._main_zoom_goal()
	var start_center: Vector2 = view._main_zoom.start_center
	var start_zoom: float = view._main_zoom.start_zoom
	var rising: bool = float(goal.zoom) > start_zoom
	var at := func(t: float) -> float: return view._inspection.sample(start_center, start_zoom, goal.center, goal.zoom, clampf(t / seconds, 0.0, 1.0)).z
	var now: float = at.call(elapsed)
	var target: float = _replay_zooms.pop_front()
	# Already shown (the tween's own steps): skip it, and do not add a frame.
	var reached := func(zoom: float) -> bool: return (zoom <= now + 1e-4) if rising else (zoom >= now - 1e-4)
	while reached.call(target) and not _replay_zooms.is_empty():
		target = _replay_zooms.pop_front()
	if reached.call(target):
		_replay_finish = false
		_replay_log.append({"finish": elapsed})
		tween.custom_step(seconds - elapsed + 0.001)
		return true
	_replay_finish = _replay_zooms.is_empty()
	var low := elapsed
	var high := seconds
	for i in 60:
		var middle := (low + high) * 0.5
		if (at.call(middle) < target) == rising: low = middle
		else: high = middle
	tween.custom_step(maxf(low - elapsed, 0.0))
	_replay_log.append({"zoom": target, "time": low, "progress": low / seconds, "shown": view.navigation_zoom})
	return true

## No frame of `frames` jumps: each step stays within HANDOFF_SPIKE times its
## larger neighbour (an animation eases in and out; a jump stands alone), and
## the hit test stays on the pane.
func judge_handoff(label: String, frames: Array) -> void:
	# What shows: frames a reflow hold covers show the captured frame instead.
	# Across a hold the pane's top-left is judged (the fit registers it where
	# the held frame showed it; a claim may resize the pane, so its far corner
	# is reported); the world crossfades with the held frame (reported).
	var visible := frames.filter(func(sample): return not sample.holding)
	var steps := []
	for i in range(1, visible.size()):
		var bridged: bool = frames.find(visible[i]) - frames.find(visible[i - 1]) > 1
		if not bridged:
			steps.append(handoff_step(visible[i - 1], visible[i]))
			continue
		var pane := Vector2(visible[i - 1].corners[0]).distance_to(visible[i].corners[0])
		var far := Vector2(visible[i - 1].corners[-1]).distance_to(visible[i].corners[-1])
		var world := 0.0
		for moved in drift(visible[i - 1].camera, visible[i].camera).values(): world = maxf(world, moved)
		print("%s: across the reflow hold the pane's top-left moves %.2f px (judged); its far corner %.2f px, the world %.2f px (crossfaded, not judged)" % [label, pane, far, world])
		steps.append(pane)
	var jump := ""
	var jumped := -1
	for i in steps.size():
		var neighbour := maxf(steps[i - 1] if i > 0 else 0.0, steps[i + 1] if i + 1 < steps.size() else 0.0)
		if steps[i] > HANDOFF_SPIKE * neighbour + CAMERA_DRIFT_PX and jump.is_empty():
			jump = "frame %d moves %.2f px, its neighbours %.2f" % [i + 1, steps[i], neighbour]
			jumped = i
	check(jump.is_empty(), "%s: no frame jumps (largest step %.2f px) %s" % [label, steps.max() if not steps.is_empty() else 0.0, jump])
	# Diagnostics: the clocks behind the jump, or behind the largest step.
	if not steps.is_empty():
		var largest := steps.find(steps.max())
		if jumped >= 0: print_step_timing(label, visible, steps, jumped, "jump")
		if largest != jumped: print_step_timing(label, visible, steps, largest, "largest")
	print_reversals(label, visible)
	var worst := 0.0
	for sample in frames: worst = maxf(worst, sample.roundtrip)
	check(worst <= ROUNDTRIP_PX, "%s: hit tests stay on the pane (worst %.3f px)" % [label, worst])

## DOCK_SLIDE_HANDOFF: leaves another owner's held Main View and returns.
## Returns false when it cannot be judged.
func handoff_case(host: Node, space: Control, other: Node) -> bool:
	var view: Control = host.workspace_view
	_owner = other
	_owner_active = true
	var key := corner_pane(view)
	var moving: String = await camera_comes_to_rest(host.world, "before the handoff")
	if not moving.is_empty() or space.panels_hidden or view.overview or key.is_empty():
		check(false, "Cannot judge the handoff: %s" % (moving if not moving.is_empty() else "not Main View with the docks shown"))
		return false
	var points := anchors(host.world)
	var toggle := func(): HostActions.run(host, "ToggleSidePanels")
	# Cmd+B: the camera holds and the content takes the docks' area.
	var hide: Array = await handoff_motion("handoff-hide", host, points, key, space, toggle)
	var start: Dictionary = hide[0]
	if view._camera_hold.is_empty() or is_equal_approx(view.drawn_sheet_scale(), 1.0):
		check(false, "Cannot judge the handoff: Cmd+B did not hold the camera (sheet scale %.3f)" % view.drawn_sheet_scale())
		return false
	var held := 0.0
	for i in range(1, hide.size()):
		for moved in drift(start.camera, hide[i].camera).values(): held = maxf(held, moved)
	check(held <= CAMERA_DRIFT_PX, "handoff-hide: the world camera holds (%.3f px)" % held)
	judge_handoff("handoff-hide", hide)
	# Navigation leaves the held Main View, animated.
	var fit: Array = await handoff_motion("handoff-fit-all", host, points, key, space, func(): HostActions.run(host, "FitToAllPanes"))
	if not view.overview:
		check(false, "Cannot judge the handoff: Fit To All Panes stayed in Main View")
		return false
	judge_handoff("handoff-fit-all", fit)
	# Cmd+B while zoomed out moves nothing.
	var navigated: Array = await handoff_motion("handoff-show-zoomed-out", host, points, key, space, toggle)
	var worst := 0.0
	for i in range(1, navigated.size()): worst = maxf(worst, handoff_step(navigated[0], navigated[i]))
	check(worst <= CAMERA_DRIFT_PX, "handoff-show-zoomed-out: Cmd+B moves neither the world nor the panes (%.3f px)" % worst)
	judge_handoff("handoff-show-zoomed-out", navigated)
	# Zoom To Main while the owner is active: this window's claim is declined
	# and Main View lands as it started: the held camera, the docks' fit.
	var back: Array = await handoff_motion("handoff-main", host, points, key, space, func(): HostActions.run(host, "FitToMainView"))
	judge_handoff("handoff-main", back)
	var landed: Dictionary = back[-1]
	check(not landed.overview, "handoff-main: Main View is back")
	check(landed.area.is_equal_approx(start.area), "handoff-main: the owner keeps the area (%s, was %s)" % [landed.area, start.area])
	var off := handoff_step(start, landed)
	check(off <= CAMERA_DRIFT_PX, "handoff-main: Main View lands where it started (%.3f px)" % off)
	# The owner goes quiet past the server's quiet period (3 s): Fit To Main
	# View's claim is accepted (RemoteSessionBackend.main_refit_needed),
	# behind a reflow hold; the area becomes this window's.
	_owner_active = false
	await create_timer(3.5).timeout
	var again: Array = await handoff_motion("handoff-fit-all-again", host, points, key, space, func(): HostActions.run(host, "FitToAllPanes"))
	judge_handoff("handoff-fit-all-again", again)
	for zoom in OS.get_environment("DOCK_SLIDE_REPLAY_ZOOMS").split(",", false): _replay_zooms.append(float(zoom))
	var replayed := _replay_zooms.size()
	var claimed: Array = await handoff_motion("handoff-main-claim", host, points, key, space, func(): HostActions.run(host, "FitToMainView"))
	_replay_zooms.clear()
	if replayed > 0:
		print("handoff-main-claim: replayed %d zooms: %s" % [replayed, JSON.stringify(_replay_log)])
		check(not _replay_finish and _replay_log.size() > 0, "handoff-main-claim: the replay drove the fit to its end")
	judge_handoff("handoff-main-claim", claimed)
	check(not claimed[-1].overview, "handoff-main-claim: Main View is back")
	var held_frames := claimed.filter(func(sample): return sample.holding).size()
	print("handoff: hide %d, fit all %d, show zoomed out %d, main %d frames, landed %.3f px from the start; claim: area %s -> %s, %d frames held" % [
			hide.size(), fit.size(), navigated.size(), back.size(), off, start.area, claimed[-1].area, held_frames])
	return true

func finish(code: int) -> void:
	if not evidence.is_empty():
		FileAccess.open(evidence.path_join("dock-slide-3d.json"), FileAccess.WRITE).store_string(JSON.stringify(trace, "  "))
	if is_instance_valid(client): client.queue_free()
	await process_frame
	await process_frame
	quit(code)

func run() -> void:
	if OS.get_environment("GRAFFITTY_EFFECT_FIXTURE") != "1" or DisplayServer.get_name() == "headless":
		printerr("Requires a windowed renderer and an isolated session-effects fixture")
		quit(2)
		return
	var window := OS.get_environment("DOCK_SLIDE_WINDOW")
	if not window.is_empty():
		var parts := window.to_lower().split("x")
		if parts.size() != 2 or not parts[0].is_valid_int() or not parts[1].is_valid_int():
			printerr("DOCK_SLIDE_WINDOW must be WxH, not %s" % window)
			quit(2)
			return
		var requested := Vector2i(int(parts[0]), int(parts[1]))
		root.size = requested
		await process_frame
		await process_frame
		# A screen smaller than the request clamps the window: another aspect
		# than asked for cannot be judged as it.
		var aspect := float(root.size.x) / maxf(root.size.y, 1)
		print("Window %s requested, %s applied" % [requested, root.size])
		if absf(aspect / (float(requested.x) / requested.y) - 1.0) > .02:
			check(false, "Cannot judge: window %s applied for %s" % [root.size, requested])
			await finish(2)
			return
	client = preload("res://scenes/SharedWorkspace.gd").new()
	client.launch_args = PackedStringArray(["--workspace=alpha", "--attach-session", "--plugin=flat-3d"])
	root.add_child(client)
	if not await until(func(): return client.host != null and client.host.active_terminal() != null):
		check(false, "Flat 3D fixture attaches")
		await finish(2)
		return
	var host: Node = client.host
	var view: Control = host.workspace_view
	check(host.current_world_id() == "flat-3d", "Flat 3D is active")
	var space: Control = ListDockSpace.for_window(host.get_window())
	if space.panels_hidden:
		HostActions.run(host, "ToggleSidePanels")
	if space._reserved == Vector4.ZERO:
		HostActions.run(host, "OpenPanel", {"name": "sessions"})
	await until(func(): return not is_instance_valid(space._slide) and space._reserved != Vector4.ZERO and not view.pane_rects.is_empty())
	# Let the camera, layout and scenery come to rest.
	await create_timer(1.0).timeout
	var main: Dictionary = view.main_frame()
	var problem := ""
	if space._reserved.x <= 0.0 and space._reserved.z <= 0.0:
		# Window sizes are output pixels; docks lay out in logical ones.
		var logical := Vector2(root.get_visible_rect().size)
		problem = "no left or top dock to slide: %s; window %s px is %s logical (content scale %.2f), a sidebar needs %.0f logical px wide" % [
				space._reserved, root.size, logical, root.content_scale_factor, space.center_minimum() + ListDockSpace.MIN_PANEL + 2.0 * space.gap()]
	elif view.overview or view.uses_navigation_camera():
		problem = "not in Main View"
	elif not is_equal_approx(float(main.zoom), 1.0):
		problem = "Main View is scaled (%s), not a local layout" % main.zoom
	if not problem.is_empty():
		check(false, "Cannot judge: " + problem)
		await finish(2)
		return
	for label in ["hide", "show"]:
		if not await slide_case(label, host, space):
			await finish(2)
			return
		await create_timer(0.5).timeout
	if OS.get_environment("DOCK_SLIDE_TYPING") == "1":
		host.focus_pane(corner_pane(view))
		for label in ["typing-hide", "typing-show"]:
			if not await slide_case(label, host, space, "typing"):
				await finish(2)
				return
			await create_timer(0.5).timeout
		var moving: String = await camera_comes_to_rest(host.world, "after typing")
		if not moving.is_empty():
			check(false, "Cannot judge the cases after typing: " + moving)
			await finish(2)
			return
	if OS.get_environment("DOCK_SLIDE_FIXED") == "1":
		# This window's typing holds Main View for three seconds; let it lapse.
		await create_timer(3.5).timeout
		var other := await claim_fixed(host)
		if other == null:
			check(false, "Cannot judge: a second client's fixed Main View")
			await finish(2)
			return
		await create_timer(1.0).timeout
		var easing: String = await camera_comes_to_rest(host.world, "after the second client's claim")
		if not easing.is_empty():
			check(false, "Cannot judge the fixed cases: " + easing)
			await finish(2)
			return
		var fixed: Rect2 = view.content_rect()
		print("Fixed Main View %s in window %s: zoom %.3f, navigation camera %s, tile slide %s" % [
				fixed, root.size, float(view.main_frame().zoom), view.uses_navigation_camera(), view.main_frame().get("tile_slide", false)])
		for label in ["fixed-hide", "fixed-show"]:
			if not view.content_rect().is_equal_approx(fixed):
				check(false, "Cannot judge %s: this window took the area (%s, was %s)" % [label, view.content_rect(), fixed])
				await finish(2)
				return
			if not await slide_case(label, host, space, "fixed"):
				await finish(2)
				return
			await create_timer(0.5).timeout
		if OS.get_environment("DOCK_SLIDE_HANDOFF") == "1" and not await handoff_case(host, space, other):
			await finish(2)
			return
		other.queue_free()
	elif OS.get_environment("DOCK_SLIDE_HANDOFF") == "1":
		check(false, "Cannot judge: DOCK_SLIDE_HANDOFF needs DOCK_SLIDE_FIXED=1")
		await finish(2)
		return
	await finish(0 if failures.is_empty() else 1)
