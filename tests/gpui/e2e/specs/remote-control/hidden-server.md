# A server behind another is still in use

Connect to a second server in the same window. The first one is now hidden.

- Its focused program gets `ESC [ O` if it asked for focus events.
- An agent that finishes there stays unread until you go back.

Go back. The second server is now hidden.

- `gft pane list -t <alias>/` and `gft terminal send-text` still reach it.
- **Checkpoints…** lists it, and its own server saves the checkpoint.
