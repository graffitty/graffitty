import importlib.util
import json
import math
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("export_bistro", ROOT / "tools/export_bistro.py")
export = importlib.util.module_from_spec(spec)
# The camera export must import without Blender (bpy) or NumPy.
spec.loader.exec_module(export)

BISTRO_WORLD = ROOT.parent / "bistro-world/world.tscn"

HEADER = """[gd_scene load_steps=3 format=3]

[ext_resource type="Script" path="res://worlds/demo/Demo.gd" id="1"]
[ext_resource type="Script" path="res://scenes/TerminalSurface3D.gd" id="3"]

[node name="Demo" type="Node3D"]
script = ExtResource("1")
{root}
[node name="Surfaces" type="Node3D" parent="."]
"""


def destination(index, order, transform, pose="position = Vector3(0, 0, 2.5)\nkeep_aspect = 0\nfov = 65",
                surface_id=None):
    return f"""
[node name="Destination{index}" type="MeshInstance3D" parent="Surfaces"]
script = ExtResource("3")
surface_id = "{surface_id or f'd{index}'}"
visit_order = {order}
transform = {transform}

[node name="ViewPose" type="Camera3D" parent="Surfaces/Destination{index}"]
{pose}
near = 0.05
far = 20000.0
"""


# Rotated 90 degrees about +Y: screen normal (basis.z column) is +X.
TURNED = "Transform3D(0, 0, 1, 0, 1, 0, -1, 0, 0, 10, 2, 5)"
FACING = "Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1.5, -3)"


def scene(*destinations, root=""):
    return HEADER.format(root=root) + "".join(destinations)


def close(test, actual, expected):
    for a, e in zip(actual, expected):
        test.assertAlmostEqual(a, e, places=5)


class BistroMaterialTests(unittest.TestCase):
    def test_matching_materials_share_images_and_rebase_indices(self):
        first = (b"wall", b"lamp", 1.0, range(4), range(6))
        other = (b"wall", b"lamp", 2.0, range(3), range(3))
        dark = (b"wall", b"", 0.0, range(3), range(3))
        duplicate = (bytes(bytearray(b"wall")), b"lamp", 1.0, range(3), range(3))
        batches = export.material_batches([first, other, dark, duplicate])
        self.assertEqual([b[:3] for b in batches], [first[:3], other[:3], dark[:3]])
        self.assertEqual([base for base, _, _ in batches[0][3]], [0, 4])

    def test_material_batches_obey_both_reader_limits(self):
        for nv, ni in [(export.MAX_VERTS, 3), (3, export.MAX_INDICES)]:
            large = (b"wall", b"", 0.0, range(nv), range(ni))
            small = (b"wall", b"", 0.0, range(3), range(3))
            batches = export.material_batches([large, small])
            self.assertEqual([chunks[0][0] for *_, chunks in batches], [0, 0])


class BistroViewsTests(unittest.TestCase):
    def test_views_follow_visit_order_and_godot_front_facing_pose(self):
        views = export.destination_views(scene(destination(0, 1, TURNED), destination(1, 0, FACING)))
        self.assertEqual(len(views), 2)
        # visit_order 0 first: facing screen at (0, 1.5, -3), eye 2.5 along +Z.
        close(self, views[0]["eye"], (0, 1.5, -0.5))
        close(self, views[0]["target"], (0, 1.5, -3))
        # Row-major Transform3D: basis.z column is (1, 0, 0) for TURNED.
        close(self, views[1]["eye"], (12.5, 2, 5))
        close(self, views[1]["target"], (10, 2, 5))
        for view in views:
            self.assertEqual(set(view), {"eye", "target", "fov_x", "near", "far"})
            self.assertAlmostEqual(view["fov_x"], math.radians(65), places=6)
            self.assertEqual((view["near"], view["far"]), (0.05, 20000.0))

    def test_front_facing_moves_an_off_axis_pose_onto_the_normal_at_its_depth(self):
        pose = "position = Vector3(1.2, 0.3, 4)\nkeep_aspect = 0\nfov = 50"
        view = export.destination_views(scene(destination(0, 0, FACING, pose)))[0]
        close(self, view["eye"], (0, 1.5, 1))  # depth 4 along +Z, lateral offset dropped
        close(self, view["target"], (0, 1.5, -3))
        self.assertAlmostEqual(view["fov_x"], math.radians(50), places=6)

    def test_authored_pose_is_kept_when_front_facing_views_is_off(self):
        pose = "transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 4)\nkeep_aspect = 0\nfov = 50"
        view = export.destination_views(
            scene(destination(0, 0, FACING, pose), root="front_facing_views = false\n"))[0]
        close(self, view["eye"], (1, 1.5, 1))
        close(self, view["target"], (1, 1.5, -3))  # forward -Z to the screen depth

    def test_unexpressible_views_are_rejected(self):
        cases = {
            "keep_aspect": "position = Vector3(0, 0, 2)\nkeep_aspect = 1\nfov = 65",
            "default keep_aspect": "position = Vector3(0, 0, 2)\nfov = 65",
            "rotation": "position = Vector3(0, 0, 2)\nrotation = Vector3(0, 1, 0)\nkeep_aspect = 0",
        }
        for name, pose in cases.items():
            with self.subTest(name), self.assertRaises(ValueError):
                export.destination_views(scene(destination(0, 0, FACING, pose)))
        rolled = "Transform3D(0.9, -0.43589, 0, 0.43589, 0.9, 0, 0, 0, 1, 0, 0, 0)"
        with self.assertRaisesRegex(ValueError, "roll"):
            export.destination_views(scene(destination(0, 0, rolled)))
        no_pose = scene(destination(0, 0, FACING)).split('[node name="ViewPose"')[0]
        with self.assertRaisesRegex(ValueError, "no ViewPose"):
            export.destination_views(no_pose)

    def test_camera_json_keeps_the_existing_top_level_pose_and_replaces_views(self):
        world_text = scene(destination(0, 0, FACING), destination(1, 1, TURNED))
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "world.tscn").write_text(world_text)
            out = tmp / "out"
            out.mkdir()
            top = {"eye": [1.0, 2.0, 3.0], "target": [4.0, 2.0, 3.0], "fov_y": 0.9, "near": 0.2, "far": 50.0}
            (out / "camera.json").write_text(json.dumps({**top, "views": [{"stale": True}]}))
            export.write_camera(tmp / "world.tscn", out)
            document = json.loads((out / "camera.json").read_text())
            self.assertEqual({k: document[k] for k in top}, top)
            self.assertEqual(len(document["views"]), 2)
            self.assertNotIn("stale", document["views"][0])
            # Without a file the preview pose is used.
            fresh = tmp / "fresh"
            export.write_camera(tmp / "world.tscn", fresh)
            document = json.loads((fresh / "camera.json").read_text())
            self.assertEqual({k: document[k] for k in export.POSE_KEYS}, export.BISTRO_POSE)

    def test_top_level_pose_must_satisfy_the_gpui_camera_check(self):
        view = export.destination_views(scene(destination(0, 0, FACING)))
        for bad in ({"fov_y": 3.0}, {"near": 0.0}, {"far": 0.01}, {"target": [-14.12, 2.62, -7.16]}):
            with self.subTest(bad), self.assertRaises(ValueError):
                export.camera_document({**export.BISTRO_POSE, **bad}, view)
        with self.assertRaises(ValueError):
            export.camera_document(None, [])

    @unittest.skipUnless(BISTRO_WORLD.is_file(), "needs ../bistro-world checkout")
    def test_bistro_world_matches_godot_front_facing_views(self):
        # Godot 4.7 headless on the v0.0.2 bistro.pck: host front_facing_view applied
        # to each ViewPose, visit order. Eye = camera origin, target = screen centre.
        godot = [
            ((-15.0, 2.4, -8.0), (-12.7639, 2.4, -6.882)),
            ((-14.0, 2.4, 5.0), (-11.8709, 2.4, 3.6898)),
            ((8.1424, 2.774, -6.5938), (8.072, 2.774, -4.6238)),
            ((10.8802, 2.774, -2.2133), (11.9605, 2.774, -2.3933)),
            ((8.6899, 3.1025, 1.0721), (7.2961, 3.1025, -0.3217)),
            ((-8.0, 2.2, 3.0), (-9.5617, 2.174, 1.0479)),
            ((27.0, 2.3, 24.0), (24.9815, 2.3, 22.525)),
            ((56.0, 2.4, 34.0), (58.1548, 2.4, 35.2675)),
            ((25.0, 2.2, -64.0), (24.0246, 2.2, -61.6981)),
        ]
        views = export.destination_views(BISTRO_WORLD.read_text())
        self.assertEqual(len(views), len(godot))
        for view, (eye, target) in zip(views, godot):
            for actual, expected in zip(view["eye"] + view["target"], eye + target):
                self.assertAlmostEqual(actual, expected, delta=1e-4)

    def test_fov_x_is_godots_keep_width_horizontal_fov(self):
        # Camera3D.get_camera_projection() for fov 65, keep_aspect 0, measured in Godot:
        # vertical fov per viewport. GPUI's vertical_fov(fov_x, aspect) must reproduce it.
        view = export.destination_views(scene(destination(0, 0, FACING)))[0]
        measured = {(1920, 1080): 39.43049, (1024, 768): 51.07719, (1000, 1000): 65.0, (1080, 2340): 108.15558}
        for (w, h), fov_y in measured.items():
            vertical = math.degrees(2 * math.atan(math.tan(view["fov_x"] / 2) / (w / h)))
            self.assertAlmostEqual(vertical, fov_y, delta=1e-4, msg=f"{w}x{h}")

    def test_pitched_screen_is_exported_and_looks_along_the_inverse_normal(self):
        # Orientation: GPUI looks from eye to target with +Y up. A screen yawed 45
        # degrees and pitched 10 degrees about its own X axis needs no roll, so it
        # must export with the target straight down -normal.
        yaw, pitch = math.radians(45), math.radians(10)
        cy, sy, cp, sp = math.cos(yaw), math.sin(yaw), math.cos(pitch), math.sin(pitch)
        rows = ((cy, sy * sp, sy * cp), (0, cp, -sp), (-sy, cy * sp, cy * cp))  # Ry(yaw) * Rx(pitch)
        values = ", ".join(f"{v:.9f}" for row in rows for v in row)
        view = export.destination_views(scene(destination(0, 0, f"Transform3D({values}, 3, 2, 1)")))[0]
        normal = (rows[0][2], rows[1][2], rows[2][2])  # basis.z column
        direction = [t - e for t, e in zip(view["target"], view["eye"])]
        length = math.sqrt(sum(x * x for x in direction))
        self.assertAlmostEqual(length, 2.5, places=5)
        for d, n in zip(direction, normal):
            self.assertAlmostEqual(d / length, -n, places=5)
        self.assertLess(export._roll_degrees(direction, (rows[0][1], rows[1][1], rows[2][1])), 1e-6)

    def test_roll_beyond_tolerance_is_rejected_but_tiny_roll_is_not(self):
        for degrees, ok in ((0.005, True), (0.5, False)):
            r = math.radians(degrees)
            rows = ((math.cos(r), -math.sin(r), 0), (math.sin(r), math.cos(r), 0), (0, 0, 1))  # Rz(roll)
            values = ", ".join(f"{v:.12f}" for row in rows for v in row)
            text = scene(destination(0, 0, f"Transform3D({values}, 0, 0, 0)"))
            with self.subTest(degrees=degrees):
                if ok:
                    export.destination_views(text)
                else:
                    with self.assertRaisesRegex(ValueError, "roll"):
                        export.destination_views(text)

    @unittest.skipUnless(BISTRO_WORLD.is_file(), "needs ../bistro-world checkout")
    def test_bistro_world_exports_nine_authored_views(self):
        views = export.destination_views(BISTRO_WORLD.read_text())
        self.assertEqual(len(views), 9)
        # Destination0 (cafe-awning): screen origin, eye 2.5 m out along its normal.
        close(self, views[0]["eye"], (-15.0, 2.4, -8.0))
        close(self, views[0]["target"], (-12.763932, 2.4, -6.881966))
        close(self, views[8]["target"], (24.024627, 2.2, -61.698121))
        for view in views:
            self.assertAlmostEqual(view["fov_x"], math.radians(65), places=6)
            self.assertEqual((view["near"], view["far"]), (0.05, 20000.0))
            offset = [t - e for t, e in zip(view["target"], view["eye"])]
            self.assertTrue(0.1 <= math.sqrt(sum(x * x for x in offset)) <= 10)
        export.camera_document(None, views)

    def test_main_views_only_needs_no_blender(self):
        self.assertNotIn("bpy", sys.modules)
        with tempfile.TemporaryDirectory() as tmp:
            world = Path(tmp) / "world.tscn"
            world.write_text(scene(destination(0, 0, FACING)))
            export.main(["--views-only", str(world), str(Path(tmp) / "out")])
            self.assertEqual(len(json.loads((Path(tmp) / "out/camera.json").read_text())["views"]), 1)
        with self.assertRaises(SystemExit):
            export.main(["--views-only", "only-one-arg"])


if __name__ == "__main__":
    unittest.main()
