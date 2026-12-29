#!/usr/bin/python3
"""Aim trainer: a new target appears only after the last one is clicked.
Prints one JSON line per hit, so loop time can be measured from outside."""
import json, random, sys, time
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, Gdk
N = int(sys.argv[1]) if len(sys.argv) > 1 else 30
SIZE = int(sys.argv[2]) if len(sys.argv) > 2 else 44
random.seed(4)
class App(Gtk.Application):
    def do_activate(self):
        w = Gtk.ApplicationWindow(application=self, title="Aim trainer"); w.set_default_size(1200, 700)
        if "--full" in sys.argv: w.fullscreen()
        self.a = Gtk.DrawingArea(); self.a.set_draw_func(self.draw); w.set_child(self.a)
        g = Gtk.GestureClick(); g.connect("pressed", self.press); self.a.add_controller(g)
        self.f, self.hits, self.miss, self.t = (0.5, 0.5), 0, 0, None
        w.present()
    def pos(self):
        W, H = self.a.get_width(), self.a.get_height()
        return SIZE + self.f[0] * (W - 2 * SIZE), SIZE + self.f[1] * (H - 2 * SIZE)
    def draw(self, _, cr, W, H):
        cr.set_source_rgb(.93, .94, .95); cr.paint()
        if self.hits < N:
            x, y = self.pos(); cr.set_source_rgb(1, 0, 1); cr.arc(x, y, SIZE / 2, 0, 7); cr.fill()
    def press(self, _g, _n, x, y):
        tx, ty = self.pos(); d = ((x - tx) ** 2 + (y - ty) ** 2) ** .5
        now = time.time()
        if d <= SIZE / 2 and self.hits < N:
            self.hits += 1
            print(json.dumps({"hit": self.hits, "ms": round((now - self.t) * 1000, 1) if self.t else None, "off_px": round(d, 1)}), flush=True)
            self.t = now; self.f = (random.random(), random.random()); self.a.queue_draw()
        else:
            self.miss += 1; print(json.dumps({"miss": self.miss, "off_px": round(d, 1)}), flush=True)
App(application_id="test.aim", flags=32).run([])
