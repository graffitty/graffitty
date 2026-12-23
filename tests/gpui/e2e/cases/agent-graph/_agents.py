"""Real Claude Code and Codex in panes, with private settings and a borrowed login.

GRAFFITTY_E2E_CLAUDE_CONFIG and GRAFFITTY_E2E_CODEX_HOME name the signed-in
folders. Only a short-lived access token is taken from them: the agents here
cannot renew a login, so they cannot sign its owner out."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time

from _graph import Graph
from harness import GFT

# Without the typing camera, whose return takes many seconds to come to rest.
SETUP = {"client": '[terminal]\ncursor_blink = "off"\n[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n'}
# The cheapest models. A larger one must never answer in their place.
MODELS = {"claude": "claude-haiku-4-5-20251001", "codex": "gpt-6-luna"}
# What Codex could do beyond answering at the usual price, the account's own connected apps included.
ABILITIES = ("fast_mode", "shell_tool", "shell_snapshot", "apps", "plugins", "remote_plugin", "plugin_sharing", "browser_use", "browser_use_external",
             "browser_annotation_api", "in_app_browser", "multi_agent", "image_generation", "view_image", "external_agent_memory_import")
TURN = 90  # Seconds for one answer.
# Settings that would choose another account or provider.
ACCOUNTS = ("ANTHROPIC_", "OPENAI_", "CLAUDE", "CODEX_", "AWS_", "GOOGLE_", "AZURE_")


def private(path, text):
    path.touch(mode=0o600)
    path.write_text(text)


def lasts(expires, name):
    if expires - time.time() < 1800:
        raise RuntimeError(f"The {name} login is about to expire. Use {name} once, so that it renews its login, and run this again")


def claude_token(folder):
    """The access token of a Claude Code login; the login itself is only read."""
    login, folder = None, Path(folder).expanduser()
    if sys.platform == "darwin":
        # The Keychain has one login for each settings folder.
        name = "Claude Code-credentials"
        if folder.resolve() != (Path.home() / ".claude").resolve():
            name += "-" + hashlib.sha256(str(folder).encode()).hexdigest()[:8]
        found = subprocess.run(["security", "find-generic-password", "-s", name, "-w"], capture_output=True, timeout=20)
        login = found.stdout if found.returncode == 0 else None
    if login is None and (folder / ".credentials.json").is_file():
        login = (folder / ".credentials.json").read_bytes()
    login = json.loads(login or b"{}").get("claudeAiOauth")
    if not login:
        raise RuntimeError("Needs a signed-in agent: GRAFFITTY_E2E_CLAUDE_CONFIG has no Claude Code login")
    lasts(login["expiresAt"] / 1000, "Claude Code")
    return login["accessToken"]


def codex_login(folder):
    """A Codex login without what renews it."""
    file = Path(folder).expanduser() / "auth.json"
    login = json.loads(file.read_text()) if file.is_file() else {}
    tokens = login.get("tokens") or {}
    if not tokens.get("access_token"):
        raise RuntimeError("Needs a signed-in agent: GRAFFITTY_E2E_CODEX_HOME has no Codex login")
    part = tokens["access_token"].split(".")[1]
    lasts(json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))["exp"], "Codex")
    tokens["refresh_token"] = ""
    return json.dumps(login)


class Agents:
    """Starts agents that may only answer, and reads what they really said."""

    def __init__(self, t, *providers, daemon=True):
        self.t, self.providers, self.daemon = t, providers, daemon
        self.graph, self.panes, self.secrets = Graph(t), {}, []
        self.nonce = os.urandom(3).hex()
        self.work, self.bin = t.home / "work", t.home / "bin"

    def __enter__(self):
        try:
            self.prepare()
        except BaseException:
            self.close()
            raise
        return self

    def __exit__(self, *_):
        self.close()

    # --- setup ------------------------------------------------------------

    def folder(self, provider):
        return self.t.home / provider

    def prepare(self):
        names = {"claude": "GRAFFITTY_E2E_CLAUDE_CONFIG", "codex": "GRAFFITTY_E2E_CODEX_HOME"}
        missing = [names[p] for p in self.providers if not os.environ.get(names[p])]
        if missing:
            raise RuntimeError(f"Needs a signed-in agent: set {' and '.join(missing)} (tests/gpui/e2e/README.md)")
        absent = [p for p in self.providers if not shutil.which(p)]
        if absent:
            raise RuntimeError(f"Needs an installed agent: {' and '.join(absent)}")
        for path in (self.work, self.bin, *map(self.folder, self.providers)):
            path.mkdir(mode=0o700)
        for provider in self.providers:
            getattr(self, provider)()
            done = subprocess.run([str(GFT), "integrate", "agent", provider, "--apply"], cwd=self.work, capture_output=True, text=True, timeout=30,
                                  env={**self.t.env, "CODEX_HOME": str(self.folder("codex")), "CLAUDE_CONFIG_DIR": str(self.folder("claude"))})
            if done.returncode:
                raise RuntimeError(f"gft integrate agent {provider}: {done.stderr.strip()}")

    def script(self, provider, exports, command):
        """`../bin/start-codex "prompt"` starts the agent in the empty folder."""
        lines = ["#!/bin/sh", 'for name in $(env | sed -n "s/=.*//p"); do case $name in',
                 "|".join(f"{prefix}*" for prefix in ACCOUNTS) + ') unset "$name";; esac; done',
                 *exports, f"cd {shlex.quote(str(self.work))}", "clear", f'exec {shlex.join(command)} "$@"']
        path = self.bin / f"start-{provider}"
        path.write_text("\n".join(lines) + "\n")
        path.chmod(0o700)

    def claude(self):
        home, token = self.folder("claude"), self.t.home / "claude-token"
        private(token, claude_token(os.environ["GRAFFITTY_E2E_CLAUDE_CONFIG"]))
        self.secrets.append(token)
        private(home / ".claude.json", json.dumps({"hasCompletedOnboarding": True, "projects": {str(self.work): {"hasTrustDialogAccepted": True}}}))
        private(home / "settings.json", json.dumps({"model": MODELS["claude"], "fallbackModel": [], "availableModels": [MODELS["claude"]], "enforceAvailableModels": True}))
        private(home / "no-tools.json", '{"mcpServers": {}}')
        (self.t.home / "tmp").mkdir(mode=0o700)
        # The token's file is gone as soon as the agent has it.
        self.script("claude", [f"export CLAUDE_CONFIG_DIR={home} CLAUDE_CODE_TMPDIR={self.t.home / 'tmp'}",
                               f"export CLAUDE_CODE_OAUTH_TOKEN=\"$(cat {token})\"; rm {token}",
                               "export ENABLE_CLAUDEAI_MCP_SERVERS=false CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 CLAUDE_CODE_MAX_OUTPUT_TOKENS=512 MAX_THINKING_TOKENS=0"],
                    [shutil.which("claude"), "--model", MODELS["claude"], "--effort", "low", "--permission-mode", "dontAsk", "--tools", "",
                     "--strict-mcp-config", "--mcp-config", str(home / "no-tools.json"), "--"])

    def codex(self):
        home = self.folder("codex")
        private(home / "auth.json", codex_login(os.environ["GRAFFITTY_E2E_CODEX_HOME"]))
        self.secrets.append(home / "auth.json")
        private(home / "config.toml", f'model = "{MODELS["codex"]}"\nmodel_reasoning_effort = "low"\ncheck_for_update_on_startup = false\n'
                'approval_policy = "never"\nsandbox_mode = "read-only"\nweb_search = "disabled"\n[features]\n' + "".join(f"{name} = false\n" for name in ABILITIES) +
                f'[projects."{self.work}"]\ntrust_level = "trusted"\n')
        self.script("codex", [f"export CODEX_HOME={home}"], [shutil.which("codex"), *([] if self.daemon else ["--no-daemon"])])

    def close(self):
        """Stop the private Codex daemon, and drop the borrowed logins."""
        home = self.folder("codex")
        try:
            if (home / "app-server-control/app-server-control.sock").exists():
                env = {k: v for k, v in self.t.env.items() if not k.startswith(ACCOUNTS)}
                subprocess.run([shutil.which("codex"), "app-server", "daemon", "stop"], env={**env, "CODEX_HOME": str(home)},
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=20)
        except subprocess.TimeoutExpired:
            pass
        finally:
            for path in self.secrets:
                path.unlink(missing_ok=True)
            # Its updater outlives it. Only processes of this test's own copy of Codex.
            listed = subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True, timeout=10).stdout
            for line in listed.splitlines():
                pid, _, command = line.strip().partition(" ")
                if command.startswith(f"{home}/packages/"):
                    try:
                        os.kill(int(pid), signal.SIGTERM)
                    except ProcessLookupError:
                        pass

    # --- what the agents and the graph say ----------------------------------

    def node(self, pane):
        nodes = self.graph.rpc(self.source, "graph.list")["result"]["nodes"]
        return next((n for n in nodes if n["node"] == f"t{pane}"), {})

    def records(self, provider):
        """The agent's own record of its conversation."""
        session = self.node(self.panes[provider]).get("session_id")
        files = self.folder(provider).glob(f"{'sessions' if provider == 'codex' else 'projects'}/**/*{session}*.jsonl") if session else []
        found = []
        for line in (line for file in files for line in file.read_text(errors="replace").splitlines()):
            try:
                found.append(json.loads(line))
            except ValueError:
                pass  # Its last line is still being written.
        return found

    def answers(self, provider):
        """Everything the model said, and nothing it was told."""
        messages = [r.get("payload", {}) if r.get("type") == "response_item" else r.get("message", {}) for r in self.records(provider)]
        return [part.get("text", "") for m in messages if isinstance(m, dict) and m.get("role") == "assistant"
                for part in m.get("content", []) if isinstance(part, dict) and part.get("type") in ("text", "output_text")]

    def models(self, provider):
        return {model for r in self.records(provider)
                if (model := r.get("payload", {}).get("model") if r.get("type") == "turn_context" else (r.get("message") or {}).get("model"))}

    def answered(self, provider, marker, label):
        """Wait until the model itself said `marker`, and rests again."""
        t, pane = self.t, self.panes[provider]

        def ready():
            if provider == "claude":
                if any(r.get("error") == "authentication_failed" for r in self.records(provider)):
                    t.need(False, "Claude accepts the login (blocked: sign in again)")
                if any(limit in t.text(pane) for limit in ("hit your session limit", "hit your weekly limit")):
                    t.need(False, "The Claude account has usage left (blocked)")
            return any(marker in text for text in self.answers(provider)) and self.node(pane).get("status") == "idle"
        t.wait(ready, label, TURN)

    def history(self, event):
        """What the Queue Inspector lists for a message, oldest first."""
        events = self.graph.rpc(self.source, "graph.queue")["result"]["events"]
        return next(([step["status"] for step in e["transitions"]] for e in events if e["event_id"] == event), [])

    # --- what a person does -------------------------------------------------

    def arrange(self):
        """A source at the left; the agents beside it, all beside each other."""
        t = self.t
        t.say("Setup: a source and a pane for each agent")
        self.source = t.state()["pane"]
        for provider in self.providers:
            self.panes[provider] = t.split(self.source, "split_right")
        for pane in self.panes.values():
            self.graph.rpc(pane, "graph.list")  # Lists the shell's environment before an agent has the keyboard.
        self.graph.node(self.source, inputs=(), name="Source")
        self.graph.ask(self.source, "agent.register", {"name": "Source", "inputs": [], "outputs": [{"id": "send", "name": "Send", "mode": "send"}]})
        t.set_physics(False)
        t.set_tiling(False)
        t.place(self.source, 0, 0, 300, 220)
        for i, pane in enumerate(self.panes.values()):
            t.place(pane, 460 + i * 860, i * 60, 660, 460)
        t.action("Overview")
        t.settle()
        # Zoom until the row of panes is as wide as the window lets it be.
        left, right = t.box(self.source), t.box(pane)
        x, width = left[0], right[0] + right[2] - left[0]
        t.move((x + width / 2, left[1] + left[3] + 60 if len(self.panes) == 1 else right[1] + right[3] + 40))
        t.pinch(1080 / width)
        t.settle()
        middle = t.box(self.source)[0] + 540
        t.pan(t.state()["size"][0] / 2 + 20 - middle, t.state()["size"][1] / 2 - 160 - t.box(self.source)[1], start=t.at)
        t.settle()

    def launch(self, provider):
        """Start the installed agent in the empty folder, with its first prompt."""
        t, pane, marker = self.t, self.panes[provider], f"READY_{provider}_{self.nonce}"
        t.say(f"Start the real {provider.capitalize()}")
        t.type_into(pane, f"~/../bin/start-{provider} 'Reply exactly {marker}'")
        self.answered(provider, marker, f"{provider.capitalize()} answers its first prompt, then rests")
        node = self.node(pane)
        t.check(node.get("provider") == provider, "The graph recognizes it by its process")
        t.check(node.get("session_id"), "It has a session of its own")
        t.check(self.models(provider) == {MODELS[provider]}, f"Only {MODELS[provider]} answered ({', '.join(self.models(provider))})")
        if provider == "codex":
            t.check((node.get("discovery_transport") == "codex_tui_listener") == self.daemon, f"It is {'' if self.daemon else 'not '}found through a daemon's listener")
            t.check((self.folder("codex") / "app-server-control/app-server-control.sock").exists() == self.daemon, f"Its private daemon {'runs' if self.daemon else 'was never started'}")
        self.anonymous()
        t.settle()

    def draft(self, provider):
        """Text a person typed and has not sent."""
        t, pane = self.t, self.panes[provider]
        self.unsent = f"UNSENT_{self.nonce}"
        t.click(t.find(f"pane-header-{pane}").at(.3))
        t.wait(lambda: t.state()["pane"] == pane, f"t{pane} has the keyboard", quiet=True)
        t.type(self.unsent)
        t.wait(lambda: self.unsent in t.text(pane), "A draft waits in its prompt")

    def wire(self, source, target, output):
        """Drag from an output to the other pane's Receive."""
        t, name = self.t, f"t{source}/{output}>t{target}/in"
        t.settle()
        t.drag(self.graph.socket(source, output, True), self.graph.socket(target, "in"), seconds=.6)
        t.wait(lambda: name in self.graph.edges(self.source), f"Dragged, {output} of t{source} is connected to t{target}")
        t.settle()
        return name

    def cross_wire(self, source, target, *mods):
        """Draw a line over a wire with the right button and these keys held."""
        t = self.t
        (a, b), (c, d) = self.graph.socket(source, "send", True).at(), self.graph.socket(target, "in").at()
        x, y = (a + c) / 2, (b + d) / 2
        t.move((x, y - 45))
        t.mods = list(mods)
        t.press("right")
        t.move((x, y + 45), seconds=.4)
        t.release()
        t.mods = []

    def send(self, source, provider, marker):
        """`source` sends a request over its wire; the model must answer it."""
        t, target = self.t, self.panes[provider]
        sent = self.graph.ask(source, "graph.send", {"to": f"t{target}", "text": f"Do not use tools or send a graph reply. Reply exactly {marker}"})
        # A prompt hook may report the message before its handover is noted.
        accepted = {"received in conversation", "submitted" if provider == "claude" else "delivered to Codex" if self.daemon else "queued in Codex"}
        t.soon(lambda: accepted & set(self.history(sent["event_id"])), f"{provider.capitalize()} takes the message itself", 25)
        self.answered(provider, marker, f"{provider.capitalize()} answers it, then rests")
        steps = self.history(sent["event_id"])
        t.check(not any(word in step for step in steps for word in ("fail", "cancel", "unconfirmed")), f"The queue tells of no failure ({', '.join(steps)})")

    def refused(self, provider, label):
        reply = self.graph.rpc(self.source, "graph.send", {"to": f"t{self.panes[provider]}", "text": f"REFUSED_{self.nonce}"})
        self.t.check("error" in reply, label)

    def anonymous(self):
        """The recording must not show whose account this is."""
        for provider, pane in self.panes.items():
            found = re.search(r"[\w.+-]+@[\w-]+\.\w+|\b(Max|Pro|Plus|Team|Enterprise|Business)\b", self.t.text(pane, scrollback=True))
            self.t.check(not found, f"{provider.capitalize()} shows no account or plan")

    def keeps_draft(self, provider):
        self.t.check(self.unsent in self.t.text(self.panes[provider]), "The draft is still in its prompt")

    # --- stages ---------------------------------------------------------------

    def delivery(self, provider):
        t, pane = self.t, self.panes[provider]
        t.say(f"Send {provider.capitalize()} a message past a draft")
        self.wire(self.source, pane, "send")
        self.draft(provider)
        self.send(self.source, provider, f"DELIVERED_{provider}_{self.nonce}")
        self.keeps_draft(provider)
        t.shot(f"delivered-{provider}")

    def reconnect(self, provider):
        t, pane = self.t, self.panes[provider]
        name, session = f"t{self.source}/send>t{pane}/in", self.node(pane)["session_id"]
        t.say("Pause the wire, then cut it")
        t.settle()
        self.cross_wire(self.source, pane, "ctrl", "alt")
        t.wait(lambda: self.graph.edges(self.source)[name]["muted"], "Control-Option-right-drawing over it pauses it")
        self.refused(provider, "A paused wire refuses a message")
        t.settle()
        self.cross_wire(self.source, pane, "ctrl")
        t.wait(lambda: name not in self.graph.edges(self.source), "Control-right-drawing over it cuts it")
        self.refused(provider, "Without a wire a message is refused")
        t.say("Connect them again")
        self.wire(self.source, pane, "send")
        self.send(self.source, provider, f"RECONNECTED_{provider}_{self.nonce}")
        t.check(self.node(pane)["session_id"] == session, "It is the same session")
        t.check(f"REFUSED_{self.nonce}" not in json.dumps(self.records(provider)), "The refused messages never reached it")
        self.keeps_draft(provider)
        self.clear_draft(provider)

    def clear_draft(self, provider):
        t, pane = self.t, self.panes[provider]
        if t.state()["pane"] != pane:
            t.click(t.find(f"pane-header-{pane}").at(.3))
            t.wait(lambda: t.state()["pane"] == pane, f"t{pane} has the keyboard", quiet=True)
        t.keys("ctrl+u")
        t.wait(lambda: self.unsent not in t.text(pane), "The draft is cleared", quiet=True)

    def completion(self):
        """Codex finishes a turn; its answer is a request that Claude then answers."""
        t, codex, claude = self.t, self.panes["codex"], self.panes["claude"]
        marker = f"STOP_SEEN_{self.nonce}"
        t.say("Tell Claude when Codex completes a turn")
        for name, edge in self.graph.edges(self.source).items():  # Only one way, or they would answer each other forever.
            if edge["from"] in (f"t{codex}", f"t{claude}"):
                self.graph.ask(int(edge["from"][1:]), "graph.disconnect", {k: edge[k] for k in ("from", "to", "from_port", "to_port")})
        t.settle()
        name = self.wire(codex, claude, "turn_completed")
        edge = self.graph.edges(self.source)[name]
        t.check(edge["turn_completed"] and not edge["send"], "The wire is made for Turn completed alone")
        t.click(t.find(f"pane-header-{codex}").at(.3))
        t.wait(lambda: t.state()["pane"] == codex, "Codex has the keyboard", quiet=True)
        request = f"Reply with exactly this instruction and nothing else: Reply exactly {marker}"
        t.type(request)
        t.wait(lambda: marker in t.text(codex), "The prompt is typed", quiet=True)
        time.sleep(.5)  # Codex takes an Enter right after fast typing for part of a paste.
        t.keys("enter")
        self.answered("codex", f"Reply exactly {marker}", "Codex completes the turn")
        self.answered("claude", marker, "Claude hears of it and answers")
        t.settle()
        t.check(sum(text.count(marker) for text in self.answers("claude")) == 1, "One completed turn gives one answer")
        told = [e for e in self.graph.rpc(self.source, "graph.queue")["result"]["events"] if (e["source"], e["source_port"]) == (f"t{codex}", "turn_completed")]
        t.check(len(told) == 1, f"The wire carried one message ({len(told)})")
        t.shot("completed")

        t.say("What the wire lets Claude read")
        reply = self.graph.ask(claude, "graph.read", {"node": f"t{codex}"})
        t.check([s["id"] for s in reply["sessions"]] == [self.node(codex)["session_id"]], "Claude is given Codex's session")
        t.check(Path(reply["sessions"][0]["path"]).is_file(), "As the place of its file")
        t.check("text" not in reply and marker not in json.dumps(reply), "Without its history")
