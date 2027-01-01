# Native Windows acceptance

These cases supplement the shared functional suites on the Windows desktop.
They require every Windows frontend; another platform reports NOT_APPLICABLE,
and a missing Windows adapter remains BLOCKED. PowerShell 5.1 and PowerShell 7
have separate procedures and evidence, even when the application build is the
same. PowerShell 7 is the main demo shell.

| Case | Windows-specific requirement |
| --- | --- |
| powershell-51 | Windows PowerShell 5.1 startup, Unicode, cwd, filetree, input and hooks |
| powershell-7 | PowerShell 7 startup, Unicode, cwd, filetree, input and hooks |
| conpty-interactive | Loaded ConPTY 1.25, terminal queries, mouse modes, image detection and node keys |
| chromium-native | Verified D3D12 frames, tab lifetime, native window focus and return to embedded presentation |
| pane-titles | Working-directory and application titles in normal PowerShell 5.1/7 panes, with integration on/off |
| elevated-pane-titles | The same title matrix under an explicitly elevated Windows token; localized Administrator prefixes never replace the cwd |
| korean-ime-dpi | Physical Korean IME, 150% DPI, native focus, window movement and Chromium presentation |
| typing-zoom-rows | Rows drawn without a terminal picture of their own keep their spacing during a zoom |
| typing-tilt-rows | The same rows keep their spacing and light while the 3D page leans |

Run them on a Windows PC from this computer:

```sh
uv run tests/gpui/e2e/windows.py HOST                 # every case
uv run tests/gpui/e2e/windows.py HOST powershell-7    # one case
```

[Windows cases](../../README.md#windows-cases) lists what the PC needs. The top of each
script in [`cases/windows/`](../../cases/windows/) says what it does not cover. Two cases have
no description here: `close-one-of-two-sessions` and `restore-npm-agent`.

- **Do by hand:** a physical keyboard with the Korean input method, a display that really
  scales by 150 %, and a real mouse wheel.
- **Report a step nobody ran as INCOMPLETE.** Keep PASS, FAIL, BLOCKED and NOT_APPLICABLE
  separate.
- `elevated-pane-titles` uses the administrator rights of the SSH login; it never asks for
  them.
- Ctrl+D does not end a Windows console. Close a pane, a tab or run `exit` instead.

Use the environment and ConPTY staging instructions in
[Windows development](../../../../../docs/developers/build-and-run/windows-build.md).
