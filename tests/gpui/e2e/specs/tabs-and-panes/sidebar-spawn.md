# Start terminals at their final size after a sidebar drag

1. Create a detached session with a configured 392 × 821 workspace. Its startup command should see 35 columns and 32 rows.
2. Connect a second, phone-sized window over the private remote connection. Drag the sidebar from 48 to 300 points and back. Compare the server area with Main View at both stops.
3. Open two tabs. Drag to 240 points, hold server replies during the return to 48 and request another tab before releasing replies. Then split below. Each program records its first PTY size before starting Claude mock. Compare that size with the final grid and check the prompt rule spans every column.
4. Repeat the drag on desktop with the mouse. Open a tab and split right, checking both programs the same way.

The touch window runs offscreen on macOS. This case does not exercise a physical iPhone.
