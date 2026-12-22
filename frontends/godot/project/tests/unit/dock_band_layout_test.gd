extends "res://tests/unit/test_case.gd"

const ListDockSpace := preload("res://scenes/ListDockSpace.gd")


class StubDockSpace extends ListDockSpace:
	var stub_bounds := Rect2(0.0, 38.0, 1440.0, 862.0)
	var stub_gap := 8.0
	var stub_touch := false

	func bounds() -> Rect2:
		return stub_bounds

	func gap() -> float:
		return stub_gap

	func center_minimum() -> float:
		return float(_dock_layout_core.center_minimum(stub_touch))


func _expect_rect(actual: Rect2, expected: Rect2, label: String) -> void:
	expect(
		actual.position.is_equal_approx(expected.position) and actual.size.is_equal_approx(expected.size),
		"%s: got %s expected %s" % [label, actual, expected]
	)


func test_desktop_one_two_and_three_docked_bands() -> void:
	var core: RefCounted = ClassDB.instantiate("SceneDockLayout")
	expect(is_equal_approx(float(core.center_minimum(false)), 320.0), "Desktop center minimum is 320")
	expect(is_equal_approx(float(core.center_minimum(true)), 120.0), "Touch center minimum is 120")

	var area := Rect2(0.0, 38.0, 1440.0, 862.0)
	var gap := 8.0
	var left_inset := 308.0
	var span: Vector2 = core.band_span(area, left_inset, 0.0, gap)
	expect(span.is_equal_approx(Vector2(316.0, 1116.0)), "Desktop band span sits after left sidebar + gap")

	var limit1 := float(core.band_height_limit(area.size.y, 0.0, 0.0, gap))
	expect(is_equal_approx(limit1, 746.0), "Desktop band height limit leaves 100 px center + outer gaps")

	# 1-row bottom band (28 px status line).
	var one_rects: Array = core.band_row_rects(false, area, left_inset, 0.0, 0.0, PackedFloat32Array([28.0]), gap)
	expect(one_rects.size() == 1, "1-row bottom band produces 1 rect")
	_expect_rect(one_rects[0], Rect2(316.0, 864.0, 1116.0, 28.0), "1-row bottom rect")

	# 2-row bottom band with 1:3 weighted cells in row 0.
	var two_heights := PackedFloat32Array([160.0, 28.0])
	var two_rects: Array = core.band_row_rects(false, area, left_inset, 0.0, 0.0, two_heights, gap)
	expect(two_rects.size() == 2, "2-row bottom band produces 2 rects")
	_expect_rect(two_rects[0], Rect2(316.0, 696.0, 1116.0, 160.0), "2-row bottom row 0")
	_expect_rect(two_rects[1], Rect2(316.0, 864.0, 1116.0, 28.0), "2-row bottom row 1")

	var row0_cells: Array = core.band_row_cells(two_rects[0], PackedFloat32Array([1.0, 3.0]), gap)
	expect(row0_cells.size() == 2, "Row 0 splits into 2 weighted cells")
	_expect_rect(row0_cells[0], Rect2(316.0, 696.0, 297.0, 160.0), "2-row cell 0")
	_expect_rect(row0_cells[1], Rect2(621.0, 696.0, 811.0, 160.0), "2-row cell 1")

	# 3-row top band alongside the 2-row bottom band.
	var bottom_total := float(core.rows_total(two_heights, gap))
	var top_limit := float(core.band_height_limit(area.size.y, bottom_total, 0.0, gap))
	expect(is_equal_approx(top_limit, 542.0), "Top band limit subtracts bottom band + gap")
	var three_fitted: PackedFloat32Array = core.fit_band_heights(true, PackedFloat32Array([120.0, 80.0, 60.0]), PackedFloat32Array(), top_limit, gap)
	var three_rects: Array = core.band_row_rects(true, area, left_inset, 0.0, 0.0, three_fitted, gap)
	expect(three_rects.size() == 3, "3-row top band produces 3 rects")
	_expect_rect(three_rects[0], Rect2(316.0, 46.0, 1116.0, 120.0), "3-row top row 0")
	_expect_rect(three_rects[1], Rect2(316.0, 174.0, 1116.0, 80.0), "3-row top row 1")
	_expect_rect(three_rects[2], Rect2(316.0, 262.0, 1116.0, 60.0), "3-row top row 2")


func test_mobile_portrait_and_landscape_clamping_and_thin_bar_floor() -> void:
	var core: RefCounted = ClassDB.instantiate("SceneDockLayout")
	var gap := 8.0

	# Mobile landscape 844x390 with competing 100 px top band and 3 bottom rows including 28 px status line.
	var landscape := Rect2(0.0, 0.0, 844.0, 390.0)
	var limit := float(core.band_height_limit(landscape.size.y, 100.0, 0.0, gap))
	expect(is_equal_approx(limit, 166.0), "Mobile landscape bottom limit is 166 px")
	var fitted: PackedFloat32Array = core.fit_band_heights(false, PackedFloat32Array([160.0, 120.0, 28.0]), PackedFloat32Array(), limit, gap)
	expect(fitted.size() == 3, "3 fitted heights returned")
	expect(is_equal_approx(fitted[0], 32.0), "Terminal-facing row 0 shrinks first to 32 px floor")
	expect(is_equal_approx(fitted[1], 90.0), "Row 1 absorbs remaining excess down to 90 px")
	expect(is_equal_approx(fitted[2], 28.0), "Thin 28 px status line keeps its own 28 px floor")

	var rects: Array = core.band_row_rects(false, landscape, 0.0, 0.0, 0.0, fitted, gap)
	_expect_rect(rects[0], Rect2(8.0, 216.0, 828.0, 32.0), "Mobile landscape row 0")
	_expect_rect(rects[1], Rect2(8.0, 256.0, 828.0, 90.0), "Mobile landscape row 1")
	_expect_rect(rects[2], Rect2(8.0, 354.0, 828.0, 28.0), "Mobile landscape row 2")

	# Mobile portrait 390x800 narrow 3-cell row with 1:2:1 weights.
	var portrait := Rect2(0.0, 0.0, 390.0, 800.0)
	var p_rects: Array = core.band_row_rects(false, portrait, 0.0, 0.0, 0.0, PackedFloat32Array([120.0]), gap)
	_expect_rect(p_rects[0], Rect2(8.0, 672.0, 374.0, 120.0), "Mobile portrait single row")
	var cells: Array = core.band_row_cells(p_rects[0], PackedFloat32Array([1.0, 2.0, 1.0]), gap)
	expect(cells.size() == 3, "Mobile portrait 3-cell row produces 3 rects")
	_expect_rect(cells[0], Rect2(8.0, 672.0, 99.5, 120.0), "Mobile portrait cell 0")
	_expect_rect(cells[1], Rect2(115.5, 672.0, 159.0, 120.0), "Mobile portrait cell 1")
	_expect_rect(cells[2], Rect2(282.5, 672.0, 99.5, 120.0), "Mobile portrait cell 2")


func test_list_dock_space_delegates_band_rects_and_mid_fold_span() -> void:
	var space := StubDockSpace.new()
	expect(space._band_span([], []).is_equal_approx(Vector2(8.0, 1424.0)), "Empty sidebars give full band span")

	# Mid-fold visual edges override column widths for band horizontal span.
	var dummy := Control.new()
	space._fold_side = "left"
	space._fold_visual = Vector4(180.0, 0.0, 0.0, 0.0)
	expect(space._band_span([dummy], []).is_equal_approx(Vector2(188.0, 1244.0)), "Mid-fold span follows _fold_visual.x")

	var rects := space._row_rects("bottom", [120.0, 28.0], [dummy], [])
	expect(rects.size() == 2, "ListDockSpace._row_rects returns 2 rects")
	_expect_rect(rects[0], Rect2(188.0, 736.0, 1244.0, 120.0), "ListDockSpace mid-fold row 0")
	_expect_rect(rects[1], Rect2(188.0, 864.0, 1244.0, 28.0), "ListDockSpace mid-fold row 1")

	var cells: Array[Rect2] = space.row_cells([dummy, dummy], [1.0, 1.0], rects[0])
	expect(cells.size() == 2, "ListDockSpace.row_cells returns typed Array[Rect2]")
	_expect_rect(cells[0], Rect2(188.0, 736.0, 618.0, 120.0), "ListDockSpace cell 0")
	_expect_rect(cells[1], Rect2(814.0, 736.0, 618.0, 120.0), "ListDockSpace cell 1")

	var fitted := space._fit_heights("top", [100.0, 100.0], [600.0])
	expect(fitted.size() == 2 and is_equal_approx(float(fitted[0]), 98.0) and is_equal_approx(float(fitted[1]), 32.0), "ListDockSpace._fit_heights clamps top band from terminal-facing row first")

	dummy.free()
	space._preview_layout.free()
	space.preview.free()
	space.free()


func test_sidebar_column_rects_narrow_folded_resized_and_touch() -> void:
	var core: RefCounted = ClassDB.instantiate("SceneDockLayout")
	var gap := 8.0

	# Narrow desktop 600 px: left gets 224, right keeps MIN_PANEL 40.
	var narrow := Rect2(0.0, 0.0, 600.0, 700.0)
	var nl: Rect2 = core.sidebar_column_rect(true, narrow, true, true, 300.0, 300.0, 320.0, gap)
	var nr: Rect2 = core.sidebar_column_rect(false, narrow, true, true, 300.0, 300.0, 320.0, gap)
	_expect_rect(nl, Rect2(8.0, 8.0, 224.0, 684.0), "Narrow desktop left column")
	_expect_rect(nr, Rect2(552.0, 8.0, 40.0, 684.0), "Narrow desktop right column")

	# Touch portrait phone 390 px (center_minimum = 120): rail left 40 + right 214.
	var phone := Rect2(0.0, 44.0, 390.0, 800.0)
	var pl: Rect2 = core.sidebar_column_rect(true, phone, true, true, 40.0, 300.0, 120.0, gap)
	var pr: Rect2 = core.sidebar_column_rect(false, phone, true, true, 40.0, 300.0, 120.0, gap)
	_expect_rect(pl, Rect2(8.0, 52.0, 40.0, 784.0), "Phone rail left column")
	_expect_rect(pr, Rect2(168.0, 52.0, 214.0, 784.0), "Phone right column")

	# Resize limits and fold/rescale/remember helpers.
	expect(is_equal_approx(float(core.sidebar_width_limit(1440.0, true, 320.0, gap)), 1064.0), "Desktop width limit leaves center + other rail")
	expect(is_equal_approx(float(core.sidebar_width_limit(390.0, true, 120.0, gap)), 214.0), "Touch width limit leaves 120 px center + other rail")
	expect(Vector2(core.sidebar_toggle_fold(300.0, 260.0, 1.5)).is_equal_approx(Vector2(60.0, 300.0)), "Fold at 1.5x collapses to 60 px rail")
	expect(Vector2(core.sidebar_toggle_fold(60.0, 300.0, 1.5)).is_equal_approx(Vector2(300.0, 300.0)), "Unfold restores expanded width")
	expect(is_equal_approx(float(core.sidebar_rescaled_width(60.0, 1.5, 1.4)), 56.0), "Collapsed rail follows magnification change")
	expect(is_equal_approx(float(core.sidebar_rescaled_width(220.0, 1.5, 1.4)), 220.0), "Custom dragged width stays fixed on rescale")
	expect(is_equal_approx(float(core.sidebar_remember_expanded(50.0, 260.0, 300.0, 1.0)), 260.0), "Dragging into rail remembers prior wide width")

	# ListDockSpace._column_rect mid-fold wide layout and touch sizing.
	var space := StubDockSpace.new()
	var dummy := Control.new()
	space.stub_bounds = phone
	space.stub_touch = true
	space.widths = {"left": 40.0, "right": 300.0}
	space._fold_side = "left"
	space._fold_width = 180.0
	_expect_rect(space._column_rect("left", [dummy], [dummy], false), Rect2(8.0, 52.0, 40.0, 784.0), "Resting folded left column")
	_expect_rect(space._column_rect("left", [dummy], [dummy], true), Rect2(8.0, 52.0, 180.0, 784.0), "Mid-fold left column uses _fold_width")
	_expect_rect(space._column_rect("right", [dummy], [dummy], true), Rect2(308.0, 52.0, 74.0, 784.0), "Right column yields to mid-fold left width")

	dummy.free()
	space._preview_layout.free()
	space.preview.free()
	space.free()
