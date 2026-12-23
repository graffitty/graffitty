# Clipboard requests and links

The app under test has a private clipboard, never the person's. The program's replies must
keep the original BEL or ST ending and leave out denied, reused and stale requests. Closing
the asking pane must end its request while the other shell stays alive. Clicks go to the
app, and opening links outside it is off. The case runs on macOS; Windows is not covered.

## Inspect clipboard consent

Look at the question in the video. It must identify the requesting terminal and present readable Deny and Allow once buttons. It must dim the underlying workspace without obscuring its own controls. Clipboard contents must not appear in the prompt.

Require the exact raw PTY replies for accepted requests, including Unicode base64 payload and original BEL/ST terminator. Denied requests must not receive clipboard contents. Switching off terminal clipboard writes must preserve the prior private clipboard value. State-only consent flags are insufficient proof.

## Reject stale consent and activate links

Reject reused request IDs, a request whose terminal's VT has been replaced, and a request from a closed pane. A subsequent request must require its own fresh decision. These operations must preserve unrelated shells and must not access a native credential or clipboard store.

Look at `links`, then require projected Ctrl/Cmd clicks to select the exact OSC 8 target and the visible plain URL, including when the displayed link text differs from its URI. Headless activation must record the target without opening a chromium or external application. Unsupported URI schemes and disabled-link policy must not launch anything.
