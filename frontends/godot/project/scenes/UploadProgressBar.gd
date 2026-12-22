extends ProgressBar
## Lit upload fill over a recessed track, with motion only during transfer.
const MATERIAL := preload("res://scenes/UploadProgressBar.gdshader")
var receiving := false:
	set(value):
		receiving = value
		_sync()
var tint := Color("7aa2f7"):
	set(value):
		tint = value
		_sync()
var surface: ColorRect

func _ready() -> void:
	add_theme_stylebox_override("background", StyleBoxEmpty.new())
	add_theme_stylebox_override("fill", StyleBoxEmpty.new())
	surface = ColorRect.new()
	surface.mouse_filter = Control.MOUSE_FILTER_IGNORE
	surface.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	var mat := ShaderMaterial.new()
	mat.shader = MATERIAL
	surface.material = mat
	add_child(surface)
	resized.connect(_sync)
	value_changed.connect(func(_value): _sync())
	_sync()

func _sync() -> void:
	if surface == null: return
	var mat := surface.material as ShaderMaterial
	mat.set_shader_parameter("extent", size.max(Vector2.ONE))
	mat.set_shader_parameter("fraction", ratio)
	mat.set_shader_parameter("tint", tint)
	mat.set_shader_parameter("moving", receiving and ratio > 0.0 and ratio < 1.0)
	set_process(receiving and ratio > 0.0 and ratio < 1.0)

func _process(_delta: float) -> void:
	if is_visible_in_tree(): surface.queue_redraw()
