//! GNOME on Wayland. Everything goes through the desktop portal, the way GNOME
//! means it to: a window asks once whether Swoop may see and control the screen,
//! GNOME remembers the answer, and its top bar shows when sharing is on. Swoop
//! opens the connection when a task starts and closes it when the task ends.

mod clipboard;
pub(crate) mod dl;
mod keymap;
mod stream;

use super::{Desktop, Screen};
use crate::actions::Button;
use crate::image::Frame;
use crate::keys;
use anyhow::{anyhow, bail, Context, Result};
use clipboard::Clipboard;
use keymap::{Key, Keymap};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use stream::Stream;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const CAST: &str = "org.freedesktop.portal.ScreenCast";

type Dict = HashMap<String, OwnedValue>;
type Options<'a> = HashMap<&'a str, Value<'a>>;

pub struct Gnome {
    bus: Connection,
    wayland: Option<wayland_client::Connection>,
    screens: Vec<Screen>,
    /// PipeWire nodes, in the same order as `screens`.
    nodes: Vec<u32>,
    at: usize,
    session: Option<Session>,
    keymap: Keymap,
    clip: Option<Clipboard>,
    /// When we last pasted. The app puts it in place a moment later, so the next
    /// key press has to wait for it, or it would land in front.
    pasted: Option<Instant>,
    /// Characters typed since we last checked that GNOME keeps up.
    typed: u32,
}

struct Session {
    path: OwnedObjectPath,
    stream: Stream,
    /// Set when the user stops sharing from GNOME's top bar.
    closed: Arc<AtomicBool>,
    /// Where we last put the pointer, in the screen's own units.
    at: Option<(f64, f64)>,
    /// Keys and buttons that are down, so nothing sticks if we stop.
    down: Vec<(&'static str, i32)>,
}

/// GNOME's permissions, one line for each set of monitors: the token GNOME gave us,
/// a tab, and the monitors. A token brings nothing back while one of its monitors is
/// missing, so a laptop needs one for its dock and one for the road.
struct Permits(PathBuf);

impl Permits {
    fn new() -> Self {
        Self(crate::config::state_dir().join("gnome-permission"))
    }
    fn get(&self, set: &str) -> Option<String> {
        let all = std::fs::read_to_string(&self.0).ok()?;
        all.lines().filter_map(|l| l.split_once('\t')).find(|l| l.1 == set && !l.0.is_empty()).map(|l| l.0.to_string())
    }
    fn put(&self, set: &str, token: Option<&str>) {
        let old = std::fs::read_to_string(&self.0).unwrap_or_default();
        let mut lines: Vec<String> = old.lines().filter(|l| l.split_once('\t').is_some_and(|l| l.1 != set)).map(String::from).collect();
        lines.extend(token.map(|t| format!("{t}\t{set}")));
        // The newest are at the end.
        let text: String = lines.iter().skip(lines.len().saturating_sub(12)).map(|l| format!("{l}\n")).collect();
        let _ = std::fs::create_dir_all(self.0.parent().unwrap());
        if let Err(e) = std::fs::write(&self.0, text) {
            log::warn!("could not remember GNOME's permission: {e}");
        }
    }
}

/// Names a set of monitors, wherever they are and in whatever order.
fn set_name(all: &[Monitor]) -> String {
    let mut v: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
    v.sort_unstable();
    v.join(" + ").replace(['\t', '\n'], " ")
}

impl Gnome {
    pub fn connect() -> Result<Self> {
        let bus = Connection::session().context("connecting to the session D-Bus")?;
        // Tells GNOME our name, so its window says who is asking. Older portals
        // don't have this and say "An app".
        let _ = bus.call_method(Some(PORTAL), PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &("io.github.swoop.Swoop", Options::new()));
        for i in [REMOTE, CAST] {
            let v = bus.call_method(Some(PORTAL), PATH, Some("org.freedesktop.DBus.Properties"), "Get", &(i, "version"));
            // 0 means the portal runs but found GNOME's part missing.
            let v = v.ok().and_then(|r| u32::try_from(r.body().deserialize::<Value>().ok()?).ok()).unwrap_or(0);
            if v == 0 {
                bail!("GNOME's screen sharing is not available. Install xdg-desktop-portal and xdg-desktop-portal-gnome, then log out and in");
            }
        }
        let screens = monitors(&bus).unwrap_or_default().into_iter().map(|m| m.screen).collect();
        let wayland = wayland_client::Connection::connect_to_env().ok();
        Ok(Self { bus, wayland, screens, nodes: vec![], at: 0, session: None, keymap: Keymap { keys: HashMap::new(), altgr: 100 }, clip: None, pasted: None, typed: 0 })
    }

    /// Opens the session if it isn't. The first time, GNOME asks the user.
    fn session(&mut self) -> Result<&mut Session> {
        if self.session.as_ref().is_some_and(|s| s.closed.load(Ordering::Relaxed)) {
            self.close();
            bail!("Screen sharing was turned off in GNOME, so Swoop stopped");
        }
        if self.session.is_none() {
            let set = set_name(&monitors(&self.bus).unwrap_or_default());
            let token = Permits::new().get(&set);
            let r = self.open(token.as_deref(), &set);
            if token.is_some() && r.as_ref().is_err_and(|e| e.to_string() == NO_SCREEN) {
                // GNOME no longer knows this permission. Ask again.
                Permits::new().put(&set, None);
                self.open(None, &set)?;
            } else {
                r?;
            }
        }
        Ok(self.session.as_mut().unwrap())
    }

    fn open(&mut self, token: Option<&str>, set: &str) -> Result<()> {
        let bus = self.bus.clone();
        let name = unique("session");
        let got = request(&bus, REMOTE, "CreateSession", None, Options::from([("session_handle_token", Value::from(name))]))?;
        let path = got.get("session_handle").and_then(|v| String::try_from(v.try_clone().ok()?).ok()).context("the portal opened no session")?;
        let path = OwnedObjectPath::try_from(path)?;
        let r = self.start(&bus, &path, token, set);
        if r.is_err() {
            close_session(&bus, &path);
        }
        r
    }

    fn start(&mut self, bus: &Connection, path: &OwnedObjectPath, token: Option<&str>, set: &str) -> Result<()> {
        const KEYBOARD_AND_POINTER: u32 = 3;
        const MONITORS: u32 = 1;
        const HIDE_CURSOR: u32 = 1;
        const UNTIL_REVOKED: u32 = 2;
        let mut o = Options::from([("types", KEYBOARD_AND_POINTER.into()), ("persist_mode", UNTIL_REVOKED.into())]);
        if let Some(t) = token {
            o.insert("restore_token", t.into());
        }
        let r = request(bus, REMOTE, "SelectDevices", Some(path), o);
        if token.is_some() && r.is_err() {
            bail!(NO_SCREEN); // GNOME can't make sense of the token.
        }
        r?;
        let o = Options::from([("types", MONITORS.into()), ("multiple", true.into()), ("cursor_mode", HIDE_CURSOR.into())]);
        request(bus, CAST, "SelectSources", Some(path), o)?;
        let got = request(bus, REMOTE, "Start", Some(path), Options::new())?;

        let num = |k: &str| got.get(k).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
        if num("devices") & KEYBOARD_AND_POINTER != KEYBOARD_AND_POINTER {
            // Remembering this answer would lock the user out of changing it.
            Permits::new().put(set, None);
            bail!("Swoop may see the screen but not use it. Try again and turn on \"Allow Remote Interaction\" in GNOME's window before pressing Share");
        }
        // Each token works once; the answer brings the next one.
        let next = got.get("restore_token").and_then(|v| String::try_from(v.try_clone().ok()?).ok());
        Permits::new().put(set, next.as_deref());
        type Streams = Vec<(u32, Dict)>;
        let streams: Streams = got.get("streams").context(NO_SCREEN)?.try_clone()?.try_into()?;
        let known = monitors(bus).unwrap_or_default();
        let mut found: Vec<(bool, Screen, u32)> = streams
            .into_iter()
            .map(|(node, p)| {
                let pair = |k: &str| p.get(k).and_then(|v| <(i32, i32)>::try_from(v.try_clone().ok()?).ok());
                let (x, y) = pair("position").unwrap_or((0, 0));
                let (w, h) = pair("size").unwrap_or((1920, 1080));
                let m = known.iter().find(|m| (m.screen.x, m.screen.y) == (x, y));
                let name = m.map_or(format!("screen-{node}"), |m| m.screen.name.clone());
                (m.is_some_and(|m| m.primary), Screen { name, x, y, w, h }, node)
            })
            .collect();
        if found.is_empty() {
            bail!(NO_SCREEN);
        }
        found.sort_by_key(|f| !f.0);
        let want = self.screens.get(self.at).map(|s| s.name.clone());
        (self.screens, self.nodes) = found.into_iter().map(|(_, s, n)| (s, n)).unzip();
        self.at = self.screens.iter().position(|s| Some(&s.name) == want.as_ref()).unwrap_or(0);

        let closed = Arc::new(AtomicBool::new(false));
        watch_closed(bus, path, closed.clone());
        let stream = self.record(path)?;
        self.keymap = Keymap::current().or_else(|e| {
            log::warn!("keyboard layout: {e:#}");
            Keymap::build("us", "", "")
        })?;
        self.session = Some(Session { path: path.clone(), stream, closed, at: None, down: vec![] });
        Ok(())
    }

    fn record(&self, session: &OwnedObjectPath) -> Result<Stream> {
        let r = self.bus.call_method(Some(PORTAL), PATH, Some(CAST), "OpenPipeWireRemote", &(session, Options::new()))?;
        let fd: OwnedFd = r.body().deserialize()?;
        Stream::open(fd.into(), self.nodes[self.at])
    }

    /// Sends one input event. Waiting for each answer keeps them in order: the
    /// portal hands simultaneous calls to different threads.
    fn notify<B: serde::Serialize + zbus::zvariant::DynamicType>(&mut self, method: &'static str, body: impl FnOnce(ObjectPath<'static>) -> B) -> Result<()> {
        let bus = self.bus.clone();
        let path = self.session()?.path.clone().into_inner();
        match bus.call_method(Some(PORTAL), PATH, Some(REMOTE), method, &body(path)) {
            Ok(_) => Ok(()),
            Err(e) => {
                // Stopped from the top bar an instant ago.
                std::thread::sleep(Duration::from_millis(30));
                self.session()?;
                Err(anyhow!("GNOME refused an input event: {e}"))
            }
        }
    }

    fn press(&mut self, method: &'static str, code: i32, down: bool) -> Result<()> {
        self.notify(method, |s| (s, Options::new(), code, down as u32))?;
        if let Some(s) = &mut self.session {
            s.down.retain(|d| *d != (method, code));
            if down {
                s.down.push((method, code));
            }
        }
        Ok(())
    }

    fn tap(&mut self, k: Key) -> Result<()> {
        let altgr = self.keymap.altgr;
        let mods = [(k.shift, keys::SHIFT), (k.altgr, altgr)];
        for (_, m) in mods.iter().filter(|m| m.0) {
            self.press(KEY, *m as i32, true)?;
        }
        self.press(KEY, k.code as i32, true)?;
        self.press(KEY, k.code as i32, false)?;
        for (_, m) in mods.iter().rev().filter(|m| m.0) {
            self.press(KEY, *m as i32, false)?;
        }
        Ok(())
    }

    fn paste(&mut self, text: &str) -> Result<()> {
        let mut clip = match self.clip.take() {
            Some(c) => c,
            None => Clipboard::open()?,
        };
        const INSERT: u16 = 110;
        let patience = Duration::from_millis(700) + self.pace() * 10;
        let r = clip.paste(text, patience, || self.tap(Key { code: INSERT, shift: true, altgr: false }));
        self.clip = Some(clip);
        self.pasted = Some(Instant::now());
        r
    }

    /// Waits until a paste is in place, before anything that must come after it.
    fn let_paste_land(&mut self) {
        if let Some(at) = self.pasted.take() {
            let needed = Duration::from_millis(80) + self.pace() * 3;
            std::thread::sleep(needed.saturating_sub(at.elapsed()));
        }
    }

    fn give_back_clipboard(&mut self) {
        if let Some(c) = &mut self.clip {
            c.restore();
        }
    }

    fn close(&mut self) {
        self.let_paste_land();
        self.give_back_clipboard();
        let Some(s) = self.session.take() else { return };
        if !s.closed.load(Ordering::Relaxed) {
            for (method, code) in s.down.iter().rev() {
                let _ = self.bus.call_method(Some(PORTAL), PATH, Some(REMOTE), *method, &(&s.path, Options::new(), code, 0u32));
            }
            let _ = settle(&self.bus, self.wayland.as_ref());
        }
        drop(s.stream);
        close_session(&self.bus, &s.path);
    }
}

const NO_SCREEN: &str = "GNOME shared no screen";
const KEY: &str = "NotifyKeyboardKeycode";
const BUTTON: &str = "NotifyPointerButton";

impl Desktop for Gnome {
    fn backend(&self) -> &'static str {
        "GNOME"
    }
    fn screens(&self) -> Vec<Screen> {
        self.screens.clone()
    }
    fn screen(&self) -> Screen {
        self.screens.get(self.at).cloned().unwrap_or_default()
    }
    fn select(&mut self, name: &str) -> Result<()> {
        self.session()?;
        let at = self.screens.iter().position(|s| s.name == name).unwrap_or(0);
        if at != self.at {
            self.at = at;
            let path = self.session()?.path.clone();
            let stream = self.record(&path)?;
            self.session()?.stream = stream;
        }
        Ok(())
    }

    fn capture(&mut self) -> Result<Frame> {
        match self.session()?.stream.frame() {
            Ok(f) => Ok(f),
            Err(e) => {
                std::thread::sleep(Duration::from_millis(30));
                self.session()?;
                Err(e)
            }
        }
    }

    fn pointer(&mut self, x: f64, y: f64) -> Result<()> {
        let session = self.session()?;
        let (size, held, was) = (session.stream.size(), session.down.iter().any(|d| d.0 == BUTTON), session.at);
        let (s, node) = (self.screen(), self.nodes[self.at]);
        let to = (x.clamp(0.0, 0.9999) * s.w as f64, y.clamp(0.0, 0.9999) * s.h as f64);
        let steps = way(to, (s.w as f64, s.h as f64), size.map_or(1.0, |z| z.0 / s.w as f64), was.filter(|_| held));
        if let Some((px, py)) = steps.0 {
            // Twice, because GNOME's hot corner holds back one direction of the first
            // move when the pointer was left in it.
            self.notify("NotifyPointerMotionAbsolute", |p| (p, Options::new(), node, px, py))?;
            self.notify("NotifyPointerMotionAbsolute", |p| (p, Options::new(), node, px, py))?;
        }
        if let Some((dx, dy)) = steps.1 {
            self.notify("NotifyPointerMotion", |p| (p, Options::new(), dx, dy))?;
        }
        if let Some(s) = &mut self.session {
            s.at = Some(to);
        }
        Ok(())
    }

    fn button(&mut self, b: &Button, down: bool) -> Result<()> {
        self.let_paste_land();
        self.give_back_clipboard();
        let code = match b {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
        };
        self.press(BUTTON, code, down)
    }

    fn wheel(&mut self, dy: i32, dx: i32) -> Result<()> {
        self.let_paste_land();
        for (n, axis) in [(dy, 0u32), (dx, 1)] {
            // One notch at a time, as a real wheel would.
            for _ in 0..n.abs() {
                self.notify("NotifyPointerAxisDiscrete", |p| (p, Options::new(), axis, n.signum()))?;
            }
        }
        Ok(())
    }

    fn key(&mut self, code: u16, down: bool) -> Result<()> {
        self.session()?;
        self.let_paste_land();
        self.give_back_clipboard();
        // Shortcuts follow the user's layout: ctrl+a finds their "a" key.
        let letter = keys::US.iter().find(|(_, _, k)| *k == code).map(|u| u.0);
        let own = letter.and_then(|c| self.keymap.keys.get(&c)).filter(|k| !k.shift && !k.altgr);
        self.press(KEY, own.map_or(code, |k| k.code) as i32, down)
    }

    fn type_char(&mut self, c: char) -> Result<()> {
        self.session()?;
        self.let_paste_land();
        self.typed += 1;
        if self.typed % 24 == 0 {
            settle(&self.bus, self.wayland.as_ref())?;
        }
        match c {
            '\n' => self.tap(Key { code: keys::ENTER, shift: false, altgr: false }),
            '\t' => self.tap(Key { code: keys::TAB, shift: false, altgr: false }),
            c if c.is_control() => Ok(()),
            c => match self.keymap.keys.get(&c) {
                Some(k) => self.tap(*k),
                None => self.paste(&c.to_string()),
            },
        }
    }

    /// Pastes from the first character that has no key to the end of its line, so a
    /// sentence in another alphabet is one paste and not fifty. When the next part
    /// of the line arrives, that is pasted as well, which keeps it in order.
    fn type_run(&mut self, s: &str) -> Result<usize> {
        self.session()?;
        let odd = |c: char| !c.is_control() && !self.keymap.keys.contains_key(&c);
        let going = self.pasted.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        let line: String = s.chars().take_while(|c| !c.is_control()).collect();
        if line.is_empty() || !going && !line.chars().next().is_some_and(odd) {
            return Ok(0);
        }
        self.paste(&line)?;
        Ok(line.chars().count())
    }

    fn sync(&mut self) -> Result<()> {
        self.let_paste_land();
        settle(&self.bus, self.wayland.as_ref())?;
        // GNOME passes key presses on to the app when it draws its next picture.
        std::thread::sleep(self.pace().clamp(Duration::from_millis(17), Duration::from_millis(120)));
        Ok(())
    }

    fn pace(&self) -> Duration {
        self.session.as_ref().map_or(Duration::ZERO, |s| s.stream.pace())
    }

    fn will_ask(&self) -> Option<&'static str> {
        // GNOME's window only says "An app", and the switch in it starts out off.
        // With one screen, that screen is already chosen.
        if self.session.is_some() {
            return None;
        }
        let all = monitors(&self.bus).unwrap_or_default();
        Permits::new().get(&set_name(&all)).is_none().then_some(if all.len() > 1 {
            "GNOME is asking to share your screens. That's Swoop. Click each screen it may use, turn on \"Allow Remote Interaction\", then press Share. It only asks once"
        } else {
            "GNOME is asking to share your screen. That's Swoop. Turn on \"Allow Remote Interaction\", then press Share. It only asks once"
        })
    }

    fn rest(&mut self) {
        self.close();
    }
}

impl Drop for Gnome {
    fn drop(&mut self) {
        self.close();
        let _ = self.bus.clone().close();
    }
}

// ---- Portal plumbing ----

fn unique(what: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("swoop_{what}_{}_{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Calls a portal method and waits for its answer, which arrives as a signal.
fn request(bus: &Connection, iface: &str, method: &str, session: Option<&OwnedObjectPath>, mut o: Options) -> Result<Dict> {
    let token = unique("request");
    let me = bus.unique_name().context("no name on D-Bus")?.trim_start_matches(':').replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{me}/{token}");
    let rule = format!("type='signal',sender='{PORTAL}',interface='org.freedesktop.portal.Request',member='Response',path='{path}'");
    let mut answers = MessageIterator::for_match_rule(rule.as_str(), bus, Some(2))?;
    o.insert("handle_token", token.into());
    let r = match (session, method) {
        (None, _) => bus.call_method(Some(PORTAL), PATH, Some(iface), method, &(o,)),
        // Start also takes a parent window; ours is not one GNOME can attach to.
        (Some(s), "Start") => bus.call_method(Some(PORTAL), PATH, Some(iface), method, &(s, "", o)),
        (Some(s), _) => bus.call_method(Some(PORTAL), PATH, Some(iface), method, &(s, o)),
    };
    r.map_err(|e| anyhow!("GNOME's screen sharing: {e}"))?;
    let m = answers.next().context("the desktop portal went away")??;
    let (code, results): (u32, Dict) = m.body().deserialize()?;
    match code {
        0 => Ok(results),
        1 => bail!("You closed GNOME's permission window, so Swoop can't see the screen. Try again and press Share"),
        _ => bail!("GNOME ended the request for screen sharing"),
    }
}

fn close_session(bus: &Connection, path: &OwnedObjectPath) {
    let _ = bus.call_method(Some(PORTAL), path, Some("org.freedesktop.portal.Session"), "Close", &());
}

fn watch_closed(bus: &Connection, path: &OwnedObjectPath, flag: Arc<AtomicBool>) {
    let rule = format!("type='signal',sender='{PORTAL}',interface='org.freedesktop.portal.Session',member='Closed',path='{}'", path.as_str());
    let Ok(mut it) = MessageIterator::for_match_rule(rule.as_str(), bus, Some(1)) else { return };
    let _ = std::thread::Builder::new().name("swoop-sharing".into()).spawn(move || {
        if it.next().is_some() {
            flag.store(true, Ordering::Relaxed);
        }
    });
}

/// Returns once GNOME has handled every event sent so far: a question each to the
/// two programs an event passes through, asked in the order it passes them. The
/// last question waits in line with what the apps say. GNOME answers it only after
/// reading theirs, so typing fast can't choke the app that receives it.
fn settle(bus: &Connection, wayland: Option<&wayland_client::Connection>) -> Result<()> {
    for (name, path, iface, prop) in [
        ("org.freedesktop.impl.portal.desktop.gnome", PATH, "org.freedesktop.impl.portal.RemoteDesktop", "AvailableDeviceTypes"),
        ("org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop", "org.gnome.Mutter.RemoteDesktop", "SupportedDeviceTypes"),
    ] {
        let _ = bus.call_method(Some(name), path, Some("org.freedesktop.DBus.Properties"), "Get", &(iface, prop));
    }
    if let Some(w) = wayland {
        let _ = w.roundtrip();
    }
    Ok(())
}

/// Waits until GNOME has caught up, but no longer than this.
pub fn finish_up(limit: Duration) {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(bus) = Connection::session() {
            for _ in 0..2 {
                std::thread::sleep(Duration::from_millis(40));
                let _ = settle(&bus, None);
            }
        }
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(limit);
}

pub fn screen_at(bus: &Connection, x: f64, y: f64) -> Option<String> {
    let inside = |s: &Screen| (s.x as f64..(s.x + s.w) as f64).contains(&x) && (s.y as f64..(s.y + s.h) as f64).contains(&y);
    monitors(bus).ok()?.into_iter().map(|m| m.screen).find(inside).map(|s| s.name)
}

struct Monitor {
    /// Maker, model and serial number, which stay the same on another port.
    id: String,
    screen: Screen,
    primary: bool,
}

type Point = (f64, f64);

/// How to bring the pointer to a place: a jump, then a shift from there.
///
/// On a screen that is scaled up, GNOME counts jumps in real pixels, but the portal
/// lets none through that lies beyond the scaled size. At 200% that is three
/// quarters of the screen. A jump as far as it goes, and a shift for the rest,
/// reaches all of it. With a button held down it only shifts, so a drag never
/// strays from its path.
fn way(to: Point, size: Point, scale: f64, held_at: Option<Point>) -> (Option<Point>, Option<Point>) {
    if (scale - 1.0).abs() < 0.001 {
        return (Some(to), None);
    }
    if let Some(at) = held_at {
        return (None, Some((to.0 - at.0, to.1 - at.1)));
    }
    let jump = ((to.0 * scale).min(size.0 - 1.0), (to.1 * scale).min(size.1 - 1.0));
    // GNOME rounds a jump to its own units.
    let there = ((jump.0 / scale).round(), (jump.1 / scale).round());
    let shift = (to.0 - there.0, to.1 - there.1);
    (Some(jump), (shift.0.abs() > 0.6 || shift.1.abs() > 0.6).then_some(shift))
}

/// GNOME's monitor layout, for names like "DP-1".
fn monitors(bus: &Connection) -> Result<Vec<Monitor>> {
    type Id = (String, String, String, String);
    type Mode = (String, i32, i32, f64, f64, Vec<f64>, Dict);
    type State = (u32, Vec<(Id, Vec<Mode>, Dict)>, Vec<(i32, i32, f64, u32, bool, Vec<Id>, Dict)>, Dict);
    let name = "org.gnome.Mutter.DisplayConfig";
    let r = bus.call_method(Some(name), "/org/gnome/Mutter/DisplayConfig", Some(name), "GetCurrentState", &())?;
    let (_, all, layout, props): State = r.body().deserialize()?;
    // 1 means sizes are in logical pixels, 2 in real ones.
    let logical = props.get("layout-mode").and_then(|v| u32::try_from(v).ok()) != Some(2);
    let mut out = vec![];
    for (x, y, scale, transform, primary, ids, _) in layout {
        let Some(id) = ids.first() else { continue };
        let modes = all.iter().find(|m| m.0 == *id).map(|m| &m.1);
        let mode = modes.and_then(|m| m.iter().find(|m| m.6.get("is-current").is_some_and(|v| bool::try_from(v).unwrap_or(false))));
        let (mut w, mut h) = mode.map_or((0, 0), |m| (m.1, m.2));
        if transform % 2 == 1 {
            (w, h) = (h, w);
        }
        let k = if logical { scale } else { 1.0 };
        let screen = Screen { name: id.0.clone(), x, y, w: (w as f64 / k).round() as i32, h: (h as f64 / k).round() as i32 };
        out.push(Monitor { id: format!("{} {} {}", id.1, id.2, id.3), screen, primary });
    }
    out.sort_by_key(|m| !m.primary);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_each_set_of_monitors() {
        let p = Permits(std::env::temp_dir().join(format!("swoop-permits-{}", std::process::id())));
        let m = |id: &str| Monitor { id: id.into(), screen: Screen::default(), primary: false };
        let (desk, road) = (set_name(&[m("LG"), m("Laptop")]), set_name(&[m("Laptop")]));
        assert_eq!(desk, set_name(&[m("Laptop"), m("LG")]));
        assert_eq!(p.get(&desk), None);
        p.put(&desk, Some("a"));
        p.put(&road, Some("b"));
        p.put(&desk, Some("c"));
        assert_eq!((p.get(&desk).as_deref(), p.get(&road).as_deref()), (Some("c"), Some("b")));
        p.put(&road, None);
        assert_eq!((p.get(&desk).as_deref(), p.get(&road)), (Some("c"), None));
        let _ = std::fs::remove_file(&p.0);
    }

    #[test]
    fn reaches_the_whole_screen_at_any_scale() {
        let size = (1280.0, 720.0);
        assert_eq!(way((900.0, 700.0), size, 1.0, None), (Some((900.0, 700.0)), None));
        // In reach of a jump.
        assert_eq!(way((300.0, 200.0), size, 2.0, None), (Some((600.0, 400.0)), None));
        for scale in [1.25, 1.4953, 1.75, 2.0, 3.0] {
            for to in [(0.0, 0.0), (640.0, 100.0), (1279.0, 719.0), (3.0, 700.0)] {
                let (jump, shift) = way(to, size, scale, None);
                let (jump, shift) = (jump.unwrap(), shift.unwrap_or_default());
                assert!(jump.0 < size.0 && jump.1 < size.1);
                let end = ((jump.0 / scale).round() + shift.0, (jump.1 / scale).round() + shift.1);
                assert!((end.0 - to.0).abs() < 0.7 && (end.1 - to.1).abs() < 0.7, "{to:?} at {scale}: {end:?}");
            }
        }
        assert_eq!(way((900.0, 700.0), size, 2.0, Some((880.0, 690.0))), (None, Some((20.0, 10.0))));
    }
}
