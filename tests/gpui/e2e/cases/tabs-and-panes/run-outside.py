"""A pane started outside Main View leaves the terminals inside alone."""
import json
import time

# Every size the first terminal is given, however short.
WATCH = """trap 'stty size >> "$HOME/sizes"' WINCH
touch "$HOME/watching"
while :; do sleep .05; done
"""
SCRIPT = """
if test -f "$HOME/watching"; then stty size > "$HOME/second"; fi
exec /bin/sh
"""
SETUP = {"shell": None, "server_config": f"""[terminal]
shell_integration = false
shell = {json.dumps(["/bin/sh", "-c", SCRIPT])}
"""}


def play(t):
    home, first = t.home / "home", t.state()["pane"]
    t.gft("identify")  # Reads the shell's environment before the program takes it over.
    (home / "watch").write_text(WATCH)
    t.type("sh $HOME/watch", enter=True)
    t.wait(lambda: (home / "watching").exists(), "The first program watches its size", quiet=True)
    t.settle()
    time.sleep(.5)
    sizes = home / "sizes"
    sizes.unlink(missing_ok=True)
    rect, area = t.rect(first), t.state()["area"]
    left = area[0] + area[2] + 200
    made = json.loads(t.gft("pane", "run", f"--at={left:.0f},100", "--size=640x400"))["result"]["pane"]
    t.wait(lambda: made in t.state()["rects"], "The pane opens outside Main View", quiet=True)
    t.wait(lambda: (home / "second").exists() and (home / "second").read_text().strip(), "Its program starts", quiet=True)
    t.settle()
    time.sleep(.5)
    t.check(t.rect(first) == rect, "The first terminal keeps its place")
    t.check(not sizes.exists(), f"It is never resized ({sizes.read_text().split() if sizes.exists() else 'no change'})")
    grid = t.state()["metadata"][made[1:]]
    start = (home / "second").read_text().split()
    t.check(start == [str(grid["rows"]), str(grid["columns"])], f"The new program starts at its final size ({start})")
