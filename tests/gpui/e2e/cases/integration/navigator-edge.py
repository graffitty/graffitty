"""A handled navigation key at the edge must not submit shell input."""

SETUP = {"server_config": '''[navigator]
enabled = true
[navigator.bindings]
"ctrl+j" = "down"
"ctrl+h" = "left"
"ctrl+l" = "right"
"ctrl+k" = "up"
'''}


def play(t):
    first = t.state()["pane"]
    t.run("echo ready-$((2+2))", expect="ready-4")
    t.type("echo edge-$((2+2))")
    t.keys("ctrl+j")
    t.type("-tail", enter=True)
    t.wait(lambda: "edge-4-tail" in t.text(first), "Ctrl-J leaves the pending line intact")
    right = t.split(first)
    t.keys("ctrl+h")
    t.wait(lambda: t.state()["pane"] == first, "Ctrl-H reaches the left pane")
    t.keys("ctrl+l")
    t.wait(lambda: t.state()["pane"] == right, "Ctrl-L reaches the right pane")
