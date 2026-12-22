"""A live window switches to scene-only world packs and keeps its workspace and shell."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support")]
from e2e_server import PrivateServer
from e2e_background import prepare_background, background_failures, exit_problem

# World folders as Godot reads them: a folder `<dir>/<id>` holding `<id>.pck`
# and `<id>.json`. The parent has spaces; values end in a separator; the pack
# file itself, a folder named apart from its id, a stale folder and an unknown
# id are refused with the world kept.
FOLDER_SMOKE = """extends SceneTree
## Written and run by tests/godot/test_world_pack_switch.py.
const Host := preload("res://scenes/TerminalHost.gd")
var failures: Array[String] = []


func check(ok: bool, message: String) -> bool:
    print("%s %s" % ["PASS" if ok else "FAIL", message])
    if not ok: failures.append(message)
    return ok


func wait_for(condition: Callable, seconds := 20.0) -> bool:
    var deadline := Time.get_ticks_msec() + int(seconds * 1000)
    while not condition.call() and Time.get_ticks_msec() < deadline: await process_frame
    return condition.call()


func _initialize() -> void:
    run.call_deferred()


## `<parent>/<folder_name>` holding `<folder_name>.pck` with the starter scene
## as world `id`, and its manifest.
func make_pack(parent: String, folder_name: String, id: String) -> String:
    var folder := parent.path_join(folder_name)
    DirAccess.make_dir_recursive_absolute(folder)
    var entry := "res://worlds/%s/world.tscn" % id
    var packer := PCKPacker.new()
    packer.pck_start(folder.path_join(folder_name + ".pck"))
    packer.add_file(entry, "res://tests/fixtures/StarterWorld.tscn")
    packer.flush()
    FileAccess.open(folder.path_join(folder_name + ".json"), FileAccess.WRITE).store_string(JSON.stringify({"api": 1, "id": id, "entry": entry}))
    return folder


func run() -> void:
    OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "0")
    check(Host.world_folder("/Worlds With Spaces/my kit///") == "/Worlds With Spaces/my kit", "Trailing slashes are dropped from a folder with spaces")
    check(Host.world_folder("C:\\\\Worlds\\\\my kit\\\\") == "C:\\\\Worlds\\\\my kit", "Trailing backslashes are dropped from a folder")
    check(Host.world_pack("/Worlds With Spaces/my-kit/") == "/Worlds With Spaces/my-kit/my-kit.pck", "A folder's pack is named after the folder")
    check(Host.is_world_id("my-kit") and not Host.is_world_id("/w/my-kit") and not Host.is_world_id("w\\\\my-kit") and not Host.is_world_id("my-kit.pck"), "Only values without a separator or .pck are world ids")
    var configured: Array[Dictionary] = [{"label": "Mine", "action": "SwitchWorld", "path": "/Worlds With Spaces/my-kit/"}]
    var builtins: Array[Dictionary] = [{"label": "My Kit", "action": "SwitchWorld", "path": "/Worlds With Spaces/my-kit"}]
    var merged := Host.merge_menu_entries(configured, builtins)
    check(merged.size() == 1 and merged[0].label == "Mine", "A configured folder with a trailing slash replaces the same folder's entry")

    root.size = Vector2i(1280, 800)
    root.add_child(load("res://scenes/terminal.tscn").instantiate())
    var app: Node = root.get_node("TerminalApplication")
    var ready := func(): return app.hosts.size() == 1 and app.hosts[0].session_backend.connection.connected and not app.hosts[0].sessions.is_empty() and app.hosts[0].world != null
    if not check(await wait_for(ready, 60.0), "The window attaches to its server"):
        quit(1)
        return
    var host: Node = app.hosts[0]
    var id: int = host.active_session_id
    var pid: int = host.sessions[id].term.get_shell_pid()
    var panes: Array = host.workspace_view.pane_rects.keys()
    var tabs: int = host.workspace_layout.tabs.size()
    var kept := func(): return is_instance_valid(host.workspace_view) and host.sessions.has(id) \\
        and host.sessions[id].term.get_shell_pid() == pid and host.workspace_view.pane_rects.keys() == panes and host.workspace_layout.tabs.size() == tabs
    var parent := OS.get_cache_dir().path_join("graffitty world folders %d/With Spaces" % OS.get_process_id())
    var folder := make_pack(parent, "spaced-folder-packed", "spaced-folder-packed")
    check(" " in folder and FileAccess.file_exists(Host.world_pack(folder)), "The pack sits under a path with spaces: %s" % folder)
    var _switched: bool = host.switch_world(folder + "/")
    var spaced := func(): return host.current_world_id() == "spaced-folder-packed"
    check(await wait_for(spaced, 20.0) and host.current_plugin == folder, "A world folder under a path with spaces loads from a value ending in /")
    check(await wait_for(kept, 5.0), "The workspace and the live shell (pid %d) survive the switch" % pid)
    check(host.menu_entry_state({"action": "SwitchWorld", "path": folder + "/"}).checked, "Its menu entry ending in / shows as the current world")
    check(host.switch_world(folder), "The same folder without the slash is already the current world")

    check(not host.switch_world(folder.path_join("spaced-folder-packed.pck")) and host.current_plugin == folder, "The pack file itself is refused and the folder's world stays")
    check(not host.switch_world(folder.path_join("spaced-folder-packed.PCK")) and host.current_plugin == folder, "An upper-case .PCK path is refused too")
    var renamed := make_pack(parent, "Renamed Folder", "renamed-folder-packed")
    check(not host.switch_world(renamed + "/") and host.current_plugin == folder, "A folder not named after its world id is refused")
    check(not host.switch_world(parent.path_join("missing-folder-packed") + "/") and host.current_plugin == folder, "A stale folder without a pack is refused")
    check(not host.switch_world("missing-folder-packed") and host.current_plugin == folder, "An id no installed world has is refused")
    check(await wait_for(kept, 5.0), "The workspace and shell survive the refusals")

    check(host.switch_world("flat-3d"), "Switching back to Flat 3D works")
    await create_timer(.5).timeout
    check(await wait_for(kept, 5.0), "The workspace and shell survive the way back")
    print("WORLD_FOLDER_DONE")
    quit(0 if failures.is_empty() else 1)
""".replace("    ", "\t")


class WorldPackSwitchTests(unittest.TestCase):
    def run_godot(self, script: str, packs: tuple[str, ...], expected_errors: tuple[str, ...] = (), source: str = "") -> str:
        """Run `script` (or `source`, written to a temporary script) in a live
        window on a private server; fail on FAIL lines, crashes and unexpected
        script errors. Returns the full log."""
        with tempfile.TemporaryDirectory(prefix="gft-packs-", dir="/tmp") as temporary:
            directory = Path(temporary)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            config = directory / "config/graffitty/client.toml"
            config.parent.mkdir(parents=True)
            config.write_text('[world]\npath="flat-3d"\n[power]\nenabled=false\n')
            if source:
                script = str(directory / "world_folder_smoke.gd")
                Path(script).write_text(source)
            # A loose source checkout would shadow the packs' own files.
            for world in packs:
                loose = ROOT / "frontends/godot/project/worlds" / world
                self.assertFalse(os.path.lexists(loose), f"{loose} shadows a pack under test; remove it first")
            with PrivateServer(env, directory, "/bin/sh"):
                graphics = prepare_background(env, directory / "guard")
                graphics.remove("--disable-render-loop")
                try:
                    result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                             "--path", str(ROOT / "frontends/godot/project"),
                                             "--script", script],
                                            env=env, capture_output=True, text=True, timeout=200)
                except subprocess.TimeoutExpired as timeout:
                    text = lambda v: v.decode(errors="replace") if isinstance(v, bytes) else (v or "")
                    self.fail(f"Godot timed out\n--- full log ---\n{text(timeout.stdout)}{text(timeout.stderr)}")
            output = result.stdout + result.stderr
            if exit_problem(result.returncode):
                self.fail(f"{exit_problem(result.returncode)}\n--- full log ---\n{output}")
            failed = [line for line in output.splitlines() if line.startswith("FAIL ")]
            self.assertFalse(failed, "\n".join(failed) + "\n--- full log ---\n" + output)
            self.assertEqual(result.returncode, 0, output)
            errors = [line for line in output.splitlines() if line.startswith("SCRIPT ERROR") and not any(s in line for s in expected_errors)]
            self.assertFalse(errors, "\n".join(errors) + "\n--- full log ---\n" + output)
            self.assertFalse(background_failures(directory / "guard"))
            return output

    @unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")
    def test_scene_only_packs_keep_workspace_and_shell(self):
        # Only the stale pack's own parse errors are expected.
        stale = ("Parse Error: The member \"asset_directory\" already exists in parent class",)
        output = self.run_godot("tests/world_pack_switch_smoke.gd",
                                ("starter-kit-packed", "custom-kit-packed", "stale-kit-packed"), stale)
        self.assertIn("rebuild this world pack for this Graffitty version", output)
        self.assertIn("WORLD_PACK_SWITCH_DONE", output)

    @unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")
    def test_world_folders_with_spaces_load_and_pack_files_are_refused(self):
        output = self.run_godot("", ("spaced-folder-packed", "renamed-folder-packed"), source=FOLDER_SMOKE)
        for warning in (
            "not the pack itself",
            "name the folder after its id",
            "World folder has no pack",
            "No installed world has id 'missing-folder-packed'",
        ):
            self.assertIn(warning, output)
        self.assertIn("WORLD_FOLDER_DONE", output)


if __name__ == "__main__":
    unittest.main()
