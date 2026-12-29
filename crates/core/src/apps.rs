//! Launching apps from their .desktop files, like an app launcher would.

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Default)]
pub struct App {
    pub id: String,
    pub name: String,
    generic: String,
    keywords: String,
    exec: String,
    terminal: bool,
}

#[derive(Default)]
pub struct Apps {
    list: Vec<App>,
}

fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let user = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
    let sys = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut v = vec![PathBuf::from(user)];
    v.extend(sys.split(':').map(PathBuf::from));
    v.push(format!("{home}/.local/share/flatpak/exports/share").into());
    v.push("/var/lib/flatpak/exports/share".into());
    v
}

fn parse(id: &str, text: &str) -> Option<App> {
    let mut a = App { id: id.trim_end_matches(".desktop").into(), ..Default::default() };
    let mut section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = line.split_once('=').filter(|_| section) else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" => a.name = v.into(),
            "GenericName" => a.generic = v.into(),
            "Keywords" => a.keywords = v.into(),
            "Exec" => a.exec = v.into(),
            "Terminal" => a.terminal = v == "true",
            "NoDisplay" | "Hidden" if v == "true" => return None,
            "Type" if v != "Application" => return None,
            _ => {}
        }
    }
    (!a.name.is_empty() && !a.exec.is_empty()).then_some(a)
}

fn scan(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Option<App>>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if path.is_dir() {
            scan(&path, &format!("{prefix}{name}-"), out);
        } else if name.ends_with(".desktop") {
            let id = format!("{prefix}{name}");
            // The first directory wins, so users can override or hide entries.
            if !out.contains_key(&id) {
                let app = std::fs::read_to_string(&path).ok().and_then(|t| parse(&id, &t));
                out.insert(id, app);
            }
        }
    }
}

impl Apps {
    pub fn load() -> Self {
        let mut m = BTreeMap::new();
        for d in data_dirs() {
            scan(&d.join("applications"), "", &mut m);
        }
        Self { list: m.into_values().flatten().collect() }
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn find(&self, query: &str) -> Option<&App> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        let words: Vec<&str> = q.split_whitespace().collect();
        let score = |a: &App| -> i32 {
            let name = a.name.to_lowercase();
            let id = a.id.to_lowercase();
            let short = id.rsplit('.').next().unwrap_or("");
            let bin = a.exec.split_whitespace().next().and_then(|b| b.rsplit('/').next()).unwrap_or("").to_lowercase();
            let hay = format!("{name} {} {} {id}", a.generic.to_lowercase(), a.keywords.to_lowercase());
            let base = if name == q {
                100
            } else if short == q || bin == q {
                90
            } else if a.generic.to_lowercase() == q {
                80
            } else if name.starts_with(&q) {
                70
            } else if words.iter().all(|w| name.contains(w)) {
                60
            } else if words.iter().all(|w| hay.contains(w)) {
                40
            } else {
                return 0;
            };
            base * 100 - (name.len() as i32).min(99)
        };
        self.list.iter().map(|a| (score(a), a)).filter(|(s, _)| *s > 0).max_by_key(|(s, _)| *s).map(|(_, a)| a)
    }

    /// Launches by name. Returns the name of what was started.
    pub fn open(&self, query: &str) -> Result<String> {
        let app = self.find(query).with_context(|| format!("no installed app matches \"{query}\""))?;
        let mut argv = split_exec(&app.exec, app);
        if argv.is_empty() {
            bail!("{} has no command to run", app.name);
        }
        if app.terminal {
            let t = terminal().context("no terminal emulator found")?;
            let mut v = vec![t.clone()];
            if !t.ends_with("foot") && !t.ends_with("kitty") {
                v.push("-e".into());
            }
            v.append(&mut argv);
            argv = v;
        }
        spawn(&argv)?;
        Ok(app.name.clone())
    }
}

fn terminal() -> Option<String> {
    std::env::var("TERMINAL").ok().filter(|t| !t.is_empty()).or_else(|| {
        ["foot", "kitty", "alacritty", "ghostty", "wezterm", "konsole", "xterm"].iter().find(|t| in_path(t)).map(|t| t.to_string())
    })
}

pub fn in_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// Splits an Exec line per the desktop entry spec: quotes, escapes, field codes.
fn split_exec(exec: &str, app: &App) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' => cur.extend(it.next()),
            '%' => match it.next() {
                Some('%') => cur.push('%'),
                Some('c') => cur.push_str(&app.name),
                _ => {}
            },
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Starts a program that outlives Swoop. Under systemd it gets its own scope,
/// so restarting the service does not close the user's apps.
pub fn spawn(argv: &[String]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let prepare = |mut c: Command| {
        // Swoop picks a light renderer for itself; apps should not inherit it.
        if std::env::var_os("SWOOP_SET_RENDERER").is_some() {
            c.env_remove("GSK_RENDERER").env_remove("SWOOP_SET_RENDERER");
        }
        if std::env::var_os("SWOOP_SET_BACKEND").is_some() {
            c.env_remove("GDK_BACKEND").env_remove("SWOOP_SET_BACKEND");
        }
        // The key is ours, not something every app you open should see.
        c.env_remove("OPENROUTER_API_KEY");
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        c
    };
    let direct = || {
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]);
        prepare(c)
    };
    let scoped = std::env::var_os("INVOCATION_ID").is_some() && in_path("systemd-run");
    let mut cmd = if scoped {
        let mut c = Command::new("systemd-run");
        c.args(["--user", "--scope", "--collect", "--quiet", "--slice=app.slice", "--"]).args(argv);
        prepare(c)
    } else {
        direct()
    };
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", argv[0]))?;
    if scoped {
        // Without a working user manager systemd-run fails at once; start directly.
        let end = std::time::Instant::now() + std::time::Duration::from_millis(120);
        while std::time::Instant::now() < end {
            match child.try_wait() {
                Ok(Some(st)) if !st.success() => {
                    child = direct().spawn().with_context(|| format!("starting {}", argv[0]))?;
                    break;
                }
                Ok(Some(_)) => return Ok(()),
                _ => std::thread::sleep(std::time::Duration::from_millis(4)),
            }
        }
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Opens a web address in the default browser. Only web and mail links.
pub fn open_url(url: &str) -> Result<String> {
    let u = url.trim();
    if u.is_empty() || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("\"{u}\" is not a web address");
    }
    let full = match u.split_once(':') {
        Some((s, _)) if ["http", "https", "mailto"].contains(&s.to_lowercase().as_str()) => u.to_string(),
        Some((s, rest)) if !rest.starts_with(|c: char| c.is_ascii_digit()) && !s.contains('.') => {
            bail!("Swoop only opens http, https and mailto links");
        }
        _ => format!("https://{u}"),
    };
    spawn(&["xdg-open".into(), full.clone()])?;
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, exec: &str) -> App {
        App { id: id.into(), name: name.into(), exec: exec.into(), ..Default::default() }
    }

    #[test]
    fn finds_apps_by_loose_name() {
        let apps = Apps { list: vec![
            app("firefox", "Firefox", "/usr/lib/firefox/firefox %u"),
            app("firefox-developer-edition", "Firefox Developer Edition", "firefox-dev %u"),
            app("org.gnome.TextEditor", "Text Editor", "gnome-text-editor %U"),
            app("foot", "Foot", "foot"),
        ] };
        assert_eq!(apps.find("firefox").unwrap().id, "firefox");
        assert_eq!(apps.find("Firefox dev").unwrap().id, "firefox-developer-edition");
        assert_eq!(apps.find("text editor").unwrap().id, "org.gnome.TextEditor");
        assert!(apps.find("photoshop").is_none());
    }

    #[test]
    fn exec_lines() {
        let a = app("x", "My App", "");
        assert_eq!(split_exec("firefox %u", &a), ["firefox"]);
        assert_eq!(split_exec("\"/opt/My App/run\" --title %c --rate=5%%", &a), ["/opt/My App/run", "--title", "My App", "--rate=5%"]);
        assert_eq!(split_exec("env A=1 app", &a), ["env", "A=1", "app"]);
    }

    #[test]
    fn urls() {
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "", "a b"] {
            assert!(open_url(bad).is_err(), "{bad}");
        }
    }
}
