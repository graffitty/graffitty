"""Close the filetree while the editor it opened has the keyboard."""
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _graph import Graph  # noqa: E402

from harness import number  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": '[filetree]\ncommand = ["nvim"]\n[filetree.environment]\nNVIM_APPNAME = "nvim-e2e-filetree"\n'}


def play(t):
    # The tree writes down its environment, whose token makes its requests.
    (t.home / "config/nvim-e2e-filetree").mkdir()
    (t.home / "config/nvim-e2e-filetree/init.lua").write_text(f"""vim.opt.swapfile = false
local lines = {{}}
for key, value in pairs(vim.fn.environ()) do
  if key:find('^GRAFFITTY_') then table.insert(lines, key .. '=' .. value) end
end
vim.fn.writefile(lines, '{t.home}/env-' .. vim.env.GRAFFITTY_PANE:sub(2))
""")
    graph, owner = Graph(t), t.state()["pane"]
    pid = t.pid(owner)
    file = t.home / "home/notes.txt"
    file.write_text("FIRST NOTE\n")
    t.run("echo ready", owner, "ready")
    t.action("ToggleFiletree")
    tree = t.wait(lambda: next((int(p) for p, d in t.state()["metadata"].items() if (d.get("filetree") or {}).get("owner") == owner), None),
                  "The filetree opens", 30)
    t.settle()
    t.check(t.rect(tree)[0] < t.rect(owner)[0], "It is left of its terminal")
    t.say("Open a file from it")
    editor = number(graph.ask(tree, "filetree.open_file", {"path": str(file)})["pane"])
    t.wait(lambda: str(editor) in t.state()["panes"] and "FIRST NOTE" in t.text(editor), "Neovim shows the file", 30)
    t.settle()
    t.click(t.find(f"pane-header-{editor}").at(.3))
    t.wait(lambda: t.state()["pane"] == editor, "The editor has the keyboard")
    t.shot("editor")
    t.say("Close the filetree")
    t.action("ToggleFiletree")
    t.wait(lambda: str(tree) not in t.state()["metadata"], "It closes")
    t.settle()
    t.check(t.state()["pane"] == owner, "Its terminal has the keyboard")
    t.check(editor in t.tab_panes() and "FIRST NOTE" in t.text(editor), "The editor stays with its file")
    t.check(not t.state()["metadata"][str(editor)].get("filetree_owner"), "It belongs to no filetree any more")
    t.run("echo still-$((40+2))", owner, "still-42")
    t.check(t.pid(owner) == pid, "The shell is the same")
