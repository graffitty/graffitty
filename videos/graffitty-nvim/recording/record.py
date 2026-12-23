#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow", "websocket-client"]
# ///
"""Record the graffitty.nvim README demo: Neovim sends code and file paths to
real Graffitty panes with the README's mappings.

    python3 tests/gpui/e2e/build.py     # Once, and after changing the app.
    uv run videos/graffitty-nvim/recording/record.py --output NEW_FOLDER

Nothing is shown on screen. Each scene is prepared off camera in a new tab, and
only the demonstration is filmed. Plugins and IPython are downloaded once into
`build/graffitty-nvim-demo/`.
"""
import argparse
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "videos/shared"))
from gpui_take import Take, harness, typing_plans  # noqa: E402

TOOLS = ROOT / "build/graffitty-nvim-demo"
WORKSPACE = Path("/Users/Shared/gft")  # Its paths are on screen, so they name nobody.
APPNAME = "nvim-graffitty-nvim-demo"
PLUGINS = ("graffitty.nvim", "fyler.nvim", "tokyonight.nvim", "nvim-web-devicons")
HIGHLIGHTING = ("https://github.com/zdharma-continuum/fast-syntax-highlighting", "4672ad5dd9ad68a7effc1476d65afb7c584ce2b3")
PYTHON = ("ipython==9.19.1", "numpy==2.5.5")
# The README video is watched small, so its code is large. Typing would
# otherwise bend the sheet and move the camera, and every glyph with them.
CLIENT = """[terminal]
font_size = 18
[effects.camera]
zoom = 1.0
drift_px = 0.0
[effects.sheet]
typing_shape = "flat"
ripple = 0.0
[effects.terminal.typing_pane_zoom]
scale = 1.0
"""
# Seconds to read a result, see a selection before it is sent, and hold a
# title at each scene's start and end.
READ, SELECTED, START, END = 1.8, .5, 1.4, 2.8


def run(*args, **options):
    return subprocess.run([str(arg) for arg in args], check=True, **options)


def verify_typing():
    """Fail before the setup, not in the middle of a take."""
    source = Path(__file__).read_text(encoding="utf-8")
    needed = set(re.findall(r'(?:take\.write|send|click_file)\((?:take, |"[^"]+", )?"([^"]+)"', source))
    if missing := needed - typing_plans().keys():
        raise SystemExit(f"No typing schedule for {sorted(missing)}: update videos/shared/typing/phrases.json and run build.py")


def install_tools(environment):
    """Everything downloaded, before filming. Returns the plugin's commit."""
    TOOLS.mkdir(parents=True, exist_ok=True)
    highlighting = TOOLS / "fast-syntax-highlighting"
    if not highlighting.is_dir():
        with tempfile.TemporaryDirectory(dir=TOOLS) as folder:
            run("git", "clone", "--quiet", HIGHLIGHTING[0], f"{folder}/clone")
            run("git", "-C", f"{folder}/clone", "checkout", "--quiet", HIGHLIGHTING[1])
            os.rename(f"{folder}/clone", highlighting)
    if not (TOOLS / "python/bin/ipython").exists():
        run("uv", "venv", "--quiet", "--clear", TOOLS / "python")
        run("uv", "pip", "install", "--quiet", "--python", TOOLS / "python/bin/python", *PYTHON)
    with (TOOLS / "nvim-setup.log").open("w") as log:
        run("nvim", "--headless", "+Lazy! restore", "+Lazy! install", "+qa", env=environment, stdout=log, stderr=log, timeout=300)
    plugins = TOOLS / "data" / APPNAME / "lazy"
    for plugin in PLUGINS:
        if not (plugins / plugin / "lua").is_dir():
            raise SystemExit(f"{plugin} did not install: see {TOOLS / 'nvim-setup.log'}")
    return run("git", "-C", plugins / "graffitty.nvim", "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip()


def prepare(home):
    """A private home with the demo project and a plain zsh. Returns its shell."""
    demo, shell, config = WORKSPACE / "demo", home / "shell", home / "config"
    shutil.copytree(HERE / "fixture", demo)
    shell.mkdir()
    (home / "bin").mkdir()
    (home / "bin/gft").symlink_to(harness.GFT)  # Neovim's sends use the server's build.
    (config / APPNAME).mkdir(parents=True)
    shutil.copyfile(HERE / "init.lua", config / APPNAME / "init.lua")
    shutil.copyfile(ROOT / "apps/server/shell-integration/integration.sh", shell / "integration.sh")
    settings = (ROOT / "videos/main-demo/recording/tiling/zshrc").read_text()
    settings = settings.replace("/opt/fast-syntax-highlighting", str(TOOLS / "fast-syntax-highlighting"))
    # AUTO_CD enters a directory whose path is sent; comments can be typed.
    (shell / ".zshrc").write_text(settings + 'setopt autocd interactivecomments\n'
                                  'vi() { nvim "$@"; }\nvimdiff() { nvim -d "$@"; }\n')
    environment = {
        "HOME": demo, "ZDOTDIR": shell, "NVIM_APPNAME": APPNAME, "IPYTHONDIR": home / "ipython",
        "XDG_CONFIG_HOME": config, "XDG_DATA_HOME": TOOLS / "data", "XDG_STATE_HOME": home / "state", "XDG_CACHE_HOME": TOOLS / "cache",
        "BASH_SILENCE_DEPRECATION_WARNING": "1", "PATH": f"{home / 'bin'}:{TOOLS / 'python/bin'}:{os.environ['PATH']}"}
    environment = {key: str(value) for key, value in environment.items()}
    script = home / "shell.sh"
    # The demo folder is home, so prompts read ~/project.
    script.write_text(f"#!/bin/sh\ncd {shlex.quote(str(demo))}\nexec /usr/bin/env -u VIRTUAL_ENV "
                      + shlex.join(f"{key}={value}" for key, value in environment.items()) + " /bin/zsh -d -i\n")
    script.chmod(0o700)
    return script, environment


# --- panes ------------------------------------------------------------------

def prompt(take, pane):
    try:
        return take.text(pane).rstrip().endswith("$")
    except RuntimeError:  # The new pane has no terminal yet.
        return False


def split(take, pane, side):
    before = set(take.state()["panes"])
    take.header(pane, f"split_{side}")
    take.wait(lambda: len(take.state()["panes"]) > len(before), "A pane opens", quiet=True)
    new = int((set(take.state()["panes"]) - before).pop())
    take.wait(lambda: prompt(take, new), "Its shell is ready", 20, quiet=True)
    take.settle()
    return new


def new_tab(take):
    before = take.order()
    take.action("NewTab")
    take.wait(lambda: len(take.order()) > len(before), "A tab opens", quiet=True)
    pane = take.state()["pane"]
    take.wait(lambda: prompt(take, pane), "Its shell is ready", 20, quiet=True)
    take.settle()
    return pane


def start(take, pane, title, *lines):
    """Name a pane as the README numbers it, then run its program."""
    focus(take, pane)
    take.type(f"gft pane rename {shlex.quote(title)}", enter=True)
    take.wait(lambda: take.state()["metadata"][str(pane)].get("title") == title or title in str(take.state()["metadata"][str(pane)]),
              f"The pane is named {title}")
    for line in lines:
        take.type(line, enter=True)


def focus(take, pane):
    if take.state()["pane"] != pane:
        take.click(take.find(f"pane-header-{pane}").at(.3))
        take.wait(lambda: take.state()["pane"] == pane, f"t{pane} has the keyboard", quiet=True)


def name_tab(take, title):
    take.type(f"gft tab rename {shlex.quote(title)}", enter=True)
    take.wait(lambda: title in take.titles(), f"The tab is named {title}")


def only_tabs(take, keep):
    """Close the earlier scenes' tabs."""
    for tab in [tab for tab in take.order() if tab not in keep]:
        take.move(take.find(f"tab-{tab}").at(.3, .5))  # Its close button shows under the pointer.
        take.wait(lambda: take.has(f"close-tab-{tab}"), "The tab shows its close button", quiet=True)
        take.click(f"close-tab-{tab}")
        take.wait(lambda: tab not in take.order() or take.has("close-dialog"), "The tab closes or asks", quiet=True)
        if tab in take.order():
            take.keys("enter")
        take.wait(lambda: tab not in take.order(), "The previous scene's tab closes", quiet=True)
    take.settle()


def pair(take, left, right):
    """One new tab with two panes: .1 on the left and .2 on the right."""
    first = new_tab(take)
    tab = take.state()["tab"]
    name_tab(take, "graffitty.nvim")
    second = split(take, first, "right")
    start(take, first, *left)
    start(take, second, *right)
    only_tabs(take, [tab])
    return first, second


def shows(take, pane, text, message, seconds=15.):
    take.wait(lambda: text in take.text(pane), message, seconds)


def at_prompt(take, pane, folder):
    # A long prompt wraps in a narrow pane.
    return take.text(pane).replace("\n", "").rstrip().endswith(f"{folder} $")


def on_text(take, pane, name):
    """Where a word of the terminal is in the window."""
    for row, line in enumerate(take.text(pane).split("\n")):
        if found := re.search(rf"(?<![\w.]){re.escape(name)}(?![\w.])", line):
            state = take.state()
            cell, scale = state["metadata"][str(pane)]["font_metrics"], state["view"]["scale"]
            x, y = take.find(f"terminal-surface-{pane}").bounds[:2]
            return x + (found.start() + len(name) / 2) * cell["width"] * scale, y + (row + .5) * cell["height"] * scale
    take.need(False, f"{name} is in the file tree")


def send(take, keys, label="Send to pane 2"):
    """A count and graffitty.nvim's key; the film shows them as keycaps."""
    frames = take.write(keys)
    take.sends.append({"keys": keys, "label": label, "key_frames": frames, "scene": take.scenes[-1]["name"]})


def select(take, motions):
    take.keys_slowly("V" + motions)
    take.hold(SELECTED)


# --- scenes -----------------------------------------------------------------

def ipython(take):
    editor, repl = pair(take, (".1 Neovim", "clear && exec nvim program.py"), (".2 IPython", "clear && exec ipython --no-banner --colors=linux"))
    shows(take, editor, "import numpy as np", "Neovim opens the Python program")
    shows(take, repl, "In [1]:", "IPython is ready", 60)
    focus(take, editor)
    take.film("ipython", "IPython: execute your code interactively")
    take.hold(START)
    send(take, "2-")
    shows(take, repl, "In [2]:", "IPython runs the import")
    take.hold(READ)
    take.keys_slowly("jj")
    select(take, "jjj")  # With the blank line that ends the block.
    send(take, "2-")
    shows(take, repl, "In [3]:", "IPython defines main()")
    take.hold(READ)
    take.keys_slowly("G")
    send(take, "2-")
    take.wait(lambda: "Hello World 3!" in take.text(repl) and "In [4]:" in take.text(repl), "main() prints in IPython")
    take.hold(READ)
    take.keys_slowly("kkkkk")
    select(take, "jj")
    send(take, "2-")
    shows(take, repl, "In [5]:", "IPython adds the two random arrays")
    take.hold(READ)
    take.keys_slowly("j")
    take.hold(SELECTED)
    send(take, "2-")
    shows(take, repl, "In [6]:", "IPython reassigns a")
    take.hold(READ)
    take.keys_slowly("k")
    send(take, "2-")
    shows(take, repl, "In [7]:", "IPython prints the new sum")
    take.hold(END)
    take.cut()


def bash(take):
    editor, shell = pair(take, (".1 Neovim", "clear && exec nvim +3 some_bash_script.sh"),
                         (".2 bash", "clear && exec env PS1='\\w $ ' bash --noprofile --norc"))
    shows(take, editor, "for i in {1..10}", "Neovim opens the shell script")
    take.wait(lambda: take.text(shell).strip() == "~ $", "bash is ready")
    focus(take, editor)
    take.film("bash", "bash: run shell scripts too")
    take.hold(START)
    send(take, "2-")
    shows(take, shell, "\nHello World\n", "bash runs the echo")
    take.hold(READ)
    take.keys_slowly("jj")
    select(take, "jjj")
    send(take, "2-")
    shows(take, shell, "Hello World 10", "bash runs the loop")
    take.hold(END)
    take.cut()


def neovim(take):
    source, target = pair(take, (".1 Neovim", "clear && exec nvim program.py"), (".2 Neovim", "clear && exec nvim +3 another.py"))
    shows(take, source, "import numpy as np", "Neovim opens the Python program")
    shows(take, target, "plt.show()", "The second Neovim opens another.py")
    focus(take, source)
    take.film("neovim", "Neovim: copy code to another Neovim")
    take.hold(START)
    # Each block takes its trailing blank line, so the code keeps its spacing.
    select(take, "j")
    send(take, "2-")
    shows(take, target, "import numpy as np", "The import lands in the other Neovim")
    take.hold(READ)
    take.keys_slowly("j")
    select(take, "jjj")
    send(take, "2-")
    take.wait(lambda: re.search(r"def main\(\):\n.*    \S", take.text(target)), "main() keeps its indentation")
    take.hold(READ)
    take.keys_slowly("j")
    select(take, "jjjjj")
    send(take, "2-")
    shows(take, target, "if __name__", "The main block lands below")
    take.hold(READ)
    take.keys_slowly("j")
    take.hold(SELECTED)
    send(take, "2-")
    take.wait(lambda: take.text(target).count("main()") >= 2, "The call to main() completes the program")
    take.hold(END)
    take.cut()


def fyler(take):
    tree, shell = pair(take, (".1 Fyler", "clear && exec nvim ."), (".2 zsh", "clear"))
    take.wait(lambda: "project" in take.text(tree) and "some_bash_script.sh" in take.text(tree), "Fyler lists the project", 15)
    take.wait(lambda: take.text(shell).strip() == "~ $", "zsh is ready")
    focus(take, tree)
    take.move(620, 560)
    take.film("fyler", "nvim-tree, neo-tree, oil, fyler: send file paths", pointer=True)
    take.hold(START)
    take.double_click(on_text(take, tree, "project"))
    shows(take, tree, "dataset_configs", "A double click expands the project")
    take.hold(.4)
    take.double_click(on_text(take, tree, "dataset_configs"))
    shows(take, tree, "ch_greyflow", "A double click expands dataset_configs")
    take.hold(.5)
    send(take, "2-")
    take.wait(lambda: at_prompt(take, shell, "/project/dataset_configs"), "Sending a directory changes the shell directory")
    take.hold(READ)
    for name in ("ch_greyflow", "ch_image", "project", "dataset_configs"):
        take.click(on_text(take, tree, name))
        take.hold(.25)
        send(take, "2-")
        take.wait(lambda: at_prompt(take, shell, f"/{name}"), f"The shell enters {name}")
        take.hold(READ)

    def click_shell():
        take.click(take.find(f"terminal-surface-{shell}").at(.5, .8))
        take.hold(.2)

    def click_file(name, keys, label="Send to pane 2"):
        take.click(on_text(take, tree, name))
        take.hold(.25)
        send(take, keys, label)

    click_shell()
    take.write("vi ")
    take.hold(.3)
    click_file("cater_task1.py", "2-")
    shows(take, shell, "num_classes = 14", "vi opens the sent file")
    take.hold(READ)
    click_shell()
    take.write(":q")
    take.hold(.12)
    take.type("", enter=True)
    take.wait(lambda: "num_classes = 14" not in take.text(shell), "vi quits back to zsh")
    take.hold(.5)
    take.write("vimdiff ")
    take.hold(.3)
    flat = lambda: take.text(shell).replace("\n", "")  # noqa: E731 - long paths wrap
    click_file("cater_task1.py", "2_", "Send to pane 2 without Enter")
    take.wait(lambda: "cater_task1.py" in flat().rsplit("vimdiff", 1)[-1], "The first path waits on the command line")
    take.hold(.5)
    click_file("cater_task2.py", "2_", "Send to pane 2 without Enter")
    take.wait(lambda: "cater_task2.py" in flat().rsplit("vimdiff", 1)[-1], "The second path waits on the command line")
    take.hold(.6)
    click_shell()
    take.type("", enter=True)
    take.wait(lambda: "num_classes = 14" in take.text(shell) and "num_classes = 301" in take.text(shell), "vimdiff compares both files")
    take.hold(END)
    take.cut()


def tabs(take):
    tree = new_tab(take)
    first = take.state()["tab"]
    name_tab(take, "editor")
    editor = split(take, tree, "right")
    start(take, tree, ".1 Fyler", "clear && exec nvim .")
    start(take, editor, ".2 Neovim", "clear && exec nvim +3 some_bash_script.sh")
    shows(take, tree, "project", "Fyler lists the project in tab 1")
    shows(take, editor, "for i in {1..10}", "Neovim opens the shell script in tab 1")
    python = new_tab(take)
    second = take.state()["tab"]
    name_tab(take, "jobs")
    # Panes are numbered row by row: .1 and .2 share the top, and .3, which
    # receives the script, has the whole row below them.
    target = split(take, python, "down")
    job = split(take, python, "right")
    start(take, python, ".1 IPython", "clear && exec ipython --no-banner --colors=linux")
    start(take, job, ".2 sleep", "clear", "# Some job is running here", "sleep 10000")
    start(take, target, ".3 zsh", "clear", "# I want the script to run here.")
    only_tabs(take, [first, second])
    shows(take, python, "In [1]:", "IPython is ready", 60)
    focus(take, python)
    take.type("import my_project")
    take.wait(lambda: prompt(take, target), "Tab 2 pane 3 is waiting")
    focus(take, target)
    take.need(take.order() == [first, second] and take.state()["tab"] == second, "The scene starts on the second of two tabs")
    take.move(620, 560)
    take.film("tabs", "Tabs: send to another tab", pointer=True)
    take.hold(START)
    take.click(take.find(f"tab-{first}").at(.3, .5))
    take.wait(lambda: take.state()["tab"] == first, "Tab 1 is selected")
    take.settle(30)
    focus(take, editor)
    take.hold(.6)
    select(take, "jjjjj")
    send(take, "23-", "Send to tab 2, pane 3")
    take.hold(.6)
    take.click(take.find(f"tab-{second}").at(.3, .5))
    take.wait(lambda: take.state()["tab"] == second, "Tab 2 is selected")
    take.settle(30)
    shows(take, target, "Hello World 10", "The script ran in tab 2 pane 3")
    take.hold(END)
    take.cut()


SCENES = {scene.__name__: scene for scene in (ipython, bash, neovim, fyler, tabs)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output", type=Path, required=True, help="A new folder for the take")
    parser.add_argument("--scene", choices=SCENES, action="append", help="Rehearse only this scene; repeatable")
    args = parser.parse_args()
    verify_typing()
    output = args.output.resolve()
    output.mkdir(parents=True)
    WORKSPACE.mkdir()  # Fails if it exists: another take, or someone's files.
    home = Path(tempfile.mkdtemp(prefix="gft-nvim-", dir="/tmp")).resolve()
    try:
        shell, environment = prepare(home)
        clean = {key: value for key, value in os.environ.items() if not key.startswith(("GRAFFITTY_", "NVIM", "CLAUDE", "CODEX_"))}
        commit = install_tools({**clean, **environment})
        with Take("graffitty-nvim", output, client=CLIENT, shell=str(shell)) as take:
            take.extra = {"graffitty_nvim_commit": commit, "font_size": 18}
            for name in args.scene or SCENES:
                SCENES[name](take)
    finally:
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(WORKSPACE)
    if not take.passed:
        raise SystemExit("The take failed; see its failure.png and capture.json")
    print(output / "footage.mp4")


if __name__ == "__main__":
    main()
