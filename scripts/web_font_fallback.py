"""Checks web font fallback end to end: lumina-ui's form demo, built against
this checkout, in headless Chrome, with Google Fonts cut off and restored.

    python3 scripts/web_font_fallback.py [--offline SECONDS]

1. Builds a sibling tree under target/web-font-fallback/: `lumina` links to
   this checkout and `fontdf` to ../fontdf; lumina-ui and lumina-devtools are
   `git archive` snapshots of their checkouts' HEAD, real directories, so the
   `../lumina` inside them resolves to the link. No sibling is repointed.
2. Serves lumina-ui's examples/form_demo_web from it with `trunk serve`.
3. Opens it in headless Chrome and, over the DevTools protocol, wraps the
   page's `fetch` before it loads, so requests to Google Fonts fail as if
   offline until the script lets them through, and wraps
   `requestAnimationFrame` to log frames.
4. Types 你好 into the first text field as an IME commit (the desktop web
   text driver reads composition events; a bare `Input.insertText` never
   reaches it), blurs it, waits `--offline` seconds (default 18; 0 never
   blocks), then lets fonts through.
5. Checks that the family CSS was retried on the engine's schedule while
   offline (1, 2, 4, 8 s ..., each within 250 ms) and that the CSS and its
   slice loaded once fonts got through. Prints the font requests and the
   frames drawn while idle, and saves screenshots to
   target/web-font-fallback/out/ — 2_loaded.png should show 你好 whole.

Needs trunk, the wasm32-unknown-unknown target, Chrome (LUMINA_CHROME names
the binary), and network access to Google Fonts. Exits 1 when a check fails.
"""
import argparse
import base64
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

from android_cdp import Cdp, fmt

ROOT = Path(__file__).resolve().parent.parent
SIBLINGS = ROOT.parent
WORK = ROOT / "target" / "web-font-fallback"
SERVE_PORT = 8089
CDP_PORT = 9333
VIEWPORT = (900, 600)

# The engine's retry schedule (`FIRST_RETRY_DELAY` doubling to
# `MAX_RETRY_DELAY`, src/text/fallback/mod.rs), and the slack allowed for
# timer and frame latency.
FIRST_RETRY_MS = 1000
MAX_RETRY_MS = 30000
GAP_TOLERANCE_MS = 250

# From letting fonts through: the next retry is at most `MAX_RETRY_MS` away,
# then the CSS and its slice have to download.
LANDING_TIMEOUT_S = MAX_RETRY_MS / 1000 + 15
# The blur click sets off frames of its own (about 1.3 s of them in the form
# demo); idle frames are counted from this long after it.
BLUR_SETTLE_MS = 2000
BUILD_TIMEOUT_S = 900

HOOK = """(() => {
  window.__fontFetches = [];
  window.__blockFonts = %s;
  window.__frames = [];
  const raf = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = (cb) => raf((ts) => { window.__frames.push(ts); cb(ts); });
  const realFetch = window.fetch.bind(window);
  window.fetch = (input, init) => {
    const url = typeof input === 'string' ? input : input.url;
    if (!/fonts\\.(googleapis|gstatic)\\.com/.test(url)) return realFetch(input, init);
    const rec = { url, at: performance.now(), blocked: window.__blockFonts };
    window.__fontFetches.push(rec);
    if (window.__blockFonts) return Promise.reject(new TypeError('offline (web_font_fallback.py)'));
    return realFetch(input, init).then(
      (r) => { rec.status = r.status; return r; },
      (e) => { rec.error = String(e); throw e; });
  };
})();"""


def sibling_tree():
    tree = WORK / "siblings"
    tree.mkdir(parents=True, exist_ok=True)
    link(tree / "lumina", ROOT)
    link(tree / "fontdf", SIBLINGS / "fontdf")
    for repo in ("lumina-ui", "lumina-devtools"):
        snapshot(SIBLINGS / repo, tree / repo)
    return tree


def link(path, target):
    if path.is_symlink():
        if path.resolve() == target.resolve():
            return
        path.unlink()
    path.symlink_to(target)


def snapshot(repo, dest):
    # Archived files carry the commit's time, so an unchanged HEAD stays
    # fresh for cargo across runs.
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir()
    archive = subprocess.run(["git", "-C", str(repo), "archive", "HEAD"],
                             check=True, capture_output=True).stdout
    subprocess.run(["tar", "-x", "-C", str(dest)], input=archive, check=True)


def serve(demo):
    log_path = WORK / "trunk.log"
    env = dict(os.environ, CARGO_TARGET_DIR=str(WORK / "cargo-target"))
    if sys.platform == "darwin":
        # /usr/bin/python3 is an xcrun shim that exports SDKROOT for the
        # Command Line Tools' SDK, which the selected Xcode's linker may not
        # read; build scripts would then fail to link. The shell set none.
        env.pop("SDKROOT", None)

    def log_tail():
        lines = log_path.read_text(errors="replace").splitlines()
        return f"the end of {log_path}:\n" + "\n".join(lines[-25:])

    # `trunk serve` starts listening even when its build fails, so the build
    # runs first, where a failure has an exit status.
    with open(log_path, "w") as log:
        try:
            built = subprocess.run(["trunk", "build", "--release"], cwd=demo, env=env,
                                   stdout=log, stderr=subprocess.STDOUT, timeout=BUILD_TIMEOUT_S)
        except subprocess.TimeoutExpired:
            sys.exit(f"the demo did not build within {BUILD_TIMEOUT_S} s; " + log_tail())
    if built.returncode != 0:
        sys.exit("the demo did not build; " + log_tail())

    with open(log_path, "a") as log:
        trunk = subprocess.Popen(
            ["trunk", "serve", "--release", "--address", "127.0.0.1",
             "--port", str(SERVE_PORT), "--no-autoreload"],
            cwd=demo, env=env, stdout=log, stderr=subprocess.STDOUT)
    for _ in range(600):
        if "server listening" in log_path.read_text(errors="replace"):
            return trunk
        if trunk.poll() is not None:
            break
        time.sleep(0.5)
    trunk.kill()
    sys.exit("trunk did not serve the demo; " + log_tail())


def chrome_binary():
    named = os.environ.get("LUMINA_CHROME")
    candidates = [named] if named else [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "google-chrome", "google-chrome-stable", "chromium", "chromium-browser",
    ]
    for candidate in candidates:
        found = shutil.which(candidate) or (candidate if Path(candidate).is_file() else None)
        if found:
            return found
    sys.exit("no Chrome found; set LUMINA_CHROME to its binary")


def launch_chrome():
    profile = WORK / "chrome-profile"
    shutil.rmtree(profile, ignore_errors=True)
    # The WGSL browser gate's WebGPU flags, so the demo gets an adapter on
    # a machine without a GPU too.
    chrome = subprocess.Popen([
        chrome_binary(), "--headless=new", f"--remote-debugging-port={CDP_PORT}",
        f"--user-data-dir={profile}", "--enable-unsafe-webgpu", "--enable-unsafe-swiftshader",
        "--enable-features=Vulkan", "--no-first-run", "--no-default-browser-check",
        "--disable-extensions", "about:blank",
    ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        try:
            targets = json.load(urllib.request.urlopen(f"http://127.0.0.1:{CDP_PORT}/json/list"))
            page = next(t for t in targets if t["type"] == "page")
            return chrome, Cdp(page["webSocketDebuggerUrl"])
        except (OSError, StopIteration):
            time.sleep(0.1)
    chrome.kill()
    sys.exit("headless Chrome exposed no page over the DevTools protocol")


def run_scenario(c, offline_s, out):
    def js(expression):
        result = c.call("Runtime.evaluate", expression=expression,
                        returnByValue=True, awaitPromise=True)
        return result.get("result", {}).get("value")

    def click(x, y):
        for kind in ("mousePressed", "mouseReleased"):
            c.call("Input.dispatchMouseEvent", type=kind, x=x, y=y, button="left", clickCount=1)

    def screenshot(name):
        data = c.call("Page.captureScreenshot", format="png")["data"]
        (out / name).write_bytes(base64.b64decode(data))

    width, height = VIEWPORT
    c.call("Page.enable")
    c.call("Runtime.enable")
    # Headless pages are never focused otherwise, so the hidden text input
    # the web driver types through would not take focus.
    c.call("Emulation.setFocusEmulationEnabled", enabled=True)
    c.call("Emulation.setDeviceMetricsOverride", width=width, height=height,
           deviceScaleFactor=1, mobile=False)
    c.call("Page.addScriptToEvaluateOnNewDocument",
           source=HOOK % ("true" if offline_s > 0 else "false"))
    c.call("Page.navigate", url=f"http://127.0.0.1:{SERVE_PORT}/")

    # The accessibility mirror places each element over its view, so the
    # field is found by role rather than by the demo's layout.
    field = None
    for _ in range(100):
        c.pump(0.2)
        field = js("""(() => {
            const f = document.querySelector('[role=textbox]');
            if (!f) return null;
            const r = f.getBoundingClientRect();
            return [r.left + r.width / 2, r.top + r.height / 2];
        })()""")
        if field:
            break
    if not field:
        screenshot("0_no_field.png")
        sys.exit("the demo published no text field; see " + str(out / "0_no_field.png"))

    click(*field)
    c.pump(0.3)
    c.call("Input.imeSetComposition", text="ni", selectionStart=2, selectionEnd=2)
    c.pump(0.1)
    c.call("Input.imeSetComposition", text="你好", selectionStart=2, selectionEnd=2)
    c.pump(0.1)
    c.call("Input.insertText", text="你好")
    c.pump(0.8)
    screenshot("1_typed.png")
    # Off the field, so nothing on the page (a caret) asks for frames.
    click(width - 5, 5)
    blurred_at = js("performance.now()")

    c.pump(offline_s)
    js("window.__blockFonts = false")
    open_at = js("performance.now()")
    deadline = time.time() + LANDING_TIMEOUT_S
    while time.time() < deadline and not js(
            "window.__fontFetches.some(f => /fonts\\.gstatic\\.com/.test(f.url) && f.status === 200)"):
        c.pump(0.5)
    c.pump(2.5)
    screenshot("2_loaded.png")
    return js("window.__fontFetches"), js("window.__frames"), blurred_at, open_at


def check(fetches, frames, blurred_at, open_at, offline_s):
    failures = []
    css = [f for f in fetches if "fonts.googleapis.com" in f["url"]]
    slices = [f for f in fetches if "fonts.gstatic.com" in f["url"]]
    start = fetches[0]["at"] if fetches else 0.0

    print("font requests (ms after the first):")
    for f in fetches:
        outcome = "blocked" if f["blocked"] else f"HTTP {f.get('status', f.get('error', 'pending'))}"
        print(f"  +{f['at'] - start:8.0f}  {outcome:<9} {f['url'][:90]}")
    if not css:
        failures.append("no family CSS was requested: the typed text never reached shaping")

    if offline_s > 0:
        blocked = [f for f in css if f["blocked"]]
        # The first attempt that got through waited out a gap that started
        # blocked, so it is on the same schedule.
        attempts = blocked + [f for f in css if not f["blocked"]][:1]
        if len(blocked) < 2:
            failures.append(f"{len(blocked)} blocked CSS attempt(s): nothing was retried")
        for i, (a, b) in enumerate(zip(attempts, attempts[1:])):
            gap = b["at"] - a["at"]
            want = min(FIRST_RETRY_MS * 2 ** i, MAX_RETRY_MS)
            if abs(gap - want) > GAP_TOLERANCE_MS:
                failures.append(f"retry {i + 1} came {gap:.0f} ms after the last, not {want} ms")

        retries = [f["at"] for f in blocked]
        idle = [t for t in frames if blurred_at + BLUR_SETTLE_MS < t < open_at]
        stray = [t for t in idle if all(abs(t - r) > 300 for r in retries)]
        print(f"\nframes drawn while idle and offline: {len(idle)}, "
              f"{len(stray)} of them away from a retry"
              + (" (at +" + ", +".join(f"{t - start:.0f}" for t in stray[:12]) + " ms)" if stray else ""))

    if not any(f.get("status") == 200 for f in css):
        failures.append("the family CSS never loaded")
    if not any(f.get("status") == 200 for f in slices):
        failures.append("no font slice loaded")
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--offline", type=float, default=18.0,
                        help="seconds Google Fonts stays unreachable after typing (0: never)")
    offline_s = parser.parse_args().offline

    out = WORK / "out"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    demo = sibling_tree() / "lumina-ui" / "examples" / "form_demo_web"
    lock = WORK / "form_demo_web.Cargo.lock"
    if lock.exists():
        shutil.copy(lock, demo / "Cargo.lock")

    trunk = serve(demo)
    chrome = None
    try:
        chrome, c = launch_chrome()
        fetches, frames, blurred_at, open_at = run_scenario(c, offline_s, out)
        errors = [s for s in (fmt(e) for e in c.drain()) if s and "EXCEPTION" in s]
    finally:
        if chrome:
            chrome.kill()
        trunk.kill()
        if (demo / "Cargo.lock").exists():
            shutil.copy(demo / "Cargo.lock", lock)

    failures = check(fetches, frames, blurred_at, open_at, offline_s)
    failures += [f"page threw: {e[:200]}" for e in errors]
    print(f"\nscreenshots: {out}")
    for failure in failures:
        print("FAIL: " + failure)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
