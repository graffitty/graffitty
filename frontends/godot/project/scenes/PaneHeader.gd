extends Control
## Native geometry/gesture adapter for the pane-header mod. The hidden Label
## supplies font metrics and inherited scene styling, never painted chrome.
signal title_input(event: InputEvent)
signal action_requested(action: StringName)
const ACTIONS := [&"expand", &"filetree", &"chromium", &"split_right", &"split_down", &"close"]
const Badge := preload("res://scenes/AgentStatusBadge.gd")
var terminal_actions := true
var compact := false
var compact_close := false
var available_width := INF
var hovered := false
var touch_actions := false
var agent_status := ""
var status_strip_shown := false
var filetree_open := false
var tiled := false
var can_expand := false
var expanded := false
## Behind another, expanded tile: only Expand takes input (see set_covered).
var covered := false
## A covered header's only live area: exactly the Expand rect (set_covered).
var expand_hit: Control
var _expand_pressed := false
var view: Control
var _syncing := false
var _stock_header := false
var _title_only := false
var title: Label:
 get: return get_node("Title")

func _ready() -> void:
 title.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
 title.mouse_filter = Control.MOUSE_FILTER_IGNORE
 title.modulate.a = 0.0
 mouse_filter = Control.MOUSE_FILTER_PASS
 set_process(false)
 view = preload("res://scenes/mods/EmbeddedMod.gd").create("pane-header", {})
 _stock_header = preload("res://scenes/mods/ModService.gd").manifest("pane-header").get("entry", "") == "res://mods/pane-header/main.js"
 view.mouse_filter = Control.MOUSE_FILTER_STOP
 view.focus_mode = Control.FOCUS_NONE
 add_child(view)
 view.gui_input.connect(_view_input)
 add_to_group(&"pane_header_%d" % int(view.copy_id()))
 resized.connect(_sync)
 set_touch_presentation(preload("res://scenes/input/InteractionProfile.gd").touch_controls())
 _sync()

func _view_input(event: InputEvent) -> void:
 # A covered header has no title drag or focus; only its Expand acts.
 if covered: return
 if event is InputEventMouseButton or event is InputEventMouseMotion:
  if action_at(get_global_transform() * event.position).is_empty():
   var translated: InputEvent = event.duplicate()
   translated.position -= title.position
   title_input.emit(translated)

func configure(is_terminal: bool) -> void:
 terminal_actions = is_terminal
 _sync()

func set_touch_presentation(enabled: bool) -> void:
 touch_actions = enabled
 _sync()

func set_compact(value: bool, show_close := false) -> void:
 if compact == value and compact_close == show_close: return
 compact = value
 compact_close = show_close
 _sync()

# Changing size emits resized synchronously. Publish the final width before
# that signal so a camera frame only lays out the mod once.
func layout_width(value: float) -> void:
 var next_size := Vector2(value, 30.0).max(get_combined_minimum_size())
 if size == next_size and is_equal_approx(available_width, value): return
 _syncing = true
 available_width = value
 size = next_size
 _syncing = false
 _sync()

func set_available_width(value: float) -> void:
 if is_equal_approx(available_width, value): return
 available_width = value
 _sync()

func set_hovered(value: bool) -> void:
 if hovered == value: return
 hovered = value
 _sync()

func set_status_strip_shown(value: bool) -> void:
 if status_strip_shown == value: return
 status_strip_shown = value
 _sync()

func set_agent_status(status: String) -> void:
 var shown := status if status in ["waiting", "blocked"] else ""
 if agent_status == shown: return
 agent_status = shown
 _sync()

func set_expansion(in_main: bool, enabled: bool, active: bool) -> void:
 if tiled == in_main and can_expand == enabled and expanded == active: return
 tiled = in_main
 can_expand = enabled
 expanded = active
 _sync()

## The pane is covered by another, expanded tile, which disables its input.
## Its header keeps exactly one live control, Expand, which moves the expansion
## here; the title and every other action stay blocked with the pane.
func set_covered(value: bool) -> void:
 if covered == value: return
 covered = value
 _expand_pressed = false
 # Overrides the covered pane's MOUSE_BEHAVIOR_DISABLED for this subtree only,
 # and only the Expand rect takes the pointer: the rest of the header, like
 # the pane, lets it through.
 mouse_behavior_recursive = Control.MOUSE_BEHAVIOR_ENABLED if value else Control.MOUSE_BEHAVIOR_INHERITED
 mouse_filter = Control.MOUSE_FILTER_IGNORE if value else Control.MOUSE_FILTER_PASS
 if view != null: view.mouse_filter = Control.MOUSE_FILTER_IGNORE if value else Control.MOUSE_FILTER_STOP
 if value and expand_hit == null:
  expand_hit = Control.new()
  expand_hit.name = "CoveredExpand"
  expand_hit.mouse_filter = Control.MOUSE_FILTER_STOP
  expand_hit.gui_input.connect(_expand_hit_input)
  add_child(expand_hit)
 _sync()

## A press and release inside the Expand rect, as the mod's click rule.
func _expand_hit_input(event: InputEvent) -> void:
 if not (event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT): return
 expand_hit.accept_event()
 if event.pressed:
  _expand_pressed = true
 elif _expand_pressed:
  _expand_pressed = false
  if Rect2(Vector2.ZERO, expand_hit.size).has_point(event.position): activate("expand")

func set_filetree_open(active: bool) -> void:
 if filetree_open == active: return
 filetree_open = active
 _sync()

func _sync() -> void:
 if view == null or _syncing: return
 _syncing = true
 var width := minf(available_width, size.x if size.x > 0 else 400.0)
 view.size = Vector2(maxf(1, width), maxf(30, size.y))
 # The bundled compact header without a close button has a single flex
 # slot. Its width follows the view. Keep its JS tree until actions return.
 var only_title := _stock_header and not covered and compact and (not compact_close or touch_actions)
 if not only_title or not _title_only:
  preload("res://scenes/mods/EmbeddedMod.gd").set_props(view, {"part": "header", "width": width, "terminal": terminal_actions,
   "compact": compact, "compact_close": compact_close, "hovered": hovered, "touch": touch_actions, "status": agent_status,
   "status_label": Badge.status_label(agent_status), "status_strip": status_strip_shown,
   "tiled": tiled, "can_expand": can_expand, "expanded": expanded, "covered": covered,
   "filetree_open": filetree_open, "gap": get_theme_constant("separation", "HBoxContainer"),
   "icon_color": "#" + get_theme_color("icon_normal_color", "Button").to_html(),
   "tooltips": {
    "expand": "Restore pane size" if expanded else "Expand pane to Main View",
    "filetree": "Close filetree for this pane" if filetree_open else "Open filetree for this pane",
    "chromium": "Open a new Chromium for this terminal", "close": "Close pane",
    "split_right": "Tap: new pane right. Press and hold: new pane left." if touch_actions else "Left-click: new pane right. Right-click: new pane left.",
    "split_down": "Tap: new pane below. Press and hold: new pane above." if touch_actions else "Left-click: new pane below. Right-click: new pane above.",
   }})
 _title_only = only_title
 var error: String = view.render_now()
 if not error.is_empty(): push_error("Pane header: " + error)
 var rect: Rect2 = view.hit_rect("title")
 title.position = rect.position
 title.size = rect.size
 if expand_hit != null:
  var expand: Rect2 = view.hit_rect("expand") if covered else Rect2()
  expand_hit.visible = expand.has_area()
  expand_hit.position = expand.position
  expand_hit.size = expand.size
 _syncing = false

func has_part(part: String) -> bool:
 return view != null and view.hit_rect(part).has_area()

## Rectangles in header-local coordinates, from the same Rust layout that paints.
func part_rect(part: String) -> Rect2:
 return view.hit_rect(part) if view != null else Rect2()

## Whether a sheet point is on this header: its title and buttons take the
## pointer before a tiling divider's grip.
func covers(sheet_point: Vector2) -> bool:
 return is_visible_in_tree() and Rect2(Vector2.ZERO, size).has_point(get_global_transform().affine_inverse() * sheet_point)

func action_at(sheet_point: Vector2) -> String:
 if not is_visible_in_tree(): return ""
 var local := get_global_transform().affine_inverse() * sheet_point
 for action in ACTIONS:
  if part_rect(action).has_point(local): return action
 return ""

## ModService routes by copy identity, never by the currently focused pane.
func activate(action: String) -> void:
 if covered and action != "expand": return
 if action in ACTIONS and has_part(action): action_requested.emit(StringName(action))

func _notification(what: int) -> void:
 if what == NOTIFICATION_THEME_CHANGED or what == NOTIFICATION_TRANSLATION_CHANGED:
  if is_node_ready(): _sync()
