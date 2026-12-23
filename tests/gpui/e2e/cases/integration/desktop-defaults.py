"""A browser keeps its data in the configured profile and nowhere else, and
remote access stays off until it is turned on in its settings."""
import atexit
import json
import os
import runpy
import shutil
import sys
import tempfile
import uuid
from pathlib import Path

for folder in ("agent-graph", "chromium"):
    sys.path.append(str(Path(__file__).parents[1] / folder))
from _graph import Graph
from _page import Browser, serve

from harness import address, number

remote = runpy.run_path(str(Path(__file__).parents[1] / "tabs-and-panes/remote-access.py"))
# The server reads its settings before the case starts, so this folder exists first.
PROFILES = Path(tempfile.mkdtemp(prefix="gft-profiles-", dir="/tmp")).resolve()
atexit.register(shutil.rmtree, PROFILES, True)
SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": remote["CONFIG"].format("false", remote["PORT"]) + f'[chromium]\nprofile = {json.dumps(str(PROFILES / "default"))}\n'}
PAGE = """<!doctype html><title>Private profile</title><body style="background:#183044;color:white;font:28px sans-serif">
<h1>Private profile acceptance</h1><p id="marker">Loading</p>"""
# Answers only when the whole transaction is on disk, not when the value is put.
STORE = """new Promise((resolve, reject) => {
  const opening = indexedDB.open('acceptance', 1);
  opening.onupgradeneeded = () => opening.result.createObjectStore('data');
  opening.onerror = () => reject(String(opening.error));
  opening.onsuccess = () => {
    const db = opening.result, value = %s;
    const work = db.transaction('data', value ? 'readwrite' : 'readonly', {durability: 'strict'}), store = work.objectStore('data');
    if (value) store.put(value, 'marker');
    const read = store.get('marker');
    work.oncomplete = () => { marker.textContent = read.result ?? 'Empty'; db.close(); resolve(read.result ?? null); };
    work.onabort = work.onerror = () => reject(String(work.error));
  };
})"""


def running(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def play(t):
    owner = t.state()["pane"]
    t.gft("pane", "list")  # Learns the shell's access while the shell has the keyboard.
    pid, graph, url = t.pid(owner), Graph(t), serve(t, profile=PAGE) + "/profile.html"

    def launch(label, **profile):
        t.say(label)
        reply = graph.ask(owner, "chromium.create", {"url": url, **profile})
        browser = Browser(t, number(reply["pane"]))
        browser.ready()
        return browser

    def value(browser, write=None):
        """What the page's database holds, after writing to it if asked."""
        asked = graph.ask(owner, "chromium.command", {"chromium": address(browser.pane), "action": "cdp", "args": {
            "method": "Runtime.evaluate", "params": {"expression": STORE % json.dumps(write), "awaitPromise": True, "returnByValue": True}}})
        reply = {}

        def answered():
            reply.update(graph.ask(owner, "chromium.result", {"chromium": address(browser.pane), "ticket": asked["ticket"]}) or {})
            return "result" in reply
        t.wait(answered, "The database answers", 20, quiet=True)
        if "exceptionDetails" in reply["result"]:
            t.need(False, f"The database works ({reply['result']['exceptionDetails']})")
        return reply["result"]["result"].get("value")

    def close(browser):
        host = browser.host()
        graph.ask(owner, "chromium.close", {"chromium": address(browser.pane)})
        t.wait(lambda: not running(host["pid"]), "Its Chromium process ends", 30)
        t.wait(lambda: not Path(host["runtimeDirectory"]).exists(), "Its private folder is removed", 30)

    marker = f"PROFILE_{uuid.uuid4().hex}"
    first = launch("Write to the configured profile")
    default = first.host()["profile"]
    t.check(Path(default).resolve().is_relative_to(PROFILES / "default") and not first.host()["temporaryProfile"], "Without a choice, the browser uses the configured profile")
    t.check(value(first) is None and value(first, marker) == marker, "A new value is stored for good")
    close(first)

    for turn in ("first", "second"):
        private = launch(f"An empty profile, {turn} time", profile="")
        t.check(private.host()["temporaryProfile"] and private.host()["profile"] != default, "It is a temporary one")
        t.check(value(private) is None, "It starts empty")
        t.check(value(private, "TEMPORARY") == "TEMPORARY", "It can store something")
        close(private)

    other = launch("Another profile", profile=str(PROFILES / "alternate"))
    t.check(value(other) is None, "It starts empty")
    t.check(value(other, "ALTERNATE") == "ALTERNATE", "It stores its own value")
    close(other)

    again = launch("The configured profile again")
    t.check(again.host()["profile"] == default and value(again) == marker, "The first value is still there, exactly")
    t.shot("persistent-profile-reopened")
    close(again)
    t.check(t.pid(owner) == pid, "The shell was not touched")

    t.say("Remote access is off until its settings turn it on")
    t.check(t.remote() is None and not remote["reaches"](), "The server starts without a listener")
    with remote["Dialog"](t):
        fields = [e for e in t.elements() if e.visible]
        t.check(not [e.name for e in fields if "profile" in e.name.lower()], "The settings have no profile field")
        out = [e.name for e in t.elements() if e.name.startswith("remote-") and max(abs(a - b) for a, b in zip(e.bounds, e.visible or [0] * 4)) > 1]
        t.check(not out, f"No control is cut off {out or ''}")
        t.shot("remote-settings")
        t.click(t.find("remote-cancel"))
    remote["toggle"](t)
    client = remote["reaches"]()
    t.need(client, "Turned on, a client on this Mac can connect")
    remote["toggle"](t)
    t.check(remote["closed"](client) and not remote["reaches"](), "Turned off, it hangs up and accepts nobody")
    t.check(t.pid(owner) == pid and running(pid), "The shell runs on")
    t.run("echo still-$((40+2))", owner, "still-42")
