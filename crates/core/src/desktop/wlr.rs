//! Hyprland, Sway, niri, river, Wayfire, labwc and other compositors with the
//! wlroots protocols: screencopy, virtual pointer and virtual keyboard.

use super::wayland::{dispatch_outputs, flush, pump, Mem, Outputs};
use super::{now_ms, Desktop, Screen};
use crate::actions::Button;
use crate::image::Frame;
use crate::keys;
use anyhow::{bail, Context, Result};
use std::time::Duration;
use wayland_client::protocol::{wl_buffer, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct State {
    outputs: Outputs,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    xdg: Option<ZxdgOutputManagerV1>,
    copy: Option<ZwlrScreencopyManagerV1>,
    vptr: Option<ZwlrVirtualPointerManagerV1>,
    vkbd: Option<ZwpVirtualKeyboardManagerV1>,
    shot: Shot,
}

#[derive(Default)]
struct Shot {
    format: Option<(wl_shm::Format, u32, u32, u32)>,
    ready_to_copy: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

pub struct Wlr {
    conn: Connection,
    queue: EventQueue<State>,
    st: State,
    current: u32,
    screen: Screen,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    mods: u32,
    /// Characters outside the US layout, mapped onto spare key codes.
    extra: Vec<char>,
    buf: Option<(Mem, wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, (wl_shm::Format, u32, u32, u32))>,
}

impl Wlr {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("connecting to the Wayland compositor")?;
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

        let mut missing = vec![];
        if st.copy.is_none() {
            missing.push("wlr-screencopy (screenshots)");
        }
        if st.vptr.is_none() {
            missing.push("wlr-virtual-pointer (mouse)");
        }
        if st.vkbd.is_none() {
            missing.push("virtual-keyboard (typing)");
        }
        if !missing.is_empty() {
            bail!("this compositor does not offer {}", missing.join(", "));
        }
        let seat = st.seat.clone().context("the compositor has no seat")?;
        let (current, output, screen) = st.outputs.find("").context("no monitor is connected")?;
        let pointer = make_pointer(&st, &seat, &output, &qh);
        let keyboard = st.vkbd.as_ref().unwrap().create_virtual_keyboard(&seat, &qh, ());
        let mut me = Self { conn, queue, st, current, screen, pointer, keyboard, mods: 0, extra: vec![], buf: None };
        me.upload_keymap()?;
        Ok(me)
    }

    fn upload_keymap(&mut self) -> Result<()> {
        let text = keymap(&self.extra);
        let mut mem = Mem::new(text.len() + 1)?;
        mem.bytes_mut()[..text.len()].copy_from_slice(text.as_bytes());
        self.keyboard.keymap(1, mem.as_fd(), mem.len as u32);
        self.keyboard.modifiers(self.mods, 0, 0, 0);
        // The compositor maps the file while handling the request.
        self.queue.roundtrip(&mut self.st).context("the compositor rejected the keyboard layout")?;
        Ok(())
    }

    fn tap(&mut self, code: u16, shift: bool) -> Result<()> {
        if shift && self.mods & 1 == 0 {
            self.key(keys::SHIFT, true)?;
            self.key(code, true)?;
            self.key(code, false)?;
            return self.key(keys::SHIFT, false);
        }
        self.key(code, true)?;
        self.key(code, false)
    }

    fn refresh_screen(&mut self) {
        let name = self.screen.name.clone();
        if let Some((_, _, s)) = self.st.outputs.find(&name) {
            self.screen = s;
        }
    }
}

fn make_pointer(st: &State, seat: &wl_seat::WlSeat, output: &wayland_client::protocol::wl_output::WlOutput, qh: &QueueHandle<State>) -> ZwlrVirtualPointerV1 {
    use wayland_client::Proxy;
    let m = st.vptr.as_ref().unwrap();
    if m.version() >= 2 {
        m.create_virtual_pointer_with_output(Some(seat), Some(output), qh, ())
    } else {
        m.create_virtual_pointer(Some(seat), qh, ())
    }
}

impl Desktop for Wlr {
    fn backend(&self) -> &'static str {
        "wlroots"
    }
    fn screens(&self) -> Vec<Screen> {
        self.st.outputs.screens()
    }
    fn screen(&self) -> Screen {
        self.screen.clone()
    }

    fn select(&mut self, name: &str) -> Result<()> {
        // Also picks up monitors plugged in or rearranged since the last task.
        let known: Vec<u32> = self.st.outputs.list.keys().copied().collect();
        self.queue.roundtrip(&mut self.st)?;
        let qh = self.queue.handle();
        if let Some(x) = &self.st.xdg {
            for (id, (o, _)) in self.st.outputs.list.iter().filter(|(id, _)| !known.contains(id)) {
                x.get_xdg_output(o, &qh, *id);
            }
            self.queue.roundtrip(&mut self.st)?;
        }
        let (id, output, screen) = self.st.outputs.find(name).context("no monitor is connected")?;
        if id != self.current {
            self.pointer.destroy();
            let seat = self.st.seat.clone().context("the compositor has no seat")?;
            self.pointer = make_pointer(&self.st, &seat, &output, &qh);
            self.current = id;
        }
        self.screen = screen;
        flush(&self.conn)
    }

    fn capture(&mut self) -> Result<Frame> {
        for attempt in 0..3 {
            match self.try_capture() {
                Ok(Some(f)) => return Ok(f),
                Ok(None) => {} // "failed" event: the output changed; try again
                Err(e) if attempt == 2 => return Err(e),
                Err(e) => log::warn!("capture: {e:#}"),
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        bail!("the compositor refused to share the screen. On Hyprland, check ecosystem.enforce_permissions and allow swoopd")
    }

    fn pointer(&mut self, x: f64, y: f64) -> Result<()> {
        const N: u32 = 1 << 20;
        let f = |v: f64| (v.clamp(0.0, 0.99999) * N as f64) as u32;
        self.pointer.motion_absolute(now_ms(), f(x), f(y), N, N);
        self.pointer.frame();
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
        let s = if down { wl_pointer::ButtonState::Pressed } else { wl_pointer::ButtonState::Released };
        self.pointer.button(now_ms(), code, s);
        self.pointer.frame();
        flush(&self.conn)
    }

    fn wheel(&mut self, dy: i32, dx: i32) -> Result<()> {
        for (n, axis) in [(dy, wl_pointer::Axis::VerticalScroll), (dx, wl_pointer::Axis::HorizontalScroll)] {
            for _ in 0..n.abs() {
                self.pointer.axis_source(wl_pointer::AxisSource::Wheel);
                self.pointer.axis_discrete(now_ms(), axis, 15.0 * n.signum() as f64, n.signum());
                self.pointer.frame();
            }
        }
        flush(&self.conn)
    }

    fn key(&mut self, code: u16, down: bool) -> Result<()> {
        self.keyboard.key(now_ms(), code as u32, down as u32);
        let m = keys::mod_mask(code);
        if m != 0 {
            self.mods = if down { self.mods | m } else { self.mods & !m };
            self.keyboard.modifiers(self.mods, 0, 0, 0);
        }
        flush(&self.conn)
    }

    fn prepare_text(&mut self, s: &str) -> Result<()> {
        let new: Vec<char> = s
            .chars()
            .filter(|c| !c.is_control() && keys::us_char(*c).is_none() && !self.extra.contains(c))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let spare = spare_codes().count();
        for c in new {
            if self.extra.contains(&c) {
                continue;
            }
            if self.extra.len() == spare {
                self.extra.clear();
            }
            self.extra.push(c);
        }
        self.upload_keymap()
    }

    fn type_char(&mut self, c: char) -> Result<()> {
        match c {
            '\n' => return self.tap(keys::ENTER, false),
            '\t' => return self.tap(keys::TAB, false),
            c if c.is_control() => return Ok(()),
            _ => {}
        }
        if let Some((code, shift)) = keys::us_char(c) {
            return self.tap(code, shift);
        }
        let i = match self.extra.iter().position(|e| *e == c) {
            Some(i) => i,
            None => {
                self.prepare_text(&c.to_string())?;
                self.extra.iter().position(|e| *e == c).context("no spare key")?
            }
        };
        let code = spare_codes().nth(i).context("no spare key")?;
        self.tap(code, false)
    }
}

impl Wlr {
    fn try_capture(&mut self) -> Result<Option<Frame>> {
        self.refresh_screen();
        let qh = self.queue.handle();
        let (_, output, _) = self.st.outputs.find(&self.screen.name).context("no monitor is connected")?;
        self.st.shot = Shot::default();
        let frame = self.st.copy.as_ref().unwrap().capture_output(0, &output, &qh, ());
        let r = self.copy_frame(&frame, &qh);
        frame.destroy();
        r
    }

    fn copy_frame(&mut self, frame: &ZwlrScreencopyFrameV1, qh: &QueueHandle<State>) -> Result<Option<Frame>> {
        pump(&self.conn, &mut self.queue, &mut self.st, TIMEOUT, |s| s.shot.ready_to_copy || s.shot.failed)?;
        if self.st.shot.failed {
            return Ok(None);
        }
        let fmt = self.st.shot.format.context("no usable screenshot format")?;
        let (format, w, h, stride) = fmt;
        if self.buf.as_ref().is_none_or(|b| b.3 != fmt) {
            if let Some((_, pool, b, _)) = self.buf.take() {
                b.destroy();
                pool.destroy();
            }
            let mem = Mem::new((stride * h) as usize)?;
            let pool = self.st.shm.as_ref().context("no wl_shm")?.create_pool(mem.as_fd(), mem.len as i32, qh, ());
            let b = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, qh, ());
            self.buf = Some((mem, pool, b, fmt));
        }
        let buf = self.buf.as_ref().unwrap();
        frame.copy(&buf.2);
        pump(&self.conn, &mut self.queue, &mut self.st, TIMEOUT, |s| s.shot.ready || s.shot.failed)?;
        if self.st.shot.failed {
            return Ok(None);
        }
        Ok(Some(convert(buf.0.bytes(), format, w, h, stride, self.st.shot.y_invert)?))
    }
}

/// Converts any shm format compositors use for screenshots to packed BGRX.
fn convert(src: &[u8], format: wl_shm::Format, w: u32, h: u32, stride: u32, invert: bool) -> Result<Frame> {
    use wl_shm::Format as F;
    let (w, h, stride) = (w as usize, h as usize, stride as usize);
    let mut data = vec![0u8; w * h * 4];
    for (y, out) in data.chunks_exact_mut(w * 4).enumerate() {
        let row = if invert { h - 1 - y } else { y };
        let line = &src[row * stride..];
        let px = |out: &mut [u8], f: fn(u32) -> [u8; 3]| {
            for (o, i) in out.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                let [b, g, r] = f(u32::from_le_bytes([i[0], i[1], i[2], i[3]]));
                o.copy_from_slice(&[b, g, r, 255]);
            }
        };
        match format {
            F::Argb8888 | F::Xrgb8888 => out.copy_from_slice(&line[..w * 4]),
            F::Abgr8888 | F::Xbgr8888 => px(out, |p| [(p >> 16) as u8, (p >> 8) as u8, p as u8]),
            F::Rgba8888 | F::Rgbx8888 => px(out, |p| [(p >> 8) as u8, (p >> 16) as u8, (p >> 24) as u8]),
            F::Bgra8888 | F::Bgrx8888 => px(out, |p| [(p >> 24) as u8, (p >> 16) as u8, (p >> 8) as u8]),
            // 10-bit monitors.
            F::Xrgb2101010 | F::Argb2101010 => px(out, |p| [(p >> 2) as u8, (p >> 12) as u8, (p >> 22) as u8]),
            F::Xbgr2101010 | F::Abgr2101010 => px(out, |p| [(p >> 22) as u8, (p >> 12) as u8, (p >> 2) as u8]),
            F::Bgr888 => {
                for (o, i) in out.chunks_exact_mut(4).zip(line.chunks_exact(3)) {
                    o.copy_from_slice(&[i[2], i[1], i[0], 255]);
                }
            }
            F::Rgb888 => {
                for (o, i) in out.chunks_exact_mut(4).zip(line.chunks_exact(3)) {
                    o.copy_from_slice(&[i[0], i[1], i[2], 255]);
                }
            }
            other => bail!("unsupported screenshot format {other:?}"),
        }
    }
    Ok(Frame { w: w as u32, h: h as u32, data })
}

/// Key codes no real key in our layout uses. XKB codes stay under 256 for XWayland.
fn spare_codes() -> impl Iterator<Item = u16> {
    (128..=247u16).filter(|c| !keys::NAMED.iter().any(|(k, _)| k == c))
}

/// A self-contained layout, so typing does not depend on the user's own.
/// Letters keep their physical codes, which Electron and games look at.
fn keymap(extra: &[char]) -> String {
    use std::fmt::Write;
    let mut codes = String::new();
    let mut syms = String::new();
    let mut add = |code: u16, body: String| {
        let _ = writeln!(codes, "<K{0}> = {0};", code + 8);
        let _ = writeln!(syms, "key <K{}> {{ [ {body} ] }};", code + 8);
    };
    let u = |c: char| format!("U{:04X}", c as u32);
    for &(a, b, code) in keys::US {
        add(code, if a == b { u(a) } else { format!("{}, {}", u(a), u(b)) });
    }
    for &(code, sym) in keys::NAMED {
        add(code, sym.to_string());
    }
    for (c, code) in extra.iter().zip(spare_codes()) {
        add(code, u(*c));
    }
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"swoop\" {{ minimum = 8; maximum = 255;\n{codes}}};\n\
         xkb_types \"swoop\" {{ include \"complete\" }};\n\
         xkb_compatibility \"swoop\" {{ include \"complete\" }};\n\
         xkb_symbols \"swoop\" {{\n{syms}\
         modifier_map Shift {{ <K50>, <K62> }};\n\
         modifier_map Lock {{ <K66> }};\n\
         modifier_map Control {{ <K37>, <K105> }};\n\
         modifier_map Mod1 {{ <K64> }};\n\
         modifier_map Mod4 {{ <K133> }};\n}};\n}};\n"
    )
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(s: &mut Self, r: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match ev {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_output" => {
                    let o = r.bind(name, version.min(4), qh, name);
                    s.outputs.list.insert(name, (o, Default::default()));
                }
                "wl_shm" => s.shm = Some(r.bind(name, 1, qh, ())),
                "wl_seat" if s.seat.is_none() => s.seat = Some(r.bind(name, version.min(5), qh, ())),
                "zxdg_output_manager_v1" => s.xdg = Some(r.bind(name, version.min(3), qh, ())),
                "zwlr_screencopy_manager_v1" => s.copy = Some(r.bind(name, version.min(3), qh, ())),
                "zwlr_virtual_pointer_manager_v1" => s.vptr = Some(r.bind(name, version.min(2), qh, ())),
                "zwp_virtual_keyboard_manager_v1" => s.vkbd = Some(r.bind(name, 1, qh, ())),
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                s.outputs.list.remove(&name);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(s: &mut Self, f: &ZwlrScreencopyFrameV1, ev: zwlr_screencopy_frame_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use wayland_client::Proxy;
        use zwlr_screencopy_frame_v1::{Event, Flags};
        match ev {
            Event::Buffer { format: WEnum::Value(fmt), width, height, stride } => {
                s.shot.format = Some((fmt, width, height, stride));
                if f.version() < 3 {
                    s.shot.ready_to_copy = true;
                }
            }
            Event::BufferDone => s.shot.ready_to_copy = true,
            Event::Flags { flags: WEnum::Value(v) } => s.shot.y_invert = v.contains(Flags::YInvert),
            Event::Ready { .. } => s.shot.ready = true,
            Event::Failed => s.shot.failed = true,
            _ => {}
        }
    }
}

dispatch_outputs!(State);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: ZwlrScreencopyManagerV1);
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);
delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
