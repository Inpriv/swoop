#!/usr/bin/python3
"""One button in the middle of an empty window. Writes where it is and how often it was pressed."""
import sys, json
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, GLib
class App(Gtk.Application):
    n = 0
    def do_activate(self):
        w = Gtk.ApplicationWindow(application=self, title="Button"); self.w = w
        self.b = Gtk.Button(label="Book it", halign=3, valign=3, width_request=110, height_request=36); self.b.connect("clicked", self.press)
        w.set_child(self.b); w.fullscreen(); w.present(); GLib.timeout_add(700, self.dump)
    def press(self, *_): self.n += 1; self.dump()
    def dump(self, *_):
        ok, p = self.b.compute_bounds(self.w); s = self.w.get_surface(); W, H = s.get_width(), s.get_height()
        json.dump({"at": [p.get_x() + p.get_width() / 2, p.get_y() + p.get_height() / 2], "size": [W, H], "pressed": self.n}, open(sys.argv[1], "w"))
App(application_id="test.button", flags=32).run([])
