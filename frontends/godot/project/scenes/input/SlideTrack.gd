extends Panel
## The swipe-up track ("slide to unlock") of a floating button whose swipe up
## sends: the microphone's (dictation and Enter) and the keyboard's (Enter).
## A rounded pill exactly as wide as the button rises TRAVEL above it, with ↵
## fixed at its top end. The button travels up it; at the end it reaches the
## top and covers ↵, and the whole track turns purple: lifting sends. It
## shows only once the finger has risen SHOW_RISE px, so a tap or a hold to
## move never flashes it. GPUI draws the same track (`touch.rs` `swipe_hints`).

## The button's travel, and the rise that arms it (Dictation._drag's threshold).
const TRAVEL := 80.0
## The ↵ at a floating button's track end (`mic_gesture::ENTER_ICON`).
const ICON := 20.0
## A tap's or a hold's jitter never rises this far.
const SHOW_RISE := 10.0
const FADE_MS := 120.0
const NEUTRAL := Color(0, 0, 0, 0.3)
## The pressed floating buttons' purple (GPUI `ARMED_PURPLE`).
const ARMED := Color(0.22, 0.15, 0.31, 0.85)

var _style := StyleBoxFlat.new()
var _icon := TextureRect.new()
var _shown_at := -1
var _fade := 1.0


func _init() -> void:
	name = "SlideTrack"
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	_style.bg_color = NEUTRAL
	_style.set_corner_radius_all(512)
	_style.set_border_width_all(1)
	_style.border_color = Color(1, 1, 1, 0.16)
	add_theme_stylebox_override("panel", _style)
	_icon.texture = preload("res://scenes/PaneIcons.gd").enter()
	_icon.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	_icon.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
	_icon.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_icon.size = Vector2(ICON, ICON)
	add_child(_icon)
	visible = false
	set_process(false)


func is_shown() -> bool:
	return _shown_at >= 0


func is_armed() -> bool:
	return is_shown() and _style.bg_color == ARMED


## The button as drawn (global), whatever its pivot and press scale: the
## track lines up with this, not with the unscaled control.
static func drawn_rect(button: Control) -> Rect2:
	return button.get_global_transform() * Rect2(Vector2.ZERO, button.size)


## One step of a press on a button drawn at `rest` (`drawn_rect`): `rise` is how
## far the finger went up (0 when it went sideways or down), `armed` whether
## lifting sends, `fade` below 1 while sliding toward cancel. `travel` and
## `icon` come from `MicGesture.track`: the desktop status-bar microphone's
## track is shorter, with a smaller ↵.
func follow(rest: Rect2, rise: float, armed: bool, fade := 1.0, travel := TRAVEL, icon := ICON, badge := false) -> void:
	if _shown_at < 0 and rise > SHOW_RISE:
		_shown_at = Time.get_ticks_msec()
		visible = true
		set_process(true)
	if _shown_at < 0:
		return
	_fade = fade
	_style.bg_color = ARMED if armed else NEUTRAL
	# With no space above the status bar, keep ↵ below the mic.
	size = rest.size if badge else Vector2(rest.size.x, rest.size.y + travel)
	global_position = rest.position + Vector2(0, rest.size.y if badge else -travel)
	_icon.size = Vector2(icon, icon)
	# Center ↵ in the badge or the upper cap of the track.
	_icon.position = (rest.size - _icon.size) / 2
	_apply_alpha()


## The press ended: hidden until the next rise.
func finish() -> void:
	_shown_at = -1
	visible = false
	set_process(false)


func _process(_dt: float) -> void:
	_apply_alpha()
	if Time.get_ticks_msec() - _shown_at >= FADE_MS:
		set_process(false)


func _apply_alpha() -> void:
	modulate.a = minf((Time.get_ticks_msec() - _shown_at) / FADE_MS, 1.0) * _fade
