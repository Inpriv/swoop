//! Window lists and focus through each compositor's own socket. Knowing what is
//! open saves the model from hunting for it on screen.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Window {
    pub id: String,
    pub title: String,
    pub app: String,
    pub focused: bool,
    /// On a workspace that is showing right now.
    pub visible: bool,
}

pub enum Wm {
    Hyprland(PathBuf),
    Sway(PathBuf),
    Niri(PathBuf),
    X11(Box<x11::Ewmh>),
    Plasma(std::sync::Mutex<plasma::Plasma>),
    /// Through our small extension; without it, GNOME keeps the list to itself.
    Gnome(zbus::blocking::Connection),
    Unknown,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn talk(path: &PathBuf, msg: &[u8]) -> Result<UnixStream> {
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_millis(800)))?;
    s.set_write_timeout(Some(Duration::from_millis(800)))?;
    s.write_all(msg)?;
    Ok(s)
}

fn hypr(path: &PathBuf, cmd: &str) -> Result<String> {
    let mut out = String::new();
    talk(path, cmd.as_bytes())?.read_to_string(&mut out)?;
    Ok(out)
}

fn i3(path: &PathBuf, kind: u32, payload: &str) -> Result<Value> {
    let mut msg = b"i3-ipc".to_vec();
    msg.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    msg.extend_from_slice(&kind.to_ne_bytes());
    msg.extend_from_slice(payload.as_bytes());
    let mut s = talk(path, &msg)?;
    let mut head = [0u8; 14];
    s.read_exact(&mut head)?;
    let len = u32::from_ne_bytes(head[6..10].try_into()?) as usize;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

fn niri(path: &PathBuf, req: Value) -> Result<Value> {
    let mut msg = req.to_string().into_bytes();
    msg.push(b'\n');
    let s = talk(path, &msg)?;
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(s), &mut line)?;
    let mut v: Value = serde_json::from_str(&line)?;
    if let Some(e) = v["Err"].as_str() {
        bail!("niri: {e}");
    }
    Ok(v["Ok"].take())
}

fn st(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

impl Wm {
    pub fn detect() -> Self {
        if let Some(sig) = env("HYPRLAND_INSTANCE_SIGNATURE") {
            let rt = env("XDG_RUNTIME_DIR").unwrap_or_else(|| "/run/user/1000".into());
            for base in [PathBuf::from(rt).join("hypr"), PathBuf::from("/tmp/hypr")] {
                let p = base.join(&sig).join(".socket.sock");
                if p.exists() {
                    return Self::Hyprland(p);
                }
            }
        }
        if let Some(p) = env("NIRI_SOCKET") {
            return Self::Niri(p.into());
        }
        if let Some(p) = env("SWAYSOCK").or_else(|| env("I3SOCK")) {
            return Self::Sway(p.into());
        }
        if env("WAYLAND_DISPLAY").is_some() && env("XDG_CURRENT_DESKTOP").is_some_and(|d| d.to_lowercase().contains("kde")) {
            match plasma::Plasma::connect() {
                Ok(p) => return Self::Plasma(std::sync::Mutex::new(p)),
                Err(e) => log::warn!("window list: {e:#}"),
            }
        }
        if env("WAYLAND_DISPLAY").is_some() && env("XDG_CURRENT_DESKTOP").is_some_and(|d| d.to_lowercase().contains("gnome")) {
            if let Ok(c) = zbus::blocking::Connection::session() {
                return Self::Gnome(c);
            }
        }
        if env("WAYLAND_DISPLAY").is_none() && env("DISPLAY").is_some() {
            if let Ok(x) = x11::Ewmh::connect() {
                return Self::X11(Box::new(x));
            }
        }
        Self::Unknown
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Hyprland(_) => "Hyprland",
            Self::Sway(_) => "Sway/i3",
            Self::Niri(_) => "niri",
            Self::X11(_) => "X11",
            Self::Plasma(_) => "KDE Plasma",
            Self::Gnome(c) => {
                if gnome_ask(c).is_ok() {
                    "GNOME"
                } else {
                    "GNOME without its extension"
                }
            }
            Self::Unknown => "unknown",
        }
    }

    pub fn windows(&self) -> Vec<Window> {
        self.try_windows().unwrap_or_else(|e| {
            log::debug!("window list: {e:#}");
            vec![]
        })
    }

    fn try_windows(&self) -> Result<Vec<Window>> {
        match self {
            Self::Gnome(c) => Ok(gnome_ask(c)?["windows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|w| Window {
                    id: st(&w["id"]),
                    title: st(&w["title"]),
                    app: st(&w["app"]),
                    focused: w["focused"] == true,
                    visible: w["visible"] == true,
                })
                .collect()),
            Self::Hyprland(p) => {
                let clients: Value = serde_json::from_str(&hypr(p, "j/clients")?)?;
                let mons: Value = serde_json::from_str(&hypr(p, "j/monitors")?)?;
                let showing: Vec<i64> = mons.as_array().into_iter().flatten().filter_map(|m| m["activeWorkspace"]["id"].as_i64()).collect();
                Ok(clients
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|c| c["mapped"].as_bool().unwrap_or(true))
                    .map(|c| Window {
                        id: st(&c["address"]),
                        title: st(&c["title"]),
                        app: st(&c["class"]),
                        focused: c["focusHistoryID"].as_i64() == Some(0),
                        visible: c["workspace"]["id"].as_i64().is_some_and(|w| showing.contains(&w)),
                    })
                    .collect())
            }
            Self::Sway(p) => {
                let mut out = vec![];
                walk_i3(&i3(p, 4, "")?, &mut out);
                Ok(out)
            }
            Self::Niri(p) => {
                let v = niri(p, json!("Windows"))?;
                let ws = niri(p, json!("Workspaces"))?;
                let showing: Vec<u64> = ws["Workspaces"].as_array().into_iter().flatten().filter(|w| w["is_active"] == true).filter_map(|w| w["id"].as_u64()).collect();
                Ok(v["Windows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|w| Window {
                        id: w["id"].as_u64().unwrap_or(0).to_string(),
                        title: st(&w["title"]),
                        app: st(&w["app_id"]),
                        focused: w["is_focused"] == true,
                        visible: w["workspace_id"].as_u64().is_some_and(|i| showing.contains(&i)),
                    })
                    .collect())
            }
            Self::X11(x) => x.windows(),
            Self::Plasma(p) => p.lock().unwrap().windows(),
            Self::Unknown => Ok(vec![]),
        }
    }

    pub fn focus(&self, w: &Window) -> Result<()> {
        match self {
            Self::Hyprland(p) => {
                // The id goes into a command string, so accept only what Hyprland issues.
                if !w.id.strip_prefix("0x").is_some_and(|h| h.chars().all(|c| c.is_ascii_hexdigit())) {
                    bail!("unexpected window address");
                }
                // 0.55 and later take Lua; earlier versions take the old syntax.
                let r = hypr(p, &format!("dispatch hl.dsp.focus({{ window = \"address:{}\" }})", w.id))?;
                if r.trim() != "ok" {
                    let r = hypr(p, &format!("dispatch focuswindow address:{}", w.id))?;
                    if r.trim() != "ok" {
                        bail!("Hyprland: {}", r.trim());
                    }
                }
            }
            Self::Sway(p) => {
                let id: i64 = w.id.parse().context("unexpected window id")?;
                let r = i3(p, 0, &format!("[con_id={id}] focus"))?;
                if r[0]["success"] != true {
                    bail!("Sway could not focus that window");
                }
            }
            Self::Niri(p) => {
                let id: u64 = w.id.parse().context("unexpected window id")?;
                niri(p, json!({ "Action": { "FocusWindow": { "id": id } } }))?;
            }
            Self::X11(x) => x.focus(&w.id)?,
            Self::Plasma(p) => p.lock().unwrap().focus(&w.id)?,
            Self::Gnome(c) => {
                let id: u64 = w.id.parse().context("unexpected window id")?;
                let r = c.call_method(Some(GNOME_NAME), GNOME_PATH, Some(GNOME_NAME), "Focus", &(id,))?;
                if !r.body().deserialize::<bool>()? {
                    bail!("that window has closed");
                }
            }
            Self::Unknown => bail!("switching windows by name is not supported on this desktop"),
        }
        Ok(())
    }

    pub fn focused_output(&self) -> Option<String> {
        let r: Result<Option<String>> = (|| {
            Ok(match self {
                Self::Hyprland(p) => {
                    let m: Value = serde_json::from_str(&hypr(p, "j/monitors")?)?;
                    m.as_array().and_then(|a| a.iter().find(|m| m["focused"] == true)).map(|m| st(&m["name"]))
                }
                Self::Sway(p) => {
                    let o = i3(p, 3, "")?;
                    o.as_array().and_then(|a| a.iter().find(|o| o["focused"] == true)).map(|o| st(&o["name"]))
                }
                Self::Niri(p) => niri(p, json!("FocusedOutput"))?["FocusedOutput"]["name"].as_str().map(str::to_string),
                Self::Plasma(p) => p.lock().unwrap().active_output(),
                Self::Gnome(c) => {
                    let (x, y) = pair(&gnome_ask(c)?["pointer"]).context("no pointer position")?;
                    crate::desktop::gnome_screen_at(c, x, y)
                }
                _ => None,
            })
        })();
        r.ok().flatten()
    }

    /// GNOME keeps running the extension it had at login, also after an update.
    pub fn needs_login(&self) -> bool {
        let Self::Gnome(c) = self else { return false };
        gnome_ask(c).is_ok() && c.call_method(Some(GNOME_NAME), GNOME_PATH, Some(GNOME_NAME), "HidePointer", &(false,)).is_err()
    }

    /// The pointer in global logical coordinates, where the desktop tells us.
    pub fn cursor(&self) -> Option<(f64, f64)> {
        match self {
            Self::Hyprland(p) => {
                let v: Value = serde_json::from_str(&hypr(p, "j/cursorpos").ok()?).ok()?;
                Some((v["x"].as_f64()?, v["y"].as_f64()?))
            }
            Self::X11(x) => x.cursor(),
            Self::Gnome(c) => pair(&gnome_ask(c).ok()?["pointer"]),
            _ => None,
        }
    }
}

const GNOME_NAME: &str = "io.github.swoop.Windows";
const GNOME_PATH: &str = "/io/github/swoop/Windows";

fn gnome_ask(c: &zbus::blocking::Connection) -> Result<Value> {
    let r = c.call_method(Some(GNOME_NAME), GNOME_PATH, Some(GNOME_NAME), "List", &())?;
    Ok(serde_json::from_str(&r.body().deserialize::<String>()?)?)
}

fn pair(v: &Value) -> Option<(f64, f64)> {
    Some((v[0].as_f64()?, v[1].as_f64()?))
}

fn walk_i3(node: &Value, out: &mut Vec<Window>) {
    if node["pid"].is_number() || node["window"].is_number() {
        out.push(Window {
            id: node["id"].as_i64().unwrap_or(0).to_string(),
            title: st(&node["name"]),
            app: node["app_id"].as_str().or(node["window_properties"]["class"].as_str()).unwrap_or("").to_string(),
            focused: node["focused"] == true,
            visible: node["visible"].as_bool().unwrap_or(true),
        });
    }
    for k in ["nodes", "floating_nodes"] {
        for n in node[k].as_array().into_iter().flatten() {
            walk_i3(n, out);
        }
    }
}

/// Finds the window a person would mean by `name`.
pub fn find<'a>(windows: &'a [Window], name: &str) -> Option<&'a Window> {
    let n = name.trim().to_lowercase();
    let score = |w: &Window| {
        let (a, t) = (w.app.to_lowercase(), w.title.to_lowercase());
        let short = a.rsplit('.').next().unwrap_or("").to_string();
        if a == n || short == n {
            5
        } else if t == n {
            4
        } else if a.contains(&n) {
            3
        } else if t.contains(&n) {
            2
        } else if n.split_whitespace().all(|p| t.contains(p) || a.contains(p)) {
            1
        } else {
            0
        }
    };
    windows.iter().filter(|w| score(w) > 0 && !n.is_empty()).max_by_key(|w| (score(w), w.visible, !w.focused))
}

pub mod x11 {
    use super::Window;
    use anyhow::{Context, Result};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::*;
    use x11rb::rust_connection::RustConnection;

    x11rb::atom_manager! {
        pub Atoms: AtomsCookie {
            _NET_CLIENT_LIST, _NET_ACTIVE_WINDOW, _NET_WM_NAME, UTF8_STRING,
        }
    }

    pub struct Ewmh {
        c: RustConnection,
        root: u32,
        a: Atoms,
    }

    impl Ewmh {
        pub fn connect() -> Result<Self> {
            let (c, n) = x11rb::connect(None)?;
            let root = c.setup().roots[n].root;
            let a = Atoms::new(&c)?.reply()?;
            Ok(Self { c, root, a })
        }
        fn list(&self, atom: u32) -> Result<Vec<u32>> {
            let r = self.c.get_property(false, self.root, atom, AtomEnum::WINDOW, 0, 1024)?.reply()?;
            Ok(r.value32().map(|v| v.collect()).unwrap_or_default())
        }
        pub fn windows(&self) -> Result<Vec<Window>> {
            let active = self.list(self.a._NET_ACTIVE_WINDOW)?.first().copied().unwrap_or(0);
            let mut out = vec![];
            for w in self.list(self.a._NET_CLIENT_LIST)? {
                let name = self.c.get_property(false, w, self.a._NET_WM_NAME, self.a.UTF8_STRING, 0, 256)?.reply();
                let class = self.c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 128)?.reply();
                let map = self.c.get_window_attributes(w)?.reply();
                let (Ok(name), Ok(class), Ok(map)) = (name, class, map) else { continue };
                let app = class.value.split(|b| *b == 0).filter(|s| !s.is_empty()).next_back().unwrap_or(&[]);
                out.push(Window {
                    id: w.to_string(),
                    title: String::from_utf8_lossy(&name.value).into_owned(),
                    app: String::from_utf8_lossy(app).into_owned(),
                    focused: w == active,
                    visible: map.map_state == MapState::VIEWABLE,
                });
            }
            Ok(out)
        }
        pub fn focus(&self, id: &str) -> Result<()> {
            let w: u32 = id.parse().context("unexpected window id")?;
            let ev = ClientMessageEvent::new(32, w, self.a._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
            self.c.send_event(false, self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev)?;
            self.c.flush()?;
            Ok(())
        }
        pub fn cursor(&self) -> Option<(f64, f64)> {
            let p = self.c.query_pointer(self.root).ok()?.reply().ok()?;
            Some((p.root_x as f64, p.root_y as f64))
        }
    }
}

pub mod plasma {
    //! KWin's window list, granted through the same .desktop entry as input.
    use super::Window;
    use anyhow::{Context, Result};
    use std::collections::BTreeMap;
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
    use wayland_protocols_plasma::plasma_window_management::client::{
        org_kde_plasma_window::{self, OrgKdePlasmaWindow},
        org_kde_plasma_window_management::{self, OrgKdePlasmaWindowManagement},
    };

    const ACTIVE: u32 = 0x1;
    const MINIMIZED: u32 = 0x2;
    const SKIP_TASKBAR: u32 = 0x1000;

    struct Entry {
        proxy: OrgKdePlasmaWindow,
        title: String,
        app: String,
        state: u32,
    }

    #[derive(Default)]
    struct State {
        manager: Option<OrgKdePlasmaWindowManagement>,
        list: BTreeMap<String, Entry>,
    }

    pub struct Plasma {
        queue: EventQueue<State>,
        st: State,
        bus: Option<zbus::blocking::Connection>,
    }

    impl Plasma {
        pub fn connect() -> Result<Self> {
            let conn = Connection::connect_to_env()?;
            let mut queue = conn.new_event_queue();
            conn.display().get_registry(&queue.handle(), ());
            let mut st = State::default();
            queue.roundtrip(&mut st)?;
            st.manager.as_ref().context("KWin has not authorised Swoop to list windows")?;
            Ok(Self { queue, st, bus: zbus::blocking::Connection::session().ok() })
        }
        pub fn windows(&mut self) -> Result<Vec<Window>> {
            // One trip learns of new windows, the next brings their details.
            self.queue.roundtrip(&mut self.st)?;
            self.queue.roundtrip(&mut self.st)?;
            Ok(self
                .st
                .list
                .iter()
                .filter(|(_, e)| e.state & SKIP_TASKBAR == 0)
                .map(|(id, e)| Window {
                    id: id.clone(),
                    title: e.title.clone(),
                    app: e.app.clone(),
                    focused: e.state & ACTIVE != 0,
                    visible: e.state & MINIMIZED == 0,
                })
                .collect())
        }
        pub fn focus(&mut self, id: &str) -> Result<()> {
            let e = self.st.list.get(id).context("that window has closed")?;
            e.proxy.set_state(ACTIVE | MINIMIZED, ACTIVE);
            self.queue.roundtrip(&mut self.st)?;
            Ok(())
        }
        pub fn active_output(&self) -> Option<String> {
            let r = self.bus.as_ref()?.call_method(Some("org.kde.KWin"), "/KWin", Some("org.kde.KWin"), "activeOutputName", &()).ok()?;
            r.body().deserialize::<String>().ok().filter(|s| !s.is_empty())
        }
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for State {
        fn event(s: &mut Self, r: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = ev {
                if interface == "org_kde_plasma_window_management" {
                    s.manager = Some(r.bind(name, version.min(16), qh, ()));
                }
            }
        }
    }

    impl Dispatch<OrgKdePlasmaWindowManagement, ()> for State {
        fn event(s: &mut Self, m: &OrgKdePlasmaWindowManagement, ev: org_kde_plasma_window_management::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
            if let org_kde_plasma_window_management::Event::WindowWithUuid { uuid, .. } = ev {
                let proxy = m.get_window_by_uuid(uuid.clone(), qh, uuid.clone());
                s.list.insert(uuid, Entry { proxy, title: String::new(), app: String::new(), state: 0 });
            }
        }
    }

    impl Dispatch<OrgKdePlasmaWindow, String> for State {
        fn event(s: &mut Self, w: &OrgKdePlasmaWindow, ev: org_kde_plasma_window::Event, id: &String, _: &Connection, _: &QueueHandle<Self>) {
            use org_kde_plasma_window::Event;
            if let Event::Unmapped = ev {
                s.list.remove(id);
                w.destroy();
                return;
            }
            let Some(e) = s.list.get_mut(id) else { return };
            match ev {
                Event::TitleChanged { title } => e.title = title,
                Event::AppIdChanged { app_id } => e.app = app_id,
                Event::StateChanged { flags } => e.state = flags,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(app: &str, title: &str) -> Window {
        Window { app: app.into(), title: title.into(), visible: true, ..Default::default() }
    }

    #[test]
    fn picks_the_obvious_window() {
        let v = [w("foot", "vim firefox-notes.md"), w("org.mozilla.firefox", "GitHub"), w("org.gnome.TextEditor", "todo.txt")];
        assert_eq!(find(&v, "firefox").unwrap().title, "GitHub");
        assert_eq!(find(&v, "TextEditor").unwrap().title, "todo.txt");
        assert_eq!(find(&v, "todo").unwrap().app, "org.gnome.TextEditor");
        assert!(find(&v, "gimp").is_none());
        assert!(find(&v, "").is_none());
    }
}
