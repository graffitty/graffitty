#!/usr/bin/env python3
"""Developer only: capture a scripted GPUI terminal take on a private server (macOS).

Output in a new `<evidence>` folder:

- `frames/frame-000000.png` … one PNG per simulated 60 Hz frame
- `frames/scripted-capture.json`: the bench's completion record, checked here
- `capture.json`: this launcher's summary
- `capture.mp4` with `--movie`: silent 60 fps AV1, as record.py (FFmpeg with
  libsvtav1 and ffprobe)

    cargo build --locked --release -p graffitty-cli
    cargo build --locked --release -p graffitty-gpui --bin graffitty-gpui --features terminal-bench
    python3 videos/gpui/recording/scripted.py --script take.json --evidence <new dir> [--movie]

The script comes from a trusted author, as UTF-8 JSON (at most 1 MiB):

    {"frames": 120, "actions": [{"frame": 0, "text": "echo hello\\r"}]}

- `frames`: 1 to 3600 captured frames.
- `actions`: at most 3600, in frame order (0-based). Each non-empty `text`
  (at most 4096 UTF-8 bytes, 64 KiB in all) is typed into the pane's PTY
  before that frame draws. PTY echo is asynchronous: the text can first show
  on any later frame.

<details><summary>Isolation (matches terminal_bench/workspace/scripted_capture.rs)</summary>

- A new private server and XDG home inside the evidence folder, with one
  empty `/bin/sh` pane. Your live session, layout and settings are not used.
- Before launch the owner is checked as the bench checks it:
  `GRAFFITTY_SERVER_DESCRIPTOR` is the `--session-connection` descriptor, it
  is not a default descriptor, and the harness's `owner.json` beside it names
  that descriptor and the pid in `server.json`.
- No other `--bench-workspace` mode variable is set; a script runs alone.
- `graffitty-gpui --bench-workspace` draws in its hidden window with offscreen
  readback. Nothing is shown or focused.
- This launcher never runs `text`. The bench sends it as input bytes to the
  private pane only, so the private shell is what interprets it.
- The validated script is copied into the evidence folder and the bench reads
  that copy (`GRAFFITTY_TEST_SCRIPTED_CAPTURE`). Frames go to a new private
  folder (`GRAFFITTY_TEST_GRID_DIR`).
- Keep takes local; terminal captures can show private text.

</details>
"""
import argparse
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
# scripted_capture.rs limits.
MAX_FRAMES = 3600
MAX_SCRIPT_BYTES = 1 << 20
MAX_ACTIONS = 3600
MAX_ACTION_BYTES = 4096
MAX_TOTAL_BYTES = 64 * 1024
# The bench stops itself after 900 s; give it time to report why.
APP_TIMEOUT = 960
SCRIPT_ENV = "GRAFFITTY_TEST_SCRIPTED_CAPTURE"
GRID_ENV = "GRAFFITTY_TEST_GRID_DIR"
COMPLETION = "scripted-capture.json"
CLOCK = "simulated 60 Hz"
RENDERERS = ("wgpu", "metal")
OTHER_MODES = (
    "GRAFFITTY_TEST_WORKSPACE_REPEAT",
    "GRAFFITTY_TEST_PANE_ZOOM",
    "GRAFFITTY_TEST_DOCK_TOGGLE",
    "GRAFFITTY_TEST_FIT_HITCH",
    "GRAFFITTY_TEST_DOCK_HIT",
    "GRAFFITTY_TEST_DOCK_SLIDE_HIT",
    "GRAFFITTY_TEST_DOCK_DRAG_TOGGLE",
    "GRAFFITTY_TEST_GRAPH_DOCK_TOGGLE",
    "GRAFFITTY_TEST_WORLD_FLIGHT",
    "GRAFFITTY_TEST_GRAPH_TAB_PUSH",
    "GRAFFITTY_TEST_GRAPH_PULSE",
)
WORKSPACE = "Scripted"
FRAMES = "frames"
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def _unique_keys(pairs):
    keys = [key for key, _ in pairs]
    if len(keys) != len(set(keys)):
        raise ValueError("Duplicate key in script")
    return dict(pairs)


def _integer(value):
    return isinstance(value, int) and not isinstance(value, bool)


def _utf8_bytes(text):
    try:
        return len(text.encode("utf-8"))
    except UnicodeEncodeError as error:  # A lone surrogate escape such as "\\ud800".
        raise ValueError("text is not valid UTF-8") from error


def parse_script(data: bytes) -> dict:
    """The one script schema, checked before anything starts. Returns a clean copy."""
    if len(data) > MAX_SCRIPT_BYTES:
        raise ValueError(f"The script is larger than {MAX_SCRIPT_BYTES} bytes")
    try:
        script = json.loads(data.decode("utf-8"), object_pairs_hook=_unique_keys)
    except UnicodeDecodeError as error:
        raise ValueError("The script must be UTF-8") from error
    if not isinstance(script, dict) or set(script) != {"frames", "actions"}:
        raise ValueError("The script needs exactly frames and actions")
    frames = script["frames"]
    if not _integer(frames) or not 1 <= frames <= MAX_FRAMES:
        raise ValueError(f"frames must be an integer from 1 to {MAX_FRAMES}")
    actions = script["actions"]
    if not isinstance(actions, list):
        raise ValueError("actions must be a list")
    if len(actions) > MAX_ACTIONS:
        raise ValueError(f"At most {MAX_ACTIONS} actions")
    clean, total, last = [], 0, 0
    for index, action in enumerate(actions):
        if not isinstance(action, dict) or set(action) != {"frame", "text"}:
            raise ValueError(f"Action {index} needs exactly frame and text")
        frame, text = action["frame"], action["text"]
        if not _integer(frame) or not 0 <= frame < frames:
            raise ValueError(f"Action {index}: frame must be from 0 to {frames - 1}")
        if frame < last:
            raise ValueError(f"Action {index}: frame {frame} comes before frame {last}")
        if not isinstance(text, str) or not text:
            raise ValueError(f"Action {index}: text must be a non-empty string")
        size = _utf8_bytes(text)
        if size > MAX_ACTION_BYTES:
            raise ValueError(f"Action {index}: text is {size} bytes, at most {MAX_ACTION_BYTES}")
        total += size
        if total > MAX_TOTAL_BYTES:
            raise ValueError(f"Script text exceeds {MAX_TOTAL_BYTES} bytes")
        last = frame
        clean.append({"frame": frame, "text": text})
    return {"frames": frames, "actions": clean}


def load_script(path: Path) -> dict:
    with path.open("rb") as source:
        return parse_script(source.read(MAX_SCRIPT_BYTES + 1))


def frame_names(count: int) -> list[str]:
    return [f"frame-{index:06}.png" for index in range(count)]


def inputs_per_frame(script: dict) -> list[int]:
    counts = [0] * script["frames"]
    for action in script["actions"]:
        counts[action["frame"]] += 1
    return counts


def png_size(path: Path) -> tuple[int, int]:
    """Width and height from a PNG's IHDR chunk."""
    with path.open("rb") as source:
        head = source.read(24)
    if len(head) < 24 or head[:8] != PNG_SIGNATURE or head[12:16] != b"IHDR":
        raise ValueError(f"{path.name} is not a PNG")
    width, height = struct.unpack(">II", head[16:24])
    if width == 0 or height == 0:
        raise ValueError(f"{path.name} has no pixels")
    return width, height


def check_frames(folder: Path, count: int) -> tuple[int, int]:
    """Exactly `count` sequential frames, every one the same size. Returns that size."""
    expected = frame_names(count)
    found = sorted(path.name for path in folder.glob("frame-*.png"))
    if found != expected:
        missing = sorted(set(expected) - set(found))
        extra = sorted(set(found) - set(expected))
        raise ValueError(f"Expected {count} frames; missing {missing[:3]}, unexpected {extra[:3]}")
    sizes = {png_size(folder / name) for name in expected}
    if len(sizes) != 1:
        raise ValueError(f"Frames differ in size: {sorted(sizes)}")
    return sizes.pop()


def _number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def check_completion(record, script: dict, pane: int, size: tuple[int, int]) -> dict:
    """The bench's `scripted-capture.json` describes exactly this take."""
    if not isinstance(record, dict):
        raise ValueError("The completion record is not an object")
    for key, want in (("frames", script["frames"]), ("actions", len(script["actions"])),
                      ("clock", CLOCK), ("pane", pane)):
        if record.get(key) != want or isinstance(record.get(key), bool):
            raise ValueError(f"Completion {key} is {record.get(key)!r}, expected {want!r}")
    if record.get("renderer") not in RENDERERS:
        raise ValueError(f"Unknown renderer {record.get('renderer')!r}")
    if not isinstance(record.get("workspace"), str):
        raise ValueError("Completion workspace is missing")
    scale, viewport = record.get("pixels_per_point"), record.get("viewport")
    if not (_number(scale) and scale > 0 and isinstance(viewport, list) and len(viewport) == 2
            and all(_number(v) and v > 0 for v in viewport)):
        raise ValueError(f"Invalid viewport {viewport!r} at scale {scale!r}")
    # The canvas covers the whole window in device pixels.
    if any(abs(pixels - points * scale) > 1 for pixels, points in zip(size, viewport)):
        raise ValueError(f"Frames are {size}, the window is {viewport} points at {scale}x")
    frames = record.get("records")
    if not isinstance(frames, list) or len(frames) != script["frames"]:
        raise ValueError("Completion records do not list every frame")
    for index, (frame, name, inputs) in enumerate(zip(frames, frame_names(script["frames"]), inputs_per_frame(script))):
        if not isinstance(frame, dict) or set(frame) != {"index", "image", "sim_ms", "inputs"}:
            raise ValueError(f"Record {index} is malformed")
        if frame["index"] != index or frame["image"] != name or frame["inputs"] != inputs:
            raise ValueError(f"Record {index} is {frame}, expected {name} with {inputs} inputs")
        if not _number(frame["sim_ms"]) or abs(frame["sim_ms"] - index * 1000 / 60) > .001:
            raise ValueError(f"Record {index} is at {frame['sim_ms']} ms, not on the 60 Hz clock")
    return {"renderer": record["renderer"], "pixels_per_point": scale, "viewport": viewport}


def default_descriptors(*envs) -> set[Path]:
    """`server_state_directory()/server.json` for each environment: never a test owner."""
    found = set()
    for env in envs:
        state = env.get("XDG_STATE_HOME")
        base = Path(state) if state and Path(state).is_absolute() else (
            Path(env["HOME"]) / ".local/state" if env.get("HOME") else None)
        if base is not None:
            found.add((base / "graffitty/server.json").resolve())
    return found


def check_owner(descriptor: Path, env: dict, pid: int) -> None:
    """The owner check the bench repeats: only the private server this run started."""
    descriptor = descriptor.resolve()
    named = env.get("GRAFFITTY_SERVER_DESCRIPTOR")
    if not named or Path(named).resolve() != descriptor:
        raise RuntimeError(f"GRAFFITTY_SERVER_DESCRIPTOR {named!r} is not the private owner {descriptor}")
    if descriptor in default_descriptors(os.environ, env):
        raise RuntimeError("Refusing a default session owner")
    server = json.loads(descriptor.read_text())
    record = json.loads((descriptor.parent / "owner.json").read_text())
    if not (server.get("pid") == record.get("pid") == pid):
        raise RuntimeError(f"owner.json pid {record.get('pid')} and server.json pid {server.get('pid')} are not {pid}")
    if not isinstance(record.get("descriptor"), str) or Path(record["descriptor"]).resolve() != descriptor:
        raise RuntimeError(f"owner.json names {record.get('descriptor')!r}, not {descriptor}")
    if any(name in env for name in OTHER_MODES):
        raise RuntimeError("Another bench mode is set; a script runs alone")


def new_private_folder(path: Path) -> Path:
    path.mkdir(mode=0o700, parents=False, exist_ok=False)
    path.chmod(0o700)
    return path


def capture(gpui: Path, script: dict, evidence: Path, *, plugin: str | None = None) -> dict:
    """Run one take into the new folder `evidence`. Returns the capture summary."""
    script = parse_script(json.dumps(script).encode())
    evidence.parent.mkdir(parents=True, exist_ok=True)
    new_private_folder(evidence)
    if str(ROOT / "tests/gpui") not in sys.path:
        sys.path.insert(0, str(ROOT / "tests/gpui"))
    import screen_checks as checks

    script_path = evidence / "script.json"
    script_path.write_text(json.dumps(script, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    frames = new_private_folder(evidence / FRAMES)
    run = evidence / "run"
    env = checks.isolated_env(run)
    with (run / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    before = checks.live_layout_hash()
    try:
        with checks.PrivateServer(env, run, "/bin/sh") as private:
            local = json.loads(private.descriptor.read_text())["local"]
            client = checks.PrivateClient(local, WORKSPACE, timeout=30)
            try:
                panes = client.topology["panes"]
            finally:
                client.socket.close()
            if len(panes) != 1:
                raise RuntimeError(f"Expected one empty shell, found {len(panes)} panes")
            env.update({SCRIPT_ENV: str(script_path.resolve()), GRID_ENV: str(frames.resolve())})
            check_owner(private.descriptor, env, private.process.pid)
            command = [str(gpui), f"--workspace={WORKSPACE}", "--bench-workspace",
                       f"--session-connection={private.descriptor}"]
            if plugin:
                command.insert(2, f"--plugin={plugin}")
            log_path = evidence / "app.log"
            with log_path.open("w") as log:
                try:
                    subprocess.run(command, env=env, timeout=APP_TIMEOUT, stdout=log,
                                   stderr=subprocess.STDOUT, check=True)
                except subprocess.CalledProcessError as error:
                    raise RuntimeError(f"The bench failed ({error.returncode}); see {log_path}") from error
    finally:
        if checks.live_layout_hash() != before:
            raise RuntimeError(f"The live layout {checks.LIVE_LAYOUT} changed during capture")
    width, height = check_frames(frames, script["frames"])
    completion = check_completion(json.loads((frames / COMPLETION).read_text()), script,
                                  panes[0]["id"], (width, height))
    summary = {"frames": script["frames"], "fps": 60, "width": width, "height": height,
               "actions": len(script["actions"]), "folder": FRAMES, **completion}
    (evidence / "capture.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary


def encode_movie(evidence: Path, count: int) -> Path:
    """A silent 60 fps AV1 take, decoded back to check its frame count and rate."""
    if str(ROOT / "videos/shared") not in sys.path:
        sys.path.insert(0, str(ROOT / "videos/shared"))
    from gpui_movie import encode

    return encode(evidence / FRAMES, evidence / "capture.mp4", frame_names(count))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--script", type=Path, required=True, help="UTF-8 JSON script from a trusted author")
    parser.add_argument("--evidence", type=Path, required=True, help="new private output folder")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui",
                        help="release graffitty-gpui built with --features terminal-bench")
    parser.add_argument("--server", type=Path, default=ROOT / "target/release/gft", help="release gft")
    parser.add_argument("--plugin", help="world ID or folder for the hidden window (default: the app's)")
    parser.add_argument("--movie", action="store_true", help="also encode capture.mp4 at 60 fps")
    args = parser.parse_args()
    if sys.platform != "darwin":
        raise SystemExit("Scripted capture uses the macOS bench window")
    try:
        script = load_script(args.script)
    except (OSError, ValueError) as error:
        raise SystemExit(f"Invalid script: {error}") from error
    evidence = args.evidence.resolve()
    if evidence.exists():
        raise SystemExit(f"{evidence} already exists; choose a new folder")
    os.environ["GRAFFITTY_TEST_SERVER"] = str(args.server.resolve(strict=True))
    summary = capture(args.gpui.resolve(strict=True), script, evidence, plugin=args.plugin)
    print(json.dumps(summary))
    if args.movie:
        print(encode_movie(evidence, script["frames"]))


if __name__ == "__main__":
    main()
