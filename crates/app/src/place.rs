//! Putting windows where they belong: layer-shell on Wayland, and plain
//! unmanaged windows on X11.

use gtk::{cairo, gdk, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Layer-shell, checked only on Wayland; the library complains loudly elsewhere.
fn layer_shell() -> bool {
    let x11 = gdk::Display::default().is_some_and(|d| d.is::<gdk_x11::X11Display>());
    !x11 && gtk4_layer_shell::is_supported()
}

pub fn monitor(name: &str) -> Option<gdk::Monitor> {
    let list = gdk::Display::default()?.monitors();
    let all: Vec<gdk::Monitor> = (0..list.n_items()).filter_map(|i| list.item(i).and_downcast()).collect();
    all.iter().find(|m| m.connector().as_deref() == Some(name)).or(all.first()).cloned()
}

pub enum Shell {
    Layer,
    X11(X11),
}

pub struct X11 {
    conn: RustConnection,
    root: u32,
    /// The window that had focus before we took it.
    previous: Cell<u32>,
    gnome: bool,
}

thread_local! {
    static SHELL: RefCell<Option<std::rc::Rc<Shell>>> = const { RefCell::new(None) };
}

pub fn shell() -> std::rc::Rc<Shell> {
    SHELL.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                std::rc::Rc::new(if layer_shell() {
                    Shell::Layer
                } else {
                    let (conn, n) = x11rb::connect(None).expect("an X11 connection");
                    let root = conn.setup().roots[n].root;
                    Shell::X11(X11 { conn, root, previous: Cell::new(0), gnome: swoop_core::desktop::detect() == "gnome" })
                })
            })
            .clone()
    })
}

/// True when some way of floating above other windows exists.
pub fn supported() -> bool {
    layer_shell() || gdk::Display::default().is_some_and(|d| d.is::<gdk_x11::X11Display>())
}

fn xid(w: &gtk::Window) -> Option<u32> {
    Some(w.surface()?.downcast::<gdk_x11::X11Surface>().ok()?.xid() as u32)
}

fn unmanage(x: &X11, w: &gtk::Window) {
    WidgetExt::realize(w);
    if let Some(id) = xid(w) {
        let on = xproto::ChangeWindowAttributesAux::new().override_redirect(1);
        let _ = x.conn.change_window_attributes(id, &on);
        let _ = x.conn.sync();
    }
}

/// The bar: floats at the bottom or top centre.
pub fn setup_bar(w: &gtk::Window) {
    match &*shell() {
        Shell::Layer => {
            w.init_layer_shell();
            w.set_namespace(Some("swoop"));
            w.set_layer(Layer::Overlay);
            // Ignore panels, so the bar is exactly where we say it is.
            w.set_exclusive_zone(-1);
            w.set_anchor(Edge::Bottom, true);
            w.set_keyboard_mode(KeyboardMode::None);
        }
        Shell::X11(x) => unmanage(x, w),
    }
}

/// The full-screen pointer overlay, which never receives input.
pub fn setup_overlay(w: &gtk::Window) {
    match &*shell() {
        Shell::Layer => {
            w.init_layer_shell();
            w.set_namespace(Some("swoop-pointer"));
            w.set_layer(Layer::Overlay);
            w.set_exclusive_zone(-1);
            for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                w.set_anchor(e, true);
            }
            w.set_keyboard_mode(KeyboardMode::None);
        }
        Shell::X11(x) => unmanage(x, w),
    }
    w.connect_map(|w| {
        if let Some(s) = w.surface() {
            s.set_input_region(Some(&cairo::Region::create()));
        }
    });
}

pub fn on_monitor(w: &gtk::Window, m: &gdk::Monitor) {
    if let Shell::Layer = &*shell() {
        if w.monitor().as_ref() != Some(m) {
            w.set_monitor(Some(m));
        }
    }
}

/// Moves the bar and returns its place on the monitor, in pixels.
pub fn position_bar(w: &gtk::Window, m: &gdk::Monitor, size: (i32, i32), top: bool) -> (f64, f64) {
    const GAP: i32 = 6;
    let g = m.geometry();
    let x = (g.width() - size.0) / 2;
    let y = if top { GAP } else { g.height() - size.1 - GAP };
    match &*shell() {
        Shell::Layer => {
            w.set_anchor(Edge::Top, top);
            w.set_anchor(Edge::Bottom, !top);
            w.set_margin(if top { Edge::Top } else { Edge::Bottom }, GAP);
        }
        Shell::X11(s) => {
            if let Some(id) = xid(w) {
                // GTK counts in logical pixels, the X server in real ones.
                let k = w.scale_factor();
                let c = xproto::ConfigureWindowAux::new().x((g.x() + x) * k).y((g.y() + y) * k).stack_mode(xproto::StackMode::ABOVE);
                let _ = s.conn.configure_window(id, &c);
                let _ = s.conn.flush();
            }
        }
    }
    (x as f64, y as f64)
}

/// On X11 nothing resizes an unmanaged window for us, and doing it ourselves
/// tears. The window keeps one size there; its empty part is transparent, and
/// shaped away so clicks (and screens without a compositor) ignore it.
pub const X11_SIZE: (i32, i32) = (680, 720);

pub fn fixed_size() -> bool {
    matches!(&*shell(), Shell::X11(_))
}

pub fn shape(w: &gtk::Window, parts: &[cairo::RectangleInt], outline_too: bool) {
    let Shell::X11(s) = &*shell() else { return };
    let Some(id) = xid(w) else { return };
    use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
    let scale = w.scale_factor();
    let r: Vec<xproto::Rectangle> = parts
        .iter()
        .map(|p| xproto::Rectangle {
            x: (p.x() * scale) as i16,
            y: (p.y() * scale) as i16,
            width: (p.width() * scale) as u16,
            height: (p.height() * scale) as u16,
        })
        .collect();
    let mut kinds = vec![SK::INPUT];
    if outline_too {
        kinds.push(SK::BOUNDING);
    }
    for k in kinds {
        let _ = s.conn.shape_rectangles(SO::SET, k, xproto::ClipOrdering::UNSORTED, id, 0, 0, &r);
    }
    let _ = s.conn.flush();
}

pub fn position_overlay(w: &gtk::Window, m: &gdk::Monitor) {
    if let Shell::X11(s) = &*shell() {
        let g = m.geometry();
        // Without a window manager GTK would make it only as big as what is in it.
        w.set_size_request(g.width(), g.height());
        if let Some(id) = xid(w) {
            let k = w.scale_factor();
            let c = xproto::ConfigureWindowAux::new().x(g.x() * k).y(g.y() * k).stack_mode(xproto::StackMode::ABOVE);
            let _ = s.conn.configure_window(id, &c);
            let _ = s.conn.flush();
        }
    }
}

/// Takes or returns the keyboard.
pub fn keyboard(w: &gtk::Window, grab: bool) {
    match &*shell() {
        Shell::Layer => {
            let m = if grab { KeyboardMode::Exclusive } else { KeyboardMode::None };
            if w.keyboard_mode() != m {
                w.set_keyboard_mode(m);
            }
        }
        Shell::X11(s) => {
            let Some(id) = xid(w) else { return };
            let current = s.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).map_or(0, |r| r.focus);
            if grab {
                if current != id {
                    s.previous.set(current);
                }
                let _ = s.conn.set_input_focus(xproto::InputFocus::PARENT, id, x11rb::CURRENT_TIME);
            } else if s.previous.get() != 0 || s.gnome && current == id {
                let p = s.previous.replace(0);
                // X11 doesn't know GNOME's other windows. When the root window gets
                // focus, GNOME gives it back to the window that was in use.
                let to = if p > 1 && !s.gnome { p } else { s.root };
                let _ = s.conn.set_input_focus(xproto::InputFocus::PARENT, to, x11rb::CURRENT_TIME);
            }
            let _ = s.conn.sync();
        }
    }
}
