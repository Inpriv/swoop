//! Any X11 window manager: XTest for input, shared memory for screenshots.

use super::wayland::Mem;
use super::{Desktop, Screen};
use crate::actions::Button;
use crate::image::Frame;
use crate::keys;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::time::Duration;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _, ImageFormat};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub struct X11 {
    conn: RustConnection,
    root: xproto::Window,
    size: (u16, u16),
    screens: Vec<Screen>,
    screen: Screen,
    seg: Option<(shm::Seg, Mem)>,
    /// keysym -> (keycode, needs shift)
    map: HashMap<u32, (u8, bool)>,
    /// Keycodes with nothing on them, borrowed for characters the layout lacks.
    spare: Vec<u8>,
    borrowed: Vec<(u8, u32)>,
    per_code: u8,
}

impl X11 {
    pub fn connect() -> Result<Self> {
        let (conn, n) = x11rb::connect(None).context("connecting to the X server")?;
        let s = &conn.setup().roots[n];
        let (root, size) = (s.root, (s.width_in_pixels, s.height_in_pixels));
        if conn.extension_information(x11rb::protocol::xtest::X11_EXTENSION_NAME)?.is_none() {
            bail!("the X server has no XTEST extension, so Swoop cannot move the mouse");
        }
        let mut me = Self {
            conn, root, size, screens: vec![], screen: Screen::default(), seg: None,
            map: HashMap::new(), spare: vec![], borrowed: vec![], per_code: 0,
        };
        me.read_keymap()?;
        me.read_screens()?;
        me.screen = me.screens[0].clone();
        Ok(me)
    }

    fn read_screens(&mut self) -> Result<()> {
        let mut v = vec![];
        if let Ok(r) = self.conn.randr_get_monitors(self.root, true).map_err(anyhow::Error::from).and_then(|c| Ok(c.reply()?)) {
            for m in r.monitors {
                let name = String::from_utf8_lossy(&self.conn.get_atom_name(m.name)?.reply()?.name).into_owned();
                let s = Screen { name, x: m.x as i32, y: m.y as i32, w: m.width as i32, h: m.height as i32 };
                if m.primary { v.insert(0, s) } else { v.push(s) }
            }
        }
        let g = self.conn.get_geometry(self.root)?.reply()?;
        if (g.width, g.height) != self.size {
            self.size = (g.width, g.height);
            self.seg = None;
        }
        if v.is_empty() {
            v.push(Screen { name: "screen".into(), x: 0, y: 0, w: self.size.0 as i32, h: self.size.1 as i32 });
        }
        self.screens = v;
        Ok(())
    }

    fn read_keymap(&mut self) -> Result<()> {
        let (min, max) = (self.conn.setup().min_keycode, self.conn.setup().max_keycode);
        let r = self.conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        self.per_code = r.keysyms_per_keycode;
        self.map.clear();
        self.spare.clear();
        for (i, syms) in r.keysyms.chunks(self.per_code as usize).enumerate() {
            let code = min + i as u8;
            if syms.iter().all(|s| *s == 0) || borrowed_before(syms) {
                self.spare.push(code);
                continue;
            }
            let (a, b) = (syms[0], syms.get(1).copied().unwrap_or(0));
            if a != 0 {
                self.map.entry(a).or_insert((code, false));
                // A lone letter means "shift gives the capital".
                if b == 0 {
                    if let Some(c) = char::from_u32(a).filter(|c| c.is_ascii_lowercase()) {
                        self.map.entry(c.to_ascii_uppercase() as u32).or_insert((code, true));
                    }
                }
            }
            if b != 0 {
                self.map.entry(b).or_insert((code, true));
            }
        }
        Ok(())
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
        self.conn.flush()?;
        Ok(())
    }

    fn tap(&self, code: u8, shift: bool) -> Result<()> {
        let sh = keys::SHIFT as u8 + 8;
        if shift {
            self.fake(xproto::KEY_PRESS_EVENT, sh, 0, 0)?;
        }
        self.fake(xproto::KEY_PRESS_EVENT, code, 0, 0)?;
        self.fake(xproto::KEY_RELEASE_EVENT, code, 0, 0)?;
        if shift {
            self.fake(xproto::KEY_RELEASE_EVENT, sh, 0, 0)?;
        }
        Ok(())
    }

    fn attach(&mut self) -> Result<()> {
        if self.seg.is_some() {
            return Ok(());
        }
        let mem = Mem::new(self.size.0 as usize * self.size.1 as usize * 4)?;
        let seg = self.conn.generate_id()?;
        self.conn.shm_attach_fd(seg, mem.fd.try_clone()?, false)?.check().context("sharing memory with the X server")?;
        self.seg = Some((seg, mem));
        Ok(())
    }
}

/// Spots keys an earlier run borrowed for special characters and, because it
/// was killed, never returned: the same accented or Unicode symbol on both
/// levels, which real layouts do not do.
fn borrowed_before(syms: &[u32]) -> bool {
    let a = syms[0];
    syms.get(1) == Some(&a) && (a & 0xff00_0000 == 0x0100_0000 || (0xa0..=0xff).contains(&a))
}

fn keysym(c: char) -> u32 {
    let cp = c as u32;
    if cp < 0x100 { cp } else { 0x0100_0000 | cp }
}

impl Desktop for X11 {
    fn backend(&self) -> &'static str {
        "x11"
    }
    fn screens(&self) -> Vec<Screen> {
        self.screens.clone()
    }
    fn screen(&self) -> Screen {
        self.screen.clone()
    }
    fn select(&mut self, name: &str) -> Result<()> {
        self.read_screens()?;
        self.screen = self.screens.iter().find(|s| s.name == name).unwrap_or(&self.screens[0]).clone();
        Ok(())
    }

    fn capture(&mut self) -> Result<Frame> {
        self.attach()?;
        let s = &self.screen;
        let (w, h) = (s.w.min(self.size.0 as i32 - s.x) as u16, s.h.min(self.size.1 as i32 - s.y) as u16);
        let (seg, mem) = self.seg.as_ref().unwrap();
        let r = self
            .conn
            .shm_get_image(self.root, s.x as i16, s.y as i16, w, h, !0, ImageFormat::Z_PIXMAP.into(), *seg, 0)?
            .reply()
            .context("taking a screenshot")?;
        if r.depth != 24 && r.depth != 32 {
            bail!("a {}-bit X display is not supported", r.depth);
        }
        let len = w as usize * h as usize * 4;
        let mut data = mem.bytes()[..len].to_vec();
        data.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        Ok(Frame { w: w as u32, h: h as u32, data })
    }

    fn pointer(&mut self, x: f64, y: f64) -> Result<()> {
        let s = &self.screen;
        let px = s.x + (x.clamp(0.0, 1.0) * s.w as f64).min(s.w as f64 - 1.0) as i32;
        let py = s.y + (y.clamp(0.0, 1.0) * s.h as f64).min(s.h as f64 - 1.0) as i32;
        self.fake(xproto::MOTION_NOTIFY_EVENT, 0, px as i16, py as i16)
    }
    fn sync(&mut self) -> Result<()> {
        self.conn.sync_check()
    }

    fn button(&mut self, b: &Button, down: bool) -> Result<()> {
        let n = match b {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
        };
        self.fake(if down { xproto::BUTTON_PRESS_EVENT } else { xproto::BUTTON_RELEASE_EVENT }, n, 0, 0)
    }
    fn wheel(&mut self, dy: i32, dx: i32) -> Result<()> {
        for (n, neg, pos) in [(dy, 4, 5), (dx, 6, 7)] {
            let b = if n < 0 { neg } else { pos };
            for _ in 0..n.abs() {
                self.fake(xproto::BUTTON_PRESS_EVENT, b, 0, 0)?;
                self.fake(xproto::BUTTON_RELEASE_EVENT, b, 0, 0)?;
            }
        }
        Ok(())
    }
    fn key(&mut self, code: u16, down: bool) -> Result<()> {
        // Shortcuts follow the user's layout: ctrl+a finds their "a" key.
        let mut kc = code as u8 + 8;
        if let Some((c, _, _)) = keys::US.iter().find(|(_, _, k)| *k == code) {
            if let Some((mapped, false)) = self.map.get(&keysym(*c)) {
                kc = *mapped;
            }
        }
        self.fake(if down { xproto::KEY_PRESS_EVENT } else { xproto::KEY_RELEASE_EVENT }, kc, 0, 0)
    }

    fn prepare_text(&mut self, s: &str) -> Result<()> {
        let mut need: Vec<u32> = s.chars().filter(|c| !c.is_control()).map(keysym).collect();
        need.sort_unstable();
        need.dedup();
        need.retain(|k| !self.map.contains_key(k) && !self.borrowed.iter().any(|b| b.1 == *k));
        if need.is_empty() {
            return Ok(());
        }
        if self.spare.is_empty() {
            bail!("the keyboard layout has no free keys for special characters");
        }
        for k in need {
            let code = if self.borrowed.len() < self.spare.len() {
                self.spare[self.borrowed.len()]
            } else {
                self.borrowed.remove(0).0
            };
            self.conn.change_keyboard_mapping(1, code, 2, &[k, k])?;
            self.borrowed.push((code, k));
        }
        self.conn.sync_check()?;
        // Clients re-read the layout when they see the change.
        std::thread::sleep(Duration::from_millis(40));
        Ok(())
    }

    fn type_char(&mut self, c: char) -> Result<()> {
        match c {
            '\n' => return self.tap(keys::ENTER as u8 + 8, false),
            '\t' => return self.tap(keys::TAB as u8 + 8, false),
            c if c.is_control() => return Ok(()),
            _ => {}
        }
        let k = keysym(c);
        if let Some((code, shift)) = self.map.get(&k) {
            return self.tap(*code, *shift);
        }
        if !self.borrowed.iter().any(|b| b.1 == k) {
            self.prepare_text(&c.to_string())?;
        }
        let code = self.borrowed.iter().find(|b| b.1 == k).context("no spare key")?.0;
        self.tap(code, false)
    }

    fn pointer_pos(&mut self) -> Option<(f64, f64)> {
        let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        let s = &self.screen;
        Some(((p.root_x as i32 - s.x) as f64 / s.w as f64, (p.root_y as i32 - s.y) as f64 / s.h as f64))
    }
}

trait SyncCheck {
    fn sync_check(&self) -> Result<()>;
}
impl SyncCheck for RustConnection {
    fn sync_check(&self) -> Result<()> {
        self.get_input_focus()?.reply()?;
        Ok(())
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        for (code, _) in &self.borrowed {
            let _ = self.conn.change_keyboard_mapping(1, *code, 2, &[0, 0]);
        }
        let _ = self.conn.flush();
    }
}
