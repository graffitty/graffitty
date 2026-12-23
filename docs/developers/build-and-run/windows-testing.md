# Test on Windows

Run GUI and live-agent checks from a non-elevated terminal on the logged-in desktop. SSH service sessions do not verify desktop input or GPU behavior.

## Isolate development sessions

Set up a private test environment before launching:

```powershell
$env:PYTHONIOENCODING = 'utf-8'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:GRAFFITTY_TEST_GPUI = "$PWD/target/release/graffitty-gpui.exe"
$env:GRAFFITTY_TEST_CLI = "$PWD/dist/bin/gft.exe"
$env:GRAFFITTY_TEST_SERVER = $env:GRAFFITTY_TEST_CLI
$env:XDG_STATE_HOME = "$PWD/.cache/windows-e2e/state"
$env:PATH = "$PWD/dist/bin;$env:PATH"
Remove-Item Env:CODEX_THREAD_ID -ErrorAction SilentlyContinue
```

- Private state avoids connecting to the installed application's server.
- Remove an inherited Codex thread ID so tests address their own panes.
- If multiple Visual Studio versions are installed, select the supported CMake generator explicitly.
- Stop test-owned processes before replacing their executable; Windows locks running binaries.

### Stage ConPTY

Use the pinned runtime beside `dist/bin/gft.exe`. The inbox ConPTY can lose color queries and mouse-mode requests.

```powershell
@'
import importlib.util
from pathlib import Path
spec = importlib.util.spec_from_file_location("bundle", "packaging/windows/prepare_bundle.py")
bundle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bundle)
bundle.stage_conpty(Path("dist/bin"))
'@ | python -
```

## Run tests

Choose the family that covers your change after private-environment and ConPTY setup.

| Family | Required evidence |
| --- | --- |
| Resource accounting | Native/ConPTY assertions |
| Hooks and shells | Test exit and clean diagnostics; mocks do not certify real providers |
| App scenarios | Runner report and recording |
| Relaunch/shutdown | Both PowerShell versions and cleanup |


### Resource accounting

```powershell
cargo +1.96.0 test --locked --manifest-path crates/platform/resource-monitor/Cargo.toml
cargo test -p terminal-resource-monitor --test windows detached_process_accounts -- --nocapture
```

### Hooks and shells

```powershell
python tests/platform/windows/test_windows_hooks.py
```

The hooks run through `cmd.exe`, PowerShell 5.1 and PowerShell 7 as separate cases.

### App scenarios

Run these from a Mac. The Windows PC builds the test app over SSH and shows nothing
on its desktop. Set it up with
"Windows cases" in `tests/gpui/e2e/README.md`.

```sh
uv run tests/gpui/e2e/windows.py HOST                              # every case
uv run tests/gpui/e2e/windows.py HOST powershell-51 powershell-7   # by name
```

A replay pass covers its assertions, not manual IME or DPI acceptance.

### Relaunch and shutdown

Run PowerShell 5.1 and 7 separately, with fresh evidence paths.

Use fresh evidence directories:

```powershell
python tests/platform/windows/windows_gpui_relaunch_e2e.py --shell powershell.exe --evidence .cache/windows-e2e/relaunch-ps51
python tests/platform/windows/windows_gpui_relaunch_e2e.py --shell pwsh.exe --evidence .cache/windows-e2e/relaunch-ps7

$env:GRAFFITTY_TEST_SHELL = 'powershell.exe'
python tests/server/test_last_session_shutdown.py -v
$env:GRAFFITTY_TEST_SHELL = 'pwsh.exe'
python tests/server/test_last_session_shutdown.py -v
Remove-Item Env:GRAFFITTY_TEST_SHELL
```

Idle shells close without a dialog; live jobs or unknown process state require confirmation.

### Restart and upgrade

```powershell
python tests/platform/windows/windows_terminal_holder.py
python tests/platform/windows/windows_installer_upgrade.py --setup <setup.exe> --directory <empty folder>
```

- The first runs headless: a program must survive a server restart and the installer steps.
- The second covers the Inno Setup installer, which releases do not publish, and needs the desktop. Setup registers what it installs: use an installer built with its own `AppId`, or a machine without Graffitty.
- The published install path is `packaging/install.ps1`; `packaging/windows/test_install.ps1` covers it with mocks.
- Redirect their output to files when starting them over SSH; a server keeps inherited pipes open.

## Known runtime issues

| Runtime | Issue | Required action |
| --- | --- | --- |
| PowerShell 7.6.6 | Korean update banner can crash before the prompt | For affected tests, set `POWERSHELL_UPDATECHECK=Off` and record it; `-NoLogo` also avoids the banner |

Unicode injection does not verify native IME behavior.

## Recordings

- Run from the same non-elevated desktop environment.
- Use a fresh output directory and review encoded footage.
- Keep transcripts and credentials separate.

See [record a video](../../everyday-use/recording-videos.md) and [scripted agents](../automation-and-extensions/agent-playback.md).
