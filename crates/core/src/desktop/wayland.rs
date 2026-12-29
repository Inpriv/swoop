//! Pieces shared by the Wayland backends: outputs, shared memory, bounded waits.

use super::Screen;
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::{Connection, EventQueue};

#[derive(Default, Clone, Debug)]
pub struct OutputInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub mode: (i32, i32),
    pub scale: i32,
}

#[derive(Default)]
pub struct Outputs {
    pub list: BTreeMap<u32, (WlOutput, OutputInfo)>,
}

impl Outputs {
    pub fn screens(&self) -> Vec<Screen> {
        self.list.values().map(|(_, i)| to_screen(i)).collect()
    }
    pub fn find(&self, name: &str) -> Option<(u32, WlOutput, Screen)> {
        self.list
            .iter()
            .find(|(_, (_, i))| i.name == name)
            .or_else(|| self.list.iter().next())
            .map(|(id, (o, i))| (*id, o.clone(), to_screen(i)))
    }
}

fn to_screen(i: &OutputInfo) -> Screen {
    let s = i.scale.max(1);
    let (w, h) = if i.w > 0 { (i.w, i.h) } else { (i.mode.0 / s, i.mode.1 / s) };
    Screen { name: i.name.clone(), x: i.x, y: i.y, w, h }
}

/// Dispatches events until `done` or the deadline. Unlike `blocking_dispatch`,
/// a hung compositor cannot hang the agent.
pub fn pump<S>(
    conn: &Connection,
    queue: &mut EventQueue<S>,
    state: &mut S,
    timeout: Duration,
    mut done: impl FnMut(&S) -> bool,
) -> Result<()> {
    let end = Instant::now() + timeout;
    loop {
        queue.dispatch_pending(state).context("lost the Wayland connection")?;
        if done(state) {
            return Ok(());
        }
        flush(conn)?;
        let Some(guard) = queue.prepare_read() else { continue };
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("the compositor did not answer within {} ms", timeout.as_millis());
        }
        let mut p = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        let n = unsafe { libc::poll(&mut p, 1, left.as_millis().clamp(1, i32::MAX as u128) as i32) };
        if n > 0 {
            guard.read().context("reading from the compositor")?;
        }
    }
}

/// Flushes, waiting briefly when the socket is full.
pub fn flush(conn: &Connection) -> Result<()> {
    for _ in 0..200 {
        match conn.flush() {
            Ok(()) => return Ok(()),
            Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(e).context("lost the Wayland connection"),
        }
    }
    bail!("the compositor stopped reading input")
}

/// An anonymous, mapped memory file.
pub struct Mem {
    pub fd: OwnedFd,
    ptr: *mut u8,
    pub len: usize,
}

// SAFETY: the mapping is owned by this value and only reached through it.
unsafe impl Send for Mem {}

impl Mem {
    pub fn new(len: usize) -> Result<Self> {
        // SAFETY: plain syscalls with checked results; the fd is owned from here.
        unsafe {
            let raw = libc::memfd_create(c"swoop".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                bail!("memfd_create: {}", std::io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(raw);
            if libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) != 0 {
                bail!("ftruncate: {}", std::io::Error::last_os_error());
            }
            let ptr = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0);
            if ptr == libc::MAP_FAILED {
                bail!("mmap: {}", std::io::Error::last_os_error());
            }
            Ok(Self { fd, ptr: ptr.cast(), len })
        }
    }
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping covers `len` bytes for as long as `self` lives.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and `&mut self` makes this the only reference.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
    pub fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl Drop for Mem {
    fn drop(&mut self) {
        // SAFETY: unmapping exactly what `new` mapped.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

macro_rules! dispatch_outputs {
    ($state:ty) => {
        impl wayland_client::Dispatch<wayland_client::protocol::wl_output::WlOutput, u32> for $state {
            fn event(
                s: &mut Self,
                _: &wayland_client::protocol::wl_output::WlOutput,
                ev: wayland_client::protocol::wl_output::Event,
                id: &u32,
                _: &wayland_client::Connection,
                _: &wayland_client::QueueHandle<Self>,
            ) {
                use wayland_client::protocol::wl_output::{Event, Mode};
                let Some((_, i)) = s.outputs.list.get_mut(id) else { return };
                match ev {
                    Event::Mode { flags, width, height, .. } => {
                        if flags.into_result().is_ok_and(|f| f.contains(Mode::Current)) {
                            i.mode = (width, height);
                        }
                    }
                    Event::Geometry { x, y, .. } if i.w == 0 => (i.x, i.y) = (x, y),
                    Event::Scale { factor } => i.scale = factor,
                    Event::Name { name } => i.name = name,
                    _ => {}
                }
            }
        }
        impl wayland_client::Dispatch<wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::ZxdgOutputV1, u32> for $state {
            fn event(
                s: &mut Self,
                _: &wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::ZxdgOutputV1,
                ev: wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event,
                id: &u32,
                _: &wayland_client::Connection,
                _: &wayland_client::QueueHandle<Self>,
            ) {
                use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event;
                let Some((_, i)) = s.outputs.list.get_mut(id) else { return };
                match ev {
                    Event::LogicalPosition { x, y } => (i.x, i.y) = (x, y),
                    Event::LogicalSize { width, height } => (i.w, i.h) = (width, height),
                    Event::Name { name } => i.name = name,
                    _ => {}
                }
            }
        }
        wayland_client::delegate_noop!($state: ignore wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1);
    };
}
pub(crate) use dispatch_outputs;
