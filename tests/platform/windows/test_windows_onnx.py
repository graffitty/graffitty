"""Exercise Windows CPU runtime staging without a network or a Windows host."""

import hashlib
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "packaging/windows"))
import stage_onnx as ort


class WindowsOnnxTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.out = root / "release"
        self.crt = root / "redist/x64/Microsoft.VC143.CRT"
        self.crt.mkdir(parents=True)
        for name in ort.CRT:
            (self.crt / name).write_bytes(b"CRT fixture")
        package = root / ".cache/onnxruntime" / f"{ort.NAME}.zip"
        package.parent.mkdir(parents=True)
        with zipfile.ZipFile(package, "w") as archive:
            for member in ort.FILES:
                archive.writestr(f"{ort.NAME}/{member}", member)
        self.digest = hashlib.sha256(package.read_bytes()).hexdigest()
        for change in (
            patch.dict(os.environ, VCToolsRedistDir=str(root / "redist")),
            patch.object(ort, "__file__", str(root / "packaging/windows/stage_onnx.py")),
        ):
            change.start()
            self.addCleanup(change.stop)

    def test_stages_beside_executable(self):
        with patch.object(ort, "SHA256", self.digest):
            ort.stage_onnx(self.out)
        for member, path in ort.FILES.items():
            self.assertEqual((self.out / path).read_text(), member)
        for name in ort.CRT:
            self.assertEqual((self.out / name).read_bytes(), b"CRT fixture")

    def test_rejects_wrong_digest_before_staging(self):
        with self.assertRaisesRegex(RuntimeError, "checksum mismatch"):
            ort.stage_onnx(self.out)
        self.assertFalse(self.out.exists())

    def test_rejects_incomplete_x64_runtime(self):
        (self.crt / "msvcp140_1.dll").unlink()
        with self.assertRaisesRegex(RuntimeError, "redistributable"):
            ort.stage_onnx(self.out)
