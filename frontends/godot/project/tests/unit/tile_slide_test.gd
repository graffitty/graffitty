extends "res://tests/unit/test_case.gd"
## The Godot side of workspace-core `tile_slide` (WorkspaceLayoutCore.tile_slide):
## while Cmd+B slides the docks, Main View's tiles, laid out for the final
## area, fill the area on screen edge to edge (no empty strip at the far side)
## with padding and gaps kept; floating windows only move. The mapping rules
## are tested in Rust; this checks the binding's Rect2 and Dictionary forms.
const Layout := preload("res://scenes/WorkspaceLayout.gd")
## Main View with the left sidebar shown (the layout) and hidden (on screen).
const SHOWN := Rect2(316, 50, 908, 738)
const HIDDEN := Rect2(8, 50, 1264, 738)
const TILED := {"t1": Rect2(320, 54, 446, 730), "t2": Rect2(774, 54, 446, 730)}
const FLOATING := {"t9": Rect2(600, 200, 320, 240)}


func test_at_rest_rects_show_as_laid_out() -> void:
	var slide: RefCounted = Layout._core().tile_slide(SHOWN, SHOWN, TILED)
	expect(slide.is_identity(), "Main View at rest maps nothing")
	expect(slide.rects(TILED, FLOATING) == TILED.merged(FLOATING), "Every rect as laid out (%s)" % slide.rects(TILED, FLOATING))
	var none: RefCounted = Layout._core().tile_slide_none()
	expect(none.is_identity() and none.tile(TILED.t1) == TILED.t1, "tile_slide_none() shows the layout")


func test_tiles_fill_the_area_on_screen() -> void:
	var slide: RefCounted = Layout._core().tile_slide(SHOWN, HIDDEN, TILED)
	var shown: Dictionary = slide.rects(TILED, FLOATING)
	var left: Rect2 = shown.t1
	var right: Rect2 = shown.t2
	expect(is_equal_approx(left.position.x, HIDDEN.position.x + 4.0), "Left padding kept (%s)" % left)
	expect(is_equal_approx(right.end.x, HIDDEN.end.x - 4.0), "The right tile reaches the area's edge (%s)" % right)
	expect(is_equal_approx(right.position.x - left.end.x, 8.0), "The gap between tiles kept (%s, %s)" % [left, right])
	expect(is_equal_approx(left.size.x, right.size.x), "An even split stays even (%s, %s)" % [left, right])
	expect(shown.t9 == Rect2(292, 200, 320, 240), "A floating window keeps its size and moves with the area (%s)" % shown.t9)
	expect(slide.point(TILED.t2.position) == right.position, "Points map like tile corners (%s)" % slide.point(TILED.t2.position))


## A graph wire's samples map in one call, as point() maps each.
func test_a_path_maps_in_one_call() -> void:
	var slide: RefCounted = Layout._core().tile_slide(SHOWN, HIDDEN, TILED)
	var path := PackedVector2Array([Vector2(300, 60), Vector2(770, 415), Vector2(1230, 790)])
	var mapped: PackedVector2Array = slide.points(path)
	var each := PackedVector2Array()
	for p in path: each.append(slide.point(p))
	expect(mapped == each, "points() matches point() (%s, %s)" % [mapped, each])
	expect(Layout._core().tile_slide_none().points(path) == path, "No slide leaves a path as it is")


## A point on screen maps back to the laid-out point shown there: tile
## edges, the gap, padding and beyond the area; at rest it is unchanged.
func test_laid_point_inverts_point() -> void:
	var slide: RefCounted = Layout._core().tile_slide(SHOWN, HIDDEN, TILED)
	var points := [TILED.t1.position, TILED.t1.end, TILED.t2.position, TILED.t2.end, TILED.t1.get_center(),
			Vector2(770, 400), Vector2(318, 52), Vector2(100, 20), Vector2(1400, 900)]
	for p: Vector2 in points:
		var shown: Vector2 = slide.point(p)
		var back: Vector2 = slide.laid_point(shown)
		expect(back.distance_to(p) < 0.01, "%s -> %s -> %s" % [p, shown, back])
	expect(slide.laid_point(HIDDEN.position - Vector2(50, 20)) == SHOWN.position - Vector2(50, 20), "Beyond the area: the area's shift")
	var none: RefCounted = Layout._core().tile_slide_none()
	expect(none.laid_point(Vector2(123, 456)) == Vector2(123, 456), "No slide maps nothing back")
