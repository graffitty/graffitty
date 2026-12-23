# Android graph editing

Run `mise run gpui:e2e android-runtime/android-graph-editing`.

Register two live node manifests through the CLI, connect their ports, compare the server graph, then disconnect without deleting nodes.

Register two fixture nodes, aim at the output socket, and double-tap-drag the centered cursor to the input. Require an authoritative server edge and unchanged terminal dimensions. RPC disconnect verifies subsequent synchronization; connection itself must use touch UI.

A fresh standalone server owns
every terminal, chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
