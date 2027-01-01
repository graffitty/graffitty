# Hand gestures (experimental)

!!! warning "Experimental"

    This feature is experimental. The gestures, the **F4** key binding and the hand model can change in any release.

Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Hand Gestures (Experimental)**. On a Mac, **F4** does the same. Then:

1. Click **Download hand model** in the panel. This is needed once.
2. Allow camera access if your system asks.
3. Show your left palm to the camera, then point and move. The workspace follows your fingertip.

Choose the menu item again, or press **F4** on a Mac, to close the panel and stop the camera.

## What you should know first

- **macOS, Windows and Linux.** Phones and tablets do not track hands.
- **F4 is the key on a Mac only.** On Windows and Linux, F4 stays with terminal programs: use the menu, or bind `HandGestures` in the [keyboard reference](../customize/keyboard-reference.md).
- **The camera is used only while the panel is open.** Closing the panel, or switching **Camera** off, stops it. Tracking runs on your computer; no camera images leave it.
- **The model is a separate download.** Graffitty uses the MediaPipe Hand Landmarker model (Apache-2.0), a 15.5 MB download from `cdn.graffitty.com`. Graffitty checks each file's size and SHA-256 before using it.
- **Remove hand model** in the panel deletes the download. It is kept in `~/.local/share/graffitty/models/hand-gestures/`.

## The hand model

| The panel shows | What to do |
| --- | --- |
| **The hand model is not installed.** with the download size | Click **Download hand model**. |
| **Downloading** with a progress bar | Wait, or click **Cancel**. |
| **The hand model could not be downloaded.** with the reason | Check your connection, then click **Retry**. |
| The camera preview | The model is installed. **Remove hand model** deletes it. |

## What the preview shows

![The camera preview is mirrored. Each fingertip has its own coloured dot and name: thumb red, index finger orange, middle finger yellow, ring finger green, pinky purple. A filled dot is a straight finger, a small dot in a ring is a bent finger, an empty ring is a folded finger. A line joins fingertips that touch. The hand's side and pose are written under it.](../images/hand-gestures/preview.svg)

- The preview is mirrored: your left hand appears on the left.
- Graffitty reads gestures from the five fingertips alone.
- Keep both hands inside the preview, with some light on them.
- The marks on the preview are in English.

## The idea

**Pointing holds something. The other hand works on it.**

- Point with your **left** hand to hold the **workspace**.
- Point with your **right** hand to hold the **selected pane**.
- To start a hold, show that hand's **open palm first**, then point. A hand that comes into view already pointing holds nothing.
- Open your hand to let go.

## Workspace gestures (left hand holds)

### Drag the workspace

![Left hand: show an open palm, then point with the index finger and move. The workspace moves in any direction.](../images/hand-gestures/pan.svg)

Show your left palm, then point and move. The workspace follows your fingertip and stops when you stop. The pane nearest the middle is selected.

### Zoom

![Left hand points. Right hand pinches thumb and index finger together. Moving the hands apart or together zooms the workspace.](../images/hand-gestures/zoom.svg)

Keep pointing with your left hand. Pinch with your right hand: thumb on the index or middle finger. Move your hands apart to zoom in, together to zoom out. Let go of the pinch to drag again.

### Fit everything

![Left hand points. Right hand shows a V with the index and middle fingers. Every pane on the tab comes into view.](../images/hand-gestures/fit-all.svg)

Keep pointing with your left hand. Show a V with your right index and middle fingers. Everything on the tab comes into view. Repeat to go back.

### Fit the selected pane

![Left hand points. Right hand extends the thumb and index finger with the other fingers folded. The selected pane fills the view.](../images/hand-gestures/fit-pane.svg)

Keep pointing with your left hand. Extend your right thumb and index finger, with the other three folded. Repeat to go back.

### Switch session

![Left hand points. Right hand holds three fingers up with the thumb on the pinky and moves quickly away from or toward the left hand. The view switches to the next or previous session.](../images/hand-gestures/session.svg)

Keep pointing with your left hand. Hold three fingers up with your right hand, thumb on the pinky. Move it quickly away from the left hand for the next session, quickly toward it for the previous one. The order is the Sessions panel's, and it wraps at either end.

## Pane gestures (right hand holds)

### Carry the selected pane

![Right hand: show an open palm, then point with the index finger and move. The selected pane moves to a new place.](../images/hand-gestures/move.svg)

Show your right palm, then point and move. The pane shows the same drop previews as a mouse drag. Open your hand to drop it. If the camera loses your hand, the pane is put down where it is after 2 seconds.

### Close a pane

![Right hand carries a pane to the red bin in the bottom-right corner, then opens. The pane closes.](../images/hand-gestures/close.svg)

Carry the pane to the red bin in the bottom-right corner and open your hand. **It closes without asking**, even with a program running. Losing your hand over the bin never closes it.

### Resize the pane

![Right hand points. Left hand pinches thumb and index finger together. Moving the hands apart or together makes the selected pane bigger or smaller.](../images/hand-gestures/resize.svg)

Keep pointing with your right hand. Pinch with your left hand and move your hands apart or together.

### Change the text size

![Right hand points. Left hand holds three fingers up with the thumb on the pinky. Moving the hands apart or together makes text bigger or smaller.](../images/hand-gestures/text-size.svg)

Keep pointing with your right hand. Hold three fingers up with your left hand, thumb on the pinky. Move your hands apart or together.

### Scroll a terminal

![Right hand points. Left hand extends the index finger, the middle finger or both and moves up or down. The selected terminal scrolls.](../images/hand-gestures/scroll.svg)

Keep pointing with your right hand. Extend your left index finger, middle finger or both, and move it down or up. The text follows your hand, so down shows older output. Show your left palm to stop.

## Several windows

### Focus a monitor

![Left hand: show an open palm, then a V with the index and middle fingers, and move it sideways across the preview. Monitor 1, 2 or 3 gets the focus.](../images/hand-gestures/monitor.svg)

This works while [Multi-Monitor](multi-window.md) is on. Show your left palm, then a V with your index and middle fingers. Move it across the preview: with three windows, the left third is Monitor 1, the middle Monitor 2, the right Monitor 3. Open your hand to finish.

### Carry a pane to another window

1. Turn on **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Multi-Monitor** and arrange the numbered squares so their edges touch.
2. Carry the selected pane with your right hand across a touching edge.
3. Open your hand to drop it. The receiving window takes the keyboard focus.

## Panel controls

| Control | What it does |
| --- | --- |
| **Camera** | Turns the camera off or on. Tracking stops with it. |
| **Automatic** and the camera names | Shown when two or more cameras are connected. See [Choose the camera](#choose-the-camera). |
| **Act on gestures** | Off: gestures are still shown in the preview but do nothing. Use it to practise. |
| **Pause in background** | On (default): tracking pauses while another app is in front. |
| **Save recording** | Saves the last 30 seconds of hand positions, with no camera images, to `~/.local/state/graffitty/hand-recordings/`. Attach it when reporting a gesture that did not work. |
| **Remove hand model** | Deletes the downloaded model. |

- **Act on gestures** has no default key. Find it in the command palette, or bind `ToggleGestureActions` in the [keyboard reference](../customize/keyboard-reference.md). `HandGestures` is the **F4** action.
- If the panels are hidden, opening Hand Gestures still starts tracking. Show the panels to see the controls.
- Drag the panel's title to another dock, or pull it out into its own window. Click the title to fold it. Tracking continues while folded.

## Choose the camera

With two or more cameras connected, the panel lists **Automatic** and each camera by its system name. Click one to use it.

- **Automatic** uses the built-in camera first, then an external one. Virtual cameras come last.
- Graffitty remembers your choice. While that camera is not connected, it uses the automatic choice and returns to your camera when you plug it in again.
- The list updates within a few seconds when you plug a camera in or out.
- If the camera in use is unplugged, Graffitty switches to another one. With none left, the panel says **The camera was disconnected.** or **No camera found.**
- Listing cameras does not ask for camera access. The system asks only when a camera starts.

<details>
<summary>The camera does not start</summary>

- **Allow camera access**, then switch **Camera** on again:
    - macOS: System Settings → Privacy & Security → Camera.
    - Windows: Settings → Privacy & security → Camera, and allow desktop apps.
    - Linux: add your user to the `video` group, then sign in again.
- **No camera found:** connect a camera and switch **Camera** on again.
- **Another app is using the camera:** close that app, then switch **Camera** on again.
- **The camera was disconnected:** plug it in, or choose another camera, then switch **Camera** on again.
- **Hand gestures could not start:** click **Remove hand model**, then download it again.

</details>
