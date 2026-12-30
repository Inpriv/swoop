#!/usr/bin/env python3
"""A stand-in for OpenRouter that really looks at the screenshots.

It speaks the same streaming protocol, with configurable delays, and finds a
coloured target in the JPEG to decide where to click. That exercises the full
loop (capture, encode, coordinates, input) without spending money.

  fake_openrouter.py PORT [--ttft MS] [--gap MS] [--script FILE]

Script file: JSON list of replies, used one per request. Each is a string, or
{"text": ..., "status": 429, "ttft": ms, "cut": n, "model": "only-for-this"}.
"""
import argparse, base64, io, json, os, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import numpy as np
from PIL import Image

ap = argparse.ArgumentParser()
ap.add_argument("port", type=int)
ap.add_argument("--ttft", type=float, default=0)
ap.add_argument("--gap", type=float, default=0)
ap.add_argument("--script")
ap.add_argument("--log", default="/tmp/fake.log")
a = ap.parse_args()
script = json.load(open(a.script)) if a.script else None
lock, n, uncovered = threading.Lock(), 0, False
open(a.log, "w").close()

def log(**k):
    with open(a.log, "a") as f: f.write(json.dumps(k) + "\n")

def image(msgs):
    for p in reversed(msgs[-1]["content"]):
        if p["type"] == "image_url":
            return base64.b64decode(p["image_url"]["url"].split(",", 1)[1])

def find_target(jpg):
    """Centre of the magenta blob, in 0-1000 coordinates."""
    im = np.asarray(Image.open(io.BytesIO(jpg)).convert("RGB")).astype(int)
    m = (im[..., 0] > 190) & (im[..., 1] < 90) & (im[..., 2] > 190)
    if m.sum() < 12: return None
    ys, xs = np.nonzero(m)
    return xs.mean() / im.shape[1] * 1000, ys.mean() / im.shape[0] * 1000

WORDS = ["SAVE", "OPEN", "COPY", "EDIT", "VIEW", "HELP", "FIND", "UNDO", "PLAY", "STOP", "NEXT", "BACK"]
PIXELS = os.environ.get("FAKE_POINTS") == "pixel"  # a model that writes pixels whatever it is told

def quick_test(msgs, jpg):
    """Answers the pictures of buttons that Swoop tries new models with (see bench.rs)."""
    text = json.dumps(msgs[-1])
    W, H = Image.open(io.BytesIO(jpg)).size
    cols, rows = max((W - 32) // 208, 3), max((H - 64) // 164, 4); cw, ch = (W - 32) // cols, (H - 64) // rows
    for i in range(12):
        word, m = WORDS[(i * 5 + 3) % 12], (1 << 64) - 1
        if f"Click the {word} button once." not in text: continue
        # Two pictures ask for the same word. Only the right one has these buttons in it.
        for i in (i, i + 12):
          if i % 3 or i > 21: continue
          rng = [((i + 7) * 0x9E3779B97F4A7C15 & m) | 1]
          def nxt(k):
            r = rng[0]; r ^= r << 13 & m; r ^= r >> 7; r ^= r << 17 & m; rng[0] = r; return r % k
          slots, at = list(range(cols * rows)), {}
          for w in WORDS:
            j = nxt(len(slots)); s = slots[j]; slots[j] = slots[-1]; slots.pop()
            at[w] = 24 + s % cols * cw + nxt(max(cw - 112, 1)), 56 + s // cols * ch + nxt(max(ch - 46, 1))
          im = Image.open(io.BytesIO(jpg)).convert("L")
          if all(im.getpixel((x + 6, y + 17)) > 248 for x, y in at.values()):
            x, y = at[word]; return (x + 52) / W * 1000, (y + 17) / H * 1000

# A model that is always off: "DX DY" in thousandths of the screen.
OFF = [float(v) for v in os.environ.get("FAKE_OFF", "0 0").split()]

def say_click(t, jpg):
    W, H = Image.open(io.BytesIO(jpg)).size if PIXELS else (1000, 1000)
    t = t[0] + OFF[0], t[1] + OFF[1]
    return f"click {t[0] / 1000 * W:.0f} {t[1] / 1000 * H:.0f} target"

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *_): pass
    def js(self, code, v):
        b = json.dumps(v).encode()
        self.send_response(code); self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self):
        if "/models" in self.path:
            m = lambda id, name, p, c, i=("text", "image"): {"id": id, "name": name, "architecture": {"input_modalities": i, "output_modalities": ["text"]}, "pricing": {"prompt": p, "completion": c}}
            return self.js(200, {"data": [
                m("deepseek/deepseek-v4.1-flash-1214", "DeepSeek: V4.1 Flash", "0.0000001", "0.0000004"),
                m("google/gemini-3.6-flash", "Google: Gemini 3.6 Flash", "0.0000003", "0.0000025"),
                m("someone/words-only", "Words Only", "0", "0", ["text"]),
                m("example/large", "Example: Large", "0.000003", "0.000015"), m("example/free:free", "Example: Free", "0", "0"), m("example/auto", "Example: Auto", "-1", "-1"),
            ] + [m(f"example/filler-{i}", f"Example: Filler {i}", "0.000001", "0.000002") for i in range(200)]})
        ok = self.headers.get("authorization") == "Bearer sk-test"
        self.js(200 if ok else 401, {"data": {"limit_remaining": 4.2}} if ok else {"error": {"message": "bad key"}})
    def do_POST(self):
        global n, uncovered
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        # Models that refuse to answer with less thinking than this.
        least = {"acme/thinker": 1, "acme/deep-thinker": 2}.get(body.get("model"), 0)
        if {"none": 0, "minimal": 1}.get((body.get("reasoning") or {}).get("effort"), 9) < least:
            log(refused=body["reasoning"]["effort"])
            return self.js(400, {"error": {"message": "Reasoning is mandatory for this endpoint and cannot be disabled."}})
        if self.path.endswith("/audio/transcriptions"):
            wav = base64.b64decode(body["input_audio"]["data"])
            log(stt=len(wav), model=body["model"]); time.sleep(0.12)
            return self.js(200, {"text": os.environ.get("FAKE_SPEECH", "click the target")})
        jpg = image(body["messages"])
        open("/tmp/fake_last.jpg", "wb").write(jpg)
        json.dump(body["messages"], open("/tmp/fake_messages.json", "w"))
        r = {}
        with lock:
            if t := quick_test(body["messages"], jpg):
                r = {"text": say_click(t, jpg), "quick_test": True}
            elif script is not None:
                i = next((i for i, s in enumerate(script) if isinstance(s, str) or s.get("model") in (None, body["model"])), None)
                r = script.pop(i) if i is not None else {"text": "done script finished"}
                if isinstance(r, str): r = {"text": r}
            else:
                t = find_target(jpg)
                r = {"text": say_click(t, jpg) if t else ("done no target left" if uncovered else "uncover")}
                uncovered = not t
            n += 1
        log(n=n, model=body["model"], provider=body.get("provider"), effort=body.get("reasoning"), kb=len(jpg) // 1024, reply=r)
        if r.get("status", 200) != 200:
            return self.js(r["status"], {"error": {"message": "simulated"}})
        time.sleep(r.get("ttft", a.ttft) / 1000)
        self.send_response(200); self.send_header("content-type", "text/event-stream")
        self.send_header("transfer-encoding", "chunked"); self.end_headers()
        def ev(s):
            d = s.encode(); self.wfile.write(b"%x\r\n%s\r\n" % (len(d), d)); self.wfile.flush()
        try:
            ev(": OPENROUTER PROCESSING\n\n")
            text, sent = r["text"], 0
            for i in range(0, len(text), 4):
                if "cut" in r and sent >= r["cut"]:
                    ev('data: {"error":{"code":502,"message":"provider died"}}\n\n'); break
                ev("data: " + json.dumps({"provider": "Fake", "choices": [{"delta": {"content": text[i:i+4]}}]}) + "\n\n")
                sent += 4; time.sleep(a.gap / 1000)
            else:
                ev("data: " + json.dumps({"provider": "Fake", "choices": [{"delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 1500, "completion_tokens": 12, "cost": 0.0001}}) + "\n\n")
                ev("data: [DONE]\n\n")
            self.wfile.write(b"0\r\n\r\n")
        except (BrokenPipeError, ConnectionResetError):
            log(cancelled=True)

ThreadingHTTPServer.request_queue_size = 64
ThreadingHTTPServer(("127.0.0.1", a.port), H).serve_forever()
