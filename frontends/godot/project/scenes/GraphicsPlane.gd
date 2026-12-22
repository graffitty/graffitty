extends RefCounted


const Camera := preload("res://scenes/CameraMotion.gd")


## A lifted image plane projected back onto the terminal sheet. This retains
## native clipping and image/text z order, including in transition captures.
static func projection(
	origin: Vector3,
	pixel_u: Vector3,
	pixel_v: Vector3,
	size: Vector2,
	eye: Vector3,
	tilt: Vector2,
	lift: float,
	lean_scale: float,
	zoom := 1.0,
) -> Basis:
	return Camera._core().graphics_plane_projection(
		origin,
		pixel_u,
		pixel_v,
		size,
		eye,
		tilt,
		lift,
		lean_scale,
		zoom,
	)


static func point(matrix: Basis, at: Vector2) -> Vector2:
	return Camera._core().graphics_plane_point(matrix, at)


static func bounds(matrix: Basis, rect: Rect2) -> Rect2:
	return Camera._core().graphics_plane_bounds(matrix, rect)
