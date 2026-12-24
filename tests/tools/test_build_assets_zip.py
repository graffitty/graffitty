# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Run with uv run tests/tools/test_build_assets_zip.py."""

import importlib.util
import hashlib
import json
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "tools/build_assets_zip.py"
spec = importlib.util.spec_from_file_location("build_assets_zip", SCRIPT)
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)


def md5(data):
    return hashlib.md5(data).hexdigest()


class BuildAssetsTests(unittest.TestCase):
    def setUp(self):
        self._dir = tempfile.TemporaryDirectory()
        self.root = Path(self._dir.name)
        folder = self.root / "app/art"
        (folder / "sub").mkdir(parents=True)
        (folder / "a.txt").write_bytes(b"one")
        (folder / "sub/b.txt").write_bytes(b"two")
        listing = [{"md5": md5(b"one"), "relpath": "a.txt"}, {"md5": md5(b"two"), "relpath": "sub/b.txt"}]
        digest = md5(json.dumps(listing).encode()) + ".dir"
        self.dvc = f"outs:\n- md5: {digest}\n  size: 6\n  nfiles: 2\n  hash: md5\n  path: art\n"

    def tearDown(self):
        self._dir.cleanup()

    def read(self):
        return tool.read_output("app/art.dvc", self.dvc, self.root)

    def test_matching_files_keep_their_repository_paths(self):
        (self.root / "app/art/.DS_Store").write_bytes(b"ignored")
        output = self.read()
        self.assertEqual([f["path"] for f in output["files"]], ["a.txt", "sub/b.txt"])
        first, second = self.root / "1.zip", self.root / "2.zip"
        for target in (first, second):
            tool.write_zip(target, [output], {"version": 1}, self.root, (2026, 1, 1, 0, 0, 0))
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with zipfile.ZipFile(first) as archive:
            self.assertEqual(archive.namelist(), [tool.MANIFEST, "app/art/a.txt", "app/art/sub/b.txt"])
            self.assertEqual(archive.read("app/art/sub/b.txt"), b"two")

    def test_a_single_file_output_is_checked_too(self):
        dvc = f"outs:\n- md5: {md5(b'one')}\n  size: 3\n  hash: md5\n  path: a.txt\n"
        output = tool.read_output("app/art/a.txt.dvc", dvc, self.root)
        self.assertEqual((output["folder"], output["files"][0]["path"], output["nfiles"]), ("app/art", "a.txt", 1))
        (self.root / "app/art/a.txt").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "does not match"):
            tool.read_output("app/art/a.txt.dvc", dvc, self.root)

    def test_changed_extra_or_missing_files_are_refused(self):
        (self.root / "app/art/extra").write_bytes(b"x")
        with self.assertRaisesRegex(ValueError, "does not match"):
            self.read()
        (self.root / "app/art/extra").unlink()
        (self.root / "app/art/a.txt").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "does not match"):
            self.read()
        with self.assertRaisesRegex(ValueError, "missing"):
            tool.read_output("other/art.dvc", self.dvc, self.root)


if __name__ == "__main__":
    unittest.main()
