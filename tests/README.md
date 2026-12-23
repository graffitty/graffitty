# Where tests live

| Location | What it holds |
| --- | --- |
| `tests/e2e/` | Graffitty acceptance specs for keyboard and IME input, modifiers, gestures, floating controls and subtabs and `coverage.md`, the record of what actually passed. Read its README before changing those areas. |
| `tests/gpui/e2e/` | The scenario runner. `specs/` holds the behavioral specs (paired TOML and Markdown), `cases/` the scripts that replay them. Start with its [guide](gpui/e2e/README.md). |
| `tests/conformance/` | Rust conformance crate (a workspace member). |
| `tests/fixtures/`, `tests/native/`, `tests/containers/` | Shared fixture data and PTY fixture programs, native test helpers, and container setups. |

Python tests and E2E drivers are grouped by what they exercise:

| Folder | What it exercises |
| --- | --- |
| `support/` | Shared harness modules: private servers, remote and local clients, graph host. Not tests. |
| `server/` | Session owner, CLI, PTYs, checkpoints, terminal holder, filetree and navigator. |
| `gpui/` | App probes and benchmarks, and unit tests for scripted capture and movies. No window opens. |
| `chromium/` | Chromium/CEF panes, video and the `test_chromium_platform_*` matrices. |
| `agents/`, `graph/` | Provider integrations and hooks; graph nodes and their PTY forms. |
| `android/` | The Android keyboard (IME) runner and its Java fixtures. |
| `native/` | Native C/Objective-C/FFmpeg/CUDA probe unit tests and native test helpers. |
| `platform/{windows,linux,macos}/` | Platform-specific E2E and native API checks. |
| `tools/` | Unit tests for the scripts in the repository's `tools/`. |

The folders are not packages. `uv run tests/run.py [PATTERN] [FOLDER...]`
(`mise run test:python`) discovers each folder with itself as the import root,
so a module imports its siblings by plain name, and a script that needs another
folder adds it to `sys.path` at the top. Module names are unique across folders.

Rust unit and integration tests stay beside their crates (`crates/*/tests`,
`apps/*/src`).
