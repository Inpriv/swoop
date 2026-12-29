#!/usr/bin/env python3
"""Plays the person in a GNOME test session (needs gnome-shell --unsafe-mode).
  gnome_tool.py shot FILE.png | eval JS | click X Y | move X Y | key CODE... | type TEXT | windows"""
import sys, time, json
import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
def call(name, path, iface, method, sig=None, *args):
    return bus.call_sync(name, path, iface, method, GLib.Variant(sig, args) if sig else None, None, 0, 15000, None).unpack()
def js(code):
    ok, out = call("org.gnome.Shell", "/org/gnome/Shell", "org.gnome.Shell", "Eval", "(s)", code)
    if not ok: raise SystemExit("eval failed: " + out)
    return json.loads(out) if out else None
def shot(f): return call("org.gnome.Shell.Screenshot", "/org/gnome/Shell/Screenshot", "org.gnome.Shell.Screenshot", "Screenshot", "(bbs)", True, False, f)
VDEV = """if (!global._t) { const s = global.stage.context?.get_backend?.().get_default_seat?.() ?? imports.gi.Clutter.get_default_backend().get_default_seat();
 global._t = {p: s.create_virtual_device(imports.gi.Clutter.InputDeviceType.POINTER_DEVICE), k: s.create_virtual_device(imports.gi.Clutter.InputDeviceType.KEYBOARD_DEVICE)}; } const T = global._t, now = imports.gi.GLib.get_monotonic_time();"""
def move(x, y): js(f"{VDEV} T.p.notify_absolute_motion(now, {x}, {y}); 1")
def click(x, y):
    move(x, y); time.sleep(.06)
    js(f"{VDEV} T.p.notify_button(now, 1, 1); 1"); time.sleep(.05); js(f"{VDEV} T.p.notify_button(now, 1, 0); 1")
def key(*codes):
    for c in codes: js(f"{VDEV} T.k.notify_key(now, {c}, 1); 1")
    time.sleep(.03)
    for c in reversed(codes): js(f"{VDEV} T.k.notify_key(now, {c}, 0); 1")
def type_(s):
    for ch in s: js(f"{VDEV} T.k.notify_keyval(now, {ord(ch)}, 1); T.k.notify_keyval(now, {ord(ch)}, 0); 1"); time.sleep(.01)
def windows(): return js("""global.get_window_actors().map(a => { const w = a.meta_window, r = w.get_frame_rect(); return {title: w.title, cls: w.get_wm_class(), or: w.is_override_redirect(), x11: w.get_client_type?.() == 1, layer: w.get_layer(), focus: w.has_focus(), above: w.above, r: [r.x, r.y, r.width, r.height], hidden: w.is_hidden?.() ?? null}; })""")
if __name__ == "__main__":
    a = sys.argv[1:]
    match a[0]:
        case "shot": print(shot(a[1]))
        case "eval": print(json.dumps(js(a[1])))
        case "click": click(*map(float, a[1:3]))
        case "move": move(*map(float, a[1:3]))
        case "key": key(*map(int, a[1:]))
        case "type": type_(a[1])
        case "windows": print("\n".join(json.dumps(w) for w in windows()))
