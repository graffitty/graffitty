"""Pictures in a terminal reach the phone: one from before it signed in, one sent
through the terminal and one from a file on the server. A new start of the app
has nothing kept in memory, so it must get them from the server again."""
from _images import CYAN, MAGENTA, YELLOW, delete, from_file, gone, inline, sees
from _touch import released, straight

SETUP = {"connect": False}


def play(t):
    t.say("A computer draws a picture before the phone signs in")
    remote = t.remote()
    with t.guest("computer", remote["url"], remote["token"]) as mac:
        shell = mac.pid(mac.state()["pane"])
        command, file = from_file(MAGENTA, 9001, 3)
        mac.type("clear; " + command, enter=True)
        mac.wait(lambda: not file.exists(), "The server reads the file")
    t.sign_in()
    pane = t.state()["pane"]
    t.check(t.pid(pane) == shell, "The phone shows the computer's terminal")
    sees(t, MAGENTA, "The earlier picture is there at the first sign-in")
    t.shot("first")

    t.say("Two more pictures while the phone looks on")
    straight(t, inline(CYAN, 9002, 9))
    sees(t, CYAN, "A picture sent through the terminal is drawn")
    command, file = from_file(YELLOW, 9003, 15)
    straight(t, command)
    sees(t, YELLOW, "A picture from a file on the server is drawn")
    t.check(not file.exists(), "The server read the file, which the phone cannot")
    t.shot("live")

    t.say("Start the app again")
    t.relaunch()
    t.wait(lambda: t.window_kind() or t.has("server-rows"), "It starts", 20, quiet=True)
    t.enter()
    for color, name in ((MAGENTA, "earlier"), (CYAN, "second"), (YELLOW, "third")):
        sees(t, color, f"The {name} picture is back")
    t.check(t.pid(pane) == shell, "The shell is the same")
    t.shot("again")
    straight(t, delete(9002))
    gone(t, CYAN, "Its old number still deletes the second picture")
    sees(t, YELLOW, "The third one stays")

    t.say("Print 180 lines")
    straight(t, "i=0; while [ $i -lt 180 ]; do printf 'HISTORY_%03d 한글\\n' $i; i=$((i+1)); done")
    t.wait(lambda: "HISTORY_179 한글" in t.text(pane), "The last line arrives", 20)
    history = t.text(pane, scrollback=True)
    t.check(all(f"HISTORY_{n:03} 한글" in history for n in range(180)) and "HISTORY_000" not in t.text(pane), "All of them are kept, also those scrolled away")
    released(t, pane)
