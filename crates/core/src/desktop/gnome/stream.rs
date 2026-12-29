//! The screen as a PipeWire video stream. GNOME sends a new picture only when
//! something changed, so the newest one is always what the screen shows now.

use super::dl::c_functions;
use crate::image::Frame;
use anyhow::{bail, Result};
use std::cell::UnsafeCell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::os::fd::{IntoRawFd, OwnedFd};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

type P = *mut c_void;

c_functions!(Pw, c"libpipewire-0.3.so.0", {
    pw_init: fn(P, P);
    pw_thread_loop_new: fn(*const c_char, *const c_void) -> P;
    pw_thread_loop_destroy: fn(P);
    pw_thread_loop_get_loop: fn(P) -> P;
    pw_thread_loop_start: fn(P) -> c_int;
    pw_thread_loop_stop: fn(P);
    pw_thread_loop_lock: fn(P);
    pw_thread_loop_unlock: fn(P);
    pw_context_new: fn(P, P, usize) -> P;
    pw_context_destroy: fn(P);
    pw_context_connect_fd: fn(P, c_int, P, usize) -> P;
    pw_core_disconnect: fn(P) -> c_int;
    pw_properties_new_string: fn(*const c_char) -> P;
    pw_stream_new: fn(P, *const c_char, P) -> P;
    pw_stream_destroy: fn(P);
    pw_stream_add_listener: fn(P, *mut Hook, *const Events, P);
    pw_stream_connect: fn(P, c_int, u32, c_int, *const *const u32, u32) -> c_int;
    pw_stream_update_params: fn(P, *const *const u32, u32) -> c_int;
    pw_stream_dequeue_buffer: fn(P) -> *mut Buffer;
    pw_stream_queue_buffer: fn(P, *mut Buffer) -> c_int;
});

#[repr(C)]
struct Hook([usize; 6]);

#[repr(C)]
struct Buffer {
    buffer: *mut SpaBuffer,
    user_data: P,
    size: u64,
}
#[repr(C)]
struct SpaBuffer {
    n_metas: u32,
    n_datas: u32,
    metas: P,
    datas: *mut SpaData,
}
#[repr(C)]
struct SpaData {
    kind: u32,
    flags: u32,
    fd: i64,
    mapoffset: u32,
    maxsize: u32,
    data: *mut u8,
    chunk: *mut Chunk,
}
#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

#[repr(C)]
struct Events {
    version: u32,
    destroy: *const c_void,
    state_changed: unsafe extern "C" fn(P, c_int, c_int, *const c_char),
    control_info: *const c_void,
    io_changed: *const c_void,
    param_changed: unsafe extern "C" fn(P, u32, *const u32),
    add_buffer: *const c_void,
    remove_buffer: unsafe extern "C" fn(P, *mut Buffer),
    process: unsafe extern "C" fn(P),
    drained: *const c_void,
    command: *const c_void,
    trigger_done: *const c_void,
}
// SAFETY: a constant table of functions.
unsafe impl Sync for Events {}
static EVENTS: Events = Events {
    version: 0,
    destroy: null(),
    state_changed,
    control_info: null(),
    io_changed: null(),
    param_changed,
    add_buffer: null(),
    remove_buffer,
    process,
    drained: null(),
    command: null(),
    trigger_done: null(),
};

// What we ask for, in PipeWire's binary "pod" format. Any size, any rate up to
// 60, four bytes per pixel in ordinary memory.
const FORMAT_KEY: u32 = 0x20001;
const SIZE_KEY: u32 = 0x20003;
#[rustfmt::skip]
#[repr(align(8))]
struct Pod<const N: usize>([u32; N]);
#[rustfmt::skip]
static WANT: Pod<64> = Pod([
    0xf8, 0xf, 0x40003, 3,
    1, 0, 4, 3, 2, 0, // video
    2, 0, 4, 3, 1, 0, // raw
    FORMAT_KEY, 0, 0x24, 0x13, 3, 0, 4, 3, 8, 8, 12, 7, 11, 0, // BGRx, BGRx, BGRA, RGBx, RGBA
    SIZE_KEY, 0, 0x28, 0x13, 1, 0, 8, 10, 1920, 1080, 1, 1, 16384, 16384,
    0x20004, 0, 8, 11, 0, 1,
    0x20005, 0, 0x28, 0x13, 1, 0, 8, 11, 60, 1, 1, 1, 60, 1,
]);
#[rustfmt::skip]
static BUFFERS: Pod<26> = Pod([
    0x60, 0xf, 0x40004, 5,
    1, 0, 0x1c, 0x13, 1, 0, 4, 4, 4, 3, 8, 0, // 3 to 8 of them
    6, 0, 0x14, 0x13, 4, 0, 4, 4, 6, 0, // shared or plain memory
]);

/// Everything the callbacks touch, only ever with the loop locked.
struct Shared {
    stream: P,
    /// The newest picture. GNOME can't reuse its memory until we hand it back.
    held: *mut Buffer,
    w: u32,
    h: u32,
    format: u32,
    error: Option<String>,
    /// When the last picture came, and the gaps between the latest ones.
    last: Option<Instant>,
    gaps: [Duration; 5],
    count: u32,
}

pub struct Stream {
    pw: &'static Pw,
    main: P,
    context: P,
    core: P,
    stream: P,
    _hook: Box<Hook>,
    shared: Box<UnsafeCell<Shared>>,
}
// SAFETY: every access to the pointers happens with PipeWire's loop locked.
unsafe impl Send for Stream {}

impl Stream {
    /// `fd` is a PipeWire connection limited to the screens the user chose.
    pub fn open(fd: OwnedFd, node: u32) -> Result<Self> {
        let pw = Pw::load()?;
        let shared = Box::new(UnsafeCell::new(Shared { stream: null_mut(), held: null_mut(), w: 0, h: 0, format: 0, error: None, last: None, gaps: [Duration::ZERO; 5], count: 0 }));
        let mut me = Self { pw, main: null_mut(), context: null_mut(), core: null_mut(), stream: null_mut(), _hook: Box::new(Hook([0; 6])), shared };
        // SAFETY: called in the order PipeWire documents; each result is checked
        // before use, and Drop undoes whatever was made.
        unsafe {
            (pw.pw_init)(null_mut(), null_mut());
            me.main = (pw.pw_thread_loop_new)(c"swoop-screen".as_ptr(), null());
            if me.main.is_null() {
                bail!("PipeWire could not start");
            }
            me.context = (pw.pw_context_new)((pw.pw_thread_loop_get_loop)(me.main), null_mut(), 0);
            if me.context.is_null() || (pw.pw_thread_loop_start)(me.main) < 0 {
                bail!("PipeWire could not start");
            }
            (pw.pw_thread_loop_lock)(me.main);
            let ok = me.connect(fd, node);
            (pw.pw_thread_loop_unlock)(me.main);
            ok?;
        }
        Ok(me)
    }

    /// # Safety
    /// The loop must be locked.
    unsafe fn connect(&mut self, fd: OwnedFd, node: u32) -> Result<()> {
        let pw = self.pw;
        self.core = (pw.pw_context_connect_fd)(self.context, fd.into_raw_fd(), null_mut(), 0);
        if self.core.is_null() {
            bail!("could not connect to PipeWire");
        }
        let props = (pw.pw_properties_new_string)(c"media.type=Video media.category=Capture media.role=Screen".as_ptr());
        self.stream = (pw.pw_stream_new)(self.core, c"Swoop".as_ptr(), props);
        if self.stream.is_null() {
            bail!("could not open a PipeWire stream");
        }
        (*self.shared.get()).stream = self.stream;
        (pw.pw_stream_add_listener)(self.stream, &mut *self._hook, &EVENTS, self.shared.get() as P);
        const AUTOCONNECT: c_int = 1;
        const MAP_BUFFERS: c_int = 1 << 2;
        const DONT_RECONNECT: c_int = 1 << 7;
        let want = [WANT.0.as_ptr()];
        if (pw.pw_stream_connect)(self.stream, 0, node, AUTOCONNECT | MAP_BUFFERS | DONT_RECONNECT, want.as_ptr(), 1) < 0 {
            bail!("could not start the screen stream");
        }
        Ok(())
    }

    /// The usual time between two pictures while something moves.
    pub fn pace(&self) -> Duration {
        // SAFETY: the lock keeps the callbacks out while we look.
        let mut g = unsafe {
            (self.pw.pw_thread_loop_lock)(self.main);
            let g = (*self.shared.get()).gaps;
            (self.pw.pw_thread_loop_unlock)(self.main);
            g
        };
        g.sort();
        // Not the longest, which may be a pause, but near it: frames come unevenly.
        g[3]
    }

    /// The size of the pictures in pixels, once the first one has come.
    pub fn size(&self) -> Option<(f64, f64)> {
        // SAFETY: the lock keeps the callbacks out while we look.
        let (w, h) = unsafe {
            (self.pw.pw_thread_loop_lock)(self.main);
            let s = &*self.shared.get();
            let r = (s.w, s.h);
            (self.pw.pw_thread_loop_unlock)(self.main);
            r
        };
        (w > 0 && h > 0).then_some((w as f64, h as f64))
    }

    /// Copies the newest picture, waiting for the first one if needed.
    pub fn frame(&self) -> Result<Frame> {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            // SAFETY: the lock keeps the callbacks out while we look.
            let got = unsafe {
                (self.pw.pw_thread_loop_lock)(self.main);
                let r = (*self.shared.get()).copy();
                (self.pw.pw_thread_loop_unlock)(self.main);
                r?
            };
            if let Some(f) = got {
                return Ok(f);
            }
            if Instant::now() > end {
                bail!("GNOME shared the screen but sent no picture");
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }
}

impl Shared {
    fn arrived(&mut self) {
        self.count += 1;
        let now = Instant::now();
        let gap = self.last.replace(now).map(|t| now - t);
        // Longer than this, and the screen was simply still.
        if let Some(gap) = gap.filter(|g| *g < Duration::from_millis(300)) {
            self.gaps.rotate_left(1);
            self.gaps[4] = gap;
        }
    }

    /// # Safety
    /// The loop must be locked.
    unsafe fn copy(&self) -> Result<Option<Frame>> {
        if let Some(e) = &self.error {
            bail!("the screen stream stopped: {e}");
        }
        if self.held.is_null() || self.w == 0 {
            return Ok(None);
        }
        let d = &*(*(*self.held).buffer).datas;
        let c = &*d.chunk;
        let (row, h) = (self.w as usize * 4, self.h as usize);
        let stride = if c.stride > 0 { c.stride as usize } else { row };
        let offset = c.offset as usize;
        if d.data.is_null() || stride < row || offset + stride * (h - 1) + row > d.maxsize as usize {
            bail!("GNOME sent a picture Swoop can't read");
        }
        let src = std::slice::from_raw_parts(d.data.add(offset), stride * (h - 1) + row);
        let mut data = Vec::with_capacity(row * h);
        if stride == row {
            data.extend_from_slice(src);
        } else {
            src.chunks(stride).for_each(|l| data.extend_from_slice(&l[..row]));
        }
        // 7 and 11 have red first.
        if matches!(self.format, 7 | 11) {
            data.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        }
        Ok(Some(Frame { w: self.w, h: self.h, data }))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let pw = self.pw;
        // SAFETY: the loop thread is stopped first, so nothing else uses these.
        unsafe {
            if !self.main.is_null() {
                (pw.pw_thread_loop_stop)(self.main);
                log::debug!("screen stream: {} pictures, {:?} apart", (*self.shared.get()).count, (*self.shared.get()).gaps);
            }
            if !self.stream.is_null() {
                (pw.pw_stream_destroy)(self.stream);
            }
            if !self.core.is_null() {
                (pw.pw_core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (pw.pw_context_destroy)(self.context);
            }
            if !self.main.is_null() {
                (pw.pw_thread_loop_destroy)(self.main);
            }
        }
    }
}

// ---- Called by PipeWire on its own thread, with the loop locked ----

unsafe extern "C" fn state_changed(s: P, _old: c_int, new: c_int, error: *const c_char) {
    let s = &mut *(s as *mut Shared);
    if new < 0 {
        s.error = Some(if error.is_null() { "unknown reason".into() } else { CStr::from_ptr(error).to_string_lossy().into_owned() });
    }
}

unsafe extern "C" fn param_changed(s: P, id: u32, pod: *const u32) {
    const FORMAT: u32 = 4;
    if id != FORMAT || pod.is_null() {
        return;
    }
    let s = &mut *(s as *mut Shared);
    let words = std::slice::from_raw_parts(pod, 2 + *pod as usize / 4);
    if let Some(v) = property(words, FORMAT_KEY) {
        s.format = v[0];
    }
    if let Some(v) = property(words, SIZE_KEY) {
        (s.w, s.h) = (v[0], v[1]);
    }
    if let Ok(pw) = Pw::load() {
        let want = [BUFFERS.0.as_ptr()];
        (pw.pw_stream_update_params)(s.stream, want.as_ptr(), 1);
    }
}

unsafe extern "C" fn remove_buffer(s: P, b: *mut Buffer) {
    let s = &mut *(s as *mut Shared);
    if s.held == b {
        s.held = null_mut();
    }
}

unsafe extern "C" fn process(s: P) {
    let s = &mut *(s as *mut Shared);
    let Ok(pw) = Pw::load() else { return };
    loop {
        let b = (pw.pw_stream_dequeue_buffer)(s.stream);
        if b.is_null() {
            return;
        }
        // Some buffers only say that the pointer moved. They carry no picture.
        let buffer = &*(*b).buffer;
        let picture = buffer.n_datas > 0 && {
            let c = (*buffer.datas).chunk;
            !c.is_null() && (*c).size > 0 && (*c).flags & 1 == 0
        };
        let back = if picture {
            s.arrived();
            std::mem::replace(&mut s.held, b)
        } else {
            b
        };
        if !back.is_null() {
            (pw.pw_stream_queue_buffer)(s.stream, back);
        }
    }
}

/// Finds a property in a pod object and returns its value, looking inside a
/// "choice" if it is wrapped in one.
fn property(pod: &[u32], key: u32) -> Option<&[u32]> {
    let mut at = 4;
    while at + 4 <= pod.len() {
        let (k, size, kind) = (pod[at], pod[at + 2] as usize, pod[at + 3]);
        let body = pod.get(at + 4..at + 4 + size.div_ceil(4))?;
        if k == key {
            const CHOICE: u32 = 0x13;
            return if kind == CHOICE { body.get(4..) } else { Some(body) }.filter(|v| !v.is_empty());
        }
        at += 4 + size.div_ceil(8) * 2;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_formats() {
        assert_eq!(property(&WANT.0, SIZE_KEY).unwrap()[..2], [1920, 1080]);
        assert_eq!(property(&WANT.0, FORMAT_KEY).unwrap()[0], 8);
        assert_eq!(property(&WANT.0, 99), None);
        // The settled format has no choices left.
        let fixed = [0x48, 0xf, 0x40003, 4, 1, 0, 4, 3, 2, 0, FORMAT_KEY, 0, 4, 3, 12, 0, SIZE_KEY, 0, 8, 10, 3440, 1440];
        assert_eq!(property(&fixed, FORMAT_KEY).unwrap(), [12]);
        assert_eq!(property(&fixed, SIZE_KEY).unwrap(), [3440, 1440]);
    }

    #[test]
    fn layouts_match_the_headers() {
        assert_eq!((size_of::<Events>(), size_of::<SpaData>(), size_of::<SpaBuffer>(), size_of::<Chunk>(), size_of::<Hook>()), (96, 40, 24, 16, 48));
        assert_eq!((std::mem::offset_of!(Events, param_changed), std::mem::offset_of!(Events, process), std::mem::offset_of!(SpaData, chunk)), (40, 64, 32));
        assert_eq!((WANT.0.len() * 4, BUFFERS.0.len() * 4), (0xf8 + 8, 0x60 + 8));
    }
}
