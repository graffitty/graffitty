# Session flight recordings

**Internal demo only. Not for public release due to the model license.**

Run from the repository root on a Mac with a GPU, Python 3.11+, uv, FFmpeg
with libsvtav1, and ffprobe. Supply a local world directory. The recorder
uses a hidden window and a private server with two synthetic shell fixtures.

1. Build the recorder and server in release mode.

   ```sh
   cargo build --locked --release -p graffitty-cli
   cargo build --locked --release -p graffitty-gpui --bin graffitty-gpui \
     --features terminal-bench,macos-wgpu,gpui_macos/runtime_shaders
   ```

2. Set `WORLDS` to the parent of the local world folders. Set
   `PERSONAL_WORLD_ID` to the second folder name for comparison.

   ```sh
   for world in bistro "$PERSONAL_WORLD_ID"; do
     uv run --no-project --with websocket-client --with numpy --with pillow \
       python videos/gpui/recording/record.py --plugin "$WORLDS/$world"
   done
   open videos/artifacts/gpui/index.html
   ```

3. Open the gallery in a browser with AV1 playback. **Replay all** starts
   both takes at the chosen speed (1×, 0.5× or 0.25×). **Pause all** holds
   both clips on the same frame. Step with **−1** and **+1**, then resume
   with **Play all**. Frame 126 is the first live frame at 2.1 seconds.

Each run replaces that world's silent MP4 and refreshes the posters,
`index.html` and `index.json`. Use `--output` for a separate comparison
directory or `--gallery` to rebuild an existing one. Keep these recordings
local. The default output is ignored by Git and DVC.

## What the recording checks

The camera, glide, flight and weather advance together at 60 Hz.
Snow and rain start at time zero regardless of how long the world takes to load. Readback
time does not affect playback speed. The exporter keeps the final setup
draw at time zero and rejects gaps, repeated steps and wall-clock footage.
Both exporters require the full landing sequence from `Live(0)` through
`Live(12)`. They decode the AV1 output to check frame count and rate before
replacing a take.

Use `tests/gpui/world_flight_probe.py --movie` with its normal plugin and
evidence arguments for a separate diagnostic take with coloured markers.
That probe measures alignment. The gallery uses readable text for visual review.
Neither recording measures real-time frame latency.

## Review recorded tab switches offline

Run this with evidence folders saved by `tests/gpui/world_tab_probe.py`
using its default simulated clock. Pass one folder per world and direction.

```sh
uv run --no-project --with websocket-client --with numpy --with pillow \
  python videos/gpui/recording/tabs.py "$PERSONAL_PUSH" "$BISTRO_PUSH" \
  "$PERSONAL_PULL" "$BISTRO_PULL"
```

Open `videos/artifacts/gpui/tabs/push/index.html` or
`videos/artifacts/gpui/tabs/pull/index.html`. Frame 0 shows the still
before the switch. Frame 1 shows the request at time zero. The exporter
checks the camera and terminal markers before encoding. It reads saved
frames locally and needs no app or server connection.

Use +1 and −1 to step from the paused frame. When the takes have different
lengths, the shorter one holds its final frame while you inspect the longer
one. Run `node --test tests/gpui/test_movie_gallery.mjs` to check these
controls with simulated media events.

## Reproduce a terminal input sequence

Use a **trusted script only**. The recorder sends text to a fresh shell.
A carriage return can run a command with your account's permissions.
The private test server isolates the workspace, but the shell still has
access to your files.

1. Build the release server and recorder as above on macOS.
2. Run this example from the repository root. It types without pressing Enter.

   ```sh
   take=$(mktemp -d)
   printf '%s\n' '{"frames":18,"actions":[{"frame":3,"text":"hello"}]}' > "$take/input.json"
   uv run --no-project --with websocket-client --with numpy --with pillow \
     python videos/gpui/recording/scripted.py --script "$take/input.json" \
     --evidence "$take/output"
   ```

3. Compare `frames/frame-000000.png` and `frames/frame-000017.png` under
   `$take/output`. Check `capture.json` for the frame count and dimensions.

Frame numbers start at zero. Choose 1–3,600 frames. The recorder advances
the animation clock at 60 Hz. Shell replies arrive asynchronously, so the
first frame with visible input can vary. This does not measure device FPS.
