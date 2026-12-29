# Keep the world and transition choice when switching servers.

1. Start in Flat 2D, connect to Bravo and choose Flat 3D.
2. Select the local session. Check that a flight starts and lands on the original shell in Flat 3D.
3. Start back to Bravo and immediately select the local session again. Check it lands in Flat 3D.
4. Choose Flat 2D and disable session transitions. Return to Bravo and check that its shell appears in Flat 2D without a flight.
5. Connect a second window to Charlie in Flat 2D. Choose Flat 3D and switch to Bravo in the first window. Verify the second window still shows Charlie’s original shell in Flat 2D.

Launch the first window with `--no-tabfx --render-scale=0.75 --motion-render-scale=0.5 --no-focus-skip`.
Check all four options at Home, on Bravo, and back at Home. Open the second
window without flags. Its defaults must survive connecting to Charlie and
switching the first window back to Bravo.
