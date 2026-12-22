"""Keep the frontend comparison aligned with the shared suite and menus."""

from pathlib import Path
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


class FrontendParity(unittest.TestCase):
    def test_each_shared_case_has_one_comparison(self):
        suite = HERE.parent / "llm-e2e/suites/shared"
        cases = [p.relative_to(suite).with_suffix("").as_posix() for p in suite.glob("*/*.toml")]
        self.assertTrue(cases)
        mapped = []
        for page in HERE.glob("parity-*.md"):
            for line in page.read_text().splitlines():
                if not line.startswith("| "):
                    continue
                cells = [cell.strip() for cell in line.strip("|").split("|")]
                if len(cells) == 4 and cells[0] not in ("Case", "---"):
                    self.assertTrue(all(cells), line)
                    mapped.append(cells[0])
        self.assertCountEqual(mapped, cases)

    def test_godot_keeps_only_the_multi_monitor_menu(self):
        scenes = ROOT / "frontends/godot/project/scenes"
        host = (scenes / "TerminalHost.gd").read_text()
        self.assertIn("View::Multi-Monitor", host)
        self.assertNotIn("View::Monitor Extension", host)
        self.assertTrue((scenes / "MonitorSubtabs.gd").exists())
        self.assertFalse((scenes / "MonitorExtension.gd").exists())


if __name__ == "__main__":
    unittest.main()
