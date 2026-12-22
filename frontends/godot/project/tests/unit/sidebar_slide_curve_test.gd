extends "res://tests/unit/test_case.gd"
## The straight Cmd+B slide's analytic curve tells uneven frame timing from
## real jumps (tests/sidebar_slide_curve.gd, used by
## tests/sidebar_toggle_jump_smoke.gd). Frame times and corner positions are
## recorded from real Flat 2D runs; the jumps are injected into them.
const SlideCurve := preload("res://tests/sidebar_slide_curve.gd")
const JUMP_PX := 24.0
const JUMP_RATIO := 2.5
const TOLERANCE := 1.0
## Hiding 308 px of docks: the slide's insets and the pane's rests.
const DOCKS := Vector4(308, 48, 0, 36)
const SHOWN := Vector2(316, 50)
const HIDDEN := Vector2(8, 50)

## 120 fps, hiding. Frame 15 came 15.2 ms after frame 14 while its
## neighbours came about 6 ms apart: 34.3 px against 13.4 and 13.6 px.
## Per frame: processing time, wall time since the slide began (-1 at rest),
## corner x.
const HIDE_T := [0.0, 12.0, 23.6, 33.8, 41.7, 46.5, 50.4, 58.1, 66.7, 72.3, 83.7, 92.8, 100.4, 108.3,
	114.2, 129.4, 135.7, 142.0, 148.5, 162.0, 165.0, 172.5, 186.0, 190.5, 202.1, 209.7, 212.8]
const HIDE_WALL := [-1.0, 5.0, 16.5, 26.8, 34.7, 39.4, 43.4, 51.1, 59.7, 65.3, 76.6, 85.7, 93.3, 101.3,
	107.1, 122.3, 128.6, 134.9, 141.5, 155.0, 157.9, 165.4, 178.9, 183.5, 195.0, -1.0, -1.0]
const HIDE_X := [316.0, 315.4451, 310.0422, 300.9123, 291.4689, 284.8281, 278.8298, 266.0836, 250.1403,
	239.0556, 215.0412, 194.7807, 177.4377, 159.1080, 145.6588, 111.3716, 97.7544, 84.6481, 71.7437,
	47.8721, 43.1924, 32.4464, 17.5392, 13.9978, 8.5676, 8.0, 8.0]

## 30 fps, showing. Frame 4 came 42.2 ms after frame 3: the slide clock
## advanced 40 ms, not 42.2 (motion::SlideClock).
const SHOW_T := [0.0, 39.4, 66.6, 91.0, 133.2, 159.7, 198.7, 231.0, 268.3, 297.2]
const SHOW_WALL := [-1.0, 5.7, 32.9, 57.4, 99.6, 126.0, 165.1, 197.3, -1.0, -1.0]
const SHOW_X := [8.0, 8.7448, 30.2985, 69.4504, 155.8776, 215.9116, 288.0517, 315.4449, 316.0, 316.0]


## Panes at y 50 from recorded x values.
func _panes(xs: Array) -> Array:
	return xs.map(func(x): return Vector2(x, 50))


## Each frame's slide clock: SlideClock over its wall time; before the slide,
## 0; after it, its end.
func _clocks(walls: Array, secs: float) -> Array[float]:
	var inside := walls.filter(func(w): return w >= 0.0)
	var ticked := SlideCurve.clock_ms(inside)
	var clocks: Array[float] = []
	var k := 0
	for wall: float in walls:
		if wall >= 0.0:
			clocks.append(ticked[k])
			k += 1
		else:
			clocks.append(0.0 if k == 0 else secs * 1000.0)
	return clocks


func _classify(panes: Array, times: Array, clocks: Array[float], start: Vector2, end: Vector2, secs: float) -> Dictionary:
	var residual := SlideCurve.residuals(panes, clocks, start, end, secs)
	var kinds := SlideCurve.classify(SlideCurve.large_steps(panes, times, JUMP_PX, JUMP_RATIO), residual, TOLERANCE)
	kinds["worst"] = residual.max()
	return kinds


func test_the_slide_lasts_as_the_shared_motion_says() -> void:
	expect(is_equal_approx(SlideCurve.seconds(DOCKS, Vector4.ZERO), 0.2), "308 px of travel caps at 0.2 s")
	expect(is_equal_approx(SlideCurve.seconds(Vector4(100, 0, 0, 0), Vector4.ZERO), 0.16), "100 px: 0.12 s + 0.04 s")
	expect(SlideCurve.seconds(DOCKS, DOCKS) == 0.0, "no travel, no slide")
	expect(SlideCurve.progress(0.0, 0.2) == 0.0 and SlideCurve.progress(100.0, 0.2) == 0.5 and SlideCurve.progress(250.0, 0.2) == 1.0, "smoothstep over the slide")


func test_the_slide_clock_caps_a_late_frame_at_40_ms() -> void:
	var walls := SHOW_WALL.filter(func(w): return w >= 0.0)
	var clocks := SlideCurve.clock_ms(walls)
	var expected := [5.7, 32.9, 57.4, 97.4, 123.8, 162.9, 195.1]
	for i in expected.size():
		expect(absf(clocks[i] - expected[i]) < 0.01, "frame %d samples %.1f ms, not %.1f" % [i + 1, expected[i], clocks[i]])
	var stall := SlideCurve.clock_ms([10.0, 400.0, 410.0])
	expect(is_equal_approx(stall[1], 280.0) and is_equal_approx(stall[2], 290.0), "a stall drops at most 120 ms, then keeps pace: %s" % [stall])


## The reljump120 failure: the old rule calls frame 15 a jump; it is on the
## curve at both frames' clocks, so it is frame timing.
func test_uneven_frame_times_on_the_curve_are_timing_not_jumps() -> void:
	var secs := SlideCurve.seconds(DOCKS, Vector4.ZERO)
	var panes := _panes(HIDE_X)
	var kinds := _classify(panes, HIDE_T, _clocks(HIDE_WALL, secs), SHOWN, HIDDEN, secs)
	var large := SlideCurve.large_steps(panes, HIDE_T, JUMP_PX, JUMP_RATIO).filter(func(s): return s.large)
	expect(large.size() == 1 and large[0].frame == 15 and not large[0].hitch, "the distance rule flags frame 15 alone, not as a hitch: %s" % [large])
	expect(kinds.worst <= 0.2, "every recorded frame is on the curve (%.3f px off at worst)" % kinds.worst)
	expect(kinds.geometric.is_empty(), "no geometric jump: %s" % [kinds.geometric])
	expect(kinds.timing.size() == 1 and kinds.timing[0].frame == 15, "frame 15 is timing: %s" % [kinds.timing])


## 30 fps with a capped frame: on the curve at the slide clock; at the raw
## wall time frame 4 would look 5 px off.
func test_a_capped_late_frame_is_on_the_curve_at_the_slide_clock() -> void:
	var secs := SlideCurve.seconds(Vector4.ZERO, DOCKS)
	var panes := _panes(SHOW_X)
	var kinds := _classify(panes, SHOW_T, _clocks(SHOW_WALL, secs), HIDDEN, SHOWN, secs)
	expect(kinds.worst <= 0.2, "every frame is on the curve at its clock (%.3f px off at worst)" % kinds.worst)
	expect(kinds.geometric.is_empty(), "no geometric jump: %s" % [kinds.geometric])
	var wall_off := Vector2(panes[4]).distance_to(SlideCurve.expected(HIDDEN, SHOWN, SHOW_WALL[4], secs))
	expect(wall_off > 5.0, "the raw wall time misplaces frame 4 by %.2f px" % wall_off)


## The same real frame times, with the pane drawn 30 px ahead from frame 15
## on (a snap that the slide then carries): geometric, and off the curve.
func test_a_snap_during_the_slide_is_a_geometric_jump() -> void:
	var secs := SlideCurve.seconds(DOCKS, Vector4.ZERO)
	var xs := HIDE_X.duplicate()
	for i in range(15, 25): xs[i] = maxf(xs[i] - 30.0, 8.0)
	var panes := _panes(xs)
	var kinds := _classify(panes, HIDE_T, _clocks(HIDE_WALL, secs), SHOWN, HIDDEN, secs)
	expect(kinds.worst >= 29.0, "frames after the snap are off the curve (%.1f px)" % kinds.worst)
	expect(kinds.geometric.any(func(s): return s.frame == 15), "frame 15 is a geometric jump: %s" % [kinds.geometric])
	expect(kinds.timing.is_empty(), "nothing is excused as timing: %s" % [kinds.timing])


## A step that the distance rule accepts can still be off the curve: the
## curve check fails it even with no large step at all.
func test_a_small_off_curve_frame_fails_the_curve_without_a_large_step() -> void:
	var secs := SlideCurve.seconds(DOCKS, Vector4.ZERO)
	var xs := HIDE_X.duplicate()
	xs[8] += 6.0
	var panes := _panes(xs)
	var kinds := _classify(panes, HIDE_T, _clocks(HIDE_WALL, secs), SHOWN, HIDDEN, secs)
	var large := SlideCurve.large_steps(panes, HIDE_T, JUMP_PX, JUMP_RATIO).filter(func(s): return s.large)
	expect(large.size() == 1 and large[0].frame == 15, "frame 8 adds no large step: %s" % [large])
	expect(kinds.worst >= 5.9, "frame 8 is %.1f px off the curve" % kinds.worst)
	expect(kinds.geometric.is_empty(), "and the distance rule alone misses it: %s" % [kinds.geometric])


## The relnav failure's shape: the corner rests, then lands 308 px away in
## one frame. With a curve the frame is off it; without one (navigation,
## residual -1) a large step can never be excused as timing.
func test_a_308_px_landing_stays_a_jump() -> void:
	var times := [0.0, 16.0, 33.0, 51.7, 68.0, 85.0]
	var panes := _panes([316.0, 315.6, 315.6, 8.0, 8.0, 8.0])
	var secs := SlideCurve.seconds(DOCKS, Vector4.ZERO)
	var clocks: Array[float] = [0.0, 10.0, 26.0, 44.7, 61.0, 78.0]
	var on_curve := _classify(panes, times, clocks, SHOWN, HIDDEN, secs)
	expect(on_curve.geometric.size() == 1 and on_curve.geometric[0].frame == 3, "off the curve: geometric at frame 3: %s" % [on_curve.geometric])
	var unknown: Array[float] = []
	unknown.resize(panes.size())
	unknown.fill(-1.0)
	var steps := SlideCurve.large_steps(panes, times, JUMP_PX, JUMP_RATIO)
	var without := SlideCurve.classify(steps, SlideCurve.residuals(panes, unknown, SHOWN, HIDDEN, secs), TOLERANCE)
	expect(without.geometric.size() == 1 and without.timing.is_empty(), "no curve: still geometric: %s" % [without])


func test_the_slide_clock_may_not_run_ahead_of_the_wall() -> void:
	var walls := [-1.0, 5.0, 16.5, 26.8, 34.7]
	expect(SlideCurve.clock_error(walls, [-1.0, 5.0, 16.5, 26.8, 34.7], 1.0)[0] <= 0.0, "a clock on the wall passes")
	var ahead := SlideCurve.clock_error(walls, [-1.0, 5.0, 16.5, 60.0, 70.0], 1.0)
	expect(ahead[0] > 30.0 and ahead[1] == 4, "a clock 35 ms ahead fails at frame 4: %s" % [ahead])
	var behind := SlideCurve.clock_error([10.0, 400.0], [10.0, 200.0], 1.0)
	expect(behind[0] > 0.0, "a clock 200 ms behind lags more than SlideClock allows: %s" % [behind])


# Cmd+B 100 ms before Zoom To Main lands (SlideCurve.navigation_residuals).
# Recorded from Flat 2D and 3D runs at 60 fps, hiding 308 px of docks;
# Cmd+B is frame 1. Per frame: corner x, y, zoom (terminal scale / 100),
# slide clock (ms, -1 outside the slide), processing time. The zoom lands
# (Main View) at frame 6.
const NAV_PRESSED := 1
const NAV_LANDED := 6
const NAV_X := [348.9953, 333.2741, 315.0061, 297.733, 251.6199, 239.2119, 186.0516, 161.3994, 120.9518,
	86.8831, 56.5414, 32.2775, 9.9487, 8.0]
const NAV_Y := [87.2725, 69.5833, 58.3932, 52.5072, 50.3143, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0]
const NAV_ZOOM := [0.898162, 0.946493, 0.977068, 0.99315, 0.999142, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]
const NAV_CLOCK := [-1.0, 1.7, 20.2, 31.7, 59.1, 65.2, 89.6, 100.3, 118.0, 133.8, 149.8, 165.6, 190.7, -1.0]
## Frame 4 came 27.4 ms after frame 3 while its neighbours came 11.5 and
## 6.1 ms apart: 46.2 px against 18.6 and 12.4 px.
const NAV_T := [219.1, 236.9, 255.4, 266.9, 294.3, 300.4, 324.8, 335.5, 353.2, 369.0, 385.0, 400.8, 425.9, 435.7]
const NAV_3D_X := [359.418, 339.0983, 324.3032, 313.1969, 292.7685, 271.6749, 235.0055, 192.1152, 160.4847,
	119.3913, 89.4835, 55.9831, 29.063, 13.7971]
const NAV_3D_Y := [99.0683, 76.3291, 62.0194, 54.2521, 50.8377, 50.0181, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0]
const NAV_3D_ZOOM := [0.865996, 0.928097, 0.967176, 0.988388, 0.997712, 0.999951, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]
const NAV_3D_CLOCK := [-1.0, 3.1, 10.4, 17.5, 34.3, 47.8, 67.2, 86.9, 100.7, 118.7, 132.6, 150.1, 168.1, 183.7]
const NAV_3D_T := [223.3, 235.1, 242.4, 249.5, 266.3, 279.8, 299.3, 318.9, 332.7, 350.7, 364.6, 382.1, 400.1, 415.8]
## An older build (Flat 2D, Cmd+B 260 ms before landing at frame 1): the
## zoom overshot to 1.05 and the corner snapped 156 px when it landed
## (frame 14).
const OLD_X := [545.2559, 542.1949, 536.7986, 527.9106, 513.6581, 450.2925, 392.0632, 334.4311, 284.5604, 242.6918,
	208.5389, 180.174, 168.5511, 164.3903, 8.0, 8.0, 8.0, 8.0, 8.0, 8.0]
const OLD_Y := [308.9742, 305.517, 299.5721, 290.1044, 275.5916, 220.5948, 177.2964, 138.0522, 105.4683, 80.9343,
	64.5374, 55.2597, 51.4434, 50.4224, 50.0, 50.0, 50.0, 50.0, 50.0, 50.0]
const OLD_ZOOM := [0.29242, 0.301866, 0.318152, 0.344183, 0.384286, 0.539262, 0.66395, 0.778522, 0.874297, 0.947797,
	0.9989, 1.030717, 1.04379, 1.047625, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]
const OLD_CLOCK := [-1.0, 1.7, 21.6, 35.4, 48.9, 88.9, 108.8, 122.3, 130.4, 139.3, 151.4, 172.2, 184.8,
	-1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0]
const OLD_T := [54.1, 65.9, 85.7, 99.5, 113.0, 162.6, 182.5, 196.1, 204.2, 213.0, 225.2, 245.9, 258.6, 286.2,
	295.1, 315.7, 326.7, 346.4, 361.7, 378.4]
const OLD_LANDED := 14


func _nav_panes(xs: Array, ys: Array) -> Array:
	var panes := []
	for i in xs.size(): panes.append(Vector2(xs[i], ys[i]))
	return panes


## Residuals for a run zooming from Overview (0.2857) to Main View, landing
## at frame `landed`, with the corner resting at HIDDEN once the docks hid.
## Not the last frame: the 3D run's last frame is still sliding (clock
## 183.7 of 200 ms, x 13.8).
func _nav_residuals(panes: Array, zooms: Array, clocks: Array, landed: int, pressed: int, start_zoom: float,
		sheet_slides: bool) -> Array[float]:
	var flags := []
	for i in panes.size(): flags.append(i >= landed)
	var path := {"start_zoom": start_zoom, "end_zoom": zooms[-1], "rest": HIDDEN, "travel": Vector2(308, 0),
		"centre": Vector2(640, 416), "sheet_slides": sheet_slides, "seconds": SlideCurve.seconds(DOCKS, Vector4.ZERO)}
	return SlideCurve.navigation_residuals(panes, zooms, clocks, flags, pressed, path)


func _worst(residual: Array) -> float:
	return residual.reduce(func(m, r): return maxf(m, r), 0.0)


func _nav_kinds(panes: Array, times: Array, residual: Array) -> Dictionary:
	return SlideCurve.classify(SlideCurve.large_steps(panes, times, JUMP_PX, JUMP_RATIO), residual, TOLERANCE)


func test_a_late_frame_on_the_zoom_and_slide_path_is_timing() -> void:
	var panes := _nav_panes(NAV_X, NAV_Y)
	var residual := _nav_residuals(panes, NAV_ZOOM, NAV_CLOCK, NAV_LANDED, NAV_PRESSED, 0.2857147, false)
	expect(residual[0] == -1.0, "before Cmd+B: no path (%s)" % residual[0])
	expect(residual.slice(NAV_PRESSED).all(func(r): return r >= 0.0), "every frame from Cmd+B on has a path: %s" % [residual])
	expect(_worst(residual) <= 0.2, "Flat 2D follows the path within 0.2 px: %s" % [residual])
	var kinds := _nav_kinds(panes, NAV_T, residual)
	expect(kinds.timing.size() == 1 and kinds.timing[0].frame == 4, "the 46 px step at frame 4 is timing: %s" % [kinds])
	expect(kinds.geometric.is_empty(), "no jumps: %s" % [kinds.geometric])


func test_a_3d_world_follows_the_path_with_the_sheet_offset() -> void:
	var panes := _nav_panes(NAV_3D_X, NAV_3D_Y)
	var residual := _nav_residuals(panes, NAV_3D_ZOOM, NAV_3D_CLOCK, NAV_LANDED, NAV_PRESSED, 0.2856799, true)
	expect(_worst(residual) <= 0.2, "Flat 3D follows the path within 0.2 px: %s" % [residual])
	panes[7] += Vector2(2, 0)
	var shifted := _nav_residuals(panes, NAV_3D_ZOOM, NAV_3D_CLOCK, NAV_LANDED, NAV_PRESSED, 0.2856799, true)
	expect(shifted[7] > 1.9, "a 2 px shift after landing is off the path: %s" % shifted[7])


func test_a_30_px_outlier_fails_whichever_way_it_moves() -> void:
	for dx in [30.0, -30.0]:
		var panes := _nav_panes(NAV_X, NAV_Y)
		panes[4] += Vector2(dx, 0)
		var residual := _nav_residuals(panes, NAV_ZOOM, NAV_CLOCK, NAV_LANDED, NAV_PRESSED, 0.2857147, false)
		expect(residual[4] > 29.0, "%.0f px at frame 4 is off the path: %s" % [dx, residual[4]])
		var kinds := _nav_kinds(panes, NAV_T, residual)
		expect(kinds.timing.is_empty(), "%.0f px: no step is timing: %s" % [dx, kinds.timing])
	# -30 px makes frame 4 a 76 px step: geometric. +30 px shrinks it below
	# JUMP_PX; only the path catches it (above).
	var back := _nav_panes(NAV_X, NAV_Y)
	back[4] += Vector2(-30, 0)
	var snapped := _nav_kinds(back, NAV_T, _nav_residuals(back, NAV_ZOOM, NAV_CLOCK, NAV_LANDED, NAV_PRESSED, 0.2857147, false))
	expect(snapped.geometric.size() == 1 and snapped.geometric[0].frame == 4, "-30 px: geometric at frame 4: %s" % [snapped])


func test_the_old_landing_snap_is_a_geometric_jump() -> void:
	var panes := _nav_panes(OLD_X, OLD_Y)
	var residual := _nav_residuals(panes, OLD_ZOOM, OLD_CLOCK, OLD_LANDED, NAV_PRESSED, 0.2857147, false)
	expect(residual[13] > 100.0, "the frame before the snap is far off the path: %s" % residual[13])
	var kinds := _nav_kinds(panes, OLD_T, residual)
	expect(kinds.geometric.size() == 1 and kinds.geometric[0].frame == OLD_LANDED, "the 156 px snap is geometric: %s" % [kinds])
	expect(kinds.timing.is_empty(), "nothing is timing: %s" % [kinds.timing])


func test_too_few_zoom_frames_fail_closed() -> void:
	# Cmd+B at frame 3: one frame mid-zoom cannot pin the start view.
	var panes := _nav_panes(NAV_X, NAV_Y)
	var residual := _nav_residuals(panes, NAV_ZOOM, NAV_CLOCK, NAV_LANDED, 3, 0.2857147, false)
	expect(residual.slice(0, 5).all(func(r): return r == -1.0), "frames 0-4: no path: %s" % [residual])
	expect(residual.slice(5).all(func(r): return r >= 0.0 and r <= TOLERANCE), "the zoom's last frames are on the path: %s" % [residual])
	var kinds := _nav_kinds(panes, NAV_T, residual)
	expect(kinds.geometric.size() == 1 and kinds.geometric[0].frame == 4, "the step into an unknown frame stays a jump: %s" % [kinds])
