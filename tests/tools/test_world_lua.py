"""Synthetic tests for tools/world_lua.py and its use by tools/export_bistro.py.

No user files, Blender or NumPy: the mesh export is replaced by a stub, and the
generated Lua runs under luajit/lua when one is installed. The expected camera
motion uses eye + (eye - target) * 0.12 * t^2,
t = 1 - flight.

python3 tests/tools/test_world_lua.py
"""
import importlib.util
import json
import math
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"


def load(name):
    spec = importlib.util.spec_from_file_location(name, TOOLS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


world_lua = load("world_lua")
LUA = shutil.which("luajit") or shutil.which("lua")
PRELUDE = (ROOT / "crates/world-script/src/world.lua").read_text()
SHARED_NAMES = re.compile(r"\b(Vec3|WorldFrame|WorldScene|CameraPose)\b")

POSE = {"eye": [1.5, 2.0, -3.25], "target": [4.0, 1.0, 6.0], "fov_y": 0.9, "near": 0.1, "far": 300.0}

# Same harness contract as the GPUI world runtime: a global update(frame, scene)
# that loads assets and sets the camera.
CONFIGURE = 'local camera = world.configure(world.read_json("camera.json"))'
HARNESS = """
local calls = {}
local reads, configurations = 0, 0
local camera = {
  eye = {tonumber(arg[2]), tonumber(arg[3]), tonumber(arg[4])},
  target = {tonumber(arg[5]), tonumber(arg[6]), tonumber(arg[7])},
  fov_y = tonumber(arg[8]),
  views = {}, routes = {},
}
world = {
  read_json = function(path)
    assert(path == "camera.json")
    reads = reads + 1
    return camera
  end,
  configure = function(value)
    assert(value == camera)
    configurations = configurations + 1
    return value
  end,
}
local scene = {
  load = function(self, kind, asset) calls[#calls + 1] = {kind, asset} end,
  camera = function(self, pose)
    io.write(string.format("camera %.17g %.17g %.17g %.17g %.17g %.17g %.17g\\n",
      pose.eye[1], pose.eye[2], pose.eye[3], pose.target[1], pose.target[2], pose.target[3], pose.fov_y))
  end,
}
dofile(arg[1])
assert(reads == 1 and configurations == 1)
for _, flight in ipairs({1, 0, 0.5}) do update({flight = flight}, scene) end
assert(reads == 1 and configurations == 1)
for _, c in ipairs(calls) do io.write("load " .. c[1] .. "|" .. c[2] .. "\\n") end
"""

SCENE = """[gd_scene load_steps=3 format=3]

[ext_resource type="Script" path="res://worlds/bistro/BistroBaked.gd" id="1"]
[ext_resource type="Script" path="res://scenes/TerminalSurface3D.gd" id="3"]

[node name="Bistro" type="Node3D"]
script = ExtResource("1")

[node name="Surfaces" type="Node3D" parent="."]

[node name="Destination0" type="MeshInstance3D" parent="Surfaces"]
script = ExtResource("3")
visit_order = 0
transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1.5, -3)

[node name="ViewPose" type="Camera3D" parent="Surfaces/Destination0"]
position = Vector3(0, 0, 2.5)
keep_aspect = 0
fov = 65
"""


def write_camera(folder, camera):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "camera.json").write_text(json.dumps(camera))


def run_lua(path):
    """[(eye, target, fov_y) per flight 1, 0, 0.5], [(kind, asset), ...]."""
    with tempfile.TemporaryDirectory() as tmp:
        harness = Path(tmp) / "harness.lua"
        harness.write_text(HARNESS)
        camera = json.loads(path.with_name("camera.json").read_text())
        pose = [*camera["eye"], *camera["target"], camera["fov_y"]]
        out = subprocess.run([LUA, str(harness), str(path), *map(str, pose)], capture_output=True, text=True, check=True).stdout
    cameras, loads = [], []
    for line in out.splitlines():
        kind, rest = line.split(" ", 1)
        if kind == "camera":
            v = [float(x) for x in rest.split()]
            cameras.append((v[0:3], v[3:6], v[6]))
        else:
            loads.append(tuple(rest.split("|", 1)))
    return cameras, loads


def expected_eye(pose, flight):
    t = 1 - flight
    return [e + (e - g) * 0.12 * t * t for e, g in zip(pose["eye"], pose["target"])]


class WorldLuaTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)

    def test_configures_the_complete_camera_once_before_update(self):
        write_camera(self.tmp, {**POSE, "views": [{"eye": [9, 9, 9], "target": [0, 0, 0], "fov_x": 1, "near": 1, "far": 2}]})
        world_lua.write_world_lua(self.tmp, "demo")
        source = (self.tmp / "init.lua").read_text()
        self.assertEqual(source.count(CONFIGURE), 1)
        self.assertLess(source.index(CONFIGURE), source.index("function update(frame, scene)"))
        self.assertIn('scene:load("landscape", "demo.mesh")', source)
        self.assertIn("fov_y = camera.fov_y", source)
        self.assertNotIn("1.5, 2.0, -3.25", source)
        self.assertNotIn("9, 9, 9", source)

    def test_changing_camera_data_leaves_generated_lua_identical(self):
        write_camera(self.tmp, POSE)
        world_lua.write_world_lua(self.tmp, "demo")
        source = (self.tmp / "init.lua").read_text()
        write_camera(self.tmp, {**POSE, "eye": [2, 3, 5], "target": [0, 0, 0], "fov_y": 1.2})
        world_lua.write_world_lua(self.tmp, "demo")
        self.assertEqual((self.tmp / "init.lua").read_text(), source)

    def test_non_finite_or_missing_pose_is_rejected_without_writing(self):
        (self.tmp / "camera.json").write_text('{"eye": [NaN, 0, 0], "target": [0, 0, 1], "fov_y": 1}')
        with self.assertRaises(ValueError):
            world_lua.write_world_lua(self.tmp, "demo")
        write_camera(self.tmp, {"eye": [0, 0, 0], "target": [0, 0, 1]})
        with self.assertRaises(KeyError):
            world_lua.write_world_lua(self.tmp, "demo")
        self.assertFalse((self.tmp / "init.lua").exists())
        with self.assertRaises(FileNotFoundError):
            world_lua.write_world_lua(self.tmp / "missing", "demo")

    def annotations(self):
        """Each LuaLS annotation and the line it annotates."""
        lines = (self.tmp / "init.lua").read_text().splitlines()
        pairs, pending = [], []
        for line in lines:
            if line.strip().startswith("---@"):
                pending.append(line.strip())
            elif pending:
                pairs.extend((note, line.strip()) for note in pending)
                pending = []
        self.assertEqual(pending, [], "an annotation ends the file")
        return pairs

    def test_types_are_inline_and_match_the_world_prelude(self):
        write_camera(self.tmp, POSE)
        world_lua.write_world_lua(self.tmp, "demo")
        source = (self.tmp / "init.lua").read_text()
        # No named type the exported folder cannot resolve, and none defined.
        self.assertIsNone(SHARED_NAMES.search(source), source)
        self.assertNotIn("---@class", source)
        self.assertNotIn("---@alias", source)
        vec3 = "[number, number, number]"
        pose = f"{{eye: {vec3}, target: {vec3}, fov_y: number}}"
        scene = f"{{load: fun(self: table, id: string, asset: string), camera: fun(self: table, pose: {pose})}}"
        self.assertEqual(self.annotations(), [
            (f"---@type {pose}", CONFIGURE),
            ("---@param frame {flight: number} flight runs from 0 to 1", "function update(frame, scene)"),
            (f"---@param scene {scene}", "function update(frame, scene)"),
            (f"---@type {vec3}", "local position = {0, 0, 0}"),
        ])
        # The inline types restate the shared prelude's.
        self.assertIn(f"---@alias Vec3 {vec3}", PRELUDE)
        camera_pose = PRELUDE.split("---@class CameraPose", 1)[1].split("\n\n", 1)[0]
        for field in ("---@field eye Vec3", "---@field target Vec3", "---@field fov_y? number"):
            self.assertIn(field, camera_pose)
        self.assertIn("---@field flight number", PRELUDE)
        self.assertRegex(PRELUDE, r"---@param id string\n---@param asset string\n---@return WorldScene\nfunction Scene:load\(id, asset\)")
        self.assertRegex(PRELUDE, r"---@param pose CameraPose\n---@return WorldScene\nfunction Scene:camera\(pose\)")

    def test_shared_types_are_used_only_when_the_folder_defines_them_all(self):
        write_camera(self.tmp, POSE)
        outside = self.tmp.parent / f"{self.tmp.name}-types.lua"
        outside.write_text(PRELUDE)
        self.addCleanup(outside.unlink)
        world_lua.write_world_lua(self.tmp, "demo")
        self.assertIsNone(SHARED_NAMES.search((self.tmp / "init.lua").read_text()))

        # A partial set, or names only in a previous init.lua, stays inline.
        (self.tmp / "types.lua").write_text("---@meta\n---@alias Vec3 [number, number, number]\n---@class WorldFrame\n")
        (self.tmp / "init.lua").write_text("---@class WorldScene\n")
        world_lua.write_world_lua(self.tmp, "demo")
        self.assertIsNone(SHARED_NAMES.search((self.tmp / "init.lua").read_text()))

        (self.tmp / "types.lua").write_text("---@meta\n" + PRELUDE)
        world_lua.write_world_lua(self.tmp, "demo")
        source = (self.tmp / "init.lua").read_text()
        self.assertEqual(self.annotations(), [
            ("---@type {eye: Vec3, target: Vec3, fov_y: number}", CONFIGURE),
            ("---@param frame WorldFrame flight runs from 0 to 1", "function update(frame, scene)"),
            ("---@param scene WorldScene", "function update(frame, scene)"),
            ("---@type Vec3", "local position = {0, 0, 0}"),
        ])
        self.assertNotIn("[number, number, number]", source)

    @unittest.skipUnless(LUA, "needs luajit or lua")
    def test_generated_lua_runs_and_flies_in_to_the_authored_pose(self):
        pose = {"eye": [1e-05, -2.5, 1e20], "target": [-0.0, 3, 7.125], "fov_y": 1.0472}
        write_camera(self.tmp, POSE)
        world_lua.write_world_lua(self.tmp, 'we"ird')
        # Edit the camera after export. Loading the same script picks up the new pose.
        write_camera(self.tmp, pose)
        cameras, loads = run_lua(self.tmp / "init.lua")
        self.assertEqual(loads, [("landscape", 'we"ird.mesh')] * 3)
        for (eye, target, fov_y), flight in zip(cameras, (1, 0, 0.5)):
            with self.subTest(flight=flight):
                for a, b in zip(eye, expected_eye(pose, flight)):
                    self.assertTrue(math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-12), (a, b))
                self.assertEqual(target, [0.0, 3.0, 7.125])
                self.assertEqual(fov_y, 1.0472)
        self.assertEqual(cameras[0][0], pose["eye"])  # flight 1 lands exactly


class ExporterIntegrationTests(unittest.TestCase):
    """export_bistro.main writes camera.json, the mesh, then init.lua."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.addCleanup(setattr, sys, "path", list(sys.path))
        self.export = load("export_bistro")
        self.world = self.tmp / "world.tscn"
        self.world.write_text(SCENE)
        self.preview = self.tmp / "bistro-world/generated/preview"
        self.preview.mkdir(parents=True)

    def fake_mesh(self, src, out):
        self.assertEqual(Path(src), self.preview)
        self.assertTrue((Path(out) / "camera.json").is_file())  # camera first
        self.assertFalse((Path(out) / "init.lua").exists())  # init.lua last
        (Path(out) / "bistro.mesh").write_bytes(b"GFT1")

    def run_export(self, out, mesh=None):
        with mock.patch.object(self.export, "export_mesh", side_effect=mesh or self.fake_mesh):
            self.export.main([str(self.preview), str(out), "--world", str(self.world)])

    def assert_world_lua_matches_camera(self, out):
        camera = json.loads((out / "camera.json").read_text())
        source = (out / "init.lua").read_text()
        self.assertIn(CONFIGURE, source)
        self.assertIn("local eye, target = camera.eye, camera.target", source)
        self.assertIn("fov_y = camera.fov_y", source)
        self.assertIn('scene:load("landscape", "bistro.mesh")', source)
        return camera

    def test_full_export_writes_the_installer_bundle_without_blender(self):
        out = self.tmp / "out"
        self.run_export(out)
        self.assertFalse((out / "world.lua").exists())
        # graffitty_world_installer::Entry::required_files for bistro.
        for name in ("init.lua", "bistro.mesh", "camera.json"):
            self.assertTrue((out / name).is_file(), name)
        camera = self.assert_world_lua_matches_camera(out)
        self.assertEqual({k: camera[k] for k in self.export.POSE_KEYS}, self.export.BISTRO_POSE)
        self.assertEqual(len(camera["views"]), 1)
        self.assertNotIn("bpy", sys.modules)

    def test_existing_top_level_pose_flows_into_world_lua(self):
        out = self.tmp / "out"
        write_camera(out, POSE)
        self.run_export(out)
        camera = self.assert_world_lua_matches_camera(out)
        self.assertEqual({k: camera[k] for k in self.export.POSE_KEYS}, POSE)

    @unittest.skipUnless(LUA, "needs luajit or lua")
    def test_exported_world_lua_runs_with_the_exported_pose(self):
        out = self.tmp / "out"
        self.run_export(out)
        camera = json.loads((out / "camera.json").read_text())
        cameras, loads = run_lua(out / "init.lua")
        self.assertEqual(loads[0], ("landscape", "bistro.mesh"))
        eye, target, fov_y = cameras[0]
        for a, b in zip(eye + target + [fov_y], camera["eye"] + camera["target"] + [camera["fov_y"]]):
            self.assertAlmostEqual(a, b, places=12)

    def test_failed_mesh_export_publishes_no_world_lua(self):
        out = self.tmp / "out"

        def broken(src, out):
            raise RuntimeError("mesh export failed")

        with self.assertRaises(RuntimeError):
            self.run_export(out, broken)
        self.assertFalse((out / "init.lua").exists())

    def test_views_only_leaves_world_lua_alone(self):
        out = self.tmp / "out"
        write_camera(out, POSE)
        (out / "init.lua").write_text("-- existing\n")
        self.export.main(["--views-only", str(self.world), str(out)])
        self.assertEqual((out / "init.lua").read_text(), "-- existing\n")


if __name__ == "__main__":
    unittest.main()
