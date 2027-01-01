"""What the screenshots show: three computers, shells and agents.

Nothing here is the person's own. Each computer is a private session server with
an empty home. Its shells run in an offline Podman container (the one of the demo
videos), and its agents are `gft dev node-mock codex` and
`gft dev node-mock claude`, which call no model."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys

from harness import GFT, ROOT

sys.path[:0] = [str(ROOT / "tests/support"), str(ROOT / "videos/shared")]
from demo_container import build_image  # noqa: E402
from e2e_server import PrivateServer  # noqa: E402

PODMAN = ["podman"]
IMAGE = "localhost/graffitty-effects:4"
COMPUTERS = [
    # Folder, what the app shows, its system, and the address on its card. Then
    # its battery, processor and graphics in percent, and its memory in GB.
    ("mac", "MacBook", "macos", "macbook.local:7183", (86, 12, 4, 14, 36)),
    ("pc", "Windows PC", "windows", "windows-pc.local:7183", (None, 34, 21, 18, 64)),
    ("linux", "Linux server", "linux", "linux-server.local:7183", (None, 8, 0, 41, 256)),
]
FILES = {
    "index.html": "<!doctype html>\n<title>Sunrise Coffee</title>\n<h1>Good morning.</h1>\n",
    "style.css": "body { background: #fff4e6; }\n",
    "server.py": "from http.server import test\n\ntest(port=8000)\n",
    "tests/test_menu.py": "def test_menu():\n    assert True\n",
}
ZSHRC = r"""
HISTFILE=/dev/null
PROMPT='%F{cyan}%~%f $ '
PROMPT_EOL_MARK=''
unsetopt PROMPT_SP
export TERM=xterm-ghostty GIT_PAGER=cat LS_COLORS='di=1;34'
alias ls='ls --color=auto'
source /opt/fast-syntax-highlighting/fast-syntax-highlighting.plugin.zsh
# The container has no Python: this says what `python3 server.py` would.
python3() { print 'Serving HTTP on 0.0.0.0 port 8000 ...'; sleep infinity; }
source /stage/integration.sh
printf '\033[2J\033[H'
"""


class Container:
    """The computer the visible shells run on."""
    def __init__(self, folder):
        self.name = f"graffitty-store-{os.getpid()}"
        self.folder = folder / "stage"
        (self.folder / "agents").mkdir(parents=True)
        (self.folder / ".zshrc").write_text(ZSHRC)
        (self.folder / "integration.sh").write_bytes((ROOT / "apps/server/shell-integration/integration.sh").read_bytes())
        for name, text in FILES.items():
            path = self.folder / "website" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        # The server starts this in every pane. It keeps the pane's own access for the
        # script, and shows an agent instead of a shell where one was asked for.
        shell = self.folder / "shell"
        shell.write_text(f"""#!/bin/sh
home=${{XDG_STATE_HOME%/state}}
mv "$home/next" "$home/next-$GRAFFITTY_PANE" 2>/dev/null
env | grep '^GRAFFITTY_' > "$home/env-$GRAFFITTY_PANE.new" && mv "$home/env-$GRAFFITTY_PANE.new" "$home/env-$GRAFFITTY_PANE"
# An agent runs here, outside the container. `Computer.next` leaves its command.
if [ -f "$home/next-$GRAFFITTY_PANE" ]; then . "$home/next-$GRAFFITTY_PANE"; fi
# Podman finds its machine from the real home; the server has an empty one.
exec env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME -u XDG_CACHE_HOME HOME={shlex.quote(str(Path.home()))} {shlex.join(PODMAN)} exec -it -e ZDOTDIR=/stage -e GRAFFITTY_PANE -w /home/demo/website {self.name} runuser -u demo -- /bin/zsh -d -i
""")
        shell.chmod(0o755)
        self.shell = str(shell)

    def __enter__(self):
        if subprocess.run([*PODMAN, "info"], capture_output=True).returncode:
            raise SystemExit("Podman is not running: `podman machine init` once, then `podman machine start`")
        if subprocess.run([*PODMAN, "image", "exists", IMAGE]).returncode:
            build_image(PODMAN, IMAGE)
        self.podman("run", "-d", "--rm", "--name", self.name, "--hostname", "demo", "--network=none", "--volume", f"{self.folder}:/stage", IMAGE)
        self.podman("exec", self.name, "sh", "-ec", "useradd -m demo; cp -R /stage/website /home/demo/website; chown -R demo /home/demo")
        return self

    def __exit__(self, *_):
        subprocess.run([*PODMAN, "rm", "-f", "-t", "0", self.name], capture_output=True)

    @staticmethod
    def podman(*args):
        done = subprocess.run([*PODMAN, *args], capture_output=True, text=True, timeout=120)
        if done.returncode:
            raise RuntimeError(f"podman {args[0]}: {done.stderr.strip()}")


class Computer:
    """One private server. The first belongs to the `Test` itself."""
    def __init__(self, t, index, shell):
        self.t, self.index = t, index
        self.folder, self.name, self.system, self.address, usage = COMPUTERS[index]
        battery, cpu, gpu, used, memory = usage
        self.usage = {"system_battery_percent": battery, "system_ac_power": battery is None, "system_cpu_percent": cpu, "system_gpu_percent": gpu,
                      "system_memory_used": used << 30, "system_memory_total": memory << 30}
        self.own = index > 0
        self.home = t.home / self.folder if self.own else t.home
        if self.own:
            self.home.mkdir()
            env = dict(t.env, **{f"XDG_{kind}_HOME": str(self.home / kind.lower()) for kind in ("CONFIG", "STATE", "DATA", "CACHE")})
            self.server = PrivateServer(env, self.home / "s", shell, listen="127.0.0.1:0").__enter__()
        else:
            self.server = t.server
        remote = json.loads(self.server.descriptor.read_text())["remote"]
        self.url, self.token = remote["url"], remote["token"]

    def start(self, name="website", command=None):
        """A session with one terminal, which starts with `command`."""
        if command:
            self.next(command)
        env = {**self.server.env, "GRAFFITTY_SERVER_DESCRIPTOR": str(self.server.descriptor)}
        done = subprocess.run([str(GFT), "session", "new", "-d", "-s", name], env=env, capture_output=True, text=True, timeout=30)
        if done.returncode:
            raise RuntimeError(f"gft session new: {done.stderr.strip() or done.stdout.strip()}")

    def close(self):
        if self.own:
            self.server.__exit__(None, None, None)

    def env(self, pane):
        """The access of one of its panes."""
        path = self.home / f"env-{pane}"
        self.t.wait(path.is_file, f"{self.name}: pane {pane} starts", 30, quiet=True)
        lines = (line.split("=", 1) for line in path.read_text().splitlines())
        return {**self.t.env, **{k: v for k, v in lines}}

    def gft(self, pane, *args):
        done = subprocess.run([str(GFT), *map(str, args)], env=self.env(pane), capture_output=True, text=True, timeout=30)
        if done.returncode:
            raise RuntimeError(f"gft {' '.join(map(str, args))}: {done.stderr.strip() or done.stdout.strip()}")
        return done.stdout

    def next(self, command):
        """The next new pane starts with this command."""
        (self.home / "next").write_text(f"exec {shlex.join(command)}\n")

    def run(self, pane, name, command, *place):
        """A pane beside `pane` that starts with `command`; returns its ID."""
        self.next(command)
        made = json.loads(self.gft(pane, "pane", "run", "--name", name, *place))["result"]["pane"]
        self.env(made)
        return made


def agent(stage, name, provider, prompt, response, steps=()):
    """A scripted agent: the command that starts it with its prompt."""
    model = {"codex": "GPT-6-Astra medium", "claude": "Opus 5.6"}[provider]
    script = stage.folder / "agents" / f"{name}.json"
    script.write_text(json.dumps({
        "directory": "~/website", "model": model, "tip": "", "char_ms": 0, "think_ms": 100,
        "completion": {"elapsed_ms": 42000, "completed_at": "9:41 AM"},
        "turns": [{"steps": [{"ms": 100, **step} for step in steps], "response": response}]}))
    return [str(GFT), "dev", "node-mock", provider, "--config", str(script), "--title", name, "--prompt", prompt]
