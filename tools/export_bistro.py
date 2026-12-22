# Full Bistro -> lit GFT1 bistro.mesh: every original triangle, base-colour and
# emission PNGs, and the 8 baked lightmaps packed in one RGBA16F atlas
# (RGB = lightmap x baked_light_gain, A = shadow_fill), plus camera.json with
# the 9 authored front-facing destination views.
# Run: blender -b --python-exit-code 1 --python tools/export_bistro.py -- <preview directory> <output directory> [--world <world.tscn>]
# Views only (no Blender): python3 tools/export_bistro.py --views-only <world.tscn> <output directory>
import json
import math
import os
import re
import struct
import sys
import time
import zlib
from collections import defaultdict
from pathlib import Path

_TOOLS_DIR = str(Path(__file__).resolve().parent)
if _TOOLS_DIR not in sys.path:
    sys.path.insert(0, _TOOLS_DIR)
import world_routes  # noqa: E402

MAX_VERTS = 5_000_000
MAX_INDICES = 24_000_000
ATLAS_W, ATLAS_H = 4096, 3072
EXPOSURE, WHITE = (
    1.0,
    1.0,
)  # Physical exposure normalization cancels the camera multiplier.
t0 = time.time()


def log(*a):
    print(f"[{time.time() - t0:7.1f}s]", *a, flush=True)


# ------------------------------------------------------------ camera.json
# Top-level pose kept when no camera.json exists yet: the Bistro preview pose.
BISTRO_POSE = {
    "eye": [-14.12, 2.62, -7.16],
    "target": [22.15, 2.2, 20.98],
    "fov_y": 1.0472,
    "near": 0.1,
    "far": 300.0,
}
POSE_KEYS = ("eye", "target", "fov_y", "near", "far")
SURFACE_SCRIPT = "res://scenes/TerminalSurface3D.gd"
# Godot defaults for properties a node leaves unset.
CAMERA_DEFAULTS = {"fov": 75.0, "keep_aspect": 1, "near": 0.05, "far": 4000.0}
IDENTITY = ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)), (0.0, 0.0, 0.0)


def _numbers(value):
    inner = value[value.index("(") + 1 : value.rindex(")")]
    return [float(x) for x in inner.split(",")]


def _node_transform(props):
    """Local (rows, origin). Godot writes Transform3D basis row-major, then origin."""
    for key in ("rotation", "rotation_degrees", "quaternion", "basis", "scale"):
        if key in props:
            raise ValueError(f"unsupported node property {key!r}; save the transform instead")
    if "transform" in props:
        m = _numbers(props["transform"])
        if len(m) != 12:
            raise ValueError(f"bad Transform3D {props['transform']!r}")
        return (tuple(m[0:3]), tuple(m[3:6]), tuple(m[6:9])), tuple(m[9:12])
    origin = tuple(_numbers(props["position"])) if "position" in props else (0.0, 0.0, 0.0)
    return IDENTITY[0], origin


def _compose(parent, child):
    (pr, po), (cr, co) = parent, child
    rows = tuple(tuple(sum(pr[i][k] * cr[k][j] for k in range(3)) for j in range(3)) for i in range(3))
    origin = tuple(sum(pr[i][k] * co[k] for k in range(3)) + po[i] for i in range(3))
    return rows, origin


def _column(rows, j):
    return tuple(rows[i][j] for i in range(3))


def _sub(a, b):
    return tuple(x - y for x, y in zip(a, b))


def _dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def _normalized(v):
    n = math.sqrt(_dot(v, v))
    if n < 1e-9:
        raise ValueError("degenerate basis vector")
    return tuple(x / n for x in v)


MAX_ROLL_DEGREES = 0.01


def _cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def _roll_degrees(direction, up):
    """Angle between the authored camera up and +Y, both projected off `direction`
    (Godot looking_at(target, up) versus GPUI's looking_at(target, Y))."""
    forward = _normalized(direction)
    if abs(forward[1]) > 0.999:
        raise ValueError("view looks straight up or down; GPUI would pick another up axis")

    def level(u):
        return _normalized(_sub(u, tuple(forward[i] * _dot(u, forward) for i in range(3))))

    authored, gpui = level(up), level((0.0, 1.0, 0.0))
    sine = _dot(_cross(gpui, authored), forward)
    return abs(math.degrees(math.atan2(sine, _dot(gpui, authored))))


def parse_scene(text):
    """Godot .tscn nodes in file order: name, type, path, parent path, properties."""
    ext, nodes, props = {}, [], None
    for line in text.splitlines():
        if line.startswith("["):
            props = None
            attrs = dict(re.findall(r'(\w+)="([^"]*)"', line))
            if line.startswith("[ext_resource"):
                ext[attrs["id"]] = attrs.get("path", "")
            elif line.startswith("[node"):
                parent = attrs.get("parent")
                path = "." if parent is None else attrs["name"] if parent == "." else f"{parent}/{attrs['name']}"
                props = {}
                nodes.append({"name": attrs["name"], "type": attrs.get("type", ""), "path": path,
                              "parent": parent, "props": props})
        elif props is not None and " = " in line:
            key, value = line.split(" = ", 1)
            props[key.strip()] = value.strip()
    for node in nodes:
        script = re.fullmatch(r'ExtResource\("([^"]+)"\)', node["props"].get("script", ""))
        node["script"] = ext.get(script.group(1)) if script else None
    return nodes


def destination_surfaces(text):
    """[(surface_id, authored camera view)] for each TerminalSurface3D in Godot visit order.

    Matches TerminalWorld3D: with front_facing_views (the default) the eye moves
    onto the screen normal at its depth and looks at the screen centre.
    fov_x is the ViewPose fov in radians; keep_aspect must be KEEP_WIDTH.
    """
    nodes = parse_scene(text)
    by_path = {n["path"]: n for n in nodes}

    def world(path):
        node = by_path[path]
        local = _node_transform(node["props"])
        if node["parent"] is None:
            return local
        return _compose(world(node["parent"] if node["parent"] != "." else "."), local)

    root = by_path["."]
    front_facing = root["props"].get("front_facing_views", "true") != "false"
    surfaces = [n for n in nodes if n["script"] == SURFACE_SCRIPT]
    order = {n["path"]: i for i, n in enumerate(surfaces)}
    surfaces.sort(key=lambda n: (int(n["props"].get("visit_order", "0")), order[n["path"]]))
    surface_ids = world_routes.resolve_surface_ids(
        [(s["props"].get("surface_id", ""), s["name"], s["path"]) for s in surfaces]
    )
    result = []
    for surface, name in zip(surfaces, surface_ids):
        poses = [n for n in nodes if n["type"] == "Camera3D" and n["parent"] == surface["path"]]
        if not poses:
            raise ValueError(f"{name}: destination has no ViewPose camera")
        pose = poses[0]
        cam = {k: float(pose["props"].get(k, v)) for k, v in CAMERA_DEFAULTS.items()}
        if int(cam["keep_aspect"]) != 0:
            raise ValueError(f"{name}: ViewPose must keep width (keep_aspect = 0) for fov_x")
        screen_rows, screen_origin = world(surface["path"])
        pose_rows, eye = world(pose["path"])
        if front_facing:
            normal = _normalized(_column(screen_rows, 2))
            up = _normalized(_column(screen_rows, 1))
            depth = max(abs(_dot(_sub(eye, screen_origin), normal)), 0.1)
            eye = tuple(o + n * depth for o, n in zip(screen_origin, normal))
            target = screen_origin
        else:
            forward = tuple(-x for x in _normalized(_column(pose_rows, 2)))
            up = _normalized(_column(pose_rows, 1))
            depth = max(abs(_dot(_sub(screen_origin, eye), forward)), 0.1)
            target = tuple(e + f * depth for e, f in zip(eye, forward))
        # camera.json views carry no up vector; GPUI looks with +Y up. Pitch is
        # fine, roll is not representable.
        roll = _roll_degrees(_sub(target, eye), up)
        if roll > MAX_ROLL_DEGREES:
            raise ValueError(f"{name}: view needs {roll:.3f} deg roll; camera.json cannot express roll")
        result.append((
            name,
            {
                "eye": [round(x, 6) for x in eye],
                "target": [round(x, 6) for x in target],
                "fov_x": round(math.radians(cam["fov"]), 6),
                "near": cam["near"],
                "far": cam["far"],
            },
        ))
    return result


def destination_views(text):
    """authored camera views for each TerminalSurface3D, in Godot visit order."""
    return [view for _, view in destination_surfaces(text)]


def _check_view(view, fov_key, low, high, where):
    if set(view) != {"eye", "target", fov_key, "near", "far"}:
        raise ValueError(f"{where}: keys {sorted(view)}")
    values = [*view["eye"], *view["target"], view[fov_key], view["near"], view["far"]]
    if len(view["eye"]) != 3 or len(view["target"]) != 3 or not all(math.isfinite(v) for v in values):
        raise ValueError(f"{where}: non-finite or malformed pose")
    if not (low <= view[fov_key] <= high and 0 < view["near"] < view["far"]):
        raise ValueError(f"{where}: {fov_key}/near/far out of range")
    if _dot(_sub(view["target"], view["eye"]), _sub(view["target"], view["eye"])) < 1e-12:
        raise ValueError(f"{where}: eye equals target")


def camera_document(existing, views, routes=None):
    """camera.json: existing top-level fields (else BISTRO_POSE), views, and optional routes."""
    top = {k: existing[k] for k in POSE_KEYS} if existing is not None else dict(BISTRO_POSE)
    # world_preview.rs camera(): fov_y in [0.2, 2.2], 0 < near < far.
    _check_view(top, "fov_y", 0.2, 2.2, "top-level pose")
    for i, view in enumerate(views):
        _check_view(view, "fov_x", 1e-3, math.pi - 1e-3, f"view {i}")
    if not views:
        raise ValueError("no destination views")
    return world_routes.merge_camera_document(existing, BISTRO_POSE, views, routes)


def write_camera(world_tscn, out, *, existing_camera=None, navgraph=None, routes_file=None):
    """Write out/camera.json, keeping existing top-level fields and adding traversal routes."""
    out = Path(out)
    world_tscn = Path(world_tscn)
    out.mkdir(parents=True, exist_ok=True)
    path = out / "camera.json"
    source = Path(existing_camera) if existing_camera is not None else path
    existing = json.loads(source.read_text()) if source.is_file() else None
    text = world_tscn.read_text()
    surfaces = destination_surfaces(text)
    views = [view for _, view in surfaces]
    routes = world_routes.extract_routes(
        world_tscn,
        [(sid, view["eye"]) for sid, view in surfaces],
        navgraph_path=Path(navgraph) if navgraph is not None else None,
        routes_path=Path(routes_file) if routes_file is not None else None,
    )
    document = camera_document(existing, views, routes)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(document, indent=2) + "\n")
    os.replace(tmp, path)
    log("wrote", path, len(document["views"]), "views,", len(document.get("routes", [])), "routes")
    return document


# ------------------------------------------------------------ mesh
def material_batches(records):
    """Group identical image bytes and emission settings in first-use order."""
    batches = []
    current = {}
    for diffuse, emission, strength, verts, indices in records:
        key = (diffuse, emission, struct.pack("<f", strength))
        chunks, nv, ni = current.get(key, (None, 0, 0))
        if len(verts) > MAX_VERTS or len(indices) > MAX_INDICES:
            raise ValueError("Oversized GFT1 material")
        if chunks is None or nv + len(verts) > MAX_VERTS or ni + len(indices) > MAX_INDICES:
            chunks, nv, ni = [], 0, 0
            batches.append((diffuse, emission, strength, chunks))
        chunks.append((nv, verts, indices))
        current[key] = chunks, nv + len(verts), ni + len(indices)
    return batches


def write_materials(f, batches):
    for diffuse, emission, strength, chunks in batches:
        for image in (diffuse, emission):
            f.write(struct.pack("<I", len(image)))
            f.write(image)
        f.write(struct.pack("<fII", strength, sum(len(v) for _, v, _ in chunks),
                            sum(len(i) for _, _, i in chunks)))
        for _, verts, _ in chunks:
            f.write(verts.astype("<f4", copy=False).tobytes())
        for base, _, indices in chunks:
            shifted = indices + base if base else indices
            f.write(shifted.astype("<u4", copy=False).tobytes())


def export_mesh(SRC, OUT):
    import bpy
    import numpy as np

    with open(SRC / "geometry.glb", "rb") as f:
        magic, _, _ = struct.unpack("<III", f.read(12))
        assert magic == 0x46546C67
        jlen, _ = struct.unpack("<II", f.read(8))
        gltf = json.loads(f.read(jlen))
        blen, _ = struct.unpack("<II", f.read(8))
        BIN = f.read(blen)
    CT = {5126: np.float32, 5125: np.uint32, 5123: np.uint16, 5121: np.uint8}
    NC = {"SCALAR": 1, "VEC2": 2, "VEC3": 3}


    def accessor(i):
        a = gltf["accessors"][i]
        v = gltf["bufferViews"][a["bufferView"]]
        dt = np.dtype(CT[a["componentType"]])
        n = NC[a["type"]]
        assert v.get("byteStride", dt.itemsize * n) == dt.itemsize * n
        arr = np.frombuffer(
            BIN, dt, a["count"] * n, v.get("byteOffset", 0) + a.get("byteOffset", 0)
        )
        return arr.reshape(a["count"], n) if n > 1 else arr


    for node in gltf["nodes"]:
        assert not {"matrix", "translation", "rotation", "scale"} & node.keys()

    manifest = json.loads((SRC / "manifest.json").read_text())
    mat_info = manifest["materials"]
    chunks = {c["name"]: c for c in manifest["chunks"]}

    # ------------------------------------------------------------ lightmap atlas
    # Cafe 2048^2 top-left; the 1024^2 street maps fill the right half, then the bottom row.
    SLOTS = [
        (2048, 0),
        (3072, 0),
        (2048, 1024),
        (3072, 1024),
        (0, 2048),
        (1024, 2048),
        (2048, 2048),
        (3072, 2048),
    ]
    order = ["Cafe"] + sorted(n for n in chunks if n != "Cafe")
    assert len(order) == 8 and chunks["Cafe"]["resolution"] == 2048
    # BistroBaked.gd grading per chunk: linear RGB carries baked_light_gain,
    # alpha carries shadow_fill. The unused slot stays zero.
    GAIN = {"Cafe": 0.5}
    EXTERIOR_GAIN = 0.65  # interior/exterior_baked_light_gain
    FILL = {"Cafe": 0.018}
    EXTERIOR_FILL = 0.012  # interior/exterior_shadow_fill
    atlas = np.zeros((ATLAS_H, ATLAS_W, 4), np.float16)
    rect = {}  # chunk -> (x, y, w, h)
    street = iter(SLOTS)
    for name in order:
        img = bpy.data.images.load(
            str(SRC / chunks[name]["lightmap"]), check_existing=False
        )
        w, h = img.size
        px = np.empty(w * h * 4, np.float32)
        img.pixels.foreach_get(px)
        bpy.data.images.remove(img)
        px = px.reshape(h, w, 4)[::-1, :, :3]  # row 0 = top, matching glTF v
        neg = int((px < 0).sum())
        bad = int((~np.isfinite(px)).sum())
        px = np.clip(np.nan_to_num(px, nan=0.0, posinf=65504.0, neginf=0.0), 0.0, 65504.0)
        gain = GAIN.get(name, EXTERIOR_GAIN)
        fill = FILL.get(name, EXTERIOR_FILL)
        px = np.minimum(px * gain, 65504.0)
        if name == "Cafe":
            x, y = 0, 0
            assert (w, h) == (2048, 2048)
        else:
            x, y = next(street)
            assert (w, h) == (1024, 1024), (name, w, h)
        atlas[y : y + h, x : x + w, :3] = px.astype(np.float16)
        atlas[y : y + h, x : x + w, 3] = fill
        rect[name] = (x, y, w, h)
        log(
            f"lightmap {name} {w}x{h} at {x},{y}: gain {gain} fill {fill}, graded max {px.max():.1f}, negatives clamped {neg}, non-finite {bad}"
        )


    # ------------------------------------------------------------ materials
    def png_1x1(rgba):
        px = bytes(
            int(round(max(0.0, min(1.0, c)) ** (1 / 2.2) * 255))
            if i < 3
            else int(round(c * 255))
            for i, c in enumerate(rgba)
        )

        def chunk(t, d):
            return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))

        return (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\x00" + px))
            + chunk(b"IEND", b"")
        )


    # Materials sharing diffuse, emission texture and strength share a record.
    groups = defaultdict(list)
    uv1_out = 0
    for node in gltf["nodes"]:
        name = node["name"]
        x, y, w, h = rect[name]
        for prim in gltf["meshes"][node["mesh"]]["primitives"]:
            info = mat_info[gltf["materials"][prim["material"]]["name"]]
            assert info["color"] == [1.0, 1.0, 1.0, 1.0] or not info["base_texture"]
            strength = float(info["emission_strength"]) if info["emission_texture"] else 0.0
            key = (
                info["base_texture"] or ("color", tuple(info["color"])),
                info["emission_texture"] if strength else "",
                strength,
            )
            at = prim["attributes"]
            uv1 = accessor(at["TEXCOORD_1"]).astype(np.float64)
            uv1_out += int(((uv1 < 0) | (uv1 > 1)).any(1).sum())
            # Half-texel inside this chunk's subrect, then normalised atlas coordinates.
            u = np.clip(uv1[:, 0], 0.5 / w, 1 - 0.5 / w)
            v = np.clip(uv1[:, 1], 0.5 / h, 1 - 0.5 / h)
            g = np.stack([(x + u * w) / ATLAS_W, (y + v * h) / ATLAS_H], 1)
            groups[key].append(
                (
                    accessor(at["POSITION"]),
                    accessor(at["TEXCOORD_0"]),
                    g,
                    accessor(prim["indices"]),
                )
            )
    log(f"{len(groups)} materials; {uv1_out} lightmap UVs outside [0,1] clamped")

    records = []
    for key, prims in groups.items():
        pos, uv0, uv1, idx, base = [], [], [], [], 0
        for p, t, g, i in prims:
            pos.append(p)
            uv0.append(t)
            uv1.append(g)
            idx.append(i.astype(np.int64) + base)
            base += len(p)
        v = np.concatenate(
            [np.concatenate(pos), np.concatenate(uv0), np.concatenate(uv1)], 1
        ).astype(np.float64)
        idx = np.concatenate(idx)
        # Shift each triangle's UV0 by whole repeats (identical under repeat
        # sampling) so f32 keeps precision for tiling UVs in the tens of thousands.
        corners = v[idx].reshape(-1, 3, 7)
        corners[..., 3:5] -= np.floor(corners[..., 3:5].min(axis=1, keepdims=True))
        v = corners.reshape(-1, 7).astype("<f4")
        # Merge exact (xyz, uv0, uv1) duplicates: UV0 and lightmap seams stay split.
        uniq, inv = np.unique(
            np.ascontiguousarray(v).view(np.dtype((np.void, 28))).ravel(),
            return_inverse=True,
        )
        v = uniq.view("<f4").reshape(-1, 7)
        idx = inv.ravel()
        diffuse = (
            (SRC / key[0]).read_bytes() if isinstance(key[0], str) else png_1x1(key[0][1])
        )
        emission = (SRC / key[1]).read_bytes() if key[1] else b""
        tris = idx.reshape(-1, 3)
        start = 0
        while start < len(tris):
            end = min(len(tris), start + MAX_INDICES // 3)
            while True:
                used, local = np.unique(tris[start:end], return_inverse=True)
                if len(used) <= MAX_VERTS:
                    break
                end = start + (end - start) // 2
            records.append(
                (diffuse, emission, key[2], v[used], local.ravel().astype("<u4"))
            )
            start = end
        log(
            key[0] if isinstance(key[0], str) else "colour",
            key[1] or "-",
            f"{len(prims)} prims, {len(v)} verts",
        )

    OUT.mkdir(parents=True, exist_ok=True)
    batches = material_batches(records)
    with open(OUT / "bistro.mesh", "wb") as f:
        f.write(b"GFT1")
        f.write(struct.pack("<IIIff", len(batches), ATLAS_W, ATLAS_H, EXPOSURE, WHITE))
        f.write(atlas.astype("<f2").tobytes())
        write_materials(f, batches)
    log("wrote", (OUT / "bistro.mesh").stat().st_size, "bytes,", len(batches), "records")


def _pop_opt(argv, flag):
    if flag not in argv:
        return None, argv
    i = argv.index(flag)
    if i + 1 >= len(argv):
        sys.exit(f"missing value for {flag}")
    return Path(argv[i + 1]), argv[:i] + argv[i + 2 :]


def main(argv):
    world, argv = _pop_opt(argv, "--world")
    existing, argv = _pop_opt(argv, "--existing")
    navgraph, argv = _pop_opt(argv, "--navgraph")
    routes_file, argv = _pop_opt(argv, "--routes")
    if argv and argv[0] == "--views-only":
        if len(argv) != 3:
            sys.exit("usage: export_bistro.py --views-only <world.tscn> <output directory> [--existing <camera.json>] [--navgraph <navgraph.json>] [--routes <camera_routes.json>]")
        write_camera(
            Path(argv[1]),
            Path(argv[2]),
            existing_camera=existing,
            navgraph=navgraph,
            routes_file=routes_file,
        )
        return
    if len(argv) != 2:
        sys.exit("usage: export_bistro.py -- <preview directory> <output directory> [--world <world.tscn>]")
    src, out = Path(argv[0]), Path(argv[1])
    # The preview lives in <bistro-world>/generated/preview; world.tscn is the pack root's.
    world = world or src.parents[1] / "world.tscn"
    if not world.is_file():
        sys.exit(f"missing {world}; pass --world <world.tscn>")
    write_camera(world, out, existing_camera=existing, navgraph=navgraph, routes_file=routes_file)
    export_mesh(src, out)
    # Blender runs scripts without adding the exporter directory to sys.path.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from world_lua import write_world_lua

    write_world_lua(out, "bistro")


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else sys.argv[1:])
