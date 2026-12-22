extends RefCounted
## Which terminals a sliding Main View holds at their grid from the slide's
## start (WorkspaceView._hold_slide_grids, TerminalViewportUpdates.hold_grid),
## and when they show again. Grids are key -> Vector2i.
##
## - Sliding: each shown terminal is held at its grid; a new slide resumes a
##   hold and clears the landing deadline.
## - Landed (or frozen): the held terminals keep their last frames until the
##   area settles (the owner answered the landing claim) and every one shows
##   its new size (`handed_over`: a grid the landing left alone, a shell's
##   reflow, a full-screen program's own repaint; the resize alone only
##   reflows the old screen). Then they show together, in one frame, so the
##   tiles never resize one after another. A program may never repaint (a
##   cleared screen, a silent TUI): HANDOFF_MSEC after the area settled, they
##   all show anyway. A vanished terminal lets go at once.
## - Past the deadline the first landing fixed, however often the view
##   refreshes, everything shows. Typing or a lost connection show it now.
const TIMEOUT_MSEC := 1500
## How long a settled area waits for a resized program's repaint (GPUI's
## dock_slide HOLD_LIMIT).
const HANDOFF_MSEC := 100

var grids := {}
## Each held terminal's resize count as its hold began (key -> int).
var resizes := {}
## When waiting terminals show anyway, in msec; 0 while sliding or idle.
var deadline := 0
## When the landed area first settled, in msec; 0 until then.
var settled_at := 0


func holds(key: String) -> bool:
	return grids.has(key)


## Sliding: holds every terminal in `current` not held yet, with its resize
## count in `counts`. Returns those.
func slide(current: Dictionary, counts := {}) -> Array:
	deadline = 0
	settled_at = 0
	var added := []
	for key in current:
		if grids.has(key): continue
		grids[key] = current[key]
		resizes[key] = int(counts.get(key, 0))
		added.append(key)
	return added


## Landed or frozen at `now`: releases terminals gone from `current`, and
## fixes the deadline on the first landing. Returns the released keys.
func land(current: Dictionary, now: int) -> Array:
	var released := []
	for key in grids.keys():
		if not current.has(key):
			_release(key)
			released.append(key)
	if grids.is_empty(): _clear()
	elif deadline == 0: deadline = now + TIMEOUT_MSEC
	return released


## After landing: once `settled`, releases every terminal together when
## `handed_over` (key, resize count at the hold's start -> bool) accepts each
## of them, or HANDOFF_MSEC later; past the deadline, all at once.
func poll(settled: bool, now: int, handed_over: Callable) -> Array:
	if grids.is_empty() or deadline == 0: return []
	if now >= deadline: return release_all()
	if not settled: return []
	if settled_at == 0: settled_at = now
	if now - settled_at >= HANDOFF_MSEC: return release_all()
	for key in grids:
		if not handed_over.call(key, resizes[key]): return []
	return release_all()


func release_all() -> Array:
	var released := grids.keys()
	grids.clear()
	resizes.clear()
	_clear()
	return released


func _release(key: String) -> void:
	grids.erase(key)
	resizes.erase(key)


func _clear() -> void:
	deadline = 0
	settled_at = 0
