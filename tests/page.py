#!/usr/bin/python3
"""A long page to scroll. Writes how far down it is, and the height of the window."""
import random, sys
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk
random.seed(1)
class App(Gtk.Application):
    def do_activate(self):
        w = Gtk.ApplicationWindow(application=self, title="Page"); t = Gtk.TextView(editable=False)
        t.get_buffer().set_text("\n".join(" ".join(random.choice(["scroll", "to", "the", "end", "of", "a", "very", "long", "page"]) for _ in range(random.randint(8, 40))) for _ in range(900)))
        s = Gtk.ScrolledWindow(child=t); w.set_child(s); a = s.get_vadjustment()
        save = lambda *_: open(sys.argv[1], "w").write(f"{a.get_value():.0f} {a.get_page_size():.0f}")
        a.connect("value-changed", save); a.connect("changed", save); w.fullscreen(); w.present()
App(application_id="test.page", flags=32).run([])
