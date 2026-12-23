# What each case must show

Each case has two files, `<suite>/<name>.toml` and `<suite>/<name>.md`:

- **TOML:** the goal in one sentence, and the stages.
- **Markdown:** the steps and what must be true after each one.

The script that checks it is `../cases/<suite>/<name>.py`. Run one:

```sh
uv run tests/gpui/e2e/run.py tabs-and-panes/fit-to-pane
```

**Change the description and the script together.** The report page lists
every description that has no script yet.

Android has two suites:

- `android-simulated/`: touch controls in the desktop app.
- `android-runtime/`: the Android app on an emulator or a phone you connect.

A run with simulated input or on an emulator is not a pass on a physical device.

## Judge a run

1. Open `build/gpui-e2e/index.html`. Each run has its checks, video, screenshots and logs.
2. Look at the screenshots a description names. A check on numbers does not replace this.
3. Report steps that the script leaves out as **not run**, never as passed.
