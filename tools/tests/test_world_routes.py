"""Unit tests for Godot surface traversal route export in tools/world_routes.py,
tools/export_bistro.py, and tools/bake_landscape.py.

Run: python3 -m unittest tools/tests/test_world_routes.py
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import bake_landscape  # noqa: E402
import export_bistro  # noqa: E402
import world_routes  # noqa: E402


def _bistro_scene(nav_prop: str = 'navigation_graph = "res://worlds/demo/assets/navgraph.json"') -> str:
    return f"""[gd_scene load_steps=2 format=3]

[ext_resource type="Script" path="res://scenes/TerminalSurface3D.gd" id="1"]

[node name="Demo" type="Node3D"]
asset_directory = "res://worlds/demo"
{nav_prop}

[node name="Surfaces" type="Node3D" parent="."]

[node name="SecondInFile" type="MeshInstance3D" parent="Surfaces"]
script = ExtResource("1")
surface_id = "second"
visit_order = 1
transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, 10, 2, 0)

[node name="ViewPose" type="Camera3D" parent="Surfaces/SecondInFile"]
position = Vector3(0, 0, 2)
keep_aspect = 0
fov = 65
near = 0.05
far = 1000.0

[node name="FirstInFile" type="MeshInstance3D" parent="Surfaces"]
script = ExtResource("1")
surface_id = "first"
visit_order = 0
transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 2, 0)

[node name="ViewPose" type="Camera3D" parent="Surfaces/FirstInFile"]
position = Vector3(0, 0, 2)
keep_aspect = 0
fov = 65
near = 0.05
far = 1000.0

[node name="Overlook" type="MeshInstance3D" parent="Surfaces"]
script = ExtResource("1")
surface_id = "overlook"
visit_order = 2
transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, 20, 5, 0)

[node name="ViewPose" type="Camera3D" parent="Surfaces/Overlook"]
position = Vector3(0, 0, 2)
keep_aspect = 0
fov = 65
near = 0.05
far = 1000.0
"""


def _landscape_scene(with_navgraph: bool = True) -> str:
    lines = [
        "[gd_scene load_steps=2 format=3]",
        '[ext_resource type="Script" path="res://scenes/TerminalSurface3D.gd" id="1"]',
        '[node name="Landscape" type="Node3D"]',
        "front_facing_views = false",
    ]
    if with_navgraph:
        lines.append('asset_directory = "res://worlds/scenery/world/assets"')
    lines.append('[node name="Surfaces" type="Node3D" parent="."]')
    for i in range(10):
        name = f"Scenic{i - 7}" if i >= 7 else f"Wall{i}"
        lines.append(f'[node name="{name}" type="MeshInstance3D" parent="Surfaces"]')
        lines.append('script = ExtResource("1")')
        if i >= 7:
            lines.append(f'surface_id = "overlook-{i}"')
        lines.append(f"visit_order = {i}")
        lines.append(f"transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, {i * 10.0}, 2.0, 0.0)")
        lines.append(f'[node name="ViewPose" type="Camera3D" parent="Surfaces/{name}"]')
        lines.append("position = Vector3(0, 0, 3.0)")
        lines.append("keep_aspect = 0")
        lines.append("fov = 70")
        lines.append("near = 0.05")
        lines.append("far = 4000.0")
    lines.append('[node name="Accents" type="Node3D" parent="."]')
    for i in range(28):
        lines.append(f'[node name="Accent{i:02d}" type="SpotLight3D" parent="Accents"]')
        lines.append(f"transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, {float(i)}, 5.0, 5.0)")
        lines.append("light_color = Color(1, 1, 1, 1)")
        lines.append("light_intensity_lumens = 1000.0")
        lines.append("spot_range = 30.0")
        lines.append("spot_angle = 45.0")
        lines.append("spot_angle_attenuation = 1.0")
    return "\n".join(lines) + "\n"


class WorldRoutesTests(unittest.TestCase):
    def test_authored_precedence_unidirectional_and_graph_fallback(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())

            # Views in visit_order: 0="first" (0,2,2), 1="second" (10,2,2), 2="overlook" (20,5,2).
            # "overlook" is omitted from walls so it resolves via nearest nav node (node 3).
            navgraph = {
                "walls": ["first", "second"],
                "nodes": [
                    [0.0, 2.0, 2.0],    # 0: first
                    [10.0, 2.0, 2.0],   # 1: second
                    [5.0, 4.0, 2.0],    # 2: waypoint between first & second
                    [20.0, 5.0, 2.0],   # 3: overlook (nearest node)
                    [15.0, 6.0, 2.0],   # 4: waypoint between second & overlook
                ],
                "edges": [
                    [0.0, 2.0, 5.4],
                    [2.0, 1.0, 5.4],
                    [1.0, 4.0, 6.4],
                    [4.0, 3.0, 5.1],
                ],
            }
            (assets / "navgraph.json").write_text(json.dumps(navgraph))

            # Unidirectional authored route 0 -> 1 includes duplicate endpoint and near-duplicate;
            # reverse 1 -> 0 must fall back to navgraph node 2.
            camera_routes = {
                "routes": [
                    {
                        "from": "first",
                        "to": "second",
                        "bidirectional": False,
                        "points": [
                            [0.0, 2.0, 2.0],      # start eye -> stripped
                            [3.0, 3.5, 2.0],
                            [3.0001, 3.5, 2.0],   # within 1e-3 of previous -> stripped
                            [7.0, 3.5, 2.0],
                            [10.0, 2.0, 2.0],     # end eye -> stripped
                        ],
                    },
                    # Invalid entries must be ignored like SpatialTerminalWorld._load_authored_routes.
                    {"from": "first", "to": "first", "points": [[1, 2, 3]]},
                    {"from": "missing", "to": "second", "points": [[1, 2, 3]]},
                    {"from": "second", "to": "first", "points": [[1, 2]]},
                ]
            }
            (assets / "camera_routes.json").write_text(json.dumps(camera_routes))

            surfaces = export_bistro.destination_surfaces(scene.read_text())
            routes = world_routes.extract_routes(scene, [(sid, v["eye"]) for sid, v in surfaces])
            by_pair = {(r["from"], r["to"]): r["points"] for r in routes}

            # Authored unidirectional 0 -> 1 keeps intermediate points only.
            self.assertEqual(by_pair[(0, 1)], [[3.0, 3.5, 2.0], [7.0, 3.5, 2.0]])
            # Reverse 1 -> 0 falls back to navgraph intermediate node 2.
            self.assertEqual(by_pair[(1, 0)], [[5.0, 4.0, 2.0]])
            # Graph fallback across non-wall overlook (view 2 -> node 3).
            self.assertEqual(by_pair[(1, 2)], [[15.0, 6.0, 2.0]])
            self.assertEqual(by_pair[(2, 1)], [[15.0, 6.0, 2.0]])
            self.assertEqual(by_pair[(0, 2)], [[5.0, 4.0, 2.0], [10.0, 2.0, 2.0], [15.0, 6.0, 2.0]])
            self.assertEqual(by_pair[(2, 0)], [[15.0, 6.0, 2.0], [10.0, 2.0, 2.0], [5.0, 4.0, 2.0]])

    def test_bidirectional_authored_and_direct_graph_pairs_omitted(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())

            # Direct edges 0-1 and 1-3 -> zero intermediate nodes -> omitted from routes.
            navgraph = {
                "walls": ["first", "second"],
                "nodes": [
                    [0.0, 2.0, 2.0],
                    [10.0, 2.0, 2.0],
                    [20.0, 5.0, 2.0],
                ],
                "edges": [[0, 1, 10.0], [1, 2, 10.5]],
            }
            (assets / "navgraph.json").write_text(json.dumps(navgraph))
            (assets / "camera_routes.json").write_text(
                json.dumps({
                    "routes": [{
                        "from": "first",
                        "to": "second",
                        "points": [[2.0, 3.0, 2.0], [8.0, 3.0, 2.0]],
                    }]
                })
            )

            surfaces = export_bistro.destination_surfaces(scene.read_text())
            routes = world_routes.extract_routes(scene, [(sid, v["eye"]) for sid, v in surfaces])
            by_pair = {(r["from"], r["to"]): r["points"] for r in routes}

            # Bidirectional by default.
            self.assertEqual(by_pair[(0, 1)], [[2.0, 3.0, 2.0], [8.0, 3.0, 2.0]])
            self.assertEqual(by_pair[(1, 0)], [[8.0, 3.0, 2.0], [2.0, 3.0, 2.0]])
            # Direct 1 <-> 2 omitted; multi-hop 0 <-> 2 goes through node 1.
            self.assertNotIn((1, 2), by_pair)
            self.assertNotIn((2, 1), by_pair)
            self.assertEqual(by_pair[(0, 2)], [[10.0, 2.0, 2.0]])
            self.assertEqual(by_pair[(2, 0)], [[10.0, 2.0, 2.0]])

    def test_equal_cost_tie_break_and_symmetric_reverse(self):
        # Diamond graph with equal-cost branches 0->1->3 and 0->2->3.
        adj = [
            [(1, 5.0), (2, 5.0)],
            [(0, 5.0), (3, 5.0)],
            [(0, 5.0), (3, 5.0)],
            [(1, 5.0), (2, 5.0)],
        ]
        self.assertEqual(world_routes.shortest_path(adj, 0, 3), [0, 1, 3])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())
            navgraph = {
                "walls": ["first", "second"],
                "nodes": [
                    [0.0, 2.0, 2.0],
                    [10.0, 2.0, 2.0],
                    [5.0, 5.0, 2.0],
                    [5.0, -1.0, 2.0],
                ],
                "edges": [[0, 2, 1.0], [2, 1, 1.0], [0, 3, 1.0], [3, 1, 1.0]],
            }
            (assets / "navgraph.json").write_text(json.dumps(navgraph))
            surfaces = export_bistro.destination_surfaces(scene.read_text())[:2]
            routes = world_routes.extract_routes(
                scene, [(sid, v["eye"]) for sid, v in surfaces], front_facing=False
            )
            by_pair = {(r["from"], r["to"]): r["points"] for r in routes}
            self.assertEqual(by_pair[(0, 1)], [[5.0, 5.0, 2.0]])
            self.assertEqual(by_pair[(1, 0)], list(reversed(by_pair[(0, 1)])))

    def test_export_bistro_preserves_existing_top_level_fields(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            out = root / "out"
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())
            (assets / "navgraph.json").write_text(
                json.dumps({
                    "walls": ["first", "second"],
                    "nodes": [[0, 2, 2], [10, 2, 2], [5, 5, 2], [20, 5, 2]],
                    "edges": [[0, 2, 5.8], [2, 1, 5.8], [1, 3, 10.5]],
                })
            )
            existing_path = root / "existing-camera.json"
            existing_doc = {
                "eye": [-1.0, 2.0, 3.0],
                "target": [4.0, 5.0, 6.0],
                "fov_y": 1.0,
                "near": 0.1,
                "far": 200.0,
                "custom_meta": "keep-me",
                "views": [],
            }
            existing_path.write_text(json.dumps(existing_doc))

            export_bistro.main([
                "--views-only",
                str(scene),
                str(out),
                "--existing",
                str(existing_path),
            ])
            written = json.loads((out / "camera.json").read_text())
            for k in ("eye", "target", "fov_y", "near", "far", "custom_meta"):
                self.assertEqual(written[k], existing_doc[k])
            self.assertEqual(len(written["views"]), 3)
            self.assertTrue(written["routes"])
            self.assertIn({"from": 0, "to": 1, "points": [[5.0, 5.0, 2.0]]}, written["routes"])
            # Live existing file untouched.
            self.assertEqual(json.loads(existing_path.read_text()), existing_doc)

    def test_bake_landscape_views_only_exports_graph_routes_and_preserves_top_level(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            world_dir = root / "world"
            assets = world_dir / "assets"
            assets.mkdir(parents=True)
            out = root / "out"
            scene = world_dir / "world.tscn"
            scene.write_text(_landscape_scene(with_navgraph=True))

            # Chain 0 - 1 - 2 - ... - 9 (overlook-7..9 resolved by nearest node).
            nodes = [[i * 10.0, 2.0, 3.0] for i in range(10)]
            edges = [[i, i + 1, 10.0] for i in range(9)]
            (assets / "navgraph.json").write_text(
                json.dumps({"walls": [f"Wall{i}" for i in range(7)], "nodes": nodes, "edges": edges})
            )
            (assets / "camera_routes.json").write_text(json.dumps({"routes": []}))

            existing_path = root / "existing-scenery.json"
            existing_doc = {
                "eye": [1.0, 2.0, 3.0],
                "target": [4.0, 5.0, 6.0],
                "fov_y": 0.9,
                "near": 0.05,
                "far": 4000.0,
                "custom_flag": True,
                "views": [],
            }
            existing_path.write_text(json.dumps(existing_doc))

            bake_landscape.main([
                "--views-only",
                str(scene),
                str(out),
                "--existing",
                str(existing_path),
            ])
            written = json.loads((out / "camera.json").read_text())
            for k in ("eye", "target", "fov_y", "near", "far", "custom_flag"):
                self.assertEqual(written[k], existing_doc[k])
            self.assertEqual(len(written["views"]), 10)
            self.assertNotIn("lights", written)
            by_pair = {(r["from"], r["to"]): r["points"] for r in written["routes"]}
            # Direct neighbor 0 -> 1 omitted; 0 -> 2 routes through node 1; 7 -> 9 routes through node 8.
            self.assertNotIn((0, 1), by_pair)
            self.assertEqual(by_pair[(0, 2)], [[10.0, 2.0, 3.0]])
            self.assertEqual(by_pair[(7, 9)], [[80.0, 2.0, 3.0]])
            self.assertEqual(by_pair[(9, 7)], [[80.0, 2.0, 3.0]])
            # Without navgraph, optional routes key is omitted.
            scene_no_nav = world_dir / "no_nav.tscn"
            scene_no_nav.write_text(_landscape_scene(with_navgraph=False))
            doc_no_nav = bake_landscape.write_camera(scene_no_nav, root / "out-no-nav")
            self.assertNotIn("routes", doc_no_nav)

    def test_validate_routes_rejects_malformed_entries(self):
        for bad in (
            [{"from": 0, "to": 0, "points": [[1.0, 2.0, 3.0]]}],
            [{"from": -1, "to": 1, "points": [[1.0, 2.0, 3.0]]}],
            [{"from": 0, "to": 2, "points": [[1.0, 2.0, 3.0]]}],
            [{"from": True, "to": 1, "points": [[1.0, 2.0, 3.0]]}],
            [{"from": 0, "to": False, "points": [[1.0, 2.0, 3.0]]}],
            [{"from": 0, "to": 1, "points": []}],
            [{"from": 0, "to": 1, "points": [[1.0, 2.0]]}],
            [{"from": 0, "to": 1, "points": [[True, 2.0, 3.0]]}],
            [{"from": 0, "to": 1, "points": [[1.0, float("nan"), 3.0]]}],
            [{"from": 0, "to": 1, "points": [[1.0, float("inf"), 3.0]]}],
            [{"from": 0, "to": 1, "points": [[1.0, 2.0, 3.0]], "extra": 1}],
            [
                {"from": 0, "to": 1, "points": [[1.0, 2.0, 3.0]]},
                {"from": 0, "to": 1, "points": [[4.0, 5.0, 6.0]]},
            ],
        ):
            with self.assertRaises(ValueError, msg=str(bad)):
                world_routes.validate_routes(bad, 2)

    def test_route_polyline_continuity_and_endpoint_deduplication(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())

            # Multi-hop navgraph chain plus authored route with endpoint/cluster duplicates.
            navgraph = {
                "walls": ["first", "second"],
                "nodes": [
                    [0.0, 2.0, 2.0],    # 0: first
                    [10.0, 2.0, 2.0],   # 1: second
                    [20.0, 5.0, 2.0],   # 2: overlook (nearest node)
                    [13.0, 3.5, 4.0],   # 3: hop 1
                    [17.0, 4.5, 4.0],   # 4: hop 2
                ],
                "edges": [
                    [0, 1, 10.0],
                    [1, 3, 4.0],
                    [3, 4, 4.2],
                    [4, 2, 3.7],
                ],
            }
            (assets / "navgraph.json").write_text(json.dumps(navgraph))
            (assets / "camera_routes.json").write_text(
                json.dumps({
                    "routes": [
                        {
                            "from": "first",
                            "to": "second",
                            "points": [
                                [0.0002, 2.0, 2.0],     # within 1e-3 of start eye -> stripped
                                [2.5, 3.0, 3.5],
                                [2.5004, 3.0, 3.5],     # near-duplicate of previous -> stripped
                                [5.0, 3.75, 4.0],
                                [7.5, 3.0, 3.5],
                                [9.9997, 2.0, 2.0],     # within 1e-3 of end eye -> stripped
                            ],
                        }
                    ]
                })
            )

            surfaces = export_bistro.destination_surfaces(scene.read_text())
            eyes = [tuple(v["eye"]) for _, v in surfaces]
            routes = world_routes.extract_routes(scene, [(sid, v["eye"]) for sid, v in surfaces])
            self.assertTrue(routes)

            # Every emitted route must form a continuous non-degenerate polyline from eye to eye.
            for route in routes:
                src, dst = route["from"], route["to"]
                pts = [tuple(p) for p in route["points"]]
                self.assertGreater(len(pts), 0)
                poly = [eyes[src], *pts, eyes[dst]]
                for a, b in zip(poly, poly[1:]):
                    seg = sum((x - y) ** 2 for x, y in zip(a, b)) ** 0.5
                    self.assertGreater(
                        seg,
                        world_routes.ENDPOINT_EPSILON,
                        f"degenerate segment in route {src}->{dst}: {a} -> {b} (len={seg})",
                    )

            # An authored route whose points only duplicate endpoints collapses to direct (omitted).
            (assets / "camera_routes.json").write_text(
                json.dumps({
                    "routes": [{
                        "from": "first",
                        "to": "second",
                        "points": [[0.0, 2.0, 2.0], [10.0, 2.0, 2.0]],
                    }]
                })
            )
            collapsed = world_routes.extract_routes(scene, [(sid, v["eye"]) for sid, v in surfaces])
            by_pair = {(r["from"], r["to"]): r["points"] for r in collapsed}
            self.assertNotIn((0, 1), by_pair)
            self.assertNotIn((1, 0), by_pair)

    def test_reverse_symmetry_multi_hop_and_explicit_reverse_override(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())

            # Equal-cost 3-hop branches between second (1) and overlook (2):
            # branch A: 1 -> 3 -> 4 -> 2 (cost 3.0)
            # branch B: 1 -> 5 -> 6 -> 2 (cost 3.0)
            # Reverse (2 -> 1) must mirror the cached forward path instead of switching branches.
            navgraph = {
                "walls": ["first", "second"],
                "nodes": [
                    [0.0, 2.0, 2.0],    # 0: first
                    [10.0, 2.0, 2.0],   # 1: second
                    [20.0, 5.0, 2.0],   # 2: overlook
                    [13.0, 6.0, 2.0],   # 3: branch A hop 1
                    [17.0, 7.0, 2.0],   # 4: branch A hop 2
                    [13.0, 0.0, 2.0],   # 5: branch B hop 1
                    [17.0, 1.0, 2.0],   # 6: branch B hop 2
                ],
                "edges": [
                    [0, 1, 10.0],
                    [1, 3, 1.0],
                    [3, 4, 1.0],
                    [4, 2, 1.0],
                    [1, 5, 1.0],
                    [5, 6, 1.0],
                    [6, 2, 1.0],
                ],
            }
            (assets / "navgraph.json").write_text(json.dumps(navgraph))

            # Bidirectional authored multi-point curve 0 <-> 1, plus explicit asymmetric reverse test.
            (assets / "camera_routes.json").write_text(
                json.dumps({
                    "routes": [
                        {
                            "from": "first",
                            "to": "second",
                            "bidirectional": True,
                            "points": [
                                [0.0, 2.0, 2.0],
                                [2.5, 4.0, 2.0],
                                [5.0, 5.0, 2.0],
                                [7.5, 4.0, 2.0],
                                [10.0, 2.0, 2.0],
                            ],
                        }
                    ]
                })
            )
            surfaces = export_bistro.destination_surfaces(scene.read_text())
            routes = world_routes.extract_routes(
                scene, [(sid, v["eye"]) for sid, v in surfaces], front_facing=False
            )
            by_pair = {(r["from"], r["to"]): r["points"] for r in routes}

            # Exact reverse mirror for bidirectional authored route and multi-hop equal-cost graph route.
            self.assertEqual(by_pair[(0, 1)], [[2.5, 4.0, 2.0], [5.0, 5.0, 2.0], [7.5, 4.0, 2.0]])
            self.assertEqual(by_pair[(1, 0)], list(reversed(by_pair[(0, 1)])))
            self.assertEqual(by_pair[(1, 2)], [[13.0, 6.0, 2.0], [17.0, 7.0, 2.0]])
            self.assertEqual(by_pair[(2, 1)], list(reversed(by_pair[(1, 2)])))
            self.assertEqual(by_pair[(0, 2)], [[10.0, 2.0, 2.0], [13.0, 6.0, 2.0], [17.0, 7.0, 2.0]])
            self.assertEqual(by_pair[(2, 0)], list(reversed(by_pair[(0, 2)])))

            # Explicit unidirectional reverse overrides only 1 -> 0 without clobbering 0 -> 1.
            (assets / "camera_routes.json").write_text(
                json.dumps({
                    "routes": [
                        {
                            "from": "first",
                            "to": "second",
                            "bidirectional": True,
                            "points": [[3.0, 5.0, 2.0], [7.0, 5.0, 2.0]],
                        },
                        {
                            "from": "second",
                            "to": "first",
                            "bidirectional": False,
                            "points": [[6.0, 1.0, 2.0], [4.0, 1.0, 2.0]],
                        },
                    ]
                })
            )
            overridden = world_routes.extract_routes(
                scene, [(sid, v["eye"]) for sid, v in surfaces], front_facing=False
            )
            by_pair_override = {(r["from"], r["to"]): r["points"] for r in overridden}
            self.assertEqual(by_pair_override[(0, 1)], [[3.0, 5.0, 2.0], [7.0, 5.0, 2.0]])
            self.assertEqual(by_pair_override[(1, 0)], [[6.0, 1.0, 2.0], [4.0, 1.0, 2.0]])

            # Unidirectional authored 0 -> 1 with direct navgraph edge 1-0 emits 0 -> 1 only.
            (assets / "camera_routes.json").write_text(
                json.dumps({
                    "routes": [{
                        "from": "first",
                        "to": "second",
                        "bidirectional": False,
                        "points": [[5.0, 5.0, 2.0]],
                    }]
                })
            )
            unidir = world_routes.extract_routes(
                scene, [(sid, v["eye"]) for sid, v in surfaces], front_facing=False
            )
            by_pair_unidir = {(r["from"], r["to"]): r["points"] for r in unidir}
            self.assertEqual(by_pair_unidir[(0, 1)], [[5.0, 5.0, 2.0]])
            self.assertNotIn((1, 0), by_pair_unidir)

    def test_front_facing_reweight_disconnected_graph_and_merge_document(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            scene = root / "world.tscn"
            scene.write_text(_bistro_scene())

            # Stored edge weights favor node 2 (cost 2+2=4) over node 3 (cost 8+8=16),
            # while actual geometry from front-facing surface eyes places node 3 much closer.
            # Node 4 is disconnected from 0..3.
            navgraph = {
                "walls": ["first", "second"],
                "nodes": [
                    [0.0, 2.0, 2.0],     # 0: first
                    [10.0, 2.0, 2.0],    # 1: second
                    [5.0, 20.0, 2.0],    # 2: far geometrically, cheap stale weight
                    [5.0, 2.5, 2.0],     # 3: close geometrically, expensive stale weight
                    [20.0, 5.0, 2.0],    # 4: overlook (disconnected)
                ],
                "edges": [
                    [0, 2, 2.0],
                    [2, 1, 2.0],
                    [0, 3, 8.0],
                    [3, 1, 8.0],
                ],
            }
            (assets / "navgraph.json").write_text(json.dumps(navgraph))
            surfaces = export_bistro.destination_surfaces(scene.read_text())
            items = [(sid, v["eye"]) for sid, v in surfaces]

            # front_facing=False keeps stored weights (node 2); disconnected overlook omitted.
            raw_routes = world_routes.extract_routes(scene, items, front_facing=False)
            raw_map = {(r["from"], r["to"]): r["points"] for r in raw_routes}
            self.assertEqual(raw_map[(0, 1)], [[5.0, 20.0, 2.0]])
            self.assertEqual(raw_map[(1, 0)], [[5.0, 20.0, 2.0]])
            self.assertNotIn((0, 2), raw_map)
            self.assertNotIn((2, 0), raw_map)

            # front_facing=True reweights edges from eye positions -> picks geometrically closer node 3.
            reweighted = world_routes.extract_routes(scene, items, front_facing=True)
            rew_map = {(r["from"], r["to"]): r["points"] for r in reweighted}
            self.assertEqual(rew_map[(0, 1)], [[5.0, 2.5, 2.0]])
            self.assertEqual(rew_map[(1, 0)], [[5.0, 2.5, 2.0]])

        # Surface ID deduplication matches TerminalWorld3D._load_world().
        self.assertEqual(
            world_routes.resolve_surface_ids([
                ('"dup"', "A", "Surfaces/A"),
                ('"dup"', "B", "Surfaces/B"),
                ('""', "Surfaces/B", "Surfaces/B"),
            ]),
            ["dup", "Surfaces/B", "Surfaces/B_new"],
        )

        # reweight_adjacency rejects size mismatch.
        with self.assertRaises(ValueError):
            world_routes.reweight_adjacency([[]], [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)])

        # merge_camera_document strips stale routes when new routes are absent/empty.
        merged_empty = world_routes.merge_camera_document(
            {"eye": [0, 0, 1], "routes": [{"from": 0, "to": 1, "points": [[1, 2, 3]]}]},
            {"eye": [9, 9, 9]},
            [{"eye": [0, 0, 1]}, {"eye": [1, 0, 1]}],
            routes=[],
        )
        self.assertEqual(merged_empty["eye"], [0, 0, 1])
        self.assertNotIn("routes", merged_empty)


if __name__ == "__main__":
    unittest.main()
