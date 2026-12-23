"""The Servers page and its form in every language, as narrow as a phone and in a
low window: every label fits, and Save and Back stay in reach while typing.

GPUI only: it has no shared scenario."""
import json
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "android-simulated"))
from _touch import page_picture, phone, remote_server, servers_page, workspace  # noqa: E402

CATALOG = json.loads((Path(__file__).parents[5] / "crates/client-core/localization.json").read_text())
SETUP = {"server_config": remote_server()}
TIMEOUT = 480


def inside(p, name, width, height):
    x, y, w, h = p.find(name).bounds
    return x >= -1 and y >= -1 and x + w <= width + 1 and y + h <= height + 1


def page(p, language, english):
    servers_page(p)
    p.ask("resize", width=400, height=800)
    p.wait(lambda: abs(p.find("server-brand").bounds[2] - 400) < 1, "The page is as narrow as a phone", quiet=True)
    p.check(all(inside(p, n, 400, 800) for n in ("connect-all", "server-card-0", "add-server", "done")), f"{language}: the list fits")
    list_look = page_picture(p, "add-server").tobytes()
    p.shot(f"{language}-list")
    p.click("add-server")
    p.wait(lambda: p.has("server-save"), "The form opens", quiet=True)
    p.check(all(inside(p, n, 400, 800) for n in ("server-field-1", "server-field-2", "server-save", "server-back")), f"{language}: the form fits")
    save, back = p.find("server-save").bounds, p.find("server-back").bounds
    p.check(save[0] + save[2] <= back[0] + 1, f"{language}: Save and Back do not overlap")
    form_look = page_picture(p, "server-save").tobytes()
    p.shot(f"{language}-form")

    p.click("server-field-0")
    # As low as a phone on its side above an open keyboard.
    p.ask("resize", width=400, height=300)
    p.wait(lambda: inside(p, "server-save", 400, 300), "The form follows the window", quiet=True)
    for index in range(4):
        if index:
            p.keys("tab")
        p.type("x")
        p.soon(lambda: p.has(f"server-field-{index}") and inside(p, f"server-field-{index}", 400, 300) and p.find(f"server-field-{index}").visible[3] > 40, f"{language}: field {index + 1} comes into view while typing")
    p.check(inside(p, "server-save", 400, 300) and inside(p, "server-back", 400, 300), f"{language}: Save and Back stay in reach")
    p.shot(f"{language}-low")
    p.click("server-back")
    p.wait(lambda: not p.has("server-save"), "Back leaves the form", quiet=True)
    if english:
        p.check(list_look != english[0] and form_look != english[1], f"{language}: its buttons are translated")
    p.ask("resize", width=841, height=700)
    p.keys("escape")
    workspace(p, "The page closes")
    return list_look, form_look


def play(t):
    with phone(t) as p:
        config = p.home / "config/graffitty/client.toml"
        config.write_text('[effects]\nprofile = "off"\n')
        english = None
        for code in CATALOG["locales"]:
            p.say(CATALOG["locales"][code])
            p.window = None
            if p.recorder:
                p.recorder.stop()
            p.process.terminate()
            p.process.wait(10)
            config.write_text(f'language = "{code}"\n[effects]\nprofile = "off"\n')
            p.log.close()
            p.launch()
            look = page(p, code, english)
            english = english or look
