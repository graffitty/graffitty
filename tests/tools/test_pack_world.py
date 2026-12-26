# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Run with uv run tests/tools/test_pack_world.py."""

import hashlib
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "tools/pack_world.py"
MANIFEST = {"id": "harbor", "name": "Harbor", "version": "1.0.0", "engines": {"graffitty": "*"}}


def run(*args):
    return subprocess.run([sys.executable, str(SCRIPT), *map(str, args)], capture_output=True, text=True)


class PackWorldTests(unittest.TestCase):
    def setUp(self):
        self._dir = tempfile.TemporaryDirectory()
        self.root = Path(self._dir.name).resolve()
        self.world = self.root / "Harbor source"
        self.world.mkdir()
        self.write_manifest()
        (self.world / "init.lua").write_text("return {}\n")
        (self.world / "harbor.mesh").write_bytes(b"GFT1" + bytes(range(256)) * 8)
        (self.world / "lod").mkdir()
        (self.world / "lod" / "harbor-1.mesh").write_bytes(b"GFT1 detail")
        self.out = self.root / "out"

    def tearDown(self):
        self._dir.cleanup()

    def write_manifest(self, **changes):
        data = {**MANIFEST, **changes}
        (self.world / "world.json").write_text(json.dumps(data))

    def pack(self, *extra, ok=True):
        result = run(self.world, "--output", self.out, *extra)
        self.assertEqual(result.returncode == 0, ok, result.stderr + result.stdout)
        return result

    def external(self):
        return json.loads((self.out / "world.json").read_text())

    @unittest.skipIf(sys.version_info < (3, 14), "tar.zst needs Python 3.14")
    def test_tar_zst_manifest_and_hash(self):
        self.pack("--archive-name", "harbor.tar.zst")
        data = (self.out / "harbor.tar.zst").read_bytes()
        self.assertEqual(self.external()["dist"], {
            "url": "harbor.tar.zst", "size": len(data), "sha256": hashlib.sha256(data).hexdigest(),
        })
        with tarfile.open(self.out / "harbor.tar.zst", "r:zst") as archive:
            self.assertEqual(json.load(archive.extractfile("harbor-1.0.0/world.json")), MANIFEST)
            self.assertTrue(archive.getmember("harbor-1.0.0/harbor.mesh").isfile())

    def test_one_wrapper_zip_with_internal_and_host_metadata(self):
        (self.world / "thumbnail.jpg").write_bytes(b"\xff\xd8 jpeg")
        (self.world / ".DS_Store").write_bytes(b"finder")
        self.pack()
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), ["harbor.zip", "thumbnail.jpg", "world.json"])
        archive = self.out / "harbor.zip"
        with zipfile.ZipFile(archive) as zf:
            names = zf.namelist()
            self.assertEqual(names, [
                "harbor-1.0.0/", "harbor-1.0.0/harbor.mesh", "harbor-1.0.0/init.lua", "harbor-1.0.0/lod/",
                "harbor-1.0.0/lod/harbor-1.mesh", "harbor-1.0.0/thumbnail.jpg", "harbor-1.0.0/world.json",
            ])
            internal = json.loads(zf.read("harbor-1.0.0/world.json"))
            for info in zf.infolist():
                self.assertEqual(info.create_system, 3)
                self.assertEqual(info.flag_bits & 0x41, 0, info.filename)
                self.assertEqual(info.external_attr >> 16, 0o40755 if info.is_dir() else 0o100644)
            self.assertIsNone(zf.testzip())
        self.assertEqual(internal, {**MANIFEST, "thumbnail": "thumbnail.jpg"})
        external = self.external()
        self.assertEqual(external["thumbnail"], "thumbnail.jpg")
        self.assertEqual(external["dist"], {
            "url": "harbor.zip",
            "size": archive.stat().st_size,
            "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
        })
        self.assertEqual({k: v for k, v in external.items() if k not in ("dist", "thumbnail")}, MANIFEST)
        self.assertEqual((self.out / "thumbnail.jpg").read_bytes(), b"\xff\xd8 jpeg")
        # The same folder packs to the same bytes, and no staging is left.
        first = archive.read_bytes()
        self.pack()
        self.assertEqual(archive.read_bytes(), first)
        self.assertEqual(len(list(self.out.iterdir())), 3)

    def test_base_url_makes_absolute_references_and_custom_names(self):
        (self.world / "Cover Art.png").write_bytes(b"\x89PNG")
        self.write_manifest(id="bistro", name="Bistro", thumbnail="Cover Art.png", dist={"url": "stale.zip"})
        self.pack("--base-url", "https://example.com/worlds/bistro/", "--archive-name", "bistro-world.zip", ok=False)
        (self.world / "bistro.mesh").write_bytes(b"GFT1")
        self.pack("--base-url", "https://example.com/worlds/bistro/", "--archive-name", "bistro-world.zip")
        external = self.external()
        self.assertEqual(external["thumbnail"], "https://example.com/worlds/bistro/Cover%20Art.png")
        self.assertEqual(external["dist"]["url"], "https://example.com/worlds/bistro/bistro-world.zip")
        with zipfile.ZipFile(self.out / "bistro-world.zip") as zf:
            internal = json.loads(zf.read("bistro-1.0.0/world.json"))
        self.assertNotIn("dist", internal)
        self.assertEqual(internal["thumbnail"], "Cover Art.png")
        self.assertTrue((self.out / "Cover Art.png").is_file())

    def test_a_world_without_a_thumbnail_references_none(self):
        self.pack()
        self.assertNotIn("thumbnail", self.external())
        with zipfile.ZipFile(self.out / "harbor.zip") as zf:
            self.assertNotIn("thumbnail", json.loads(zf.read("harbor-1.0.0/world.json")))
        # A named thumbnail must exist.
        self.write_manifest(thumbnail="cover.webp")
        self.assertIn("cover.webp", self.pack(ok=False).stderr)

    def test_presets_ship_in_both_world_json_files(self):
        (self.world / "night.lua").write_text("return {}\n")
        presets = [
            {"id": "day", "name": "Day", "entry": "init.lua"},
            {"id": "night", "name": "Night ☾", "entry": "night.lua"},
        ]
        self.write_manifest(presets=presets)
        self.pack()
        self.assertEqual(self.external()["presets"], presets)
        with zipfile.ZipFile(self.out / "harbor.zip") as zf:
            self.assertEqual(json.loads(zf.read("harbor-1.0.0/world.json"))["presets"], presets)
            self.assertIn("harbor-1.0.0/night.lua", zf.namelist())

    def test_settings_ship_in_both_world_json_files(self):
        settings = {
            "lanterns": {"type": "boolean", "default": True},
            "fog.density": {"type": "number", "default": 0.3, "min": 0, "max": 1},
            "time": {"type": "string", "default": "day", "choices": ["day", "night"]},
        }
        self.write_manifest(settings=settings)
        self.pack()
        self.assertEqual(self.external()["settings"], settings)
        with zipfile.ZipFile(self.out / "harbor.zip") as zf:
            self.assertEqual(json.loads(zf.read("harbor-1.0.0/world.json"))["settings"], settings)

    def test_settings_are_checked(self):
        on = {"type": "boolean", "default": True}
        cases = [
            ([], "must be an object"),
            ({"Fog": on}, "dotted lowercase key"),
            ({"fog-density": on}, "dotted lowercase key"),
            ({"weather.kind": on}, "Graffitty reads itself"),
            ({"fog": on, "fog.density": on}, "also a table"),
            ({"a": {"type": "boolean"}}, "needs type and default"),
            ({"a": {**on, "label": "A"}}, "needs type and default"),
            ({"a": {"type": "color", "default": "red"}}, "type must be"),
            ({"a": {**on, "min": 0}}, "need a number or integer"),
            ({"a": {"type": "integer", "default": 1.0}}, "not a valid integer"),
            ({"a": {"type": "number", "default": True}}, "not a valid number"),
            ({"a": {"type": "number", "default": 2, "max": 1}}, "above max"),
            ({"a": {"type": "number", "default": 2, "min": 3, "max": 1}}, "min is above max"),
            ({"a": {"type": "string", "default": "x", "choices": ["y"]}}, "not one of the choices"),
        ]
        for settings, expected in cases:
            with self.subTest(expected=expected, settings=settings):
                self.write_manifest(settings=settings)
                self.assertIn(expected, self.pack(ok=False).stderr)

    def test_presets_are_checked(self):
        (self.world / "night.lua").write_text("return {}\n")
        night = {"id": "night", "name": "Night", "entry": "night.lua"}
        many = [{**night, "id": f"p{n}"} for n in range(33)]
        cases = [
            ([], "1 to 32"),
            ({"night": night}, "1 to 32"),
            (many, "1 to 32"),
            ([night, night], "repeats"),
            ([{**night, "id": "Night"}], "id must be"),
            ([{**night, "id": "-night"}], "id must be"),
            ([{**night, "name": " "}], "invalid name"),
            ([{**night, "extra": 1}], "exactly id, name and entry"),
            ([{"id": "night", "name": "Night"}], "exactly id, name and entry"),
            ([{**night, "entry": "Night.lua"}], "lowercase .lua"),
            ([{**night, "entry": "../night.lua"}], "lowercase .lua"),
            ([{**night, "entry": "lod/night.lua"}], "lowercase .lua"),
            ([{**night, "entry": "night.txt"}], "lowercase .lua"),
            ([{**night, "entry": ".night.lua"}], "lowercase .lua"),
            ([{**night, "entry": "dusk.lua"}], "needs dusk.lua"),
        ]
        for presets, expected in cases:
            with self.subTest(expected=expected, presets=presets):
                self.write_manifest(presets=presets)
                self.assertIn(expected, self.pack(ok=False).stderr)
                self.assertFalse(self.out.exists(), "nothing is written")
        # A preset list never replaces the root init.lua.
        self.write_manifest(presets=[night])
        (self.world / "init.lua").unlink()
        self.assertIn("init.lua", self.pack(ok=False).stderr)

    def test_archive_url_moves_only_the_zip_address(self):
        (self.world / "thumbnail.jpg").write_bytes(b"\xff\xd8")
        url = "https://downloads.example.com/harbor/v1.0.0/harbor.zip"
        self.pack("--archive-url", url)
        external = self.external()
        self.assertEqual(external["dist"]["url"], url)
        self.assertEqual(external["thumbnail"], "thumbnail.jpg")
        self.pack("--base-url", "https://example.com/harbor", "--archive-url", url)
        external = self.external()
        self.assertEqual(external["dist"]["url"], url)
        self.assertEqual(external["thumbnail"], "https://example.com/harbor/thumbnail.jpg")
        with zipfile.ZipFile(self.out / "harbor.zip") as zf:
            self.assertNotIn("dist", json.loads(zf.read("harbor-1.0.0/world.json")))
        for bad in ["http://example.com/harbor.zip", "https://example.com/", "https://example.com",
                    "https://user@example.com/harbor.zip", "https://example.com/harbor.zip#x", "harbor.zip",
                    "https://example.com/a b.zip"]:
            with self.subTest(bad=bad):
                self.assertIn("--archive-url", self.pack("--archive-url", bad, ok=False).stderr)

    def test_unsafe_folders_and_arguments_are_refused(self):
        def refused(expected, *extra):
            result = self.pack(*extra, ok=False)
            self.assertIn(expected, result.stderr)

        refused("https", "--base-url", "http://example.com/")
        refused("https", "--base-url", "https://user@example.com/")
        refused("archive-name", "--archive-name", "../evil.zip")
        refused("archive-name", "--archive-name", "world.json")
        result = run(self.world, "--output", self.world / "dist")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("outside the world folder", result.stderr)
        result = run(self.world, "--output", self.world)
        self.assertIn("outside the world folder", result.stderr)

        cases = [
            ("symlink", lambda: os.symlink("/etc/hosts", self.world / "hosts")),
            ("symlink", lambda: os.symlink(self.root, self.world / "loop")),
            ("unsafe name", lambda: (self.world / ".git").mkdir()),
            ("unsafe name", lambda: (self.world / "line\nbreak.txt").write_text("x")),
            ("unsafe name", lambda: (self.world / "a:b.txt").write_text("x")),
            ("unsafe name", lambda: (self.world / "CON.txt").write_text("x")),
            ("not a plain file", lambda: os.mkfifo(self.world / "pipe")),
            ("init.lua", lambda: (self.world / "init.lua").unlink()),
            ("harbor.mesh", lambda: (self.world / "harbor.mesh").unlink()),
            ("id must be", lambda: self.write_manifest(id="Harbor")),
            ("version", lambda: self.write_manifest(version="1.0")),
            ("engines", lambda: self.write_manifest(engines={})),
            ("thumbnail", lambda: self.write_manifest(thumbnail="../x.jpg")),
        ]
        for expected, damage in cases:
            with self.subTest(expected=expected):
                self.tearDown()
                self.setUp()
                damage()
                refused(expected)
                self.assertFalse(self.out.exists() and any(self.out.iterdir()), "nothing is written")


if __name__ == "__main__":
    unittest.main()
