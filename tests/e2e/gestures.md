# Trackpad, pinch, pan, and latency acceptance

## GE-02 — Always-on pinch with scroll discrimination

Without pressing any zoom button:

1. Parallel two-finger movement scrolls the remote content without accidental zoom.
2. Spreading/converging fingers zooms locally around the fingers.
3. Moving their midpoint pans while zooming.
4. Ambiguous/tiny initial motion does not leak a remote click or begin both gestures.

Allow about 120 ms to distinguish scrolling from zooming. Shorten this to
50 ms once movement establishes intent. Preserve remote
scroll behavior and do not emit buffered events twice. Test slow pinches, quick
scrolls, diagonal movement, two-finger taps, and cancellation.

While the camera flies to another tab or session, try starting a right-drag
pan, a pinch or a modified wheel zoom. The camera must land on the original destination without a
queued zoom. Repeat in Flat 2D and Flat 3D. After landing, verify the first
gesture works and that plain scrolling still reaches the terminal.

Run `uv run tests/gpui/e2e/run.py tabs-and-panes/pane-add-controls
tabs-and-panes/title-double-click mac-trackpad/zoom-and-pan` for the split button, the
title and a combined zoom and pan. By hand on macOS, wait until the new tab has painted
and the camera and docks have settled. A combined 1.25× zoom and 28-point
right, 16-point upward pan must keep the same canvas point under the moving
midpoint. Click the painted
split button. The view must stay where it was. Double-click the new pane title twice. The first double-click
fits the pane or shows its 30% overview if the pane already fits. Check for
an intermediate camera position and a return to Main on the second click.

Run `uv run tests/gpui/e2e/run.py tabs-and-panes/split-keeps-view`. Zoom out, zoom
in, pan, fit a pane and open the overview, then split by button and by shortcut.
Scale and position must be the same before and after each split.

On a Windows Precision Touchpad, put the cursor over an off-center workspace
point. A stationary pinch should keep that point under the cursor. During the
same contact, slide diagonally, hold the finger spacing steady, then reverse
the pinch. The workspace should follow the slide continuously. Lift both fingers
and start a fresh parallel scroll over a terminal to check scroll ownership.

On macOS 27 with an iPadOS 27 Sidecar display, leave desktop controls enabled.
Use one finger to select a session, scroll the Agents list, and resize the dock
by dragging its inside edge. Scrolling must not activate a row. Lift, then tap
a row and verify exactly one action. Park the mouse away from the pane header. Move two fingers across the workspace while spreading them. The
point between the fingers should follow them as the workspace zooms. Lift the
fingers and hover the header with the mouse. Pane actions should appear on
hover and hide again when the pointer leaves. Repeat in a second window.

On Windows and Linux, interrupt a trackpad pinch by opening the command
palette or changing tabs. Close the palette and scroll. No old zoom or
scroll suppression may remain. On macOS, Windows and Linux, open a modal
dialog, tab menu, context menu, inline history panel, or modal/popup mod
overlay and pinch over it; the workspace behind it must stay still. In a
terminal, stop a flick before the
first momentum frame and flick again. Verify the second scroll starts a
new gesture, with one end event for the first gesture.

## GE-03 — Continuous pinch → one-finger pan → pinch

Acquire local navigation with two fingers. Lift either one, pan with the survivor,
add another finger, and continue zooming/panning. Repeat with pointer index/order
changes. Navigation ownership lasts until all contacts lift. Re-adding a finger must
not jump, reset the zoom, or start a remote drag. After all fingers lift, a fresh
parallel two-finger gesture can scroll normally again.

## GE-04 — Free workspace navigation

Double-tap or double-click each sidebar divider to fold and unfold it.
The divider must start moving on the next frame even on a slow connection.
Check that the list stays compact while narrow, switches as the divider
passes the compact threshold, and keeps icons inside the panel. Reverse
midway and check for a jump.

Use a workspace with a different aspect ratio from the device. Zoom and pan
along both axes at small and large scales.

- Allow the workspace to move freely across the viewport.
- Do not recenter a smaller axis or snap back when a finger lifts.
- Keep navigation smooth across surface/rotation changes and keyboard transitions.
- In Graffitty, repeat with left/right/both sidebar docks and after resizing them.
  Zoom follows the visible main-content rectangle, including its horizontal
  offset. Pinch anchors and inverse hit testing must agree with the rendered
  projection; the terminal cursor must not be considered visible behind a dock.
- From a zoomed-out, off-center view (navigated Main, Pane/All fit, or Overview)
  on mobile and desktop, hide, show, fold, unfold, open/close, and resize side
  panels (left, right, both, and bottom bands) in Flat 2D, Flat 3D, and 3D
  scenery worlds, including mid-slide reversals. Only the panels move: the
  canvas and background must keep their exact screen position, zoom, pan, and
  focused pane throughout the transition and at rest, with no center jump.
- Repeat with a floating (undocked) panel open, both right after tapping inside
  it and with it untouched. Touches on the panel's body or title stay with the
  panel; one- and two-finger pan and pinch elsewhere still navigate the
  workspace. Only modal windows (dialogs, menus) block the whole workspace.
- Drag a pane by its title (mouse and one finger) and hold the pointer still
  near each edge of the visible content, including next to a docked sidebar
  and below the tab bar. Within 24 px of the edge the view pans toward it
  after a quarter-second dwell, easing up to full speed; the pane stays under
  the pointer. Closer to the edge pans faster, and a corner
  is no faster than one edge. Moving out of the band, over the tab bar or onto
  a sidebar stops at once, and coming back starts a fresh dwell. A frame stall
  or a backgrounded window never jumps the view. Panning stops at the layout
  limit.
- The point of the title you grabbed stays under the finger for the whole drag,
  and the pane lands where it is shown. Check:
  - a narrow pane, all the way to both screen edges;
  - a press while the view still glides (right after a tap or Overview);
  - a pane that typing has just enlarged;
  - a pane carried into another tab.
- Show the same tab on a computer and a phone, and use the computer. After three
  quiet seconds, let the phone's first touch drag a title. The panes keep their
  places until the lift. The pane drops, then Main View takes the phone's size.
- In Main View on Android and iOS, open a scratch shell at an idle prompt.
  Drag the inside edge of each sidebar slowly, pause, reverse and lift.
  The pane border follows the sidebar on every frame, including while
  waiting for a remote resize. Check a recording frame by frame for a
  widening gap or sudden jump. Terminal lines rewrap while the finger
  is down, and live output keeps scrolling.
  With a PTY resize logger, check:
  - Resizes arrive one at a time. Each waits for the previous one's
    reflow, so there are far fewer resizes than move events.
  - The last resize matches the width at the lift and arrives at once.
  Repeat with a second finger canceling the resize. The original sidebar
  width and PTY grid return at once.
- A pinch may straddle a docked sidebar; see GE-08.
- In Graffitty Flat 2D and Flat 3D, start adaptive typing zoom and interrupt it
  with pan, wheel zoom, or pinch, both from Main and from an overview. Manual
  movement takes over from the displayed frame without a snap. After release,
  terminal output and the typing idle timeout must not move the camera again.
  Fresh typing resumes adaptive framing smoothly from that view. Repeat while
  adaptive zoom is returning to rest and with Android/iOS touch navigation.
  After a trackpad pinch, the pane title should retain its normal displayed
  size and the sheet should stay sharp through idle. Fit the pane without
  switching tabs and check that it reaches the same frame as a fresh fit.
- Main View detent and wheel zoom anchor: pan or pinch near Main View until it
  snaps into the detent (`Δzoom ≤ 0.05` and center within `3.5%` of the shorter
  viewport side). Keep pulling smoothly in the same gesture to leave via the
  wider exit band (`0.08` zoom / `5.5%` position); pausing more than `300 ms`
  restarts from the visible Main View rather than a hidden offset. Turn the
  mouse wheel over an off-center point and verify that point stays anchored
  while notches ease out smoothly, snapping cleanly onto Main View when a notch
  lands within `0.05` of Main zoom.
  Zoomed out, press Cmd+B, then pinch or Cmd+wheel back toward Main View while
  the docks slide. The snap compares with the Main View it lands on, the area
  for the new docks, so the frame after the snap moves the panes no more than
  the entry band. Keep pinching right after the snap: the view resumes from the
  snapped view, never shifted by the old dock's width. Code:
  `framing.rs` `detent_snap_tests`.
- Typing return after a pan-only excursion: from Main View, pan ~50 px without
  zooming and type a key in a pane inside Main — the view glides back to Main
  View. Turn the wheel one notch (or pinch/fit) and type a key — the chosen
  view stays put.

## GE-07 — Graffitty three-finger remote switching

Connect at least two remotes with distinct scratch panes. Three fingers moving
left select the next connected remote; right selects the previous, in connection
order. Restore that remote's last selected tab/pane rather than opening another
terminal. Saved but disconnected remotes are skipped. No wrapping at either end:
show a small resisted displacement and spring back.

The desktop slides horizontally with the fingers and settles smoothly on release.
The workspace root and dock sidebar belong to the same centrally managed sliding
presentation, including the outgoing snapshot; the sidebar must not remain fixed
or cover the outgoing desktop. Floating controls and menus are stationary chrome.
Cancel/settle resets every registered desktop layer, not a list of widget offsets.
A short drag snaps back without changing the settled selection; a deliberate
swipe or flick commits. Reversal, cancellation, a fourth finger, focus loss,
rotation, and disconnect during the gesture must not leave translated content,
a stale screenshot, clicks, held buttons, or momentum in either remote.

Three-finger **vertical** movement continues scrolling; two-finger pinch/pan and
one-finger input retain their existing behavior. Lock the axis after clear intent.
Remaining fingers after a completed/canceled swipe must not click or scroll the
new remote. Popups, controls and keyboard editing keep touch ownership. Verify
with a real PTY/browser event logger, on phone and foldable geometries. Observe
rendered motion and frame pacing on a device; Rust tests alone cannot establish
the animation's feel or absence of device input leakage.

## GE-08 — Graffitty pinch across a docked sidebar

Dock a list panel (Agents or Sessions) and put one finger on its content and
the other on the main area, in either order. The two fingers pinch and pan the
workspace exactly as two fingers on the main area do, anchored under both.

On a populated subtab with Agents docked and a working row visible, repeat a
moving-center pinch on the workspace. Verify the panes visibly scale. Record
Agents layout and paint calls per rendered frame, their combined ms/frame, and
SurfaceFlinger frame intervals. The working indicator should keep rotating while
unchanged rows stay drawn. A changed status should update on the next render.

Every contact has one owner while it is down. The sidebar gives up only a
finger that is still resting: one that has not moved past the touch slop and has
been down for less than 400 ms. That finger is canceled in the sidebar, so it
selects no row, presses no button and scrolls nothing, and the sidebar receives
nothing more from it until it lifts. A main-area finger takes a sidebar finger
along only while it is resting too, or already navigating.

Whatever a surface has decided on, it keeps:

- A finger already scrolling the sidebar keeps scrolling it; a second finger on
  the main area starts its own one-finger gesture.
- A finger held on the sidebar past 400 ms stays a long press there.
- A pane drag or one-finger scroll under way is never interrupted by a sidebar
  touch. The drag continues and the sidebar handles the second finger itself.
- Dock titles, resize edges and stack dividers never join a pinch, nor do a
  compact band's drag body, floating buttons, the key bar, scroll bars or a
  floating panel over the sidebar.

Check both finger orders, left and right sidebars, top and bottom bands, a
narrow and a wide sidebar, and both hands' natural landing delay. After every
case, a plain sidebar tap, sidebar scroll, title fold, edge resize and
main-area tap must still work on the first try, with no stuck pressed row or
button. Repeat GE-03 with the surviving finger on the sidebar.

## GE-09 — Graffitty lists and menus glide after a flick

Flick a finger across a touch context menu and across a panel list (Agents,
Sessions, Resource Monitor), floating and docked. The content keeps moving
after the finger lifts and slows to rest with the same momentum model as
one-finger terminal scrolling. A drag that rests before the finger lifts stops
where it is.

- On iPad and Android, start in the middle of Agents and Sessions. Move
  quickly, slow sharply without reversing, then lift. The list may coast or
  stop but must never glide backward. Repeat in both directions. Reverse
  deliberately before lifting and check the new direction is respected.
- The model is shared by terminals, panels, menus and lists. Release speed and
  the start threshold follow Chromium's touch handling on Android (a quadratic
  least-squares fit over up to 100 ms of moves spaced less than 40 ms apart,
  50 to 8000 dips/s). Moves spaced 40–79 ms apart can still launch a glide:
  one segment must reach 150 dips/s, or two consecutive segments must show a
  steady drag in the same direction. Holding still for 80 ms before lift stops
  the glide. The glide
  decelerates as UIScrollView does (velocity × 0.998 per ms, so it travels
  about half a second of the release speed), to match the Apple rubber band. A
  quick flick in the same direction on a glide still faster than 350 dips/s
  adds that glide's launch speed (Chromium's fling booster).
- A touch on gliding content stops it and is not a tap: no row is activated and
  no menu command runs. Holding that finger still becomes a long press, and
  dragging it scrolls, as on resting content.
- A glide that reaches the first or last row overshoots briefly and returns
  (GE-12); it never leaves the list displaced.
- A second finger, a canceled touch (including a finger the sidebar gives up to
  a pinch, GE-08), a mouse wheel, rebuilding the menu and closing it all end the
  glide.
- Hold a menu row with one finger and add a second. Lift the first and
  tap a row with a third finger while the second stays down. No row lights
  or runs. After all fingers lift, a fresh tap runs exactly once.
- A mouse drag on a menu does not glide.

Judge the feel on a phone and a foldable; headless tests only establish that a
flick glides, brakes and rests.

Three-finger remote-switch fixtures start all contacts in the usable workspace
region after dock reservations. A narrow phone may place the full-window center
inside a dock; that is not a workspace gesture starting point.

## GE-10 — Graffitty terminal rubber band

With one-finger terminal scrolling (the default), the rows move exactly as far
as the finger, as a Chromium page does, at any font size or zoom. Drag a
terminal with scrollback past its first row and past its live bottom. The content shifts away
from the pulled edge, by about a twentieth of the finger's travel, leaving an
empty band there, while the viewport stays on the same rows. Lifting the finger
lets it settle back with no displacement left. A flick whose glide reaches an
edge overshoots briefly and returns. Three-finger scrolling behaves the same.
The look is the same as on a Mac trackpad, not Android's own stretch.

- A terminal with no scrollback can still be pulled, both up and down.
- An alternate-screen or mouse-reporting application (Vim, less, htop) does not
  stretch; its own scrolling is unchanged.
- A second finger, a canceled touch, a key press and a touch that brakes a
  glide all release the stretch; none leaves the content displaced.
- Taps, double taps, long presses, Shift+drag selection and pinch are unchanged
  by the stretch, including a tap made while it settles.
- Drag a terminal selection upward through scrollback with the bottom line
  half visible. Its visible part keeps the selection background up to the
  selected column, including when scrolling settles on a whole row.
- A hard flick into the first row or the live bottom ends there, as a
  Chromium fling ends at an update that scrolls nothing: once the bounce has
  settled, the very next tap is a tap (it clicks or focuses), never a brake on
  content that no longer moves.
- Chromium pages on the Chrome backend stretch and bounce under a finger as
  they do under a Mac trackpad: the finger's travel moves the page exactly,
  and its phases (with the glide as momentum) reach Chrome's own rubber band
  through the host's native scroll events. The Alloy backend stops at the
  page edge, as it does for trackpads.

## GE-12 — Graffitty lists, menus, panels and dialog text rubber band

Drag past the first and last row, with a finger and with a Mac trackpad, in:
a touch context menu and its submenus, the mobile menu, the Agents and Sessions
panels (floating and docked), the tab list, notification history, settings
dialogs, the connection page, the Info dialog, Messages and its log, and the
graph delivery details. Each behaves like GE-10: the content follows the
finger (or trackpad) one-to-one while it scrolls, then stretches past the edge
by about a twentieth of the extra travel and settles back on release. A flick
that reaches an edge overshoots briefly and returns. The tab strip stretches
sideways under a trackpad swipe. In a mod with a vertical list inside a
horizontal scroller, a mostly sideways swipe pulls the outer content at
either end. A mostly vertical swipe scrolls the list. Each keeps its axis
through momentum, including when the pointer leaves the list. In the narrow
mobile menu, a sideways drag over an icon scrolls the strip. Holding the icon
before dragging still repositions the floating menu.

- On Android open About Graffitty from Home settings and again from a
  session’s Info command. Pull the text down 120 points, hold for 250 ms,
  then lift. Record the release alongside an Agents or Sessions pull.
  The text and thumb should return over several frames even when the
  report fits. Close mid-return and reopen at the top without a jump.
  Repeat with a flick and with a cancelled touch. The first frame after lift
  must start from the visible pull. A long press during a scroll must not
  open text selection. A stationary long press must still select text.
  With a report taller than the screen, flick from the top to the bottom
  and back. Vary the starting distance so momentum barely crosses the edge
  on some frames. Check that the report stretches and returns at both ends
  without a second touch.
- Open Chromium’s three-dot menu near the bottom of the window. If the
  Presentation mode row fits in the window, it appears in full without a
  scrollbar. A menu taller than the available space still scrolls.
  With the Android keyboard hidden, open the menu and tap the three dots
  again. Repeat with a tap on page content. Both taps must dismiss only
  the menu, without showing the keyboard, following links or focusing
  the address bar. The next tap on a text field must still open the keyboard.
- Content that fits can still be pulled; a panel list that fits does not steal
  a pull its enclosing list can scroll.
- Every scrollbar follows the pull as a Mac's does: while content is past an
  end, its thumb shortens by the share of the view left empty and stays
  against that end, then returns with the content. This includes terminals,
  panel lists, menus, settings, and dialog text (Android's overlay scrollbar,
  which never covers the text).
- Mouse wheels scroll in steps and never stretch; a wheel ends any pull.
- On Android and iOS, drag the terminal thumb immediately, before a long
  press. Move outside the track while dragging. Only the thumb's finger
  controls scrolling. Lifting it ends the drag without an extra fling.
- Hold the empty track. Check for one immediate page step followed by
  repeats until the thumb reaches the finger. Cancel the touch or switch
  panes while holding. Neither pane should receive any further repeats.
- The live dictation preview follows the same scrolling and thumb behavior,
  including a second finger while the microphone is held. Reviewing earlier
  words pauses automatic following until the user returns to the bottom (UI-06S).
- A drag that starts on a row, button or menu command scrolls and never
  activates it; a tap made while a pull settles still activates.
- A touch on a list that is still gliding brakes it without activating the row
  beneath. A glide that hits an end stops there with its bounce (GE-10), so a
  tap right after it activates. The Android key strip behaves the same.
  This includes a glide begun from a panel's blank space: a finger that lands
  on a row brakes it, and a drag the other way follows the finger throughout.
- In the Agents panel, start a short flick with a small movement, then lift
  while a working indicator animates. The list keeps gliding through status
  updates and a pull past an edge springs back on release. Repeat mid-list in
  Agents and Sessions with move events 50 ms apart. Lifting immediately
  coasts. After a 60 ms pause, a 4 dip correction followed by lift stops.
  A steady flick after that pause glides at the new drag speed. Resting the
  finger for 80 ms before lifting stops the list.
- Motion is continuous: no whole-pixel stepping, jumps at the drag threshold,
  or snap at the end of a release.
- On Android, read-only dialog text (a native selectable view, GE-13) moves
  the same way: its drags go through the shared rubber band, never Android's
  own stretch overscroll.

Judge the feel on a phone, a foldable and a Mac trackpad; headless tests only
establish the pull, release and travel distances.

## GE-13 — Graffitty dialog text selection and copy

Read-only dialog text (Info, Messages and its log, graph delivery details,
notification history) selects like a terminal, and has no Copy button.

- Desktop: dragging selects characters; a double click takes a terminal word
  (paths such as `~/project/graffitty-dev` stay whole, following
  `selection_word_boundaries`) and dragging on extends a word at a time; a
  triple click takes the line without surrounding blanks and dragging extends a
  line at a time. Cmd/Ctrl+C copies the selection (everything when nothing is
  selected in Messages); the context menu offers Copy and Select All.
- On iPhone and iPad, hold a word in Messages, Open log or About. Drag to
  extend the selection by whole words and lift for Copy or Select All. Start
  dragging before the hold completes to scroll the text.
- Android: the text is a native selectable view. A long press or double tap
  selects a word with the system's handles, and the system's floating toolbar
  offers Copy and Select all. The copied text is complete, including Unicode.
  Messages' Open log shows the same in-app viewer as desktop, not a system
  dialog. A vertical drag scrolls (GE-12); after a long press the finger
  extends the selection instead.
- Selecting never scrolls the dialog away under the finger; dragging a desktop
  selection past an edge scrolls toward the pointer.

### GE-13E — Text you can edit

Boxes of several lines and the dictation draft, on a phone or tablet:

- A hold selects the word, with a handle at each end. The pill offers Cut,
  Copy, Paste and Select All; an empty box offers only Paste.
- Dragging a handle moves that end, across lines too.
- A tap places the caret and opens the keyboard. Typing closes the pill.
- A handle that scrolls out of the box hides.

## GE-11 — Graffitty slow tap on a terminal

With one-finger terminal scrolling, rest a finger on a terminal without moving
it and lift before the long press fires. It is a tap at any duration: a quick
touch and a deliberate half-second one both click once. Held until the long
press, it opens the context menu and the lift adds no click. A double tap still
needs its second tap soon after the first.


## GE-14 — Chromium presentation exit

1. Enter presentation mode on a floating Chromium pane. Drag slowly down from the top edge, each upper corner and each side edge within 56 logical points of the top on a touchscreen. The pane must stay the same size. Repeat starting 50 logical points below the top on a pane taller than 160 points, and in a tiled layout beside a divider: the divider must not move. A tap alone must leave the exit button hidden.
2. Verify the exit button follows the finger before and after the reveal threshold. Lift early and check that it slides back.
3. Pull past the threshold and release. Check that the button settles, can be tapped to exit, and hides after three seconds when left alone.
4. Repeat with a sideways swipe and a pinch. Neither should trigger the exit button.
5. Resize from the sides below that band and from the bottom. With a mouse, the top edge and upper side edges show no resize cursor. After exiting presentation, verify that the top edge resizes again.

## GE-15 — Graffitty long press on a divider or resize edge

Use a tiled tab with two or more panes and one floating pane.

1. Rest a finger on a tiled divider without moving it until the long press
   fires. The divider and every pane stay where they were: no jump, resize or
   drop. A bare gap has no menu. A wire under the finger can open its menu
   just as it would on a right-click.
2. Repeat with slight finger jitter, on a floating pane's resize edge, and on a
   pane header (move). Nothing moves or drops.
3. Start a divider drag, then add a second finger (pinch). The divider returns
   to where it started; the pinch navigates.
4. Drag a divider normally and lift. It stays where the finger lifted, once.
   Start near each outer edge of the grip where it overlaps a terminal or
   Chromium page. The divider moves and the underlying content stays still.
   Start just outside the grip and confirm normal scrolling still works.
   Floating resize and pane moves commit as before.
5. With a mouse, divider drags, right-click menus and pane drops are unchanged.

## GE-16 — One preview while reordering a workspace tab

1. With a mouse and two tabs, drag the second tab left across the first.
   Keep the pointer inside the window, just below the strip.
2. Move across a gap and the plus button. Throughout the strip and the first
   48 points below it, only the lifted tab should follow the pointer.
3. Release one point below the strip at the first slot. The tab moves once.
   No extra tab or window opens.
4. Repeat over an empty canvas at exactly 48 points below the strip.
   The strip stops showing a reorder and the drag preview takes over.

## GE-17 — Carried panes look as they do at home

1. Connect two terminals, with one wire solid and one dashed in its own
   color. Queue a message for a busy agent. Add a Chromium pane to the tab
   and open a second window on the same server.
2. Drag a connected pane's title over the second window. Before the drop,
   compare its panes with the first window at the same zoom: title, header
   buttons, borders, terminal text, and Chromium's tab strip, address bar
   and page.
3. The wires keep their curves, colors, patterns, arrowheads, reroutes and
   sockets. A link from a terminal to its Chromium pane follows both.
   Queue marks blink and a sent message travels along its wire.
4. Zoom the second window out. Each carried pane shows its status strip.
5. Type in the first window from a script. The carried text updates.
6. Hover and click cannot reach a carried pane before the drop.
7. Drag the pane outside every window. The floating preview shows the same
   panes, and a Chromium page does not turn gray. Release it: the preview
   stays whole until the new window draws.
8. In steps 2 and 7 the first window shows nothing of the carried panes: no
   wire, socket, link, status strip or outline.

## Main View resize and trackpad regression

- Open and dismiss the keyboard before the first resize reply reaches the
  client. Fit Main View during that round trip. The outline must stay at
  the final height without a detour through the keyboard-sized layout.
- Repeat the foldable keyboard fit in controls.md with the camera already
  aligned. Change only the available height. Compare the last frame before
  Fit with the first frame after it and check for a one-frame square outline.
- Pinch on Windows and Linux (Wayland and X11 where available). Check that
  the initial point stays anchored and two-finger scrolling works immediately
  after release. Record the input backend when pinch events are unavailable.

- With the keyboard opening or closing, double-tap a pane title to fit it.
  Repeat using the Main View command. Compare the outline and pane corners
  in consecutive frames before and after the layout acknowledgement.
  Delay the previous keyboard resize reply until after Fit starts. Its
  acknowledgement must not release a fit targeting a different height or tab.
- Interrupt a fling with a touch, release, then scroll a different pane.
  Verify that inertial ticks stop and the new scroll starts normally.
  Cancel a browser presentation touch and begin a one-finger drag. Check
  that no old contact contributes to a pinch.

### Desktop trackpad boundaries

1. On Wayland, pull past a terminal edge on both axes. Stop one axis,
   then the other. Expect a single spring-back after the final stop.
   A wheel step still scrolls normally.
2. On Windows, move both fingers while pinching. A stationary midpoint
   keeps its anchor. Changing the midpoint also pans the workspace.
3. Fling into a scroll boundary and jump to a prompt during the glide.
   Momentum must leave the prompt in place until a fresh gesture.

## GE-18 — Hand gestures (experimental)

Run it on macOS, Windows and Linux. On Windows and Linux, open the panel from
**View → Hand Gestures (Experimental)**: F4 is the key on a Mac only.

Needs a computer with a camera and a person in front of it. A build, a unit test
or a replayed recording is not a pass. Steps for users:
[hand-gestures.md](../../docs/everyday-use/hand-gestures.md).

### Hand model download

1. Start with no `models/hand-gestures` folder in the app data directory.
   Press F4. The panel reads **The hand model is not installed.** with the
   download size. The camera light stays off and the system shows no camera prompt.
2. Click **Download hand model**. Progress advances, then the camera starts.
   Click **Cancel** during a second attempt. No partial folder remains.
3. Go offline and download. The panel reports the failure with a reason and
   offers **Retry**. Go online and retry.
4. Change one byte of an installed `.onnx` file and reopen the panel. The
   camera must not start. **Remove hand model** and download again to recover.
5. Click **Remove hand model** while tracking. The camera stops and the
   folder is gone.

### Panel and camera

1. Open Hand Gestures with F4. The bottom dock has a single header and an
   **Experimental** badge. F5 does nothing for gestures.
2. Fold and unfold the panel. Tracking continues while folded and the
   workspace reclaims the space.
3. Drag the header to a sidebar, float the panel and dock it again. Check
   the camera controls and the live preview.
4. Close the panel and verify the camera light goes off. Hide the docks,
   then press F4. Tracking starts and the docks stay hidden. Show the docks
   and check the controls appear at the saved position. Repeat with the
   panel saved floating.
5. Dock the panel at the bottom. The camera uses the available height and
   keeps its aspect ratio, with the controls beside it. Narrow the panel in
   a sidebar. The controls move below the preview and stay reachable.
6. Switch the app language. Panel, menu and palette text is translated.
   The marks over the hand stay in English.

### Choosing a camera

1. With one camera, the panel shows no camera list.
2. Plug in a second camera. Within about two seconds the list shows
   **Automatic** and both cameras by name. Automatic uses the built-in one.
3. Choose the external camera. The preview changes to it. Close and reopen
   the panel, then restart the app. It is still chosen.
4. Unplug it while tracking. The built-in camera takes over. Plug it in
   again. The preview returns to it.
5. Unplug the only camera. The panel says **The camera was disconnected.**
6. Turn camera access off in the system. The panel says where to allow it.
7. Hold the camera open in another app. On Windows and Linux the panel says
   **Another app is using the camera.**

### Gestures

1. Run each gesture in hand-gestures.md once with **Act on gestures** on.
2. Turn **Act on gestures** off from the panel, then from the command
   palette. The preview names each gesture and nothing moves.
3. Point with the right hand and pinch with the left. Move apart, then open
   the right palm while moving the left. The final pane size stays fixed
   through release and the server reply.
4. Carry a pane over the red bin and take the hand out of view. The pane
   stays open. Carry it again and open the hand. It closes.
