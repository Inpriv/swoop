//! `swoop update`: brings an installed Swoop to the newest version.

use crate::{ensure_running, paint};
use anyhow::{bail, Context, Result};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Proc, Stdio};
use std::time::{Duration, Instant};
use swoop_core::apps::in_path;
use swoop_core::config::cache_dir;
use swoop_core::ipc::{self, Command};
use swoop_core::update::{fetch, newer, version_in, Source};
use swoop_core::VERSION;

const EXTENSION: &str = "/usr/share/gnome-shell/extensions/swoop@inpriv.xyz/extension.js";

pub fn run(args: &[String]) -> Result<()> {
    let yes = args.iter().any(|a| a == "-y" || a == "--yes");
    let check = args.iter().any(|a| a == "--check");
    if let Some(a) = args.iter().find(|a| !["-y", "--yes", "--check"].contains(&a.as_str())) {
        bail!("swoop update doesn't know \"{a}\". It takes -y (don't ask) and --check (only look)");
    }
    let from = Source::new();
    let latest = from.latest(Duration::from_secs(15))?;
    if !newer(&latest, VERSION) {
        println!("Swoop {VERSION} is the newest version");
        return Ok(());
    }
    println!("Swoop {latest} is out. You have {VERSION}");
    if check {
        println!("Run `swoop update` to install it");
        return Ok(());
    }

    // Everything that could go wrong for sure, before anything is asked.
    // SAFETY: no arguments, always succeeds.
    if unsafe { libc::geteuid() } == 0 {
        bail!("run `swoop update` as yourself, without sudo. It asks for your password when it needs it");
    }
    let me = std::env::current_exe().context("finding out where Swoop is installed")?;
    let owner = Proc::new("pacman").arg("-Qqo").arg(&me).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if owner != "swoop" {
        bail!("{} was not installed as a package, so update it the way you installed it. The newest version is at {}", me.display(), from.git);
    }
    let ready = from.package(&latest).unwrap_or_else(|e| {
        println!("{}", paint("2", &format!("No ready-made package: {e:#}")));
        None
    });
    if ready.is_none() && !(in_path("git") && in_path("makepkg")) {
        bail!("building Swoop needs a few tools. Install them with: sudo pacman -S --needed git base-devel");
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("add -y to update without being asked");
        }
        let how = if ready.is_some() { "" } else { " It is built on this computer, which takes a few minutes" };
        print!("Install it now?{how} [Y/n] ");
        std::io::stdout().flush()?;
        let mut l = String::new();
        std::io::stdin().read_line(&mut l)?;
        if !matches!(l.trim().to_lowercase().as_str(), "" | "y" | "yes") || l.is_empty() {
            println!("Nothing was changed");
            return Ok(());
        }
    }

    let extension = std::fs::read(EXTENSION).ok();
    let dir = cache_dir();
    std::fs::create_dir_all(&dir)?;
    match ready {
        Some(p) => {
            step(&format!("Downloading {}", p.name));
            let file = dir.join(&p.name);
            fetch(&p, &file)?;
            step("Installing it");
            let r = call(Proc::new("sudo").args(["pacman", "-U", "--noconfirm"]).arg(&file));
            let _ = std::fs::remove_file(&file);
            r?;
        }
        None => build(&from.git, &dir.join("source"), &latest)?,
    }

    let now = Proc::new(&me).arg("--version").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().trim_start_matches("swoop ").to_string()).unwrap_or_default();
    if newer(&latest, &now) {
        bail!("the update ran, but Swoop is still at version {now}. The messages above say why");
    }
    restart()?;
    println!("{}", paint("32", &format!("Swoop is now {now}")));
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("gnome")) && std::fs::read(EXTENSION).ok() != extension {
        println!("Its GNOME extension changed too. Log out and in once to use the new one");
    }
    Ok(())
}

fn step(text: &str) {
    println!("{}", paint("1", text));
}

/// Runs a program in this terminal, so it can ask for a password.
fn call(p: &mut Proc) -> Result<()> {
    let name = p.get_program().to_string_lossy().into_owned();
    let s = p.status().with_context(|| format!("running {name}"))?;
    if !s.success() {
        bail!("{name} stopped with an error, so Swoop was not updated");
    }
    Ok(())
}

/// Builds the package from the newest source. The source and what was built stay in
/// the cache, so that the next update only has to build what changed.
fn build(url: &str, dir: &Path, want: &str) -> Result<()> {
    step("Getting the newest source");
    let git = |args: &[&str]| call(Proc::new("git").arg("-C").arg(dir).args(args));
    let have = dir.join(".git").exists()
        && git(&["remote", "set-url", "origin", url]).is_ok()
        && git(&["fetch", "-q", "--depth", "1", "origin", "main"]).is_ok()
        && git(&["reset", "-q", "--hard", "FETCH_HEAD"]).is_ok();
    if !have {
        let _ = std::fs::remove_dir_all(dir);
        call(Proc::new("git").args(["clone", "-q", "--depth", "1", "--branch", "main", url]).arg(dir))?;
    }
    let at = dir.join("packaging");
    let got = version_in(&std::fs::read_to_string(at.join("PKGBUILD"))?).unwrap_or_default();
    if newer(want, &got) {
        bail!("GitHub is still handing out version {got}. Try again in a few minutes");
    }
    let old = std::fs::read_dir(&at)?.flatten().map(|f| f.path()).filter(|p| p.to_string_lossy().contains(".pkg.tar"));
    old.for_each(|p| drop(std::fs::remove_file(p)));
    step("Building and installing it");
    call(Proc::new("makepkg").args(["-sif", "--nocheck", "--noconfirm"]).current_dir(&at))
}

/// Puts the new version to work if the old one is running.
fn restart() -> Result<()> {
    if ipc::send(&Command::Ping).is_err() {
        return Ok(());
    }
    let service = |what: &[&str]| Proc::new("systemctl").arg("--user").args(what).arg("swoop.service").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if service(&["is-active", "--quiet"]) {
        let _ = Proc::new("systemctl").args(["--user", "daemon-reload"]).stderr(Stdio::null()).status();
        if service(&["restart"]) {
            return Ok(());
        }
    }
    let _ = ipc::send(&Command::Quit);
    let end = Instant::now() + Duration::from_secs(10);
    while ipc::send(&Command::Ping).is_ok() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    ensure_running()
}

/// Where this program is, also after an update has replaced its file.
pub fn here() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?;
    let gone = p.to_str().and_then(|s| s.strip_suffix(" (deleted)")).map(PathBuf::from);
    Some(gone.unwrap_or(p))
}
