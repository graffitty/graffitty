"""Compare bracket shortcuts in Godot and GPUI on the same private macOS workspace."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer

def main():
    directory = Path(tempfile.mkdtemp(prefix="gft-agent-keys-", dir="/tmp"))
    print(directory, flush=True)
    env = dict(os.environ, GRAFFITTY_TEST_EVIDENCE=str(directory),
               **{f"XDG_{kind.upper()}_HOME": str(directory / kind)
                  for kind in ("config", "cache", "data", "state")})
    with PrivateServer(env, directory, "/bin/sh"), (directory / "godot.log").open("w") as log:
        godot = subprocess.Popen(["godot", "--path", str(ROOT / "frontends/godot/project"),
                                 "--script", "res://tests/agent_shortcuts_smoke.gd", "--",
                                 "--no-plugin", "--shell=/bin/sh"], env=env, stdout=log, stderr=subprocess.STDOUT)
        try:
            ready = directory / "godot.json"
            deadline = time.monotonic() + 45
            while not ready.exists():
                if godot.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError((directory / "godot.log").read_text())
                time.sleep(.1)
            reference = json.loads(ready.read_text())
            for custom in [False, True]:
                command = [os.environ.get("GRAFFITTY_TEST_GPUI", str(ROOT / "target/debug/graffitty-gpui")), "--visual-fixture", "--test-agent-shortcuts",
                           "--workspace=" + reference["workspace"]]
                if custom:
                    config = directory / "custom.toml"
                    config.write_text('[bindings]\nNextAgent="Cmd+Alt+N"\nPreviousAgent="Cmd+Alt+P"\n')
                    command.extend(["--config=" + str(config), "--test-custom-keys"])
                with (directory / ("custom.log" if custom else "gpui.log")).open("w") as output:
                    subprocess.run(command, env=env, stdout=output, stderr=subprocess.STDOUT,
                                   check=True, timeout=30)
            (directory / "done").touch()
            if godot.wait(timeout=10):
                raise RuntimeError((directory / "godot.log").read_text())
            print("Godot, GPUI defaults and custom shortcuts:", reference["trace"])
        finally:
            if godot.poll() is None:
                godot.terminate()
                godot.wait()

if __name__ == "__main__":
    main()
