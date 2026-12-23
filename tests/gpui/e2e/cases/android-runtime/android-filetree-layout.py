"""The real filetree opens left of its terminal, tiled and floating, and a file opens above it.

The filetree is Neovim with the Fyler plugin, on the Mac. Opening a file is asked
of the server, as the filetree does itself.

Not covered: the file's text on screen. The filetree takes four fifths of a phone's
width, which leaves the file 4 columns, and Neovim draws nothing useful below 12.
Neovim itself is asked which file it shows."""
import json
import runpy
import shutil
import subprocess
import sys
from pathlib import Path

CASES = Path(__file__).parents[1]
sys.path += [str(CASES / "agent-graph"), str(CASES / "filetree")]
from _graph import Graph
from _touch import calm, released, tiling

from harness import number

toggle_case = runpy.run_path(str(CASES / "filetree/title-toggle.py"))
# The filetree writes down its access to the server, as a shell does in `Graph`.
ACCESS = """
local lines = {}
for key, value in pairs(vim.fn.environ()) do
  if key:find('^GRAFFITTY_') then table.insert(lines, key .. '=' .. value) end
end
vim.fn.writefile(lines, %s .. vim.env.GRAFFITTY_PANE:gsub('%%D', ''))
"""
SETUP = {"client": toggle_case["SETUP"]["client"], "server_config": toggle_case["SETUP"]["server_config"]}


def play(t):
    plugin = toggle_case["fyler"]()
    t.need(plugin and shutil.which("nvim"), "Neovim and the real Fyler plugin are available (or set FYLER_TEST_PLUGIN)")
    folder, config = t.home / "files", t.home / "config/nvim-e2e-filetree"
    folder.mkdir()
    config.mkdir(parents=True)
    file = folder / "note.txt"
    file.write_text("OPENED_FROM_THE_FILETREE\n")
    (config / "init.lua").write_text(toggle_case["INIT"] % (json.dumps(str(plugin)), json.dumps(str(folder))) + ACCESS % json.dumps(f"{t.home}/env-"))
    # The file's viewer uses the ordinary configuration.
    (t.home / "config/nvim").mkdir(exist_ok=True)
    (t.home / "config/nvim/init.lua").write_text("vim.opt.swapfile = false\n")
    owner, graph = t.state()["pane"], Graph(t)
    pid = t.pid(owner)
    rect = lambda pane: t.state()["rects"][f"t{pane}"]  # Where the layout puts it.
    right = lambda pane: rect(pane)[0] + rect(pane)[2]
    graph.rpc(owner, "graph.list")  # Learns the shell's access while the shell has the keyboard.

    def toggle():
        before = t.tab_panes()
        t.tap(f"pane-header-{owner}-filetree")
        t.wait(lambda: len(t.tab_panes()) != len(before), "A tap on the filetree button acts", 15, quiet=True)
        t.settle(30)
        return next((p for p in t.tab_panes() if p not in before), None)

    def close(pane):
        """A narrow title may have no room for its button, so ask the server."""
        graph.ask(owner, "filetree.toggle")
        t.wait(lambda: pane not in t.tab_panes(), "The filetree closes")
        t.settle(30)

    t.say("Tiled")
    tiling(t, True)
    tree = toggle()
    t.need(tree, "A tap on the title's button opens the filetree")
    t.wait(lambda: "note.txt" in t.text(tree), "It lists the folder's file", 20)
    t.check(right(tree) <= rect(owner)[0] + 1, "It is left of its terminal, without overlap")
    t.shot("tiled")
    opened = graph.ask(tree, "filetree.open_file", {"path": str(file)})
    viewer = number(opened["pane"])
    first_line = lambda: subprocess.run(["nvim", "--server", opened["address"], "--remote-expr", "getline(1)"], capture_output=True, text=True, timeout=10).stdout
    t.wait(lambda: viewer in t.tab_panes() and t.has(f"terminal-surface-{viewer}"), "A pane for the file opens", 20)
    t.wait(lambda: first_line().strip() == "OPENED_FROM_THE_FILETREE", "Its Neovim shows the file", 20)
    t.settle(30)
    t.check(rect(viewer)[1] + rect(viewer)[3] <= rect(owner)[1] + 1, "It is above the terminal")
    t.check(right(tree) <= rect(owner)[0] + 1, "The filetree stays on the left")
    t.shot("viewer")
    subprocess.run(["nvim", "--server", opened["address"], "--remote-send", ":qa!<CR>"], capture_output=True, timeout=10)
    t.wait(lambda: viewer not in t.tab_panes(), "Its pane closes with Neovim")
    t.settle(30)
    close(tree)

    t.say("Floating")
    tiling(t, False)
    t.set_physics(False)
    calm(t)
    tree = toggle()
    t.need(tree, "A tap opens it again")
    t.wait(lambda: "note.txt" in t.text(tree), "It lists the file", 20, quiet=True)
    t.check(rect(tree)[0] < rect(owner)[0], "It is left of its terminal")
    t.shot("floating")
    close(tree)
    t.check(t.pid(owner) == pid, "The terminal kept its shell")
    released(t, owner)
