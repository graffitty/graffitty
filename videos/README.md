# Demo video sources

> [!NOTE]
> **Internal demo only. Not for public release due to the model license.**
> This applies to the main demo, its translations and clips made from its footage.

The [current main demo](artifacts/main-demo/main-demo.webm) is the
canonical WebM. Its [brief](main-demo/composition/BRIEF.md) and
[delivery checks](main-demo/composition/REVIEW.md) describe the current edit.

## Start here

| To do this | Go to |
| --- | --- |
| Edit or render the main film | [Render the main film](#render-the-main-film) |
| Record the app from a script | [Capture a desktop demo](../docs/everyday-use/recording-videos.md) |
| Compare session flights frame by frame | [Session flight recordings](gpui/README.md) |
| Render a UI demo | [UI demos](ui-demos/README.md) |
| Film the effects gallery | `python3 videos/effects/recording/record.py --help` |
| Record or render the graffitty.nvim README video | [graffitty.nvim](graffitty-nvim/README.md) |
| Write a recorder with mouse, keys and scenes | [`shared/gpui_take.py`](shared/gpui_take.py) |

The films are edited with HyperFrames from saved takes. Restore the takes
with DVC before you render.

## Playback speed — NEVER speed up demo footage

Always play recorded demo footage at its original **1× speed**. When the user
says “faster”, they mean **faster typing in the recording**, not faster video
playback. Change the replay's input timing and re-record the affected actions.
For explicitly requested quicker gestures, perform those gestures faster during
recording. Preserve the application's natural animation and settling times.

Never use playback-rate changes, speed ramps, frame dropping, or timestamp
retiming to compress recorded actions. Baking a speed-up into a new source file
and then playing that file at 1× is also prohibited. Shorter pauses or simpler
interactions must be authored in the replay; they do not authorize speeding up
the footage.

## Folders

```text
videos/
  main-demo/
    composition/     # Main film and combined-film assembly
    recording/       # Scene plans, prompts and fixtures for the takes (no recorder yet)
    android-overlay/ # Android segment composition
    assets/          # Footage, fonts, fixtures and recorded takes (DVC)
    assets.dvc
  graffitty-nvim/    # graffitty.nvim README video
  ui-demos/          # Four short silent demos
  effects/           # Effects gallery recorder
  gpui/              # Internal fixed-step session flight captures and local comparison
  shared/            # Render launcher, shared helpers, container and shell setup
  artifacts/         # Generated exports (ignored by Git and DVC)
```

The main composition assembles the Castle, parallel-agent and Android
segments too; their assembly helpers remain beside that combined edit.
Both composition projects link to media inside `main-demo/assets/`.
Restore it with `dvc pull videos/main-demo/assets.dvc`.

## Render the main film

Run `mise install` to select the repository's Bun and Node versions. The
HyperFrames commands use `bunx`; Node is still required by the CLI's Node shebang.

Run `bun run check` or `bun run render` inside `main-demo/composition/` or
`main-demo/android-overlay/`.
Alternatively, use `python3 videos/shared/render.py --project videos/main-demo/composition`.

Deliver WebM only by default. Encode directly to WebM; do not produce a
separate MP4 delivery or convert a newly encoded full MP4 into WebM.
Existing recordings and short cached scenes can retain their source formats.

### Re-render from saved takes

The takes used by the current edit are in `videos/main-demo/assets/takes/`.
The finished WebM and subtitle files go to `videos/artifacts/main-demo/`.

1. Freeze the accepted film before you change anything. Copy `main-demo.webm`
   as `original.webm` and every `*capture.json` into a new
   `composition/.hyperframes/<revision>/` directory. Never overwrite a frozen
   baseline.
2. Change the composition, then rebuild the music with `music.py --prepare`.
3. Run `bun run check`.
4. Run the script for the part you changed (table below).
5. Finish with `verify_delivery.py`.

| Changed part | Script in `main-demo/composition/` |
| --- | --- |
| Whole film | `render_demo.py --native-scene <scene.mp4> --work <new-directory>` |
| Desktop only, keep later chapters | `render_demo.py … --retain-later <revision>` |
| Opening | `refresh_opening.py` |
| Filetree | `refresh_filetree.py --work <revision>` |
| Chromium section | `refresh_chromium.py --baseline <revision> --native-scene <scene.mp4>` |
| Node chapters | `refresh_nodes.py` |
| Closing Graph Protocol chapter | `render_protocol.py` |
| Android manager opening | `refresh_android_manager.py --work <revision>` |
| Native window cursor | `refresh_native_cursor.py` |

The refresh scripts encode only the changed part and copy the rest of the
accepted film.

### Native Chromium window

Reuse the accepted native window footage. Do not capture that window again.

- Draw the overlay pointer at the footage scale (`1.2 × 2 × 0.56 = 1.344`).
  Never scale it on a click. Keep its hotspot continuous across opening and closing.
- The scene closes at 6.4 seconds and then covers 45 desktop frames for the
  cursor return. `cursor_return_frames` extends the overlay, not the film.

## Tracking rules

Git tracks capture scripts, composition source, relative media symlinks, and
`*.dvc` manifests. DVC tracks `main-demo/assets/`, including footage, fonts,
fixtures and take evidence. `videos/.gitignore` excludes generated editor caches
from Git; `videos/.dvcignore` also excludes them and disposable recording
environments from DVC. Ignore rules do not delete existing local files.

After changing source media, refresh the manifest and upload its data:

```sh
dvc add videos/main-demo/assets
dvc status videos/main-demo/assets.dvc
dvc push videos/main-demo/assets.dvc
```

Commit the updated manifest and ignore rules alongside source changes. Finished
exports under `videos/artifacts/` are generated outputs, not source assets.
