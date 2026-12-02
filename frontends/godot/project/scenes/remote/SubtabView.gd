extends RefCounted
## Slot numbers are one-based. The server owns slot geometry
## and the ordinary tab behind each occupied slot.
static func layout(snapshot: Dictionary) -> Dictionary:
	var value: Variant = snapshot.get("subtabs")
	return value if value is Dictionary else {}

static func tabs(snapshot: Dictionary, slot: int) -> Array:
	if slot == 0: return snapshot.get("order", [])
	var result := []
	var shared := layout(snapshot)
	if shared.is_empty():
		return snapshot.get("order", []) if slot == 1 else []
	for row: Array in shared.families:
		if row.size() >= slot and row[slot - 1] != null: result.append(int(row[slot - 1]))
	return result

static func resize(connection: Node, count: int) -> Dictionary:
	var snapshot: Dictionary = connection.topology.workspace_state
	var previous: Array = layout(snapshot).get("positions", []).map(func(rect): return rect.map(func(n): return int(n)))
	var positions := []
	for slot in count: positions.append([slot, 0, 1, 1])
	return await connection.request_action("workspace_edit", {"expected_revision": int(snapshot.revision),
		"edit": {"op": "subtab_positions", "previous": previous, "positions": positions}})

static func label(family: int, slot: int) -> String:
	var suffix := ""
	for digit in str(slot + 1):
		suffix += "₀₁₂₃₄₅₆₇₈₉"[digit.to_int()]
	return str(family + 1) + suffix

## Keep the slot number with the start of its title when a menu row wraps.
static func titled_label(family: int, slot: int, title: String) -> String:
	return label(family, slot) + "\u00a0\u00a0" + title

## Negative IDs belong exclusively to this client's empty Main Views.
## Server tabs and panes have nonnegative identities, and -1 means no selection.
static func empty_id(anchor: int, slot: int) -> int:
	return -2 - anchor * 64 - slot

static func representative(row: Array) -> int:
	for id in row:
		if id != null: return int(id)
	return -1

static func empty_tab(anchor: int, slot: int) -> Dictionary:
	return {"id": empty_id(anchor, slot), "slot_anchor": anchor, "slot": slot,
		"title": "", "pinned": false}
