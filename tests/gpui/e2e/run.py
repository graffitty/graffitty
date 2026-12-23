#!/usr/bin/env python3
# /// script
# dependencies = ["pillow>=11"]
# ///
"""Run GPUI end-to-end cases with no visible window, and build a report page.

    mise run gpui:e2e                          # every case
    mise run gpui:e2e tabs-and-panes           # a suite
    mise run gpui:e2e fit-to-pane tab-reorder  # cases by name

You can keep working while it runs. Open `build/gpui-e2e/index.html` for the
videos, screenshots and each check. Editing a case needs no rebuild; run
`mise run gpui:e2e:build` after changing the app.

Found an app bug? Keep the failing run for the report's Before/after tab, then
fix the app and run the case again:

    mise run gpui:e2e fit-to-pane --save-before "Fit left the pane off centre"
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import html
import json
import os
import re
import shutil
import signal
from pathlib import Path
import subprocess
import sys
import threading
import time
import traceback
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
CASES, SPECS = HERE / "cases", ROOT / "tests/gpui/e2e/specs"
OUTPUT = ROOT / "build/gpui-e2e"
WINDOWS = "windows"  # Its cases run on a Windows PC: see windows.py.
PHONE = "android-runtime"  # Its cases run the Android app on a private emulator, or on a phone with --adb.
CONNECTED = "android-phone"  # Where the results of a connected phone go.
LIVE = "live.jpg"  # The newest picture of a case that runs, for the report.
MARK = {"pass": "✓", "fail": "✗", "running": "…"}


def discover(names):
    found = sorted(p for p in CASES.glob("*/*.py") if not p.name.startswith("_"))
    if not names:
        return found
    known = {n for p in found for n in (p.parent.name, p.stem, f"{p.parent.name}/{p.stem}")}
    if missing := [n for n in names if n not in known]:
        sys.exit("No GPUI case or suite named: " + ", ".join(missing))
    return [p for p in found if {p.parent.name, p.stem, f"{p.parent.name}/{p.stem}"} & set(names)]


def key_of(path):
    suite = path.parent.name
    return f"{CONNECTED if suite == PHONE and os.environ.get('GRAFFITTY_E2E_ADB') else suite}/{path.stem}"


def goal(key):
    key = key.replace(CONNECTED + "/", PHONE + "/")
    spec = SPECS / f"{key}.toml"
    return tomllib.loads(spec.read_text())["goal"] if spec.is_file() else ""


def clear(folder):
    folder.mkdir(parents=True, exist_ok=True)
    for old in folder.iterdir():
        if old.is_file():
            old.unlink()


def run_here(path, folder, video):
    """Run one case in this process and write its result."""
    import runpy
    sys.path[:0] = [str(HERE), str(path.parent), *([str(CASES / "android-simulated")] if path.parent.name == PHONE else [])]  # _touch.py
    if path.parent.name == PHONE:
        from phone import Phone as Test
    else:
        from harness import Test
    case = runpy.run_path(str(path))
    started = time.monotonic()
    test = Test(path.stem, folder, video, **case.get("SETUP", {}))
    try:
        with test:
            case["play"](test)
    except Exception as error:  # noqa: BLE001 - a setup failure is a result too
        traceback.print_exc()
        test.checks.append((False, f"{type(error).__name__}: {error}"))
    result = {"status": "pass" if test.passed else "fail", "checks": test.checks, "steps": test.steps,
              "shots": test.shots, "events": test.events, "seconds": round(time.monotonic() - started, 1),
              "blocked": getattr(test, "blocked", [])}
    (folder / "result.json").write_text(json.dumps(result, indent=1))
    return 0 if test.passed else 1


def end_with_runner():
    """A stopped case, or one whose runner is gone, still closes its app and server."""
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("Stopped"))

    def watch(runner):
        while os.getppid() == runner:
            time.sleep(1)
        os.kill(os.getpid(), signal.SIGTERM)
    threading.Thread(target=watch, args=(os.getppid(),), daemon=True).start()


def run_case(path, args):
    if path.parent.name != PHONE:
        return run_one(path, args)
    # An emulator runs one case at a time, also between runs.
    import fcntl
    folder = ROOT / "build/gpui-e2e-android"
    folder.mkdir(parents=True, exist_ok=True)
    if os.environ.get("GRAFFITTY_E2E_ADB"):
        with (folder / "connected-phone.lock").open("w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            return run_one(path, args)
    own = os.environ.get("GRAFFITTY_E2E_PHONE")
    ports = [own] if own else [str(5580 + 2 * n) for n in range(args.phones)]
    while True:
        for port in ports:
            with (folder / f"{port}.lock").open("w") as held:
                try:
                    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    continue
                return run_one(path, args, {**os.environ, "GRAFFITTY_E2E_PHONE": port})
        time.sleep(.5)


def run_one(path, args, env=None):
    key = key_of(path)
    folder = OUTPUT / key
    clear(folder)
    command = [sys.executable, str(Path(__file__)), "--one", str(path), *(["--no-video"] if args.no_video else [])]
    # A long case sets its own limit: `TIMEOUT = 400`.
    own = re.search(r"^TIMEOUT = (\d+)$", path.read_text(), re.M)
    limit = max(args.timeout, int(own[1])) if own else args.timeout
    if args.adb:
        limit *= 4  # Each question to a wireless phone can take a third of a second.
    with (folder / "run.log").open("w") as log:
        try:
            case = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, env=env)
            try:
                case.wait(limit)
            except subprocess.TimeoutExpired:
                case.terminate()  # It closes its app and server first.
                try:
                    case.wait(30)
                except subprocess.TimeoutExpired:
                    case.kill()
                raise
            result = json.loads((folder / "result.json").read_text())
        except subprocess.TimeoutExpired:
            result = {"status": "fail", "checks": [[False, f"Stopped after {limit} s"]], "seconds": limit}
        except (OSError, ValueError):
            result = {"status": "fail", "checks": [[False, "The case ended without a result; see run.log"]], "seconds": 0}
    result["at"] = time.strftime("%Y-%m-%d %H:%M")
    (folder / "result.json").write_text(json.dumps(result, indent=1))
    return key, result


STYLE = """body{font:14px -apple-system,system-ui,sans-serif;background:#111418;color:#dde3ea;margin:24px;max-width:1700px}
a{color:#8fc1ff}h1{margin:0 0 4px}h2{margin:28px 0 10px;border-bottom:1px solid #2a313a;padding-bottom:6px}
.bar{display:flex;height:10px;border-radius:5px;overflow:hidden;background:#2a313a;margin:12px 0;max-width:640px}
.bar i{display:block}.pass i,i.pass{background:#3fb950}i.fail{background:#f85149}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(420px,100%),1fr));gap:16px}
.card{background:#1a1f26;border:1px solid #2a313a;border-top:3px solid #6e7681;border-radius:8px;padding:12px}
.card.pass{border-top-color:#3fb950}.card.fail{border-top-color:#f85149}video{width:100%;border-radius:4px;background:#000}
h3{margin:8px 0 4px}p{margin:4px 0}.meta{color:#9aa4af;font-size:12px}.why{color:#f0a8a3}
ul{list-style:none;padding:0;margin:6px 0}li.pass::before{content:'✓ ';color:#3fb950}li.fail::before{content:'✗ ';color:#f85149}
nav{display:flex;gap:16px;margin-bottom:18px;font-weight:600}
.pair{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(420px,100%),1fr));gap:16px}
#before-after{display:none}#before-after:target{display:block}#before-after:target~#results{display:none}
.why{font-size:15px}.bad{color:#ff7b72}li.step{margin-top:8px;font-weight:600;color:#c9d6e4}img{width:100%;border-radius:4px}
button{background:#25384d;color:#cfe5ff;border:0;border-radius:4px;padding:2px 8px;cursor:pointer}
#new{position:fixed;right:20px;top:16px;z-index:2;padding:10px 16px;font-weight:600;background:#1f6feb;color:#fff}
summary{cursor:pointer;color:#8fc1ff;padding:4px 0}"""


def save_before(key, why):
    """Keep a failing run as the "before" of an app fix, with its cause."""
    folder, kept = OUTPUT / key, OUTPUT / "before" / key
    result = folder / "result.json"
    if not result.is_file() or json.loads(result.read_text())["status"] != "fail":
        sys.exit(f"{key} has no failing run to keep")
    if kept.exists():
        sys.exit(f"{key} already has a before: {kept}")
    shutil.copytree(folder, kept)
    data = json.loads(result.read_text())
    data.update(why=why, at=time.strftime("%Y-%m-%d %H:%M"))
    (kept / "result.json").write_text(json.dumps(data, indent=1))


def befores():
    root = OUTPUT / "before"
    return {f"{p.parent.parent.name}/{p.parent.name}": json.loads(p.read_text()) for p in sorted(root.glob("*/*/result.json"))}


def live_page(stop):
    """Tell an open report what runs now, twice a second. A page from a file
    may load a script but not fetch data."""
    while True:
        now = time.time()
        keys = []
        for picture in OUTPUT.glob(f"*/*/{LIVE}"):
            try:
                if now - picture.stat().st_mtime < 6:
                    keys.append(f"{picture.parent.parent.name}/{picture.parent.name}")
            except OSError:
                pass  # The case just ended.
        done = sorted(p.stat().st_mtime_ns for p in OUTPUT.glob("*/*/result.json"))
        page = OUTPUT / f"live.{os.getpid()}.tmp"
        page.write_text(f"live({json.dumps(sorted(keys))}, {json.dumps(str(done[-1]) if done else '')})")
        page.replace(OUTPUT / "live.js")
        if stop.wait(.5):
            return


def events_of(at, r):
    """The steps and checks of a run in order: (video second, ok, text)."""
    if "events" in r:
        return r["events"]
    marks = {"  · ": None, "  ✓ ": True, "  ✗ ": False}  # A run from before results had them.
    log = OUTPUT / at / "run.log"
    return [(None, marks[line[:4]], line[4:]) for line in log.read_text(errors="replace").splitlines() if line[:4] in marks] if log.is_file() else []


# The page never reloads by itself: a reload would stop the video being watched.
SCRIPT = """let shown=null;
function live(keys,stamp){const box=document.getElementById('live');
if(shown===null)shown=stamp;document.getElementById('new').hidden=shown===stamp;
box.parentElement.hidden=!keys.length;
for(const old of [...box.children])if(!keys.includes(old.dataset.key))old.remove();
for(const key of keys){let card=[...box.children].find(c=>c.dataset.key===key);
if(!card){card=document.createElement('div');card.className='card';card.dataset.key=key;
card.append(document.createElement('img'),Object.assign(document.createElement('h3'),{textContent:'… '+key}));box.append(card)}
const next=new Image();next.onload=()=>{card.firstChild.src=next.src};next.src=key+'/live.jpg?'+Date.now()}}
setInterval(()=>{const s=document.createElement('script');s.src='live.js?'+Date.now();s.onload=s.onerror=()=>s.remove();document.head.append(s)},700);
document.addEventListener('click',e=>{const at=e.target.dataset?.at;if(at===undefined)return;
const v=e.target.closest('.card').querySelector('video');if(v){v.currentTime=Math.max(0,at-2);v.play();v.scrollIntoView({block:'center',behavior:'smooth'})}})"""


def report(results, total, running):
    text = html.escape
    count = {s: sum(r["status"] == s for r in results.values()) for s in ("pass", "fail")}
    body = [f"<h1>GPUI tests</h1><p>{count['pass']} passed, {count['fail']} failed, {total - sum(count.values())} left"
            + (" (running)" if running else "") + "</p>",
            f"<div class=bar><i class=pass style='width:{100 * count['pass'] / max(total, 1)}%'></i>"
            f"<i class=fail style='width:{100 * count['fail'] / max(total, 1)}%'></i></div>"]
    def card(key, r, at=None, label=""):
        at = at or key
        # The picture before it plays: the first failure, or else the end.
        still = next((e[0] for e in r.get("events", []) if e[1] is False and e[0]), max(1, r["seconds"] - 4))
        media = f"<video src='{at}/video.mp4#t={still}' controls muted playsinline preload=metadata></video>" if (OUTPUT / at / "video.mp4").exists() else ""
        events, step, failures, checks = events_of(at, r), "", [], []
        if not any(ok is False for _, ok, _ in events):  # The runner stopped the case itself.
            events = [*events, *((None, False, m) for ok, m in r["checks"] if not ok)]
        for second, ok, message in events:
            jump = f" <button data-at={second}>▶ {int(second // 60)}:{int(second % 60):02}</button>" if second is not None and media else ""
            if ok is None:
                step = message
                checks.append(f"<li class=step>{text(message)}{jump}</li>")
            else:
                checks.append(f"<li class={'pass' if ok else 'fail'}>{text(message)}{'' if ok else jump}</li>")
            if ok is False:
                failures.append(f"<p class=why><b>{text(step or 'Start')}</b> → <b class=bad>FAIL</b>: {text(message)}{jump}</p>")
        failed = failures[0] if failures else ""
        if len(failures) > 1:
            failed += f"<details><summary>{len(failures) - 1} more after it</summary>{''.join(failures[1:])}</details>"
        shots = " ".join(f"<a href='{at}/{s}'>{s[:-4]}</a>" for s in r.get("shots", []))
        return (f"<div class='card {r['status']}'>{media}<h3>{MARK[r['status']]} {label}{text(key.split('/')[1])}</h3>"
                f"{failed}<p>{text(goal(key))}</p><p class=meta>{r['seconds']} s · {r['at']} · {shots} · <a href='{at}/run.log'>log</a></p>"
                f"<details><summary>{len(r['checks'])} checks</summary><ul>{''.join(checks)}</ul></details></div>")
    failing = {k: r for k, r in results.items() if r["status"] == "fail"}
    if failing:
        body.append("<h2>Failed</h2><div class=grid>" + "".join(card(k, r) for k, r in sorted(failing.items())) + "</div>")
    for suite in sorted({k.split("/")[0] for k, r in results.items() if r["status"] == "pass"}):
        body.append(f"<h2>{text(suite)}</h2><div class=grid>" + "".join(
            card(k, r) for k, r in sorted(results.items()) if k.startswith(suite + "/") and r["status"] == "pass") + "</div>")
    unported = sorted(k for p in SPECS.glob("*/*.toml") if not (CASES / (k := f"{p.parent.name}/{p.stem}")).with_suffix(".py").is_file())
    if unported:
        body.append(f"<h2>Without a script ({len(unported)})</h2><details><summary>Show the list</summary><ul>"
                    + "".join(f"<li><b>{text(k)}</b>: {text(goal(k))}</li>" for k in unported) + "</ul></details>")
    before, pairs = befores(), []
    for key, old in before.items():
        new = results.get(key)
        after = card(key, new, label="After: ") if new else "<div class=card><h3>… After: not run yet</h3></div>"
        pairs.append(f"<h2>{text(key)}</h2><p>{text(old['why'])}</p><div class=pair>{card(key, old, 'before/' + key, 'Before: ')}{after}</div>")
    fixed = sum(results.get(k, {}).get("status") == "pass" for k in before)
    tabs = (f"<nav><a href='#results'>Results</a><a href='#before-after'>Before/after ({fixed} of {len(before)} fixed)</a></nav>")
    pairs = "".join(pairs) or "<p>No app bug has been recorded.</p>"
    body = [tabs, f"<section id=before-after><h1>Before/after</h1><p>Each app bug the tests found, and the same test after the fix.</p>{pairs}</section>",
            "<section id=results>", *body, "</section>"]
    now = ("<button id=new hidden onclick='location.reload()'>New results: reload</button>"
           "<section hidden><h2>Running now</h2><div class=grid id=live></div></section>")
    page = OUTPUT / f"index.{os.getpid()}.tmp"
    page.write_text(
        f"<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>"
        f"<title>GPUI tests</title><style>{STYLE}</style>{now}{''.join(body)}<script>{SCRIPT}</script>")
    page.replace(OUTPUT / "index.html")


def refresh(running=False, paths=()):
    """Write the report again. Every finished case has its own file, so runs at
    the same time can share it."""
    every = {f"{p.parent.name}/{p.stem}" for p in discover([])}
    every |= {f"{CONNECTED}/{p.parent.name}" for p in (OUTPUT / CONNECTED).glob("*/result.json")} | {key_of(p) for p in paths}
    done = {k: json.loads(f.read_text()) for k in every if (f := OUTPUT / k / "result.json").is_file()}
    report({k: r for k, r in done.items() if "at" in r}, len(every), running)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("names", nargs="*", help="Suites or cases")
    parser.add_argument("--jobs", type=int, default=1 if sys.platform == "win32" else 3, help="Cases at once")
    parser.add_argument("--phones", type=int, default=2, help="Private Android emulators at once (4 GB of memory each)")
    parser.add_argument("--adb", metavar="SERIAL", help="Run the Android cases on this connected phone (see `adb devices`)")
    parser.add_argument("--no-video", action="store_true", help="Skip recordings")
    parser.add_argument("--timeout", type=int, default=240, help="Seconds per case")
    parser.add_argument("--list", action="store_true", help="List cases")
    parser.add_argument("--save-before", metavar="WHY", help="Keep the named case's failing run as its before")
    parser.add_argument("--one", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if sys.platform not in ("darwin", "win32"):
        sys.exit("The windowless test app runs on macOS and Windows only")
    if args.adb:
        os.environ["GRAFFITTY_E2E_ADB"] = args.adb  # The cases' own processes read it.
    if args.one:
        path = args.one.resolve()
        if sys.platform == "win32":
            import private_windows
            if not private_windows.hidden():
                normal = bool(re.search(r"^NORMAL_USER = True$", path.read_text("utf-8"), re.M))
                sys.exit(private_windows.run_hidden([sys.executable, *sys.argv], normal))
        end_with_runner()
        sys.exit(run_here(path, OUTPUT / key_of(path), not args.no_video))
    paths = discover(args.names)
    if args.adb:
        paths = [p for p in paths if p.parent.name == PHONE]
        for path in list(paths):
            if why := re.search(r'^EMULATOR_ONLY = "(.+)"$', path.read_text(), re.M):
                print(f"- {path.stem} needs the emulator: {why[1]}", flush=True)
                paths.remove(path)
    if args.save_before:
        if len(args.names) != 1 or len(paths) != 1:
            sys.exit("--save-before takes one case")
        return save_before(key_of(paths[0]), args.save_before)
    if args.list:
        return print("\n".join(f"{p.parent.name}/{p.stem}" for p in paths))
    elsewhere = [p for p in paths if (p.parent.name == WINDOWS) != (sys.platform == "win32")]
    paths = [p for p in paths if p not in elsewhere]
    if elsewhere and (args.names or sys.platform != "win32"):
        print("Not here: " + (f"{len(elsewhere)} Windows cases. Run them with tests/gpui/e2e/windows.py" if sys.platform != "win32"
                              else "only the Windows cases run on Windows"), flush=True)
    OUTPUT.mkdir(parents=True, exist_ok=True)
    refresh(True, paths)
    stop = threading.Event()
    live = threading.Thread(target=live_page, args=(stop,))
    live.start()
    failed = []
    with ThreadPoolExecutor(max(1, args.jobs)) as pool:
        for key, result in pool.map(lambda p: run_case(p, args), paths):
            print(f"{MARK[result['status']]} {key} ({result['seconds']} s)", flush=True)
            for ok, message in result["checks"]:
                if not ok:
                    print(f"    ✗ {message}", flush=True)
            if result["status"] != "pass":
                failed.append(key)
            refresh(True, paths)
    refresh(False, paths)
    stop.set()
    live.join()
    print(f"\n{len(paths) - len(failed)} passed, {len(failed)} failed. Report: {OUTPUT / 'index.html'}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
