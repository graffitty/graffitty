"""Keep tests/run.py discovering every Python test folder with its dependencies."""
import importlib.util
from pathlib import Path
import re
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
RUN_PY = ROOT / "tests/run.py"

spec = importlib.util.spec_from_file_location("tests_run", RUN_PY)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


def _script_metadata(source: str) -> dict:
    match = re.search(
        r"^# /// script\n((?:#(?: .*)?\n)+)# ///$",
        source,
        re.MULTILINE,
    )
    if not match:
        raise AssertionError("Missing PEP 723 script metadata block in tests/run.py")
    body = "\n".join(
        line[2:] if line.startswith("# ") else line[1:]
        for line in match.group(1).splitlines()
    )
    return tomllib.loads(body)


def _package_name(requirement: str) -> str:
    return re.split(r"[<>=!~;\s\[]", requirement.strip(), maxsplit=1)[0].lower()


class RunScriptTests(unittest.TestCase):
    def test_every_python_test_folder_is_discovered(self):
        tests_root = ROOT / "tests"
        actual_folders = {
            path.parent.relative_to(tests_root).as_posix()
            for path in tests_root.rglob("test_*.py")
            if not any(part.startswith(".") for part in path.relative_to(tests_root).parts)
        }
        configured = set(runner.FOLDERS)
        self.assertIn("gpui", configured)
        self.assertIn("native", configured)
        self.assertEqual(actual_folders - configured, set())

    def test_script_dependencies_cover_gpui_unit_tests(self):
        metadata = _script_metadata(RUN_PY.read_text(encoding="utf-8"))
        deps = {_package_name(req) for req in metadata.get("dependencies", [])}
        self.assertIn("numpy", deps)
        self.assertIn("pillow", deps)


if __name__ == "__main__":
    unittest.main()
