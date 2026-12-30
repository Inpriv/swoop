#!/usr/bin/env python3
"""Checks of the whole app (bar, pointer, engine) on a live Sway session."""
import json, os, subprocess as sp, sys, tempfile, time, wave, struct, math
import gnome_permission
GNOME = gnome_permission.ON  # there, gnome_tool.py stands in for wtype and grim
def quick(cfg):
    """Leaves out the quick test of new models, unless a check is about that."""
    if "check" in cfg: return cfg
    return cfg.replace("[models]", "[models]\ncheck = false") if "[models]" in cfg else cfg + "\n[models]\ncheck = false"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PY = os.environ.get("SWOOP_PYTHON", "/usr/bin/python3")  # needs PyGObject
B = os.environ.get("SWOOP_BINDIR", ROOT + "/target/release") + "/"
fails, PORT, only = 0, 8960, sys.argv[1:]
os.environ.pop("GSK_RENDERER", None)

class S:
    """A fresh swoopd, stand-in server and text pad."""
    def __init__(s, script, cfg="", ttft=350, gap=3, pad=True, key="sk-test", speech="click the target"):
        global PORT; PORT += 1
        s.d = tempfile.mkdtemp(); json.dump(script, open(s.d + "/script", "w")) if script is not None else None
        os.makedirs(s.d + "/swoop"); open(s.d + "/swoop/config.toml", "w").write(f'{quick(cfg)}\n[api]\nbase_url = "http://127.0.0.1:{PORT}/api/v1"\n')
        s.env = {**os.environ, "XDG_CONFIG_HOME": s.d, "XDG_STATE_HOME": s.d, "SWOOP_SOCKET": s.d + "/sock", "FAKE_SPEECH": speech}
        s.env.pop("OPENROUTER_API_KEY"); 
        if key: open(s.d + "/swoop/key", "w").write(key)
        gnome_permission.lend(s.d)
        s.srv = sp.Popen([sys.executable, ROOT + "/tests/fake_openrouter.py", str(PORT), "--ttft", str(ttft), "--gap", str(gap), "--log", s.d + "/log"] + (["--script", s.d + "/script"] if script is not None else []), env=s.env)
        s.p = sp.Popen([PY, ROOT + "/tests/pad.py", s.d + "/pad"], stderr=sp.DEVNULL) if pad else None
        time.sleep(1.6)
        s.app = sp.Popen([B + "swoopd"], env=s.env); time.sleep(0.4)
        if not GNOME: sp.run(["wtype", "-k", "Shift_L"])  # wtype loses its very first key in a new session
    def cmd(s, *a): return sp.run([B + "swoop", *a], env=s.env, capture_output=True, text=True, timeout=60)
    def type(s, *a):
        if GNOME:
            time.sleep(0.15); a = list(a)
            while a:
                x = a.pop(0); codes = {"Return": "28", "Escape": "1", "Up": "103", "Down": "108", "Tab": "15", "a": "30", "shift": "42", "ctrl": "29"}
                if x == "-M": mod, _, k, _, _ = [a.pop(0) for _ in range(5)]; what = ["key", codes[mod], codes[k]]  # -M mod -k key -m mod
                else: what = ["key", codes[a.pop(0)]] if x == "-k" else ["type", x]
                sp.run([PY, ROOT + "/tests/gnome_tool.py", *what], check=True)
        else: sp.run(["wtype", "-s", "150", *a], check=True)
        time.sleep(0.05)
    def pad(s): return json.load(open(s.d + "/pad"))
    def log(s): return [json.loads(l) for l in open(s.d + "/log")]
    def history(s):
        try: return [json.loads(l) for l in open(s.d + "/swoop/history.jsonl")]
        except FileNotFoundError: return []
    def wait(s, f, t=8):
        end = time.time() + t
        while time.time() < end:
            try:
                if f(): return True
            except Exception: pass
            time.sleep(0.03)
        return False
    def shot(s, name): sp.run([PY, ROOT + "/tests/gnome_tool.py", "shot", f"/tmp/{name}.png"] if GNOME else ["grim", f"/tmp/{name}.png"], stdout=sp.DEVNULL)
    def close(s):
        s.cmd("quit"); time.sleep(0.1)
        if GNOME:  # before version 51 it can crash when a program is killed at the wrong moment
            try: s.app.wait(15)
            except sp.TimeoutExpired: print("      (swoopd did not quit in time)")
        gnome_permission.take_back(s.d)
        for x in (s.app, s.p, s.srv):
            if x: x.kill(); x.wait()

def check(name, f):
    global fails
    if only and not any(o in name for o in only): return
    box = []
    def new(*a, **k): box.append(S(*a, **k)); return box[-1]
    try: r = f(new); print(f"pass  {name}" + (f"  ({r})" if r else ""))
    except Exception as e:
        import traceback; fails += 1; print(f"FAIL  {name}\n      {str(e)[:900]}\n{traceback.format_exc()[-300:]}")
    for b in box: b.close()

def typed_task(new):
    s = new(["type hello from the model\ndone ok"])
    s.cmd("open"); time.sleep(0.4); s.type("do the thing", "-k", "Return")
    assert s.wait(lambda: s.pad()["text"] == "hello from the model"), s.pad()
    assert s.wait(lambda: s.history())
    assert s.history()[0]["task"] == "do the thing", s.history()
def esc_closes(new):
    s = new(["done ok"])
    s.cmd("open"); time.sleep(0.4); s.type("abc", "-k", "Escape"); time.sleep(0.3); s.type("xyz")
    assert s.wait(lambda: s.pad()["text"] == "xyz"), s.pad()
def aim_with_bar(new):
    s = new(None, pad=False, ttft=0, gap=0)
    out = open(s.d + "/aim", "w"); s.p = sp.Popen([PY, ROOT + "/tests/aim.py", "60", "40", "--full"], stdout=out, stderr=sp.DEVNULL); time.sleep(2.2)
    r = s.cmd("do", "click every target"); rows = [json.loads(l) for l in open(s.d + "/aim")]
    hits, miss = sum("hit" in x for x in rows), sum("miss" in x for x in rows)
    ms = sorted(x["ms"] for x in rows if x.get("ms"))
    assert hits == 60 and miss == 0, f"{hits} hits, {miss} misses\n{r.stdout[-600:]}{r.stderr}"
    return f"60 of 60, {ms[30]:.0f} ms per target, bar moved {sum(1 for l in s.log() if l.get('reply', {}).get('text') == 'uncover')} times"
def approve_enter(new):
    s = new(["click 500 992 Send\ndone sent"])
    sp.Popen([B + "swoop", "do", "send it"], env=s.env, stdout=sp.DEVNULL); assert s.wait(lambda: len(s.log()) == 1); time.sleep(0.45)
    s.type("-k", "Return"); time.sleep(0.15)
    early = s.pad()["sent"]; time.sleep(0.6); s.type("-k", "Return")
    assert s.wait(lambda: s.pad()["sent"] == 1), s.pad()
    assert early == 0, "an Enter right as the question appeared counted as yes"
def deny_esc(new):
    s = new(["click 500 992 Send\ndone sent"])
    sp.Popen([B + "swoop", "do", "send it"], env=s.env, stdout=sp.DEVNULL); assert s.wait(lambda: len(s.log()) == 1); time.sleep(0.8)
    s.type("-k", "Escape"); assert s.wait(lambda: s.history()), "never ended"
    assert s.pad()["sent"] == 0
def steer(new):
    s = new([{"text": "type " + "a" * 60 + "\ntype " + "b" * 400 + "\n", "gap": 9}, "type  steered\ndone ok"], gap=20)
    sp.Popen([B + "swoop", "do", "write a lot"], env=s.env, stdout=sp.DEVNULL); assert s.wait(lambda: len(s.pad()["text"]) > 20)
    s.cmd("toggle"); time.sleep(0.35); before = s.pad()["text"]; time.sleep(0.5)
    assert s.pad()["text"] == before, "kept typing while the user had the bar"
    s.type("shorter please", "-k", "Return")
    assert s.wait(lambda: s.pad()["text"].endswith("steered")), s.pad()
    assert "shorter" not in s.pad()["text"], "the correction leaked into the app"
    m = open("/tmp/fake_messages.json").read(); assert "interrupted and said: shorter please" in m, m[-500:]
def steer_cancel(new):
    s = new([{"text": "type " + "a" * 300 + "\ndone ok"}], gap=20)
    sp.Popen([B + "swoop", "do", "write a lot"], env=s.env, stdout=sp.DEVNULL); assert s.wait(lambda: len(s.pad()["text"]) > 20)
    s.cmd("toggle"); time.sleep(0.3); s.type("-k", "Escape")
    assert s.wait(lambda: s.history()); assert s.pad()["text"] == "a" * 300, len(s.pad()["text"])
def stop_now(new):
    s = new([{"text": "type " + "a" * 3000}], gap=4)
    p = sp.Popen([B + "swoop", "do", "write a lot"], env=s.env, stdout=sp.DEVNULL); assert s.wait(lambda: len(s.pad()["text"]) > 40)
    t = time.time(); s.cmd("stop"); assert s.wait(lambda: s.history()); dt = time.time() - t
    n = len(s.pad()["text"]); time.sleep(0.4); assert len(s.pad()["text"]) == n, "typing went on"
    assert s.wait(lambda: any(l.get("cancelled") for l in s.log()), 2), "request was not cancelled"
    assert p.wait(5) == 1, "a stopped task counts as done, so `swoop do ... && something` would go on"
    return f"stopped in {dt*1000:.0f} ms and cancelled the request"
def wav(path):
    r = 16000; v = []
    for i in range(int(r * 0.4)): v.append(int(20 * math.sin(i)))
    for i in range(int(r * 0.9)): v.append(int(6000 * math.sin(i * 0.12) * math.sin(i * 0.0013) ))
    for i in range(int(r * 3)): v.append(int(20 * math.sin(i)))
    open(path, "wb").write(struct.pack(f"<{len(v)}h", *v))
    # Plays back in real time, like a microphone.
    open(path + ".py", "w").write(f"import sys,time\nd=open({path!r},'rb').read()\nfor i in range(0,len(d),640):\n sys.stdout.buffer.write(d[i:i+640]);sys.stdout.buffer.flush();time.sleep(.02)\n")
    return f"{sys.executable} {path}.py"
def voice(new):
    rec = wav("/tmp/swoop-voice.raw")
    s = new(["type by voice\ndone ok"], cfg=f'[voice]\nrecorder = "{rec}"', speech="write by voice")
    t = time.time(); s.cmd("voice"); time.sleep(1.0); s.shot("voice")
    assert s.wait(lambda: s.history()), "no task ran"
    assert s.history()[0]["task"] == "write by voice" and s.pad()["text"] == "by voice", (s.history(), s.pad())
    n = sum("stt" in l for l in s.log()); assert n == 1, f"{n} transcriptions"
def voice_steer(new):
    rec = wav("/tmp/swoop-voice.raw")
    s = new([{"text": "type " + "a" * 900}, "type !\ndone ok"], cfg=f'[voice]\nrecorder = "{rec}"', speech="stop that and finish", gap=25)
    sp.Popen([B + "swoop", "do", "write a lot"], env=s.env, stdout=sp.DEVNULL); assert s.wait(lambda: len(s.pad()["text"]) > 20)
    s.cmd("voice"); assert s.wait(lambda: s.history(), 12), "never ended"
    t = s.pad()["text"]; assert t.endswith("!") and 60 < len(t) < 900, f"{len(t)} {t[-10:]}"
    return "kept working while listening, then changed course"
def first_run(new):
    s = new(["type ready\ndone ok"], key=None)
    s.cmd("open"); time.sleep(0.5); s.type("sk-wrong", "-k", "Return"); time.sleep(0.6); s.shot("badkey")
    assert not os.path.exists(s.d + "/swoop/key"), "saved a bad key"
    s.type("sk-test", "-k", "Return")
    assert s.wait(lambda: open(s.d + "/swoop/key").read().strip() == "sk-test")
    assert os.stat(s.d + "/swoop/key").st_mode & 0o777 == 0o600
    time.sleep(0.3); s.type("go", "-k", "Return"); assert s.wait(lambda: s.pad()["text"] == "ready"), s.pad()
def question_and_answer(new):
    s = new(["ask Which Ana?", "type to Ana K\ndone ok"])
    s.cmd("do", "write to Ana"); time.sleep(0.4); s.type("Ana K", "-k", "Return")
    assert s.wait(lambda: s.pad()["text"] == "to Ana K"), s.pad()
    m = open("/tmp/fake_messages.json").read(); assert "write to Ana" in m and "The user answered: Ana K" in m, m[-600:]
def slash_list(new):
    """The list after a slash: arrows, Enter, Tab, Esc, and a real task from it."""
    s = new(["done all fixed"]); say = lambda *a: s.type(*a) or time.sleep(0.25)
    say_all = lambda: open("/tmp/fake_messages.json").read()
    s.cmd("open"); time.sleep(0.5); say("/"); s.shot("slash1"); say("-k", "Down"); say("-k", "Down"); say("-k", "Up"); s.shot("slash2")
    say("-k", "Return"); assert not s.log(), "started instead of inserting"  # /run is in the box now
    s.shot("slash3"); say("echo hi", "-k", "Return"); assert s.wait(lambda: s.history()), "no task"
    assert s.history()[0]["task"] == "/run echo hi", s.history()[0]; assert "Run exactly this shell command" in say_all() and "\\necho hi" in say_all(), say_all()[-600:]
    s.cmd("open"); time.sleep(0.4); say("/f"); say("-k", "Tab"); say("the red line", "-k", "Return")
    assert s.wait(lambda: len(s.history()) == 2) and s.history()[1]["task"] == "/fix the red line", s.history()
    s.cmd("open"); time.sleep(0.4); say("/"); say("-k", "Escape"); say("etc is where", "-k", "Return")  # Esc closes the list, not the bar
    assert s.wait(lambda: len(s.history()) == 3) and s.history()[2]["task"] == "/etc is where", s.history()
def slash_lines(new):
    """The same in a box with several lines, where the command stands on the last one."""
    s = new(["done ok"]); say = lambda *a: s.type(*a) or time.sleep(0.25); nl = ("-M", "shift", "-k", "Return", "-m", "shift")
    s.cmd("open"); time.sleep(1.5 if GNOME else 0.5); say("the build broke"); say(*nl); say("see the terminal"); say(*nl); say("/"); s.shot("lines1")
    say("-k", "Return"); s.shot("lines2"); assert not s.log(); say("please", "-k", "Return"); assert s.wait(lambda: s.history())
    assert s.history()[0]["task"] == "the build broke\nsee the terminal\n/fix please", s.history()[0]
    m = open("/tmp/fake_messages.json").read(); assert "Fix what is wrong" in m and "see the terminal" in m
    # Up walks through the lines first and only then through what was typed before.
    s.cmd("open"); time.sleep(0.4); say("one"); say(*nl); say("two"); say("-k", "Up"); say("X", "-k", "Return")
    assert s.wait(lambda: len(s.history()) == 2) and s.history()[1]["task"] == "oneX\ntwo", s.history()[1]
    s.cmd("open"); time.sleep(0.4); say("-k", "Up"); say("!", "-k", "Return"); assert s.wait(lambda: len(s.history()) == 3) and s.history()[2]["task"] == "oneX\ntwo!", s.history()
def slash_bar(new):
    """Commands the bar answers itself, without a model."""
    s = new(["done first"]); say = lambda *a: s.type(*a) or time.sleep(0.4)
    s.cmd("do", "remember me"); s.cmd("open"); time.sleep(0.4)
    say("/clear"); say("-k", "Return"); s.shot("clear"); n = len(s.log())
    say("/help"); say("-k", "Return"); s.shot("help"); say("/last"); say("-k", "Return"); s.shot("last")
    say("/hlep"); say("-k", "Return"); s.shot("typo"); assert len(s.log()) == n, "asked a model"
    s.type("-M", "ctrl", "-k", "a", "-m", "ctrl"); say("next", "-k", "Return"); assert s.wait(lambda: len(s.history()) == 2) and s.history()[1]["task"] == "next", s.history()
    assert "remember me" not in open("/tmp/fake_messages.json").read(), "still had the earlier task in mind"
def slash_steering(new):
    s = new(["wait 6\ndone late"]); s.cmd("open"); time.sleep(0.5); s.type("wait a while", "-k", "Return"); time.sleep(1.2); s.cmd("toggle"); time.sleep(0.5)
    s.type("/"); time.sleep(0.3); s.shot("steer"); s.type("st"); time.sleep(0.3); s.type("-k", "Return"); time.sleep(0.2); s.type("-k", "Return")
    assert s.wait(lambda: s.history() and s.history()[0]["outcome"].startswith("stopped"), 3), s.history()
def undo(new):
    s = new(["type hello\ndone wrote it", "key ctrl+z\ndone taken back"])
    r = s.cmd("undo"); assert r.returncode == 1 and "nothing left to undo" in r.stderr + r.stdout, r
    s.cmd("do", "write hello"); assert s.wait(lambda: s.pad()["text"] == "hello"), s.pad()
    r = s.cmd("undo"); assert r.returncode == 0 and "taken back" in r.stdout, r
    assert s.wait(lambda: s.pad()["text"] == ""), s.pad()
    m = open("/tmp/fake_messages.json").read(); assert "Undo one of your earlier tasks" in m and "write hello" in m and "type hello" in m, m[-900:]
    assert s.wait(lambda: len(s.history()) == 2); h = s.history(); assert h[1]["undoes"] == h[0]["id"] and h[1]["undone"] and h[1]["task"] == "undo", h[1]
    assert "undo: write hello" in s.cmd("last").stdout, s.cmd("last").stdout
    assert "nothing left to undo" in str(s.cmd("undo")), "undid the same task twice"
def undo_later_asks(new):
    """An old task is only undone after a yes, also when it is typed in the bar."""
    s = new(["key ctrl+z\ndone taken back"])
    open(s.d + "/swoop/history.jsonl", "w").write(json.dumps({"id": "x", "time": int(time.time()) - 3 * 3600, "task": "write hello", "outcome": "ok", "seconds": 1, "cost": 0, "turns": [["type hello"]]}) + "\n")
    s.cmd("open"); time.sleep(0.5); s.type("Undo that", "-k", "Return"); time.sleep(1); s.shot("undo_asks"); assert not s.log(), "started without asking"
    s.type("-k", "Escape"); assert s.wait(lambda: len(s.history()) == 2) and not s.history()[1]["undone"], s.history()
    sp.Popen([B + "swoop", "undo"], env=s.env, stdout=sp.DEVNULL); time.sleep(1); s.type("-k", "Return")
    assert s.wait(lambda: len(s.history()) == 3 and s.history()[2]["undone"]), s.history()
def undo_question(new):
    """An answer to a question keeps the undo going."""
    s = new(["type hello\ndone wrote it", "ask Which one?", "key ctrl+z\ndone taken back"])
    s.cmd("do", "write hello"); s.cmd("undo"); r = s.cmd("do", "the first one"); assert r.returncode == 0, r
    assert s.wait(lambda: s.pad()["text"] == "" and len(s.history()) == 3), s.pad()  # the notes are written just after the answer
    h = s.history()[-1]; assert h["undone"] and h["undoes"] == s.history()[0]["id"], h
    m = open("/tmp/fake_messages.json").read(); assert "type hello" in m and "the first one" in m
def survives(new):
    s = new(["done one"]); s.srv.kill(); s.srv.wait()
    t = time.time(); r = s.cmd("do", "anything"); dt = time.time() - t
    assert "Can't reach OpenRouter" in r.stderr and dt < 8, f"{dt:.1f}s {r}"
    assert s.app.poll() is None
def second_instance(new):
    s = new(["done one"]); r = sp.run([B + "swoopd"], env=s.env, capture_output=True, text=True, timeout=5)
    assert "already running" in r.stderr and s.cmd("do", "x").returncode == 0, r
def idle_cost(new):
    s = new(["done one"]); s.cmd("do", "x"); time.sleep(6)
    def cpu(): f = open(f"/proc/{s.app.pid}/stat").read().split(); return int(f[13]) + int(f[14])
    a = cpu(); time.sleep(3); b = cpu(); s.cmd("open"); time.sleep(1); c = cpu(); time.sleep(3); d = cpu()
    rss = int(open(f"/proc/{s.app.pid}/statm").read().split()[1]) * 4 // 1024
    assert b - a <= 2 and d - c <= 6, (b - a, d - c)
    return f"{(b-a)/3:.1f}% CPU hidden, {(d-c)/3:.1f}% open, {rss} MB"

for k, v in list(globals().items()):
    if callable(v) and k not in ("S", "check", "wav", "quick") and getattr(v, "__module__", "") == "__main__": check(k, v)
print("\nall good" if not fails else f"\n{fails} failed"); sys.exit(bool(fails))
