Use the private server, real shells, private Chromium surface and loopback remote host.
Do not send desktop input to personal windows.

In Graffitty, × never ends a session, not even one idle pane: it always asks. Local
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
