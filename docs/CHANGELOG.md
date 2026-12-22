# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [v0.0.16] - 2026-12-11
### :sparkles: New Features
- rewrite in Rust, Lua world scripting and custom worlds on mobile ([#19](https://github.com/graffitty/graffitty/pull/19)).
- **touch**: add teardrop selection handles and floating action pill (`Cut`, `Copy`, `Paste`, `Select All`) across text fields (`SelectableText` / Messages panel, `TextEdit`, `LineEdit`, and embedded dialogs), keeping `Copy` available after `Select All` while keeping terminal selection without `Select All`.
- **filetree**: bundle `chaoren/vim-wordmotion` in the built-in filetree Neovim runtime with `<space>` as `wordmotion_prefix`.
- **sessions**: rename `All Sessions…` to `Open Sessions Panel` / `Close Sessions Panel` based on open state across all locales and make the menu item and `AllSessions` action toggle the panel closed as well as open.
- **command-line**: auto-select the top fuzzy match so pressing `Enter` runs it directly instead of blocking behind the `Only fuzzy matches: Tab to choose` gate.
- **checkpoints**: show session, tab, and pane counts plus the saved checkpoint file path in the confirmation dialog (localized across all languages) and remove the dangerous `Save checkpoint and quit` action and menu entry.
- **copy-mode**: match Korean Hangul syllables and jamo in `s` (flash) search using two-set (2-beolsik) Latin keys as well as direct Hangul input (for example, `sgks` matches `한` and `sgk` matches both `하` and `한`), while reserving mid-syllable and next-syllable continuations from jump labels and supporting compound vowels/finals, smartcase tense consonants, and NFD Hangul.
- **engine**: upgrade all platforms (dev, macOS, Linux, Windows, Android, and iOS) to Godot `4.8-stable`, refreshing the Linux Wayland frame and IME patches, unifying engine pinning on `mise.toml`, updating macOS (`godot_macos_release.arm64`), Android (`com.godot.game.app.GodotApplication` template hook and 2-part version parsing), and iOS (`SplashImage_*.imageset` launch storyboard matching) packagers, and removing the obsolete Godot 4.7 macOS `0.03` trackpad pan-gesture scaling workarounds now that Godot 4.8 delivers native scroll pixels directly.
- **ui**: match GPUI's floating `⋯` menu (`MobileMenu`) open and close motion by keeping the 0.24 s cubic-out pill width transition paired with GPUI's 0.20 s cubic-out (12%, max 8 pt) position overshoot and 0.14 s sine in-out settle home.

### :bug: Bug Fixes
- **mobile**: fix `Invalid access to property or key 'url'` on `FederatedConnection` when dragging panes or tabs over the Sessions panel on iOS and Android.
- **mobile**: support dragging tabs and panes onto Sessions panel rows on touch devices, including hover-opening the destination session so drags can land directly in its tab bar or canvas.
- **sessions**: match source and destination sessions by both `$id` and name so dragging a pane onto its own session splits cleanly into a local tab instead of failing with `Source and destination sessions are identical`.
- **checkpoints**: save every session on the local server from the desktop menu (overlaying open local windows' geometry, world, and camera) instead of only saving the currently presented window.
- **checkpoints**: restore each pane with its saved shell, including the exact PowerShell executable on Windows. For one month, checkpoints missing the shell use the restoring server’s default ([#18](https://github.com/graffitty/graffitty/issues/18)).
- **worlds**: initialize empty multi-monitor subtab windows on a resting 3D wall so the camera frames properly on startup, drag previews project immediately, the empty-slot outline renders in the foreground ink pass above 3D scenery, and zooming updates smoothly per frame instead of stepping.
- **worlds**: follow session switches across every multi-monitor window by coordinating slot layout before completing the transition and playing the same 3D world flight for both populated and empty windows.
- **worlds**: render the Main View outline analytically in 3D tab-transition shaders (with subpixel `fwidth` anti-aliasing, zero `SubViewport` capture pressure, and strictly increasing render priorities and depth bias across Main View border, selection glow, wires, and panes so depth-writing overlays never Z-cull the Main View border) and rasterize selection glows at canvas DPI.
- **worlds**: hold the departing camera throughout `_goto`, start navigation before binding departing transition layers and preparing the ink frame, mark arriving depth layers before binding, keep foreground ink active during the live handoff wait, and cancel any running inspection tween on tab navigation restore so tab switches no longer flash a 1-frame full-pane jump cut before animating.
- **ui**: preserve canonical built-in menu and submenu order when merging `[[menu.items]]` from `client.toml` by replacing matching built-ins in place and appending new entries afterward, instead of letting configured items pull `View` or custom submenus ahead of `Shell` and built-in items.
- **touch**: consume touch lift and its paired emulated mouse release after a hold-selection on editable `TextEdit` fields so Godot 4.8 does not clear the newly selected word.
- **android**: run `check_scripts.gd` against the staged Android project before exporting so GDScript parse errors abort APK packaging instead of producing a crashing build.
- **ui**: load the floating swipe-up `enter.svg` icon (`SlideTrack`) and password field `eye.svg` / `eye-off.svg` icons (`SecretInput`) through `PaneIcons` (`DPITexture`) instead of 1× VRAM-compressed raster imports so they render crisply on HiDPI mobile screens.
- **macos**: route native application Quit (`Cmd+Q` / `Quit Graffitty`) through a dedicated application-wide `TerminalApplication.request_quit()` transaction via a narrow `GodotApplicationDelegate.applicationShouldTerminate:` adapter, so quitting with multiple windows, multi-monitor subtabs, parked presentations, or an open exclusive close dialog exits in one confirmed step (`Detach and Quit` keeping sessions alive, or explicit `Kill Server`) instead of closing one window or silently failing.
- **macos**: make native menu ownership and retirement lifecycle-safe by checking `APPLICATION_MENU_ID`, `WINDOW_MENU_ID`, and `HELP_MENU_ID`, resolving built-in `Window`/`Help` submenus via their system-menu IDs without owning them, tracking separators by index, deferring menu removal/free under `TerminalApplication` while any native menu is open, and cancelling menu tracking on macOS app deactivation or screen-parameter changes.
- **ui**: recover already-open close/quit confirmation dialogs on repeat requests instead of silently returning, clamp native dialogs and restored window geometry inside connected screens after final layout measurement and display changes, and cancel custom macOS titlebar drags before recovery moves a window.
- **monitors**: detect full display-topology changes (bounds, usable rects, scale, and ordering — not just screen count) independently of active subtab startup or transfers, revalidate screen indices before placing secondary windows, recover surviving window and dialog reachability immediately on disconnect, and pass the active window ID in `TerminalWorld._window_render_size()`.
- **agents**: let live OSC 7501 agents (such as Antigravity) reclaim a pane after a previously running or child integrated provider (`codex`, `opencode`, `claude`, `pi`) goes `offline`, clearing the dead provider's PID/identity so they reappear in the Agents panel both immediately and across server restarts.
- **agents**: reset OSC 7501 `program_status` when a pane's PTY exits or its foreground process group returns to an interactive root shell (verifying the live root process is still a shell so `exec <app>` and `-c`/script wrappers keep their status), clearing stale `working` states left behind by crashed or killed programs.
- **remote**: open the newly added or connected server's workspace after **Add server → Save and connect** instead of jumping back to a previously connected server while the new server's topology is still arriving, and clear stale `keep_manager_open` state on desktop server saves.

## [v0.0.15] - 2026-12-11
### :sparkles: New Features
- copy terminal text by touch, slide to send and show more agents; fix Linux graph delivery, flicker and macOS logout ([#17](https://github.com/graffitty/graffitty/pull/17)).

## [v0.0.14] - 2026-12-06
### :sparkles: New Features
- add H.264 and swipe-to-submit, fix tab transfers and keyboard input ([#16](https://github.com/graffitty/graffitty/pull/16)).

## [v0.0.13] - 2026-12-05
### :bug: Bug Fixes
- **ui**: animate docked panels, fix pinch-to-fit and macOS tab spacing, and highlight focused Chromium panes ([#14](https://github.com/graffitty/graffitty/pull/14)).

## [v0.0.12] - 2026-12-05
### :bug: Bug Fixes
- **chromium**: focus pages on title click and keep wide Retina panes rendering on macOS ([#13](https://github.com/graffitty/graffitty/pull/13)).

## [v0.0.11] - 2026-12-04
### :bug: Bug Fixes
- keep focus across monitors, show storage and disconnect notifications, and simplify queue management ([#12](https://github.com/graffitty/graffitty/pull/12)).

## [v0.0.10] - 2026-12-03
### :bug: Bug Fixes
- stabilize shared pane sizing, monitor sessions, agent focus, touch scrolling and attention sounds ([#11](https://github.com/graffitty/graffitty/pull/11)).

## [v0.0.9] - 2026-12-02
### :sparkles: New Features
- synchronize workspace windows across multiple monitors ([#10](https://github.com/graffitty/graffitty/pull/10)).

## [v0.0.8] - 2026-11-30
### :bug: Bug Fixes
- keep the connecting spinner turning, open the dictation key dialog, keep desktop notifications arriving and connect to remote hosts on other versions ([#9](https://github.com/graffitty/graffitty/pull/9)).

## [v0.0.7] - 2026-11-29
### :sparkles: New Features
- fit all panes and improve shared layouts and workspace recovery ([#8](https://github.com/graffitty/graffitty/pull/8)).

## [v0.0.6] - 2026-11-25
### :sparkles: New Features
- run one app per computer, control terminals in every session, smooth macOS dialog drags and fix IME input ([#7](https://github.com/graffitty/graffitty/pull/7)).

## [v0.0.5] - 2026-11-25
### :sparkles: New Features
- improve remote connections, file transfers and workspace navigation ([#6](https://github.com/graffitty/graffitty/pull/6)).

### :bug: Bug Fixes
- **chromium**: send virtual-key codes for punctuation keys ([#5](https://github.com/graffitty/graffitty/pull/5)).

## [v0.0.4] - 2026-11-24
### :bug: Bug Fixes
- distinguish pane IDs and correct remote session, rendering, and agent status issues ([#4](https://github.com/graffitty/graffitty/pull/4)).

## [v0.0.3] - 2026-11-23
### :bug: Bug Fixes
- stop zombie processes and input lag from process scans ([#3](https://github.com/graffitty/graffitty/pull/3)).

## [v0.0.2] - 2026-11-23
### :bug: Bug Fixes
- render desktop terminals at native density and smooth session switches ([#2](https://github.com/graffitty/graffitty/pull/2)).


## [v0.0.1] - 2026-11-21
### :sparkles: New Features
- initial release.
