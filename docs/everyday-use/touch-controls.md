# Touch controls

Use the key strip above the soft keyboard and the floating keyboard, text-size and microphone buttons.

The **⋯** menu starts at the top left, below the tabs. Hold and drag it to
move it. Graffitty remembers your position.

## Terminal links

Hold a web link and lift your finger. Choose **Open in Browser** to use your
device’s browser, **Show in Graffitty Chromium** to open a browser pane on the
connected computer, or **Copy Link Address** to copy the URL.

## Keys and gestures

- **Ctrl / Alt / Shift:** tap to cycle off → next key → locked. A press inside terminal or browser content takes the modifier for the entire drag. Tapping a floating control preserves it. Hiding the strip clears it for future presses.
- At the right end of the strip, **Del** deletes after the cursor and **⌫** deletes before it. Both deletion keys and the arrows wait 100 ms for a swipe and start repeating 250 ms after contact. A quicker tap acts on release. Once repeating starts, the strip stays still until you lift. Slide off the key to stop repeating. Start a swipe in the divider gap to scroll without deleting.
- **Arrows** repeat while held. Each key lights up purple when pressed.
- **Slide the strip sideways:** reach more keys or bring them closer to your thumb. Past either end it stretches and springs back.
- **Drag on a terminal:** scroll with one finger. To select with one finger instead, choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Terminal Touch Scrolling → Three Fingers**; three fingers then scroll.
- **Shift, then drag on a terminal:** select text, including in mouse-aware apps.
- **Copy / Paste:** use the terminal clipboard actions.
- **Copy a touch selection:** double-tap a word (or double-tap and drag) and lift. Tap the copy pill beside the end you touched last: below the selection after a drag down, above it after a drag up (the other side when the screen has no room). It hides while you scroll and returns when the text stops. The keyboard stays closed. Drag either purple handle to grow or shrink the selection; hold it at the top or bottom edge to scroll.
- **Dialog text:** hold or double-tap to select, then tap **Copy**.
- **Text boxes and the dictation draft:** hold a word to select it. Drag either handle to change the selection, or tap **Cut**, **Copy**, **Paste** or **Select All**.
- **Mouse or trackpad:** point, scroll and right-click as on a computer.
- **Lists and menus:** drag to scroll; pulling past either end stretches and springs back.
- **Microphone:** see [dictation](dictation.md).

## Choose controls

In `client.toml`:

```toml
[touch]
keys = ["copy", "paste", "escape", "tab", "ctrl", "alt", "shift",
        "left", "down", "up", "right", "home", "end", "page_up", "page_down",
        "delete", "backspace"]
buttons = ["keyboard", "text_size", "microphone"]
scroll_fingers = 1  # or 3; otherwise the last Terminal Touch Scrolling choice
```

- Reorder entries to change their order.
- Remove entries to hide controls.
- Omit a list to keep its defaults.
- Drag floating buttons to position them.

## Custom keys

```toml
[touch]
keys = [
  "escape", "tab", "ctrl", "alt", "shift",
  { label = "⌃A", action = "TogglePrefix" },
  { label = "|", action = "SendText", text = "|" },
]
```

- `action` uses a [key-binding action](../customize/configuration-keyboard.md#change-a-shortcut).
- `SendText` also needs `text`.
- `SetEffectsProfile`, `ToggleEffect`, `OpenPanel` and `Ignore` cannot be touch keys.

## Desktop preview

Launch with `--touch-controls` or set `GRAFFITTY_TOUCH_CONTROLS=1`.



## Read-only text on Android

Hold a word in Messages, Open log, About or the SSH connection log. Drag the
Android handles and use **Copy** in the system toolbar. Swipe before the hold
to scroll. The keyboard stays closed.

## Desktop trackpads

On Windows you can move the workspace while pinching to zoom. A prompt jump
stops the remaining glide. On Wayland a two-axis finger scroll ends when
both axes stop, so a stretched edge can spring back.
