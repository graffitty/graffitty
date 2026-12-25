# Text boxes in dialogs

Run `mise run gpui:e2e configuration/text-boxes`.

Session Defaults and the server form stand for every dialog, Settings, Remote
Access and queue box: they share one implementation.

- A click places the caret, a double click selects a word, a drag selects.
- Alt+arrows jump words (Ctrl on Windows and Linux). Command+Z undoes and
  Command+Shift+Z redoes.
- A right click opens Cut, Copy, Paste, Select All, Clear, Undo and Redo.
  Escape closes that menu and keeps the dialog.
- Each box has its own undo history.
- A long line scrolls to its caret. In a box of several lines, Up, Down, Home
  and End move between lines, and the box follows the caret.
- A hidden password is never copied, and its words are not told apart.
