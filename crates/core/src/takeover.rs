//! Notices when a person grabs the mouse, so Swoop lets go at once.
//!
//! Two sources: the mouse hardware itself (needs the shipped udev rule, works
//! everywhere) and the pointer position (Hyprland and X11, no setup).

use crate::wm::Wm;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub struct Takeover {
    /// Only watch while a task runs.
    active: AtomicBool,
    /// When Swoop last moved the pointer itself.
    own: AtomicU64,
    /// When a person last did.
    human: AtomicU64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Takeover {
    pub fn set_active(&self, on: bool) {
        self.human.store(0, Ordering::Relaxed);
        self.active.store(on, Ordering::Relaxed);
    }
    pub fn mark_own(&self) {
        self.own.store(now(), Ordering::Relaxed);
    }
    /// Milliseconds since a person last moved the mouse, if they did.
    pub fn since_human(&self) -> Option<u64> {
        match self.human.load(Ordering::Relaxed) {
            0 => None,
            t => Some(now().saturating_sub(t)),
        }
    }
    pub fn clear(&self) {
        self.human.store(0, Ordering::Relaxed);
    }
    fn on(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }
    fn human_moved(&self, notify: &dyn Fn()) {
        let first = self.human.swap(now(), Ordering::Relaxed) == 0;
        if first {
            notify();
        }
    }
}

/// Describes what will be used, for `swoop doctor`.
pub fn source() -> &'static str {
    if !mice().is_empty() {
        "mouse hardware"
    } else if Wm::detect().cursor().is_some() {
        "pointer position"
    } else {
        "none"
    }
}

pub fn watch(state: Arc<Takeover>, notify: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("swoop-takeover".into()).spawn(move || {
        let mut files = mice();
        let mut scanned = Instant::now();
        let wm = Wm::detect();
        let polls_cursor = wm.cursor().is_some();
        let mut last: Option<(f64, f64)> = None;
        let mut streak = 0;
        let mut travel = 0i32;
        let mut travel_start = Instant::now();
        loop {
            if !state.on() {
                (last, streak, travel) = (None, 0, 0);
                std::thread::sleep(Duration::from_millis(60));
                // Mice plugged in later still count.
                if scanned.elapsed() > Duration::from_secs(20) {
                    files = mice();
                    scanned = Instant::now();
                }
                drain(&files);
                continue;
            }
            if !files.is_empty() {
                let moved = read_motion(&files, 40);
                if travel_start.elapsed() > Duration::from_millis(150) {
                    travel = 0;
                    travel_start = Instant::now();
                }
                travel += moved;
                // A desk bump is not a takeover.
                if travel > 14 {
                    travel = 0;
                    state.human_moved(&notify);
                }
            } else if polls_cursor {
                std::thread::sleep(Duration::from_millis(40));
                let pos = wm.cursor();
                let ours = now().saturating_sub(state.own.load(Ordering::Relaxed)) < 160;
                if let (Some(a), Some(b), false) = (last, pos, ours) {
                    let d = (a.0 - b.0).abs() + (a.1 - b.1).abs();
                    streak = if d > 1.5 { streak + 1 } else { 0 };
                    // One jump is a focus warp. Several in a row is a hand.
                    if streak >= 2 {
                        state.human_moved(&notify);
                    }
                } else {
                    streak = 0;
                }
                last = pos;
            } else {
                return;
            }
        }
    });
}

const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;

/// Opens every mouse and touchpad we may read. Keyboards are never opened.
fn mice() -> Vec<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(rd) = std::fs::read_dir("/dev/input") else { return vec![] };
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter_map(|e| std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(e.path()).ok())
        .filter(|f| {
            let mut bits = [0u8; 4];
            let mut keys = [0u8; 96];
            // EVIOCGBIT(0) lists event types, EVIOCGBIT(EV_KEY) lists buttons.
            // SAFETY: each buffer is as long as the length encoded in its request.
            let ok = unsafe {
                libc::ioctl(f.as_raw_fd(), eviocgbit(0, bits.len()), bits.as_mut_ptr()) >= 0
                    && libc::ioctl(f.as_raw_fd(), eviocgbit(1, keys.len()), keys.as_mut_ptr()) >= 0
            };
            let has_key = |c: usize| keys[c / 8] & (1 << (c % 8)) != 0;
            let rel = bits[0] & (1 << EV_REL) != 0;
            let abs = bits[0] & (1 << EV_ABS) != 0;
            const BTN_LEFT: usize = 0x110;
            const BTN_FINGER: usize = 0x145;
            const KEY_A: usize = 30;
            ok && !has_key(KEY_A) && has_key(BTN_LEFT) && (rel || (abs && has_key(BTN_FINGER)))
        })
        .collect()
}

fn eviocgbit(ev: u32, len: usize) -> libc::Ioctl {
    ((2u32 << 30) | ((len as u32) << 16) | (0x45 << 8) | (0x20 + ev)) as libc::Ioctl
}

fn drain(files: &[std::fs::File]) {
    use std::io::Read;
    let mut buf = [0u8; 1536];
    for f in files {
        while matches!((&*f).read(&mut buf), Ok(n) if n == buf.len()) {}
    }
}

/// Waits up to `ms` for motion and returns how far the mouse travelled.
fn read_motion(files: &[std::fs::File], ms: i32) -> i32 {
    use std::io::Read;
    let mut p: Vec<libc::pollfd> = files.iter().map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: `p` is a valid array of `p.len()` pollfds.
    let n = unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, ms) };
    if n <= 0 {
        return 0;
    }
    if p.iter().any(|p| p.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0) {
        // Unplugged; the next idle scan drops it.
        std::thread::sleep(Duration::from_millis(ms as u64));
    }
    const SZ: usize = std::mem::size_of::<libc::input_event>();
    let mut total = 0;
    let mut buf = [0u8; SZ * 64];
    for f in files {
        while let Ok(n) = (&*f).read(&mut buf) {
            for ev in buf[..n].chunks_exact(SZ) {
                let t = &ev[SZ - 8..];
                let kind = u16::from_ne_bytes([t[0], t[1]]);
                let code = u16::from_ne_bytes([t[2], t[3]]);
                let val = i32::from_ne_bytes([t[4], t[5], t[6], t[7]]);
                match kind {
                    EV_REL if code < 2 => total += val.abs(),
                    // Touchpads report positions; any contact movement counts a little.
                    EV_ABS if code < 2 => total += 1,
                    _ => {}
                }
            }
            if n < buf.len() {
                break;
            }
        }
    }
    total
}
