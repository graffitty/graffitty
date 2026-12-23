"""A remembered password is kept by Android's Keystore: it outlives the app, is never
readable in its files, and goes when the server is removed.
Not covered: hardware-backed keys and other makers' Keystores, which need their phones."""
import re

from phone import PACKAGE, shell

from _phone import SERVERS, choose, pid

STORE = f"/data/data/{PACKAGE}/shared_prefs/keyring-default.xml"


def entries():
    """The names of the saved passwords. The store's own wrapped key stays there."""
    return [name for name in re.findall(r'<string name="([^"]*)">', shell("cat", STORE, check=False)) if name != "vaultConfig"]


def leaked(secret):
    return shell("grep", "-rlF", secret, f"/data/data/{PACKAGE}", check=False).split()


def play(t):
    password, before = t.remote()["token"], pid()
    t.say("The password that sign-in remembered")
    saved = t.wait(entries, "Android's store has a secret")
    t.check(not leaked(password), "The password is readable in none of the app's files")

    t.say("Start the app again")
    t.relaunch()
    t.check(pid() != before, "It is a new process")
    t.wait(lambda: t.window_kind() or t.has("server-rows"), "It starts", quiet=True)
    t.enter()
    t.check(t.window_kind(), "It signs in without asking for the password")
    t.check(entries() == saved, "The store is unchanged")
    t.shot("signed-in")

    t.say("Remove the server")
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-more-0"), "The server list opens", quiet=True)
    t.settle_page()
    t.tap("server-more-0")
    t.wait(lambda: t.has("server-remove"), "The card's menu opens", quiet=True)
    t.tap("server-remove")
    t.wait(lambda: t.has("dialog-ok"), "The app asks first")
    t.shot("remove")
    t.tap("dialog-ok")
    t.wait(lambda: not t.has("server-card-0"), "The server leaves the list")
    t.wait(lambda: not entries(), "Its secret leaves Android's store")

    t.say("Start once more")
    t.relaunch()
    t.wait(lambda: t.has("add-server"), "The list opens", 20)
    t.settle_page()
    t.check(not t.has("server-card-0") and not entries(), "Neither the server nor its password comes back")
    t.check(not leaked(password), "No file has the password")
    t.shot("forgotten")
