extends RefCounted
## Where a straight Cmd+B slide must draw the pane, worked out independently
## of the app, and which large frame steps that explains.
##
## A large step between two frames is either:
## - timing: both frames sit on the slide's curve at their own slide-clock
##   times; the frames were just far apart (uneven frame pacing);
## - geometric: a frame is off the curve, so something drew the pane in the
##   wrong place (a real jump). Off-curve frames always fail.
##
## The curve (crates/workspace-core/src/motion.rs, DockSlide and SlideClock):
## the docks' insets ease with smoothstep over
## min(0.12 s + 0.4 ms per px of the largest inset travel, 0.2 s), sampled at
## the slide clock. In Main View the pane rides the docks' inner edge, so its
## corner follows the same eased progress between its start and end.
## Used by tests/sidebar_toggle_jump_smoke.gd; tested by
## tests/unit/sidebar_slide_curve_test.gd.

const BASE_S := 0.120
const PER_PX_S := 0.0004
const MAX_S := 0.200
## SlideClock: a late frame advances the slide at most this much...
const MAX_FRAME_MS := 40.0
## ...until it runs this far behind the wall clock.
const MAX_LAG_MS := 120.0


## The slide's length in seconds, from the docks' start and target insets.
static func seconds(start: Vector4, target: Vector4) -> float:
	var travel := (target - start).abs()
	var largest := maxf(maxf(travel.x, travel.y), maxf(travel.z, travel.w))
	return minf(BASE_S + largest * PER_PX_S, MAX_S) if largest > 0.0 else 0.0


## Eased progress (0..1) at clock_ms into a slide of `secs` seconds.
static func progress(clock_ms: float, secs: float) -> float:
	if secs <= 0.0: return 1.0
	var t := clampf(clock_ms / 1000.0 / secs, 0.0, 1.0)
	return t * t * (3.0 - 2.0 * t)


## Where the corner belongs at clock_ms.
static func expected(start: Vector2, end: Vector2, clock_ms: float, secs: float) -> Vector2:
	return start.lerp(end, progress(clock_ms, secs))


## SlideClock over wall times (ms since the slide began, one per frame):
## the times the frames sample. Frames up to MAX_FRAME_MS apart sample the
## wall time; a later frame advances MAX_FRAME_MS and drops the rest until
## the slide is MAX_LAG_MS behind.
static func clock_ms(walls: Array) -> Array[float]:
	var clocks: Array[float] = []
	var last := 0.0
	var dropped := 0.0
	for wall: float in walls:
		var frame := wall - last
		if frame > 0.0:
			last = wall
			dropped = minf(dropped + maxf(frame - MAX_FRAME_MS, 0.0), MAX_LAG_MS)
		clocks.append(last - dropped)
	return clocks


## Distance from the curve for each pane sample with a slide clock
## (clocks[i] >= 0); -1 where there is none.
static func residuals(panes: Array, clocks: Array, start: Vector2, end: Vector2, secs: float) -> Array[float]:
	var found: Array[float] = []
	for i in panes.size():
		var pane: Vector2 = panes[i]
		found.append(pane.distance_to(expected(start, end, clocks[i], secs)) if clocks[i] >= 0.0 and pane.is_finite() else -1.0)
	return found


## How far the slide clock runs ahead of the wall clock, or lags it by more
## than SlideClock allows, at worst: [excess ms, frame]. Both are measured
## from the slide's start; the wall is sampled after the slide ticked, so it
## may only be later.
static func clock_error(walls: Array, clocks: Array, tolerance_ms: float) -> Array:
	var worst := [0.0, -1]
	for i in walls.size():
		if clocks[i] < 0.0 or walls[i] < 0.0: continue
		var ahead: float = clocks[i] - walls[i] - tolerance_ms
		var behind: float = walls[i] - clocks[i] - MAX_LAG_MS - MAX_FRAME_MS - tolerance_ms
		var excess := maxf(ahead, behind)
		if excess > worst[0]: worst = [excess, i]
	return worst


## Frames whose step is at least jump_px and more than `ratio` times both
## neighbouring steps (a resting neighbour moved zero). Distances only.
## `hitch`: the frame's interval is also `ratio` times both neighbours'.
static func large_steps(panes: Array, times: Array, jump_px: float, ratio: float) -> Array[Dictionary]:
	var steps := [0.0]
	var intervals := [0.0]
	for i in range(1, panes.size()):
		steps.append(Vector2(panes[i]).distance_to(panes[i - 1]))
		intervals.append(float(times[i]) - float(times[i - 1]))
	steps.append(0.0)
	intervals.append(0.0)
	var found: Array[Dictionary] = []
	for i in range(1, panes.size()):
		var neighbour: float = maxf(steps[i - 1], steps[i + 1])
		found.append({"frame": i, "step": steps[i], "interval": intervals[i], "before": steps[i - 1], "after": steps[i + 1],
			"ratio": steps[i] / maxf(neighbour, 0.01), "large": steps[i] >= jump_px and steps[i] > ratio * neighbour,
			"hitch": intervals[i] > ratio * maxf(intervals[i - 1], intervals[i + 1])})
	return found


## Splits large steps into timing (both ends on the curve within
## `tolerance`) and geometric (either end off it, or not on a known curve:
## residual -1). Hitches stay hitches, as before.
static func classify(steps: Array[Dictionary], residual: Array, tolerance: float) -> Dictionary:
	var found := {"geometric": [], "timing": [], "hitches": []}
	for step in steps:
		if not step.large: continue
		var i: int = step.frame
		var on_curve: bool = residual[i] >= 0.0 and residual[i] <= tolerance and residual[i - 1] >= 0.0 and residual[i - 1] <= tolerance
		var kind := "hitches" if step.hitch else ("timing" if on_curve else "geometric")
		found[kind].append(step)
	return found


## Cmd+B during Zoom To Main: where the corner must be from Cmd+B on, from
## the shared math alone (scene-core inspection, workspace-core motion).
## The zoom eases a weight w; the camera centre moves linearly in w and its
## zoom geometrically, so the measured zoom z gives
## w = ln(z / start) / ln(end / start). The slide moves Main View's corner
## by travel * (1 - e), e its eased progress at the slide clock. Per axis:
##   corner = z * ((1 - w) * A + w * (rest - centre) + k * travel * (1 - e)) + centre
## k = w when the slide moves the zoom's target (Flat 2D), 1 when it is the
## sheet offset, applied whole (a 3D world). A, the start view's offset to
## the corner, is the one fitted number per axis (least squares over the
## mid-zoom frames from Cmd+B on); landed frames (w = 1) have none.
##
## Per frame: `zooms` the zoom (the terminal's scale / 100), `clocks` the
## slide clock in ms (-1 outside the slide: before it started, e = 0; after,
## e = 1), `landed` whether the zoom is over. Returns the distance from the
## path per frame. Fails closed with -1: frames before `pressed`, and every
## frame still zooming when fewer than FIT_FRAMES mid-zoom frames pin A.
const FIT_FRAMES := 3

static func navigation_residuals(panes: Array, zooms: Array, clocks: Array, landed: Array, pressed: int,
		path: Dictionary) -> Array[float]:
	var start_zoom: float = path.start_zoom
	var end_zoom: float = path.end_zoom
	var rest: Vector2 = path.rest
	var travel: Vector2 = path.travel
	var centre: Vector2 = path.centre
	var found: Array[float] = []
	found.resize(panes.size())
	found.fill(-1.0)
	if pressed < 0 or start_zoom <= 0.0 or end_zoom <= 0.0: return found
	var span := log(end_zoom / start_zoom)
	var terms := {} # frame -> [z, w, e, k]
	var sums: Array[Vector2] = [Vector2.ZERO, Vector2.ZERO] # per axis: (sum a*a, sum a*(y - b*centre))
	var fitted := 0
	var started := false
	for i in panes.size():
		started = started or clocks[i] >= 0.0
		if i < pressed: continue
		var z: float = zooms[i]
		if landed[i]: z = end_zoom
		var w := 1.0 if landed[i] or absf(span) < 1e-6 else clampf(log(z / start_zoom) / span, 0.0, 1.0)
		var e := progress(clocks[i], path.seconds) if clocks[i] >= 0.0 else (1.0 if started else 0.0)
		var k := 1.0 if path.sheet_slides else w
		terms[i] = [z, w, e, k]
		if w >= 0.999: continue
		fitted += 1
		var pane: Vector2 = panes[i]
		for axis in 2:
			var a := z * (1.0 - w)
			var b := 1.0 - z * w
			var y: float = pane[axis] - z * w * rest[axis] - z * k * travel[axis] * (1.0 - e)
			sums[axis] += Vector2(a * a, a * (y - b * centre[axis]))
	var fit := Vector2.ZERO
	for axis in 2:
		if sums[axis].x > 1e-12: fit[axis] = sums[axis].y / sums[axis].x
	for i: int in terms:
		var z: float = terms[i][0]
		var w: float = terms[i][1]
		if w < 1.0 and fitted < FIT_FRAMES: continue
		var at := Vector2.ZERO
		for axis in 2:
			at[axis] = z * ((1.0 - w) * fit[axis] + w * (rest[axis] - centre[axis]) + terms[i][3] * travel[axis] * (1.0 - terms[i][2])) + centre[axis]
		found[i] = Vector2(panes[i]).distance_to(at)
	return found
