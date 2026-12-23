# android-lifecycle

Run `mise run gpui:e2e android-runtime/android-lifecycle`.
[The case](../../cases/android-runtime/android-lifecycle.py) says at its top what it does not cover.

Runtime: Android emulator or device.

Connect the app to a private server. Start delayed terminal output and a held double-tap selection drag, press Android Home, wait while backgrounded, and reopen the activity. Nothing may stay held, and output printed meanwhile must be there. Sign in only on the first launch; later launches must use what the app saved. Force-stop/relaunch, then install an APK update without clearing data and relaunch. Both must restore the saved connection and server terminal text, with no held touches/buttons or duplicate panes. Every shell must stay the same throughout.

This tests actual Android backgrounding and process restart, not low-memory eviction. Turning the phone is in android-touch-ui; split screen and lock/unlock are in android-system-ui.

Before backgrounding, select a tab other than the first, focus a secondary pane,
and pan/zoom away from Main View. After returning through the server chooser,
disconnecting/reconnecting, and force-stop/relaunch after Home, verify that the
same tab, pane, and browsing view return. Repeat with Main View selected and
verify it remains fitted. Closing the remembered tab or pane from the desktop
while Android is away must fall back to an available target.

Also background the app while its network/VPN route is interrupted, restore the
route, and return. Keep a desktop client attached to confirm the server and PTY
remain healthy. Android must detect a silently lost connection, show its offline
status, and retry automatically. Once connected, reopen the workspace/keyboard
and verify new typing updates the terminal exactly once without manually
disconnecting. Input attempted during the outage must not be replayed. A healthy
connection must survive returning with an unread heartbeat response.

On Flat 2D startup, restore the remembered pane before activating a terminal; selecting the first pane in tree order would overwrite the saved focus before the workspace opens. Cover a remembered pane with stable ID t1 appearing second in tree order.

Use a short output marker that fits narrow phone terminal columns, constructed from separate printf arguments so echoed command text cannot satisfy the background-output assertion.

Save two servers before relaunch. Verify both connect, including when one needs
a corrected password, and verify the remembered workspace returns when ready.
Press Back to return to Servers and wait through subsequent updates from both
servers. The list stays open. Disconnect and reconnect one server. Once all
saved servers are connected again, the workspace opens automatically.
