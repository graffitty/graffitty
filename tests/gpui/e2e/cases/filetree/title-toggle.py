import json
import os
import shutil
from pathlib import Path

from harness import ROOT

SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": '[filetree]\ncommand = ["nvim"]\n[filetree.environment]\nNVIM_APPNAME = "nvim-e2e-filetree"\n'}
INIT = """vim.opt.swapfile = false
vim.opt.rtp:prepend(%s)
require('fyler').setup({kind='replace', follow_current_file=false, use_as_default_explorer=false, integrations={icon=function() return '' end}})
vim.api.nvim_create_autocmd('VimEnter', {once=true, callback=function()
  vim.schedule(function() require('fyler').open({root_path=%s, kind='replace'}) end)
end})
"""


def fyler():
    """The real plugin: from this checkout's bundle, or an installed app's."""
    inside = "filetree/packages/site/pack/core/opt/fyler.nvim"
    places = [os.environ.get("FYLER_TEST_PLUGIN"), ROOT / "dist" / inside,
              Path("/Applications/Graffitty.app/Contents/Resources/graffitty") / inside]
    return next((Path(p) for p in places if p and (Path(p) / "lua/fyler.lua").is_file()), None)


def play(t):
    t.say("Prepare Fyler with a root of its own")
    plugin = fyler()
    t.need(plugin and shutil.which("nvim"), "Neovim and the real Fyler plugin are available (or set FYLER_TEST_PLUGIN)")
    owner = t.state()["pane"]
    pid = t.pid(owner)
    root = t.home / "config/filetree-root % test"
    child = root / "child"
    child.mkdir(parents=True)
    config = t.home / "config/nvim-e2e-filetree"
    config.mkdir(parents=True)
    (config / "init.lua").write_text(INIT % (json.dumps(str(plugin)), json.dumps(str(child))))
    header = lambda pane=owner: dict((name, box) for name, box in t.state()["hits"]["headers"].get(f"pane-header-{pane}", []))
    is_open = lambda: bool(t.state()["metadata"][str(owner)].get("filetree_open"))
    title = lambda pane: t.state()["metadata"][str(pane)]["title"]
    trees = lambda: [p for p in t.tab_panes() if p != owner]

    def show_icons(pane=owner):
        t.move(t.find(f"pane-header-{pane}").at(.4))
        t.wait(lambda: "filetree" in header() or pane != owner, "The title shows its icons", 3, quiet=True)

    def blue():
        """How many pixels of the filetree icon have the colour of an open tree."""
        show_icons()
        at = t.button(f"pane-header-{owner}", "filetree").at()
        picture = t.pixels(t.capture(draw=True), (at[0] - 9, at[1] - 9, 18, 18)).convert("RGB")
        return sum(b > 204 and 115 < g < 204 and r < 128 for r, g, b in picture.getdata())

    def toggle():
        show_icons()
        t.click(t.button(f"pane-header-{owner}", "filetree"))

    t.check(not is_open() and blue() < 12, "The filetree button starts off")
    t.say("Open the tree with the header button")
    toggle()
    t.wait(lambda: len(trees()) == 1, "One tree opens")
    tree = trees()[0]
    t.soon(lambda: title(tree) == str(child), "Its title is Fyler's own root", 15)
    t.settle(30)
    t.check(len(trees()) == 1 and is_open(), "The button is on")
    t.check(blue() >= 12, f"Its icon is blue ({blue()} pixels)")
    t.shot("open")

    t.say("Go to the parent root inside Fyler")
    t.click(t.find(f"terminal-surface-{tree}").at(.5, .7))
    t.wait(lambda: t.state()["pane"] == tree, "The tree has the keyboard", quiet=True)
    t.type("-")
    t.soon(lambda: title(tree) == str(root), "The title follows Fyler", 5)
    t.shot("parent")

    t.say("Click the button again")
    process = t.pid(tree)
    toggle()
    t.wait(lambda: tree not in t.tab_panes(), "The tree closes")

    def gone():
        try:
            os.kill(process, 0)
        except ProcessLookupError:
            return True
    t.soon(gone, "Its process ends")
    t.settle(30)
    t.check(not is_open() and blue() < 12, "The button is off")
    t.check(t.pid(owner) == pid, "The owner keeps its shell")

    t.say("Open it again and close it with its own close icon")
    toggle()
    t.wait(lambda: len(trees()) == 1 and is_open(), "The tree opens")
    t.settle(30)
    tree = trees()[0]
    t.header(tree, "close")
    t.wait(lambda: tree not in t.tab_panes() or t.state()["closing"], "The close icon is taken", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: tree not in t.tab_panes(), "The tree closes")
    t.settle(30)
    t.check(not is_open() and blue() < 12, "The owner's button is off too")
    t.run('[ "$PWD" = "$HOME" ] && echo home-$((40+2))', owner, "home-42")
