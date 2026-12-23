#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow", "websocket-client"]
# ///
"""Film the effects gallery from the real app, without showing a window.

    python3 tests/gpui/e2e/build.py     # Once, and after changing the app.
    uv run videos/effects/recording/record.py --output NEW_FOLDER [NAME ...]

Every effect of docs/customize/effects.md is filmed with the settings printed
there, so the page and its films cannot disagree. `--publish` puts the finished
films in docs/assets/effects-gallery and updates the page's links.
"""
import argparse
import hashlib
import html
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path[:0] = [str(ROOT / "videos/shared"), str(ROOT / "tests/gpui/e2e/cases/sessions")]
from gpui_take import FPS, Take  # noqa: E402
from _apps import new_session, sessions  # noqa: E402

PAGE = ROOT / "docs/customize/effects.md"
GALLERY = ROOT / "docs/assets/effects-gallery"
PROJECT = ROOT / "videos/shared/scatter-demo"
NAMES = ["Files", "Tree", "Code"]
SCREENS = ["ls -la", "find . -not -name '.*' | sort", "cat src/main.py"]
SHELL = """#!/bin/sh
cd "$HOME/demo" && exec env PS1='%F{cyan}demo%f $ ' CLICOLOR=1 /bin/zsh -f
"""


def catalogue():
    """Each effect's name and its settings, as the page prints them."""
    found = {}
    for name, body in re.findall(r'<figure id="([^"]+)">(.*?)</figure>', PAGE.read_text(), re.S):
        found[name] = "\n".join(html.unescape(code) for code in re.findall(r"<code>(.*?)</code>", body, re.S))
        tomllib.loads(found[name])
    return found


def merged(base, extra):
    for key, value in extra.items():
        base[key] = merged(base.get(key, {}), value) if isinstance(value, dict) else value
    return base


def toml(table, path=()):
    """`table` as TOML: values first, then one section for each inner table."""
    lines = [f"{key} = {json.dumps(value)}" for key, value in table.items() if not isinstance(value, dict)]
    text = (f"[{'.'.join(path)}]\n" if path and lines else "") + "\n".join(lines) + "\n"
    return text + "".join(toml(value, (*path, key)) for key, value in table.items() if isinstance(value, dict))


def fixture(demo):
    """The small project the shell starts in."""
    shutil.copytree(PROJECT, demo, dirs_exist_ok=True)
    for path in ("tests/test_main.py", "assets/logo.svg", "Makefile", "package.json"):
        (demo / path).parent.mkdir(parents=True, exist_ok=True)
        (demo / path).touch()


def commands(take, texts, gap=.13, before=.25, after=.6):
    for text in texts:
        take.keys_slowly(text, gap)
        take.hold(before)
        take.keys("enter")
        take.hold(after)


def cursor(take):
    """Move through a command line and its history."""
    for text in ("ls", "cd src", "cd .."):
        take.run(text)
    take.type("clear", enter=True)
    take.type("git commit -m 'Explain the settings file'")
    take.film("effect", "Cursor")
    take.hold(.4)
    for key in ("ctrl-a", "ctrl-e", "up", "up", "down", "down", "ctrl-a", "right", "ctrl-e", "up", "down"):
        take.keys(key)
        take.hold(.75)


def adaptive(take):
    take.film("effect", "Adaptive zoom")
    take.hold(1)
    commands(take, ["ls", "cd src", "ls"], gap=.16, before=2.5, after=2.5)
    take.hold(4)


def typing(take):
    take.film("effect", "Typing")
    take.hold(.4)
    commands(take, ["ls", "cd src", "ls", "cd .."])


def tabs(take):
    take.open_tabs(3)
    for index, screen in enumerate(SCREENS):
        take.select_tab(index)
        take.settle()
        take.type(f"clear; {screen}", enter=True)
    take.select_tab(0)
    take.settle()
    take.film("effect", "Tabs")
    take.hold(.4)
    for index in (1, 2, 0):
        take.select_tab(index)
        take.hold(2)


def live_sessions(take):
    take.gft("session", "rename", NAMES[0])
    for name in NAMES[1:]:
        new_session(take, name)
    ids = {name: row["id"] for name, row in sessions(take).items()}

    def show(name):
        take.gft("session", "attach", "-t", name)

    for name, screen in [*zip(NAMES, SCREENS)][::-1]:
        show(name)
        take.wait(lambda: take.state()["workspace"] == ids[name] and take.state()["ready"], f"{name} is shown", quiet=True)
        take.settle()
        take.type(f"clear; {screen}", enter=True)
    take.film("effect", "Sessions")
    take.hold(.4)
    for name in (*NAMES[1:], NAMES[0]):
        show(name)
        take.hold(2.2)


def scene(name):
    if name.startswith("cursor-trail"):
        return cursor
    return {"camera-adaptive": adaptive, "tab-switch-push-pull": tabs}.get(
        name, live_sessions if name.startswith("session-switch") else typing)


class Effect(Take):
    slow = 4

    def launch(self, *args):
        fixture(self.home / "home/demo")
        super().launch(*args)


def film(name, settings, folder):
    base = tomllib.loads((HERE / "neutral.toml").read_text())
    folder.mkdir(parents=True)
    shell = folder / "shell"
    shell.write_text(SHELL)
    shell.chmod(0o755)
    with Effect(name, folder, size=(960, 600), shell=str(shell), client=toml(merged(base, tomllib.loads(settings)))) as take:
        take.settle()
        scene(name)(take)
        take.hold(1.2)
        take.cut()
    if not take.passed:
        raise SystemExit(f"{name} failed: see {folder}")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", folder / "footage.mp4", "-vf", "scale=960:-2:flags=lanczos",
                    *av1(), "-an", folder / "effect.mp4"], check=True)
    middle = 0 if name == "camera-adaptive" else take.camera.frames / FPS / 3
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-ss", str(middle), "-i", folder / "effect.mp4", "-frames:v", "1",
                    folder / "preview.png"], check=True)
    print(f"{name}: {take.camera.frames / FPS:.1f} s, {take.camera.repeated} of {take.camera.frames} pictures repeated", flush=True)


def av1():
    from av1 import encoder_args
    return encoder_args()


def publish(output, names):
    """Copy the films to the docs. A changed file gets a new address, so browsers load it."""
    page = PAGE.read_text()
    for name in names:
        (GALLERY / name).mkdir(parents=True, exist_ok=True)
        for file in ("effect.mp4", "preview.png"):
            shutil.copyfile(output / name / file, GALLERY / name / file)
            version = hashlib.sha256((output / name / file).read_bytes()).hexdigest()[:12]
            page, count = re.subn(rf"(effects-gallery/{re.escape(name)}/{re.escape(file)}\?v=)[0-9a-f]+", rf"\g<1>{version}", page)
            if not count:
                raise SystemExit(f"{PAGE} has no link to {name}/{file}")
    PAGE.write_text(page)


def main():
    effects = catalogue()
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("names", nargs="*", metavar="NAME", help="default: every effect")
    parser.add_argument("--output", type=Path, required=True, help="a new folder, or one to add missing effects to")
    parser.add_argument("--publish", action="store_true", help="use the films in the docs")
    args = parser.parse_args()
    args.output = args.output.resolve()
    if unknown := set(args.names) - effects.keys():
        parser.error(f"unknown effects: {', '.join(sorted(unknown))}")
    names = args.names or list(effects)
    for name in names:
        if not (args.output / name / "preview.png").is_file():
            shutil.rmtree(args.output / name, ignore_errors=True)
            film(name, effects[name], args.output / name)
    if args.publish:
        publish(args.output, names)


if __name__ == "__main__":
    main()
