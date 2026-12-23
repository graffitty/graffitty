# Shared agent read receipts

Run `mise run gpui:e2e android-runtime/android-agent-receipts`.
[The case](../../cases/android-runtime/android-agent-receipts.py) says at its top what it does not cover.

The case uses the separately labelled **Graffitty E2E** app and a private server.
It does not change the installed Graffitty app or connect to user sessions.

1. Register a live fixture Pi process through `gft rpc agent.event`, then focus a
   different terminal on Android. Open the Agents panel.
2. Attach an independent desktop Graffitty process. Complete the agent's turn and verify
   both clients show the same unread event and completed row. Check the tab marker in
   the host displaying the agent’s server session on each client.
3. Tap the rendered Android agent row with a finger. Verify the pane
   opens, the server confirms that exact event as seen, and both clients clear
   their completed row and tab marker.
4. Look away on Android and complete another turn. Verify a new unread event on
   both clients. View the agent on the desktop; Android must clear its markers
   while preserving focus on the other terminal.
5. Attach a fresh desktop process; it must immediately see the server's read
   state without recreating an unread marker.

The computer is this Mac's app without a window; the phone is the real app and a tap that
goes through Android. This does not cover a person's hand, rotation, or a receipt that is
late or lost with the connection, which unit tests cover.
