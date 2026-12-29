#!/usr/bin/env python3
"""Checks of the settings window on a headless Sway. Swoop itself does the clicking."""
import json, os, re, subprocess as sp, sys, tempfile, time
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
B = os.environ.get("SWOOP_BINDIR", ROOT + "/target/release") + "/"
os.environ.pop("OPENROUTER_API_KEY", None)
d, hand = tempfile.mkdtemp(), tempfile.mkdtemp()
MINE = open(ROOT + "/crates/core/src/default_config.toml").read().replace("https://openrouter.ai", "http://127.0.0.1:8941")
for x in (d, hand): os.makedirs(x + "/swoop")
open(d + "/swoop/config.toml", "w").write(MINE)
open(d + "/swoop/style.css", "w").write("/* mine */\n.swoop .bar { font-size: 17px; }\n")
open(hand + "/swoop/key", "w").write("sk-test")
open(hand + "/swoop/config.toml", "w").write('[models]\ncheck = false\n[safety]\nyield_to_mouse = false\n[api]\nbase_url = "http://127.0.0.1:8942/api/v1"\n')
env = lambda x: {**os.environ, "XDG_CONFIG_HOME": x, "XDG_STATE_HOME": x, "SWOOP_SOCKET": x + "/sock"}
fake = lambda port, *a: sp.Popen([sys.executable, ROOT + "/tests/fake_openrouter.py", str(port), "--ttft", "0", *a], stdout=sp.DEVNULL, stderr=sp.DEVNULL)
read = lambda f: open(d + "/swoop/" + f).read()

def find(n):
    if n.get("app_id") == "io.github.swoop.Swoop.Settings": return n["rect"]
    return next((r for c in n["nodes"] + n["floating_nodes"] if (r := find(c))), None)
def tree(): return json.loads(sp.run(["swaymsg", "-t", "get_tree"], capture_output=True, text=True).stdout)
def click(x, y):
    """Clicks this far into the window."""
    t = tree(); w, s = find(t), t["rect"]
    json.dump([f"click {(w['x'] + x) * 1000 / s['width']:.1f} {(w['y'] + y) * 1000 / s['height']:.1f}\ndone ok"], open(hand + "/script", "w"))
    srv = fake(8942, "--script", hand + "/script"); time.sleep(0.5)
    r = sp.run([B + "swoop", "do", "--here", "click"], env=env(hand), capture_output=True, text=True); srv.kill(); srv.wait(); time.sleep(0.4)
    assert r.returncode == 0, r
def type_(*a): sp.run(["wtype", "-s", "200", *a], check=True); time.sleep(0.5)
def changes():
    a, b = MINE.splitlines(), read("config.toml").splitlines()
    assert len(a) == len(b), b
    return [y for x, y in zip(a, b) if x != y]
def check(what, ok, more=""):
    print("pass " if ok else "FAIL ", what, "" if ok else more)
    if not ok: sp.run(["grim", "/tmp/settings-fail.png"]); fails.append(what)

fails, srv = [], fake(8941)
sp.run(["swaymsg", 'for_window [app_id="io.github.swoop.Swoop.Settings"] floating enable'], stdout=sp.DEVNULL); time.sleep(0.5)
p = sp.Popen([B + "swoopd", "settings"], env=env(d)); time.sleep(2)
try:
    # Without a key it opens on that page.
    click(330, 152); type_("sk-wrong", "-k", "Return"); check("a wrong key is not saved", not os.path.exists(d + "/swoop/key"))
    type_("-M", "ctrl", "-k", "a", "-m", "ctrl"); type_("sk-test", "-k", "Return")
    check("a good key is saved for this user only", os.path.exists(d + "/swoop/key") and read("key") == "sk-test\n" and os.stat(d + "/swoop/key").st_mode & 0o777 == 0o600)
    click(118, 42); click(330, 160); type_("example large", "-k", "Return")
    check("a model is found by name and saved", changes() == ['fast = "example/large"'], changes())
    click(330, 338); type_("acme/unlisted", "-k", "Return")
    check("a model that isn't listed can be typed in", changes() == ['fast = "example/large"', 'smart = "acme/unlisted"'], changes())
    click(350, 42); click(724, 104); check("a switch is saved and keeps its comment", changes()[2:] == ["confirm_risky = false         # ask before Send, Delete, Pay and similar buttons"], changes())
    click(188, 42); click(650, 150); css = read("style.css")
    check("a theme changes only the colours", css.startswith("/* mine */\n.swoop .bar { font-size: 17px; }\n") and "swoop_signal #fe8019" in css and css.count("@define") == 7, css)
    p.kill(); p.wait(); open(d + "/swoop/config.toml", "w").write("[models\n"); p = sp.Popen([B + "swoopd", "settings"], env=env(d)); time.sleep(2)
    click(330, 160); check("a broken file is left alone", read("config.toml") == "[models\n" and p.poll() is None)
finally:
    p.kill(); srv.kill()
print(f"\n{len(fails)} failed" if fails else "\nall good"); sys.exit(bool(fails))
