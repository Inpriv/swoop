#!/usr/bin/python3
"""A text box plus a Send button. Writes everything it receives to a file."""
import sys, json
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk
OUT = sys.argv[1]
class App(Gtk.Application):
    def do_activate(self):
        w = Gtk.ApplicationWindow(application=self, title=sys.argv[2] if len(sys.argv) > 2 else "Pad"); w.set_default_size(900, 600)
        b = Gtk.Box(orientation=1); self.t = Gtk.TextView(vexpand=True, monospace=True, accepts_tab=True)
        self.s = Gtk.Button(label="Send"); self.sent = 0
        self.t.get_buffer().connect("changed", self.dump); self.s.connect("clicked", self.send)
        b.append(self.t); b.append(self.s); w.set_child(b); w.fullscreen(); w.present(); self.t.grab_focus(); self.dump()
    def send(self, *_): self.sent += 1; self.dump()
    def dump(self, *_):
        t = self.t.get_buffer(); json.dump({"text": t.get_text(*t.get_bounds(), False), "sent": self.sent}, open(OUT, "w"))
App(application_id="test.pad", flags=32).run([])
