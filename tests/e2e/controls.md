# Floating controls and compact modifier strip

## Android launch artwork

Record five cold starts each in portrait and landscape. Include a slow launch and a resize during the fade. Step through the recording
frame by frame from the launcher through the fade. The first frame showing
any wall texture must also show the centered logo. Check that the wall fills
the display and the logo keeps its proportions. Check that the handoff to the
server list never separates them or leaves the overlay covering the controls.
Return from Home twice. The launch artwork must stay gone while the process
lives, including after Activity recreation. Check the system bar insets for
the dark home color.

On a Samsung phone with One UI 7 or later, reopen a running app from its home
screen icon ten times, folded and unfolded on a foldable. Only the dark home
color may grow with the window: no wall and no enlarged logo. The icon itself
must still show the wall with the logo.

Repeat with Home pressed before the first app frame and during the fade.
Resume and open a workspace. Neither path should replay the artwork.
On Android 15 or later, check that the logo stays centered in the same
place when the window hands off to the inset app surface.

## iOS acceptance scope

Graffitty's iOS/iPadOS 16 client selects the same touch controls as Android.
Apply UI-01 through UI-04 on an iPad in portrait and landscape, including safe
areas and the floating/split iPad keyboard. Hardware modifiers, CJK composition,
keyboard avoidance, app background/resume and saved control positions need real
device checks; Android's Java IME/inset bridge is not used on iOS. Existing Android
passes do not establish iOS behavior. Reuse the remote-client harness rather than
adding a separate runner. Build instructions: [Android and iOS builds](../../docs/developers/build-and-run/gpui-mobile.md).

For an iPad update, launch the preceding TestFlight build, background it,
then update in place. Open Graffitty without deleting the app. Verify that
the server list or a restored workspace appears, switch to Settings, then
return twice. Expect one responsive window and no crash on either transition.
Repeat on a clean simulator as a separate control.

On first launch, check the first workspace frame before rotating or tapping.
Tabs must clear the status bar and the bottom controls must clear the home
indicator. Resize one Stage Manager window and check that its controls stay
aligned with taps while the second window keeps its own safe area.

Shared mobile behavior also includes UI-10 orientation profiles, minimum touch
targets in diagnostics, and haptics when recording starts or a held floating
control/server card starts moving (where the device supports vibration). Verify
camera cursor-follow while the native keyboard remains open in both flat worlds;
it must remain active after typing stops. These checks use the native iOS keyboard,
not Android's EditText reset or Java inset callbacks.

## UI-13 — Optional Flat 3D world on Android and iOS

With no explicit world preference, a new workspace starts in Flat 2D. Open
**View → World** from the mobile menu: both Flat 2D and Flat 3D must be offered,
with the current world checked. Choose Flat 3D, then return to Flat 2D. The same
tabs, pane focus and live shells survive; the menu check follows the selection.
An explicit `[world] path = "flat-3d"` starts in Flat 3D on the next launch.

In Flat 3D, verify rendered terminal text and the 3D typing/tab effects, touch
hit testing, pinch/pan (GE-02–04), and keyboard opening/closing (UI-04). Repeat
on phone and tablet/foldable geometry. Returning to Flat 2D disables 3D rendering
and releases its 3D rendering viewports. The compositor itself may disable 3D in both
modes; Flat 3D's scenery and ink viewports must actually render.

Compare the same pane status strip in Flat 2D and Flat 3D. At rest, check
the title, CPU and memory icons at native pixel size. Slowly pan, zoom and type
to tilt the wall. Track thin horizontal and vertical strokes as the wall moves.
Both must stay visible without a bright rim, alternating sharp and faint frames, or
whole-pixel jumps relative to the strip background. Repeat while the wall
settles. Record the device scale, renderer and a native-resolution clip.

With two tiled terminals and the wall tilted, tap the diagonal arrows near
the outer edge of a pane title. Verify that only that pane expands. Tap the
same control to restore the tiles, then repeat in Flat 2D. Check that taps
between adjacent controls trigger neither action.

On iPad use a finger, with the keyboard both shown and hidden. Repeat at
reduced zoom, after a fling, and with a press longer than 120 ms. In two
windows of different sizes on the same session, expand one tile and tap
the other tile's exposed Expand button. Compare its header before, during
and after the transition at the same zoom and hover state. Close must
stay at the right edge, Expand beside it, and Chromium, filetree and split
icons must keep their slots. On desktop, hover the exposed header: only
Expand shows, in its usual place. Tap the empty places of Close and Chromium
on the covered tile and verify that nothing opens or closes. Its body
must stay blocked. Record the connected server version. If a server
acknowledges Expand without applying it, check for a visible explanation.

Repeat Expand and Restore with a long path containing both wide and narrow
letters. Watch the last glyph follow the right edge of the title slot while
the hidden prefix slides into view. On a right tile the last glyph stays
still and the leading ellipsis moves left. On a left tile the ellipsis
stays at the left inset and the last glyph moves right. Once the whole
path fits it stays still.
For a plain title the first glyph stays fixed. Check intermediate frames in
both directions for jumps, delayed reveals and text over the action buttons.

Fill both tiles with distinct solid colours. Test the normal shell screen
and the alternate screen separately. Step through the frames from rest
until the expanding tile lands. Its lower rows must never go blank, even
for the first frame where the server has resized the grid but the tile
edge has yet to move. The other tile must retain its colour until the
depth animation starts. Repeat in Flat 2D, Flat 3D and a local world.
Collapse after landing, then repeat with a second tap during expansion.
Check the lower rows and right edge throughout both returns. The moving
tile clips the wider grid until the smaller tile lands. Verify that the
latest output is visible on landing.
Move expansion directly from one tile to the other and verify that the
covered tile grows from its visible rectangle.

On a delayed connection, focus one tile and immediately tap Expand on the
other tile. The tapped tile should expand without a workspace revision
conflict, keeping the prior focus and both tiles' background opacity steady
until the expanded layout arrives and begins expanding. Switch tabs while a
tap is pending and verify that the new tab keeps its own layout.
Tap twice before the first expansion reply arrives. Both tiles should remain
visible once the edits settle. Three taps while focus is pending should
expand the tapped tile.

Reuse `android-retained-transitions` for Android/simulated world-menu switching,
live-shell retention and rendered retained text. iOS requires a device run;
Android or desktop simulation alone does not establish an iOS pass.

## UI-01 — Compact key strip on Android

Provide smaller Ctrl/Alt/Shift controls in Graffitty Android and a shorter row.
Do not show Cmd there; the server OS must not change client controls or defaults.
Do not stretch keys to
fill the entire screen width. Maintain usable touch targets and readable armed/locked
states. If needed, scroll the strip horizontally rather than inflating it or clipping
keys. Verify text/icons contrast in normal, pressed, armed, and locked states.

Arm Ctrl and tap a floating control. It stays armed. Press in a terminal
or browser, change the strip during the drag, then release. Check the
original chord on every packet. Repeat from an empty chord. Hide and
reopen the strip and verify both armed and locked modifiers are clear.

Arm one-shot Shift and hold a strip arrow. Check that every repeat includes
Shift and the next tap is unmodified. Repeat with Ctrl and with Ctrl+Shift.
While holding the strip arrow, press a hardware arrow. It uses only the
hardware modifiers. Hide the strip or switch panes during a hold and verify
repeats stop immediately.

Hold ⌫, Del and each arrow in a shell line on iOS and Android. Measure from
touch-down to terminal input. All six keys act at 100 ms, or once on lift
for a quicker tap. The first repeat is due at 250 ms from contact. Lift after
140 ms and verify one action. Repeat with a busy world and check that delayed
frames do not add a full extra wait or cause a burst after release.
Keep holding to check repeat intervals
decreasing from 80 to 20 ms. Lifting,
sliding the strip, dragging off the key, a second finger, hiding the strip or
switching panes stops the repeat with no extra delete. Touch a second
finger within the first 100 ms and lift the original finger on the same
key. Expect one tap on lift and no repeats. Drag off before lifting to
cancel that tap. With one-shot Ctrl,
every repeat keeps Ctrl and the next tap is plain. Hold ⌫ in a nonempty
command palette until the query is empty. The palette stays open and no
delete reaches the terminal. Try Del with the caret before the query.
Repeat with a hardware keyboard: holding Backspace past an empty query keeps
the palette open, and holding Escape, Enter, or a fresh empty-line Backspace
that closes the palette leaks no repeats or release to the focused pane or to a
modal opened by that command (rename/settings dialog, Client-side Dictation
dialog, or tab menu). Holding Escape or Enter to close an editor or dictation
modal—including asynchronously closing submits (Client-side Dictation save,
Rename Session, Fonts, and sending a non-empty dictation transcript)—likewise
leaks no repeats or release to the focused pane, so holding Enter to insert a
dictation transcript never executes it. Holding Escape or Enter to dismiss a
nested modal control (model dropdown, color picker, or active IME composition)
must not cascade on repeat into closing or submitting the parent modal. Holding
Escape, Enter, Space, Right, or a menu shortcut in a popup/context menu, main `⋯`
menu, Chromium context menu, or Install Worlds sub-layer (URL/password form,
preview, or removal confirmation) must not cascade on repeat into closing the
parent menu/dialog or leak repeats or release to the focused pane or a newly
opened modal. Opening the
palette with a held prefix key (`:`, `%`, `@`, `$`, `0`–`9`) must not repeat
that character into the query.

Every strip key, modifiers included, turns purple the moment a finger lands
on it and returns to its own look on lift, slide or cancel. A pressed armed
modifier keeps its grey border and a pressed locked one its blue border, so
armed and locked stay distinct. ⌫ is a red outline at rest; while pressed it
is solid red with its × cut out, showing the purple key behind it.

The strip's keys and order come from client.toml `[touch] keys` (default:
Copy, Paste, Esc, Tab, Ctrl, Alt, Shift, ← ↓ ↑ →, Home, End, PgUp, PgDn, Del, ⌫).
Check for a single divider between PgDn and Del. Tap the line and the
padding on both sides. Neither key should fire. Drag from that gap to
scroll the strip, then check that ⌫ is fully reachable at the right edge.

Copy and Paste run the terminal's Copy and Paste actions without consuming one-shot
modifiers. A strip wider than the screen opens at its left end; a wide screen
shows the whole strip right-aligned. Either way the strip slides under a
sideways drag. A swipe crossing 8 px within 100 ms cancels the initial arrow, Del or ⌫. Once the key has fired, drifting sideways inside it keeps holding and repeating without
scrolling. Leaving it stops repeats. The strip stays still until the next touch.
The drag must not send another key, latch a modifier or leave a repeat running, and a tap after sliding
activates exactly once. It slides left until its last key is at the screen's
right edge, and right until its first key is at the middle of the screen and
no further, so on an unfolded foldable or tablet the left-hand keys (Copy,
Paste, Esc, the modifiers) can be brought under the right thumb while the
right-hand keys leave the screen. On a phone or a folded foldable the
navigation keys at the right end are reached by sliding left. A flick keeps the
strip gliding and slowing down like the other touch lists. Past either limit
the strip rubber-bands like the terminal (Apple-style): dragged further it
follows the finger with growing resistance, and a flick into a limit
overshoots briefly; on release both spring back to the limit, and a key tapped
right after the bounce taps normally. A strip that cannot slide still stretches
under a sideways drag. With a trackpad, pan sideways over a key and over the
gap between keys. The strip must scroll, stretch at either end, and settle
without activating a key. Touching a gliding strip stops it without tapping the
key under the finger, arrows included. The place is
kept while the keyboard hides and shows; rotating or folding returns the strip
to rest. Configured action keys tap a registry
action and must not consume or alter the one-shot modifiers. Key faces are
drawn by the `touch-controls` mod and must look the same as the native faces
they replaced in normal, pressed, armed and locked states (locked: bold label,
heavier Shift arrow, lock color).

Right-align the compact strip above the visible keyboard without stretching keys;
keep modifier-plus-mouse accessible with the
keyboard hidden. Verify behavior on a phone and a larger/foldable device, portrait
and landscape. Compact dimensions must not create inaccessible keys or consume
underlying pane input.

## UI-02 — Floating touch controls

- Keyboard button opens/closes the IME.
- On both floating buttons (keyboard and microphone) and the status microphone,
  slide up slowly. After 10 px the held face fades into ↵. Pause halfway to
  check both faces are visible. Reverse to restore the original face. At full
  travel only ↵ remains. A sideways cancel or reposition must never show it.
- Keyboard button swipe up sends Enter to the focused pane.
  - Same 80 px as the microphone. Sideways the button stays put, and a swipe
    short of 80 px does nothing.
  - Slide track: nothing shows on a tap or a hold to move, and the button
    stays still until it does. Once the finger rises 10 px, a rounded track
    fades in (120 ms): exactly the drawn button's width, lined up with it, and
    only its 80 px travel longer, with ↵ fixed at the top end. The button
    travels up it; at 80 px its top meets the track's top, covering ↵, the
    whole track turns the pressed-button purple, and lifting sends. Below that
    it stays neutral and lifting does nothing.
  - A hold still moves it after a rise short of the 16 px hold slop: the
    track hides and the button returns to the finger's start.
- While a floating button is pressed, slid or moved, nothing else reacts: no
  graph wire highlights or tooltips under or away from the finger.
- View → Terminal Touch Scrolling (One Finger / Three Fingers): with Three
  Fingers a one-finger drag on a terminal selects and three fingers scroll.
  Read from client.toml `[touch] scroll_fingers`; the menu choice is
  remembered in `remembered.toml`
  (`TerminalApplication.set_terminal_touch_scroll_fingers`).
- `[touch] buttons` chooses which of keyboard, text size and microphone exist;
  an omitted microphone button leaves dictation working without it. Faces come
  from the `touch-controls` mod; a different kind of control is upstream work.
- Round buttons and the `⋯` pill have a clean, even 1 px outline: no dashes or
  bright dots where corner arcs meet, at 1× and fractional scales.
- Buttons use 20% opacity styling. Current implementation interpretation is a 20%
  background with readable icons; visually confirm this matches the requested result.
- Pressed/focus effects have rounded corners matching the control, not a square highlight.
- Pressing either half of the `− | +` text-size pill paints an inset circular
  theme-purple fill behind only that half's white glyph while keeping the normal
  capsule background and center divider (no full-pill press tint). Releasing,
  canceling, sliding past the tap slop, or holding 350 ms to start dragging
  clears the half highlight; hold-to-drag still repositions the pill without
  changing text size.
- On a fresh Graffitty profile, the ⋯ menu starts at the top left below the
  tab strip, over the Agents panel when it is open on the left. It opens to
  the right. Expanded, the bar fits every menu icon plus the collapse button,
  at most the screen width less 24 pt and never under the 60 pt pill; it
  widens and narrows over 0.24 s (cubic ease-out). Check a phone in portrait
  and landscape: the bar must not run off a narrow screen (scene-core
  `mobile_menu`, `MobileMenu.reflow`). On iPad and Android, verify the expanded bar shows menu icons
  alongside the collapse arrow (including on first open and when menu updates
  add or remove top-level groups while expanded, keeping icons unclipped and
  the collapse arrow target aligned). Expand it over a long pane title and
  verify that the title does not obscure any icon. Tap View, check its menu opens, dismiss it
  and collapse the bar. Move it, relaunch and verify the saved position takes precedence.
- Open the tab chevron with the default ⋯ pill above the search field. Hover
  and click or tap the overlapping part of the pill. Only the pill highlights
  and expands. Check collapse and hold-to-drag, then move the pill clear and
  confirm search still accepts typing and composition on Android and iOS.
- Ellipsis icons are centered in their hit targets (floating menu and server-card
  actions), including the collapsed pill; do not inherit left-aligned icon defaults.
- New/default buttons cannot overlap existing saved buttons or hide behind the strip.
- Floating controls appear above the workspace and sidebars. Dialogs and
  their backdrops cover the floating buttons and the expanded menu pill.
  On Android and iOS, expand the pill and position the keyboard, microphone
  and size buttons over the future Cancel and Apply hit areas. Open Effects.
  Check that the title, numeric fields and both actions are visible. Tap
  through each overlap. Only the dialog reacts. Repeat with a confirmation
  and a mod dialog. Trigger OSC 52 clipboard consent over the controls
  and verify only Allow once or Deny receives the tap. Close the dialog
  and verify the controls work again.
- Open an editor or a dictation key dialog above a mod dialog. Check that
  the mod hides while the form is open. Use the editor's color picker and
  the key form's dropdown. Dismiss each form and check that the mod
  returns with its state intact.

## UI-03 — Hold to drag and position persistence

A normal tap performs the action. Hold (currently 350 ms) then drag to reposition,
with feedback when dragging starts. A drag must not toggle the keyboard or open a
chooser on release. Accidental movement before the hold threshold cancels the click.
Test pointer cancellation, extra fingers, dragging to edges, and restarting/reconnecting.

Remember unobstructed positions and adapt to keyboard space without permanently
rewriting normal positions. Preserve Graffitty’s grouping behavior.

## UI-04 — Repeated keyboard transitions must not drift

On both a phone and a different-geometry device:

1. Place buttons near the bottom, side, and center; record screen/window bounds,
   unobstructed reference dimensions, keyboard insets, and displayed coordinates.
2. Open/close/reopen the keyboard at least ten times, including rapid transitions.
   On Android with animations enabled, test the first tap after cold start in
   both the server address field and the terminal. The keyboard must stay open
   through its first zero-height animation frame. Type a character, dismiss
   with Android Back, and verify a single tap opens it again.
3. Repeat with toolbar expansion, Programming Mode, rotation, background/resume,
   and different IME heights.
4. Drag a button while the keyboard is open, hide it, and reopen it.

Expected: buttons remain reachable above the keyboard and return to stable intended
positions when hidden. They must not creep upward or become impossible to drag down.
Temporary IME resize/pan frames must never become a larger/smaller permanent reference
canvas. Do not subtract keyboard space twice. On Android, account explicitly for
`adjustPan`/`adjustResize` and negative window offsets; overlay-managed avoidance must
not compete with automatic system panning.

Graffitty receives Android inset/layout and IME-animation notifications; opening,
closing, changing editor focus and rotating must update the workspace, dialogs and
floating controls without a frame loop reading keyboard height. Check Android
26–29's layout notification path as well as Android 30+'s IME inset path.
After background/resume, dismissal waits for both resume and window focus, retries
at most three times at 250 ms intervals, and releases reserved space immediately.
Explicitly opening the keyboard or a confirmed hide after returning cancels outstanding dismissal attempts so a later form keyboard stays open.

On iPadOS repeat steps 1–4 with the docked, floating and split keyboards.
In Stage Manager, resize the window while the docked keyboard stays open.
Only the covered part of the window should be reserved. A window entirely
above the keyboard should keep its full height. With a hardware keyboard, iPadOS shows
only its shortcut bar (at most 120 points): the terminal stays above it and
the touch key row is hidden. Detach the hardware keyboard while typing; the
key row and the full on-screen keyboard inset must return.
With a hardware keyboard, rename a session from its menu and type Korean at once,
without tapping the name. Syllables must form from the first key, **Ctrl+Space**
or **Globe** must switch the language, and the full on-screen keyboard must stay
down. Tap the name: the on-screen keyboard may open. Repeat after opening and
hiding the on-screen keyboard, in a window for each connected server.
Opening the installed SwiftKey Polyglot keyboard in Programming Mode must also
complete its modifier handshake across the two application processes. A private
keyboard Parcelable must never crash Graffitty; malformed messages are rejected
and ordinary text input remains usable. Repeat the ten open/close cycles after
updating both applications, without clearing either application's settings.

On a foldable inner display with the keyboard open, zoom out and fit Main View
again. Record the first frame through the end of the animation. The outline
and pane edges start at the last painted aspect ratio and resize together.
Repeat with a delayed layout acknowledgement and with the keyboard closed.

The main-area scenario measures visible tab/tool bars, docked panel edges and
keyboard space independently of production fit helpers; the floating menu does
not reserve a full-width row. Verify the actual viewport orientation in both
portrait and landscape, including desktop simulation.

Regression history: a few stable cycles on one phone did not prevent drift on the
other device. Preserve the mixed-device test instead of claiming universal success.

## UI-10 — Four fold-size/orientation position profiles

Graffitty Android retains four independent layouts: cover portrait,
cover landscape, inner portrait, and inner landscape. Each has its own saved button
positions and reference canvas. Key by physical display size and orientation, never
by keyboard-reduced viewport or app window size. Reverse portrait
and reverse landscape reuse their corresponding orientation profile.
Graffitty iOS uses the same physical-display profiles: portrait and landscape
positions remain independent on an iPhone or iPad, without a foldable requirement.
New profiles start from default positions, not another profile's later edits.
Move buttons differently in all four configurations, cycle them ten times, and
restart the app: each configuration must restore its own layout. Keyboard and
toolbar changes must not change the profile.
Rotating or folding during a drag cancels it rather than saving old coordinates into
the new profile. This supersedes the previous rotation-shared two-profile policy.
The profile key (`WxH` of the oriented display), its file (`<base>.display-WxH`)
and seeding from the unqualified default file come from scene-core
`floating_profile`; the desktop keeps the base file.
Unit tests with injected display sizes do not constitute a physical fold/unfold pass.

## UI-05 — Menus and confirmation dialogs

Graffitty confirmation-dialog actions form a compact group at the right edge.
On phones, complete buttons wrap into additional right-aligned rows rather than
stretching across the screen or breaking words such as French `Annuler`. Keep
the primary action last and preserve keyboard focus when rotating or changing language. The
session-close action reads `세션만 종료` in Korean. Only local desktop window-close
dialogs offer `서버 전체 종료`; remote/mobile connections never stop the remote
server. Check portrait and landscape, all languages, and keyboard-safe bounds.

On macOS, repeat Close Window while a detachable window is asking to close
or quit. Verify the native sheet offers only **Detach** (or **Detach and Quit**)
and **Cancel**. Cancel must dismiss both prompts and preserve each shell.

Graffitty's main menus, pane-title, hyperlink and Chromium context menus, including
late-created submenus, must use the same rounded popup chrome and opening fade.
On Android and iOS, hold and release an HTTPS terminal link. Copy Link Address
must copy the full URL without navigating. Open in Browser hands it to the device.
Show in Graffitty Chromium opens one browser pane in the source workspace.
Repeat with a remote file link and verify only copying is enabled.

**PNG pages must not blink.** Connect to a server without a hardware video
encoder and open a page that keeps changing. Open Session information and check
that it ends in **PNG**. Record the screen at 60 fps for 10 seconds: every frame
shows the page, never the empty pane.

The mobile browser toolbar still omits Open all tabs in Chrome. Open Session information through More
options. Verify navigation errors appear even with information switched off.
With two tabs open, tap the inactive tab, then switch back the same way.
Each press selects its target once. Releasing keeps that selection.
Tap the active tab twice. The first release arms the prefix and the second
clears it. Neither tap selects the tab again. No test counts the selections for
these four taps.

Hold the tab × to open its menu and release to leave the tab open. A short tap
closes as usual. Close Tab has red text and a red trash icon. All rows fit when
the screen has room, including when a subtab title wraps across several lines in the
middle of a long path. A touch menu with subtabs grows to fit its titles up to
70% of the viewport width. The subtab number shares the first line with its title.
The menu scrolls when the screen or keyboard limits height.
On touch, a finger resting on a row shows its pressed background. Lifting over
that row runs it once. Sliding off the row clears the background and cancels
the press: sliding back does not re-arm it, and lifting there runs nothing.
Lifting over another row, scrolling (even back onto the row), a second finger
or a cancelled touch clears it and runs nothing. Check the main menu, a submenu and
its Back row, the pane-title menu, and the hyperlink and Chromium context menus.
Touch menus show outlined unchecked squares or radio circles before focus, with
distinct checked and disabled states. Toggling updates the indicator without moving
the label or replacing a command icon; ordinary commands have no checkbox.
On Android (phone and tablet) and iPad, open the ⋯ menu's
View group: the panel toggles (Agents, Pane Status, Resource Monitor, Status
Line, Messages, Notifications, Sessions) sit under a
localized **── Panels ──** heading, with a plain line after the group and
before **Fit to Pane**. The heading cannot be focused, tapped or selected with
the keyboard. Repeat in Korean and one other language. On desktop, the floating
(Windows/Linux) and native (macOS) View menus show the same group between plain
separators, with no **Panels** heading.
Narrow/compact pane headers retain the title and only the × action, rather than
squeezing a partial toolbar. Widening restores the full action group. The bundled
`pane-header` mod paints this chrome without changing its visual geometry.
With touch controls, a compact (zoomed-out) header shows only its title: no ×,
so a stray tap on a tiny target cannot close a pane; a merely narrow pane at
normal zoom keeps its ×, and zooming back in restores the action group.
On touch, a lone tile has no expand arrows. Split right, tap the unfocused
tile’s diagonal arrows once, and check that it fills Main View. Tap Restore
once and check that both tiles return to their original sizes.
Toggle Floating Pane Physics while the first tab is still settling. Verify
that the View menu unchecks without a revision error. A new tab should keep
its default. Return to the original tab and enable physics from the palette.
Toggle twice before the first reply arrives. The menu and palette should
reflect each choice immediately, and physics should stay on after both replies.

Captured pane-header drags use the displayed camera projection, including zoom,
pan and tilt. Drag into another tab/window and back into the source workspace:
the grabbed point stays under the pointer, with no SubViewport screen-transform
warning. Release must reach the original pane even when a hover preview hides it.
A header drop must land even when the workspace changed during the drag. Focus a
different pane by keyboard or from another client mid-drag, then drop a stashed
pane outside Main View (physics on, one Main tile): the pane stays where it was
dropped and the other change stays. Move the same pane from another client
mid-drag instead: that move wins and the dragged pane returns to it, with no
half-applied drop.
Start dragging a tab, then close the session, switch sessions externally,
lose the connection, or lose window focus. Each must dismiss the preview,
drop hints and any temporary tear-off window. Releasing the pointer must not
move a tab. On touch, losing window focus while pressing, holding, or dragging
a tab or its × must cancel the contact without opening the tab menu, leave no
stuck drag state, and keep subsequent taps and drags working.
A hover preview initiated by the drag itself must keep the drag alive.

Move the focused pane from a second client while the first is typing.
Before the first sees the transfer, send keystrokes, paste and a theme update
to the old pane. The server must reject all three. The destination must
receive only its own input, and the original window must accept input in
the remaining pane without repeated errors. An unrelated client targeting
that pane must still get a workspace error.

Send an OSC notification from the source tab, transfer the tab, then
send a different notification. Each destination viewer should receive
only the second notification, exactly once. Repeat with the last tab
in the source and confirm the destination stays selected.
After a hover preview, drop a tab on the revealed tab strip. It should
move there. Repeat by dropping on the desktop. The detached window
must show the original tab and the preview must close.

Hold a pane or tab over another session's row in the Sessions panel until its
preview replaces the window, then drop. The destination stays on screen with no
camera/tab-switch flight; the hidden source never draws over it (no ghost of the
previous view); and the moved pane
renders live text, never stale texture memory. Repeat in Flat 2D and Flat 3D,
and for drops into a new or existing session without waiting for the preview.
Drag a window’s only tab over a same-server session row in a second window.
After the preview appears, move onto the revealed tab strip. The source
window should stay still and the tab should dock on release. A row on a
different server must leave the whole-window drag intact.

On desktop, at small zoom, click the × where the enlarged title overlaps it:
close must fire exactly once, never begin a title drag. Repeat with tilt, touch
scaling, and after widening; verify left/right and above/below split tap/hold
routing remains intact. On touch, press and hold a split icon until the
reverse split appears, then lift: exactly one pane is created (left or above),
never also the tap's right or below pane.
Workspace tabs on touch: with many tabs on a narrow phone strip, the selected
tab always shows its × beside its number (no hover is needed), and inactive
tabs show only their number. When the tabs cannot all fit at that width, the
strip scrolls instead of hiding the ×. Tap the number to select and the × to
close; neither tap may trigger the other.
On desktop, click the wire's queue indicator to open Queue Inspector.
Ctrl-drag or Alt-drag from the same spot must start a reconnect without
opening the inspector. While the reconnect drag lifts the wire, its queue
indicator hides and stops taking clicks until the drag ends.

In Queue Inspector on desktop and touch, use a disposable wire with 63 pending
messages. Choose **Delete all** and leave the confirmation open. Queue one more
message, wait for the tab count to reach 64, then confirm. Verify the server
rejects the changed count and all 64 messages remain. Repeat with the wire
removed and recreated on the same ports while the dialog is open. Verify the
new wire retains its messages. Repeat with two pending messages. While the
confirmation is open, acknowledge one and enqueue its replacement. Confirm
and verify both remaining messages survive. Delay that response and try a
second deletion. Both delete controls must stay disabled until the first
error appears. Open a fresh confirmation and
verify it clears both. For **Delete selected**, check that only the confirmed
rows are removed and Cancel leaves every row intact.

On desktop, double-click a wire to insert a waypoint. Drag it clear of the
sockets, then Alt-drag the output from Read to Send and back. The waypoint
must survive both changes. Right-click the waypoint and remove it from its
menu. The wire must remain connected. Click the wire, edit the message limit
and deadline in Queue Inspector, then press Escape there to close it.
Run `uv run tests/gpui/e2e/run.py agent-graph/graph agent-graph/wire-menu` for wires, their
menu, moving a waypoint and opening the Queue Inspector. No app case reconnects a wire
around a waypoint, removes one from its menu, or types a limit or deadline. Check
those by hand.

Queue Inspector on touch: tap a graph wire to open it. With deliveries flowing,
the dialog must hold one steady layout and scale (no alternating frames). Toggle
**Pause connection**: the wire turns dotted, pending messages are cancelled, and
the switch follows a pause/resume made from desktop while the dialog is open.
Graph ports use the pane's projected height and actual touch targets, rather than
a zoom cutoff. At a three-terminal overview, spread all five outputs if their
44-logical-pixel targets can remain separate; only compact when the pane is too
short. Five outputs fit a 200-pixel pane even at quarter zoom. Zoom/pan and tilt
must keep wires attached to the displayed ports, preserve the selected output,
and avoid overlapping targets. At smaller heights, retain the compact port picker.
Repeat on phone and foldable in both orientations; desktop uses 28-pixel spacing.
Queue indicator: with a message waiting on a wire, zoom (wheel, pinch) and
type in Flat 2D and Flat 3D, in overview and Main View. The indicator stays on
its wire beside its socket on every frame. Apart from its slow pulse it never
blinks out, and it moves only where the ports compact or spread at the fit
threshold, not with jitter there. During a tab's graph drawing it appears only
once its part of the wire is drawn, and is gone before that part retracts.
Press and hold 18 pt beside an isolated straight wire on touch. Release in
place and verify the wire menu opens without panning or dragging a pane.
Repeat 25 pt away, then right-click 18 pt away with a mouse in desktop
mode. Neither action should open the wire menu. Check **Pause connection** turns the wire
dotted and the next hold offers **Resume connection**; **Remove connection**
shows a trash icon and red text (also on desktop, where this menu is app-drawn instead of an OS menu), and deletes only that directed wire. Holding on a reroute opens the reroute menu instead.
The pane-title menu marks each split item with the split icon plus an arrow
toward the side the new pane takes; header icons stay plain.
The pane-title
menu groups Rename/Fit, then Left/Right/Above/Below splits, then Filetree/Chromium/
Pane status, and finally Close alone after a separator. Reopening and late
pane metadata must preserve this order; non-terminal panes omit terminal-only
items without empty groups. It displays resolved configured
shortcuts for every bound action, including filetree. Filetree pane titles use
the server-side home directory (`~` or `~/…`), preserve literal `%` characters,
and do not abbreviate sibling paths that merely share a home-directory prefix.
Pane titles have no running/busy spinner: the title already conveys running
state. Preserve the static waiting/blocked indicator when no status strip owns
it; agent-list/status-strip indicators are unchanged.
Pane-title Close has a red trash icon and red text, plus the resolved client ClosePane binding (by
default Ctrl+Shift+W on Android), never a hard-coded Meta+W hint. Styling must
not change command routing, dismissal, enabled states or keyboard navigation.
Right-clicking a session in either the full or compact Sessions panel opens
Rename Session and Kill Session, without selecting that session. Rename edits the name in the row. Enter or an outside click saves it. Escape discards the draft. Compact session rows show the name on hover. Compact agent rows show computer, session, and agent title. Expanded titles show a tooltip when truncated. Kill Session
uses red text and a red trash icon and opens confirmation focused on Cancel.
Cancel preserves the session; confirming ends only that session on its owning
server. Other sessions and the server remain running. Killing the session a
local window displays keeps that window open and switches it to another live
session no other window shows (its previously viewed session first); it closes
only when every remaining session is open elsewhere, and the app quits only
when nothing is left to show. Repeat for local and remote
groups that contain the same session ID. These destructive menus are app-drawn
on desktop too. Their labels fit when opened from docked or narrow floating
panels; native menus may extend past the panel while staying within the screen.

Android menus are at most 320 logical pixels wide. Their height follows the
rows up to the available keyboard-safe viewport. Overflow scrolls. `PopupMenu` retains the command model; one shared `TouchMenu`
presenter owns layout, scrolling and activation across main menus and context
menus. Rows must not independently compete for touch ownership. A drag across
rows clears highlights, scrolls at the UI scale, and never activates an item on
release. Canceled touches and extra fingers also cannot activate items. A fresh
tap must still select exactly once.
While a finger is held on an enabled row, that row shows a high-contrast pressed
background (white 24%), visibly stronger than hover and readable under red
danger text. Nothing activates until the finger lifts, and only when it lifts on
the row it pressed. Slide just across a row edge (a few points) and release:
neither row activates. Sliding off the row, moving past the tap slop (a scroll),
a canceled touch or a second finger clears the highlight at once; sliding back
does not re-arm it. After lifting, a submenu under the old touch position
must have no highlighted row. Moving a mouse over it restores hover.
A resize or scroll keeps the highlight while the row stays under
the finger, and clears it once the row moves away. Disabled rows, separators and headings never show it. Check
the floating main menu, each submenu level, and the pane-title, hyperlink, tab,
wire and text-selection popups on Android and iOS. A mouse
press there still shows again on return, as desktop buttons do. `context_menu.rs`
(`touch_step`, `press_listener`) owns this for every presenter; touch lifts
activate there, and `on_click` serves only mouse and keyboard. Mobile submenus reuse the bounded presenter
with an arrow and a Back label. Desktop submenus open alongside their parent
(`context_menu.rs`). Hovering or clicking a submenu row opens it
and keeps the parent open. Right or Enter opens it on its first row. Left or Esc
closes one level. A command closes every level.
Keep disabled and checked states, shortcut hints and command IDs intact.
Direct shortcuts and prefix sequences such as `Ctrl+A, /` appear in a separate
gray column on the right. A long command name trims before the hint. Check
the floating main menu on Windows, Linux and mobile for purple checked boxes
and gray outlines when unchecked. On mobile, check that the View menu shows **Panels** between two horizontal
lines above **Agents Panel** and a plain line below **Status Line**. Neither
divider can receive focus or activate a command. On macOS, the View menu groups the six
panel toggles and **Status Line** between the same separators. There is no
standalone **Panels** heading. Open View with focus in the workspace and again
in a floating panel. Verify the commands available in the owning workspace stay
enabled and affect that workspace only. Copy and Paste follow the focused editor.
Cover phone/foldable, portrait and landscape, non-integer scaling, long
translations and keyboard-visible bounds.

Android Back while any workspace menu is open closes the menu/submenu stack and
collapses the expanded floating menu, consuming that Back without opening the
workspace manager. A later Back may navigate normally. Entering the workspace
manager by any other route must also dismiss workspace popup windows: the manager
and workspace menus must never remain visible together. Verify the main menu,
nested submenus, pane-title, empty-subtab, hyperlink, Messages/Notifications/Queue
Inspector text, Chromium toolbar `⋯` (`More options`), and Chromium address/find
in-app editing menus; do not treat hiding their parent workspace Control as
sufficient to hide popup Windows. While any of these in-app popups is open with a
terminal pane focused, terminal keyboard shortcuts must not preempt popup
navigation or Escape, and empty-subtab, Chromium toolbar, and selectable text
popups must dismiss on tab change, session switch/close, disconnect, and window
focus loss. Dismissing, folding, or hiding the Messages or Notifications panel,
clearing or aging out a notification card, or collapsing, closing, or deactivating
Queue Inspector (including its separate desktop window) must likewise clear any
hidden text menu so terminal shortcuts, Android keyboard input, and Android Back
are not blocked. With 1,000 notifications, open Copy on the oldest card and
post one more from another window. Verify the expired menu clears on redraw
and a menu on a retained card stays usable.

### Desktop tab tear-off

1. Start with two tabs. Drag one clear of the strip onto empty desktop space
   and hold. A full window should follow the pointer before release. Check
   the grabbed point stays under the pointer.
2. Release. Verify the same window remains in place, with the original pane
   IDs and live output. Look for a replacement window or a flash at release.
3. Repeat and press Escape before release. Verify the temporary window closes
   and the original order, selection and session ownership return.
   Also return to the strip immediately and cancel before the preview appears.
   Start a new drag on a different tab. Only that tab’s preview should appear.
4. Drag back into the strip to reorder, then try dropping into a sibling
   window. Neither drop should leave an extra window. Repeat with the last
   tab and verify the source window moves without duplication.

### Save and restore checkpoints

Expand a tiled pane into Main View and save a checkpoint. Restore it in a
new workspace. The corresponding restored pane must remain expanded.
Collapse it and confirm the original split layout is still available.

1. Connect to two servers with different layouts. In **Sessions**, choose
   **Checkpoints…**, the only checkpoint entry. It opens on **Save**. Drag the
   separate desktop window by its title beyond the workspace, then close it
   with its native close control. Closing must write nothing.
2. Reopen it. Desktop defaults to **This Computer**. Android and iOS list
   only connected servers. Every session of that server is listed and checked,
   with its tab, pane and agent counts. The map shows the selected session's panes.
3. Clear a session. Its row dims, the totals at the bottom drop, and
   **All sessions** shows a partial mark. Clear all of them. Save must be disabled.
4. Type a name and save one session. The notification names the machine and
   the saved path. Verify the file on the selected server has the name and only
   that session, and that the other machine's manual history is unchanged.
5. Switch machines in the dialog. The sessions and the map change to that
   server's. Switch rapidly while a response is pending. The other server's
   sessions must never show under the new name.
6. Choose **Restore** at the top. Switch between **Manual** and **Auto** and
   check each entry's name, age and counts against that server's history. Test a
   server with no checkpoints and two servers with identical checkpoint names.
   Restore one session of a disposable fixture and verify only the selected
   server changes, by that session alone.
7. In the map, drag, scroll, pinch, and use Ctrl/Cmd and the wheel. The corner
   button, a double click and choosing another checkpoint show every pane again.
   Switch session and tab. The blue **Main View** outline stays around the same panes.
8. Use only the keyboard: arrows, Space, Tab, Enter and Escape.
9. In **Restore**, rename a checkpoint with a right click or long press, F2 and the
   pencil. Type with an input method, undo, and use the edit menu. Escape or Back
   ends only the edit. On a phone the row stays above the keyboard, and Done saves.
   Rename one on another server, and one the server has removed.
10. Drag the divider between the lists and the map, also with a finger. Double-click
   it. Restart the app: the width is kept. In German and French no count is cut.
11. Disconnect the selected server during a request. Verify the client never
   switches the operation to another machine or reports a false success.
   The dialog offers **Retry**, in Korean **다시 시도**.

[checkpoint-viewer](../gpui/e2e/cases/sessions/checkpoint-viewer.py) replays the
parts that need one server.

### Chromium page widths after a touch close

Open enough Chromium pages that the tabs are narrower than their maximum.
Select the first page and tap its ×. Verify only that page closes. Start dragging
the first surviving page. Move below the strip and across the next page,
then hold past the two-second close timer. The tabs should keep their
widths. Release below the strip and verify the first two pages swap and
widen when the next timer fires. A fast drag-and-release or a sibling page
closing just before release must hold the committed drop order and clear the
hold as soon as Chromium reports that order. Repeat the drag and cancel it with a second
finger. No reorder should occur. Repeat on an Android device and an iPhone.
On macOS, interrupt a mouse drag with a system menu and release there.
Move back over the window and drag in a terminal. The browser pages must
keep their order and the terminal selection must follow the new drag.
Repeat under Flat 3D tilt and curvature. Drag to both ends of the strip
and check that the insertion point follows the pointer through autoscroll.
Click the address field or page list on a background browser pane. Check
that keyboard input targets that browser and leaves the old terminal alone.

## UI-07 — Command line and persistent Agents window

Tab-menu rows and command completion rows are rendered by the bundled
`tab-menu` and `command-line` mods. Native hosts retain keyboard navigation,
IME/text editing, touch ownership and activation. Verify tab pane-count taps,
drag cancellation, refresh during scrolling and completion matching after mod
rendering; a repaint must not steal focus or run a command twice.

New Agents, Sessions and Pane Status panels start docked left. Dragging out
floats those panels, and explicit saved placements or closed states override
defaults. Status Line is a titleless top/bottom bar, initially at the bottom;
it cannot float or fold. Exercise the floating-window checks below on panels
after undocking.

On a narrow phone and a foldable, in portrait and landscape, open the prefix
command line with the IME visible. Suggestions must page within the available
height; the input, selected completion and status must remain on screen even for
long labels. Select `Agents` through this command line, not a direct test action.

Each agent row group has a small, muted caption line above it: `server · session`
for remote agents and only the session name for this computer. The session uses
the user-set name, otherwise the server's automatic name, otherwise its ID.
Consecutive rows within a section sharing the same server/session show one
caption, so they read as a group; a change of either part starts a new caption.
No server label sits inside the row; long captions truncate with a tooltip.
Verify agents with identical titles on two remotes; selecting each must focus its
own remote/pane. Hover may swap the time for Pin.

Agents is a non-modal, draggable, resizable window. Touch-drag its title and drag
its unlabelled bottom-right resize area; assert width **and** height change, not
merely that the size differs. There is no triangle or Test sound control.
In compact and expanded layouts, click an agent once. Its pane must start
moving on release, without waiting for the double-click interval. A second
click on that agent fits once, upgrading a pending session switch in place.
Check that no delayed reveal follows. A triple click fits once and does
nothing on its third press. Only a pane already shown fitted may
toggle back. Repeat on connected rows, after a status refresh and with
touch taps. Clicking different agents in quick succession must reveal each
without fitting either. Pin and fold
controls must leave the camera unchanged.
Selecting an agent focuses its pane without dismissing Agents;
tapping another pane must allow normal terminal input while the list stays open.
In Multi-Monitor, reveal an agent on a peer display. Verify that the
receiving window selects its tab and pane and takes keyboard focus.
The initiating window must keep its original tab and pane.
Reading a completed agent on another connected device clears its completed row
and blue tab dot here. The server owns the receipt: a fresh client must retain
the read state, while a later completion becomes unread again. A remote read
must not change this device's pane focus. Reuse `android-agent-receipts` for the
automated Android/desktop check; human touch and orientation coverage remain
separate requirements.
Re-running `:Agents` closes the panel. Reopen it and close it with the title ×. Open and
close the keyboard repeatedly: do not dismiss it merely because a read-only,
non-modal window exists, keep the list reachable, and restore unobstructed geometry
without drift. Recheck after rotation. Record actual device evidence separately
from desktop-injected touch tests.

## UI-08 — Persistent Sessions window

1. Choose **View → Sessions Panel**. Verify that both **View** and **Sessions**
   show a checkmark next to **Sessions Panel** and only one panel opens.
2. Choose **Sessions → Sessions Panel**. Verify the panel closes and both
   checkmarks clear. Neither label changes.
3. Reopen from **Sessions**, then close from **View**. Check both menus again.
4. Run `:AllSessions` through the keyboard-safe command line. Verify that both
   entries are checked and that closing the panel with × clears both checks.

Drag a pane from a multi-pane tab onto empty Sessions panel space.
Check that only its connected group moves to the new session. Repeat
with a second window adding a pane to the split tab before transfer.
The server must reject the stale transfer and keep both shells alive.
If a transfer fails while the split group is unchanged, verify that the
group returns to the original tab with the same process IDs.

Select the second of two tabs. Reject its transfer locally before the
request leaves the window. Check that the same tab and pane are selected
and terminal output is still subscribed. For a request already sent,
select another tab before the failure arrives. Keep that later selection.

Reopen the panel. Confirm This computer first, then every connected or
saved remote, grouped by server rather than duplicated per attached session.
Group headers and compact strips use the server's reported macOS/Windows/Linux
icon, retaining saved platform metadata offline. Unknown platforms use a neutral
monitor, never a guessed OS or generic server-rack icon.
Connected dots are green/yellow-green; offline dots are gray and do not show
stale sessions as available. Fold/unfold groups. Select sessions with identical
names on different servers and confirm the correct server and session receive
subsequent input. Session selection leaves the window open.
Pan and zoom differently in two sessions, then switch immediately between them:
each session restores its own viewport, including its tab views, without resetting
to Main View. Repeat through `$session` and CLI attachment. A session left fitted
stays fitted; newly created sessions start fitted. Other windows keep their own
views, and a rejected switch does not change the current camera.
While viewing server A, disconnect and reconnect background server B using a
disposable network fixture. B restores its session and list rows without changing
A's active tab, focused pane, camera, or starting/canceling a session transition.
Repeat with B's first automatic attachment. Explicitly choosing B must still
switch normally. Repeat through app background/resume with several servers.
Choosing a session from the panel, Switch Session menu, or shortcuts while a
remote initial restore, `session_new`, detached-window switch, or tab transfer
is in flight must keep the user's latest selection—including returning to the
original session before `session_new` or detach finishes—without restore
retries, transfer landings, or `session_closed` fallbacks overwriting it. If a
Sessions-panel switch times out after 10 s, a late `session_switched`,
`session_closed`, or disconnect must clear "Could not switch session", and a
late error reply for a timed-out or superseded switch must not add an error to
Messages or open a failure dialog.

With two clients, rotate or type on the phone while the desktop shows a different
server, session or tab. Verify the desktop keeps its tab, focus, main area and
terminal grid. Then show the same tab on both, each focused on a different pane.
Connecting or rotating the phone keeps the desktop's area. Typing or touching on the
phone fits only that tab to the phone; other tabs keep their areas and the desktop
letterboxes it. Input on the desktop takes it back. While someone keeps typing,
clicking or scrolling on the owning client, input on the other client keeps the
owner's area and the owner's terminal grids do not change; three seconds after
that input stops, the next input takes it. A finger that lands on a pane's title
or a divider takes it only when it lifts, so nothing moves from under it. While the claim is pending, the
pane frame stays at the current owner’s size. After the desktop takes over,
a late resize from the hidden phone must leave both the frame and the PTY
at the desktop dimensions. Repeat with both clients at the same size. A tap or
IME commit can take ownership after the quiet period even if no resize is needed.
A drag or wheel scroll can extend the current owner's hold but cannot take it
from another client. During monitor reassignment, keep the previous frame and
grid until the server confirms the new owner. In Overview, input on either
client keeps the current Main area. Drag a floating pane edge in Overview and
verify that the owner can resize its terminal without claiming Main. Dragging the edge of a floating terminal in the owning window still
reflows that terminal during the drag.

With tiling off and physics on, enter Overview and create a terminal to
the right of the focused pane. Stay in Overview while the new neighbour
slides right. The original pane stays fixed and the two panes settle
without overlapping. Repeat with a stashed pane beside Main View.
Pan the desktop a little at Main's zoom (trackpad, hand gesture, or a focus
jump to a pane outside Main and a click back), then type in a pane inside Main:
the window returns to Main View, claims the area again, and every tiling gap
matches the configured gap. Zoom out first instead and type: the window stays
in Overview with the blue Main border shown.

Agents' elapsed times use the server-recorded status transition, including agents
in unshown sessions. Reconnect after an agent completed while this client was
away: its age must include that gap, and opening the row must not reset it.
An agent whose transition time is unknown shows no invented elapsed time.
Compact session labels show actual server session IDs without the `$` prefix, not
list ordinals: gaps such as 0, 2, 3, 4 remain intact within each server group.
The per-server + opens the existing new-session flow for that server only.
With enough rows to overflow, swipe starting on a session button, group header,
and blank list space. All must scroll, without switching sessions, folding groups,
or opening a server. Repeat after list refresh, in compact mode, and after docking
or undocking. A fresh tap after scrolling must activate exactly once. The shared
scroll owner must follow the live content into its new viewport; footer actions
and scrollbar dragging retain their own input handling. Repeat for Agents.
Use dense list spacing (4-pixel body insets, 28-pixel agent rows and 32-pixel
session rows), with no empty resize footer. Hide **Add server** entirely on mobile.
On desktop hide its footer when fewer than five session rows plus a group header
would fit with the action present; use viewport capacity, not the number of saved
sessions. Resizing across that threshold must not oscillate. When shown, the
footer says **+ Add server** and opens the normal workspace manager.
Desktop and Android share the same responsive server-card browser and separate
editor page, not a desktop-only two-column manager. Verify 320/390/840-point widths,
Back clearing unsubmitted passwords, and closing the manager without disconnecting
live sessions. Connection cards show server identity, address and connection status
only, with no session label or number. Last-session, tab, focused pane and camera
selection remain internal view preferences: returning through the manager or
reconnecting restores the previous view without displaying those details on cards.
Desktop-only local-return/startup/new-window actions remain available. Give the
button real layout width: a clipped label in a zero-width control is not a visible
action. Keep it pinned outside the scrolling list. In compact mode, when the
platform/height policy permits it, show **+**, with localized **Add server**
tooltip/accessibility name; hide the spacer and resize grip. It must fit the 44-pixel
rail without widening it. Verify visible bounds and activation at 1× and 1.5×,
floating and docked, through repeated narrow/wide transitions. Opening/error status
appears above the footer without moving or resizing its Add server button.
Drag saved-server headers in Sessions, or server cards in the workspace manager,
above/below another saved server to reorder. On touch, hold 350 ms before dragging;
ordinary swipes must still scroll. Workspace-manager card bodies have no tooltip
repeating their name, address or connection status, including while held
still before or during reordering. Keep those details visible and available in
the card button's accessible name; retain the separate Server actions hint.
This shared card behavior applies on desktop, Android and iOS.
In the workspace manager the card itself lifts
(raised, slightly enlarged) and follows the pointer; the other cards slide apart
to show where it will land, and it glides into that gap on release. Holding it
near the top or bottom edge scrolls the list. Releasing must not open the
server; Escape or a second finger returns the card to its place. The same
saved order must appear in both views immediately and after restart, with This
computer fixed first in Sessions. Move all saved sessions of a server together;
preserve credentials, selected sessions, live connections and folded groups.
Check canceled drags, extra fingers, focus loss, scrolling before the hold, and
failed saves; none may silently reorder or trigger a connection/group toggle.

Repeat UI-07 movement, both-axis resize, keyboard-cycle and narrow-screen checks
for Sessions. Agents and Sessions share floating-window chrome and geometry;
regressions must be checked in both. Offline servers lead to the existing server
manager; this must not clear credentials or silently connect without the normal
authentication path. The automated multiserver fixture covers grouping and
selection; it does not establish physical-device touch usability.

## UI-09 — Shared list docking and workspace/manager isolation

On desktop, set a built-in panel's title and `place = "none"` in a fresh
profile. Check it opens floating, retains its position after close and restart,
and displays the configured title. Disable it and check that OpenPanel cannot
reopen it. Repeat with a saved layout missing that panel and with an explicit
closed entry. Only the missing entry should follow the configured open state.
Restrict the status line to one side. Both drag and restore must respect it.

Check **Agents Panel**, **Pane Status Panel**, **Resource Monitor Panel**,
**Messages Panel** and **Notifications Panel** under **View**. Open and close
each one. Verify that its name stays fixed and its checkmark follows the open
state, including when closed from the panel itself.

Status Line is a special bar: no title row, close button, folded state or
floating window. Verify status content is visible at 32 pixels and after
resizing above 100 pixels using the actual inner edge. A click, double-click
or double-tap must not hide or detach it; its feature buttons remain clickable.
Drag its background bottom-to-top and back, preserving its height. Release in
the middle, outside the window, or cancel: keep the original dock. Only the
View → Status Line toggle hides it. Toggling back restores its edge/height.
Restore a saved folded bar and verify its contents are shown; a disallowed
floating placement must use its default dock. Check desktop mouse and Android
touch paths independently, at 1× and non-integer scale, then
on a physical device.
Point at it and press the font size keys: its contents, height and reserved space
follow from 0.5× to 3×, and reset restores them. Close it zoomed and restart: it
stays closed, and reopens at that size. Repeat the keys over a panel's title, a
folded panel, a floating panel and an added bar. Replay with `integration/panel-zoom`.

Click/tap a docked panel title without moving: only that panel folds to its title.
Tap again to restore its expanded proportions; adjacent panels use released space.
Repeat for top/bottom bands and native/embedded floating windows. A floating panel
rolls up without moving its title and restores its previous size. Close/reopen and
restart the frontend: folded state survives. Drag beyond the movement threshold,
return to the press origin, then release: it must remain a drag. Canceled touch,
Escape, focus loss, close-button clicks and a second contact must not fold.
Test at 1× and non-integer scale, including a press/release within a single frame.
Floating panels use application-drawn titles; folding must not depend on global
pointer polling, including on Wayland. Touch-emulated mouse events must not
cancel or duplicate a tap. These checks are separate from shrinking an entire
sidebar into a compact rail.

On Android, compare the Agents panel titles `gyp graph` and `gyp graph 한글`.
Narrow and widen the panel until the Korean suffix disappears behind the
ellipsis and returns. The Latin baseline must stay fixed within each row.
Check that the bottoms of g, y and p remain visible at both widths.

With no saved layout, set the Agents panel width to 260 and open a second
panel after it on the same side. The sidebar starts as a compact rail and
expands to 260 logical pixels. Opening another panel preserves that width.

Translucent mod panels blur the parent scene both docked and floating embedded,
using `background_blur_radius` (0–64; 0 disables). Verify at 0, 12 and 24 while
moving/resizing, docking/undocking, rotating, and switching workspaces. Text and
controls must stay sharp, with no doubled tint, stale blur rectangle, pointer
interception or capture feedback. Closing/hiding removes the floating backdrop.
While a drag hovers a dock, the live preview already shows the docked tint and
blur. Releasing onto the dock must not change the panel's transparency or make
its glass appear.
Other embedded windows are composited later; their content is not part of the
parent-scene blur. Desktop renderer/fixture tests are not physical-device passes.

On desktop, Agents, Sessions and Pane Status float in **real native, resizable windows**.
Drag the application title to an edge to preview docking; release to dock. Leave
the preview and continue moving; release outside the workspace and cancel with
Escape/focus loss. Native preview must retain its original input stream until
release. Test OS-delivered mouse events separately from viewport injection.
There is no docking button. On Wayland, native movement and edge resizing use
the compositor; global-position docking is not available. Docking reserves
**main content only**:
menu and tab-strip widths must not change. Sidebar outside margins and spacing
between stacked tools use the client's configured tiling `gap`, including zero.
Apply this to Agents, Sessions and Pane Status on desktop and mobile. Reserve
the outside margin with the sidebar width, without doubling the main tiling area's
own gap. Changing the gap must update both live panels and previews; narrow rails
retain their minimum panel width and resize targets. The invisible sidebar width
resize target spans the entire configured gap and extends into both the sidebar
and adjacent terminal (5 logical pixels on desktop, 16 with touch controls). Dragging
from the outermost terminal edge resizes the sidebar on either side, instead of
starting a terminal resize or workspace gesture; no visible vertical bar is added.
The preview must equal the committed
rectangle, including above/below insertion into an existing stack. Move the actual
live controls and their actual title header into the read-only preview while
neighbors rearrange immediately, not a blue overlay or a duplicated snapshot.
Expanded previews include the title; narrow strips keep the header hidden.
Preview layout is owned by the destination side and extent, not the source window's
width or committed side. Hover through compact/expanded top/bottom bands and
narrow/wide side rails without dropping: Pane Status must show the destination's
row/rail/readout, and Agents/Sessions the destination's list form. Side panels
turn compact only below 80 logical pixels wide (floating or docked, phone or
desktop); a 120-pixel sidebar still shows full names. Repeated drag
frames and deferred container resizing must not revert the form or inflate preview
bounds. Cancel restores the source layout; commit preserves the preview's form and
bounds. Repeat from floating and already-docked sources. The
dock/preview header is 20 pixels tall with 11-pixel text; embedded floating chrome
is 24 pixels with 11-pixel text. Native OS title bars keep their system metrics. The source floating window (or old
dock) must disappear while the target preview is active. Status/time changes must
remain live. Moving outside the target restores the floating presentation under
the pointer without ending the drag; release commits, Escape/canceled touch
restores it. In one continuous drag (mouse and touch), take docked Sessions from
the left sidebar into the right sidebar's preview, keep going farther right past
it, and release there. Exactly one Sessions copy remains: the floating window
under the pointer, with no left dock, right dock, preview or second window left
behind, and its list stays live. Leaving the workspace or closing a panel mid-preview must not leave
an orphaned preview, lose its content, or show a panel on the manager.
Drag docked
titles to reorder, move sides, or detach into a native window. During detachment,
the pointer must remain in the floating title bar, not jump into the body; fitting
the window to a display must not change the grab position mid-drag. Drag inward edges
to change sidebar width and horizontal dividers to change stack proportions.
Proportions survive main-window resizing. Hovering/dragging a divider shows the
correct resize cursor. The vertical sidebar resize edge is completely invisible,
including on hover and while dragging. Horizontal stacked-panel separators are
also completely invisible, with no line or bar. Their hitboxes span the full
configured gap and extend into the preceding panel (5 pixels desktop, 16 pixels
mobile), without stealing the next panel's title/close controls. If the
preceding panel is folded, stop at its header. Verify a click near the
bottom of the close button closes that panel, including in a folded top
row at larger text scales. Dragging the gap must still resize the stack.
Check the gap center and both edges, including zero and large configured gaps;
these touches must resize the stack rather than drag a title or reach a terminal.
Obvious resize, title-drag and close controls have no hover tooltips; retain their
accessible names. The shared dock close button has a red background and white
close glyph on hover/press, returning to transparent when the pointer leaves.
On the left sidebar, press the center and rightmost pixel inside the close
button. Both must close the panel without resizing. Drag the adjacent
invisible edge and verify that only the width changes. Cancel a press by
sliding off the button. Check that the red fill clears and the panel stays open.
On touch, hold Clear in Notifications and Open log or Dismiss in Messages.
Each button must show its pressed fill immediately. Slide off and release
to cancel. Check that the fill clears and the action does not run. A tap
inside the same button should perform the action once.
For mod rows with a pressed style, check for immediate feedback on touch
down and a return to rest when a scroll starts, without activating the row.
Keep full-name/status/pin tooltips and command/shortcut hints.
On desktop, move Agents to the right and hide the side panels. Once the
slide ends, all four workspace insets must be zero. Show the panels and
wait for the slide to finish. Agents must occupy the right edge again.
Drag the first workspace tab into the last quarter of the second tab.
Verify the server puts the first tab second. The middle half of a tab,
including its 75% boundary, is for hover preview.

Escape cancels dock drag/resize. The sidebar can shrink to 40 pixels, with a
44-pixel collapsed width. There are no expand/collapse arrow buttons; drag the
inner resize edge outward to expand. Under 160 pixels hide titles/groups and
show numbered compact rows (agents retain status glyphs). Strip padding must not
force a wider minimum, including when the list needs a scrollbar. Reopening via
its command can restore the last expanded width. Closing the final dock releases
its inset. Reopening restores its last side/order/proportion; restarting restores
saved open/folded panels. View → Agents Panel and `:Agents` use the same list.
The tab-chevron tooltip names `:ShowAllTabs`, which opens that same menu.
Check Chromium, session switches, HiDPI, small-window fallback and independent
layouts in two application windows. Cross-main-window merging is not implemented.
Double-click the main custom title area to maximize and restore its previous
size/position, not enter fullscreen. Native floating title bars use OS double-
click handling (including OS preferences); verify it on each platform.

Pane Status uses the same docking/window lifecycle, not a separate draggable
overlay. Pane Status, Resource Monitor and the status line also support top and bottom docks:
drag to either horizontal edge of the terminal main area (the top is below the tab
bar). The status line is top/bottom-only; Agents and Sessions remain left/right-only.
Both destinations span only the space between the sidebars, respecting the
configured gap; sidebars keep their full height. A band holds several panels:
dropping on a band panel's left or right half places the dragged panel beside it
in the same row; dropping at the band's outer edge adds a row above (top band) or
below (bottom band) the existing rows. Each row's terminal-facing edge resizes
that row alone, so a status line can be one line or two while the monitor keeps
its height; the invisible divider between side-by-side panels changes their
proportions. Rows, placement and heights persist. The Sessions, Agents, Pane
Status and Resource Monitor contents and the status line are JavaScript panels drawn from one Rust draw
list (docs/developers/automation-and-extensions/mods.md); their text cannot be selected or copied.
The invisible terminal-facing edge resizes height: drag down for a top dock or up
for a bottom dock to grow it. It blocks terminal gestures across the gap. On
touch it reaches fully into the gap but only a quarter of a thin band's height,
so a compact status line's switches stay tappable. At 100% panel scale, shrink
Pane Status to 85 px high and check for one row. Restore it to 100 px high
and at least 80 px wide to see the header again. Repeat at 150% with both
thresholds scaled by 1.5. A compact band has no title
row: a finger on one of its controls presses it, and only its passive areas
(labels, padding) start a move/undock drag. Preview,
cancel, undock, close/reopen, manager isolation and persisted placement/shared band
height use the same lifecycle. Resizing the application must never float an
already docked panel, even below the preferred content size. Keep dock ownership,
preferred widths and stack proportions through shrink/expand cycles; only an
explicit undock action changes ownership. Terminal layout, pointer hit testing and camera
framing exclude all reserved edges, including during zoom and dock resizing.
Verify neither/either/both sidebars, moving between top and bottom without stale
reservations, narrow phones, and insufficient-height retention of existing docks.
Reject new dock placements that cannot fit, rather than detaching existing panels.
Both targets are 32 logical pixels on desktop and 56 with touch controls.
The monitor follows the focused terminal/Chromium pane without losing its placement
when changing worlds or sessions. It re-renders only when a published value changed.
Do not show Select all, Copy selection or Resume updates buttons, a paused warning,
the copy-instruction tooltip, or the sampling interval.
Long readouts wrap and scroll
without resizing the user's window. A compact rail shows CPU and memory values using
the same icons as the status strip, with six logical pixels of padding on each side.
At minimum rail width, icons stack above values; wider compact panels place icons
beside values. Show the focused pane ID and the shared agent/node badge too, including
provider/node identity, status and available duration/history. Clear the previous
badge when switching to a pane without an agent. Keep full details in the tooltip.
A top/bottom band shrinks to 32 logical pixels. Below 100 logical pixels it hides
its title row and shows the same pane ID, CPU/RAM icons and values, and agent badge
in one status-strip row. Normal CPU values must not shift the row. With no title row,
the body is the move/undock drag target (double-click floats). Growing the band
restores the full readout. Verify docking beside/above Agents and Sessions, live
updates, close/reopen and saved placement, manager isolation, and zero input leakage.

Android shares docking and persistence with the desktop.
Dock layout follows panel minimum-size, visibility and host geometry changes.
After the layout settles, an untouched panel must not keep recalculating its
layout. Resource samples, pane changes, connection state and saved-server edits
must refresh their mods immediately through notifications, including while docked
or folded; opening a panel must not be necessary to refresh stale data.
Floating mobile dialogs have no painted resize border or triangle/grip. Only
left/right/bottom edges and the two bottom corners resize, using invisible
16-logical-pixel hit areas. The top edge and top corners never resize: they remain
available for normal title dragging (and the title close button). Native desktop
windows retain their OS resize behavior on every edge. Verify axis-correct resizing,
minimum sizes, viewport bounds, cancellation, and 1×/1.5× input coordinates.
On desktop with a mouse and on iPad and Android with touch, connect to a remote server.
Open a shell and a full-screen TUI side by side. Drag each sidebar edge.
The pane backgrounds follow the edge continuously. The TUI keeps its
last painted frame until it repaints, for at most 300 ms across repeated
resizes. Record a slow drag and a quick reversal with an idle zsh prompt.
Repeat after running two commands that print output. Restart the session
server with the shell still open, reconnect, then repeat with a fresh
multiline OSC 133 prompt. The last prompt must stay visible during resize
before the shell redraws it, just as it did before restart. Check frame by frame
that a completed reflow, typed character or explicit clear appears without
a prompt-specific delay, even on lift. During a resize, an erase and redraw
less than 1 ms apart should appear together, including across drag steps.
A clear with no redraw must become visible. Earlier output
must remain intact. Terminal lines rewrap during
the drag, one reflow at a time: the next
waits for the previous one's `layout_applied`, so a slow drag never sends one
resize per move. Live output keeps updating. The lift reflows to the final
width at once, also with an idle shell. A cancelled drag (second finger, focus
loss) restores the width and the grid at once. Also lift after hiding the docks
with Cmd+B mid-drag: Main still reflows to the new width when they show again.
Release, relaunch, and reconnect to the same server. Check that the width
persists and Messages shows no permission error. Both dock preferences and
per-server window placements must stay under Application Support/state.

Title-drag to an edge to dock, resize sidebar width and stack proportions, then
undock into a reachable floating window. A floating window may be pushed partly
off the screen (a phone has no room to keep every window whole); only a
44-logical-pixel piece of its title must stay inside the usable area, and the
title row may never leave it vertically. Dragging it back makes it whole again.
The keyboard inset applies the same rule: the title stays above the keyboard,
the body may not. Verify larger
touch targets and enough remaining main content on phone-width screens. Drag at
1× and non-integer UI scales: the floating title must follow the same finger
one-to-one, with no acceleration or grab-point jump when leaving a preview.
Empty mobile edges have a 56-logical-pixel docking target. Undocking must start
following the finger before release, rather than teleporting on release. Repeat
UI-07/UI-08 keyboard, rotation and focus tests on phone and foldable.

With a left dock, right dock, both docks, and after changing their widths or
closing them, repeat typing zoom and manual zoom/pan. The **entire cursor cell**
must remain in the unobstructed main-content rectangle, not merely inside the
full window behind a sidebar. Preserve one full-window projection/input coordinate
system; apply asymmetric viewport bounds to camera following rather than adding
widget-specific cursor offsets. Check actual rendered cursor pixels, pinch-anchor
round trips, and that camera effects never modify saved manual navigation.
With Effects → Zoom mode → Adaptive zoom, fixed typing zoom must not stack with
content fitting. Launching and quitting nvim (alternate-screen clear followed by
progressive repaint) must not oscillate in/out: content growth reframes at once,
while a smaller footprint is adopted only after it has stayed unchanged for
600 ms. A real `clear` therefore still retargets. Type into a sparse pane while the workspace is zoomed far out:
fit that pane's tracked content with breathing room, without modifying saved
manual navigation. Grow and clear output during the typing hold; each change must
retarget an animated fit. Dense content uses less automatic magnification than
sparse content, but typing must never shrink below the resting manual view just
to fit padding. Test full-grid content with and without docks, and existing manual
magnification above the automatic cap. A dense pane viewed from overview should
still approach a useful scale. Repeat with side/bottom docks, keyboard insets, alternate screens, and
switching focus between panes. Idle returns to the original overview; selecting
Typing zoom restores the fixed authored behavior. Verify both Flat 2D and 3D.
Enable pane enlargement, tilt, drift and saddle curvature together, with asymmetric
docks. Final projected tracked content must remain in the usable area; reduce tilt
before widening the view. Only real geometric overflow, not comfort padding, may
require a final scale below the resting view. Check every animation frame, actual
rendered edges and inverse hit testing. Particles/glow outside content are not fit
bounds. Exercise changing content and turning individual effects off without jumps.
Cursor containment must hold throughout each zoom frame, not only after the camera
settles. Repeat with cursor jumps to both pane edges while typing, and dock width
changes while zoomed. Use the same unobstructed workspace-region geometry for fit,
inverse projection, pointer hit testing and non-pointer pane placement; sidebar
pixels must not become available main-area space. Do not warp the OS mouse to hide
coordinate errors. Terminal IME anchors are bottom-left, not cell centers.
Touches starting anywhere over a dock (title, rows, blank body, resize edges or
preview) must not acquire workspace pan/zoom ownership or send input to the pane
underneath. This also applies when another finger already owns a workspace gesture.
Keep panel ownership through moving outside its bounds and release/cancellation;
repeat for Agents and Sessions, floating and docked, including shifted canvas layers.

Connection Manager, connection Editor and Workspace are mutually exclusive
presentation states. Test leaving with one list floating and one docked: neither
list, menu, resize target nor workspace may remain visible on connection pages.
Returning restores both without changing geometry or terminating sessions. Agents
is owned by the application Window, not a transient terminal host; session switching
must not destroy it. Device harness lookup must use that same owner.

### UI-09R — Resource Monitor table

**View → Resource Monitor Panel** opens the all-pane table (bottom band by default; any
side or floating, with the shared docking lifecycle above). With at least two
windows and a remote session open:

- Every pane of every window is listed once, with the program icon, title, pane
  (`%N`, sorted by number), CPU, RAM, process count, root PID, Server and Session. A caption over consecutive
  rows names `Server · Session`; a pane closed or opened anywhere leaves or joins
  the table without reopening it. Unknown samples show `—`, never `0`.
  The process-count header is intentionally `#procs` in every locale, including
  Korean; only its explanatory Processes tooltip is translated.
- Clicking or tapping a row raises its window and focuses the pane.
- Clicking a header sorts (natural direction, reverse, list order), with an arrow
  for the direction; dragging a header lifts the column under the pointer while the
  others slide aside, without jumps, and past half of another column it lands there;
  dragging the right edge of a header resizes the column, with a horizontal-resize
  mouse cursor on the edge and throughout the resize. Leaving the panel does not
  commit or cancel a header drag, resize, or horizontal-thumb drag: it resumes on
  return, and only release ends it (including release outside).
  None of these gestures triggers another, including on
  touch, and none leaks to the workspace underneath.
- By touch, a header moves or resizes only after the finger holds still for about
  half a second; an immediate slide scrolls instead.
- On a panel narrower than the columns (a phone in either orientation), a finger
  sliding sideways scrolls the header, rows and totals together, with a thumb
  showing the position; dragging that horizontal thumb must scroll header, rows
  and totals together, not focus a row. Mostly vertical slides scroll the rows only. A trackpad,
  horizontal wheel or Shift+wheel does the same on desktop. A slide that leaves
  the panel keeps scrolling it, and no slide focuses a pane.
- The funnels on Server and Session open opaque checkbox lists that stay open
  while ticking. All ticks every value; unticking values hides their rows; ticking
  them all is All again. With one server chosen, captions show only the session.
  Choosing servers clears the session filter.
- The rows scroll by wheel, trackpad, finger and by dragging the visible scrollbar
  thumb; the header and the totals row stay. The totals cover the shown rows:
  across several servers CPU is the mean of each server's total.
- The panel is translucent docked, embedded and floating: the workspace or desktop
  shows through (blurred when `background_blur` is on), the text stays readable,
  and the filter list stays opaque.
- Column order, widths, sort and filters survive closing and reopening the panel,
  other windows, and an application restart.

## UI-12 — Restore the last Android connection

After successfully opening a saved server, switch to another app and return.
A temporary network loss must keep the workspace, selected tab/pane and dock
layout visible without an Offline badge. Show Connecting on the server card until a retry fails.
This holds whatever broke the link, a protocol error included. A redial that
failed in the background shows Connecting again on return, while the resumed
redial dials.
Disconnect after sign-in but before the initial session attaches. Restore
network access and verify the saved session opens. With no saved preference,
verify the first listed session opens. An empty catalog must stay empty
until explicitly started on mobile.
On cold launch with several recent servers, cancel the first server's Telegram
verification. Confirm the next available recent server opens automatically.
Disconnected input must not be queued for replay. Repeat with multiple remotes,
a network/VPN interruption and ten background/resume cycles.

On desktop, keep a local window active and connect to a saved remote server
from Sessions with a remembered password and no explicit display or placement.
Close the remote window and reconnect twice. Verify the original shell stays
usable, its PID stays the same and no nested Desktop update panic is logged.
Repeat with a verification code and with the remote unavailable. A failed
connection must leave the local window usable. Also open a new local session
from a remote window.

On desktop and mobile, interrupt a disposable server connection just before
opening Resource Monitor. If the subscription write detects the disconnect
first, verify that reconnect starts without a raw broken-pipe message. Keep
the panel open and check that samples resume after reconnecting.

Hide Sessions and the status line. With an idle remote shell in the foreground,
disable the VPN without closing the server. After a failed redial the server card must show Offline. The terminal keeps its last frame without a badge. Re-enable the VPN
and check that the indicator clears after reconnection. On a cold launch with
the VPN off, a saved server must never show Connected before authentication.
Keep Connecting through the first retry. Only if that retry fails, show Offline
and continue signing in with growing delays. Re-enable
the VPN: it connects without a tap. Disconnect or Remove stops the retries.

Recreate the Android process and launch again: automatically connect the last
opened saved server, restore its last session/tab/pane using the existing view
state, and open it after authenticated topology arrives. Use only existing
remembered credentials from the vault; missing/expired credentials or required
verification must still use the normal sign-in flow. Never persist plaintext
passwords in navigation state or resurrect a removed/transient server.
Connect through the server editor, then choose a session in Sessions.
Check that reconnecting resumes the remembered or server-selected session.
When the server creates its first session, it assigns the name. Existing named
sessions keep their names.
Explicit Disconnect clears automatic startup selection. Opening the manager or
editor while a connection is pending cancels automatic workspace opening, without
terminating the connection. Returning from another app while deliberately on
those pages must not force a switch to the workspace. On desktop, launching the app opens the workspace; use **Sessions → Servers…** to manage connections. Record phone/foldable and real process-recreation evidence;
unit tests are not device lifecycle acceptance.

## UI-06 — Live microphone compression and stop/cancel boundaries

Dictate for 90 seconds with enough new words to wrap on consecutive frames.
The preview follows the last line unless scrolled away. Pause transcript
updates for 15 seconds after the first words. Verify the notice clears on
the next change without submitting. At the 10-minute limit, verify the stop
notice and unsent draft on both device and server transcription routes.

On Android, hold the mic and briefly move focus to a system overlay without
pausing the Activity or cancelling the touch. Return within 2 seconds.
Recording must continue until the original finger lifts. Repeat with two
one-second focus losses starting 1.5 seconds apart. The first timeout
must not stop the recording halfway through the second loss. Repeat with a
focus loss longer than 2 seconds and verify recording stops. Press Home
during a recording and verify it stops within 2 seconds and keeps the draft.
Let another app's activity open and close over Graffitty within a second.
Recording must continue.

With server-side dictation, turn on airplane mode mid-sentence, keep talking
for 20 seconds, then turn it off. Recording must continue, the preview must
say it is still recording, and the final text must include the words spoken
offline, once each. Repeat and release the microphone while offline. The text
must reach the recorded pane after the reconnect. Repeat on a slow link that
delays replies by 10 seconds. Stay offline for over a minute and verify the
recording ends and keeps the words already shown. Restart the server during
an outage and verify the recording ends without sending anything.

On desktop, latch recording and switch to another application. Repeat while
holding the dictation shortcut and release the key in the other application.
Recording must stop and the draft must stay unsent. With a slow provider,
switch windows after requesting delivery but before transcription completes.
Verify no text or Enter reaches the scratch shell. If text was already sent
and only its acknowledgement is pending, no deferred Enter may follow.
Repeat in a browser form. Blur before the insert acknowledgement must
cancel Enter. Blur after key-down must still allow its matching key-up.
A late acknowledgement must leave the current pane and tab selected.
If a credential prompt delays recording, stop or cancel before answering it.
After the lookup finishes, verify the microphone stays off and no transcript
or Enter reaches the shell.

On desktop, check the microphone sits immediately left of Prefix on the status
line at normal and enlarged panel scale. Use a scratch terminal. Click and
release to latch, then click Stop to insert once. Hold for 350 ms and release
outside the bar to insert once. Drag left 80 px to discard. Drag up 40 px
from the bottom bar to send with Enter, then repeat and slide back before
release to insert without Enter. The desktop track is short: its ↵ is smaller
than the floating one (half the held mic, 10–14 px) and sits 40 px above the
status-bar mic. Repeat with the status line on top. With less than 40 px
above the mic, ↵ appears in a badge immediately below it. The held mic stays
inside the window. A 40 px upward drag still sends with Enter. A downward
drag must never arm Enter. Check that the bar stays docked, Prefix
still works and the preview leaves Stop visible. With touch controls active,
check that only the floating microphone is offered.

Hover the idle microphone. In Korean, check that the tooltip reads 음성 입력
followed by the current shortcut. Rebind it and check that the displayed key
changes. Set `ToggleDictation = []` and check that only 음성 입력 remains.
Restore the defaults.

Press Cmd+D on Mac or Ctrl+Shift+D on Windows and Linux. Hold the
keys through auto-repeat and confirm recording starts once. Release and
press again to insert once. In client.toml set `[dictation]` → `desktop_mic = false`
and `[bindings]` → `ToggleDictation = "Alt+J"`. Confirm only the new key works
with the button hidden. Restore defaults and test each entry point with no
provider configured. Both should open the device API settings once.

While recording with terminal focus, press Enter once. The final transcript
must appear without submitting it. Hold Enter through repeat and release it.
Repeat with two distinct quick presses while the provider is still finishing.
The second Enter reaches the original terminal once, after the text arrives.
Test Escape during recording and while waiting for the final transcript.
No key or text reaches the terminal on cancellation, silence or failed delivery.
Repeat while holding the microphone and release it after the keyboard action.

For both the status bar and floating microphone, tap to start and tap to
stop. Neither tap should flash “Slide to cancel”. Wait beyond 350 ms after
each release to check for a late hint. Press again immediately after a tap
and check that the earlier press cannot show the hint. Holding still for
350 ms shows the hint, and releasing or cancelling hides it immediately.
Recording starts on press. A quick swipe still works before the hint appears.
Repeat the taps with up to 10 px of mouse or finger jitter. The microphone
must stay in place, and no held status-bar mic may flash. Past 10 px it
follows the pointer, including on the way back.

The live microphone sends stateful mono Opus (48 kHz, target 32 kbps, 20 ms
frames batched every 100 ms) over the authenticated client/server connection.
Only the server decodes/resamples to provider PCM; live PCM uploads are rejected.
Verify live preview before release, hold/release and latched Stop, a short isolated
word, and a partial final frame. Stop must drain capture and flush codec delay;
pre-skip and final padding must not shorten speech or add provider silence.
Stop during provider setup must retain queued Opus and its final codec tail.
If the last accepted batch fills the queue, release must deliver one finish
signal when space opens. Repeated Stop must not send it twice.
Cancel/slide-away must discard the stream, and a new recording must reset codec
state. Queue stalls, malformed/out-of-order batches, incomplete final batches,
and the ten-minute decoded duration limit must fail without submitting text.

With a terminal reading one line, hold the floating microphone, dictate, slide up
and release. The final transcript must complete exactly one line. Repeat in a
Chromium textarea and check for one trailing newline. Sliding back before
release inserts just the words. Sliding left cancels. After 350 ms, "< Slide
to cancel" sits left of the held button. Holding still shows nothing else.
Rising 10 px fades in the slide track (the keyboard button's, UI-02): the
button's width, ↵ fixed at its top, the button travelling up it to cover ↵, the
whole track purple from 80 px, where lifting sends. Sliding toward cancel fades
the track.

Releasing a hold of 350 ms or more sends; a shorter first tap keeps recording
until the next press. A press while the bar shows a recording, a draft or an
error stops and sends; an empty bar (an error alone) closes without recording.
The microphone takes no press while capture drains or sent text is unanswered.
These hold, latch, slide and send/cancel decisions come from shared Rust
(`graffitty_scene_core::mic_gesture`).

Rust codec/RPC tests cover exact decoded sample counts and protocol rejection.
These are not physical-device microphone passes. On Android, repeat short-word,
stop-during-setup, cancel/restart, and delayed-network cases using actual capture,
recording build/device and observed transcript/timing outside the repository.

With no usable key (server dictation disabled or keyless, and no device key),
a tap on the microphone must open **Client-side dictation** on a phone or tablet,
at its normal size and without a Graffitty message. The dialog waits until the
button has been left alone for longer than a double-tap: double-tap, hold and
drag must still move the button, and then no dialog opens.

On iOS/iPadOS 16+, use the same physical-microphone cases and verify the native
permission prompt (grant, deny, dismiss/cancel while pending, retry after enabling
Settings permission). Stop/cancel/start must release and reacquire the microphone
without capturing samples from an earlier recording. Interrupt recording with
an incoming call/audio interruption and background/foreground the app: the active
capture must fail/cancel rather than silently submit partial audio. Confirm the
draft sends to its original pane after the app reconnects to the same server,
without asking for a destination again: on Android, answer a call mid-sentence,
stay in it for over a minute, return and press Send. Nothing may be sent before
that press. Close the pane during a second call and verify the app asks for a
destination instead. Confirm the
previous playback audio-session category/mode/options are restored on normal stop,
cancel and device-open failure; check speaker and Bluetooth microphone routes.
The prompt must use the selected device language. These checks require a physical
device and are not implied by desktop capture tests or an iOS signed build.

Press Enter to stop recording. While waiting for the final transcript,
edit the draft or close the destination and try to send. The next Enter
must apply to the focused editor or terminal exactly once. Switch away
from a target browser tab and back. Check that its stale destination
warning clears without sending the draft. Also switch away from a
confirmed Chromium destination tab and verify the confirmed destination
clears and recovery reopens without sending. When recording is refused
immediately on press (disconnected server or denied microphone
permission), holding past 350 ms or sliding before lifting must keep the
error bar visible.

### UI-06S — Live transcript scrolling

- Speak long enough for a single paragraph to wrap beyond the four-line preview.
  Every new transcript shows the final wrapped line; repeat with explicit newlines,
  final transcription corrections and a viewport width change.
- While holding the microphone with one finger, drag the preview with another.
  Scroll in either direction without moving/canceling the microphone or sending
  text. Lifting the preview finger must not stop capture. Only the microphone's
  finger owns hold/release and slide-to-cancel, including the desktop toolbar.
- Scrolling away from the bottom pauses following. Incoming words preserve the
  reviewed position, including an update queued just before the drag starts.
  A finger held still, a pan, a fling or a scrollbar drag must not be interrupted
  by automatic scrolling. Returning to the bottom re-enables following once the
  gesture/momentum ends. A fresh recording starts with following enabled.
- Show a usable scrollbar when text overflows. Finger/trackpad scrolling follows
  travel, glides and stretches at both ends; the thumb shortens with the pull and
  returns as it settles (GE-12). Mouse wheels do not stretch. Draft editing after
  recording retains normal caret scrolling and cancels pending transcription.

Desktop simulated
events do not establish physical Android/iOS touch or microphone acceptance.

### UI-06C — Client-side dictation credentials and model selection

The Model button shows the selected name without arrow glyphs. Long names truncate within the field.

On desktop, open Edit → Client-side dictation without recording first.
Verify reopening it preserves an unsaved edit while the dialog is open.
The connection screen Settings dialog configures the same device-local key. When present,
this key overrides the server-side API key: no dictation RPC or key is sent to the
server, even when server dictation is disabled. Authentication/provider failures
must not silently switch to server credentials. Use server clears the override.
Keys must remain in the OS vault/Android Keystore-backed storage, not plaintext
settings, exports, logs, or URLs. All dialog text must be localized.

On mobile, open the model selector from Settings and from the microphone prompt.
Check that the list animates over the existing rows without resizing the dialog.
Type a dummy key and hide the keyboard. Tap a model directly over the key field.
The first tap selects it and leaves the keyboard hidden. Reopen the list and
tap outside it over the key field. Only the list closes. Tap the field again
and verify the keyboard opens and the dummy key is intact.
It opens below the control or flips above it if space is limited. Tap outside
to dismiss without triggering the covered action. Reopen and select a model.
Check that the control shows just the model name. With the keyboard open,
open and close the list twice. Watch the first visible row of the form.
It should stay in place while the list fades in and out. Keep the keyboard
visible and verify the selection survives. Android Back closes the list first.
Position the floating ⋯ control behind the API key field before opening the
dialog. The field must remain visible and editable. On Android, open the
model list while autocorrect is pending. A late edit or Enter must neither
change the draft nor submit it. On iOS, open the list before the keyboard
appears. It must stay down while the list covers the field.
If a Telegram verification prompt arrives over these settings or a personal
world URL, only the code field receives input. Dismiss it and check the draft.

Open ⋯ or a browser field menu over a focused mobile field. Tap an option
overlapping the field, then reopen and tap the field outside the menu.
Only the menu should respond to either tap. The next tap edits the field.
Repeat with a clipboard consent prompt and close confirmation. With graph
history focused, open tab search, enter a query, and tap ✕. Only the query
clears. Scroll a rename field partly out of view and tap the exposed button.
Check that a notification over an input accepts a swipe without losing typing.
Losing window focus mid-swipe must cancel the toast contact so the card springs
back, resumes auto-dismiss, and stops capturing subsequent touches.

With a draft open in Settings, request window close or application quit
where confirmation is required. Verify the confirmation appears above the
draft. Tab moves between confirmation actions. Escape or Android Back
dismisses just the confirmation and leaves the draft intact. A session
switch may invalidate a pane close but must keep a window or quit prompt.

Choose Gemini with no saved model. Verify that `gemini-transcribe-live-1` is
the default and select `gemini-3.5-transcribe-live`. Verify OpenAI offers only
`gpt-live-transcribe`. Reopen
Settings and the microphone prompt and verify the selection and saved key.
With the keyboard open in landscape, scroll to Save without a swipe changing
the selected model. In device and server modes, speak for several seconds and
verify text appears before Stop. Stop must include the last partial word.
With Gemini, hold the mic, say “네”, pause, then say “다음” and release.
Check that recording continues through the pause and both words appear once.
With a loopback Gemini server, send `goAway` while recording. Verify that
more audio reaches the server and Stop still returns the final words.
Repeat with a connection close before Stop and check the draft survives.
On Android, disconnect a headset while dictating and continue speaking.
If the new route opens, verify that later speech arrives in the same draft.
Repeat and release during recovery. The microphone must close promptly
and stay closed. Release while the next route is opening or waiting to
retry. Keep the last partial audio frame from the previous route. Cancel
at the same point and check that no buffered tail is sent. Check that a
persistent capture failure is visible. After audio has started, simulate
five seconds of empty device reads. The app should try to reopen the
microphone within its existing retry budget. Silent PCM must count as
active input and must not trigger a reopen.
A lost live connection must never trigger a recording upload.
Verify Stop, empty speech, cancellation while waiting, focus/session loss, bad key,
quota errors, key replacement/clear, and a server with dictation disabled. Confirm
redirects cannot forward credentials elsewhere. Reopening settings must not reveal
the saved key. No completion may type into a different terminal.

Live device-level configuration and microphone checks remain pending.

### UI-09 — Workspace manager connections and mobile start

On iPhone, iPad and Android, open the server list before signing in. Check
that Connection and Settings have equal widths and that each icon and label
are centered together with an 8 px gap, including after switching tabs.
Repeat in Korean and German on a narrow screen. If either pair cannot
fit, both tabs show centered text alone.
Open Settings → Privacy Policy and verify that the system browser opens
https://graffitty.com/privacy without requiring a server connection.

On mobile startup, attempt every saved server and restore the last workspace
when it is ready. With the last-watched server offline or slower than 3 s,
verify the next recently watched server that is connected opens instead, and
that no offline server holds startup. Switch servers from the Sessions panel and
by swiping, stay at least a second, then relaunch: the last one viewed opens
first, without waiting for the others. A server needing a corrected password leaves the other
attempts running. With two saved servers and the manager open, connect the first
and verify the list stays open. Connect the second and verify automatic entry.
Android Back or the iOS **‹** immediately left of the tab-strip **⌄** menu returns to Servers. Further status
and topology updates leave it open. On iPad, record five round trips using
**‹** and the start logo. Step through both ends of the slide. Check that
the server list stays visible until the workspace appears and vice versa,
with no black frame between them. Hold each page still and watch for a
one- or two-frame flash of the previous page. Repeat in Split View.

**Android Back regression, target SDK 36.** Use an Android 16 device and a
build targeting SDK 36, where predictive Back is on by default. Test with
gesture navigation, then with three-button navigation. Record the device,
Android version, navigation mode and target SDK.

1. Keyboard: show the soft keyboard in a scratch terminal. The first Back
   hides only the keyboard. The terminal keeps focus and receives no key.
   The next Back returns to Servers.
2. Menu: open the main menu, then a nested submenu. Back closes the whole
   menu stack and is consumed (see the menu Back rule above). The next Back
   returns to Servers.
3. Workspace: with nothing open, one Back returns to Servers with the slide
   above. The app never closes or goes to the launcher, and the Back preview
   never shows the home screen.
4. Repeat each path after backgrounding and resuming the app.

Disconnect and reconnect one server; the
transition back to all connected opens the workspace again. After a failed
sign-in, Edit server retains the masked password for correction. An equivalent
address spelling keeps the password. Changing the address
keeps the password too, also after a failed first sign-in there. Connect all
skips active transports; Touch to start explicitly opens a connected workspace.
On desktop, Connect all uses one window. The first server to sign in takes the
window, unless it already shows a server. The others connect behind it without
taking the keyboard, and the Sessions panel lists them.
In Add Server, use dummy text `gypqj 한글` in the password field. Reveal it,
move focus away and back, and check that the baseline stays still and the
letter tails remain visible. Clear the field. The caret should appear beside
the placeholder. Narrow the window and confirm the placeholder stays on one
line and the eye button stays usable. Repeat in the dictation API key field
without saving the dummy key.

Focus a prefilled field before typing. A short value stays visible on the
first frame. With a long value and the caret at the end, narrow and widen
the window. The caret stays visible without an extra keystroke.

After a connected server drops off the network, keep its workspace visible with
the offline status and retry automatically, even if its host is temporarily
absent. Do not open Servers until the user chooses it. An initial connection
failure can still open Servers, and rejected authentication still asks for the
current password.

With one server, **Add server** sits directly below its row. With enough servers
to overflow, scroll to the last row and back. Only server rows move. **Connect
all** stays visible above the list and **Add server** stays above the bottom
navigation. Repeat after rotating the device.

A saved connection contains server identity and authentication preferences only.
After sign-in, the server lists live sessions and the client restores its own
last session, tab, focused pane, pan and zoom. A missing remembered session
selects another live session without a password error. An empty server remains
connected and creates a session only after an explicit start/new-session action.
Closing its last session clears dead panes while preserving the connection.

On mobile, put an empty server first and one with a ready workspace second.
Touch to start should open the ready workspace without creating a session on
the empty server. With only an empty server, sign in, wait and reconnect.
Verify the session count stays zero until Touch to start or Connect all.
During reconnect, delay the first session list. Verify that the previous
empty list cannot trigger creation. With Connect all waiting on discovery,
let another server become ready first and verify that its workspace opens.
With only the empty server connected, refuse creation. Repeat through
New Session in the Sessions panel. Retry must make one request, and Cancel
must return to the list with the connection intact. While the first request
is pending, repeat New Session and check that only one session is created.

On an empty remote server, create the preferred session from another client.
Verify that the waiting window attaches when the new list arrives. Later
list changes must leave the user's current session alone. Disconnect during
first attachment, recreate the named session under a new ID, then reconnect.
Verify the original name still selects the recreated session. On desktop,
verify the native Servers and New Tab actions are unavailable while the
refusal dialog is open. Click the tab strip’s + button and check that it
cannot open a tab behind the dialog. Press Enter twice before the Retry reply, then press
Escape to cancel. Repeat with mouse clicks on Retry and Cancel before the
reply arrives. In each run, check that only one retry was sent and release
a refusal. The dialog
must stay closed. Selecting that empty server again should try once.

On mobile, the Graffitty logo stays horizontally centered in the header. The visible **Touch to start** text fades from full to 20% opacity and back over 2.8 seconds. Show it once any connected workspace can open, or once
session discovery confirms that the user can create the first session. Servers
that are offline or still signing in must not hide it, and neither must the
launch's “Connecting…” cover. With one server connected and another unreachable,
check that the prompt appears at once and opens the connected server. Disconnect and reconnect, then
verify that the restored workspace accepts terminal input. The logo and bubble are one start action; both must respond to a tap.
The bubble sits entirely beside the logo on its right, vertically centered with
a left-pointing tail, a minimum 48-logical-pixel height and expanded touch bounds.
On narrow screens the centered logo shrinks to leave room for the translated
prompt. The bubble sizes to its available space, never fills the header, and
translated text stays readable on phone and tablet in portrait and landscape. Disconnecting
the last server removes the bubble and disables the start action while keeping
the logo centered. Starting opens a connected workspace. Desktop has no start
button; closing the manager returns to the terminal.

On both iOS and Android, entering the workspace slides the entire workspace,
including its tab strip and touch controls, in from the right. Keep Servers
visible while the destination lays out. The first moving workspace frame uses
the live workspace layout, and its controls retain their positions at landing. The server list
moves left by 30% of the viewport width beneath it. Returning reverses those
roles with the same measured UIKit spring (about 467 ms including its tail).
On iPad, record the return to Servers frame by frame. The list must stay
visible after the spring settles, without a blank frame, a stale server
list or a flash of the workspace before the first live Servers frame.
Repeat while opening Control Center halfway through the return. Leave it
open for two seconds, then dismiss it. Check that the first visible list
is current and responds to a tap, even after the spring has finished.
There is no new edge-swipe gesture. Repeated taps/Back during the transition
must not navigate twice or type into a terminal. Connection updates must not
restart it. Rotation, backgrounding, and opening the editor must remove the
transition surfaces and leave the destination usable. Sessions stay alive.

Physical-device acceptance remains pending.

### UI-09S — Side-panel scrollbar fades

Overflowing mod lists (Agents, Sessions and Resource Monitor) show their thumb
with a 120 ms eased opacity transition when the pointer moves over the list or
scrolling begins. After 1.2 seconds without activity, opacity fades out over
280 ms. Pointer exit fades too; a recent scroll retains its idle grace period.
Resuming activity halfway through a fade reverses smoothly from the current
opacity. A held thumb stays visible, and releasing it restarts the idle delay.
Content width, row positions and scroll offset remain stable while opacity
changes. Once the fade finishes, the scrollbar requests no continuing redraws.
Verify wheel, trackpad, finger scrolling and thumb dragging; a hidden thumb's
existing grab area remains available.

### Dictation stop while a provider is silent

After the microphone tail is drained, the microphone action and draft editor must
remain usable while final transcription is pending. Editing cancels that pending
result; a second stop/send accepts the current draft (or dismisses an empty one).
A superseded result must never overwrite the draft or insert text into a pane.
Quiet speech must remain intact; do not use an amplitude cutoff to discard it.

## UI-14 — Side panel visibility

With floating panes still separating under physics, toggle the side panels
in Main View. Their workspace positions must stay fixed during the slide.
After landing, separation resumes without a catch-up jump. A pan or pinch that
takes over the slide—including during the initial capture hold—releases the
workspace and any frozen image while the panels finish moving, keeps the
gesture's pan or zoom without reverting on the next input or frame, and does
not trigger an extra return fit if a drag pan snaps back to Main View.

Check fits while hiding and showing the docks. Repeat during capture and
while waiting for the layout acknowledgment.

1. With one pane filling Main View, press Cmd+Enter. The pane should zoom
   out to 30% coverage immediately. Repeat halfway through the slide.
2. With multiple panes, run `pane.inspect` on a smaller pane. It should fit
   inside the new dock area. Press Cmd+Enter to return to the previous view.
3. Try **Fit to All Panes**, **Fit to Pane** on a smaller pane, **Overview**
   and `tiling.view("overview")`. Each fit away from Main View releases the
   frozen image immediately. Floating panes resume separating and the next
   frame keeps the new view without restoring the old dock spacing.
4. Choose **Fit to Main View** while still in Main View. The active dock
   hold should finish without a second capture.

Repeat while dragging a pane. Release it while waiting for the new layout.
Separation resumes only after the hold ends, even if there is no further input.

In Graffitty, open a side panel and the status bar, then use
**View → Toggle Side Panels** or an external keyboard's Ctrl+Shift+B
(Cmd+B on macOS/iOS).

- Both disappear and the workspace uses the released area.
- Toggle again: restore the same panels, positions, dimensions, and content.
- Keep terminal processes running; do not close panels or overwrite their saved layout.
- Switch to the server chooser and return while hidden: panels stay hidden.
- Open another panel while hidden: it appears only after restoring panels.
- Other application windows retain their own visibility state.
- Zoom out and pan off centre, then toggle both ways with the cursor where the
  sidebar appears. Mark a canvas pixel (a pane corner) and the background:
  neither moves, and the camera does not zoom, pan or tilt. The next keystroke
  or pan may then frame the new area. Panes keep their size and place, also on
  a second connected client, until this window returns to Main View, which then
  claims the new area behind a held frame. In Main View the workspace refits
  instead. Repeat on Android with touch controls, where fit-to-window is on.
- In Main View, measure one terminal cell and the left edge of the pane
  beside the sidebar on every frame of the toggle, in Flat 2D and in glass or
  3D worlds. The cell stays the same size, the pane edge follows the
  sidebar's edge frame by frame, and the background stays still. A cell that
  shrinks, then grows back (for example 100 px to 72 px to 100 px), a pane
  edge that jumps (for example x 316 to 8 in one frame), or a late resize
  when the server's area arrives, is a failure. Flat 2D may hold the old
  frame, unscaled, until the reflow lands. Press Cmd+B again mid-slide: the
  docks and panes continue from the frame on screen, and a held frame keeps
  the pane's size. Code: `dock_slide.rs` `dock_slide_projection`,
  `framing.rs` `drives_main_area`.
- In Flat 2D delay the layout acknowledgment by 227 ms. Check that the old
  frame holds until the acknowledgment and a single slide follows. Repeat
  without a reply and check that the hold expires at 300 ms. With a prompt
  reply the slide can start as soon as the new grid is ready.
- With a shell on the primary screen, let the reflow land before the shell
  clears its prompt in response to the resize. Delay the new prompt by one
  frame. The prompt must remain visible across that clear. A quiet shell
  should show the reflow immediately without a continuous redraw loop.
- Drag a floating pane by its header and toggle the sidebar. Release when
  the dock has travelled halfway, both while hiding and while showing it.
  The pane follows the remaining dock motion without a jump and stops
  following the pointer. Check the release frame.
- Mid-slide, Cmd+wheel or Cmd+scroll (Ctrl off macOS) over the workspace
  between the moving docks zooms at once and leaves Main View, in Flat 2D and
  3D. Docks sliding in stop it only where they are drawn, not at their final
  edge. While Flat 2D holds its frame, the zoom waits in its window and applies
  once, in order over at most three frames, at most one per 120 Hz refresh
  (`DOCK_REPLAY` lines in a probe's `app.log`), about the same pointer, when
  the live slide starts; further zoom input first applies the rest, so it
  is never late; the hold and the layout do
  not change, and nothing jumps. Clicks, plain scrolls and input over the
  moving docks reach nothing. Code: `dock_slide.rs`
  `slide_scroll`, `framing.rs` `on_shown_canvas`. In Flat 2D, compare
  `main-six-rest` and `main-six-slide` in `dock_toggle_probe.py`. Each of
  six trackpad steps must zoom the very next draw around the same centre.
  No extra zoom may arrive after step six.

- In Main View, with a floating workspace and typing effects on (adaptive
  zoom or tilt showing), toggle several times in Flat 2D and Flat 3D. Main View
  moves once per toggle, with the panels' slide. There is no snap to an
  unzoomed or untilted view followed by a second zoom or tilt back. A window
  resize still refits the camera from scratch.
- In Main View, toggle several times in Flat 2D and Flat 3D, also while
  typing, and on a remote client. The frame on screen holds until the
  server's reflow arrives, then the panels slide once over the reflowed
  terminals. Terminal text never rewraps after the slide starts, and the log
  has no `Dock slide: no layout_applied within … ms` line.
- Zoomed out (Overview) or panned off centre, toggle several times in Flat 2D
  and Flat 3D. Only the panels move: the canvas, panes, Main View outline,
  3D page and background stay where they are on screen, and no pane reflows.
  The first key, pan, pinch or tab change frames the docks' new area. A
  return to Main View (or another tab) takes it and reflows the panes once.
  A viewport resize or Android keyboard while held still changes the area.

Desktop checks do not establish Android/iOS device acceptance.

Font shortcuts after touching floating controls must resize the focused terminal.
A touch-emulated mouse position over a docked panel must not redirect Ctrl+=,
Ctrl+-, or Ctrl+0 to that panel. Moving a physical mouse over the panel restores
pointer-targeted panel zoom. Verify both input sources.

The IME/messages dismissal fixture expands the compact dock row into its
floating window before tapping Dismiss. Compact rows use their close chrome.
Floating-control persistence checks read the current physical-display profile,
including portrait/landscape geometry, rather than the default profile file.

### Mod overlays

1. Use a disposable mod to call `openOverlay` for a dialog, a popup and a
   window. Each should render its own content and handle its own actions.
2. On a desktop, check the window opens separately. On a phone or in touch
   mode, check it opens as an in-app dialog.
3. Type with a modal dialog open. The terminal underneath must stay quiet.
   Start IME composition before opening it and verify that neither the
   terminal nor a command palette underneath receives the marked text.
   Press Escape and check the terminal receives no repeat or release.
   Dismiss the popup by clicking outside it. On Android, use Back to dismiss
   the top overlay and check that the workspace stays open.
4. Close an overlay by its returned ID, then reopen it. Remove the source
   panel and check that its overlays and child windows close. Repeat with
   a pane header, then switch workspaces and check for stale tooltips or taps.
5. From a desktop popup, open a child window. Use a control inside it twice.
   The child must stay open and keep keyboard focus.
6. Point at each overlay and press the font size keys. It grows and shrinks, reset
   restores it, and the terminal underneath keeps its font size.

## UI-15 — Touch selection: copy pill and handles

Applies to every touch-controls platform (`InteractionProfile.touch_controls()`:
Android, iOS/iPadOS, touch tablets). A desktop mouse selection is unchanged.
Make a selection by touch (double tap, double-tap drag, Shift then drag, or a
one-finger drag with Three Fingers scrolling) and lift the finger.

- A copy pill appears above the selection (below when there is no room; inside
  the top of the terminal when the selection fills it). It shows the strip's
  copy icon, has the tooltip/accessible name "Copy", and takes no focus.
- Tapping it copies the selection, clears the highlight (as Android does) and
  hides the pill and handles. The keyboard must not open and nothing resizes.
- Accent teardrop handles sit at the start (bottom left) and end (bottom right).
  Dragging either moves only that end, past the other end too. Held at the top
  or bottom edge, a handle scrolls one row every 60 ms. The pill hides during
  the drag and returns on release. Start a drag with a row partly scrolled
  offscreen. Its position must stay fixed until the first edge-scroll tick.
  Pull beyond the scroll limit and check that handles stay inside the pane.
  Open Copy Mode or Quick Select from ⋯ or the key strip. Both handles
  and the copy pill must disappear.
- In a scratch terminal with OSC 133 prompt marks, select part of a command.
  Each visible handle gets its own Previous prompt and Next prompt arrows.
  Tap both directions on each end. Only that end moves. The start lands at
  the prompt, the end just before it. Verify copied text across multiple
  commands. An offscreen target scrolls smoothly into view without opening
  the keyboard. Unavailable directions are dimmed. Cancel or lift outside a
  button to leave both ends unchanged. Repeat near each screen edge and with
  a single word selected. Copy and both handles stay usable. Move the start
  back to the first retained cell and the end forward through the last cell,
  including output beyond the last prompt. Repeat in a shell without marks.
  The same arrows jump directly to the history edges, never past the other end.
  Repeat with five commands and a two-line prompt starting with a blank
  line after OSC 133 A. Resize the sidebar and reconnect. Each tap must
  still move one prompt at a time. Check the copied command range.
- A new touch on the workspace (tap, scroll, pinch) hides the pill and arrows.
  They return when scrolling settles with a visible handle. Tapping elsewhere clears the selection. Typing
  clears the selection and the handles.
- Unchanged: double tap and double-tap drag select; a long press is a right
  click with One Finger scrolling; the floating keyboard button toggles the
  keyboard only on a plain tap and moves on a hold; the slide track.
- **iOS form fields** use the system text editor. Long-press an empty password, tap **Paste**, and verify the value stays masked. Repeat with a server address, then replace a selection spanning two lines in the dictation preview. Close the form and check that the keyboard and editor disappear.
- **Android text fields and shared read-only message panels (`SelectableText`, `TextEdit`, `LineEdit`)**:
  touch selection (hold-and-drag or double-tap on `SelectableText`, or hold /
  double-tap on `TextEdit` and `LineEdit`) shows the same accent teardrop
  handles and a translucent floating pill clear of the selection and soft
  keyboard. Read-only fields (Messages panel, log viewer, About, SSH log,
  notification cards) offer **Copy** and **Select All**; editable fields offer
  **Cut**, **Copy**, **Paste**, and **Select All** (omitting **Cut**/**Copy** on
  masked password fields). Tapping **Select All** keeps the pill and handles
  visible with **Copy** immediately reachable. Terminal selection omits
  **Select All**.

Code: `frontends/gpui/src/touch_selection.rs`.
Record each platform separately; a pass on Android does not establish iOS.


### World installation and menu navigation

On macOS, Windows and Linux, open **View → World → Install…**.
Opening it twice focuses the same installer. Close returns to the workspace.
Run the catalog and personal import checks below from that window. Escape
dismisses the password or preview first. Closing the installer keeps the
original archive on disk. Verify the imported world appears in View → World
without restarting, then remove it and check the menu again.

1. On Android and iOS open Settings → Install Worlds. Bistro is the only
   catalog card, with its image, storage and actions. Before tapping Install,
   check that the published version appears beside Bistro once metadata loads.
   After installation the title shows the installed version.
   Its version, download and thumbnail come from
   `https://cdn.graffitty.com/worlds/bistro/world.json`. Open the dialog once
   online, then offline: the cached thumbnail still shows. With a fresh
   install opened offline first, the card shows text only and no error. No
   other catalog card, name or image appears in the mobile catalog. Scroll
   a short viewport by touch and thumb.
2. Open the same dialog from the last row of View → Worlds. Check Back returns
   one level in each submenu and has a visible arrow. On desktop check
   submenus open beside the parent.
3. Check that opening the dialog offline still shows Install.
   Tap Install once. Download starts without a prompt. Check verification,
   extraction and completion. Close and reopen during transfer. Confirm progress
   continues and the world appears after completion. Check that the card now
   shows the extracted folder size, including all files. Expand **world.json**
   on both a catalog and a personal card. Compare the text with the local
   file, including indentation and extra fields. Collapse it, reopen it,
   then remove the world and verify the text disappears. In an isolated catalog
   fixture, give `init.lua` a distinctive camera angle. Select the world and
   verify that the view follows the packaged script.
4. Fail a release lookup. Retry should appear. Cancel a download,
   reject a corrupt archive and tap Retry once without a prompt. Confirm no partial
   world appears. Cancel removal once, then confirm it and check storage and menu.
5. Install a valid archive with no `init.lua`. Check for the incompatible-world
   message and extracted size. Reopen Settings and verify the files are still
   there until you choose Remove and confirm.
6. Bistro offers only Install and Remove. It has no Import ZIP / tar.zst or Import
   URL action. On both Bistro and personal cards, check that Remove and
   the confirmation dialog’s Remove button show a trash icon and label on
   a red background. Cancel stays neutral and keeps the installed files.
7. Under **Personal worlds**, Import ZIP / tar.zst opens the picker directly. Import URL
   shows one HTTPS URL field. There is no ID field.
   - Cancel the system file picker (Android documents UI, iOS Files). Nothing
     changes and no error appears.
   - Import an AES ZIP offline, by direct link and through a published manifest.
     Verify the password field masks text and uses the native password keyboard.
     Enter a wrong password, then the correct one including spaces. Check a
     single download, one installation and no password in logs. Repeat and
     cancel with the button and Escape. Check no staged files or downloads remain.
   - Import the same folder as tar.zst by file and URL. Check no password
     prompt appears. Reject truncated streams, symlinks and duplicate names.
   - Pick a valid world ZIP with the network off: one wrapper folder named
     `pack-1/` holding `world.json` with
     `{"id":"harbor","name":"Harbor","version":"1.0.0","engines":{"graffitty":"*"}}`,
     `init.lua` and `harbor.mesh`. Import finishes without any download. The
     world installs as `harbor`, shows **Harbor** under **Personal worlds** and
     in View → Worlds, and `pack-1` appears nowhere.
   - Add `thumbnail.jpg` and check the list shows it. Repeat with
     `"thumbnail": "cover.webp"` and a PNG. Remove the file and check the
     import still succeeds without an image.
   - Reject each with a short localized error and no partial world: no
     `world.json`; `world.json` at the ZIP top or two folders deep; two
     wrapper folders; an unsafe wrapper or entry name; a missing `id`, `name`,
     `version` or `engines.graffitty`; an `id` breaking the slug rules or
     equal to `bistro`, `flat-2d` or `flat-3d`; an `engines.graffitty` range
     that excludes the running version. An installed Bistro stays unchanged.
   - Pick a ZIP that is not a world. It shows the same kind of error.
   - The URL field downloads nothing until you confirm. An `http://` or empty
     link shows an error. A valid `https://` ZIP installs as a personal world
     the same way.
   - Pack `pack-1/` with `uv run tools/pack_world.py pack-1 --output DIR`,
     once without and once with `--base-url`. Host `DIR` over HTTPS and enter
     the public `world.json` link. A preview shows **Harbor**, `1.0.0`, the
     `dist.size` download size and the thumbnail before the ZIP downloads.
     Cancel: nothing downloads and nothing installs. Confirm: the world
     installs as `harbor`, as from the ZIP. Check that the import row shows
     bytes and a percentage during download and extraction. For a direct
     link of unknown size, show bytes received. If the ZIP has no image,
     keep the preview on the installed card offline, including after a
     password retry.
   - Repeat with no `thumbnail` and no `thumbnail.jpg` (text-only preview),
     and with an absolute HTTPS `thumbnail`. Reject each without installing:
     an `http://` `dist.url` or `thumbnail`; a `dist.sha256` or `dist.size`
     that does not match the ZIP; a public `world.json` whose `id` differs
     from the one inside the ZIP; an `engines.graffitty` range that excludes
     the running version, before the ZIP downloads.
   - With only Night installed, check that the menu and palette show Bistro
     directly, with no Night submenu. Selecting Bistro opens Night and checks Bistro.
   - Presets. Add `"presets":[{"id":"night","name":"Night","entry":"init.lua"},
     {"id":"day","name":"Day","entry":"day.lua"}]` with a `day.lua` whose
     camera differs visibly. Import it. Night is the default and shows the
     `init.lua` view. Reject without installing: a missing `day.lua`; a
     duplicate preset `id`; a preset `id` breaking the world `id` rules; an
     `entry` that is uppercase, not `.lua`, in a subfolder or uses `..`; 33
     presets; presets present but no root `init.lua`. An empty `presets`
     array is invalid. Omit the field for a world with no presets.
     Choose Day from the world submenu, verify the day.lua view, then Night.
     Only one install should appear. Check the same choices in the palette.
   - Start a large personal archive download, close and reopen the window,
     then cancel. Repeat while scanning a local tar.zst and during extraction.
     Check progress during the scan, no new installed folder on cancellation,
     and an immediate retry once cleanup completes. A late cancel must leave
     a completed install intact.
   - Remove a personal world. Cancel once, then confirm. Storage and the menu
     update.
8. Active world refresh. Select a personal world in a workspace and open
   Settings on top of it. Reject another ZIP with the same `id` in a differently named wrapper folder.
   Confirm the original files remain intact. Remove the world and
   return. The workspace falls back to the default world and View → Worlds no
   longer lists it.

### Mobile world scripts

1. Import a personal ZIP containing `garden/world.json` (`id` `garden`), `garden/init.lua`
   and `garden/garden.mesh`.
   Omit `camera.json`. Select the world and check that the camera follows a
   visible motion defined in `update`.
2. Repeat with malformed `camera.json` beside the same script in a folder
   and a ZIP. Both should still work because the script never reads it.
3. Add `local camera = world.configure(world.read_json("camera.json"))`
   once above `update`. Supply a valid pose, two views and a route. Use the
   returned table’s `eye` and `target` in `update`. Check the landing pose and
   flight between views after ZIP and URL imports. Remove each fixture
   before reimporting. Check that a second call or a call inside `update`
   fails.
4. Check that a local JSON file of exactly 1 MiB loads. Reject a file one
   byte larger, a non-JSON extension, an absolute path, a parent escape and
   a link. Use disposable fixtures only.
5. Verify the script has no global file or OS access and cannot write a
   file. Check that the fixture folder stays unchanged.

Record Android and iOS separately. This section has no recorded device pass.


## UI-16 — Checkpoint save dialog

Open **Checkpoints…** with multiple connected servers. Opening the selector
must leave the dialog bounds and action buttons in place. On a phone, swipe up over
the session list and verify that the close button, Cancel and Save or Retry
stay fixed. The map must stay tall enough to see its panes. With many servers,
scroll the open list and select a server. The list closes and the sessions, map and
totals change to that server's. With the server list open, Escape closes only
the list.

## UI-17 — Main View indicator during tab and session transitions

Zoom out to Overview so the blue Main View indicator shows, in Flat 2D, Flat 3D
and an authored 3D world. Switch tabs with Push/Pull, then sessions with Fly away
and Fly away and in, and repeat with depth effects on and off.

- Switch sessions halfway through Push/Pull. Both moving tabs must disappear
  together. No outgoing letters, title fragments or blue outline should
  reappear at the resting tab size. Check the new session still arrives.
- During session arrival, switch tabs with Push/Pull. The previous session's
  text, dust and outline must disappear before the tab transition starts.
  Repeat with two session switches to check same-effect retirement separately.
- No frame of a departing or arriving transition shows the indicator, captured
  or live, in either direction, including an interrupted switch and a
  switch back mid-flight.
- When the switch ends, the indicator returns exactly as the destination's own
  view shows it. Overview shows it and Main View does not. Its fade
  is unchanged, with no flash at the handoff.
- Outside a switch, nothing changes: zooming out still shows the indicator, and typing back
  into Main View still hides it (UI-04, UI-08). Selection glows, graph wires
  and pane chrome still fly with the transition.
- The indicator hides for both tab and session switches.

## UI-19 — Pane titles fade with the terminal background in transitions

Show several terminal panes with titles, with standard headers and with compact
title bands. Switch tabs with Push/Pull, and sessions with Fly away and with
Fly away and in. Do this in Flat 2D and Flat 3D, with depth effects on and off.

- Each pane's title and header fade out with that pane's terminal background
  and backing on departure. They fade in with them on arrival: same frames,
  same opacity. No title stays opaque over a fading background, and none
  appears after its background has.
- At the handoff to the live view, titles stay where they are and keep their
  size and opacity. There is no frame without titles, and no title pops on or
  off. This covers an interrupted switch and a switch back mid-flight.
- Letters still fly separately from the backing (unchanged).

Code: `frontends/gpui/src/tab_transition.rs` and `session_transition.rs`.
A source reading is not a pass.

## UI-20 — Foreground 3D scenery never hides terminal, graph or pane ink

In an authored 3D world (Bistro or a personal world), place the camera so a building, tree
or other scenery object stands between it and the terminal wall. Switch tabs
with Push/Pull and sessions with Fly away and Fly away and in, with depth
effects on and off, including an interrupted switch and a switch back
mid-flight. Also make a plain camera flight with no transition: turn the tab
effect off and switch tabs, or navigate to another surface. Record frame by
frame.

- On every frame of the departure, the arrival and the live handoff, terminal
  text, pane backings, flying letters and graph wires draw over the scenery
  object. No part of them disappears behind it.
- Where no terminal or graph ink is drawn, the scenery object still shows.
- At the handoff no region of the terminal or graph pops in; nothing that was
  hidden appears in one frame.
- During a plain flight the terminal and graph still move through the world in
  3D, but stay drawn over the scenery object the whole way. When the flight
  lands nothing pops in over it.
- Bevy scenery is a separate layer underneath. Panes, graph and chrome always
  draw over it.

Code: `world_preview::canvas_layer` (`paint_imported_layer`), mounted before the
workspace (`scenery_mount`). A desktop pass is not a device pass.

### Multiple return wires

Run `uv run tests/gpui/e2e/run.py agent-graph/returns-fan-in`. By hand, connect
seven distinct outputs to the same input to their left, then pan and zoom.

- The seven vertical runs stay separate.
- Each wire arrives level, at its own height. Only the last short piece leans
  into the port, at the angle it needs.
- One wire is level with the port. The others are half above and half below.
  With a forward wire or another pane's port in front of the input, the level
  place stays free.

### Flat 3D typing and session arrival

1. Zoom out to 25%, 50% and 85%. Pan until a terminal outside Main View
   fills the right side. Type through the full adaptive zoom and its return.
   Check both edges of the terminal, its outline and connected wires for clipping.
   On macOS, run `dock_toggle_probe.py --world flat-3d --typing-linked`
   with the release benchmark. In every first-control frame, at least 90%
   of the right cyan sample must remain visible and wire ink must cross
   at least 90% of the sampled columns between panes.
   Repeat with `--world flat-3d --typing-ownership`. Spawn the right pane
   above the left pane’s center with no graph edges. Check the blue link
   through the last stretch before the child border using the same thresholds.
   Run `--world flat-3d --typing-tiled` separately. With two connected
   tiles, both control repeats must agree within 1 px across idle release.
   Step the camera and pane magnification together at 50 ms per frame.
   Repeat with 1.5° saddle curvature and a vertical pan at 25% zoom.
   Center a distant pane and verify that adaptive fit keeps the text visible
   and clicks still land in the intended cells. Start a pinch after zoom
   returns to rest while curvature remains. Check for a jump in scale.
   On a 2× display, enable typing splashes and type 35 logical pixels from
   the top-right corner. With zero page margin, check that the last column
   stays opaque during the first ring. On wgpu, repeat with an 8-pixel page
   margin and check that the border stays transparent.
2. Switch with Fly Away and In to a session last sized by a narrower window.
   Use a full-screen program that redraws column numbers on resize.
3. Compare the assembled letters with the first live frame. The line breaks,
   column count and pane positions should already match. Repeat with a
   continuously updating log to check that output does not block arrival.
4. For a stationary two-pane comparison, run `tests/gpui/fly_away_order.py`
   with `--world flat-3d` and repeat with `--world flat-2d`. Inspect
   `handoff-assembled.png` and `handoff-live.png` for any changes in
   text or lighting. The hidden window does not exercise active cursor focus.
   Compare the assembled graph against the first seven live draws. At
   least 95% of its ink must keep its color within one pixel. Compare wire
   and socket masks separately in both directions against the final draw.
   Check where a wire crosses the Main View border for a change in order.
5. In the same run, check `resized` in `fly-away-order-result.json`. The
   separate narrow session starts at 460 × 320 logical pixels. Its full-screen
   program prints its own PTY size on resize and updates a counter every 80 ms.
   The captured and live labels must both match the new grid while the
   live counter advances. A fresh replica may have the right size before
   the program redraws. Check that both START labels show the same smaller
   grid. The program updates its clock 30 ms after noticing a resize,
   then redraws the grid 320 ms later. For a live full-screen program,
   hold the stable layout for 150 ms even if a status line changes.
   Immediately before the first incoming letters appear, refresh changed
   full-screen text once if the layout still matches. Keep those letters
   frozen for the rest of the flight. Keep the overall 2 s timeout.
   Compare `resized-assembled.png` and `resized-live.png` at 0.1 ms before
   and after landing. Advance the camera and the flight on the same clock.
   Both magenta grid labels on row 6 must remain visible. Check each half
   at its outer quarter in `resized_unmatched`. At most 10% of the ink may
   lack a match within one pixel in either direction. Median ink color
   must stay within three levels per channel. Check the counter on row 3
   separately. Its green marker on row 4 must move at least three pixels.
   Repeat Flat 3D with `--native-lens` to exercise the app's usual lens.

### Drag after interrupted session flights

1. Run `tests/gpui/session_interrupt_drag.py` with `--gpui`, a fresh
   `--evidence` folder and `--world flat-3d`. Repeat in Flat 2D.
2. Switch between the two floating terminals at gaps of 1, 3, 8, 20 and
   2 draws. Interrupt an active flight in each direction with both Fly
   Away and Fly Away and In. Wait for the captures to retire.
3. Compare the destination block with its reference. Require at least
   60% of its samples at landing, then 85% during each of ten drag draws
   and after release. The block must follow the drag and stay at the
   drop location. Reject a blank pane or the other session's block.

### Typing over an external world

1. Use a macOS wgpu release benchmark and a local world with an authored
   camera. Run `tests/gpui/world_typing_probe.py` with `--plugin`, `--gpui`
   and a fresh `--evidence` folder. Repeat with `--still-camera`.
2. Capture 40 frames before the key and at least 60 consecutive idle
   frames after release. Both runs must handle the key and reach a typing
   weight above 0.5. Only the normal run should move the terminal camera.
   The scenery pose and projection must stay fixed in both runs.
3. On backdrop samples clear of the moving panes, check that median
   luminance returns within 0.01 and no frame changes it or a mean RGB
   channel by more than 0.02. With the camera held still, limit median
   luminance deviation to 0.015 throughout.

### Fly Away fragment size

1. Fill a pane with box drawing, italic Latin text and Hangul. Use the default
   Fly Away effect and repeat with Fly Away and In.
2. Inspect the first frame and the middle of the flight. Adjacent ink must
   cover the source once at rest. During flight it may split within a glyph.
   A connected row or block must not fly away as one sheet.
3. Repeat at high zoom. Before perspective magnification, ordinary fragments
   should fit within 24 logical pixels per side.
4. View the flight at an angle. Reverse the switch before landing. Check that
   a nearer piece covers a farther one regardless of which session owns it.
   Confirm the next frame has no leftover holes from the previous frame.
5. On Android and iOS compare a sparse prompt and a dense listing. The
   mobile dust budget is 4,096 across both views, split among visible panes.
   Each tile must still be covered even when the minimum grid costs more.

### Landscape visibility and detail

1. Compare each view with automatic culling enabled and disabled. Check near
   edges and turn the camera past objects. Visible pixels should match.
2. Import the two-level market example in the Lua guide. Cross both distance
   boundaries in both directions. Check for stale geometry, flicker near a
   boundary, and repeated base mesh reads on a retained scene.
3. Add a solid occluder inside a wall. Move around its edge. Partially visible
   geometry must remain visible. Repeat with a streamed fixed view.
4. Try a missing detail mesh and a path outside the pack. Both imports must fail.

### Mobile landscape motion

1. Load Bistro and a personal world separately. Wait for the scenery to finish loading.
2. Switch sessions on an authored route. On a device that retains the scene,
   check that the camera moves with the terminals. Switch tabs from a zoomed
   pane and check that the first frame keeps the outgoing view.
3. Show and hide the keyboard. The retained scene must redraw at the new
   size without loading materials again. Pinch out to 25%, 10% and 5% zoom.
   Check that more of the wall becomes visible at each step and the point
   between the fingers stays anchored. Return to 100% and check the original view.
   On Android, interrupt the app six times with a system dialog for less than
   two seconds each. Keep the notification shade open for five seconds
   without pausing the app. The mesh should stay loaded. Leave for over two seconds
   or trigger a memory warning while away. Expect one reload on return.
   On iOS, open Control Center and dismiss it. The world must stay visible
   without restarting the loader. Go Home and return. Only this full
   background transition should reload the scene.
4. Repeat on a device with insufficient memory for the scene. Check that the
   cached view holds while the destination loads, then blends once. Check
   for missing geometry and repeated restarts.
5. With a retained world visible on Android or iOS, trigger memory pressure twice.
   The base stays visible. Optional detail can be released and should not
   immediately reload. After a full background release and return, verify
   that the normal detail levels can load again.

On a Mac, add `--mobile-materials` to the release `world_flight_probe.py` and
`world_tab_probe.py` runs to exercise the 8 GiB memory policy. Both probes
require the same retained scene and one mesh load throughout the switch.
Check keyboard resizing and memory pressure on the device separately.

## UI-21 — Save and restore checkpoints on the selected machine

Save a two-tab window with different zoom and pan on each tab. Open its
checkpoint file at startup and again with the app already open. Verify the first restored
session opens directly, both cameras return, and the window fits on a
connected display. Repeat with an isolated server and check for extra
sessions. The original server must remain unchanged. Capture the layout
before the restored window's first render and again after it settles.
Both captures must retain the restored zoom and center on each tab.

Connect to a second machine or a private server on another port. Keep a
local window in focus while testing the remote machine.

1. Open **Sessions → Checkpoints…** and choose the remote machine.
   Check that the saved path belongs to that server. Its new checkpoint
   should lead its history and leave local history unchanged.
2. Open it again and select **Restore**. Every connected machine can be
   chosen. On mobile, **This Computer** is absent. **Manual** and **Auto** list
   that machine's checkpoints with name, age and session, tab, pane and agent counts.
3. Pick a remote manual entry, clear one session and restore. Verify only the
   checked sessions run on that machine, in their saved directories. The current
   window and selection stay unchanged. Find the new sessions in the Sessions Panel.
4. On desktop, save and restore on **This Computer**. Verify the remote
   history stays unchanged.
5. Disconnect the remote machine with a remote entry selected. Restore
   must report the disconnection without running locally. Reopen the
   dialog and verify the machine is gone.
   Give a local and remote checkpoint the same name. Choose the remote machine
   and restore it. Verify the remote history supplied the result and no local
   session was created.
6. Repeat the remote restore using an SSH profile. Verify the sessions
   appear on the selected server. Close the tunnel and try the entry
   still shown. The app must never fall back to the local machine or ask for a
   saved WebSocket password for that SSH profile.

The client sends `checkpoint_info {history_only?}`, `checkpoint_preview {tag, path}`,
`checkpoint_save {shown, name?, sessions?}`, `checkpoint_restore {tag, path, sessions?}`
and `checkpoint_rename {tag, path, name}`
on the chosen machine's connection. Without `sessions`, all of them are saved or
restored. An empty list is refused. A checked session that has closed since the
preview is an error, and the dialog reads the preview again.
The server (`apps/server/src/checkpoint_commands.rs`)
captures its own sessions, applies `workspace_core::checkpoint::apply_presentations`
and runs its own CLI with fixed arguments. A remote restore imports through a
connection of its own to that server (`restore_remote`). Unit tests:
`checkpoint_commands` tests (server) and `presentations_change_only_the_session_holding_a_shown_tab`
(workspace-core).

## Session windows and checkpoint verification

On macOS, minimize the only workspace and click the Dock icon. The same
window and session should return. With the process still running and only
a hidden utility window left, click the Dock icon twice. Confirm one
workspace opens in front and no second session is created.

1. From a desktop session with two tabs, call `application.open_window` with
   `fresh_session` false. Compare with New Window. Both must leave the source
   tabs intact and open a separate session with one new terminal.
2. On a remote server requiring Telegram verification, cancel New Window at
   the code prompt. Confirm the session list is unchanged. Repeat with a valid
   code and verify the new session opens.
3. Restore a remote checkpoint with multiple sessions. Complete each requested
   challenge in Servers and check the restored panes. Repeat with cancellation
   at the first prompt. No error should appear for that cancellation. The
   existing session must stay usable and the next restore must be available.
   A connection failure or cancellation after a session request must still
   report the failed restore.


## Startup world and recovery

1. With power switching off and no configured path, select an installed
   preset, quit and relaunch. Verify the same preset opens. Remove the
   preset in an updated package and reopen. The world's new default
   must open even if another world has the removed preset's ID.
2. Set `[world] path = "flat-2d"` in client.toml. Pick another world,
   relaunch and verify Flat 2D opens. Set `[world] path = "<world>/<preset>"`
   (and test the same preset value in `[power]` and a `SwitchWorld` menu item),
   relaunch and verify the preset opens without falling back to Flat 2D or
   matching an unrelated custom world with the preset's ID. Remove the key and
   check the last manual choice returns.
3. In an isolated test profile, interrupt the process twice before that
   world's scenery finishes loading. Verify the third launch opens Flat 2D
   and leaves the installed files and client.toml unchanged.
4. Select the same world manually, wait for rendering to finish, and restart.
   Check the configured default or the last selection as appropriate.

## Repeated notification cards

1. Post the same notice four times in a single window. Check that one toast
   and one history row show ×4 and the timeout restarts.
2. Change the title, body or severity independently. Each change gets a
   separate card. A repeated queued message must keep its position.
3. Dismiss the first card and post it again. It starts without a count.
   Separate uploads of the same file keep independent progress.
4. Open a second window on a server with a storage warning. Keep the
   warning through the first disconnect. Clear it on recovery or when
   the last window disconnects, leaving warnings on other servers intact.

## Session transition color

Record a switch with opaque red, green and blue terminal cells against a
translucent pane in both Flat 2D and an installed scenery world. Compare
the stationary frame and first captured frame at matching interior pixels.
Check that capture time does not advance the backing fade and that the
first moving frames fade gradually. Repeat with a mid-flight reversal.

## Cross-platform regression checks after the frontend switch

1. In Bistro and a personal landscape, enable tilt, depth of field and text
   tint. Move focus between distant panes, then switch tabs and sessions.
   The terminal surface should lean and refocus while the scenery stays behind
   it. Click text and drag pane corners at both screen edges. Repeat with touch.
   Pan and type near a corner at 0.5×, 0.8× and 1.5×. Check that the wall
   leans during typing and settles back to the navigated view when idle.
   Repeat with tilt disabled and check that the wall stays level.
   Check snow, exposure and background settings independently. Return to Flat
   2D and confirm straight edges and unchanged hit targets.
2. Open a personal world import, close the dialog during download, then reopen
   it. Expect one job with current progress. Repeat while a preview or password
   prompt is pending. Cancel and check that no partial world appears.
3. Dictate into a scratch pane. Reconnect during recognition, then repeat with
   the pane closed. Check the two messages, recover the draft and confirm that
   switching focus alone never sends it. Try the microphone shortcut in edit mode.
4. Start SSH from Sessions. Verify that no extra picker opens. Disconnect the
   tunnel and check for an immediate toast. Fail the notification helper with
   a synthetic marker in its output and check that logs omit the marker.
5. Change local session defaults in one window and create a session in another.
   Check remote font and monitor actions on macOS, invalid effect values and
   touch menu group headings. In a remote session, use the dollar prefix to
   find a parked local session and return to it.

## Interrupted work and independent windows

1. While holding the microphone, interrupt the provider after a partial
   transcript. Lift and check that no text or Enter is sent. Reconnect
   during delivery and check the draft before choosing a destination again.
2. Leave a world installation dialog during removal. Reopen it after an
   induced failure. Check the operation and retry action. Race Cancel
   against completion and verify that a completed installation stays intact.
3. Open two windows with different backgrounds. Change one while the other
   has focus. Check colors, wallpaper, transparency and the active View menu.
   Close the target of an open palette before accepting a command. No other
   window should receive it.
4. Start a local session on an isolated server, switch to SSH and return via
   Sessions. Check that the original process survives. Interrupt SSH during
   authentication and retry with a world installer open. Check for one visible
   prompt and a single tunnel.
5. Compare a stationary landscape with the first frame of a session change.
   Check focus, edge shading and color. Repeat a streamed load with grading
   disabled and verify that earlier batches do not blur more than later ones.
