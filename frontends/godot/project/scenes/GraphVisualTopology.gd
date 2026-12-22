# SPDX-License-Identifier: GPL-2.0-or-later
extends RefCounted
## Visual reroutes beside AgentGraph's authoritative wires. The topology lives
## in workspace-core (`graph_visual`), shared with GPUI. These helpers edit a
## tab's `graph_visual` dictionary in place.

static func _core() -> RefCounted:
	var owner := (Engine.get_main_loop() as SceneTree).root
	if not owner.has_meta("graffitty_graph_schema"):
		owner.set_meta("graffitty_graph_schema", ClassDB.instantiate("GraphClientCore"))
	return owner.get_meta("graffitty_graph_schema")

static func _replace(data: Dictionary, value: Dictionary) -> void:
	data.clear()
	data.merge(value)

## An empty tab has no visual yet.
static func ensure(data: Dictionary) -> void:
	if not data.has("routes"): data.routes = {}
	if not data.has("reroutes"): data.reroutes = {}

static func allocate() -> String:
	return _core().new_reroute_id()

static func remove_reroute(data: Dictionary, id: String) -> void:
	_replace(data, _core().visual_remove_reroute(data, id))

static func prune(data: Dictionary, edges: Dictionary) -> void:
	var result: Dictionary = _core().visual_prune(data, edges)
	if result.changed: _replace(data, result.visual)

## Shared reroute outputs are one visual socket: a fan-out stem is one
## segment, with every wire through it.
static func segments(data: Dictionary, edges: Dictionary) -> Array:
	return _core().visual_segments(data, edges)

## Cuts on one output stem split per wire, then one reroute per source lands
## at the mean crossing (Blender's `insert_cuts`). Returns the new reroutes.
static func insert_reroutes(data: Dictionary, edges: Dictionary, cuts: Array) -> Array:
	var result: Dictionary = _core().visual_insert_reroutes(data, edges, cuts)
	_replace(data, result.visual)
	return result.inserted
