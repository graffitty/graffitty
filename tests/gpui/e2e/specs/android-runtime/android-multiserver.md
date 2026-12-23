# Android multi-server

Run `mise run gpui:e2e android-runtime/android-multiserver`.
[The case](../../cases/android-runtime/android-multiserver.py) says at its top what it does not cover.

Three isolated standalone servers provide three concurrent connections, one per server
address. Named sessions on a server are selected through the Sessions panel; duplicate
connections to that address are not separate servers. Verify three-finger left/right
remote switching, short-swipe cancellation and end-of-list resistance (GE-07), then
namespaced pane IDs, independent input and resizing, tab create/close, graph RPC
authority, image restoration, selectable Unicode history, server Chromium frames and
JavaScript state across detach/reattach. Repeat swipes with a sidebar docked: it moves
with the desktop, while floating controls stay stationary. Cancel and settle must reset
both workspace and sidebar. Every shell must
survive, and an unexpected message fails the case.

Reconnect the same transport after dropping its socket and clearing its client image cache. Authentication must select the previously displayed session again, restoring its live shell, images and subsequent updates. A retained local session name alone does not establish attachment on the new socket.
