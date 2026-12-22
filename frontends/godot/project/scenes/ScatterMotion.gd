extends RefCounted
## CPU counterpart of scatter_motion.gdshaderinc, for intact UI and retirement.
const DEPARTURE := 1.5
const ARRIVAL_FLIGHT := 1.2
const ARRIVAL := ARRIVAL_FLIGHT + 1.0 / 3.0
const DISTANCE := 1.04

static var _motion: RefCounted = ClassDB.instantiate("SceneScatterMotion")

static func clock(phase: float, rank: float, arriving: bool) -> float:
	return _motion.clock(phase, rank, arriving)

static func retire_pose(position: float, velocity: float, elapsed: float) -> float:
	return _motion.retire_pose(position, velocity, elapsed)

static func retire_progress(phase: float, elapsed: float) -> float:
	return _motion.retire_progress(phase, elapsed)

static func retire_flight(phase: float, rank: float, elapsed: float) -> float:
	return _motion.retire_flight(phase, rank, elapsed)

static func wind(sheet_uv: Vector2, jitter: Vector2) -> Vector2:
	return _motion.wind(sheet_uv, jitter)

static func drift(sheet_uv: Vector2, jitter: Vector2, gust: Vector2) -> Vector2:
	return _motion.drift(sheet_uv, jitter, gust)

static func wind_distance(flight: float) -> float:
	return _motion.wind_distance(flight)
