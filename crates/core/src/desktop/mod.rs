//! Seeing and driving the desktop. Three backends, all in-process: spawning
//! grim/ydotool for every step would cost more than the step itself.

mod kwin;
mod wayland;
mod wlr;
mod x11;

use crate::actions::Button;
use crate::image::Frame;
use anyhow::{anyhow, bail, Result};

#[derive(Debug, Clone, Default)]
pub struct Screen {
    pub name: String,
    /// Position and size in the compositor's logical coordinates.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub trait Desktop: Send {
    fn backend(&self) -> &'static str;
    fn screens(&self) -> Vec<Screen>;
    fn screen(&self) -> Screen;
    /// Switches capture and pointer to the named output, if it exists.
    fn select(&mut self, name: &str) -> Result<()>;
    fn capture(&mut self) -> Result<Frame>;
    /// Moves the pointer; `x` and `y` are fractions of the screen.
    fn pointer(&mut self, x: f64, y: f64) -> Result<()>;
    fn button(&mut self, b: &Button, down: bool) -> Result<()>;
    fn wheel(&mut self, dy: i32, dx: i32) -> Result<()>;
    fn key(&mut self, code: u16, down: bool) -> Result<()>;
    /// Makes sure every character in `s` can be typed.
    fn prepare_text(&mut self, _s: &str) -> Result<()> {
        Ok(())
    }
    fn type_char(&mut self, c: char) -> Result<()>;
    /// Returns once the desktop has processed everything sent so far. Without
    /// it, a key release can be lost when we disconnect, and the key repeats.
    fn sync(&mut self) -> Result<()>;
    /// Where the pointer is, when the desktop will say.
    fn pointer_pos(&mut self) -> Option<(f64, f64)> {
        None
    }
}

pub fn detect() -> &'static str {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET") {
        let d = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        if d.contains("kde") {
            "kwin"
        } else {
            "wlroots"
        }
    } else if set("DISPLAY") {
        "x11"
    } else {
        "none"
    }
}

pub fn connect(backend: &str) -> Result<Box<dyn Desktop>> {
    let auto = backend.is_empty() || backend == "auto";
    let pick = if auto { detect() } else { backend };
    match pick {
        "wlroots" | "wlr" => match wlr::Wlr::connect() {
            Ok(d) => Ok(Box::new(d)),
            // Plasma without XDG_CURRENT_DESKTOP, for example inside a bare session.
            Err(e) if auto => match kwin::Kwin::connect() {
                Ok(d) => Ok(Box::new(d)),
                Err(_) => Err(explain(e)),
            },
            Err(e) => Err(e),
        },
        "kwin" => Ok(Box::new(kwin::Kwin::connect()?)),
        "x11" => Ok(Box::new(x11::X11::connect()?)),
        "none" => bail!("no graphical session found (WAYLAND_DISPLAY and DISPLAY are both unset)"),
        other => bail!("unknown backend \"{other}\"; use wlroots, kwin or x11"),
    }
}

fn explain(e: anyhow::Error) -> anyhow::Error {
    let d = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if d.to_lowercase().contains("gnome") {
        return anyhow!(
            "GNOME on Wayland does not offer the screen and input protocols Swoop uses. \
             Hyprland, Sway, niri, KDE Plasma and X11 sessions work."
        );
    }
    e
}

pub(crate) fn now_ms() -> u32 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid, writable timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000) as u32
}
