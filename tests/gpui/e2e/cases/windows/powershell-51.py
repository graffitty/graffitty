"""Windows PowerShell 5.1 in a pane: version, Unicode, the file tree, editing, copying,
interrupts, hooks and a start without shell integration. The PC owner's
PowerShell profile is left out.
Not covered: a physical keyboard and Korean input method, and a display that
really scales by 150 %."""
from _powershell import play as check, setup

SETUP = setup("powershell.exe")
TIMEOUT = 400


def play(t):
    check(t, "powershell.exe")
