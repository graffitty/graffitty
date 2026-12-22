# /// script
# dependencies = ["websocket-client"]
# ///
"""Verify local/remote file paste quoting, failed-batch discard, multi-file order and queued input."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/server"), str(ROOT / "tests/support")]
from e2e_server import PrivateServer
from test_session_transfer import Peer


def main():
    with tempfile.TemporaryDirectory(prefix="gft-upload-", dir="/tmp") as directory:
        root = Path(directory)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
        env.update(HOME=directory, GFT_TEST_UPLOAD_DIR=directory)
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
        first_payload = b"first uploaded content"
        payload = b"uploaded file content"
        (root / "first.txt").write_bytes(first_payload)
        (root / "valid.txt").write_bytes(payload)
        recorder = root / "recorder"
        recorder.write_text(
            f"#!{sys.executable}\nimport os, sys, termios, tty\nfrom pathlib import Path\n"
            "tty.setraw(0, termios.TCSANOW)\n"
            "root = Path(os.environ['GFT_TEST_UPLOAD_DIR'])\n"
            "surface = os.environ['GRAFFITTY_SURFACE_ID']\n"
            "ready = root / f'pending-ready-{os.getpid()}'\n"
            "ready.write_bytes(b'ready')\n"
            "ready.replace(root / f'ready-{surface}')\n"
            "while True:\n"
            "    line = sys.stdin.buffer.readline()\n"
            "    if not line:\n"
            "        break\n"
            "    if line.endswith(b'LOCAL_POSIX\\n'):\n"
            "        name = 'local-posix'\n"
            "    elif line.endswith(b'LOCAL_PWSH\\n'):\n"
            "        name = 'local-pwsh'\n"
            "    else:\n"
            "        name = 'received'\n"
            "    pending = root / f'pending-{os.getpid()}-{name}'\n"
            "    pending.write_bytes(line)\n"
            "    pending.replace(root / name)\n"
        )
        recorder.chmod(0o700)
        with PrivateServer(env, root, str(recorder), listen="127.0.0.1:0") as owner:
            descriptor = json.loads(owner.descriptor.read_text())
            peer = Peer(descriptor["local"], "partial-attachment", new=True)
            try:
                env["GFT_TEST_UPLOAD_SESSION"] = peer.workspace
                launch = root / "launch.json"
                launch.touch(mode=0o600)
                launch.write_text(json.dumps(dict(url=descriptor["url"], token=descriptor["token"], initial_session=peer.workspace)))
                gpui = os.environ.get("GRAFFITTY_TEST_GPUI", ROOT / "target/debug/graffitty-gpui")
                subprocess.run([gpui, "--smoke-test", "--test-partial-upload",
                                f"--remote-connection={launch}"], env=env, check=True, timeout=30)
                local_posix = (root / "local-posix").read_text()
                assert local_posix == "'/fixture/한글 O'\\''Brien.png' '/fixture/a directory' LOCAL_POSIX\n", local_posix
                local_pwsh = (root / "local-pwsh").read_text()
                assert local_pwsh == "'/fixture/한글 O''Brien.png' '/fixture/a directory' LOCAL_PWSH\n", local_pwsh
                received = (root / "received").read_text()
                assert "DO_NOT_SUBMIT" not in received, received
                first_path, second_path, queued = shlex.split(received)
                assert queued == "queued-pastequeued-input" and received.endswith("\n"), received
                assert Path(first_path).resolve() != (root / "first.txt").resolve()
                assert Path(second_path).resolve() != (root / "valid.txt").resolve()
                assert Path(first_path).read_bytes() == first_payload
                assert Path(second_path).read_bytes() == payload
            finally:
                peer.socket.close()


if __name__ == "__main__":
    main()
