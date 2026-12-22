# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["numpy>=2", "embreex>=2.17"]
# ///
"""Bake an unlit GFT1 landscape and its authored camera/light data into a private world.

Run uv run tools/bake_landscape.py scene.mesh world.tscn output-directory
Keep the input licence alongside the mesh. All lengths are in metres.
"""

import argparse
import json
import math
import os
import re
import shutil
import struct
import sys
from pathlib import Path

try:
    import numpy as np
    from embreex.mesh_construction import TriangleMesh
    from embreex.rtcore_scene import EmbreeScene
except ImportError:
    np = TriangleMesh = EmbreeScene = None

_TOOLS_DIR = str(Path(__file__).resolve().parent)
if _TOOLS_DIR not in sys.path:
    sys.path.insert(0, _TOOLS_DIR)
import world_routes  # noqa: E402

SIZE = 4096
EXPOSURE = 2**-1.8


ASPECT = 16 / 9
LUMEN_SCALE = 1 / (4 * math.pi * 38400)


def nodes(text):
    """[(header attrs, {property: raw value})] in file order."""
    out = []
    for block in re.split(r"\n(?=\[)", text):
        head = re.match(r"\[node ([^\]]*)\]", block)
        if not head:
            continue
        attrs = dict(re.findall(r'(\w+)="([^"]*)"', head.group(1)))
        props = dict(re.findall(r"^(\w+) = (.+)$", block, re.M))
        out.append((attrs, props))
    return out


def numbers(raw):
    """The arguments of `Type(...)`, or a bare number."""
    inside = raw[raw.index("(") + 1 : raw.rindex(")")] if "(" in raw else raw
    return [float(v) for v in inside.split(",")]


def transform(props):
    """(3x3 row-major basis, origin)."""
    if "transform" in props:
        v = numbers(props["transform"])
        assert len(v) == 12, props["transform"]
        return [v[0:3], v[3:6], v[6:9]], v[9:12]
    origin = numbers(props["position"]) if "position" in props else [0.0, 0.0, 0.0]
    return [[1.0, 0, 0], [0, 1.0, 0], [0, 0, 1.0]], origin


def compose(parent, child):
    (pb, po), (cb, co) = parent, child
    basis = [
        [sum(pb[i][k] * cb[k][j] for k in range(3)) for j in range(3)] for i in range(3)
    ]
    origin = [sum(pb[i][k] * co[k] for k in range(3)) + po[i] for i in range(3)]
    return basis, origin


def column(basis, j):
    return [basis[i][j] for i in range(3)]


def normalize(v):
    n = math.sqrt(sum(c * c for c in v))
    return [c / n for c in v]


def srgb_to_linear(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def rounded(values):
    return [round(v, 6) for v in values]


def read_scene(path, *, navgraph=None, routes_file=None):
    """Read the ten horizontal-FOV viewpoints, optional traversal routes, and spotlight parameters."""
    path = Path(path)
    text = path.read_text()
    scene = nodes(text)
    surfaces = [(a["name"], p) for a, p in scene if a.get("parent") == "Surfaces"]
    poses = {
        a["parent"].split("/", 1)[1]: p
        for a, p in scene
        if a.get("name") == "ViewPose" and a.get("parent", "").startswith("Surfaces/")
    }
    views = []
    for file_index, (name, props) in enumerate(surfaces):
        pose = poses[name]
        assert int(pose.get("keep_aspect", "1")) == 0, f"{name}: fov is not horizontal"
        surface = transform(props)
        basis, eye = compose(surface, transform(pose))
        forward = normalize([-c for c in column(basis, 2)])
        # Aim at the depth of the surface the view frames.
        depth = sum((s - e) * f for s, e, f in zip(surface[1], eye, forward))
        target = [e + f * depth for e, f in zip(eye, forward)]
        views.append(
            (
                int(props["visit_order"]),
                file_index,
                props.get("surface_id", ""),
                name,
                f"Surfaces/{name}",
                {
                    "eye": rounded(eye),
                    "target": rounded(target),
                    "fov_x": round(math.radians(float(pose["fov"])), 6),
                    "near": float(pose["near"]),
                    "far": float(pose["far"]),
                },
            )
        )
    views.sort(key=lambda v: (v[0], v[1]))
    orders = [v[0] for v in views]
    assert orders == list(range(10)), orders
    surface_ids = world_routes.resolve_surface_ids([(v[2], v[3], v[4]) for v in views])
    lights = []
    for attrs, props in scene:
        if attrs.get("type") != "SpotLight3D":
            continue
        basis, position = transform(props)
        axis = normalize([-c for c in column(basis, 2)])
        color = numbers(props["light_color"])[:3]
        lumens = float(props["light_intensity_lumens"]) * LUMEN_SCALE
        lights.append(
            rounded(
                position
                + [float(props["spot_range"])]
                + axis
                + [math.cos(math.radians(float(props["spot_angle"])))]
                + [srgb_to_linear(c) * lumens for c in color]
                + [1 / float(props["spot_angle_attenuation"])]
            )
        )
    assert len(lights) == 28 and all(len(light) == 12 for light in lights), len(lights)
    first = views[0][5]
    fov_y = 2 * math.atan(math.tan(first["fov_x"] / 2) / ASPECT)
    routes = world_routes.extract_routes(
        path,
        [(sid, v[5]["eye"]) for sid, v in zip(surface_ids, views)],
        front_facing=world_routes.front_facing_views(text),
        navgraph_path=Path(navgraph) if navgraph is not None else None,
        routes_path=Path(routes_file) if routes_file is not None else None,
    )
    camera = {
        "eye": first["eye"],
        "target": first["target"],
        "fov_y": round(fov_y, 6),
        "near": first["near"],
        "far": first["far"],
        "views": [v[5] for v in views],
        "lights": lights,
    }
    if routes:
        camera["routes"] = routes
    return camera


def write_camera(scene_path, out_dir, *, existing_camera=None, navgraph=None, routes_file=None):
    """Write out_dir/camera.json, preserving existing top-level fields and adding routes."""
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    path = out_dir / "camera.json"
    source = Path(existing_camera) if existing_camera is not None else path
    existing = json.loads(source.read_text()) if source.is_file() else None
    camera = read_scene(scene_path, navgraph=navgraph, routes_file=routes_file)
    camera.pop("lights", None)
    defaults = {k: camera[k] for k in ("eye", "target", "fov_y", "near", "far")}
    document = world_routes.merge_camera_document(
        existing, defaults, camera["views"], camera.get("routes")
    )
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(document, indent=2) + "\n")
    os.replace(tmp, path)
    return document


def read_parts(path):
    with path.open("rb") as f:
        magic, count, width, height, _, _ = struct.unpack("<4I2f", f.read(24))
        if (
            magic != int.from_bytes(b"GFT1", "little")
            or width
            or height
            or not 1 <= count <= 4096
        ):
            raise ValueError("expected unlit GFT1 source")
        for _ in range(count):
            (length,) = struct.unpack("<I", f.read(4))
            image = f.read(length)
            emission, strength, nv, ni = struct.unpack("<IfII", f.read(16))
            if emission or strength or ni % 3 or not 0 < ni <= 5_000_000:
                raise ValueError("invalid unlit geometry")
            v = np.fromfile(f, "<f4", nv * 7).reshape(nv, 7)
            idx = np.fromfile(f, "<u4", ni).reshape(-1, 3)
            yield image, v[idx, :5]
        if f.read(1):
            raise ValueError("trailing bytes")


def lengths(v):
    return np.sqrt(np.einsum("ij,ij->i", v, v))


def charts(tri):
    # Align the longest edge with U. Each face gets a separate rectangle,
    # so even the two sides of a wall can receive different shadows.
    edge = np.roll(tri, -1, axis=1) - tri
    first = np.argmax(np.einsum("ijk,ijk->ij", edge, edge), axis=1)
    order = (first[:, None] + np.arange(3)) % 3
    abc = tri[np.arange(len(tri))[:, None], order]
    base = abc[:, 1] - abc[:, 0]
    side = abc[:, 2] - abc[:, 0]
    normal = np.cross(base, side)
    area2 = lengths(normal)
    width = lengths(base)
    height = area2 / np.maximum(width, 1e-12)
    fraction = np.clip(
        np.einsum("ij,ij->i", base, side) / np.maximum(width**2, 1e-12), 0, 1
    )
    normal /= np.maximum(area2[:, None], 1e-12)
    # Select a uniform texel density that fits the atlas. Collapse tiny faces
    # to a single sample along either axis when sub-texel.
    dims = np.column_stack((width, height))
    low, high = 0.0, 100.0
    for _ in range(18):
        scale = (low + high) / 2
        size = np.clip(np.rint(dims * scale), 0, 511).astype(int) + 1
        if np.sum(size[:, 0] * size[:, 1]) < SIZE**2 * 0.80:
            low = scale
        else:
            high = scale
    size = np.clip(np.rint(dims * low), 0, 511).astype(int) + 1
    origin = np.empty_like(size)
    x = y = row = 0
    for i in np.argsort(-size[:, 1]):
        w, h = size[i]
        if x + w > SIZE:
            y += row
            row = x = 0
        origin[i] = x, y
        x += w
        row = max(row, h)
    if y + row > SIZE:
        raise ValueError(f"atlas overflow {y + row}")
    uv = np.zeros((len(tri), 3, 2), dtype="f")
    uv[:, 1, 0] = 1
    uv[:, 2, 0] = fraction
    uv[:, 2, 1] = 1
    uv = (origin[:, None] + 0.5 + uv * (size[:, None] - 1)) / SIZE
    print(f"{len(tri)} triangles, {low:.2f} texels/m, {y + row} rows", flush=True)
    return (
        abc,
        normal,
        fraction,
        origin,
        size,
        uv[np.arange(len(tri))[:, None], np.argsort(order, axis=1)],
    )


def dot(a, b):
    return np.einsum("ij,ij->i", a, b) if b.ndim == 2 else np.einsum("ij,j->i", a, b)


def shade(scene, p, n, lights):
    key = np.array([0.3, -0.35, -0.88], dtype="f")
    fill = np.array([-0.5, -0.35, -0.6], dtype="f")
    key /= np.linalg.norm(key)
    fill /= np.linalg.norm(fill)
    sun = np.maximum(dot(n, key), 0)
    lit = sun > 0
    if lit.any():
        sun[lit] *= (
            scene.run(p[lit] + 0.003 * n[lit], key[None], query="OCCLUDED") == -1
        )
    diffuse = sun[:, None] * np.array([1, 0.46, 0.16], "f") * (90000 / 38400)
    diffuse += (
        np.maximum(dot(n, fill), 0)[:, None]
        * np.array([0.55, 0.62, 0.78], "f")
        * (400 / 38400)
    )
    for light in lights:
        rel = light[:3] - p
        distance = lengths(rel)
        ndotl = dot(n, rel)
        cosine = dot(rel, -light[4:7])
        mask = (distance < light[3]) & (ndotl > 0) & (cosine > light[7] * distance)
        if not mask.any():
            continue
        d = np.maximum(distance[mask], 1e-5)
        rim = np.maximum(0.0001, (1 - cosine[mask] / d) / (1 - light[7]))
        attenuation = (1 - (d / light[3]) ** 4) ** 2 * (1 - rim ** light[11])
        diffuse[mask] += (4 * attenuation * ndotl[mask] / d**3)[:, None] * light[8:11]
    ambient = np.array([0.62, 0.66, 0.74], "f") * (9000 / 68248)
    return (diffuse / np.pi + ambient) * EXPOSURE


def bake(tri, lights):
    scene = EmbreeScene()
    _mesh = TriangleMesh(scene, np.ascontiguousarray(tri))
    abc, normals, fraction, origin, size, uv = charts(tri)
    height = int(np.max(origin[:, 1] + size[:, 1]))
    uv[:, :, 1] *= SIZE / height
    atlas = np.zeros((height, SIZE, 4), "<f2")
    ends = np.cumsum(size[:, 0] * size[:, 1])
    for start in range(0, ends[-1], 250_000):
        pixels = np.arange(start, min(start + 250_000, ends[-1]))
        i = np.searchsorted(ends, pixels, side="right")
        w, h = size[i].T
        y, x = np.divmod(pixels - ends[i] + w * h, w)
        c = np.where(h == 1, 1 / 3, y / np.maximum(1, h - 1))
        b = np.where(
            w == 1,
            (1 - c) / 2,
            np.clip(x / np.maximum(1, w - 1) - fraction[i] * c, 0, 1 - c),
        )
        # Bias samples off shared edges to prevent self-intersections.
        weights = np.column_stack((1 - b - c, b, c)).astype("f")
        p = np.einsum("ij,ijk->ik", weights * 0.9997 + 0.0001, abc[i])
        rgb = shade(scene, p, normals[i], lights)
        atlas[origin[i, 1] + y, origin[i, 0] + x, :3] = rgb
    if not np.isfinite(atlas).all():
        raise ValueError("invalid light values")
    return atlas, uv


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--views-only",
        action="store_true",
        help="Write camera.json (views + traversal routes) without baking geometry.",
    )
    parser.add_argument("--existing", type=Path, help="Existing camera.json whose top-level fields to preserve.")
    parser.add_argument("--navgraph", type=Path, help="Override navgraph.json path.")
    parser.add_argument("--routes", type=Path, help="Override camera_routes.json path.")
    parser.add_argument("paths", nargs="+", type=Path)
    args = parser.parse_args(argv)
    if args.views_only:
        if len(args.paths) != 2:
            parser.error("--views-only expects <world.tscn> <output-directory>")
        scene_path, out_dir = args.paths
        write_camera(
            scene_path,
            out_dir,
            existing_camera=args.existing,
            navgraph=args.navgraph,
            routes_file=args.routes,
        )
        return
    if len(args.paths) != 3:
        parser.error("expected <mesh> <scene> <out>")
    mesh_path, scene_path, out_dir = args.paths
    if np is None or TriangleMesh is None or EmbreeScene is None:
        raise RuntimeError("baking requires numpy and embreex (run with uv run tools/bake_landscape.py)")
    camera = read_scene(scene_path, navgraph=args.navgraph, routes_file=args.routes)
    lights = np.asarray(camera.pop("lights"), "f")
    if lights.shape != (28, 12) or not np.isfinite(lights).all():
        raise ValueError("expected 28 authored lights")
    parts = list(read_parts(mesh_path))
    atlas, uv = bake(np.concatenate([v[:, :, :3] for _, v in parts]), lights)
    if out_dir.resolve() == mesh_path.resolve().parent:
        raise ValueError("use a separate output directory")
    out_dir.mkdir(parents=True, exist_ok=True)
    with (out_dir / f"{out_dir.name}.mesh").open("wb") as out:
        out.write(struct.pack("<4sIIIff", b"GFT1", len(parts), SIZE, len(atlas), 1, 1))
        atlas.tofile(out)
        offset = 0
        for tex, tri in parts:
            n = len(tri)
            vertices = np.concatenate((tri, uv[offset : offset + n]), axis=2)
            out.write(struct.pack("<I", len(tex)))
            out.write(tex)
            out.write(struct.pack("<IfII", 0, 0, 3 * n, 3 * n))
            vertices.astype("<f4").tofile(out)
            np.arange(3 * n, dtype="<u4").tofile(out)
            offset += n
    source = args.existing if args.existing is not None else out_dir / "camera.json"
    existing = json.loads(source.read_text()) if source.is_file() else None
    defaults = {k: camera[k] for k in ("eye", "target", "fov_y", "near", "far")}
    document = world_routes.merge_camera_document(
        existing, defaults, camera["views"], camera.get("routes")
    )
    document["baked_lighting"] = True
    (out_dir / "camera.json").write_text(json.dumps(document, indent=2) + "\n")
    snow = scene_path.parent / "generated" / "snow-sprites.bin"
    if snow.is_file():
        shutil.copyfile(snow, out_dir / snow.name)
    shutil.copyfile(mesh_path.with_name("LICENSE.txt"), out_dir / "LICENSE.txt")
    from world_lua import write_world_lua

    write_world_lua(out_dir, out_dir.name)


if __name__ == "__main__":
    main()
