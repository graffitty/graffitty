# Android client without an emulator

Launch a real Graffitty remote client with `--touch-controls`. It uses the same Android
touch controller as the Android app, while networking, terminal rendering, node connections and
resource samples work as in any remote client.

Verify the Android profile mounts the center pointer, while the ordinary desktop
client does not. Check resource samples and live node status reach the client,
server terminal sizes remain authoritative, and client focus does not affect
server focus.
