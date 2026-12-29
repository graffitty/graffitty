# Cursor on returning to a tab

1. Start a program that enables focus reporting and hides its steady cursor on focus loss. It shows the cursor again in a synchronized update on focus gain.
2. Request a blinking block before launching the Codex and Claude mocks in separate tabs.
3. Wait for a blink to hide the cursor, then click the other tab. Check the painted cursor appears without typing in both prompts.
4. Return to the first program three times. Check each trip delivers exactly one focus loss and one focus gain and the cursor returns without typing.
5. Ask the program to hide and then show its cursor. Both requests still work.
