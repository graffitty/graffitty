# Answer SSH prompts on the server card

1. Start the local SSH fixture with a long diagnostic log. Check that the first question shows a masked field, an eye and two buttons. Tab to More and press Enter. Escape and Shift-Tab return to the field. Inspect the focus ring and masked draft in `keyboard-answer`.
2. Expand the log. Inspect the inner thumb in `inner-scrollbar`. Hold a text drag above the log and check that the log scrolls while the card stays still. Release and fold the log.
3. Cancel the prompt and reconnect. Type an incorrect answer, reveal it and open More. Dismiss the menu. The draft must return masked.
4. Submit the incorrect answer. Reconnect and supply the fixture answers. Check that the remote terminal opens.
