"""Exercise Save and both restore menus against a disposable local server.

Run on macOS with debug binaries or set GRAFFITTY_TEST_SERVER and
GRAFFITTY_TEST_GPUI to the binaries under test.
"""

import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer


def main():
    with tempfile.TemporaryDirectory(prefix="gft-checkpoints-", dir="/tmp") as directory:
        env = {
            key: value
            for key, value in os.environ.items()
            if not key.startswith(("GFT_", "GRAFFITTY_", "XDG_"))
        }
        env.update(HOME=directory, SHELL="/bin/sh", LANG="en_US.UTF-8")
        for kind in ("DATA", "STATE", "CONFIG", "CACHE"):
            env[f"XDG_{kind}_HOME"] = str(Path(directory) / kind.lower())

        with PrivateServer(env, Path(directory), "/bin/sh", listen="127.0.0.1:0"):
            subprocess.run(
                [os.environ.get("GRAFFITTY_TEST_GPUI", ROOT / "target/debug/graffitty-gpui"),
                 "--smoke-test", "--test-checkpoint-menu"],
                env=env,
                check=True,
                timeout=165,
            )


if __name__ == "__main__":
    main()
