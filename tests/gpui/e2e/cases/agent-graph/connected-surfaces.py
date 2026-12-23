"""Real Neovim processes make the filetree and its editor. The two Chromium panes
need the Chromium host app, which a clean checkout lacks: without one the case
fails there, and checks the rest of the group."""
from _graph import Carry, Graph
from harness import address, number

SETUP = {"server_config": '[filetree]\ncommand = ["nvim"]\n[filetree.environment]\nNVIM_APPNAME = "nvim-e2e-filetree"\n'}


def play(t):
    t.say("Setup: an owner with a filetree, its Neovim editor, browsers and a linked agent")
    # Each Neovim also writes down its environment, whose token makes its requests.
    init = f"""vim.opt.swapfile = false
local lines = {{}}
for key, value in pairs(vim.fn.environ()) do
  if key:find('^GRAFFITTY_') then table.insert(lines, key .. '=' .. value) end
end
vim.fn.writefile(lines, '{t.home}/env-' .. vim.env.GRAFFITTY_PANE:sub(2))
vim.api.nvim_create_autocmd('VimEnter', {{ callback = function() if vim.fn.argc() == 0 then vim.cmd('Explore') end end }})
"""
    for name in ("nvim-e2e-filetree", "nvim"):  # The editor uses the ordinary configuration.
        (t.home / "config" / name).mkdir()
        (t.home / "config" / name / "init.lua").write_text(init)
    file, html = t.home / "connected-surfaces.txt", t.home / "connected-surfaces.html"
    file.write_text("Connected editor keeps this buffer and process.\n")
    html.write_text("<!doctype html><title>Connected preview</title><p>Live preview</p>")
    graph, source, owner = Graph(t), t.state()["tab"], t.state()["pane"]
    opened = lambda reply: number(reply["pane"])
    peer = t.split(owner)
    unrelated = t.split(owner, "split_down")
    graph.node(owner)
    graph.node(peer)
    graph.node(unrelated)
    tree = opened(graph.ask(owner, "filetree.toggle"))
    t.settle()
    editor = opened(graph.ask(tree, "filetree.open_file", {"path": str(file)}))
    t.wait(lambda: str(editor) in t.state()["panes"] and "Connected editor" in t.text(editor), "The filetree opens the file in Neovim")
    t.settle()
    graph.node(editor)
    group = [owner, tree, editor, peer]

    replies = [graph.rpc(tree, "filetree.open_file", {"path": str(html)}), graph.rpc(owner, "chromium.create", {"url": "about:blank"})]
    failed = [reply["error"]["message"] for reply in replies if "error" in reply]
    t.check(not failed, "The filetree and the owner each open a real Chromium pane" + (f" (blocked: {failed[0]})" if failed else ""))
    browsers = [number(reply["result"]["pane"]) for reply in replies if "result" in reply]
    group += browsers
    pages = {pane: page(t, graph, owner, pane) for pane in browsers}

    t.need("result" in graph.connect(peer, editor, muted=True), "The agent's paused connection reaches the editor")
    t.click(t.find(f"pane-header-{owner}").at(.3))  # In a browser pane ⌘T opens a page.
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2 and t.state()["tab"] != source, "The second tab opens")
    t.settle()
    destination, resident = t.state()["tab"], t.state()["pane"]
    t.set_physics(False)
    t.set_tiling(False)
    t.action("Overview")
    t.select_tab(t.order().index(source))
    t.settle()
    t.set_physics(False)
    t.set_tiling(False)

    def spread():
        """Side by side: a dropped pane may grow to fill the Main View and hide others."""
        for i, pane in enumerate(group):
            t.place(pane, 30 + i % 3 * 410, 80 + i // 3 * 310, 340 + i * 5, 230 + i * 4)
        t.settle()

    spread()
    t.place(unrelated, 760, 470, 300, 200)
    terminals = [owner, tree, editor, peer, unrelated, resident]
    processes, edges = [t.pid(pane) for pane in terminals], graph.edges(owner)
    owners = lambda: [[t.state()["metadata"][str(pane)].get(kind) for kind in ("owner", "filetree_owner", "spawned_by")] for pane in group]
    links = owners()
    tab_of = lambda pane: next((tab for tab in t.order() if pane in t.tab_panes(tab)), None)

    def intact(label):
        t.check(graph.edges(owner) == edges and owners() == links, f"{label}: every connection and owner is unchanged")
        t.check(len({tab_of(pane) for pane in group}) == 1, f"{label}: both ends of every connection share a tab")
        t.check([t.pid(pane) for pane in terminals] == processes, f"{label}: every shell and Neovim keeps running")
        t.check("Connected editor" in t.text(editor), f"{label}: the editor keeps its text")
        t.check((now := {pane: page(t, graph, owner, pane) for pane in browsers}) == pages, f"{label}: every page and Chromium process survives" + ("" if now == pages else f" ({now}, before {pages})")) if browsers else None
        t.check((tab_of(unrelated), tab_of(resident)) == (source, destination), f"{label}: unrelated panes stay behind")

    def carry(pane, tab, label, cancel=False):
        t.say(label)
        t.set_tiling(False)
        spread()
        t.action("Overview")
        t.settle()
        held = Carry(t, pane, group)
        origin = t.state()["tab"]
        held.into(tab, .52, .42)
        held.check(label, wires=((peer, "out", True),))
        t.check(f"t{unrelated}" not in t.state()["rects"] or tab == source, f"{label}: the unrelated pane is not carried")
        t.shot(label.lower().replace(" ", "-"))
        if cancel:
            t.keys("escape")
        t.release()
        wanted = origin if cancel else tab
        t.wait(lambda: all(tab_of(p) == wanted for p in group), f"{label}: the whole group {'stays' if cancel else 'moves'} together")
        t.settle()
        if t.state()["tab"] != wanted:
            t.select_tab(t.order().index(wanted))
            t.settle()
        if cancel:
            off = max(abs(a - b) for p in group for a, b in zip(t.rect(p), held.before[p]))
            t.check(off < .1, f"{label}: every pane is where it was (off by {off:.1f})")
        else:
            # A dropped pane may fill an empty Main View (workspaces.md); the outlines show it,
            # except where a resource label covers part of one.
            shares = {p: held.outlined(t.rect(p)) for p in group}
            t.check(min(shares.values()) > .6, f"{label}: every pane lands where the preview outlined it ({', '.join(f'{address(p)} {n:.0%}' for p, n in shares.items())})")
        intact(label)

    intact("Before the first move")
    moves = [(tree, "Move from the filetree"), (editor, "Move from the opened Neovim"), (owner, "Move from the owner")]
    if browsers:
        moves = [(browsers[1], "Move from the Chromium"), moves[0], moves[1], (browsers[0], "Move from the preview Chromium"), moves[2]]
    for i, (pane, label) in enumerate(moves):
        carry(pane, source if i % 2 else destination, label)
    carry(peer, source, "Cancel a group move", cancel=True)

    t.say("After the moves, the filetree still uses its own editor")
    again = graph.ask(tree, "filetree.open_file", {"path": str(file)})
    t.check(opened(again) == editor and again["created"] is False, "Opening a file reuses the live editor")
    if browsers:
        t.check(opened(graph.ask(tree, "filetree.open_file", {"path": str(html)})) == browsers[0], "Opening a page reuses its Chromium")
        pages = {pane: page(t, graph, owner, pane) for pane in browsers}  # It opened there as one more page.
    t.check("one tab" in str(graph.connect(peer, unrelated).get("error")), "A connection to the unrelated pane's tab is refused")
    intact("At the end")


def page(t, graph, owner, pane):
    """A Chromium pane's process and page addresses."""
    command = graph.ask(owner, "chromium.command", {"chromium": address(pane), "action": "chrome-state", "args": {}})
    reply = {}

    def ready():
        reply.update(graph.ask(owner, "chromium.result", {"chromium": address(pane), "ticket": command["ticket"]}) or {})
        return "result" in reply
    t.wait(ready, f"{address(pane)} answers", 15, quiet=True)
    return reply["result"].get("pid"), [tab.get("url") for tab in reply["result"].get("tabs", [])]
