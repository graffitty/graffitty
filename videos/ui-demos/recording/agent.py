"""A stand-in for a coding agent's screen: a finished task and a prompt to type in."""
import os
import signal
import sys
import termios
import tty

AGENTS = {
    "1": ("Claude", None, "Ready."),
    "2": ("Test runner", "Check the touch tests", "Gesture tests passed. Scroll and pinch are covered."),
    "3": ("Layout reviewer", "Inspect the pane layout", "The four panes have consistent spacing."),
    "4": ("Android reviewer", "Review keyboard insets", "The prompt stays visible above the keyboard."),
}
name, task, answer = AGENTS[os.environ["GRAFFITTY_PANE"].lstrip("t")]
typed = ""


def draw():
    columns = os.get_terminal_size().columns
    rule = "\033[38;5;240m" + "─" * (columns - 1) + "\033[0m"
    lines = [f"\033[38;5;209m✻\033[0m \033[1m{name}\033[0m", ""]
    if task:
        lines += [f"\033[38;5;245m> {task}\033[0m", ""]
    lines += [f"\033[38;5;114m●\033[0m {answer}", "", rule, f"❯ {typed}\0337", rule]
    sys.stdout.write("\033[?25h\033[2J\033[H" + "\r\n".join(lines) + "\0338")
    sys.stdout.flush()


sys.stdout.write(f"\033]2;{name}\007")
tty.setraw(0, termios.TCSANOW)
signal.signal(signal.SIGWINCH, lambda *_: draw())
draw()
while (key := os.read(0, 1)) not in (b"", b"\x03"):
    typed += key.decode(errors="ignore")
    draw()
