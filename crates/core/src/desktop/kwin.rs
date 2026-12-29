//! KDE Plasma on Wayland. KWin has its own input protocol and a D-Bus
//! screenshot service. Both are limited to programs whose .desktop file asks
//! for them, which the package installs, so there is no permission pop-up.

use super::wayland::{dispatch_outputs, flush, Outputs};
use super::{Desktop, Screen};
use crate::actions::Button;
use crate::image::Frame;
use crate::keys;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use wayland_client::protocol::wl_registry;
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use zbus::zvariant::{Fd, OwnedValue, Value};

#[allow(non_upper_case_globals, non_camel_case_types, unused, clippy::all)]
mod fake_input {
    use wayland_client;
    pub mod __interfaces {
        wayland_scanner::generate_interfaces!("protocols/fake-input.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/fake-input.xml");
}
use fake_input::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;

#[derive(Default)]
struct State {
    outputs: Outputs,
    xdg: Option<ZxdgOutputManagerV1>,
    input: Option<OrgKdeKwinFakeInput>,
}

pub struct Kwin {
    conn: Connection,
    queue: EventQueue<State>,
    st: State,
    screen: Screen,
    input: OrgKdeKwinFakeInput,
    bus: zbus::blocking::Connection,
}

const NOT_ALLOWED: &str = "KWin has not authorised Swoop. Install the package (its .desktop file grants access), then log out and in once";

impl Kwin {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("connecting to KWin")?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut st = State::default();
        queue.roundtrip(&mut st)?;
        if let Some(x) = &st.xdg {
            for (id, (o, _)) in &st.outputs.list {
                x.get_xdg_output(o, &qh, *id);
            }
        }
        queue.roundtrip(&mut st)?;
        let input = st.input.clone().ok_or_else(|| anyhow!(NOT_ALLOWED))?;
        input.authenticate("Swoop".into(), "Controls the desktop when you ask it to".into());
        let (_, _, screen) = st.outputs.find("").context("no monitor is connected")?;
        let bus = zbus::blocking::Connection::session().context("connecting to the session D-Bus")?;
        Ok(Self { conn, queue, st, screen, input, bus })
    }

    fn keysym(&self, sym: u32) -> Result<()> {
        self.input.keyboard_keysym(sym, 1);
        self.input.keyboard_keysym(sym, 0);
        flush(&self.conn)
    }
}

impl Desktop for Kwin {
    fn backend(&self) -> &'static str {
        "kwin"
    }
    fn screens(&self) -> Vec<Screen> {
        self.st.outputs.screens()
    }
    fn screen(&self) -> Screen {
        self.screen.clone()
    }
    fn select(&mut self, name: &str) -> Result<()> {
        self.queue.roundtrip(&mut self.st)?;
        self.screen = self.st.outputs.find(name).context("no monitor is connected")?.2;
        Ok(())
    }

    fn capture(&mut self) -> Result<Frame> {
        let mut fds = [0i32; 2];
        // SAFETY: pipe2 fills both descriptors on success; each gets one owner.
        let (rd, wr) = unsafe {
            if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
                bail!("pipe: {}", std::io::Error::last_os_error());
            }
            libc::fcntl(fds[0], libc::F_SETPIPE_SZ, 1 << 20);
            (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
        };
        let mut opts: HashMap<&str, Value> = HashMap::new();
        opts.insert("include-cursor", false.into());
        opts.insert("native-resolution", true.into());
        let reply = self
            .bus
            .call_method(
                Some("org.kde.KWin.ScreenShot2"),
                "/org/kde/KWin/ScreenShot2",
                Some("org.kde.KWin.ScreenShot2"),
                "CaptureScreen",
                &(self.screen.name.as_str(), opts, Fd::from(&wr)),
            )
            .map_err(|e| {
                let s = e.to_string();
                if s.contains("NoAuthorized") || s.contains("not authorized") {
                    anyhow!(NOT_ALLOWED)
                } else {
                    anyhow!("KWin screenshot: {s}")
                }
            })?;
        drop(wr);
        let info: HashMap<String, OwnedValue> = reply.body().deserialize()?;
        let num = |k: &str| -> Result<u32> {
            info.get(k).and_then(|v| u32::try_from(v).ok()).with_context(|| format!("KWin screenshot: missing {k}"))
        };
        let (w, h, stride, format) = (num("width")?, num("height")?, num("stride")?, num("format")?);
        let len = stride as usize * h as usize;
        let mut raw = Vec::with_capacity(len);
        let mut file = std::fs::File::from(rd);
        wait_readable(&file)?;
        Read::by_ref(&mut file).take(len as u64).read_to_end(&mut raw)?;
        if raw.len() < len {
            bail!("KWin sent an incomplete screenshot");
        }
        // QImage formats: 4-6 are BGRX in memory, 16-18 are RGBX.
        let swap = match format {
            4..=6 => false,
            16..=18 => true,
            f => bail!("KWin sent an unknown image format ({f})"),
        };
        let row = w as usize * 4;
        let mut data = Vec::with_capacity(row * h as usize);
        for line in raw.chunks_exact(stride as usize) {
            data.extend_from_slice(&line[..row]);
        }
        if swap {
            data.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        }
        Ok(Frame { w, h, data })
    }

    fn pointer(&mut self, x: f64, y: f64) -> Result<()> {
        let s = &self.screen;
        self.input.pointer_motion_absolute(
            s.x as f64 + x.clamp(0.0, 0.9999) * s.w as f64,
            s.y as f64 + y.clamp(0.0, 0.9999) * s.h as f64,
        );
        flush(&self.conn)
    }
    fn sync(&mut self) -> Result<()> {
        self.queue.roundtrip(&mut self.st)?;
        Ok(())
    }

    fn button(&mut self, b: &Button, down: bool) -> Result<()> {
        let code = match b {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
        };
        self.input.button(code, down as u32);
        flush(&self.conn)
    }
    fn wheel(&mut self, dy: i32, dx: i32) -> Result<()> {
        for (n, axis) in [(dy, 0u32), (dx, 1)] {
            for _ in 0..n.abs() {
                self.input.axis(axis, 15.0 * n.signum() as f64);
            }
        }
        flush(&self.conn)
    }
    fn key(&mut self, code: u16, down: bool) -> Result<()> {
        self.input.keyboard_key(code as u32, down as u32);
        flush(&self.conn)
    }
    fn type_char(&mut self, c: char) -> Result<()> {
        let code = match c {
            '\n' => Some((keys::ENTER, false)),
            '\t' => Some((keys::TAB, false)),
            c if c.is_control() => return Ok(()),
            // Before Plasma 6.5 there is no keysym input; use US key positions.
            _ if self.input.version() < 6 => {
                Some(keys::us_char(c).with_context(|| format!("this Plasma version cannot type \"{c}\""))?)
            }
            _ => None,
        };
        let Some((k, shift)) = code else {
            let cp = c as u32;
            return self.keysym(if cp < 0x100 { cp } else { 0x0100_0000 | cp });
        };
        if shift {
            self.key(keys::SHIFT, true)?;
        }
        self.key(k, true)?;
        self.key(k, false)?;
        if shift {
            self.key(keys::SHIFT, false)?;
        }
        Ok(())
    }
}

fn wait_readable(f: &std::fs::File) -> Result<()> {
    let mut p = libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd.
    if unsafe { libc::poll(&mut p, 1, 3000) } <= 0 {
        bail!("KWin did not send the screenshot in time");
    }
    Ok(())
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(s: &mut Self, r: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match ev {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_output" => {
                    let o = r.bind(name, version.min(4), qh, name);
                    s.outputs.list.insert(name, (o, Default::default()));
                }
                "zxdg_output_manager_v1" => s.xdg = Some(r.bind(name, version.min(3), qh, ())),
                "org_kde_kwin_fake_input" => s.input = Some(r.bind(name, version.min(6), qh, ())),
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                s.outputs.list.remove(&name);
            }
            _ => {}
        }
    }
}

dispatch_outputs!(State);
delegate_noop!(State: OrgKdeKwinFakeInput);
