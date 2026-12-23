# Native browser backends on Android

Run `mise run gpui:e2e android-runtime/android-chromium-backend`.
[The case](../../cases/android-runtime/android-chromium-backend.py) says at its top what it does not cover.

This covers the app's remote view: native title and URL updates, actual page
pixels, tab creation, selection, ordering, popup adoption, and closing the original tab
before creating another. The native-window button must stay hidden and its action
unavailable on Android.

Any picture transport is accepted here. The navigation, scroll and hardware cases
separately require video when the phone can decode it.
