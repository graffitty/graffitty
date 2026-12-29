# Keep the Sessions list in place across servers

1. Create a long local list and scroll to a middle row. Connect to Bravo while holding its first workspace update after authentication.
2. Choose Flat 3D on Bravo. Verify that no tab has painted and the same local row stays in place. Select that row and check its position and world again.
3. Let Bravo finish connecting in the background. Fold the sidebar, select Bravo and verify a transition starts and lands in Flat 3D.
4. Widen the panel, scroll to the bottom, collapse Bravo and select the last local session. Bravo must remain collapsed at the same height.
5. Expand Bravo, scroll to its session and open its menu. Dismiss it, rename the remote session and cancel Kill. Check that the local window stays in front and the local session with the same ID keeps its name. Switch back to Bravo. Check its header stays in place. Ask to end a disposable local session. Rename it on its server while the confirmation is open. Verify the updated name in `updated-peer`, then confirm while Bravo stays in front.
