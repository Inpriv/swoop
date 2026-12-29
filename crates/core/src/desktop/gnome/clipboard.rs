//! Characters that are not on the keyboard are pasted: put them on the clipboard,
//! press Shift+Insert, and put back what was there. X11 programs may set the
//! clipboard without having focus, and GNOME passes it on to every app.

use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD, TARGETS, INCR, UTF8_STRING, SWOOP_CLIP,
        TEXT_UTF8: b"text/plain;charset=utf-8",
        TEXT: b"text/plain",
        HTML: b"text/html",
        PNG: b"image/png",
        URIS: b"text/uri-list",
        FILES: b"x-special/gnome-copied-files",
    }
}

enum Ask {
    /// Offer this text for pasting. Answers once GNOME knows about it.
    Offer(String, Sender<()>),
    /// Answers once an app has collected the text.
    Taken(Duration, Sender<bool>),
    /// Put back what the user had.
    Restore,
}

pub struct Clipboard {
    ask: Sender<Ask>,
    /// Wakes the thread below.
    bell: std::os::unix::net::UnixStream,
    pub pending: bool,
}

impl Clipboard {
    pub fn open() -> Result<Self> {
        let (ask, rx) = channel();
        let (bell, ear) = std::os::unix::net::UnixStream::pair()?;
        bell.set_nonblocking(true)?;
        ear.set_nonblocking(true)?;
        let mut owner = Owner::connect(rx, ear)?;
        std::thread::Builder::new().name("swoop-clipboard".into()).spawn(move || {
            if let Err(e) = owner.serve() {
                log::warn!("clipboard: {e:#}");
            }
        })?;
        Ok(Self { ask, bell, pending: false })
    }

    fn send(&self, a: Ask) -> Result<()> {
        self.ask.send(a).map_err(|_| anyhow!("the clipboard helper stopped"))?;
        let _ = std::io::Write::write(&mut &self.bell, b"!");
        Ok(())
    }

    /// Pastes `text`; `press` must press Shift+Insert.
    pub fn paste(&mut self, text: &str, patience: Duration, press: impl FnOnce() -> Result<()>) -> Result<()> {
        let (tx, rx) = channel();
        self.pending = true;
        self.send(Ask::Offer(text.to_string(), tx))?;
        rx.recv_timeout(Duration::from_secs(3)).map_err(|_| anyhow!("GNOME did not accept the clipboard text"))?;
        let (tx, rx) = channel();
        self.send(Ask::Taken(patience, tx))?;
        press()?;
        if !rx.recv_timeout(patience * 2).unwrap_or(false) {
            log::debug!("no app collected the pasted text");
        }
        Ok(())
    }

    pub fn restore(&mut self) {
        if std::mem::take(&mut self.pending) {
            let _ = self.send(Ask::Restore);
        }
    }
}

type Saved = HashMap<Atom, Vec<u8>>;

struct Owner {
    conn: RustConnection,
    win: Window,
    a: Atoms,
    rx: Receiver<Ask>,
    ear: std::os::unix::net::UnixStream,
    /// What we give out now.
    data: Saved,
    owns: bool,
    /// What the user had before us.
    before: Option<Saved>,
    /// When we last handed out content (not just the list of formats).
    served: Option<Instant>,
    /// GNOME's clipboard manager took a copy last time, so expect it to.
    copied: bool,
}

impl Owner {
    fn connect(rx: Receiver<Ask>, ear: std::os::unix::net::UnixStream) -> Result<Self> {
        let (conn, n) = x11rb::connect(None).map_err(|e| anyhow!("typing special characters on GNOME needs Xwayland ({e})"))?;
        let root = conn.setup().roots[n].root;
        let win = conn.generate_id()?;
        let on = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        conn.create_window(0, win, root, -10, -10, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &on)?;
        let a = Atoms::new(&conn)?.reply()?;
        conn.flush()?;
        Ok(Self { conn, win, a, rx, ear, data: HashMap::new(), owns: false, before: None, served: None, copied: true })
    }

    fn serve(&mut self) -> Result<()> {
        loop {
            self.pump()?;
            match self.rx.try_recv() {
                Ok(Ask::Offer(text, done)) => {
                    if !self.owns {
                        // Losing what the user copied is a smaller harm than not typing.
                        self.before = Some(self.read_all().unwrap_or_default());
                    }
                    self.offer(&text)?;
                    let _ = done.send(());
                }
                Ok(Ask::Taken(patience, done)) => {
                    let from = Instant::now();
                    while from.elapsed() < patience && self.served.is_none_or(|t| t < from) {
                        self.wait(4);
                        self.pump()?;
                    }
                    let _ = done.send(self.served.is_some_and(|t| t >= from));
                }
                Ok(Ask::Restore) => {
                    // Someone else copied something meanwhile: leave that alone.
                    if self.owns {
                        self.data = self.before.take().unwrap_or_default();
                        let to = if self.data.is_empty() { x11rb::NONE } else { self.win };
                        self.owns = to != x11rb::NONE;
                        self.conn.set_selection_owner(to, self.a.CLIPBOARD, x11rb::CURRENT_TIME)?;
                        self.conn.set_selection_owner(x11rb::NONE, AtomEnum::PRIMARY.into(), x11rb::CURRENT_TIME)?;
                        self.conn.flush()?;
                    }
                    self.before = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => self.wait(-1),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
    }

    /// Sleeps until X or our owner has something to say.
    fn wait(&self, ms: i32) {
        let fd = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = [fd(self.conn.stream().as_raw_fd()), fd(self.ear.as_raw_fd())];
        // SAFETY: two valid pollfds.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) };
        let mut sink = [0; 16];
        let _ = std::io::Read::read(&mut &self.ear, &mut sink);
    }

    fn offer(&mut self, text: &str) -> Result<()> {
        let b = text.as_bytes().to_vec();
        self.data = [self.a.UTF8_STRING, self.a.TEXT_UTF8, self.a.TEXT].into_iter().map(|t| (t, b.clone())).collect();
        self.owns = true;
        let from = Instant::now();
        self.served = None;
        for s in [self.a.CLIPBOARD, AtomEnum::PRIMARY.into()] {
            self.conn.set_selection_owner(self.win, s, x11rb::CURRENT_TIME)?;
        }
        self.conn.flush()?;
        // GNOME asks for the formats, then its clipboard manager takes a copy of any
        // text. Until it has, its request can't be told apart from the app's, and
        // we would move on before the app got its turn.
        let limit = Duration::from_millis(if self.copied { 1500 } else { 400 });
        while from.elapsed() < limit && self.served.is_none() {
            self.wait(4);
            self.pump()?;
        }
        self.copied = self.served.is_some();
        self.wait(3);
        self.pump()
    }

    fn pump(&mut self) -> Result<()> {
        while let Some(e) = self.conn.poll_for_event()? {
            self.event(e)?;
        }
        Ok(())
    }

    fn event(&mut self, e: Event) -> Result<()> {
        match e {
            Event::SelectionRequest(r) => {
                let to = if r.property == x11rb::NONE { r.target } else { r.property };
                let mut ok = true;
                if r.target == self.a.TARGETS {
                    let mut l: Vec<Atom> = self.data.keys().copied().collect();
                    l.push(self.a.TARGETS);
                    self.conn.change_property32(PropMode::REPLACE, r.requestor, to, AtomEnum::ATOM, &l)?;
                } else if let Some(d) = self.data.get(&r.target).filter(|d| d.len() < self.conn.maximum_request_bytes() - 64) {
                    self.conn.change_property8(PropMode::REPLACE, r.requestor, to, r.target, d)?;
                    self.served = Some(Instant::now());
                } else {
                    ok = false;
                }
                let n = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: r.time,
                    requestor: r.requestor,
                    selection: r.selection,
                    target: r.target,
                    property: if ok { to } else { x11rb::NONE },
                };
                self.conn.send_event(false, r.requestor, EventMask::NO_EVENT, n)?;
                self.conn.flush()?;
            }
            Event::SelectionClear(c) if c.selection == self.a.CLIPBOARD => self.owns = false,
            _ => {}
        }
        Ok(())
    }

    /// Reads the clipboard in the formats people usually copy.
    fn read_all(&mut self) -> Result<Saved> {
        let mut out = HashMap::new();
        if self.conn.get_selection_owner(self.a.CLIPBOARD)?.reply()?.owner == x11rb::NONE {
            return Ok(out);
        }
        let list = self.read(self.a.TARGETS)?;
        let have: Vec<Atom> = list.chunks_exact(4).map(|c| u32::from_ne_bytes(c.try_into().unwrap())).collect();
        let a = self.a;
        for t in [a.TEXT_UTF8, a.UTF8_STRING, a.HTML, a.URIS, a.FILES, a.PNG] {
            if have.contains(&t) {
                if let Ok(d) = self.read(t) {
                    out.insert(t, d);
                }
            }
        }
        Ok(out)
    }

    fn read(&mut self, target: Atom) -> Result<Vec<u8>> {
        let prop = self.a.SWOOP_CLIP;
        self.conn.delete_property(self.win, prop)?;
        self.conn.convert_selection(self.win, self.a.CLIPBOARD, target, prop, x11rb::CURRENT_TIME)?;
        self.conn.flush()?;
        let n = self.expect(|e| matches!(e, Event::SelectionNotify(_)))?;
        if matches!(n, Event::SelectionNotify(n) if n.property == x11rb::NONE) {
            bail!("nothing in that format");
        }
        let mut out = vec![];
        let mut parts = false;
        loop {
            let r = self.conn.get_property(true, self.win, prop, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
            if r.type_ == self.a.INCR {
                parts = true;
            } else if !parts {
                return Ok(r.value);
            } else if r.value.is_empty() {
                return Ok(out);
            } else {
                out.extend(r.value);
            }
            if out.len() > 64 << 20 {
                bail!("too large to keep");
            }
            // Long content arrives in pieces, each announced by a new property.
            self.expect(|e| matches!(e, Event::PropertyNotify(p) if p.atom == prop && p.state == Property::NEW_VALUE))?;
        }
    }

    fn expect(&mut self, want: impl Fn(&Event) -> bool) -> Result<Event> {
        let end = Instant::now() + Duration::from_millis(500);
        loop {
            while let Some(e) = self.conn.poll_for_event()? {
                if want(&e) {
                    return Ok(e);
                }
                self.event(e)?;
            }
            if Instant::now() > end {
                bail!("no answer from the clipboard");
            }
            self.wait(5);
        }
    }
}
