extends Label
## Keep Godot's inherited font metrics/title fitting API, but paint only through
## the pane-header mod. Native text is transparent; self_modulate does not tint
## the child renderer. Redraw/theme/size notifications publish changes, no timer.
var view: Control
var _last_props: Dictionary
func _ready() -> void:
 self_modulate.a = 0.0
 mouse_filter = Control.MOUSE_FILTER_IGNORE
 view = preload("res://scenes/mods/EmbeddedMod.gd").create("pane-header", {})
 add_child(view)
 _sync()

func _draw() -> void:
 _sync()

func _sync() -> void:
 if view == null: return
 view.size = size
 var props := {"part": "title", "text": text,
  "font_size": get_theme_font_size("font_size"), "color": "#" + get_theme_color("font_color").to_html()}
 if props == _last_props: return
 _last_props = props
 preload("res://scenes/mods/EmbeddedMod.gd").set_props(view, props)

func _notification(what: int) -> void:
 if what == NOTIFICATION_THEME_CHANGED or what == NOTIFICATION_RESIZED:
  _sync()


## Send the current text to the mod now. A hidden label never draws, so a
## transition copy would otherwise paint its previous (or empty) text.
func publish() -> void:
 _sync()


# Isolate the mod's ink only while the moving sheet intersects the title.
# Keep the label, its hit target and its layout in the original pane.
var _glass := Vector2(1.0, 0.0)
var _cover := Rect2()
var _group: CanvasGroup


func set_title_glass(glass: Vector2, cover: Rect2) -> void:
 if _glass == glass and _cover == cover: return
 _glass = glass
 _cover = cover
 refresh_title_glass()


func refresh_title_glass() -> void:
 if view == null: return
 if _glass.y <= 0.0 or not visible or not _cover.intersects(Rect2(position, size * scale)):
  if _group != null:
   view.reparent(self, false)
   _group.queue_free()
   _group = null
  return
 if _group == null:
  _group = CanvasGroup.new()
  _group.fit_margin = 1.0
  _group.clear_margin = 24.0
  _group.material = ShaderMaterial.new()
  _group.material.shader = preload("res://scenes/title_glass.gdshader")
  add_child(_group)
  view.reparent(_group, false)
 var mat := _group.material as ShaderMaterial
 const Updates := preload("res://scenes/RenderUpdates.gd")
 Updates.uniform(mat, "tile_glass", _glass)
 Updates.uniform(mat, "tile_cover", Vector4(_cover.position.x, _cover.position.y, _cover.size.x, _cover.size.y))
 Updates.uniform(mat, "title_pose", Vector4(position.x, position.y, scale.x, scale.y))
