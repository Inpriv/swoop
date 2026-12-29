//! The control socket. `swoop toggle` from a key binding lands here.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Open the bar, or close it when it is already open.
    Toggle,
    Open,
    Hide,
    /// Start listening, or stop if already listening.
    Voice,
    Stop,
    Yes,
    No,
    /// Start a task and stream its events back.
    Do { task: String },
    Ping,
    Quit,
}

/// Stops new commands from reaching us. Only the first call counts, because after
/// that the socket may belong to the next swoopd.
pub fn close() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let _ = std::fs::remove_file(socket_path());
    });
}

pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("SWOOP_SOCKET") {
        return p.into();
    }
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("swoop.sock"),
        // Without a private runtime directory, use the user's own state directory
        // rather than world-writable /tmp.
        _ => crate::config::state_dir().join("swoop.sock"),
    }
}

/// Sends a command. The returned reader yields one JSON object per line.
pub fn send(cmd: &Command) -> std::io::Result<BufReader<UnixStream>> {
    let mut s = UnixStream::connect(socket_path())?;
    s.write_all(format!("{}\n", serde_json::to_string(cmd)?).as_bytes())?;
    Ok(BufReader::new(s))
}

/// Serves commands until the process exits. `handle` gets each command and,
/// for `Do`, a stream to write events to.
pub fn serve(handle: impl Fn(Command, UnixStream) + Send + Sync + 'static) -> Result<()> {
    let path = socket_path();
    if send(&Command::Ping).is_ok() {
        anyhow::bail!("Swoop is already running");
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = std::fs::remove_file(&path);
    let l = UnixListener::bind(&path).with_context(|| format!("creating {}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let handle = std::sync::Arc::new(handle);
    std::thread::Builder::new().name("swoop-ipc".into()).spawn(move || {
        for s in l.incoming().flatten() {
            let handle = handle.clone();
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut line = String::new();
                let Ok(rd) = s.try_clone() else { return };
                if BufReader::new(rd).read_line(&mut line).is_err() {
                    return;
                }
                match serde_json::from_str(&line) {
                    Ok(c) => handle(c, s),
                    Err(e) => {
                        let _ = writeln!(&s, "{}", serde_json::json!({ "error": e.to_string() }));
                    }
                }
            });
        }
    })?;
    Ok(())
}
