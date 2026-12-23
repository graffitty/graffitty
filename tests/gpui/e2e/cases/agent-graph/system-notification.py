"""Only the desktop banner is replaced: the app talks to this case's helper
instead of `gft --desktop-notification`. Real banners and clicks on macOS,
Windows and Linux need a manual check."""
import datetime
import json

from _graph import Graph

# Without the typing camera, whose return takes many seconds to come to rest.
SETUP = {"client": '[effects]\nprofile = "off"\n'}
HELPER = r'''import json, os, sys, threading, time
folder = os.path.dirname(os.path.abspath(__file__))
lock = threading.Lock()
def answer(line):
    with lock: print(line, flush=True)
def clicks():
    seen = 0
    while True:
        try: lines = open(folder + "/answers").read().splitlines()
        except FileNotFoundError: lines = []
        for line in lines[seen:]: answer(line)
        seen = len(lines)
        time.sleep(.02)
threading.Thread(target=clicks, daemon=True).start()
for line in sys.stdin:
    message = json.loads(line)
    if "show" in message:
        with open(folder + "/shown", "a") as log: log.write(json.dumps(message["show"]) + "\n")
    elif "close" in message: answer(json.dumps({"native_id": message["close"], "clicked": False}))
'''
PROGRAM = r'''import json, os, queue, sys, termios, threading, time, tty
old = termios.tcgetattr(0); tty.setraw(0)
received, data = queue.Queue(), b""
def read():
    while True: received.put(os.read(0, 16384))
threading.Thread(target=read, daemon=True).start()
def until(word, seconds):
    global data
    end = time.monotonic() + seconds
    while word not in data and time.monotonic() < end:
        try: data += received.get(timeout=.1)
        except queue.Empty: pass
def send(meta, payload=""): os.write(1, ("\x1b]99;" + meta + ";" + payload + "\x1b\\").encode())
try:
    send("i=reply-test:a=-focus,report:c=1:d=0", "Action test")
    send("i=reply-test:p=buttons", "First\u2028Second")
    send("i=query:p=?")
    os.write(1, b"\x1b[c")
    send("i=alive-query:p=alive")
    until(b"i=reply-test:p=close;", 15)
    send("i=replace-test:c=1", "Old title")
    send("i=replace-test:c=1", "Replacement title")
    send("i=confirm:p=alive")
    until(b"i=confirm:p=alive;", 5)
    send("i=replace-test:p=close")
    until(b"i=replace-test:p=close;", 5)
    until(b"never", .5)
    with open(sys.argv[1] + ".new", "w") as out: json.dump(data.decode(), out)
    os.replace(sys.argv[1] + ".new", sys.argv[1])
finally: termios.tcsetattr(0, termios.TCSANOW, old)
'''


def play(t):
    helper = t.home / "helper"
    helper.mkdir()
    (helper / "helper.py").write_text(HELPER)
    wrapper = helper / "gft"
    wrapper.write_text(f'#!/bin/sh\n[ "$1" = --desktop-notification ] && exec python3 "{helper}/helper.py"\nexec "{t.env["GRAFFITTY_BIN"]}" "$@"\n')
    wrapper.chmod(0o755)
    t.env["GRAFFITTY_BIN"] = str(wrapper)
    t.relaunch(video=True)
    program = t.home / "osc99.py"
    program.write_text(PROGRAM)

    t.say("Setup: a source, a notifier and a relay in one tab; a second tab")
    source, home = t.state()["pane"], t.state()["tab"]
    notifier = t.split(source)
    relay = t.split(source, "split_down")
    graph = Graph(t)
    graph.node(source, (), ("send",), "Source")
    graph.node(relay, ("in",), ("out",), "Relay")
    graph.rpc(notifier, "graph.list")
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2 and t.state()["tab"] != home, "The second tab opens")
    other = t.state()["tab"]
    t.settle()

    def shown():
        log = helper / "shown"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def notice(text, before, message):
        t.wait(lambda: any(text in json.dumps(n) for n in shown()[before:]), message, 15)
        return next(n for n in shown()[before:] if text in json.dumps(n))

    def answer(notification, clicked, **more):
        with (helper / "answers").open("a") as out:
            out.write(json.dumps({"native_id": notification["native_id"], "clicked": clicked, **more}) + "\n")

    def emit(pane, sequence, then):
        """Print a sequence from a pane once `then` has moved the view elsewhere."""
        go = t.home / "go"
        go.unlink(missing_ok=True)
        t.type_into(pane, f"until [ -f {go} ]; do sleep .05; done; printf '{sequence}'")
        then()
        t.settle()
        go.touch()

    def to_tab(tab):
        if t.state()["tab"] != tab:  # Clicking the open tab arms the prefix key.
            t.select_tab(t.order().index(tab))
        t.settle()

    def view():
        v = t.state()["view"]
        return v["tab"], round(v["scale"], 2), round(v["x"]), round(v["y"])

    for world in ("flat-3d", "flat-2d"):
        to_tab(home)
        t.set_world(world)
        t.settle()
        t.say(f"{world}: a click on a background terminal's notification opens and fits it")
        t.click(t.find(f"pane-header-{source}").at(.3))
        t.action("FitToPane")
        t.settle()
        fitted = view()
        t.shot(f"{world}-fit")
        t.action("FitToMainView")
        t.settle()
        t.need(view() != fitted, "Fit to pane differs from Main View")
        before = len(shown())
        emit(source, r"\033]9;OSC9 background test\007", lambda: to_tab(other))
        n = notice("OSC9 background test", before, "The desktop gets the terminal's text")
        t.check(t.state()["tab"] == other, "Showing it changes no tab")
        answer(n, True)
        t.wait(lambda: t.state()["pane"] == source and t.state()["tab"] == home, "Clicking it selects the pane that sent it")
        t.settle()
        t.shot(f"{world}-clicked")
        t.check(view() == fitted, f"The pane is fitted as Fit to Pane does ({view()}, not {fitted})")
        before = len(shown())
        clicked = view()
        t.type(r"printf '\033]9;Again\007'", enter=True)
        answer(notice("Again", before, "It can notify again"), True)
        t.settle()
        t.check(view() == clicked and t.state()["pane"] == source, "A repeated click keeps that view")
        t.action("FitToMainView")
        t.settle()

        t.say("Dismissing a notification changes nothing")
        before = len(shown())
        emit(notifier, r"\033]9;dismiss me\007", lambda: t.click(t.find(f"pane-header-{source}").at(.3)))
        n = notice("dismiss me", before, "The notifier's text reaches the desktop")
        here = t.state()["pane"], view()
        answer(n, False)
        # The next notification's round trip shows the answer has been handled.
        emit(notifier, r"\033]9;after\007", lambda: t.click(t.find(f"pane-header-{source}").at(.3)))
        answer(notice("after", before, "Another one follows"), False)
        t.settle()
        t.check((t.state()["pane"], view()) == here, "Focus and view stay")

        t.say("The notification node follows the original sender through a relay")
        config = t.home / f"notification-{world}.json"
        config.write_text("{}")
        t.type_into(notifier, f'"$GRAFFITTY_BIN" node system-notification --edit --config \'{config}\'')
        t.wait(lambda: "result" in graph.connect(relay, notifier, "out", "notify"), "The node offers its Notify input", 15)
        t.need("result" in graph.connect(source, relay, "send", "in"), "The source connects to the relay")
        before = len(shown())
        graph.ask(source, "graph.emit", {"output": "send", "payload": {"text": "Graph node OSC99 test"}})
        events = graph.ask(relay, "graph.inbox")["events"]
        graph.ask(relay, "graph.forward", {"output": "out", "event_id": events[-1]["event_id"]})
        t.wait(lambda: graph.edges(source)[f"t{relay}/out>t{notifier}/notify"], "The event is on its way", quiet=True)
        t.check(len(shown()) == before, "The form starts paused: nothing is sent yet")
        t.shot(f"{world}-form")
        t.keys("ctrl+s")
        t.wait(lambda: config.read_text() != "{}", "Ctrl+S saves the settings")
        saved = json.loads(config.read_text())
        t.check(saved.get("urgency") == "normal" and saved.get("focus") == "yes", f"They are the defaults ({saved})")
        t.keys("ctrl+enter")
        n = notice("Graph node OSC99 test", before, "The event becomes a desktop notification")
        t.soon(lambda: "Graph node OSC99 test" in t.text(notifier), "The node's log shows the text")
        t.move(t.find(f"terminal-surface-{notifier}").at(.3, .9))
        t.scroll(3, lines=True)
        today = datetime.date.today().isoformat()
        t.wait(lambda: "Sent" in t.text(notifier) and today in t.text(notifier), "The log shows when it was sent")
        t.shot(f"{world}-log")
        to_tab(other)
        answer(n, True)
        t.wait(lambda: t.state()["pane"] == source, "A click selects the original sender, past the relay")
        t.settle()
        t.check(view() == fitted, f"The sender is fitted ({view()}, not {fitted})")
        t.action("FitToMainView")
        t.settle()
        t.click(t.find(f"pane-header-{notifier}").at(.3))
        t.keys("ctrl+c")

        t.say("OSC 99 reports buttons and closing without taking focus")
        replies = t.home / f"replies-{world}"
        before = len(shown())
        t.type_into(source, f"python3 {program} {replies}")
        t.click(t.find(f"pane-header-{notifier}").at(.3))
        n = notice("Action test", before, "The notification with buttons is shown")
        t.wait(lambda: t.state()["pane"] == notifier, "The notifier has the keyboard", quiet=True)
        answer(n, True, button=2)
        t.wait(replies.exists, "The program gets its replies", 20)
        text = json.loads(replies.read_text())
        t.check("i=query:p=?;a=focus,report" in text, "The query answers what is supported")
        t.check(0 <= text.find("i=query:p=?;") < text.find("\x1b[?"), "It answers before the device attributes")
        t.check("i=alive-query:p=alive;reply-test" in text, "The alive query lists this notification")
        t.check("i=reply-test;2" in text and "i=reply-test:p=close;" in text, "A click reports the button, then closing")
        t.check(text.count("i=replace-test:p=close;") == 1, "Replacing reports no closing; closing reports one")
        t.check(any("Replacement title" in json.dumps(n) for n in shown()[before:]), "The replacement is shown")
        t.check(t.state()["pane"] == notifier, "Focus stays, as the program asked")
        graph.rpc(source, "graph.disconnect", {"from": f"t{relay}", "to": f"t{notifier}", "from_port": "out", "to_port": "notify"})

    t.say("Closing the sender before the click moves nothing")
    extra = t.split(relay)
    before = len(shown())
    emit(extra, r"\033]9;closing\007", lambda: t.click(t.find(f"pane-header-{notifier}").at(.3)))
    n = notice("closing", before, "The last notification is shown")
    t.type_into(extra, "exit")
    t.wait(lambda: extra not in t.tab_panes(home), "Its pane closes")
    t.settle()
    t.click(t.find(f"pane-header-{notifier}").at(.3))
    here = view()
    answer(n, True)
    t.type(r"printf '\033]9;still alive\007'", enter=True)
    notice("still alive", before, "The app keeps working")
    t.check(t.state()["pane"] == notifier and extra not in t.tab_panes(home) and view() == here, "No other pane is selected and the view stays")
