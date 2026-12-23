"""A terminal in copy mode keeps its picture while the server goes on, and a tab
in the background keeps its text."""
from _touch import calm, new_tab, python, released, straight, tap_tab

WRITER = """import time
print('REMOTE_' + 'BEFORE', flush=True); time.sleep(8)
print('REMOTE_' + 'DURING', flush=True); time.sleep(1)
print('REMOTE_' + 'AFTER', flush=True)
open(__file__ + '.done', 'w').close()
"""


def play(t):
    pane, tab = t.state()["pane"], t.state()["tab"]
    look = lambda: t.text(pane)
    python(t, WRITER, "REMOTE_BEFORE")
    t.say("Copy mode holds the picture")
    t.action("CopyMode")
    done = t.home / f"fixture-{len(WRITER)}.py.done"
    t.wait(done.is_file, "The program writes on, on the server", 20)
    t.check("REMOTE_BEFORE" in look() and "REMOTE_DURING" not in look(), "The phone still shows the text from before")
    t.shot("held")
    t.keys("escape")
    t.wait(lambda: "REMOTE_DURING" in look() and "REMOTE_AFTER" in look(), "Leaving copy mode shows all that was written")
    t.shot("released")

    t.say("Another tab, and back")
    peer = new_tab(t)
    straight(t, "printf 'REMOTE_%s\\n' PEER")
    t.wait(lambda: "REMOTE_PEER" in t.text(), "The second tab takes typing")
    t.check(peer != tab, "It is a tab of its own")
    tap_tab(t, tab)
    calm(t)
    t.check("REMOTE_AFTER" in look(), "The first tab kept its text")
    drawn = lambda: sum(min(c) > 150 for c in t.pixels(t.capture(), t.find(f"terminal-surface-{pane}").visible).get_flattened_data())
    t.soon(lambda: drawn() > 200, "It is drawn, with no new output")
    t.action("Overview")
    t.settle(30)
    t.check("REMOTE_AFTER" in look() and drawn() > 40, "Overview draws it too")
    t.shot("overview")
    released(t, pane)
