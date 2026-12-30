#!/usr/bin/env python3
"""End-to-end checks against a live compositor. Needs the session env (env.sh)."""
import json, os, re, subprocess as sp, sys, tempfile, time
import gnome_permission
def quick(cfg):
    """Leaves out the quick test of new models, unless a check is about that."""
    if "check" in cfg: return cfg
    return cfg.replace("[models]", "[models]\ncheck = false") if "[models]" in cfg else cfg + "\n[models]\ncheck = false"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PY = os.environ.get("SWOOP_PYTHON", "/usr/bin/python3")  # needs PyGObject
BIN = os.environ.get("SWOOP_BIN", os.path.join(ROOT, "target/release/swoop"))
PORT, fails = 8920, 0
only = sys.argv[1:]

def run(script, task="test", stdin="", pad=True, cfg="", timeout=40, ttft=20, gap=2, during=None, args=(), title="Pad"):
    """Runs one task with scripted model replies. Returns (output, pad, server log, seconds)."""
    global PORT
    PORT += 1
    d = tempfile.mkdtemp(); f = d + "/script.json"; json.dump(script or [], open(f, "w"))
    os.makedirs(d + "/swoop"); gnome_permission.lend(d); open(d + "/swoop/config.toml", "w").write(f'{quick(cfg)}\n[api]\nbase_url = "http://127.0.0.1:{PORT}/api/v1"\n')
    srv = sp.Popen([sys.executable, ROOT + "/tests/fake_openrouter.py", str(PORT), *(["--script", f] if script else []), "--ttft", str(ttft), "--gap", str(gap), "--log", d + "/log"])
    p = sp.Popen([PY, ROOT + "/tests/pad.py", d + "/pad", title], stderr=sp.DEVNULL) if pad else None
    time.sleep(1.6 if pad else 0.5)
    env = {**os.environ, "XDG_CONFIG_HOME": d, "XDG_STATE_HOME": d}
    t = time.time()
    c = sp.Popen([BIN, "do", "--here", *args, task], env=env, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.STDOUT, text=True)
    if during: during(c)
    try: out, _ = c.communicate(stdin, timeout=timeout)
    except sp.TimeoutExpired: c.kill(); out = "TIMEOUT\n" + (c.communicate()[0] or "")
    dt = time.time() - t; time.sleep(float(os.environ.get('SETTLE', 0.15)))
    got = json.load(open(d + "/pad")) if pad else None
    gnome_permission.take_back(d)
    for x in (p, srv):
        if x: x.kill(); x.wait()
    return out, got, [json.loads(l) for l in open(d + "/log")], dt

def check(name, f):
    global fails
    if only and not any(o in name for o in only): return
    try:
        r = f(); print(f"pass  {name}" + (f"  ({r})" if r else ""))
    except AssertionError as e:
        fails += 1; print(f"FAIL  {name}\n      {str(e)[:1500]}")

def esc(s): return s.replace("\\", "\\\\").replace("\n", "\\n").replace("\t", "\\t")

def typing():
    s = "".join(chr(c) for c in range(32, 127)) + "\n\tIndented\nThe End"
    o, p, _, dt = run(["type " + esc(s) + "\ndone ok"])
    assert p["text"] == s, f"typed {p['text']!r}\n{o}"
    return f"{len(s)} characters exact"
def unicode():
    s = "Zażółć gęślą jaźń. Привет, мир! ¿Qué? naïve €5 → 😀 日本語 " * 2
    o, p, _, _ = run(["type " + s + "\ndone ok"])
    assert p["text"] == s, f"typed {p['text']!r}\n{o}"
def long_typing():
    s = " ".join(f"word{i} Quick brown fox, jumps!" for i in range(90))
    o, p, _, dt = run(["type " + s + "\ndone ok"])
    assert p["text"] == s, f"lost characters: {len(p['text'])} of {len(s)}\n{o}"
    return f"{len(s)} characters in {dt:.1f} s"
def shortcuts():
    o, p, _, _ = run(["type hello world\nkey ctrl+a\nkey ctrl+c\nkey end\nkey ctrl+v ctrl+v\nkey backspace*5\ndone ok"])
    assert p["text"] == "hello worldhello worldhello ", f"{p['text']!r}\n{o}"
SEND = "click 500 992 Send\n"
def risky_guard():
    o, p, _, _ = run([SEND + "done sent"], stdin="y\n")
    assert "Needs your OK" in o and p["sent"] == 1, f"{p}\n{o}"
def risky_denied():
    o, p, _, _ = run([SEND + "done sent"], stdin="n\n")
    assert p["sent"] == 0 and "left that alone" in o, f"{p}\n{o}"
def confirm_covers():
    o, p, _, _ = run(["confirm Send the message to Ana\n" + SEND + "done sent"], stdin="y\n")
    assert o.count("Needs your OK") == 1 and p["sent"] == 1, f"{p}\n{o}"
def confirm_mismatch():
    o, p, _, _ = run(["confirm Save the draft\n" + SEND + "done sent"], stdin="y\nn\n")
    assert o.count("Needs your OK") == 2 and p["sent"] == 0, f"{p}\n{o}"
def chat_enter():
    o, p, _, _ = run(["type hello Ana\\n\ndone ok"], stdin="n\n", title="Ana - Slack")
    assert "Press Enter in Slack" in o and p["text"] == "hello Ana", f"{p}\n{o}"
    o, p, _, _ = run(["confirm Send this message to Ana\ntype hello Ana\nkey enter\ndone ok"], stdin="y\n", title="Ana - Slack")
    assert o.count("Needs your OK") == 1 and p["text"] == "hello Ana\n", f"{p}\n{o}"
def cost_counts_early_ends():
    o, _, _, _ = run(["zoom 500 500\n" + "x" * 40] * 9, cfg="[safety]\nmax_cost_usd = 0.0003")
    assert "limit" in o, o
def shell_asks():
    o, _, log, _ = run(["run echo $((6*7)) > /tmp/swoop-shell; cat /tmp/swoop-shell\n", "done ok"], stdin="y\n")
    m = json.dumps(json.load(open("/tmp/fake_messages.json")))
    assert "Needs your OK" in o and "42" in m, o
def shell_denied():
    if os.path.exists("/tmp/swoop-no"): os.remove("/tmp/swoop-no")
    o, _, _, _ = run(["run touch /tmp/swoop-no\n", "done ok"], stdin="n\n")
    assert not os.path.exists("/tmp/swoop-no"), o
def shell_allow():
    c = '[safety]\nshell_allow = ["echo"]'
    o, _, _, _ = run(["run echo hi\n", "done ok"], cfg=c)
    assert "Needs your OK" not in o, o
    o, _, _, _ = run(["run echo hi; touch /tmp/x\n", "done ok"], stdin="n\n", cfg=c)
    assert "Needs your OK" in o, "shell syntax slipped past the allow list\n" + o
def key_hidden():
    o, _, _, _ = run(["run echo key=[$OPENROUTER_API_KEY]\n", "done ok"], stdin="y\n")
    m = open("/tmp/fake_messages.json").read()
    assert "key=[]" in m and "sk-test" not in m, m[-600:]
FAST, SMART = "deepseek/deepseek-v4.1-flash-1214", "google/gemini-3.6-flash"
def hedge():
    o, p, log, dt = run([{"model": FAST, "text": "done slow", "ttft": 8000}, {"model": SMART, "text": "type quick\ndone fast"}], cfg="[speed]\nhedge_after_ms = 400")
    assert "fast" in o and dt < 3, f"{dt:.1f}s\n{o}"
    return f"backup answered in {dt:.1f} s, not 8"
def failover():
    o, p, log, dt = run([{"model": FAST, "status": 503, "text": ""}, {"model": SMART, "text": "type hi\ndone ok"}])
    assert p["text"] == "hi" and dt < 2.5, f"{dt}\n{o}"
def retry():
    o, p, log, dt = run([{"model": FAST, "status": 429, "text": ""}, {"model": SMART, "status": 429, "text": ""}, {"model": SMART, "status": 503, "text": ""}, {"model": FAST, "text": "type hi\ndone ok"}])
    assert p["text"] == "hi", o
def cut_off():
    o, p, _, _ = run([{"text": "type first part, then more text that never comes", "cut": 20}, "type  resumed\ndone ok"])
    assert p["text"] == "first part, the resumed", f"{p}\n{o}"
def must_think():
    """A model that refuses to run without thinking gets the least it accepts, and is refused only once."""
    for model, refused, effort in [("acme/thinker", ["none"], "minimal"), ("acme/deep-thinker", ["none", "minimal"], "low")]:
        o, pad, log, _ = run(["type hi", "done ok"], cfg=f'[models]\nfast = "{model}"\nfast_effort = "none"')
        assert pad["text"] == "hi" and [l["refused"] for l in log if "refused" in l] == refused, (o, log)
        assert {l["effort"]["effort"] for l in log if "reply" in l and l["model"] == model} == {effort}, log
def bad_key():
    os.environ["OPENROUTER_API_KEY"] = "sk-bad"
    try:
        o, _, _, dt = run([{"status": 401, "text": ""}])
    finally: os.environ["OPENROUTER_API_KEY"] = "sk-test"
    assert "rejected the API key" in o and dt < 2, o
def stuck():
    o, _, log, dt = run(["click 500 400 text"] * 12)
    assert "I'm stuck" in o, o
    assert any(l.get("model") == SMART for l in log), "never asked the smart model"
    return f"gave up after {len(log)} tries, {dt:.1f} s"
def progress_is_not_stuck():
    # The same small action over and over, each time with a tiny visible effect.
    o, p, log, _ = run(["key a"] * 14 + ["done ok"])
    assert p["text"] == "a" * 14 and "stuck" not in o, f"{p}\n{o}"
def escalate():
    o, p, log, _ = run([{"model": FAST, "text": "think not sure"}, {"model": SMART, "text": "type x\ndone ok"}])
    assert [l["model"] for l in log if "n" in l] == [FAST, SMART], log
def limits():
    o, _, log, _ = run(["key a"] * 9, cfg="[safety]\nmax_steps = 4")
    assert "Stopped after 4 steps" in o and len(log) == 4, o
    o, _, log, _ = run(["key a"] * 9, cfg="[safety]\nmax_cost_usd = 0.0003")
    assert "limit" in o and len(log) <= 4, o
def bad_coords():
    o, _, _, _ = run(["click 1900 400 x"])
    assert "outside the screen" in o, o
def learns_a_new_model():
    # Swoop would guess 0-1000 for this one, but it writes pixels.
    os.environ["FAKE_POINTS"] = "pixel"; out = tempfile.mktemp()
    aim = sp.Popen([PY, ROOT + "/tests/aim.py", "5", "40", "--full"], stdout=open(out, "w"), stderr=sp.DEVNULL); time.sleep(1.5)
    try: o, _, log, _ = run(None, pad=False, cfg='[models]\nfast = "acme/pointer-1"\ncheck = true')
    finally: del os.environ["FAKE_POINTS"]; aim.kill()
    rows = open(out).read(); tried = [l["model"] for l in log if l.get("reply", {}).get("quick_test")]
    assert tried.count("acme/pointer-1") == 8, tried
    assert rows.count('"hit"') == 5 and '"miss"' not in rows, f"{rows}\n{o}"
def always_off():
    """A model whose clicks are off by the same amount every time still hits, once Swoop has measured it."""
    for off, form in [("30 -45", None), ("-12 60", "pixel")]:
        os.environ["FAKE_OFF"] = off; out = tempfile.mktemp()
        if form: os.environ["FAKE_POINTS"] = form
        aim = sp.Popen([PY, ROOT + "/tests/aim.py", "8", "34", "--full"], stdout=open(out, "w"), stderr=sp.DEVNULL); time.sleep(1.5)
        try: o, _, _, _ = run(None, pad=False, cfg='[models]\nfast = "acme/pointer-2"\ncheck = true')
        finally: del os.environ["FAKE_OFF"]; os.environ.pop("FAKE_POINTS", None); aim.kill()
        rows = open(out).read(); assert rows.count('"hit"') == 8 and '"miss"' not in rows, f"{off}: {rows}\n{o}"
def scrolling():
    """It turns the wheel as far as asked and tells the model how far that went."""
    told = []
    for line, sign in [("scroll 500 500 down 4", 1), ("scroll 500 500 360", 1), ("scroll 500 500 -3", 0), ("scroll 500 500 40", 1)]:
        out = tempfile.mktemp(); p = sp.Popen([PY, ROOT + "/tests/page.py", out], stderr=sp.DEVNULL); time.sleep(1.8)
        run([line, "done ok"], pad=False); m = json.dumps(json.load(open("/tmp/fake_messages.json"))[-1]); p.kill()
        at, page = map(float, open(out).read().split()); share = at / page * 100
        if share > 100: assert "more than a whole screen" in m, (line, share, m[-400:])
        elif at == 0: assert "moved nothing" in m, (line, m[-400:])
        else:
            said = float(re.search(r"moved you (\d+)% of a screen further down", m)[1]); assert abs(said - share) <= 2, (line, said, share); told.append(f"{said:.0f}%")
    return " and ".join(told)
def near_miss():
    # Just above and just left of a button: the click still has to press it.
    for at in [(500, 40), (470, 85)]:
        out = tempfile.mktemp(); b = sp.Popen([PY, ROOT + "/tests/button.py", out], stderr=sp.DEVNULL); time.sleep(1.5)
        try: b0 = json.load(open(out)); (x, y), (W, H) = b0["at"], b0["size"]
        except Exception: b.kill(); raise
        dx, dy = (0, -28) if at[0] == 500 else (-72, 0)
        o, _, _, _ = run([f"move 50 900\nwait 250\nclick {(x + dx) / W * 1000:.1f} {(y + dy) / H * 1000:.1f} Book it\ndone ok"], pad=False)
        n = json.load(open(out))["pressed"]; b.kill()
        assert n == 1, f"{dx} {dy}: pressed {n} times\n{o}"
def chatty():
    o, p, _, _ = run(["Sure! I'll type that for you now.\n```\n- type hi there\n```\nThat should do it.\ndone ok"])
    assert p["text"] == "hi there", f"{p}\n{o}"
def opens_app():
    d = os.path.expanduser("~/.local/share/applications"); os.makedirs(d, exist_ok=True)
    open(d + "/testpad.desktop", "w").write(f"[Desktop Entry]\nType=Application\nName=Test Pad\nExec={PY} {ROOT}/tests/pad.py /tmp/opened-pad\n")
    try:
        o, _, log, dt = run(["open test pad\ntype typed after opening\ndone ok"], pad=False)
        time.sleep(0.3); t = json.load(open("/tmp/opened-pad"))["text"]
        assert t == "typed after opening", f"{t!r}\n{o}"
    finally:
        os.remove(d + "/testpad.desktop"); sp.run(["pkill", "-f", "tests/pad.py"])
    return "typed into a window that did not exist yet"
def focus_window():
    o, _, log, _ = run(["focus pad\ndone ok", "done missed"])
    assert "Switching to pad" in o and len(log) == 1, o
def interrupt_keys():
    import signal
    o, p, _, _ = run([{"text": "key ctrl+a\ntype " + "x" * 3000 + "\ndone"}], during=lambda c: (time.sleep(1.0), c.send_signal(signal.SIGKILL)))
    # After a hard kill the compositor must not be left with ctrl held down.
    o, p, _, _ = run(["type abc\ndone ok"])
    assert p["text"] == "abc", p

for k, v in list(globals().items()):
    if callable(v) and k not in ("run", "check", "esc", "quick") and getattr(v, "__module__", "") == "__main__": check(k, v)
print("\nall good" if not fails else f"\n{fails} failed"); sys.exit(bool(fails))
