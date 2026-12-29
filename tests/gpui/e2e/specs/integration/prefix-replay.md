# Replaying the prefix

1. Ask the terminal to report kitty key events and capture the armed prefix.
2. Enter Ctrl+A then A, and Ctrl+A twice. Each replay sends exactly one
   modified press and release, including after the physical key is lifted.
3. Disable event reporting. The next replay sends one control byte.
