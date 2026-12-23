# Keystore

Run `mise run gpui:e2e android-runtime/android-keystore`.
[The case](../../cases/android-runtime/android-keystore.py) says at its top what it does not cover.

A remembered password must stay in Android's Keystore, out of the app's readable files.

1. Connect and let the app remember the password. The app's private store gets one
   entry, and no file of the app contains the password as text.
2. Stop the app and start it again. It is a new process and signs in without asking for
   the password.
3. Remove the server from the list. The app asks first, then its entry leaves the store.
4. Start once more. Neither the server nor its password comes back.

The case uses only the test app `com.graffitty.client.e2e`. Never clear the data of an
installed Graffitty for this test.

An emulator covers Android's API. Hardware-backed keys and each maker's Keystore need a
run on that phone. A Mac Keychain test does not replace either.
