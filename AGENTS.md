# Development policy

## No backward compatibility (pre-release)

Graffitty is unreleased. Keep only the current form.

Do:

- Rename/move/remove directly; update callers, docs, tests together.
- Keep one current schema per boundary (protocols, IPC, persisted JSON).
- Update producers, consumers, fixtures, docs in the same change.
- Reject obsolete forms.
- Keep Graffitty-owned schema versions at v1; edit the schema in place.
- Keep version checks, auth, validation, real platform capabilities.
- Put external standards / provider APIs in adapters (not "compat").

Don't:

- Add aliases, legacy entry points, deprecation shims.
- Guess which schema generation input uses.
- Bump versions or write migrations for unreleased formats.
- Treat optional app data as a legacy schema.

**Remove the terminal effects upgrade on 2027-01-22.** From 2026-12-22
through 2027-01-21, both clients convert the old top-level
`[terminal.effects]` subtree to `[effects.terminal]` on loading client
TOML files and `remembered.toml`. Keep explicit new values at each leaf.
Write only the current form. Preserve unrelated settings and use the
converted values in memory if the file is read-only.

On or after 2027-01-22, remove `crates/client-config/src/terminal_effects_upgrade.rs`,
its module declaration, upgrade-only dependencies, tests, documentation
and this note. Restore plain file reads in `config.rs` and `remembered.rs`.
Keep the new schema, validation and normal round-trip tests. Do not
restore the old keys or add a second schema.

**Windows installer upgrade exception.** Accept an existing standalone
`%LOCALAPPDATA%\Programs\Graffitty` directory with Graffitty.exe and
tools\gft.exe once. Preserve it when switching to versioned releases under
`%USERPROFILE%\.graffitty\packages\standalone\releases`. Keep the original
launch path and standalone\current as junctions. Never replace an unrelated
directory or redirect a foreign junction. Recover an interrupted parked
upgrade even without a new handoff request. Keep user data and live holders.
This exception covers the installer layout only.

**Closing old Windows windows during an update ends 2027-01-28.** From
2026-12-28 through 2027-01-27, `packaging/install.ps1` may run
`gft internal update prepare` of the installed version. Windows of 0.0.15 and
earlier work in the fixed installation folder, so Windows refuses to move it.
Do this only when the move fails, the folder is not yet a junction, a session
server runs and `GRAFFITTY_HANDOFF` is not `0`. Keep the terminals, reopen the
windows, and restore the old version if the update still fails. Those releases
record their windows as `GraffittyRuntime.exe`, so `gft internal update finish`
opens `Graffitty.exe` instead.

On or after 2027-01-28, remove `Switch-GraffittyRelease` from `install.ps1` and
call `Set-GraffittyRelease` directly. Remove the `GraffittyRuntime.exe` name from
`apps/cli/src/update.rs`, the `migrate-old-fixed-window` tests and this exception. Keep the installer layout exception above.

**Pane expansion has a one-month server upgrade grace period.** From
2026-12-21 until 2027-01-21, keep the client's Graffitty 0.0.16 minimum
server version notice for Expand pane to Main View. A 0.0.15 server can
acknowledge the edit while only changing focus. Check the returned layout
before reporting success. Keep other controls usable during the upgrade.
Do not add a second protocol or simulate expansion locally.

On or after 2027-01-21, remove the temporary 0.0.16-specific guidance,
its translations and this exception. Keep the layout check and report a
failed expansion when the server does not apply it.

**Remove the mobile directory import on 2027-01-17.** From 2026-12-17, GPUI on
Android and iOS may import missing config, data and state files once at startup
from the previous private GPUI folders and the iOS Documents folders.
Keep existing destination files and the originals. Never import caches.
Use a completion marker only. The removal date is a maintenance instruction.
On or after 2027-01-17, remove `frontends/gpui/src/mobile_import.rs`, its
module declaration, startup call, import tests and this exception. Keep the
native platform directories and their tests.

**Checkpoint shell exception expires 2027-01-13.** From 2026-12-13, write each
pane’s interactive shell into every new v1 checkpoint. Restore trusted local
history with the saved shell. For one month, accept a v1 checkpoint missing
the pane’s `shell` field and use the restoring server’s effective default.
On or after 2027-01-13, require the field in checkpoint validation and remove
the missing-field fallback and its tests. Preserve imported-checkpoint
restrictions on launching programs.

**Remote panes get a one-month upgrade period.** It starts on the release date
of the first version with remote panes. Write both dates into this note in that
release's PR. Design: `docs/developers/internals/remote-panes.md`.
For that month, accept the earlier form at each boundary:

- A server without the remote-pane handshake feature stays connected. Refuse
  only remote-pane actions on it, and name the server and its minimum version.
- A graph event without `source_server`, `target_server` and `same_host` came
  from the same host.
- A message header without the `local` or `remote:` tag is local.
- A `workspace_state` pane, graph node or v1 checkpoint pane without an owner
  reference belongs to the home server.

Write only the current form. Do not add a second protocol or relay for an older
server. When the month ends, require the fields and the handshake feature, and
remove these fallbacks, their tests, translations and this note.

**Remove the `--of` flag on 2027-02-01.** From 2027-01-01 through 2027-01-31,
`gft pane run`, `pane place`, `chromium new` and `graph spawn` accept the
earlier `--side right --of t3` as well as `--side right:t3`. Keep `--of` out of
help, skills and docs, and reject a pane named both ways.

On or after 2027-02-01, remove the `of` field from `Placement` in
`apps/cli/src/options.rs`, its two tests and this note. Keep the `of` key in
the `terminal.run`, `pane.place` and `graph.spawn` RPC parameters.

One format per boundary:

| Boundary | Rule |
| --- | --- |
| CLI / SDK workspace RPC | One JSON envelope: version, method, object params. |
| Frontend / session server | One protocol version, shared JSON/binary defs. |
| Workspace topology | One `workspace_state`; no old layout projection. |
| Terminal replication | One scene transaction format; no row-frame / VT-stream mode. |
| Graph nodes / adapters | One event/ack schema across SDKs; custom payload opaque. |
| Agent lifecycle hooks | Normalize provider events once into `agent.event`. |
| Agent worker IPC | One request/result format; no op aliases. |
| Browser control | CDP / `Graffitty.*` only; no file mailbox. |
| Browser frames | Shared metadata; GPU/codec/platform caps explicit. |
| Secret worker | One private request/result contract. |
| Saved sessions | One validated schema; no migrations. |

## Android input and floating controls

Apply these checks to Graffitty keyboard and IME input, modifier bars, mouse
and touch gestures, and floating controls.

Do:

- Read `tests/e2e/README.md` + linked scenario specs first.
- Update those specs with the code.
- Reuse the existing E2E harness.
- Follow `tests/e2e/coverage.md` for entry points and evidence.
- Record only what actually passed.

Don't:

- Call a build, unit test, simulated touch, or install a physical-device E2E pass.
- Commit device addresses, credentials, permission DBs, private artifacts.

## Frontend ownership

**GPUI is the primary frontend for desktop and mobile.** Implement new features
in the shared core and GPUI. Starting with **0.0.16**, ship GPUI as **Graffitty**
on every platform. Use the plain product name for the app, launcher, menus,
installer, store listing and documentation. Keep renderer names internal.

## Shared Rust core

- Implement shared behavior once in framework-independent Rust crates under `crates/`.
- Keep workspace state, commands, layout, camera and projection math, graph routing and animation timing in the core. Use plain Rust inputs and outputs. Core crates must build and run their tests without GPUI or a GPU.
- Keep dependencies pointing from frontend adapters to the core. Convert framework events and types at the boundary. Keep widgets, drawing, GPU resources and platform integration in the adapters.
- Test shared behavior in Rust, and verify that GPUI behaves the same.

When changing core dependencies, check the full tree for UI or renderer dependencies.

```sh
cargo tree --locked -p graffitty-client-core -p graffitty-scene-core \
  -p graffitty-terminal-core -p graffitty-workspace-core
```

## External worlds

**Bistro is currently the only official world.** Offer Install for Bistro
and Remove once installed. Reserve ZIP and HTTPS imports for personal worlds.
Read the world ID and display name from `world.json` in the archive's single
root folder. Never ask for an ID or infer it from the folder name.

**Private worlds.** Respect licenses that limit a world to
internal use. Never mention it in code or in the app, including identifiers,
comments, tests, examples, settings, menus, catalogs, downloads and build
scripts. Never bundle its assets, publish its links or list it in store
materials. Personal worlds must work through the generic import path without
any named exceptions.

Only internal demo videos may name or show this world. Mark each such video
“Internal demo only. Not for public release due to the model license.”
Keep these videos out of public releases and promotional materials.

Keep the Bistro world in the separate `bistro-world` repository. Keep its
source assets, generated scenery, meshes, textures, and world packs out of
Graffitty Git and DVC.

The Bistro catalog stores only its published world.json URL as its download
source. Fetch and cache the thumbnail for offline use. Keep the local image
and manifest in the world ZIP. Never bundle Bistro assets in the app.
A clean build must work without a Bistro checkout or installed pack.

## Installing

Keep one installed copy. Replace the app in place.

Use these identities for 0.0.16 onward. Use `com.graffitty.app` for desktop
app identity and `com.graffitty.client` for mobile. Keep install paths stable
for self-update. Keep the Windows installer GUID separate from its AppUserModelID.

| Platform | Graffitty |
| --- | --- |
| macOS | `/Applications/Graffitty.app` · `com.graffitty.app` |
| Windows | `%LOCALAPPDATA%\Programs\Graffitty` |
| Linux | `graffitty` |
| iOS and Android | `com.graffitty.client` |

Do not use a GPUI-specific bundle or application ID. Change package metadata,
signing checks, updater targets, notification helpers, launch commands and
tests together. Verify the identity before replacing the app. Preserve user
data and live sessions.

**Use release builds for GPUI installs, user previews and benchmarks.**
Build desktop GPUI with `cargo build --release -p graffitty-gpui --bin graffitty-gpui`.
Add `--features macos-wgpu` for the Mac wgpu renderer. On Android set
`GRAFFITTY_BUILD_VERSION` and `GRAFFITTY_ANDROID_VERSION_CODE` per
`docs/developers/build-and-run/gpui-mobile.md` before running
`mise run gpui:android:build --release` and install with
`adb -s <device> install --no-incremental -r build/gpui-mobile/graffitty-gpui.apk`.
Keep debug builds confined to development tests. After installation, launch
the installed app and verify its running executable path and build profile.

Do:

- macOS: package outside the repo (Spotlight indexes `dist/`).
- macOS: run `lsregister -u` on the staged copy before moving it in.
- macOS: restart the server after installing (below). A stale server rejects new holders, so no pane or session can be created.
- Android: always use the full transfer (`--no-incremental`). Incremental installation has returned success before a loader failure removed the app and its data.

Don't:

- Keep backups or duplicate installations.

## Building a release

Recipes for every platform: `docs/developers/build-and-run/packaging.md`.

Do:

- Set the app version in the package metadata listed there.
- Build every platform with `GRAFFITTY_BUILD_VERSION=<version>`; otherwise the app reports the last tag plus commits.
- iOS: use the unsigned GPUI device release.

## Restarting

Do:

- `gft checkpoint save --tag auto` first for an automated restart.
- Restart with `gft server restart` (also after installing a new binary).
- Verify restart succeeded and sessions survived.
- If it fails/unsupported: report and ask before any session-closing restart.
- Frontend restart is separate: check its shutdown behavior first.

Don't:

- Kill the server or quit the app instead.
- Assume quitting the GUI keeps server/terminals alive.
- Treat a checkpoint as a substitute for live processes.

## Graph wire styles

A wire's pattern tells the user whether delivery is automatic. Full rules and
the wire-pattern logic live in `docs/developers/automation-and-extensions/agent-graph.md`.

| Pattern | Meaning | Examples |
| --- | --- | --- |
| Solid | Guaranteed: the node itself emits when its condition holds. A false condition that does not fire is still solid; it fires every time it is true. | Turn completed, Manual Prompt, SystemOne routing outputs, Parallel's Combined output |
| Dashed | Agent decision: delivery depends on an agent choosing to act. Even if the user instructed the agent with a condition, it is not guaranteed; it relies on the agent's judgment and memory. | Read, agent-controlled Send |
| Dotted | Inactive: the connection cannot act right now. Overrides solid and dashed, even an explicit `line_style`. | Muted or expired connections |

Do:

- Advertise `line_style: "solid"` on outputs the node emits automatically.
- Use `"dashed"` (or omit it, for the host's default) when a later agent decision is required.
- Keep `line_style` a visual hint only; it never changes delivery mode or permissions.
- Use the same colors and patterns for dragging/reconnect previews as for finished wires.

Don't:

- Accept `"dotted"` as a `line_style`; dotted is reserved for muted/expired wires.
- Decide the pattern from a port's display name; use port metadata.

## Documentation scope

- Document the GPUI behavior and controls under the name **Graffitty**.
- Do not document experimental frontends or present them as user options.
- Put the menu icon after the menu name in every Graffitty menu path in `docs/` and `README.md`: `**View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World → Install…**`. Icons for Shell, Edit, View, Sessions, Help and the mobile Settings tab are in `docs/images/menu/`. README uses the `-github` copy.

## Localize UI

- Every UI string needs all language translations.

## Write for ADHD readers

PR descriptions, docs, docstrings, code comments, reports and generated pages lead with the result or next action, keep sections short, and put details behind links or folds ([guide](https://github.com/ayghri/i-have-adhd/blob/main/skills/i-have-adhd/SKILL.md)).

## Changelog

`docs/CHANGELOG.md` follows the [kiyoon/changelog-action](https://github.com/kiyoon/changelog-action) format.

Do:

- Title PRs as Conventional Commits: `fix: …`, `feat: …`, `fix(scope): …`.
- Add the PR's own entry in the same PR: its title under the release's `## [vX.Y.Z] - YYYY-MM-DD` section and matching type heading (`### :sparkles: New Features`, `### :bug: Bug Fixes`, …), linked to the PR.
- Entry form: `- **scope**: subject ([#N](https://github.com/graffitty/graffitty/pull/N)).` (omit `**scope**:` when the title has none).

Don't:

- Edit the header or rewrite past releases' entries.

## No personal info in the repo

OK:

- Author name (Kiyoon Kim in LICENSE, `kiyoon/plugin-name.nvim` URLs)
- Demo paths like `/Users/Shared/gft/demo`

Not OK:

- Hostnames, SSH, IP addresses
- Claude/Codex subscriptions, session paths
- Paths outside the repo (external/network drives)
