# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [v0.0.25] - 2026-12-31
### :sparkles: New Features
- **desktop**: move, zoom and arrange the workspace with your hands in front of the camera, on macOS, Windows and Linux (experimental) ([#28](https://github.com/graffitty/graffitty/pull/28)). Open **View → Hand Gestures (Experimental)**, or press F4 on a Mac. With two or more cameras, choose one in the panel. See [Hand gestures](everyday-use/hand-gestures.md).
- **cli**: `gft dev node-mock agy` runs a scripted Antigravity terminal, for demos and tests. The other mocks moved to the same command: `node-mock claude`, `codex`, `systemone` and `slack-send` replace `claude-mock`, `codex-mock`, `systemone-mock` and `slack-send-demo`.
- **cli**: name the neighbor pane with its side, as in `--side right:t3`, on `gft pane run`, `pane place`, `chromium new` and `graph spawn`. `gft pane select` takes `--side` too ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **filetree**: Space, then `y`, copies to the system clipboard ([#28](https://github.com/graffitty/graffitty/pull/28)).

### :bug: Bug Fixes
- **panes**: a pane's status strip (title, CPU, memory and agent) shows at any zoom when there is room beside the pane ([#28](https://github.com/graffitty/graffitty/pull/28)). It used to hide above 80%.
- **panes**: a pane's status strip stays beside its pane while you switch tabs or sessions ([#28](https://github.com/graffitty/graffitty/pull/28)). It drifted away when the tab's view had moved.
- **panes**: with adaptive zoom, closing a terminal zooms out smoothly when a rule ends typing effects in the next pane's app ([#28](https://github.com/graffitty/graffitty/pull/28)). The view used to jump.
- **windows**: a panel in a window of its own no longer has white marks at its four corners ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **sessions**: dragging the Sessions panel out and back in one go no longer folds a computer's session list ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **sessions**: dragging a computer's name out of its place no longer folds or unfolds its session list ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **sessions**: dragging a saved server onto another one moves it there again ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **servers**: on phones, going to another server plays the session transition and keeps your panel sizes ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **messages**: dismissing messages in one window closes them in every window ([#28](https://github.com/graffitty/graffitty/pull/28)).
- **android**: the Messages panel shows its text at once ([#28](https://github.com/graffitty/graffitty/pull/28)). It could stay blank until you touched it.
- **terminal**: rows of text and box lines no longer shake while the view zooms or tilts ([#28](https://github.com/graffitty/graffitty/pull/28)). Korean and other text from a system font shook the most.

## [v0.0.24] - 2026-12-30
### :bug: Bug Fixes
- **windows**: Graffitty opens without a terminal window ([#27](https://github.com/graffitty/graffitty/pull/27)). Closing that window also closed Graffitty.
- **windows**: the app has its icon again in the Start menu, the taskbar and Explorer.
- **windows**: the desktop is blurred behind a translucent window again on Windows 11.
- **windows**: when Graffitty cannot start, a message says why. It closed without a word.
- **linux**: the Resource Monitor shows each pane's CPU and RAM. They were unavailable on most computers.
- **agents**: the Agents panel stays filled when you choose an agent in another session. The list emptied and came back.
- **agents**: the Agents panel keeps the rows you see in place when agents above them change groups.
- **agents**: folded groups and connected panes in the Agents panel stay folded when you switch servers or restart.
- **menu**: the highlight of the round **…** button follows its shape.
- **info**: **Help → Info** shows the Git revision of a release. It said unknown.
- **terminal**: zooming over Korean and other text from a fallback font no longer fills the memory. It could reach several gigabytes in a day.
- **tabs**: drag the strip just under the tab bar to move the window, as you can with the bar.
- **ios**: rename a session in Korean with a hardware keyboard on iPad. Syllables fell apart into letters and the input language did not switch.
- **ios**: the keyboard stays open when you tap a field that it covers, such as the server address.
- **servers**: a wrong address or a missing password shows its message next to **Save and connect**. It was below the visible part of the form.
- **servers**: an opened stream quality list scrolls into view.
- **servers**: add and edit a server with the keyboard alone. **Tab** reaches every control, **Space** or **Enter** presses it, and the arrows change the stream quality.

### :zap: Performance Improvements
- **terminals**: typing stays quick while another terminal prints a lot. A key could take over a second to show.
- **server**: uses about 60% less CPU while terminals print, and while you type.
- **terminals**: panes that print outside the view no longer redraw the window.
- **terminals**: scrolling and output take less CPU.
- **macos**: a still picture is no longer sent to the display again after you scroll or move the pointer.
- **chromium**: on macOS, a page that does nothing uses less CPU.

## [v0.0.23] - 2026-12-29
### :bug: Bug Fixes
- **monitors**: a pane moved to another monitor's window leaves the window it came from ([#26](https://github.com/graffitty/graffitty/pull/26)). It was shown in both.
- **monitors**: see the pane and where it will land while you drag it over an empty monitor window.
- **monitors**: the Multi-Monitor dialog has a solid background and a normal title bar.
- **sessions**: keep the world, its settings and your view when you switch to a session on another server, and finish the transition.
- **sessions**: the Sessions panel keeps its scroll position and folded groups when you pick another server.
- **sidebar**: **Cmd+B** and folding the sidebar move the way they did before the Rust rewrite.
- **panes**: with adaptive zoom, closing the focused pane glides on to the next one instead of jumping.
- **panes**: when you are close to Main View, moving to a pane inside it with the focus keys (**Cmd+Ctrl+H/J/K/L** on macOS) returns to Main View exactly. It stopped just short, with the blue border showing.
- **graph**: on macOS, Control-drag cuts wires again, Control+Option-drag pauses or resumes them, and adding Shift reroutes them. Control-click still opens menus.
- **macos**: clicking or dragging the tab bar brings Graffitty to the front, and you can type in the terminal right away. Hold Command to leave it in the background.
- **macos**: while a window asks whether to close, closing it again shows the macOS dialog, so a window that stopped redrawing can still be closed.
- **graph**: a single return wire enters its port level, also when another wire uses the port.
- **chromium**: a page no longer stays on an old picture after you scroll or click.
- **sidebar**: terminals show their resized content while the sidebar slides, instead of after it stops.
- **monitors**: drop a pane on another window's tab bar to open it as a tab there, including in a gap between tabs. Shift-drag tears a pane out again.
- **monitors**: turning Multi-Monitor off and on keeps swapped sessions.
- **monitors**: each empty subtab keeps its own view when you turn Multi-Monitor off and on.
- **monitors**: clicking a notification opens the window that shows its pane.
- **panels**: a floating panel no longer folds after losing focus.
- **panels**: a dragged panel docks into the window under the pointer.
- **tabs**: hold an empty tab on a touch screen for its menu.
- **tabs**: tap a selected empty tab on a touch screen to start the prefix.
- **tabs**: in Show All Tabs, click or drag in the search text to edit it.
- **tabs**: in Show All Tabs, drag the scrollbar.
- **tabs**: in Show All Tabs, see the full title of a shortened result.
- **tabs**: in Show All Tabs, search `-` to find empty tabs.
- **tabs**: Show All Tabs closes when you resize the window or click outside with any button.
- **notifications**: cards fade out instead of vanishing.
- **notifications**: cards stay steady when you let go of a swipe.
- **notifications**: cards change language with the app.
- **sessions**: if closing a session on another server would now stop that server, Graffitty warns you before it closes.
- **servers**: move through the server list with the keyboard again.
- **servers**: scroll SSH logs again.
- **servers**: use the server controls on phones again.
- **sessions**: session menus act on the window you opened them in.
- **sessions**: a failed workspace save is retried.
- **agents**: a finished agent hidden behind other panes stays unread.
- **agents**: pins stay with their agent.
- **agents**: clicking an agent uses the window that already shows it.
- **graph**: Shift-selecting or modified clicks no longer change a wire by accident.
- **graph**: wire hints stay on screen, and close when the pointer leaves.
- **touch**: on narrow phones, the microphone and keyboard buttons start at the bottom, beside the text size buttons. They sat one row higher.
- **ios**: on iPhone Duo, Graffitty fills the whole screen and hides the clock.
- **ios**: the area around the workspace is no longer black on any iPhone.
- **touch**: a drag keeps the modifier keys it started with.
- **touch**: touching a pane's title no longer uses up a one-time modifier.
- **android**: select and copy text in Messages with the system controls.
- **android**: the 3D world's distance blur no longer fails on devices without Vulkan.
- **windows**: pinching follows sideways movement.
- **windows**: scrolling settles naturally after you lift your fingers.
- **linux**: on Wayland, finger scrolling stretches at the edges again.
- **panes**: at the last pane, the pane navigation keys (**Ctrl+H/J/K/L**) no longer reach the shell.
- **panes**: typing no longer gets stuck after a pane navigation key when the server is slow to answer.
- **panes**: the camera frames an enlarged pane correctly.
- **panes**: the camera moves smoothly between panes while you type.
- **panes**: the camera returns when the keyboard closes.
- **panes**: **Resize to Fit** waits for a layout change that is still in progress.
- **terminal**: programs that ask for the color theme get the one on screen.
- **terminal**: resetting the palette restores the right colors.
- **terminal**: when you switch tabs, the cursor shows at once. In Codex and Claude it could stay hidden until you typed.
- **remote**: a remote terminal that prints a lot no longer makes typing and other updates seconds late.
- **servers**: a new server's card shows its Mac, Windows or Linux icon as soon as it connects.
- **terminal**: a new tab or split starts at its final size, also right after you resize the sidebar. Programs could draw their first screen at the wrong width.
- **skill**: `gft skill graph` explains how an agent answers a child that waits on a dialog, where graph messages only queue.
- **panes**: closing a terminal that started others, such as agents, always asks first and shows how many terminals will close. An idle one closed them all without asking.
- **panes**: `gft pane run --at` outside Main View no longer cuts off the text of the terminals already in it.
- **power**: an idle window wakes the processor much less, above all with a browser pane open or a remote server connected.
- **power**: in Bistro, typing no longer recalculates the scenery's glow for every frame.
- **power**: the server list on phones redraws 15 times a second while idle instead of 60.
- **power**: while an agent runs, its turning icon redraws the whole window about once a second instead of 20 times.
- **ios**: with a hardware keyboard on iPad, the system's shortcut bar no longer covers the bottom of the window.
- **terminal**: a triple-click selects the line again, and a fourth click starts over.
- **effects**: typing particles no longer vanish after a short stall.
- **windows**: with "one screen at a time" set for the mouse wheel, one notch scrolls one page.
- **recording**: the focused pane keeps its active cursor while you record in the background.
- **cli**: launch options for scenery and tab effects apply to their window again and stay when you switch servers.

## [v0.0.22] - 2026-12-28
### :sparkles: New Features
- **dictation**: on a desktop, the client-side dictation settings open in their own window. Move and resize it, and keep using your terminals while you set it up.

### :bug: Bug Fixes
- **chromium**: keep text sharp when you zoom in on a browser pane, on Linux, Windows and macOS servers ([#25](https://github.com/graffitty/graffitty/pull/25)). Without a GPU it is limited to about 1920 × 1200 pixels.
- **chromium**: zoom in past the window on a remote browser pane and only the part you see is drawn, much sharper. It follows as you move. This needs both the app and the server on this version, and one viewer at a time.
- **chromium**: a browser pane shown small uses less video data on Linux and Windows servers too.
- **chromium**: on macOS, a new tab opened in a zoomed-out pane keeps the pane's page size.
- **chromium**: the picture no longer jumps for a moment when you zoom.
- **chromium**: on Windows, Chromium no longer stays in memory after its server stops.
- **android**: closing the app no longer counts as a crash.
- **android**: reopen the app right after closing it without a failed first start.
- **android**: Back works on Android 13 to 15. It hides the keyboard, closes a dialog and returns to the server list.
- **linux**: terminals keep running when you update, restart or stop a server that systemd runs as a user service.
- **windows**: update from 0.0.15 or earlier while Graffitty is open. The update stopped with "Could not switch Graffitty releases". Your terminals keep running and the windows reopen.
- **update**: the window reopens after an update on macOS and Linux. With many terminals open it closed and stayed closed.
- **panes**: a pane that was pushed aside stays where it settled when you switch tabs or sessions and come back.

## [v0.0.21] - 2026-12-27
### :bug: Bug Fixes
- **ios**: fix crash on touch ([#24](https://github.com/graffitty/graffitty/pull/24)).
- **touch**: keep a dragged pane under your finger, and drop it where it is shown. It could move at a distance from the finger when the view or the pane size changed as you touched it.
- **touch**: drag a narrow pane all the way to the edge of a phone screen.
- **touch**: keep the panes in place while you hold a title or a divider. Main View takes the phone's size when you let go.

## [v0.0.20] - 2026-12-27
### :boom: BREAKING CHANGES
- **config**: the `Checkpoints` action replaces `SaveCheckpoint`. Rename it in `[bindings]` and `[[menu.items]]`.
- **mods**: `session().server` is the connection's URL instead of the host name, and `res://` asset paths no longer load. Keep a mod's files beside its entry file, or use an absolute path.

### :sparkles: New Features
- **checkpoints**: see what a checkpoint holds before you save or restore it: sessions, tabs, panes and agents, with counts. The preview looks like the workspace from afar, with its panes, ports and agent wires; pan, zoom and switch tabs in it.
- **checkpoints**: choose which sessions to save or restore, and give a checkpoint a name.
- **checkpoints**: save Antigravity conversations and resume them in the same profile.
- **checkpoints**: keep the preview smooth over a busy workspace. Phones and tablets draw only the dialog while it is open.
- **checkpoints**: rename a saved checkpoint in the dialog: right click, long press, **F2** or the pencil.
- **checkpoints**: drag the divider to make the lists wider or narrower. Session, tab, pane and agent counts are never cut.
- **checkpoints**: save and restore from one dialog, **Sessions → Checkpoints…**.
- **cli**: name a checkpoint with `gft checkpoint save --name`, and choose sessions with `--session`.
- **cli**: rename a saved checkpoint with `gft checkpoint rename`.
- **panes**: carry the real panes to another window, or outside every window: headers, routed wires with their colors and ports, message markers, status strips and Chromium's toolbar.
- **mods**: zoom the status line, mod panels and mod dialogs with the font size keys: point at one and press them. Each keeps its size.
- **mods**: let your own pane strips take clicks and the wheel, and your own pane header draw the title and read live data.
- **worlds**: let a Lua world declare its own settings in `world.json`. Set them in `[worlds.<id>]` or from the menu, and they change live.
- **settings**: pick a color from anywhere on the screen with the eyedropper in the color picker.
- **terminal**: show the wait, progress, help and move pointers that programs ask for (OSC 22).
- **android**: use a mouse or trackpad: point, scroll, and click with any button. iPad too.
- **android**: let TalkBack and other screen readers read the app.
- **mobile**: select text in boxes of several lines and in the dictation draft with handles, and Cut, Copy, Paste or Select All.
- **windows**, **linux**: show a real window under the pointer while you drag a tab out.
- **windows**, **linux**: when a graphics driver fails at startup, start again with the next one and say which. Offer Retry when every driver fails.

### :bug: Bug Fixes
- restore text editing, mouse and window behavior from before the Rust rewrite ([#23](https://github.com/graffitty/graffitty/pull/23)).
- **dialogs**: undo, jump by word, place the caret with a click and right-click for the edit menu in every text box.
- **terminal**: remember the font size when the server restarts.
- **terminal**: clear the selection and scroll to the bottom when you paste.
- **terminal**: scroll with the wheel over the scrollbar.
- **mods**: keep a closed status line closed after a restart, open it with `OpenPanel`, and place panels after it.
- **mods**: list the panes of connected background servers in the Resource Monitor, under the names you gave the servers.
- **panes**: show only Expand on the header of a pane behind an expanded one.
- **panels**: draw a floating panel above the status line on touch screens, so it gets the taps there.
- **effects**: show the Blur color in use, and save every color you choose.
- **settings**: apply Appearance when a color is `"none"`, and show an unset cursor color as the text color it is drawn in.
- **terminal**: open links from remote sessions with your `hyperlink_handler` too.
- **tabs**: show a title on empty subtabs, and reach them with Ctrl+Tab.
- **tabs**: blur depth in the Push/Pull switch again.
- **tabs**: stop counting finished agents in a tab's tooltip.
- **panes**: keep your view where it is when you split a pane.
- **graph**: bring return wires into a port level and at their own heights, half above and half below, instead of all at one angle.
- **panes**: keep text from being squashed for a moment by Fit to Pane.
- **chromium**: let workspace shortcuts and panel zoom keys work while a page has the keyboard.
- **windows**, **linux**: hide floating panels with the other side panels instead of minimizing them, keep them above their window, and put one back with Escape during a drag.
- **windows**: resize a floating panel from any edge.
- **linux**: remove the second title bar from floating panels, and round the corners of windows that Graffitty frames itself.
- **linux**: on X11, blur the desktop behind the window on KDE, follow the desktop's scale, and move windows back when a display disconnects.
- **linux**: open a normal window instead of a black one on a PC without a GPU.
- **windows**, **linux**: start with effects off when the CPU draws.
- **macos**: show the shortcuts in the menu bar.
- **macos**: show the right version in Finder.
- **macos**: blur the desktop behind a see-through world when panes are opaque.
- **servers**: keep a server's password when you change its address.
- **servers**: connect every server in one window with Connect all, instead of opening a window for each.
- **servers**: remember the last view when a window closes quickly.
- **android**: a touch that stops a scroll no longer taps what is under it.
- **mobile**: disconnect a server that is offline or connecting, and close its workspace when you remove it.
- **mobile**: draw a graph wire from anywhere on a port, show the tab's name above your finger while you drag it, and open the number keyboard for two-factor codes.

## [v0.0.19] - 2026-12-25
### :bug: Bug Fixes
- slide tabs, keep hidden servers in use, let macOS log out, and show Windows update progress in the terminal ([#22](https://github.com/graffitty/graffitty/pull/22)).
- **tabs**: slide the other tabs apart when you drag a tab or pane onto the tab bar, and back when you leave.
- **tabs**: close the gap when you drag a tab off the tab bar, and don't show the tab there again after you drop it elsewhere.
- **tabs**: keep a closing tab's number, title and text size while it shrinks.
- **tabs**: move the following tabs smoothly when a tab opens between others.
- **windows**: show the progress of `gft self update` in the terminal where you typed it, also over SSH or from another device, instead of in a new window. Closing the terminal doesn't stop the update.
- **terminal**: tell programs that ask for it, such as Vim, when their pane gains or loses focus.
- **servers**: reach a server connected in the app by its alias, such as `gft pane list -t build/`.
- **checkpoints**: list and save servers that stay connected behind another one in the same window.
- **agents**: keep a finished agent unread, and play its sound, while its server is behind another one.
- **codex**: find Codex 0.180.0 sessions again when Codex uses an account folder other than `~/.codex`.
- **macos**: continue logging out, restarting or shutting down after you confirm quitting, instead of cancelling it.

## [v0.0.18] - 2026-12-25
### :boom: BREAKING CHANGES
- **server**: stop keeping terminals from 0.0.3 through an upgrade. Update to 0.0.17 first, or close them before you update.

### :sparkles: New Features
- **chromium**: show how a page reaches the window (GPU, AV1, HEVC, H.264 or PNG) in a Chromium pane's session information.

### :bug: Bug Fixes
- keep dictation through calls and lost connections, stop Chromium blinking, and open mobile past an offline server ([#21](https://github.com/graffitty/graffitty/pull/21)).
- **chromium**: stop pages from blinking on every change when the server has no hardware video encoder.
- **chromium**: keep the last page picture on screen when local GPU sharing stops, until video takes over.
- **chromium**: hold back wrong-size pictures for a moment after a page changes size on macOS, and with the Alloy backend on Windows.
- **dictation**: keep recording through a slow or lost connection with server-side dictation, and catch up after reconnecting. An outage can last up to a minute.
- **dictation**: send a draft to its pane after a phone call or lost connection, without choosing the pane again.
- **android**: keep recording when another app covers the screen for a moment.
- **android**: keep the world loaded when you return from another app within 10 seconds.
- **android**: stop a huge logo, or a wall without one, from flashing when you reopen the app from a Samsung home screen.
- **mobile**: show **Touch to start** as soon as one server is connected, even while another is offline or still connecting.
- **mobile**: reopen the server you viewed last, also when you switched to it from the Sessions panel or by swiping.

## [v0.0.17] - 2026-12-23
### :sparkles: New Features
- show system usage and graph ports at every zoom; fix server disconnects and the 256-terminal limit ([#20](https://github.com/graffitty/graffitty/pull/20)).
- **graph**: show ports at every zoom, so you can see where a wire connects.
- **tests**: run GPUI end-to-end cases without a window, focus change, sound or clipboard use, with AV1 recordings and an HTML report (`mise run gpui:e2e`).
- **sessions**: show each connected server's battery, CPU, GPU and memory under its name in the Sessions panel. The battery is drawn as a bar, green on power. CPU, GPU and memory turn yellow from 60% and red from 80%. Mods read them with `systemUsage()`, and `[system_usage] refresh_seconds` in `server.toml` sets how often they change.
- **servers**: play the session animation when a window switches to another server, instead of cutting to it.
- **shortcuts**: focus a neighboring pane with Cmd+Ctrl+H/J/K/L on macOS and iOS. The prefix shortcuts still work.

### :bug: Bug Fixes
- **servers**: keep servers connected when a window shows another server or this computer. Select one again to return to it without signing in.
- **server**: open as many terminals as the operating system allows (up to 65,536) instead of 256 per server. The limit message and `gft session list` show how many are in use.
- **worlds**: install the same release with `gft world install` as from the world's card, and check its size and SHA-256.
- **chromium**: keep text-heavy remote pages moving on slow links.
- **chromium**: redraw a still page on Windows after its pane changes size.
- **windows**: keep the worlds, servers, checkpoint and settings windows at their own size under macOS tiling window managers such as AeroSpace.
- **worlds**: fill the Install Worlds window with its page on desktop, with a dark title bar on this and the other dialogs, and turn off their maximize button on macOS.
- **panels**: hide the gray window buttons over the title of a floating panel on macOS.
- **ssh**: ask for the server's password in the terminal when `gft remote connect` opens a server that has one, instead of failing with "Enter a password".
- **trackpad**: zoom with a pinch on macOS after the window shows another server.
- **sessions**: keep this computer's sessions, their names and its system usage in the Sessions panel while another server is shown.
- **checkpoint**: reopen Pi in its own pane on Windows when it was started as `pi`, instead of opening Git Bash.
- **tabs**: play the tab transition when the open tab closes, instead of cutting to the next one.
- **tabs**: keep the typing camera's tilt, tint and focus when switching tabs in Flat 3D, and ease them out.
- **tabs**: merge a tab dragged by finger into another tab, and keep a tab you picked when a new tab finishes opening.
- **panes**: scroll the view while a dragged pane is held at a window edge.
- **panes**: open a pane on the left or above when right-clicking a split icon.
- **panes**: put a pane back in place when its drag ends on the tab bar, and keep connected panes visible and in place while they move to another tab.
- **mobile**: show the start handle on the first selected line when a selection in messages or the log begins on a wrapped line.
- **panes**: push a floating pane off the tiled panes it covers, also when it was placed last.
- **panes**: keep the focused pane above panes that overlap it, and keep its header buttons clickable beside another pane's resize edge.
- **terminal**: select text in the partly visible bottom row while scrolled back, and copy nothing when a touch selection is abandoned.
- **terminal**: keep joined emoji in one piece when the terminal is redrawn or attached again.
- **terminal**: copy the current search or Quick Select match with **Edit > Copy**.
- **terminal**: send Ctrl+Shift+letter shortcuts to programs as themselves on macOS, instead of as plain Ctrl+letter.
- **terminal**: run an action bound to a wheel direction once per row of trackpad travel, instead of on every small movement.
- **tabs**: open the tab of another window that a dragged tab or one-tab window rests on, and show no error after its last tab joins that window.
- **configuration**: always print why an invalid configuration file ends the launch, and give a new session's first tab the configured `[tiling] gap`.
- **effects**: keep typing sparks at the cursor while the view moves or zooms.
- **terminal**: draw each configured font file as it is, even when other styles of its family are installed.
- **settings**: keep every line readable in the Fonts JSON editor and other multi-line fields.
- **settings**: show whole fields in Session Defaults, and move the scroll bar of settings dialogs beside their rows, to the right edge.
- **checkpoints**: restore sessions with many terminals much sooner.
- **checkpoints**: restore a window to its saved place on a Mac whose display is asleep.
- **checkpoints**: say when a restore finishes and open the restored session in the same window. Ask before restoring a checkpoint whose sessions are still open.
- **agents**: offer to update Claude Code and Codex hooks that an older version installed.
- **messages**: leave source file names out of the Messages panel. The log still has them.
- **servers**: keep a saved server's operating system icon after signing in, and when its name or address is edited.
- **servers**: restore each tab's zoom and place when a window returns to this computer.
- **messages**: write what Messages shows to the log that Open log opens.
- **panels**: show whole readings in Pane Status instead of cutting values that fit.
- **graph**: keep every quick Undo and Redo press instead of dropping those made before the last one finished.
- **tabs**: scroll a new tab in a full tab bar wholly into view.
- **servers**: finish signing in on the right window. It could fail with "window not found" or close another window.
- **chromium**: round the bottom corners of browser panes shown as video.
- **android**: keep the first key typed on a hardware keyboard while the on-screen keyboard is closed.
- **mobile**: keep the on-screen keyboard open when a new tab or pane opens or another tab is picked.
- **android**: go back once, not twice, for one press of a Back key.
- **mobile**: scroll a docked list, or drag a pane, right after a pinch that began on the list.
- mark the world in use with a circle in the menu, since only one can be on.
- **chromium**: show the Session information line and page errors above the page instead of behind it.
- **mobile**: keep the server being left connected in the lists during a three-finger swipe to another server.
- keep the cursor in view when a dock is resized while the typing zoom is on.
- **android**: keep the keyboard closed, and remove its key strip, when Back is pressed while it is still opening.
- **mobile**: keep the keyboard closed when a button is tapped while a web page has the focus.
- **mobile**: keep the shape of the start screen's wall on narrow screens, such as a folded phone's, by cutting off its sides instead of squashing it.
- **android**: draw curves and icons on phones that only have OpenGL ES.
- **sessions**: close a window when its session ends and every other session is already open in a window.
- **terminal**: list plain text on the macOS clipboard as `text/plain` for programs that ask for its types.
- **terminal**: keep text sharp while the view is zoomed.
- **terminal**: copy only the output with Copy Last Output and `yio`, also when a new shell's first line wrapped in a narrow pane. Prompt navigation finds that prompt too.
- **tabs**: keep text at one weight as a tab switch lands, instead of drawing it bolder until the last frame.
- **chromium**: keep focus on a browser pane that is clicked in front of another pane, and show `&` in its right-click menu.
- **notifications**: fit the pane that a clicked notification opens.
- **rendering**: keep the background frame limit during trackpad gestures.
- **ui**: match the Rename field's text size to its dialog.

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
