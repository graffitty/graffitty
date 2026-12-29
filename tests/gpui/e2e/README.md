# GPUI end-to-end tests without a window

Run them while you work. The app draws offscreen: no window, focus change, sound or clipboard use.

```sh
mise run gpui:e2e:build                    # after changing the app
mise run gpui:e2e                          # every case
mise run gpui:e2e tabs-and-panes           # a suite
mise run gpui:e2e tab-reorder command-line # cases by name
open build/gpui-e2e/index.html             # videos, checks and failures
```

Needs macOS and FFmpeg with SVT-AV1. Windows cases run [on a Windows PC](#windows-cases).

## Write a case

Add `cases/<suite>/<name>.py`, using the suite and name of its spec in
`tests/gpui/e2e/specs/`. No rebuild is needed.

```python
SETUP = {"client": '[window]\nnative_tabs = false\n'}  # Optional: client TOML, server_config, args


def play(t):
    t.say("Split the terminal")                 # Shown in the video
    first = t.state()["pane"]
    t.header(first, "split_right")              # Hover the header, click its button
    t.wait(lambda: len(t.tab_panes()) == 2, "A second pane opens")
    t.settle()                                  # Wait until nothing moves
    t.run("echo hi-$((1+1))", expect="hi-2")
    t.check(t.pid(first), "The first shell still runs")
```

`harness.py` lists every helper. The ones used most:

| Need | Use |
| --- | --- |
| Find or click a painted element | `t.find("tab-3")`, `t.click("terminal-surface-1")`, `t.has(...)`, `t.elements()` |
| Click a button a script draws | `t.header(pane, "split_right")`, `t.button("script-panel-1", key)` |
| Pointer | `move`, `press`, `release`, `drag`, `scroll`, `pinch`, `double_click` |
| Drop files from another app | `t.drop_files([path], target)` |
| Fingers | `tap`, `swipe`, `spread` with `SETUP = {"args": ["--touch-controls"]}` |
| Keyboard | `keys("cmd+t")`, `type("text")`, `action("NewPaneRight")` |
| Judge an animation | `with t.slow_motion():` runs tab switches, session flights and camera glides 5 times slower |
| Browser panes | `address(pane)` gives `c1`; `number("c1")` gives the pane's number. Serve pages from an HTML file |
| What the app shows | `state()`, `text(pane)`, `titles()`, `order()`, `tab_panes()`, `windows()`, `capture()` |

A case that needs more than four minutes sets its own limit, such as `TIMEOUT = 400`.

Pointer helpers send logical GPUI buttons by default. To test physical
Control-left presses on Mac, set `"macos_control_click": True` in `SETUP`.
This maps the press, motion and release through the macOS adapter. It still
bypasses AppKit.

## Rules

- **Wait, then check.** Use `wait` for a result. Never sleep to give the app time.
- **Check what a person sees.** Prefer painted elements, terminal text and pixels to internal state.
- **Check everything the case's description asks for** (`specs/<suite>/<name>.md`). Change the two together.
- **Never weaken a check to make it pass.** A failing check is an app bug or a wrong script: find out which.

## Found an app bug

1. Keep the failing run: `mise run gpui:e2e NAME --save-before "What was wrong"`.
2. Fix the app, then `mise run gpui:e2e:build`.
3. Run the case again. The report's **Before/after** tab shows both videos.

## Browser and Bistro cases

- **Browser panes:** the build also makes a Chromium host that cannot open windows. It needs the CEF files (`dvc pull assets.dvc`); without them, browser cases fail.
- **Bistro:** `t.open_bistro()` uses the newest pack in `../bistro-world/release`, or the ZIP in `GRAFFITTY_BISTRO_PACK`.

## Cases with real agents

`agent-graph/claude`, `codex-daemon`, `codex-local` and `cross` ask real models for 3 to 7 one-word answers.
They need Claude Code and Codex installed, and a signed-in folder for each agent a case uses:

```sh
export GRAFFITTY_E2E_CLAUDE_CONFIG=~/.claude   # A Claude Code settings folder
export GRAFFITTY_E2E_CODEX_HOME=~/.codex       # A Codex home
mise run gpui:e2e agent-graph/claude agent-graph/cross
```

- Without them, these cases fail and say that they need a signed-in agent.
- **Your folders are only read.** Each case makes private ones and borrows the access token, never what renews it.
  If the token is about to expire, the case asks you to use that agent once first.
- The agents run in an empty folder without tools. They use the cheapest models, set in `cases/agent-graph/_agents.py`.
- A case fails if an account's e-mail or plan shows in a terminal. Delete that run's video.
- Codex may show how much of its usage limit is left. Check its videos before you share them.

## Android cases

Cases in `cases/android-runtime/` run the Android app on private emulators that show no window.
A connected phone is used only when you name it with `--adb`.

```sh
mise run gpui:e2e:build-android            # after changing the app
mise run gpui:e2e android-runtime          # two emulators at once; --phones 1 for less memory
```

They need the Android SDK with its emulator and `system-images;android-36;google_apis;arm64-v8a`.
The first run creates the emulators. They stay open for the next run;
close them with `adb -s emulator-5580 emu kill` (and 5582).

### A connected phone

1. On the phone, open **Settings › About phone** and tap **Build number** seven times. Some phones keep it under **Software information**.
2. In **Developer options**, turn on **USB debugging**, connect the cable and accept this computer.
   Without a cable, turn on **Wireless debugging**, then run `adb pair ADDRESS:PORT` and `adb connect ADDRESS:PORT` with what it shows.
3. Copy the phone's serial from `adb devices`, unlock the phone and run:

```sh
mise run gpui:e2e android-runtime --adb SERIAL
```

- It needs no root. The phone needs Gboard; cases that type Korean need Korean added to it.
- The cases use the phone's screen, so leave it alone while they run. Videos show whatever is on it.
- Your keyboard and rotation settings come back after each case.
- Over a slow wireless link a case takes several times longer: name the cases you need, not the whole suite.
- Results appear under **android-phone** in the report. `EMULATOR_ONLY` cases, such as those that lock the phone, are skipped.
- Remove the test app afterwards: `adb -s SERIAL uninstall com.graffitty.client.e2e`.

`t` is a `Phone` (`phone.py`), a `Test` with these differences:

| Need | Use |
| --- | --- |
| Fingers, through Android | `tap`, `swipe`, `spread`, `touch(phase, x, y, finger)`; `click` taps too |
| Type | `type("text")`, or `tap_key("a")` on the on-screen keyboard; `keyboard()` says if it shows |
| Android keys | `key("HOME")`, `key("BACK")`, `key("CTRL_LEFT", "A")` |
| A USB keyboard | `with t.usb_keyboard() as keys: keys.press("LEFTCTRL", "A")` |
| A USB mouse | `with t.usb_mouse() as mouse: mouse.move("add-server"); mouse.click("right"); mouse.wheel(-1)` |
| The display | `rotate(1)`, `capture()` (the app's part), `picture()` (all of it) |
| The system | `shell("dumpsys", …)` and `adb(…)` from `phone` |
| Stay at the server list | `SETUP = {"connect": False}`, then `t.sign_in()` |

`t.keys("ctrl+a")` and `t.action(…)` still go straight to the app.

## Windows cases

Cases in `cases/windows/` run on a Windows PC over SSH. Nothing appears on its desktop, so its owner can keep working.

```sh
uv run tests/gpui/e2e/windows.py HOST               # send the source, build and run
uv run tests/gpui/e2e/windows.py HOST pane-titles   # cases by name
uv run tests/gpui/e2e/windows.py HOST --no-build    # after editing only a case
```

- Results and videos come back to this Mac's report, under **windows**.
- Everything stays in `project/graffitty-e2e` of the PC's home folder, or the folder given with `--folder`.
- The SSH login needs administrator rights: `elevated-pane-titles` uses them, and `pane-titles` drops them.
- The PC needs uv, Rust, the MSVC build tools, PowerShell 7, Neovim, and FFmpeg with SVT-AV1.
- **`env.ps1`** in that folder runs first. Set there what the PC does not have by default:

| Need | Set |
| --- | --- |
| Zig 0.17.1 and CMake | `PATH` |
| MSYS2 with MinGW `pkgconf` | `MSYS2_ROOT` |
| Chromium cases | `GRAFFITTY_CEF_SDK`, and `fork/cef/artifacts/windows-x64/` in its `src` folder |

**How it stays hidden:** a case runs on a window station of its own, which Windows never displays.
The app has real windows there, with their own clipboard. The test build refuses to start anywhere else.
Browser cases use `backend = "alloy"`: the default Chrome pages need a display to draw.

## What this does not prove

Real focus, native window dragging, input methods and physical devices need their own tests.
A pass on the Mac or an emulator is not a physical-device pass. Touches on a connected phone are simulated too.
