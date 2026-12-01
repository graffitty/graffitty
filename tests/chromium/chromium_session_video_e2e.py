"""A Chromium pane keeps increasing its frame numbers after a workspace switch."""
import json
import os
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "support"))
from local_media_e2e import LocalClient, PrivateServer


def main():
    with tempfile.TemporaryDirectory() as scratch:
        with PrivateServer(os.environ.copy(), Path(scratch), None) as owner:
            client = LocalClient(json.loads(owner.descriptor.read_text()), video=True)
            try:
                original = client.topology["workspace"]
                terminal = client.topology["panes"][0]["id"]
                client.action("rpc", terminal, method="chromium.create", params={"url": "about:blank"})
                client.until(lambda: any(m.get("chromiums") for m in client.messages))
                pane = next(m["chromiums"][0]["id"] for m in client.messages if m.get("chromiums"))

                def keyframe():
                    client.frames.clear()
                    client.subscribe(pane)
                    client.until(lambda: any(h.get("key") and h.get("session") == pane for h, _ in client.frames))
                    return next(h["frame"] for h, _ in client.frames if h.get("key") and h.get("session") == pane)

                watermark = keyframe()
                client.action("session_new", name="away")
                client.action("session_switch", name=original)
                resumed = keyframe()
                assert resumed > watermark, f"Receiver discards returning frame {resumed} after {watermark}"
                print(f"PASS resumed keyframe {resumed} exceeds previous frame {watermark}")
            finally:
                client.close()


if __name__ == "__main__":
    main()
