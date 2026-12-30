//! Hides the user's own mouse pointer while Swoop's is on the screen.
//!
//! An invisible pointer must never outlive a task. On X11 it comes back when the
//! connection that hid it closes. On GNOME our extension hides it, and shows it again
//! when Swoop is gone or has not asked again for a while.

use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use swoop_core::config::Config;
use x11rb::rust_connection::RustConnection;

/// Well below the ten seconds the extension waits.
const AGAIN: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Cursor {
    hidden: Cell<bool>,
    wanted: Cell<bool>,
    x11: RefCell<Option<RustConnection>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Cursor {
    /// Decides for the task that starts now.
    pub fn prepare(&self) {
        // Without the pause on a moved mouse, there would be no way to get at it.
        self.wanted.set(supported() && Config::load().is_ok_and(|c| c.screen.hide_cursor && c.safety.yield_to_mouse) && swoop_core::takeover::source() != "none");
    }

    pub fn hide(self: &Rc<Self>) {
        if !self.wanted.get() || self.hidden.replace(true) {
            return;
        }
        if desktop() == "x11" {
            match hide_x11() {
                Ok(c) => drop(self.x11.replace(Some(c))),
                Err(e) => log::warn!("could not hide the mouse pointer: {e:#}"),
            }
            return;
        }
        gnome(true);
        let me = self.clone();
        let again = glib::timeout_add_local(AGAIN, move || {
            if me.hidden.get() {
                gnome(true);
            }
            glib::ControlFlow::Continue
        });
        self.timer.replace(Some(again));
    }

    pub fn show(&self) {
        if !self.hidden.replace(false) {
            return;
        }
        if let Some(t) = self.timer.take() {
            t.remove();
            gnome(false);
        }
        self.x11.replace(None);
    }
}

pub fn supported() -> bool {
    matches!(desktop(), "gnome" | "x11")
}

fn desktop() -> &'static str {
    swoop_core::desktop::detect()
}

fn gnome(hide: bool) {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
    // The first call can meet an extension that is off, or older than this.
    let done = |r: Result<glib::Variant, glib::Error>| drop(r.inspect_err(|e| log::debug!("mouse pointer: {e}")));
    let name = "io.github.swoop.Windows";
    bus.call(Some(name), "/io/github/swoop/Windows", name, "HidePointer", Some(&(hide,).to_variant()), None, gio::DBusCallFlags::NO_AUTO_START, 2000, gio::Cancellable::NONE, done);
}

fn hide_x11() -> anyhow::Result<RustConnection> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xfixes::ConnectionExt;
    let (c, n) = x11rb::connect(None)?;
    c.xfixes_query_version(5, 0)?.reply()?;
    c.xfixes_hide_cursor(c.setup().roots[n].root)?.check()?;
    Ok(c)
}
