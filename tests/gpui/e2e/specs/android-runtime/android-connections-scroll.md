# Android connections scroll

Run `mise run gpui:e2e android-runtime/android-connections-scroll`.
[The case](../../cases/android-runtime/android-connections-scroll.py) says at its top what it does not cover.

Connect eight workspaces, open Connections by touch, scroll its constrained list, detach the bottom row and preserve the original connection.

A fresh standalone server owns every
terminal, chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
