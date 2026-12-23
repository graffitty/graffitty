"""Drop a pane outside Main View so that it covers the corner of a tile: the tile
stays, and the pane moves off it.

GPUI only: it has no shared scenario."""
from _stash import Stash

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    s = Stash(t)
    first = t.state()["pane"]
    second = t.split(first)
    loose = t.split(second)
    s.settle()
    s.overview()
    ax, ay, aw, ah = t.state()["area"]

    t.say("Take one pane out of Main View")
    s.drop(loose, ax + aw + 120, ay)
    t.need(s.stashed(loose), "It floats beside Main View")
    tiles = {p: t.rect(p) for p in (first, second)}
    size = t.rect(loose)[2:]

    def covers(tile):
        a, b = t.rect(loose), t.rect(tile)
        return min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]) > .5 and min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]) > .5

    def clear(where):
        t.soon(lambda: not covers(first) and not covers(second), f"It moves off the tiles ({where})", 6)
        s.settle()
        t.check({p: t.rect(p) for p in tiles} == tiles, "The tiles stay where they are")
        t.check(s.stashed(loose) and t.rect(loose)[2:] == size, "It still floats, with its size")
        t.shot(where.replace(" ", "-"))

    t.say("Drop it over the lower left corner of a tile")
    s.drop(loose, ax - size[0] * .6, ay + ah * .7)
    t.check(t.tab_layout()["physics_anchor"] == f"t{loose}", "It is the pane placed last")
    clear("lower left")

    t.say("Drop it over the right edge of the other tile")  # The pointer, on its title, stays outside Main View.
    s.drop(loose, ax + aw - size[0] * .1, ay + ah * .1)
    clear("right edge")

    t.say("With Floating Pane Physics off it may stay on top")
    t.set_physics(False)
    s.drop(loose, ax + aw - size[0] * .1, ay + ah * .1)
    t.check(covers(second), "It stays where it was dropped")
    t.set_physics(True)
    clear("physics on again")
