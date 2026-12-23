# Korean input

Committed Korean text always reaches the terminal before the key that ended it.

## Rules

1. Let the system input method process composition and commit text.
2. Forward a command key (Enter, arrows) after the commit, and only when the input
   method left it unconsumed.
3. Keep candidate-confirmation Enter with the input method. Replaying every key that
   ends composition would submit Japanese input unexpectedly.

## Shell suggestions

Committed Unicode ends an output batch in `crates/client-core/src/input_delivery.rs`.
Later keys wait for terminal feedback or at most 150 ms. This gives zsh
autosuggestions a chance to refresh. The feedback is not a formal shell acknowledgement.

Check it against a real zsh:

```sh
python3 tests/server/zsh_ime_commit_smoke.py --autosuggestions /path/to/zsh-autosuggestions.zsh
```

Adding `--batch` reproduces the original fault, so that run is expected to fail.

## Platform code

| Platform | Where composition is handled |
| --- | --- |
| macOS | `fork/gpui-macos` |
| Windows | `fork/gpui-windows` |
| Linux | `fork/gpui-linux`: XIM on X11, text input on Wayland |
| iOS and iPadOS | `fork/gpui-mobile/src/ios/text_input.rs` ([behavior](../build-and-run/gpui-mobile.md)) |
| Android | `frontends/gpui/android/src/com/graffitty/input/TerminalIme.java` |

Simulated callbacks and Unicode injection do not establish live Korean IME
acceptance. Use the scenarios in `tests/e2e/input.md` with a real input method.
