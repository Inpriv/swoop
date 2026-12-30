#!/usr/bin/env python3
"""Checks on GNOME that only Swoop's pointer shows while it works, and that the
user's own always comes back. Run inside the session of tests/gnome-session.sh, with
the package's extension installed."""
import json, os, signal, subprocess as sp, sys, tempfile, time
import gnome_tool as g
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); B = os.environ.get("SWOOP_BINDIR", "/usr/bin") + "/"
CONF = os.environ["XDG_CONFIG_HOME"] + "/swoop"; os.makedirs(CONF, exist_ok=True)
JS = "(global.backend.get_cursor_tracker?.() ?? imports.gi.Meta.CursorTracker.get_for_display(global.display)).get_pointer_visible()"
shown = lambda: g.js(JS) is True
hidden = lambda: not shown()
def wait(f, t=6):
    end = time.time() + t
    while time.time() < end:
        if f(): return True
        time.sleep(0.02)
    return False
port = 8960
class Run:
    def __init__(s, cfg="", script=("move 300 300\nwait 6000", "move 600 600\nwait 1500\ndone ok")):
        global port; port += 1; s.d = tempfile.mkdtemp(); json.dump(script, open(s.d + "/script", "w"))
        open(CONF + "/config.toml", "w").write(f'[models]\ncheck = false\n[screen]\n{cfg}\n[api]\nbase_url = "http://127.0.0.1:{port}/api/v1"\n')
        s.srv = sp.Popen([sys.executable, ROOT + "/tests/fake_openrouter.py", str(port), "--script", s.d + "/script"], stdout=sp.DEVNULL)
        s.app = sp.Popen([B + "swoopd"]); time.sleep(1.2)
        s.task = sp.Popen([B + "swoop", "do", "move about"], stdout=sp.DEVNULL, stderr=sp.DEVNULL)
    def __enter__(s): return s
    def __exit__(s, *_): s.task.kill(); s.app.kill(); s.app.wait(); s.srv.kill(); s.srv.wait(); time.sleep(0.4)
def whole_task():
    with Run() as r:
        assert wait(hidden); time.sleep(0.3); assert all(hidden() or time.sleep(0.05) for _ in range(20)), "it flickers"
        t = time.time(); assert any(g.move(900 + i * 12, 500) or shown() for i in range(30)) or wait(shown, 1), "no pointer after moving the mouse"; dt = time.time() - t
        assert wait(hidden, 9), "not hidden again"; assert wait(shown, 9), "not back after the task"
    return f"back {dt*1000:.0f} ms after the mouse started moving"
def long_wait():
    with Run(script=("move 300 300\nwait 9000\nwait 6000\ndone ok",)):
        assert wait(hidden); end = time.time() + 13
        while time.time() < end: assert hidden(), "came back too early"; time.sleep(0.02)
        assert wait(shown, 6)
def stopped():
    with Run(): assert wait(hidden); sp.run([B + "swoop", "stop"], stdout=sp.DEVNULL); assert wait(shown, 1.5)
def killed():
    for sig in (signal.SIGKILL, signal.SIGTERM):
        with Run() as r: assert wait(hidden); r.app.send_signal(sig); assert wait(shown, 2), f"{sig}: pointer lost"
def hangs():
    with Run() as r: assert wait(hidden); r.app.send_signal(signal.SIGSTOP); assert wait(shown, 12), "a stuck Swoop keeps it"
def switched_off():
    with Run("hide_cursor = false"): time.sleep(2.5); assert shown()
def only_swoop():
    r = sp.run(["gdbus", "call", "--session", "-d", "io.github.swoop.Windows", "-o", "/io/github/swoop/Windows", "-m", "io.github.swoop.Windows.HidePointer", "true"], capture_output=True, text=True)
    assert "only Swoop may ask" in r.stderr and shown(), r.stdout + r.stderr
g.move(800, 500); g.move(820, 520); assert wait(shown), "no pointer to begin with"
fails = 0
for f in (whole_task, long_wait, stopped, killed, hangs, switched_off, only_swoop):
    try: m = f(); print("pass ", f.__name__, f"({m})" if m else "", flush=True)
    except AssertionError as e: print("FAIL ", f.__name__, e, flush=True); fails += 1
print(f"\n{fails} failed" if fails else "\nall good"); sys.exit(bool(fails))
