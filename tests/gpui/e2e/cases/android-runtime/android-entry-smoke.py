"""The packaged app starts, survives Home and an update, and keeps its data."""
import re
import time

from phone import APK, FOLDER, PACKAGE, adb, shell

SETUP = {"connect": False}


def pid():
    return shell("pidof", PACKAGE, check=False).strip()


def play(t):
    t.say("The first page")
    t.check(t.has("add-server"), "A fresh install offers Add server")
    t.check(t.has("home-connection"), "The Connection page is chosen")
    t.shot("first-page")

    t.say("Home and back")
    before = pid()
    t.key("HOME")
    t.wait(lambda: PACKAGE not in t.focused(), "Home leaves the app")
    time.sleep(1)
    t.start_app()
    t.link = t.wait(t._connect, "The app answers again", 20)
    t.check(pid() == before, "It is the same process")
    t.tap("add-server")
    t.wait(lambda: t.has("server-form"), "A tap works after returning")
    t.wait(t.keyboard, "The keyboard opens for the first field")
    t.key("BACK")
    t.wait(lambda: not t.keyboard(), "Back hides the keyboard")

    t.say("Close the app and open it again at once")
    closed = pid()
    task = re.search(r"#(\d+)", next(line for line in shell("dumpsys", "activity", "activities").splitlines()
                                     if "Task{" in line and PACKAGE in line))[1]
    shell("am", "stack", "remove", task)
    time.sleep(.4)
    t.start_app()
    t.link = t.wait(t._connect, "The app opens again", 40)
    t.check(pid() != closed, "It is a new process")
    ended = shell("dumpsys", "activity", "exit-info", PACKAGE).split("timestamp=")[1]
    t.check(f"pid={closed} " in ended and "status=0" in ended, "The closed one ended by itself, and no start failed")
    t.tap("add-server")
    t.wait(lambda: t.has("server-form"), "It takes a tap")

    t.say("A saved server outlives a restart and an update")
    t.tap("server-back")
    t.wait(lambda: t.has("add-server"), "Back returns to the list", quiet=True)
    t.sign_in()
    t.check(t.window_kind(), "The workspace opens")
    t.relaunch()
    t.check(pid() != before, "A forced stop starts a new process")
    t.wait(lambda: t.window_kind() or t.has("server-rows"), "It starts", quiet=True)
    t.enter()
    t.check(t.window_kind(), "The saved server connects without its password")
    t.shot("after-restart")
    t.process.terminate()
    adb("install", "--no-incremental", "-r", APK, timeout=180)
    t.check(True, "The same package installs over it")
    t.start_app()
    t.link = t.wait(t._connect, "The updated app starts", 40)
    t.wait(lambda: t.window_kind() or t.has("server-rows"), "It starts", quiet=True)
    t.enter()
    t.check(t.window_kind(), "The saved server connects again after the update")
