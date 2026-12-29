Use the private server, real shells, private Chromium surface and loopback remote host.
Do not send desktop input to personal windows.

Graffitty detaches an extra window immediately. Closing the last window asks first. Local
windows offer **Cancel**, **Kill Server** (`서버 강제 종료`) and **Detach** in that order,
with Detach focused. Enter detaches and Escape cancels. Both preserve exact shell/job
birth identities. Inspect the actual dialog capture for readable warning text and
separate buttons. Detach closes only the window and keeps every session and shell alive;
detaching the final window quits the app while the server keeps running. Kill Server
ends attached and detached sessions on that local server, which then exits. Remote
windows offer only Detach and Cancel and must not offer server shutdown; the server must
reject `close_server` from WebSocket clients, even authenticated loopback clients.
`test_live_sessions.py` exercises that rejection, local cleanup, and survival of a
separate remote server using disposable real servers.

On macOS, request Close Window again while the last window is asking.
AppKit must present one sheet with **Detach** and **Cancel**. Repeat during a
system Quit request and expect **Detach and Quit** and **Cancel**. Cancel each
sheet. Verify the question clears, the same shells survive, and a later Quit
request still works. Repeating Cmd+Q alone keeps the original question.
Confirm each native action in a fresh test app. Verify the app exits while its
server and original shell continue running.
