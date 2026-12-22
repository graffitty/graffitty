"""Export Godot world surface traversal routes into GPUI camera.json format.

Matches Godot's SpatialTerminalWorld.gd, TerminalWorld3D.gd, and scene-core's
NavigationGraph (exact binary-heap Dijkstra tie policy and f64 costs).

Routes are emitted as directed zero-based view index pairs with intermediate
eye positions only:

    {"from": 0, "to": 1, "points": [[x, y, z], ...]}

Pairs with a direct line of sight (no intermediate waypoints) are omitted so
camera motion flies straight between the two view eyes.
"""

from __future__ import annotations

import json
import math
from pathlib import Path

ENDPOINT_EPSILON = 1e-3


def _strip_quotes(raw: str | None) -> str:
    if not raw:
        return ""
    value = raw.strip()
    if len(value) >= 2 and value[0] == '"' and value[-1] == '"':
        return value[1:-1]
    return value


def _root_props(scene_text: str) -> dict[str, str]:
    """Read key = value properties of the root [node ...] block in a .tscn."""
    props: dict[str, str] | None = None
    for line in scene_text.splitlines():
        if line.startswith("["):
            if props is not None:
                break
            if line.startswith("[node ") and 'parent="' not in line:
                props = {}
        elif props is not None and " = " in line:
            key, value = line.split(" = ", 1)
            props[key.strip()] = value.strip()
    return props or {}


def _resolve_scene_path(world_tscn: Path, raw_path: str, filename: str | None = None) -> Path | None:
    cleaned = _strip_quotes(raw_path)
    if not cleaned:
        return None
    if not cleaned.startswith("res://"):
        candidate = Path(cleaned)
        if not candidate.is_absolute():
            candidate = world_tscn.parent / candidate
        if filename is not None:
            candidate = candidate / filename
        return candidate if candidate.is_file() else None

    rel = cleaned[len("res://") :].strip("/")
    parts = [p for p in rel.split("/") if p]
    if filename is not None:
        parts.append(filename)
    if not parts:
        return None
    bases = [world_tscn.parent]
    if world_tscn.parent.parent != world_tscn.parent:
        bases.append(world_tscn.parent.parent)
    for base in bases:
        for start in range(len(parts)):
            candidate = base.joinpath(*parts[start:])
            if candidate.is_file():
                return candidate
    return None


def resolve_navgraph_path(world_tscn: Path, scene_text: str | None = None) -> Path | None:
    """Resolve the world's navgraph.json matching TerminalWorld3D._load_world()."""
    text = world_tscn.read_text() if scene_text is None else scene_text
    props = _root_props(text)
    if "navigation_graph" in props and _strip_quotes(props["navigation_graph"]):
        return _resolve_scene_path(world_tscn, props["navigation_graph"])
    if "asset_directory" in props and _strip_quotes(props["asset_directory"]):
        return _resolve_scene_path(world_tscn, props["asset_directory"], "navgraph.json")
    return None


def front_facing_views(scene_text: str) -> bool:
    """Whether the scene enables front_facing_views (TerminalWorld3D default true)."""
    return _root_props(scene_text).get("front_facing_views", "true").strip() != "false"


def resolve_surface_ids(entries: list[tuple[str, str, str]]) -> list[str]:
    """Deduplicate surface IDs from (surface_id_prop, node_name, node_path) tuples.

    Matches TerminalSurface3D.id and TerminalWorld3D._load_world().
    """
    used: set[str] = set()
    ids: list[str] = []
    for surface_id_prop, name, path in entries:
        sid = _strip_quotes(surface_id_prop) or name
        if sid in used:
            sid = path
        while sid in used:
            sid += "_new"
        used.add(sid)
        ids.append(sid)
    return ids


def _valid_point(point: object) -> tuple[float, float, float] | None:
    if not isinstance(point, (list, tuple)) or len(point) != 3:
        return None
    coords: list[float] = []
    for value in point:
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            return None
        f = float(value)
        if not math.isfinite(f):
            return None
        coords.append(f)
    return (coords[0], coords[1], coords[2])


def load_navgraph(
    navgraph_path: Path,
) -> tuple[dict[str, int], list[tuple[float, float, float]], list[list[tuple[int, float]]]]:
    """Load walls, nodes, and undirected adjacency from navgraph.json."""
    data = json.loads(navgraph_path.read_text())
    if not isinstance(data, dict):
        raise ValueError(f"{navgraph_path}: navigation graph is not an object")
    walls = data.get("walls", [])
    wall_index = {str(name): i for i, name in enumerate(walls)}
    nodes: list[tuple[float, float, float]] = []
    for idx, raw in enumerate(data.get("nodes", [])):
        pt = _valid_point(raw)
        if pt is None:
            raise ValueError(f"{navgraph_path}: invalid node {idx}")
        nodes.append(pt)
    adjacency: list[list[tuple[int, float]]] = [[] for _ in nodes]
    for edge in data.get("edges", []):
        if not isinstance(edge, (list, tuple)) or len(edge) != 3:
            continue
        i, j, dist = int(edge[0]), int(edge[1]), float(edge[2])
        if 0 <= i < len(nodes) and 0 <= j < len(nodes):
            adjacency[i].append((j, dist))
            adjacency[j].append((i, dist))
    return wall_index, nodes, adjacency


def reweight_adjacency(
    adjacency: list[list[tuple[int, float]]],
    nodes: list[tuple[float, float, float]],
) -> None:
    """Recompute edge weights from node coordinates (NavigationGraph::reweight)."""
    if len(nodes) != len(adjacency):
        raise ValueError("navigation positions do not match adjacency size")
    for src, links in enumerate(adjacency):
        p_src = nodes[src]
        for idx, (dst, _) in enumerate(links):
            if 0 <= dst < len(nodes):
                links[idx] = (dst, math.dist(p_src, nodes[dst]))


def load_authored_routes(
    routes_path: Path,
    wall_index: dict[str, int],
) -> dict[tuple[int, int], list[tuple[float, float, float]]]:
    """Load authored camera_routes.json entries (SpatialTerminalWorld._load_authored_routes)."""
    data = json.loads(routes_path.read_text())
    if not isinstance(data, dict):
        return {}
    authored: dict[tuple[int, int], list[tuple[float, float, float]]] = {}
    for entry in data.get("routes", []):
        if not isinstance(entry, dict):
            continue
        src = wall_index.get(str(entry.get("from", "")))
        dst = wall_index.get(str(entry.get("to", "")))
        if src is None or dst is None or src == dst:
            continue
        raw_points = entry.get("points", [])
        if not isinstance(raw_points, list):
            continue
        points: list[tuple[float, float, float]] = []
        valid = True
        for raw_pt in raw_points:
            pt = _valid_point(raw_pt)
            if pt is None:
                valid = False
                break
            points.append(pt)
        if not valid:
            continue
        authored[(src, dst)] = points
        if entry.get("bidirectional", True):
            authored[(dst, src)] = list(reversed(points))
    return authored


def shortest_path(
    adjacency: list[list[tuple[int, float]]],
    start: int,
    goal: int,
) -> list[int]:
    """Exact Dijkstra matching crates/scene-core/src/navigation.rs Frontier tie policy."""
    count = len(adjacency)
    if not (0 <= start < count and 0 <= goal < count):
        return []
    costs = [math.inf] * count
    previous = [-1] * count
    heap: list[tuple[float, int]] = []

    def push(cost: float, node: int) -> None:
        heap.append((cost, node))
        child = len(heap) - 1
        while child > 0:
            parent = (child - 1) // 2
            if heap[parent][0] <= heap[child][0]:
                break
            heap[parent], heap[child] = heap[child], heap[parent]
            child = parent

    def pop() -> tuple[float, int]:
        top = heap[0]
        last = heap.pop()
        if heap:
            heap[0] = last
            parent = 0
            while True:
                left = parent * 2 + 1
                right = left + 1
                smallest = parent
                if left < len(heap) and heap[left][0] < heap[smallest][0]:
                    smallest = left
                if right < len(heap) and heap[right][0] < heap[smallest][0]:
                    smallest = right
                if smallest == parent:
                    break
                heap[parent], heap[smallest] = heap[smallest], heap[parent]
                parent = smallest
        return top

    costs[start] = 0.0
    push(0.0, start)
    while heap:
        cost, node = pop()
        if cost > costs[node]:
            continue
        if node == goal:
            break
        for nxt, distance in adjacency[node]:
            if not (0 <= nxt < count) or not math.isfinite(distance) or distance < 0.0:
                continue
            next_cost = cost + distance
            if next_cost < costs[nxt]:
                costs[nxt] = next_cost
                previous[nxt] = node
                push(next_cost, nxt)

    if not math.isfinite(costs[goal]):
        return []
    path = [goal]
    while path[-1] != start:
        path.append(previous[path[-1]])
    path.reverse()
    return path


def _nearest_nav(nodes: list[tuple[float, float, float]], eye: tuple[float, float, float]) -> int:
    best = -1
    best_sq = math.inf
    ex, ey, ez = eye
    for idx, (nx, ny, nz) in enumerate(nodes):
        dx, dy, dz = nx - ex, ny - ey, nz - ez
        d2 = dx * dx + dy * dy + dz * dz
        if d2 < best_sq:
            best_sq = d2
            best = idx
    return best


def _intermediate_points(
    raw_points: list[tuple[float, float, float]],
    from_eye: tuple[float, float, float],
    to_eye: tuple[float, float, float],
) -> list[list[float]]:
    """Filter out start/end eye duplicates and near-coincident points, rounded to 6 dp."""
    kept: list[tuple[float, float, float]] = []
    prev = from_eye
    for pt in raw_points:
        if math.dist(pt, prev) <= ENDPOINT_EPSILON:
            continue
        if math.dist(pt, to_eye) <= ENDPOINT_EPSILON:
            continue
        kept.append(pt)
        prev = pt
    return [[round(c, 6) for c in pt] for pt in kept]


def extract_routes(
    world_tscn: Path,
    surfaces: list[tuple[str, list[float]]],
    *,
    front_facing: bool | None = None,
    navgraph_path: Path | None = None,
    routes_path: Path | None = None,
) -> list[dict]:
    """Export directed traversal routes between zero-based view indices.

    `surfaces` is a list of `(surface_id, eye)` in view order (`0..N-1`).
    Authored routes from `camera_routes.json` take precedence; missing pairs
    fall back to shortest paths on `navgraph.json`. Only intermediate eye
    positions are included, and direct pairs with no intermediate waypoints are
    omitted.
    """
    scene_text = world_tscn.read_text() if world_tscn.is_file() else ""
    if front_facing is None:
        front_facing = front_facing_views(scene_text) if scene_text else True
    nav_path = navgraph_path if navgraph_path is not None else resolve_navgraph_path(world_tscn, scene_text)
    if nav_path is None or not nav_path.is_file():
        return []

    wall_index, nodes, adjacency = load_navgraph(nav_path)
    if not nodes:
        return []

    eyes = [tuple(float(c) for c in eye) for _, eye in surfaces]
    if front_facing:
        for (sid, _), eye in zip(surfaces, eyes):
            node_idx = wall_index.get(sid)
            if node_idx is not None and 0 <= node_idx < len(nodes):
                nodes[node_idx] = eye
        reweight_adjacency(adjacency, nodes)

    r_path = routes_path if routes_path is not None else nav_path.with_name("camera_routes.json")
    authored = load_authored_routes(r_path, wall_index) if r_path.is_file() else {}

    nav_for_view = [
        wall_index[sid] if sid in wall_index else _nearest_nav(nodes, eye)
        for (sid, _), eye in zip(surfaces, eyes)
    ]

    # Cache graph fallback paths symmetrically (SpatialTerminalWorld._normal_routes).
    normal_cache: dict[tuple[int, int], list[tuple[float, float, float]]] = {}
    routes: list[dict] = []
    count = len(surfaces)
    for i in range(count):
        for j in range(count):
            if i == j:
                continue
            src_node, dst_node = nav_for_view[i], nav_for_view[j]
            if src_node < 0 or dst_node < 0:
                continue
            pair = (src_node, dst_node)
            if pair in authored:
                raw_points = authored[pair]
            else:
                if pair not in normal_cache:
                    path = shortest_path(adjacency, src_node, dst_node)
                    pts = [nodes[k] for k in path]
                    normal_cache[pair] = pts
                    rev = (dst_node, src_node)
                    if rev not in normal_cache:
                        normal_cache[rev] = list(reversed(pts))
                raw_points = normal_cache[pair]
            points = _intermediate_points(raw_points, eyes[i], eyes[j])
            if points:
                routes.append({"from": i, "to": j, "points": points})

    validate_routes(routes, count)
    return routes


def validate_routes(routes: list[dict], view_count: int) -> None:
    """Validate camera.json routes against the GPUI schema."""
    seen: set[tuple[int, int]] = set()
    for idx, route in enumerate(routes):
        if not isinstance(route, dict) or set(route) != {"from", "to", "points"}:
            raise ValueError(f"route {idx}: expected keys ['from', 'points', 'to']")
        src, dst, points = route["from"], route["to"], route["points"]
        if (
            isinstance(src, bool)
            or isinstance(dst, bool)
            or not isinstance(src, int)
            or not isinstance(dst, int)
        ):
            raise ValueError(f"route {idx}: from/to must be integers")
        if not (0 <= src < view_count and 0 <= dst < view_count) or src == dst:
            raise ValueError(f"route {idx}: invalid view pair ({src}, {dst}) for {view_count} views")
        if (src, dst) in seen:
            raise ValueError(f"route {idx}: duplicate directed pair ({src}, {dst})")
        seen.add((src, dst))
        if not isinstance(points, list) or not points:
            raise ValueError(f"route {idx}: points must be a non-empty list")
        for p_idx, point in enumerate(points):
            if _valid_point(point) is None:
                raise ValueError(f"route {idx} point {p_idx}: expected 3 finite numbers")


def merge_camera_document(
    existing: dict | None,
    defaults: dict,
    views: list[dict],
    routes: list[dict] | None = None,
) -> dict:
    """Preserve top-level fields from `existing` (or `defaults`), setting views and optional routes."""
    doc = dict(existing) if existing is not None else dict(defaults)
    doc.pop("routes", None)
    doc["views"] = views
    if routes:
        validate_routes(routes, len(views))
        doc["routes"] = routes
    return doc
