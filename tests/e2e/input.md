# Keyboard, IME, and modifier acceptance

See [README](README.md) for scope and evidence rules.

## Korean 10-key consonant cycling

Type 계속 진행하시오 with the system Korean 10-key keyboard. Capture
terminal input and check for duplicate syllables and unnecessary DEL bytes
when 진ㅅ becomes 짆 and then 진히. Repeat with 입력 and 많.

## Prompt navigation at history boundaries

At a shell prompt, press Shift+Up past the first OSC 133 mark. Verify the
oldest retained row appears. Shift+Down past the last mark must resume live
scrolling. Repeat with explicit unconditional PreviousPrompt and NextPrompt
bindings in a shell without marks. Each command goes straight to its edge.
Neither command may scroll the main screen while a full-screen app uses the
alternate screen. In that app, verify Shift+PageUp, Shift+PageDown, Shift+Home
and Shift+End reach the program. Repeat with an explicit `when = "alt_screen"`
scrollback or prompt-jump binding. The program still receives those keys.

Scroll until a prompt is partly hidden at the top. Previous Prompt must
reveal it fully. A second press must reach the preceding prompt. Jump while
a trackpad fling is coasting and check the view stays at the destination
until the next deliberate scroll.

During a prompt-selection scroll animation, jump to another prompt. Wait for
the animation to finish and verify the viewport stays at the new destination.
Repeat with a line wheel and a touch drag. Both must take over immediately.

## IN-01 — SwiftKey toolbar and normal editor contract

1. Select SwiftKey Polyglot as the Android IME. Compare a normal text field with
   the active Graffitty terminal. Open the keyboard from the floating button.
2. Repeat in Programming Mode, after hiding/reopening the keyboard, and reconnecting.
3. Check the keyboard's upper toolbar/menu and suggestions where enabled by its settings.

The keyboard keeps its normal toolbar when the terminal has focus.
The connection exposes valid editor selection and extracted-text
information rather than raw-key-only/unknown-editor behavior. Returning a valid local
IME snapshot must not claim to expose the entire remote application's document.

In the server editor and Remote Access, enter `한🙂é` in a non-secret field.
Select the emoji and final letter from right to left. Confirm the caret stays
at the leading edge. Replace the selection with Korean input and verify the
first syllable stays intact. A UTF-16 query that cuts through the emoji must
report the actual range of the text returned.

Regression: text input enabled alone did not restore the toolbar. A null
`getExtractedText()` response suppressed it in the tested keyboard. Keep a test for
that contract as well as a device-visible toolbar assertion.

With a keyboard that indicates private mode, switch from a server address to
a password, SSH answer or dictation API key. Use only dummy text. Android must
request no personalized learning and no suggestions even after revealing the
value. Check the keyboard indicator separately. Ordinary fields and the terminal
must regain their own options. On iOS check that masked fields use secure entry
and the system keyboard. Hide the value again after testing reveal.

On Android and iOS, focus a dummy SSH answer. Open the server card menu,
then tap over the answer. The tap must dismiss the menu without editing the
answer. Repeat with the SSH log Copy menu. Switch to Settings and open About.
The answer must never take touches through either screen. In the server
editor, open Stream Quality and press hardware Tab. The list closes and
focus advances.

With the keyboard up, open an input under a toast. The native field must
take focus immediately and keep it when the toast leaves. Dismiss the
keyboard while the toast is visible and check that it stays down afterward.
Repeat with a modal covering the field. The modal must block new focus,
edits and Return. Request the keyboard with the modal already open over a
mounted field. Closing the modal must resume that request once. Repeat with
the request cancelled before dismissal and verify the keyboard stays down.

While a toast overlaps a newly focused input, type across its disappearance.
Check the displayed text against the exact keys entered, including a Hangul
syllable still in composition. Press Return before the toast leaves and
verify one submission. Check that the edit arrives exactly once before submission. Repeat when switching between two different field
types. No composing text should appear in the terminal afterward.
On Android, return from the field to a focused terminal with the keyboard
up. Check that it stays up without briefly closing. Repeat with a destination
that has no input and verify that the keyboard closes.

On iOS, start a Hangul syllable in the terminal. Open a native form field
and immediately press a hardware key. Repeat with Backspace. No unfinished
terminal text should enter the field during the focus change.

## IN-02 — Unfinished composition is live and deletable

On Android, leave a Hangul syllable composing in the terminal. Open the
command palette, a rename field or the browser address bar. No delayed
commit from the old keyboard connection may enter the new field. Return
to the terminal and verify the next key appears once.
On iPad, disconnect a hardware keyboard while an automatically focused
field is active. The software keyboard should stay hidden until requested.

On iPad, use the Korean 10-key keyboard in a scratch terminal. Tap the
ㄴ key twice to form ㄹ, then ㆍ and ㅣ for 러. Check that the host receives
only 러 once the syllable commits. Repeat with 로, 가러 and 려. Delete a
stroke mid-composition and verify the preceding output stays intact.
Check that two deliberately separated ㄹ inputs still produce ㄹㄹ.
Type 입력 twice, separated by spaces. Type 만, then tap the ㅅ/ㅎ key
twice to change 만ㅅ to 많. Verify the terminal receives 입력 입력 많
without an extra ㄹ or 만.

Type an unfinished word slowly, one key at a time. Without committing it, backspace
once, then erase it entirely. Repeat with several words, spaces, punctuation,
composition replacement/autocorrection, and hide/reopen mid-word. Test both keyboard
modes; include non-ASCII composing input and supplementary characters.

Expected: each composing update appears promptly at the host. Deletion takes effect
immediately, not after deleting an invisible local word. No duplicate recommit,
extra characters, stale word, or corruption of earlier remote text.
During composition of `a🙂b`, insert `한` at UTF-16 offset 2, inside the emoji.
The caret rounds to offset 3. Expect `a🙂한b` without replacement characters.

The first composing key is typing: its sparks, the pane zoom and the typing
camera start together, once per composition change, without sending the preview.

On Android, type `입력` with Cheonjiin. Tap the ㄴ/ㄹ key twice, then
compose ㅕ and add ㄱ. While the dots are visible the host must have only
`입`. Commit and check for exactly `입력`, with no extra ㄹ or remote erase.

Korean: with a keyboard that keeps the whole word composing (SwiftKey, Gboard
with suggestions), type a multi-syllable word such as `안녕하세요` without a space.
Each syllable reaches the host as soon as the next one starts; only the syllable
still being built is a local preview. Backspace into a syllable already sent
(`안녕` → `안녀`) erases it at the host and reopens it as the preview. Japanese and
Chinese conversion still stay local until committed.

With SwiftKey Programming Mode, compose `한글` and tap its Right Arrow while
`글` is still under composition. A zsh suggestion of `한글잘됨` must yield that exact editable buffer.

Regression: writing N letters must never require N ignored Backspaces. Test
`setComposingText`, `commitText`, `deleteSurroundingText`, and code-point deletion,
not just injected physical Delete events. Test pending-text/deletion ordering,
including remote Backspace while a terminal preview is open (e.g. rewriting an
already-sent Hangul syllable or deleting before a Cheonjiin vowel) and `commitText("\n")`
while composing so neither is swallowed or sent as raw LF.

On Android, replace the full composing word after the host has received
`안녕` from `안녕하`. Try an empty commit, a switch to Latin composition, and
a batched edit (`beginBatchEdit` -> `setComposingText("", 1)` or
`deleteSurroundingText(3, 0)` -> `setComposingText("안녀", 1)` ->
`endBatchEdit`). Check the host against the resulting editor text after each
edit. Only the replaced span may be erased (exactly one `DEL` for `녕`,
without erasing and re-sending `안`). On iPad, start another marked range
after `한` with a physical keyboard, then revise or delete the already-sent
prefix while marked text is active. Confirm the first syllable arrives once,
only the new range is underlined, and Backspace reaches the host instead of
being swallowed while preedit is open. With the on-screen keyboard hidden,
opening a form without requesting text input must keep it hidden.

## IN-03 — Enter and control keys are keys, not plain text

Use a raw PTY event/byte logger and a scratch editor on the Mac:

- Soft-keyboard Enter, IME action Enter, and physical Enter send Return semantics.
- Enter must never produce `a`, a duplicated character, or an unexecuted text newline.
- Tab, Escape, Backspace, Delete, all arrows, Home/End, and Page Up/Down work.
- Test arrows and Enter immediately after rapid composing/committed text; they cannot
  overtake queued text.
- Test repeat/hold and release for navigation keys, including cancellation.
- Compare SwiftKey Programming Mode Ctrl+Enter (one-shot and locked Ctrl) with
  Graffitty's accessory Ctrl + Enter in the same scratch terminal with CSI-u enabled.
  Both must deliver Ctrl+Enter, followed by plain Enter after releasing Ctrl.
  Repeat with pending composition. Record the terminal bytes, not just native events.

Record actual host bytes/events and resulting text/caret position. A correct Android
keycode or client callback alone is insufficient evidence.

With Ctrl+H bound to pane navigation and typing zoom enabled, zoom out
and choose Send Literal. Press Ctrl+H once. Verify one terminal keystroke,
normal typing zoom and no navigator request. Press Ctrl+H again with a
navigator that returns a plain pass. Verify one request and no typing zoom.
A pass with `effects: true` must restore the normal typing response.
Delay the navigator reply and type a letter or commit a Korean syllable.
Check that only the pane receiving the text returns to its prompt and zooms.
A syllable that already sparked during composition must not spark twice.
Queue two moves and type before the first reply. If the first move changes
focus, reveal the destination and deliver the text there once. Clicking
away and back must discard stale moves and text. Open terminal search
during the delay and confirm the search term never reaches the shell.
Repeat with an F2 press and release moving from a plain terminal to one
requesting Kitty key event types. Expect both events. In reverse, expect
only the press. A header click away and back or window blur must cancel
any outstanding directional focus change.

## IN-04 — No unintended repeats during lag

Run a baseline, then controlled delay/jitter and a temporary stall. Record the actual
network conditions rather than describing the connection as merely "laggy".

1. Tap distinct letters and navigation keys, then stop touching the keyboard.
2. Delay a release, interrupt a chord/drag, and disconnect/reconnect.
3. Compare soft-keyboard taps with physical key holds and intentional repeat.
4. Pause a remote reconnect after login, before session selection. Send five keys,
   an IME commit and a binary paste from the outgoing view. Select a session and
   type a new key.
   Check the server log for zero `no_session` input errors. Only the new key
   should reach the selected terminal. Repeat after closing the active session.
5. Hold an IME echo, queue a key, and switch sessions. Release the echo before
   the switch reply. The queued key must stay off the wire during the switch.
   On success it is discarded. On rejection it reaches the original pane once.
   While the switch is pending, also commit new text with a selection in
   scrollback. That blocked commit must leave the selection and viewport
   intact and must not trigger a typing zoom.

Expected: taps do not become repeated characters because releases arrive late; no
stuck modifiers/keys after interruption. Input remains ordered without lost intended
presses or repeated replay after recovery.

## IN-05 — Compact sticky modifiers

For Graffitty Android, test Ctrl, Alt and Shift individually and combined; no
on-screen Cmd key is offered. Test physical keyboard modifiers separately.

- Tap once: arm for the next complete action.
- Tap again: lock for repeated actions.
- Tap again: release; armed/locked/off are visually distinguishable.
- Keyboard down/repeat/up retain one consistent chord.
- Mouse down, drag/motion, and mouse up retain one consistent chord.
- One-shot state clears after the action, not before its release.
- Locked state survives repeated clicks until explicitly cleared.
- Toolbar and floating control taps do not consume a pending pointer chord.
- Cancellation, focus loss, disconnect, and switching targets release remote held
  state. Check interaction with physically held left/right modifiers as well.

Use the real terminal PTY mouse-reporting path and a browser event fixture that
records `ctrlKey`, `altKey`, `shiftKey`, `metaKey` on both click edges. Also test
modified wheel/scroll and selection drags; do not infer their correctness from clicks.

Drag a selection past the top or bottom edge into a neighboring pane. Check
that the original pane scrolls until release and the neighbor stays idle.
Repeat with DECSET 1002 and 1003 in a PTY fixture. Check that the original
program receives motion and one release. Switch tabs, switch sessions or blur
the window mid-drag. Returning with the button up must leave no drag active.
Hold left in the first pane and press middle in the second. The first program
must see one left release before the second receives its middle press.

On macOS, test Cmd-click selection, Shift-click range selection and Ctrl-click
context menus in a disposable fixture. Verify modifier state on both pane input
and keyboard events. Do not consume modifiers by decorating control-bar input.
Bind Shift+left click to another action. Verify Shift+drag still selects on
the primary screen and when Shift bypasses mouse reporting.

Graffitty touch selection: with one-finger terminal scrolling (the default), arm
Shift on the key strip and drag one finger across a terminal. The drag must be a
Shift+drag that selects text, not a scroll, also inside a full-screen application
that reports the mouse (vim with mouse on, tmux, an agent TUI); the strip's Copy
key then copies that selection and Paste inserts it. One-shot Shift is spent by
that one drag and the next drag scrolls again; locked Shift keeps selecting.
Chromium pages keep scrolling with Shift armed. Without Shift nothing changes.

## IN-06 — Chromium and terminal shortcut routing

Test platform-appropriate shortcuts in Graffitty's embedded Chromium, not just a
standalone browser. macOS clients use native Cmd shortcuts; Graffitty Android
uses its Android bindings regardless of the server OS and offers no Cmd button.
Ctrl remains meaningful for terminal control sequences.

Verify copy/select-all and closing a **disposable** browser tab with the intended
platform chord. Confirm shortcut routing does not close the entire workspace, leak
the shortcut letter into the page/terminal, or omit key-up. On Linux/Windows,
verify `Ctrl+Shift+C`, `Ctrl+Shift+V`, `Ctrl+Shift+F`, and any terminal `Ignore`
binding reach the focused Chromium page with `Shift` intact instead of being
swallowed or rewritten to `Ctrl+C`/`Ctrl+V`. Record any unsupported
browser shortcut separately from DOM modifier-delivery coverage.

On macOS, select a Roman input mode of an input method. On a disposable
page that logs keyboard events, tap K. Verify one `keydown` for `k` and one
matching `keyup`. Focus an empty input and repeat. It must contain exactly
one `k`. Switch to Korean, compose a syllable and commit it. Verify the
syllable appears once without the letters used to compose it. Paste a
single letter and verify the page receives no additional physical letter key.

When the browser's server runs on the same computer as the viewer, Copy, Cut
and Paste in a focused page run Chromium's native `copy`/`cut`/`paste`
commands, so Chromium uses the shared OS clipboard itself (the address bar
keeps its own editing). Verify them for a selection inside an iframe and in a
code editor such as CodeMirror or Monaco, and paste an image into a page that
accepts one. A server on another computer keeps the viewer clipboard bridge
(plain text, selection read and `insertText`, 64 KiB limit), because Chromium's
native clipboard there is the server's, not the viewer's. The
`android-chromium-clipboard` scenario checks an iframe copy and a paste on the
native path when its server is local, then forces the bridge for the rest.

In the address bar and Find field, type a long Korean query with an IME
that opens a candidate window. At 100% and 150% zoom, check that candidates
anchor to the visible caret after the text scrolls and after a resize.
In a separate empty field, enter `שלום` or `العربية`. Click between
letters and drag a selection. Each position must follow the visible
letter boundary, including the two ends of the line.

Typing in the address bar lists the profile's history below it, ranked by
Chrome's omnibox (`history-query`). Verify on Android, with SwiftKey composing
and with an external keyboard, that suggestions follow the visible text
including an unfinished composition, that tapping a suggestion opens it
without first dismissing the keyboard, and that the keyboard's Enter opens the
typed text unless a suggestion was chosen with the arrow keys. Escape (or Back)
closes the list before it leaves the bar. Tapping the list must not move the
keyboard focus to the page. `tests/chromium/chromium_history_e2e.py` covers only the
real history query on macOS, not this Android input. No device run is recorded
yet.

On macOS, CDP key events skip AppKit's text bindings. Blink applies the Option
word chords (⌥←/→, ⌥⌫, ⌥⌦) itself; the client sends the remaining ones as edit
commands: ⌘←/→/↑/↓ (with ⇧ to extend), ⌘⌫/⌘⌦, and ⌃A/E/B/F/P/N/D/H/K/T.
`tests/chromium/headless_chromium_e2e.py` checks them in a real input field.

On macOS, select Korean input with a terminal focused. Press Ctrl+A, release
Ctrl, then press the backslash key. Verify one right split, no literal `\`
or `₩` in the terminal, and normal Hangul composition on the next key. Repeat
with the ABC input source and after cancelling the prefix with Escape. A key
after the prefix never types into the pane, even when its action cannot run
there. The `commands.rs` shortcut tests cover only the chord resolution;
no macOS keyboard run is recorded.

Graffitty's shortcuts come only from `client.toml` `[bindings]` and the shared
action registry; menus, `Prefix+…` sequences and the command line show the same
resolved keys. Touch controls resolve the `android` platform: `CmdOrCtrl` is
Ctrl, application defaults use Ctrl+Shift, and the default prefix is Ctrl+A. With an external keyboard and with the on-screen Ctrl modifier, verify the default
prefix, one per-OS override (for example `key = { android = "Ctrl+B" }`), and that
a focused terminal still receives terminal actions (Copy, Paste, Search) after its
copy-mode/search keys. On Android with an external keyboard (on-screen keyboard
closed), verify `Ctrl+C`, `Ctrl+A`, `Alt`, and `Meta` letter chords reach the
terminal or shortcuts, and that releasing `Ctrl`, `Alt`, `Shift`, or `Meta` leaves
no stale modifier on subsequent on-screen IME or Hangul input. A desktop run with
touch controls or a unit test does not establish this on a device.

### Terminal key releases during composition

1. Enable Kitty keyboard event reporting in a disposable terminal. Press,
   hold and release a letter. Verify one press, repeats and one release.
2. Compose text with the platform IME. A key consumed by the IME must not
   send a standalone release to the terminal. Check a Ctrl chord that the
   terminal handles during composition still sends both events.
3. Switch panes or leave the app while holding a key. Release it after
   switching. The new pane must receive no release for the earlier press.
4. Repeat during pending pane navigation. Check the event log of both panes
   for a release without a matching press.

## IN-07 — Agent messages wait for human typing

In a disposable Graffitty agent pane, type with the IME and a physical keyboard
while another node sends a message. Repeat with a second viewer attached to the
same pane. New agent work must wait until three seconds after the latest human
terminal input, not three seconds after the first character. The draft remains
unchanged. Removing/muting the connection during the wait must prevent delivery;
terminal-generated replies and automated agent input must not prolong the wait.
Already-admitted native work and its acknowledgements are not cancelled just
because typing resumes. Input in a different pane must not delay this pane.

The server and provider-adapter tests cover the gate and permission recheck.
They are not an Android/SwiftKey physical-device pass for this scenario.

## IN-08 — Shared SwiftKey and Graffitty terminal modifiers

Use matching updated Graffitty Android and SwiftKey Polyglot builds, with
Programming Mode enabled and a disposable terminal/PTY logger focused. The
terminal editor advertises the shared modifier channel; ordinary editors and
normal keyboard mode continue using standard IME input.

- Arm, lock and clear Ctrl, Alt and Shift from each UI. Confirm the other UI
  reflects each state, including rapid taps and combined modifiers. Shared locked
  Shift modifies navigation; native Caps Lock outside this channel retains its
  existing meaning. Check Latin casing and Korean Shift alternatives. After a
  one-shot Shift + Korean alternative (for example `ㅃ` on physical `q`), tap
  and hold plain `q` and verify no stale Shift release or uppercase `Q` repeat
  leaks.
- Select one-shot Shift in Graffitty and hold a SwiftKey arrow through at least
  50 repeats. Verify modified press/repeat/release at the terminal, then an
  unmodified next gesture. Repeat with Ctrl+Shift, locked modifiers, and selecting
  the modifier in SwiftKey before using Graffitty's arrow.
- Check shifted punctuation, Shift+Enter, Ctrl+Enter and ordinary text after the
  shortcut. Pending composition must finish once before navigation or a shortcut.
  Repeat keyboard shortcuts with Graffitty's accessory bar hidden.
- In a legacy shell on Android or iOS, verify Shift+Enter sends a single
  carriage return. Enable modifyOtherKeys level 2 and check for CSI 27;2;13~.
  Switch to Kitty mode 11 and check for CSI 13;2u. Restore legacy mode and
  verify the carriage return again.
- Cancel a hold, hide/reopen the keyboard, leave Programming Mode, change pane,
  restart the editor connection, and switch keyboards. No repeat or old state
  callback may reach the replacement target. Repeat a connected/disconnected
  cycle with the optional translation/correction input focused inside SwiftKey.
- Verify an ordinary Android text field still receives standard
  key events; the private channel is capability-negotiated, not package-guessed.

Adapter instrumentation covers command ordering, mirrored
state, stale-peer rejection and complete gestures. Actual keyboard touches,
native Shift rendering, terminal bytes and both device geometries require their
own recorded E2E evidence.

## IN-09 — Image paste to local and remote agents

Use a disposable agent pane on a Graffitty server, then repeat on another
computer's server. Paste a screenshot with the desktop Paste shortcut, the
Android/iOS touch Paste action, Android's native selection menu, and an Android
keyboard that supplies an image through `InputConnection.commitContent`.

- On iOS copy an image with a text representation. Paste into a terminal
  and verify one image upload with no duplicate text. Paste into a text field
  and verify the text instead. Repeat with text only. Pair text with an
  unreadable image, then with an image over 32 MiB. Terminal paste must show
  one localized error and send neither the text nor a path.
- Remote images and mobile native image content must exist on the terminal's
  server before one quoted path is pasted. No Enter is synthesized. On a local
  desktop, an image-only clipboard sends Ctrl+V so the program reads its own
  clipboard, matching Herdr. Ordinary local file drops and copied files paste
  their original paths without reading or copying file contents. Remote files
  upload sequentially; successful paths form one paste with a trailing space.
  Failed files do not prevent other files from uploading. Text paste keeps Unicode,
  newlines and bracketed-paste behavior. Typing/Enter immediately after an image
  waits behind its upload.
- In Codex and each supported agent, verify the image becomes an attachment
  and ask the agent to describe a distinctive feature. A path or PTY receipt
  alone does not establish agent image recognition.
- Exercise PNG/JPEG, a clipboard bitmap, a content URI and a file copied on
  macOS. Try a remote image larger than two 1 MiB upload chunks. Check that fast acknowledgments grow the chunk size and a slower link reduces it. Verify exact bytes for
  preserved formats and dimensions/content for normalized bitmaps.
- Disconnect, switch servers, replace/close the pane and revoke URI access
  during transfer. Never paste an incomplete path into another pane or replay
  after reconnect. Oversized (over 32 MiB), unreadable or corrupt images show a
  localized failure. Android temporary URI grants must be released and stale
  editor callbacks ignored. iOS must respect its native paste permission.

Run `uv run tests/gpui/e2e/run.py android-runtime/android-bracketed-paste` for
shared transport and PTY checks, and `tests/android/test_android_ime.py` for native
Android content callbacks. Record physical clipboard, keyboard and agent acceptance separately; simulated
touch, compilation and adapter instrumentation do not establish those passes.

## IN-10 — Prefix split characters follow the keyboard layout

1. Attach a hardware keyboard and choose US, German, and a layout using AltGr
   or Option for punctuation.
2. Press Ctrl+A, release it, and type `|`, `_`, `\`, and `-` using each layout.
3. Verify left, up, right, and down splits respectively, once per input.
4. Type a different character from the US backslash key's position; it must not
   create a left pane merely because Shift was held.

Expected: produced punctuation selects the split direction. Shift, Option, and
AltGr used to produce the character do not change that direction. Explicit
user-defined modifier shortcuts retain priority. Physical-device acceptance is
pending; shared Rust key-event tests are supporting checks.

## IN-11 — iOS and iPadOS composition and hardware keyboards

1. On an iPad, open the on-screen keyboard in a terminal. Type `한글 입력`
   with the Korean keyboard, then a Japanese and a Chinese word, choosing
   candidates from the list.
   On an iPhone, type a line of ASCII in a scratch shell, then hold the
   software Backspace for five seconds. Repeat right after committing a
   Hangul syllable, and with an empty prompt.
2. Attach a hardware keyboard without opening the on-screen keyboard. On the
   US layout type `aB1 z9?!`, then hold a letter to check repeat. Hide the
   software keyboard after showing it and repeat the mixed string. Verify
   every character arrives exactly once per press, including the first letter.
   With Korean 2-Set selected, press the physical keys at `aks` and
   `dlqfur` followed by a space. Check the server receives `만입력 ` once,
   with no standalone jamo. Repeat in the server name field and compare
   with the Settings search field. Repeat with the software keyboard up.
   Type the same Korean text, switch input sources with Ctrl+Space, and press
   arrow keys, Ctrl+C, Cmd shortcuts and Shift/Alt/Ctrl+Return.
   Enable Switch Languages using Caps Lock and verify 한/A in Notes first.
   In the terminal, tap 한/A to alternate between English and Korean, typing
   `abc`, `한글`, then `abc`. Repeat after hiding the software keyboard and
   immediately after changing panes. Compare with the Globe key. Each tap
   must switch once without sending a key or extra text to the shell.
3. Disconnect and reconnect the hardware keyboard, background and resume the
   app, and switch panes between words. Leave a static terminal idle after
   dismissing a native sheet, then type Hangul without tapping the pane.
   Keep a native field focused for two seconds and check it retains input.

Expected: the terminal receives each syllable once. The open syllable and
marked text show as preedit only, and nothing is sent before a candidate is
chosen. A hardware keyboard composes Hangul without the on-screen keyboard and
takes focus back within half a second after it is lost. Ctrl+Space stays with
iPadOS. Arrow keys stay with the candidate list while text is marked, and
otherwise reach the terminal in order with the text typed before them.
Autocapitalization, autocorrection and smart punctuation never change terminal
input. Switching panes sends the previous pane's open syllable to that pane.
A held software Backspace keeps deleting until release, also after the
keyboard speeds up, and never sends text. Record the terminal bytes.

Software keyboards were checked in the iPad simulator; physical-device and
hardware-keyboard acceptance is pending. See
[Korean input](../../docs/developers/internals/korean-input.md#platform-code).

On a short landscape screen, open the terminal keyboard with a bottom panel docked.
Verify the full cursor cell fits above the accessory row, side docks retain their
width, and closing the keyboard restores the top and bottom docks. With the
terminal keyboard open, show About and verify its selectable report dismisses
the keyboard and its OK button remains reachable.

## IN-12 — Mouse and trackpad on a phone or tablet

With a USB or Bluetooth mouse on Android or iPad:

- Moving without a button hovers. It never presses, scrolls or drags.
- Left, middle and right clicks reach the app and terminal programs once each.
- One wheel step scrolls one way only. A trackpad scrolls with two fingers.
- A left drag selects text or moves panes and tabs, as on a computer. It
  does not scroll like a finger.
- Touch keeps working while the mouse is connected.

## IN-13 — Screen readers on Android

With TalkBack or UI Automator:

- Every button, field and tab on screen has a name, and its box is where it
  is drawn.
- Activating a named control does what a tap does.
- Names still arrive after the app goes to the background and returns.

## Desktop composition and modal shortcuts

1. Compose Korean in terminal search and the command palette. Commit once,
   cancel once and check that no intermediate syllables reach the shell.
   On macOS repeat with Option configured as Alt and send an Alt chord.
2. Use a custom leader, a multi-key binding and separate bindings in Copy,
   Search and Quick Select. While each modal tool is active, press direct
   terminal shortcuts (`Paste`, a custom `SendText`, `Shift+PageUp`/`PageDown`/
   `Home`/`End`, `Shift+Up`/`Down`, and `Ctrl+Shift+O`) and confirm nothing
   leaks to the live PTY and the frozen mode does not exit unexpectedly. Verify
   cancellation and return to normal typing.
3. Select a match spanning spaces. Check every label cell and the continuous
   underline of an explicit hyperlink whose label contains spaces.
4. Set `hyperlink_handler` and click a web link in a local and a remote session.
   The program runs on the client with the exact address. In the remote session,
   a link with another scheme opens nothing.

## Interrupted edits and keyboard focus

1. On Android, send `setComposingText("안녕하", 1)` and immediately
   `commitText("안녀", 1)` through the native IME harness. Expect exactly
   `안녀` and no preview. Repeat a Latin suggestion and verify that it
   produces no remote Backspace.
2. On iPad, move between a native form and the terminal with a physical
   keyboard. Hold and release Backspace, then type an ordinary key. Check
   for balanced key events and no delivery to the inactive view. Dismiss
   the keyboard mid-syllable and check that a completed syllable survives once.
3. On Mac, enter a key table and use a leader sequence that overlaps an
   application shortcut. Switch windows before releasing the last key.
   Return and type in the same pane. Verify that no stale modifier, prefix
   or repeat remains. Check Copy and Search with custom shortcuts.
