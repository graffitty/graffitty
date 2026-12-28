# Graffitty mobile clients

Build the Android and iOS apps here. Run a Graffitty server on a separate computer.

Android builds target API 36 and support API 28 and later. Both profiles use `com.graffitty.client`. The Java activity
stays in the `com.graffitty.gpui` namespace. Check the installed client's signing
certificate before updating. A debug-signed APK cannot replace a client signed
with a different key. Preserve the installed app and its data if the keys differ.

| Task | Command | Output |
| --- | --- | --- |
| iOS Simulator app | `mise run gpui:ios:build` | `build/gpui-mobile/ios-simulator.noindex/Graffitty.app` |
| iOS device app (unsigned) | `mise run gpui:ios:build -- --device` | `build/gpui-mobile/ios-device.noindex/Graffitty.app` |
| Android APK (arm64, debug-signed) | `mise run gpui:android:build` | `build/gpui-mobile/graffitty-gpui.apk` |

Set `GRAFFITTY_ANDROID_VERSION_CODE` to an increasing integer for successive APK releases, including rebuilds with the same display version. Local builds default to `1`.

Add `--release` for an optimized build. Debug builds need about 3 GB of free
space per target; set `CARGO_PROFILE_DEV_DEBUG=0` to save space.

## Private storage

`graffitty_client_config::config::Dirs::mobile` resolves `config`, `data` and
`state` under iOS Application Support or Android's internal files directory.
The OS cache directory holds downloaded fonts. The server list and remote
views live in `state`. Android packages have separate private storage.

## Run

```sh
xcrun simctl install booted build/gpui-mobile/ios-simulator.noindex/Graffitty.app
xcrun simctl launch booted com.graffitty.client
adb -s emulator-5554 install --no-incremental -r build/gpui-mobile/graffitty-gpui.apk
```

The app opens on the server list shared with the desktop Servers window
(`frontends/gpui/src/servers.rs`, phone layout in `servers/home.rs`), with
a touch logo, server cards, "+ Add server", and
Connection / Settings tabs. Each connected server has its own window; it
slides in from the right over the list, and back out on Android Back or the
iOS `‹` (UI-09; `frontends/gpui/src/remote_swipe.rs`, the shared
`page_transition` spring).

- The whole workspace slides live: terminals, tab bar, docks and floating
  controls. Terminal text paints at its grid plus the slide's element offset
  (`terminal.rs`).
- The list beneath is the live home entity. While a workspace window draws,
  GPUI lends it out, so the list finds that workspace through `Workspaces`
  in `servers.rs` and shows it connected.

### Menus and Back

Phones have no menu bar, so the workspace adds its own navigation
(`frontends/gpui/src/main_menu.rs`; UI-02, UI-05 and UI-09 in
`tests/e2e/controls.md`):

- **`⋯`** pill, at the top left below the tab strip: tap widens it into an
  icon bar: Shell, Edit, View, Sessions, Help (the menus
  `checkpoints.rs` builds) and `⌃` to fold it.
  - An icon opens its menu below it; another icon switches in one tap.
  - Submenus open in place with a **Back** row; menus are at most 320 pt
    wide and scroll.
  - Hold 350 ms to move the pill; its position is saved with the others.
- **Android Back** first closes what is open in the front window: a menu
  level, popup, dialog, palette or rename editor, as Escape would, then folds
  the `⋯` bar. Only then does the workspace slide back to the server list; on the list, Back slides
  the workspace behind it in again. The fork's `mobile::back()` offers the
  window a `gpui::MOBILE_BACK_KEY` press; a listener that stops it keeps the
  window.
- **iOS `‹`**, left of the tab strip's `⌄`, returns to the server list.

At launch the app signs in to every saved server and opens the most recent
one that connects (UI-09 and UI-12 in `tests/e2e/controls.md`; `launch_plan`
in `servers.rs`, `restore_last` in `servers/home.rs`):

- Only passwords remembered in the device vault are used. No remembered
  password: the card says so; tap it to sign in.
- The most recently opened server signs in first. "Connecting…" covers the
  list until its workspace is laid out, then it slides in.
- Slow for 3 s, or failed: the next recent server that is, or first becomes,
  connected opens instead.
- **Touch to start** appears as soon as any server can open, even while others
  sign in, are offline, or "Connecting…" shows. Tapping it ends the wait.
- The most recently opened server is the last workspace that stayed in front for
  a second, whether opened from the list, the Sessions panel or a swipe.
- The others stay behind the list (or the workspace in front).
- A Telegram code: the usual code dialog.
- Disconnect or Remove: the server is no longer reopened.
- Opening the editor first: the server connects but stays behind the list.
- SSH servers wait for a tap, since their password is typed each time.

The four most recent servers' addresses are kept in `remote-views.json`
(`recent_connections`); passwords never are.

Connecting from the list (`entry_on_connect`):

- A connected card does nothing when tapped; **Touch to start** opens it.
- One server signing in leaves the list open; the last saved server to
  connect opens the first one.
- **Connect all** opens the first workspace ready.

The Settings tab has:

- **Font cache** line and **Clear font cache**. Terminals draw with the bundled
  JetBrains Mono until all the server's faces are ready (bundled, cached or
  downloaded with `font_asset`; `frontends/gpui/src/server_fonts.rs`).
  Clearing keeps loaded fonts, so open terminals are unaffected.
- **Client-side dictation**: Gemini or OpenAI with a key kept in the device
  vault (UI-06C; `frontends/gpui/src/client_dictation.rs`). With a key saved,
  the phone streams audio directly to the provider as you speak. Without
  one, the server transcribes over the window's own connection, so a network
  window needs no second sign-in (`frontends/gpui/src/dictation.rs`).
  - The bar shows the live transcript while recording: up to four
    lines, following the end until you scroll back (UI-06S,
    `frontends/gpui/src/dictation/preview.rs`).
  - No usable key (server off or keyless, none on the device): the bar says
    so and, once the microphone is left alone, this dialog opens on the home
    screen with the reason. Closing it returns to the workspace.
  - Hold-to-talk calls: see the table at the top of `dictation.rs`.

### Floating panels

Undocked panels (Agents, Sessions, Resource Monitor, …) float **inside** the
server's window, since only the top window draws (UI-07 to UI-09;
`frontends/gpui/src/dock/inline.rs`):

- Long-press a docked title, then drag away from the edges: the panel floats
  under the finger. Desktops without touch controls still open a window.
- Drag the floating title to move it; tap it to fold. Within 56 pt of an empty
  edge (or over a dock) the dock previews it; let go there to dock it.
- Invisible 16 pt strips on the left, right and bottom edges and both bottom
  corners resize it. The top never resizes.
- It may hang off the screen; 44 pt of its title always stays reachable.
- Its place is saved with the docks, in body points below the tab bar.

<details>
<summary>Requirements</summary>

- rustup (the script uses `~/.cargo/bin/cargo`; Homebrew's Rust has no mobile standard libraries).
- iOS: full Xcode. The script adds the `aarch64-apple-ios(-sim)` target.
- Android: SDK build tools, a platform `android.jar`, NDK 28.1.13356709
  (or `ANDROID_NDK_HOME`), Java for `apksigner`, and `~/.android/debug.keystore`
  (or `GRAFFITTY_GPUI_DEBUG_KEYSTORE`).
- The Android emulator needs about 7.4 GB free to create its data partition.

</details>

<details>
<summary>How it works</summary>

- GPUI is gpui-pre 0.3.12 (`fork/gpui`). The mobile platforms come from
  gpui-mobile (`fork/gpui-mobile`): its event loop, native surface and wgpu
  renderer (`fork/gpui-wgpu`; Vulkan on Android, Metal on iOS). Text uses
  cosmic-text with the system fonts.
- `fork/gpui-mobile/src/screen/` holds Graffitty's screen on that one surface:
  a stack of GPUI windows (the top one draws and gets input), gestures and
  soft-keyboard keystrokes.
  - Every `open_window` adds a window to the stack; Back cycles normal
    windows and closes dialogs.
  - Graffitty's recognizer replaces GPUI's portable one
    (`native_recognizers()` is `GestureKinds::ALL`).
  - Frames are on demand: GPUI asks when a window turns dirty, the screen
    while a fling moves. On iOS, `GraffittySceneDelegate` pauses `CADisplayLink`
    when idle, wakes it via `gpui_ios_set_frame_waker`, clamps `max_fps` to
    the window screen's `maximumFramesPerSecond`, and sets
    `CADisableMinimumFrameDurationOnPhone` in `Info.plist` so ProMotion
    iPhones can reach 120 Hz.
  - The scene stays clear of the system bars: `content_origin` in the wgpu
    renderer's globals moves the vertices past the status bar (and, in
    landscape, the navigation bar); fragment shaders read `scene_position()`.
  - Typing sparks use the plain streak quads there; the macOS ember shader
    (`effects/spark_pass.metal`) and its glyph re-tint are macOS-only.
  - `android_main` ends the process when GPUI stops, so the next launch
    starts afresh.
- iOS launch uses UIKit's scene life cycle, which iOS 27 requires
  ([Apple guide](https://developer.apple.com/documentation/uikit/transitioning-to-the-uikit-scene-based-life-cycle)).
  - `Info.plist` declares one window scene (`UIApplicationSceneManifest`,
    no multiple scenes) whose delegate is `GraffittySceneDelegate`
    (`frontends/gpui/src/mobile/ios_application.m`).
  - `scene:willConnectToSession:` passes the `UIWindowScene` to
    `gpui_ios_scene_will_connect`, which runs GPUI's launch callback. GPUI
    builds its `UIWindow` with `initWithWindowScene:` and reads scale and
    refresh rate from `view.window.screen`.
  - Foreground, active, resign and background come only from the scene
    delegate. At connection time, the app delegate checks the primary window
    scene and installs the GPUI delegate if UIKit restored another one.
    Both entry points share a single display link.
  - If UIKit disconnects the scene, the display link stops; the next
    connected scene takes over the existing GPUI window.
- Android: `fork/gpui-mobile/src/android/graffitty.rs` connects the screen to
  gpui-mobile's NativeActivity loop (`android/jni.rs`) and to
  `GraffittyActivity`.
- iOS typing (IN-11): the view adopts `UITextInput`. Marked text and the open Hangul syllable show
  as GPUI marked text and are sent once final. Hardware arrows, Esc, Tab,
  function keys and Ctrl/Cmd chords go to GPUI as keys, except while text is
  marked; Ctrl+Space stays with iPadOS. With a hardware keyboard the view
  takes focus back within half a second. Autocorrect, capitals and smart
  punctuation are off.
- Android typing goes through a composing editor
  (`frontends/gpui/android/src/com/graffitty/input/TerminalIme.java`), hosted
  by `frontends/gpui/android/src/com/graffitty/gpui/GraffittyActivity.java`.
  Korean syllables and SwiftKey words arrive as composition (marked text);
  the build compiles both into `classes.dex`. Keyboard images and SwiftKey's
  shared Ctrl/Alt/Shift reach the app through `on_android_editor` (`gpui_mobile::android::graffitty`)
  (`frontends/gpui/src/mobile/keyboard_editor.rs`); the Java contract is in
  `fork/gpui-mobile/src/android/graffitty.rs` ("Composing keyboard editor").
- The focused input says what it takes:
  `ElementInputHandler::new(..).kind(TextInputKind::..)`.
  - `Terminal` (terminal panes): the streaming terminal editor.
  - `Text` (the default) and `Password` (server password, SSH answer, API
    key): an ordinary editor. It has no shared modifiers. Passwords get no
    suggestions or learning.
  - Fields keep real marked text (`Field::mark` / `Field::commit`), so `한`
    stays one syllable.
- Android keyboard lifecycle:
  - Dismissing the keyboard closes the editor and clears the preview, so the
    next tap on a terminal reopens it.
  - The floating keyboard button opens or closes the keyboard
    (`_toggle_keyboard`). The key strip shows while the keyboard is up.
  - A new pane, a new field or a Ctrl/Alt change resets the editor
    (`gpui::reset_android_keyboard`).
  - Strip keys, arrows and Ctrl/Alt send the open syllable first.
- `frontends/gpui/src/mobile.rs` is the app: the connect screen, then the
  regular desktop view with touch controls on.
- Android loads a shared library, so the build script compiles the app crate
  as a `cdylib` through a `RUSTC_WRAPPER`.
- The platform code is modeled on
  [gpui-mobile](https://github.com/itsbalamurali/gpui-mobile) (Apache-2.0).

</details>

<details>
<summary>Gestures</summary>

On the workspace, touches go to the shared recognizer (`crates/scene-core/src/touch.rs`,
routed by `frontends/gpui/src/direct_touch.rs`):

| Touch on the workspace | Result |
| --- | --- |
| Tap / double tap | Left click (click count 1, 2); a tap on a terminal raises the keyboard once no second tap follows within 300 ms, so a double tap selects with the keyboard down |
| Lift after a touch selection | Shows a copy pill and accent handles ([UI-15](../../../tests/e2e/controls.md), `frontends/gpui/src/touch_selection.rs`): the translucent pill sits clear of the selection beside the end last moved, copies and clears without the keyboard, and returns 150 ms after a scroll stops; a handle moves its end and scrolls at the top or bottom edge |
| One-finger drag on a terminal | Scrolls it, with momentum after a fling. With View (<img class="menu-icon" src="../../images/menu/eye.svg" alt="" width="18" height="18">) → Terminal Touch Scrolling → Three Fingers (`[touch] scroll_fingers = 3`), or Shift on the strip, it selects instead and leaves the keyboard down |
| Three-finger vertical drag | Scrolls |
| One-finger drag elsewhere | Pans the workspace |
| Pinch | Zooms around the fingers; moving them pans |
| Two-finger parallel drag | Scrolls |
| Long press | Right click (context menu) |
| Three fingers sideways | Next (left) or previous (right) connected server ([GE-07](../../../tests/e2e/gestures.md)) |

Chrome (tab bar, docks, menus) keeps GPUI's own recognizer
(`fork/gpui-mobile/src/screen/gesture.rs`): tap clicks, drag scrolls, long
press then drag drags.

Floating buttons and strip keys act at touch-down, so they read raw contacts
(`frontends/gpui/src/touch.rs`):

| Touch | Result |
| --- | --- |
| Floating button | Owns its finger: the recognizer never sees it |
| Keyboard / text size: tap | Acts on lift |
| Keyboard: slide up 80 px, release | Enter. A track the button's width, with ↵ at its top, fades in after 10 px; the button rides it to cover ↵ and the track turns purple once lifting will send |
| Keyboard / text size / `⋯`: hold 350 ms still | Buzzes and drags the button; moving over 16 px first cancels |
| `⋯`: tap | Widens into the icon bar; on the bar, an icon opens or closes its menu and `⌃` folds it |
| Microphone: press | Starts recording, with a buzz |
| Microphone: release after 350 ms, or a second tap | Types the transcript |
| Microphone: slide up 80 px, release | Types it, then Enter; same track as the keyboard |
| Microphone: slide left 80 px | Cancels; "< Slide to cancel" fades on the way |
| Microphone: double-tap, hold 350 ms | Drags the button (discards that recording) |
| Strip key | Pressed at touch-down; acts on lift inside the key |
| Strip key on a glide | Only stops the glide (`TouchEvent::braking`); no key, arrows included |
| Strip arrow | Sends at touch-down, repeats after 450 ms (80 ms down to 20 ms) |
| Strip: move over 8 px | Slides the strip (the recognizer keeps that finger for the glide); no key. Its left end reaches mid-screen, even when every key fits |

Buzzes come from `Window::haptic` (also for a server card lifting to reorder). Android calls the activity's `gpuiHaptic`
(`View.performHapticFeedback`, no VIBRATE permission); iOS plays a medium
`UIImpactFeedbackGenerator`; desktops do nothing.

Read-only dialog text (Messages, the log and Info dialog, notification
history, graph delivery details) selects by touch
([GE-13](../../../tests/e2e/gestures.md), `frontends/gpui/src/selectable.rs`):

| Touch on dialog text | Result |
| --- | --- |
| Hold still 440 ms | Selects the word under the finger at once |
| Then drag | Extends a word at a time |
| Lift after a hold, or double tap | Selects (double tap) and opens Copy / Select All |
| Copy | Copies the selection, or everything when none is selected |
| Move over 10 px first | Scrolls; no selection |

The hold reads raw contacts beside the chrome recognizer and takes the finger
just before its 450 ms long press, so there is one hold, not two. GPUI has no
native selectable view: there are no system handles or toolbar.

Boxes of several lines and the dictation draft select the same way, with
handles and Cut / Copy / Paste / Select All
(`frontends/gpui/src/touch_field.rs`). Single-line fields are native.


Button positions (UI-03, UI-04, UI-10 in
`tests/e2e/controls.md`):

- **One layout per screen profile**: the oriented device screen size, so
  cover/inner screens × portrait/landscape each keep their own
  (scene-core `floating_profile`). New
  profiles start from the defaults.
  Rotating or folding mid-drag cancels the drag.
- **Saved against the whole screen**, never the area above the keyboard. The
  keyboard only pushes buttons up; closing it returns them home. A drag over
  the keyboard is saved where it was dropped on the full screen.
- **Grouping**: nearby buttons on one edge move together; other groups never
  overlap when space permits. See `scene-core/src/floating_buttons.rs`.
- When the key strip is visible and the viewport is under 220 pt tall,
  Graffitty hides the tab bar and the `⋯` pill to leave room for the terminal.
- Saved by screen profile in the app’s config directory using `touch-buttons.json` as the base name
  when a drag ends. The fork's mobile display reports the whole oriented
  screen (`fork/gpui-mobile/src/screen/window.rs` `display`).

Flings glide the same way everywhere ([GE-09, GE-10, GE-12](../../../tests/e2e/gestures.md)):

- Chrome lists and menus use a copy of `crates/scene-core/src/fling.rs` in
  `gesture/fling.rs`; change both together.
- A touch on a glide stops it and does not click.
- A glide that moves nothing (it hit an end) stops, so the next tap clicks.
  Elastic lists report this with `Window::stop_touch_momentum`; terminals
  stop the workspace recognizer's fling.
- A key press or typed text stops a terminal fling.
- Long in-app context menus scroll inside the window.

Docked panel lists are the exception ([GE-08](../../../tests/e2e/gestures.md)):
a finger resting on one joins a workspace finger as a pinch. The list then
sees that finger canceled, so it neither clicks nor scrolls.

Server switching (`frontends/gpui/src/remote_swipe.rs`) needs two or more
connected servers. Each server is its own window and only the top one draws,
so the outgoing desktop slides alone; on a commit the incoming one settles in
from beside it.

</details>

<details>
<summary>Mouse, trackpad and screen readers</summary>

- **Mouse and trackpad:** hover, wheel, right and middle clicks arrive as
  pointer events, not touches (`fork/gpui-mobile/src/screen/window.rs`).
  Android and iPadOS share that path.
- **TalkBack:** Android asks for names, roles and places through
  `fork/gpui-mobile/src/android/a11y.rs`. Give a new control a `role` and an
  `aria_label`.

</details>
