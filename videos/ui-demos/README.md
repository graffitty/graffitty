# UI demos

Four silent 1× recordings for presentations. The two tab demos and the landscape rubber-band demo are 1920 × 1080. Rubber band and adaptive zoom use the Android touch layout running on macOS at 60 fps. Adaptive zoom is 1200 × 1200.

| Film | Interaction |
| --- | --- |
| Tab transfer | Pull Preview out of Notes and drop it back on the original tab strip. Both native window viewports and the pointer share a frame clock. The outgoing drag shows the native preview until release. After release both windows list sessions 1 and 2, with Notes selected in the original window and Preview in the detached window. On return the destination rises above the detached window. Its tab strip shows the insertion preview while the exposed part of the detached window follows the pointer until release. HyperFrames positions the windows from the recorded drag coordinates and adds macOS traffic lights. |
| Tab → pane → tab | Drag Preview onto Notes, drop to split the workspace, then drag the Preview pane title back to the tab strip. |
| Rubber band | The Android tab strip starts at the upper left. A short flick sends real eza, ripgrep and Git output coasting after the fingertip lifts. The terminal rebounds at the bottom, then a reverse flick rebounds at the top. |
| Adaptive zoom demo | Claude starts tiled in Main View. A two-finger pinch reveals four mock agents, then the pan carries Claude slightly past the right edge. The test runner sits left of Claude, with the layout and Android reviewers above. Typing on the simulated Gboard-style keyboard brings Claude back into view at the default adaptive zoom speed. Each key flashes under the touch marker as its input reaches Claude. Graffitty follows the input and restores the previous view after the idle timeout. |

The desktop projects reuse the [main film’s Retina window controls](../main-demo/composition/design.md). Position, diameter and spacing scale with the captured window, including the detached tab.

## Record

Record the current app. No window opens, and the take is the finished film:

```sh
python3 tests/gpui/e2e/build.py  # Once, and after changing the app.
uv run videos/ui-demos/recording/record.py tab-transfer --output build/ui-demos/tab-transfer
```

The names are `tab-transfer`, `tab-pane-tab`, `rubber-band` and `adaptive-zoom-demo`. Record one at a time on an idle Mac. The last line reports repeated frames: aim for almost none. The film goes to `videos/artifacts/ui-demos/NAME.mp4`, with the AV1 original beside it.

The agents are stand-ins (`recording/agent.py`). The phone films use the touch layout on macOS with a drawn keyboard. They are not recordings of a phone.

<details>
<summary>Render the earlier takes</summary>

From the repository root, with the matching assets available in the local DVC cache or remote:

```sh
name=tab-transfer  # or tab-pane-tab, rubber-band, adaptive-zoom-demo
dvc pull "videos/ui-demos/$name/assets.dvc"
hyperframes preview "videos/ui-demos/$name"
hyperframes check "videos/ui-demos/$name"
hyperframes render "videos/ui-demos/$name" --strict --format webm --video-frame-format png -o "$PWD/videos/artifacts/ui-demos/$name.webm"
```

</details>
