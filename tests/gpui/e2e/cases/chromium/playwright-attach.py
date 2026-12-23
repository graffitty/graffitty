"""The published Playwright package, run by Node and then Bun, drives the page
shown in a pane: the same page, its state kept, and its pictures go on in the
window. No public browser port is opened.

It needs Playwright itself: `npm ci` in ts/packages/playwright, or
PLAYWRIGHT_MODULES set to a node_modules folder with playwright-core. The
package's own tests/e2e.py covers rights, locators and the test fixture without a window.

GPUI only: it has no shared scenario."""
import os
import shutil
import subprocess
from pathlib import Path

from _page import Browser, serve

from harness import address

PACKAGE = Path(__file__).parents[5] / "ts/packages/playwright"
SETUP = {"client": '[effects]\nprofile = "off"\n'}
PAGE = "<!doctype html><title>Shared</title><style>body{margin:0;background:#f020c0}</style><button id=b onclick=\"trusted=event.isTrusted\">Go</button><script>proof='kept';count=0</script>"
CLIENT = """
import { attach } from "@graffitty/playwright";
const { page, detach } = await attach();
if (await page.evaluate(() => window.proof) !== "kept") throw new Error("another page");
await page.getByRole("button", { name: "Go" }).click();
if (!await page.evaluate(() => window.trusted)) throw new Error("not a real click");
await page.evaluate(color => { window.count++; document.body.style.background = color; }, process.argv[2]);
console.log("COUNT", await page.evaluate(() => window.count));
await detach();
"""


def package(t):
    """The package as it is published, beside Playwright, in the case's folder."""
    found = next((p for p in (Path(os.environ.get("PLAYWRIGHT_MODULES", "/none")), PACKAGE / "node_modules") if (p / "playwright-core").is_dir()), None)
    t.need(found, "Playwright is available (npm ci in ts/packages/playwright, or PLAYWRIGHT_MODULES)")
    root = t.home / "client"
    ours = root / "node_modules/@graffitty/playwright"
    (ours / "dist").mkdir(parents=True)
    shutil.copy(PACKAGE / "package.json", ours)
    (root / "node_modules/playwright-core").symlink_to(found / "playwright-core")
    built = subprocess.run(["bun", "build", str(PACKAGE / "src/index.ts"), "--target=node", "--external=playwright-core", f"--outfile={ours}/dist/index.js"],
                           capture_output=True, text=True, timeout=60)
    t.need(built.returncode == 0, f"The package builds {built.stderr[-300:]}")
    (root / "client.mjs").write_text(CLIENT)
    return root


def play(t):
    for runtime in ("node", "bun"):
        t.need(shutil.which(runtime), f"{runtime} is installed")
    root, owner = package(t), t.state()["pane"]
    t.gft("pane", "list")
    env = {**t.pane_env}
    browser = Browser.open(t, owner, serve(t, shared=PAGE) + "/shared.html")
    env["GRAFFITTY_CHROMIUM"] = address(browser.pane)
    pid, pages = browser.host()["pid"], [p["id"] for p in browser.pages()] if "id" in browser.page() else len(browser.pages())

    def shows(color):
        x, y, w, h = browser.content()
        seen = t.pixels(t.capture(draw=True), (x + w * .6, y + h * .6, 4, 4)).getpixel((2, 2))
        return max(abs(a - int(color[i:i + 2], 16)) for a, i in zip(seen, (1, 3, 5))) < 24
    t.wait(lambda: shows("#f020c0"), "The window shows the page")
    for count, (runtime, color) in enumerate((("node", "#20e0e0"), ("bun", "#f0d020")), 1):
        t.say(f"Drive it with {runtime}")
        done = subprocess.run([runtime, "client.mjs", color], cwd=root, env=env, capture_output=True, text=True, timeout=60)
        t.check(done.returncode == 0 and f"COUNT {count}" in done.stdout, f"{runtime} works on the same page, with its state kept {(done.stdout + done.stderr)[-400:].strip()!r}")
        t.wait(lambda: shows(color), "The window shows what it changed")
        t.shot(runtime)
    now = [p["id"] for p in browser.pages()] if "id" in browser.page() else len(browser.pages())
    t.check(browser.host()["pid"] == pid and now == pages, "Chromium and its page are the same")
    t.check(not list(t.home.rglob("DevToolsActivePort")), "Chromium wrote no public port")
    listening = subprocess.run(["lsof", "-nP", "-a", "-p", str(pid), "-iTCP", "-sTCP:LISTEN"], capture_output=True, text=True).stdout
    t.check(not listening, "And listens on none")
