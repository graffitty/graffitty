extends RefCounted


const Camera := preload("res://scenes/CameraMotion.gd")


static func saddle_project(
	uv: Vector2,
	pane: Rect2,
	texture_size: Vector2,
	degrees: float,
) -> Vector2:
	return Camera._core().saddle_uv(uv, pane, texture_size, degrees, false)


static func saddle_unproject(
	uv: Vector2,
	pane: Rect2,
	texture_size: Vector2,
	degrees: float,
) -> Vector2:
	return Camera._core().saddle_uv(uv, pane, texture_size, degrees, true)


## Paper-z / sheet-frame-splash in source-pixel coordinates.
## Returned depth is divided by its 2*max(width,height) focal distance.
static func ripple_depth(
	radius: float,
	amplitude_deg: float,
	wavelength: float,
	falloff: float,
	short_side: float,
	phase: float,
	zoom := 1.0,
) -> float:
	var k := TAU / maxf(wavelength * short_side, 0.001)
	var attenuation := 1.0 / maxf(falloff * short_side, 1.0)
	return 0.375 * tan(deg_to_rad(amplitude_deg / maxf(zoom, 1.0))) * sin(radius * k - phase) * exp(
		-radius * attenuation
	)


static func splash_depth(
	radius: float,
	age: float,
	amplitude_deg: float,
	wavelength: float,
	short_side: float,
	speed: float,
	life: float,
	zoom := 1.0,
) -> float:
	if age < 0.0 or age >= life:
		return 0.0
	var sigma := maxf(0.25 * wavelength * short_side, 0.001)
	var u := radius - age * speed
	var angle := minf(amplitude_deg * exp(-3.0 * age / maxf(life, 0.001)), 45.0)
	return 0.375 * tan(deg_to_rad(angle)) / maxf(zoom, 0.001) * sin(u * 2.0 / sigma) * exp(
		-u * u / (sigma * sigma)
	)
