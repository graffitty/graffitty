# Graffitty acceptance tests

Use these scenarios to check Graffitty input and workspace behavior on the
platforms named in each test. Record results in [coverage.md](coverage.md).
Keep the scenarios current when changing related behavior.

## Specifications

| File | Coverage |
| --- | --- |
| [input.md](input.md) | IME composition, SwiftKey toolbar, Enter, deletion, keys, modifier-click, lag |
| [gestures.md](gestures.md) | Scroll and pinch ownership, workspace navigation, menu and terminal gestures, hand gestures (experimental) |
| [controls.md](controls.md) | Compact key strip, floating placement, keyboard cycles, drag, popups |
| [displays.md](displays.md) | Subtabs, independent windows and camera state on Android, DeX and desktop |
| [coverage.md](coverage.md) | Existing test entry points, evidence requirements, outstanding validation |

Each scenario has a stable ID. Record results against those IDs with the tested
commit/build, device/OS, host, keyboard, and relevant settings. Do not equate a
unit test, screenshot, successful build, or install with an E2E pass.

## Android input

- Check that taps produce one keypress under latency.
- Distinguish scrolling from pinch zoom without a separate mode button.
- Verify Ctrl, Alt and Shift reach both keyboard and pointer actions.
  The on-screen key strip excludes Cmd regardless of the server OS.

## Test fixtures and privacy

Use a dedicated editable document, scratch terminal/PTY event logger, and browser
DOM-event fixture. Never test destructive shortcuts against the user's live work.
Include a phone and a second device with different display geometry (tablet/foldable
where available); one phone passing does not establish layout correctness elsewhere.
Test SwiftKey Polyglot in both normal and Programming Mode.

Configure device addresses, pairing credentials, and evidence paths through local
environment/configuration, not committed files. Never commit passwords, pairing
PINs, device/host names, IPs, MagicDNS names, private paths, screenshots of personal
work, or permission databases. Use disposable latency/fault-injection fixtures and
restore network settings afterward.

Keep device PINs and macOS permission consent intact.
