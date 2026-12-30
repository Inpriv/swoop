//! `swoop`: the command you bind to keys, plus setup and diagnostics.
//! Kept free of GTK so a key press reaches the running app in a millisecond.

mod update;

use anyhow::{bail, Result};
use std::io::{BufRead, IsTerminal, Write};
use std::process::{Command as Proc, Stdio};
use std::time::{Duration, Instant};
use swoop_core::config::{self, Config};
use swoop_core::engine::{self, Cmd, Ui};
use swoop_core::ipc::{self, Command};
use swoop_core::openrouter::{runtime, Client};
use swoop_core::learn;
use swoop_core::prompt::Coords;

const HELP: &str = "\
Swoop drives your desktop with OpenRouter models.

  swoop                 open or close the bar (bind this to a key)
  swoop voice           start or stop listening (bind this too)
  swoop undo            undo the last task that changed something
  swoop stop            stop whatever it is doing, right now
  swoop yes | no        answer a permission question from a key binding
  swoop do TASK         run a task and follow it here in the terminal
  swoop do --here TASK  the same without the background app

  swoop key             save your OpenRouter API key
  swoop doctor          check that everything works, and how to fix what doesn't
  swoop bench [MODEL..] measure speed and click accuracy on your connection
  swoop last            show the most recent tasks
  swoop settings        change models, colours, shortcuts and limits in a window
  swoop config          open the settings file instead
  swoop update          install the newest version
  swoop quit            close the background app
";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("error")).init();
    // Piping into `head` should end quietly.
    // SAFETY: restoring a default signal disposition at startup.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("{} {e:#}", paint("31", "swoop:"));
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let rest = &args[args.len().min(1)..];
    match args.first().map(String::as_str) {
        None | Some("toggle") => tell(Command::Toggle, true),
        Some("open") => tell(Command::Open, true),
        Some("hide" | "close") => tell(Command::Hide, false),
        Some("voice" | "listen") => tell(Command::Voice, true),
        Some("stop") => tell(Command::Stop, false),
        Some("yes") => tell(Command::Yes, false),
        Some("no") => tell(Command::No, false),
        Some("quit") => tell(Command::Quit, false),
        Some("do" | "ask") => {
            let here = rest.first().is_some_and(|a| a == "--here");
            let task = rest[usize::from(here)..].join(" ");
            if task.trim().is_empty() {
                bail!("say what to do, for example: swoop do open firefox");
            }
            if here { run_here(&task) } else { follow(&task) }
        }
        Some("undo") => match rest.first().map(String::as_str) {
            None => follow("undo"),
            Some("--here") => run_here("undo"),
            Some(_) => bail!("`swoop undo` undoes the last task. For anything else, use `swoop do`"),
        },
        Some("settings" | "preferences") => settings(),
        Some("key") => set_key(),
        Some("doctor") => doctor(),
        Some("bench") => bench(rest),
        Some("last" | "history") => last(),
        Some("config") => {
            Config::load()?;
            println!("{}", config::config_path().display());
            if std::io::stdout().is_terminal() {
                let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nano".into());
                Proc::new("sh").arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(config::config_path()).status()?;
                Config::load()?;
            }
            Ok(())
        }
        Some("update" | "upgrade") => update::run(rest),
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(())
        }
        Some("-V" | "--version" | "version") => {
            println!("swoop {}", swoop_core::VERSION);
            Ok(())
        }
        Some(other) => bail!("unknown command \"{other}\". Run `swoop help` for the list"),
    }
}

pub(crate) fn paint(code: &str, s: &str) -> String {
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.into()
    }
}

/// Starts the background app if needed and waits until it answers.
pub(crate) fn ensure_running() -> Result<()> {
    if ipc::send(&Command::Ping).is_ok() {
        return Ok(());
    }
    // Prefer the binary next to this one, so a build tree works uninstalled.
    let near = update::here().map(|p| p.with_file_name("swoopd")).filter(|p| p.exists());
    let bin = near.unwrap_or_else(|| "swoopd".into());
    use std::os::unix::process::CommandExt;
    let mut child = Proc::new(&bin)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| anyhow::anyhow!("could not start swoopd: {e}"))?;
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end {
        if ipc::send(&Command::Ping).is_ok() {
            return Ok(());
        }
        if let Ok(Some(s)) = child.try_wait() {
            bail!("swoopd exited right away ({s}). Run `swoopd` in a terminal to see why");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    bail!("swoopd did not start in time. Run `swoopd` in a terminal to see why")
}

fn tell(c: Command, start: bool) -> Result<()> {
    if ipc::send(&c).is_ok() {
        return Ok(());
    }
    if !start {
        bail!("Swoop is not running");
    }
    ensure_running()?;
    // The first toggle always means "open".
    ipc::send(&if c == Command::Toggle { Command::Open } else { c })?;
    Ok(())
}

fn show(v: &serde_json::Value, start: Instant) -> Option<Result<()>> {
    let t = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let at = paint("2", &format!("{:6.2}s", start.elapsed().as_secs_f64()));
    match v["event"].as_str()? {
        "action" => println!("{at}  {}", t("text")),
        "message" => println!("{at}  {}", paint("1", &t("text"))),
        "mark" if t("label").is_empty() => println!("{at}  Pointing something out"),
        "mark" => println!("{at}  Pointing out {}", t("label")),
        "confirm" => println!("{at}  {} {}", paint("33", "Needs your OK:"), t("text")),
        "paused" => println!("{at}  Paused while you use the mouse"),
        "turn" => {
            let who = v["model"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
            let via = if t("provider").is_empty() { String::new() } else { format!(" via {}", t("provider")) };
            println!("{at}  {}", paint("2", &format!("look {} ms, first word {} ms, turn {} ms, {who}{via}", v["look_ms"], v["ttft_ms"], v["turn_ms"])));
        }
        "done" => {
            println!("{at}  {}", paint("32", &t("text")));
            println!("{}", paint("2", &format!("         {} steps, ${:.4}", v["steps"], v["cost"].as_f64().unwrap_or(0.0))));
            return Some(Ok(()));
        }
        "ask" => {
            println!("{at}  {}", paint("33", &t("text")));
            unfinished();
        }
        "stopped" => {
            println!("{at}  Stopped");
            unfinished();
        }
        "error" => return Some(Err(anyhow::anyhow!("{}", t("text")))),
        _ => {}
    }
    None
}

/// The task did not get done, so in `swoop do ... && something` the rest must not run.
fn unfinished() -> ! {
    let _ = std::io::stdout().flush();
    std::process::exit(1)
}

fn follow(task: &str) -> Result<()> {
    ensure_running()?;
    let start = Instant::now();
    let r = ipc::send(&Command::Do { task: task.into() })?;
    for line in r.lines() {
        if let Ok(v) = serde_json::from_str(&line?) {
            if let Some(r) = show(&v, start) {
                return r;
            }
        }
    }
    bail!("Swoop closed before the task finished")
}

fn run_here(task: &str) -> Result<()> {
    let start = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel::<Ui>();
    let e = engine::start(move |u| {
        let _ = tx.send(u);
    });
    e.commands.send(Cmd::Say(task.into()))?;
    for u in rx {
        let ask = matches!(u, Ui::Confirm { .. });
        if let Some(r) = show(&serde_json::to_value(&u)?, start) {
            return r;
        }
        if ask {
            print!("         Allow it? [y/N] ");
            std::io::stdout().flush()?;
            let mut l = String::new();
            std::io::stdin().read_line(&mut l)?;
            e.commands.send(Cmd::Approve(matches!(l.trim(), "y" | "Y" | "yes")))?;
        }
    }
    bail!("the engine stopped unexpectedly")
}

/// Opens the settings window, which lives in the same program as the bar.
fn settings() -> Result<()> {
    use std::os::unix::process::CommandExt;
    let near = update::here().map(|p| p.with_file_name("swoopd")).filter(|p| p.exists());
    let mut child = Proc::new(near.unwrap_or_else(|| "swoopd".into())).arg("settings").stdin(Stdio::null()).stdout(Stdio::null()).process_group(0).spawn().map_err(|e| anyhow::anyhow!("could not open the settings: {e}"))?;
    // It stays open by itself. Only wait long enough to hear about a failed start.
    std::thread::sleep(Duration::from_millis(400));
    match child.try_wait()? {
        Some(s) if !s.success() => bail!("the settings window could not open. `swoop config` opens the settings file instead"),
        _ => Ok(()),
    }
}

fn read_secret() -> Result<String> {
    let mut line = String::new();
    // SAFETY: termios calls on stdin with a properly initialised struct; the
    // original settings are restored before returning.
    unsafe {
        let mut old: libc::termios = std::mem::zeroed();
        let tty = libc::tcgetattr(0, &mut old) == 0;
        if tty {
            let mut hidden = old;
            hidden.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &hidden);
        }
        let r = std::io::stdin().read_line(&mut line);
        if tty {
            libc::tcsetattr(0, libc::TCSANOW, &old);
            println!();
        }
        r?;
    }
    Ok(line.trim().to_string())
}

fn set_key() -> Result<()> {
    if std::io::stdin().is_terminal() {
        println!("Create a key at https://openrouter.ai/keys. A small credit limit on it is a good idea.");
        print!("Paste it here (it stays hidden): ");
        std::io::stdout().flush()?;
    }
    let key = read_secret()?;
    if key.is_empty() {
        bail!("no key entered; nothing changed");
    }
    let cfg = Config::load()?;
    match runtime().block_on(Client::new(&cfg, &key)?.check_key()) {
        Ok(left) => {
            config::save_api_key(&key)?;
            println!("{} Saved to {}", paint("32", "The key works."), config::key_path().display());
            if let Some(l) = left {
                println!("It has ${l:.2} left on its limit.");
            }
            Ok(())
        }
        Err(e) => bail!("{e}. Nothing was saved"),
    }
}

fn doctor() -> Result<()> {
    let mut bad = 0;
    let mut line = |ok: Option<bool>, what: &str, detail: String| {
        let mark = match ok {
            Some(true) => paint("32", "ok  "),
            Some(false) => {
                bad += 1;
                paint("31", "fix ")
            }
            None => paint("33", "note"),
        };
        println!("{mark}  {what:<12} {detail}");
    };
    let cfg = match Config::load() {
        Ok(c) => {
            line(Some(true), "Settings", config::config_path().display().to_string());
            c
        }
        Err(e) => {
            line(Some(false), "Settings", format!("{e:#}"));
            Config::default()
        }
    };
    match swoop_core::update::Source::new().latest(Duration::from_secs(4)) {
        Ok(v) if swoop_core::update::newer(&v, swoop_core::VERSION) => line(None, "Version", format!("{}, and {v} is out. Run `swoop update`", swoop_core::VERSION)),
        Ok(_) => line(Some(true), "Version", format!("{}, the newest", swoop_core::VERSION)),
        Err(_) => line(Some(true), "Version", swoop_core::VERSION.into()),
    }
    match config::api_key() {
        None => line(Some(false), "API key", "not set. Run `swoop key`".into()),
        Some(k) => {
            let t = Instant::now();
            let check = Client::new(&cfg, &k).map_err(|e| e.to_string()).and_then(|c| runtime().block_on(c.check_key()));
            match check {
                Ok(left) => {
                    let left = left.map_or(String::new(), |l| format!(", ${l:.2} left on its limit"));
                    line(Some(true), "API key", format!("works; OpenRouter answered in {} ms{left}", t.elapsed().as_millis()));
                    if let Ok(c) = Client::new(&cfg, &k) {
                        let (w, h) = screen_size(&cfg);
                        let size = learn::size(&cfg, w, h);
                        learn::begin(&cfg, &c, size);
                        for m in [&cfg.models.fast, &cfg.models.smart] {
                            learn::ready(m, Duration::from_secs(20));
                            match learn::known(m, size) {
                                Some(l) if l.good() => {
                                    let (x, y) = ((l.moves().0 * w).round(), (l.moves().1 * h).round());
                                    let fixed = if l.fix.is_none() { String::new() } else { format!(". It is always off by the same amount, so Swoop moves its clicks (by {x:+} across and {y:+} down in the middle of the screen)") };
                                    line(Some(true), "Model", format!("{m} hit {} of {} buttons in a quick test{fixed}", l.hits, l.of))
                                }
                                Some(l) => line(Some(false), "Model", format!("{m} hit only {} of {} buttons in a quick test, so clicks may miss. Compare others with `swoop bench`, then change it with `swoop config`", l.hits, l.of)),
                                None if cfg.models.check && !cfg.models.coords.contains_key(m) => line(None, "Model", format!("{m} didn't answer the quick test. `swoop bench` shows why")),
                                None => {}
                            }
                        }
                    }
                }
                Err(e) => line(Some(false), "API key", e),
            }
        }
    }
    let wm = swoop_core::wm::Wm::detect();
    match swoop_core::desktop::connect(&cfg.screen.backend) {
        Err(e) => line(Some(false), "Desktop", format!("{e:#}")),
        Ok(mut d) => {
            if let Some(text) = d.will_ask() {
                line(None, "Permission", text.into());
            }
            let names: Vec<String> = d.screens().iter().map(|s| format!("{} {}x{}", s.name, s.w, s.h)).collect();
            line(Some(true), "Desktop", format!("{} input, {}", d.backend(), names.join(", ")));
            // The first capture sets up buffers; time the second.
            match d.capture().and_then(|_| {
                let t = Instant::now();
                let f = d.capture()?;
                let grab = t.elapsed();
                let e = swoop_core::image::Encoder::default().encode(&f, None, cfg.speed.image_long_edge, cfg.speed.jpeg_quality, &[])?;
                Ok((f, grab, t.elapsed() - grab, e))
            }) {
                Ok((f, a, b, e)) => {
                    let blank = f.data.chunks_exact(4).all(|p| p[..3] == f.data[..3]);
                    line(
                        Some(true),
                        "Screenshots",
                        format!("{}x{} in {} ms, encoded to {} KB in {} ms", f.w, f.h, a.as_millis(), e.jpeg.len() / 1024, b.as_millis()),
                    );
                    if blank {
                        line(None, "", "the screenshot is one flat colour. If your screen isn't, the compositor is blocking capture".into());
                    }
                }
                Err(e) => line(Some(false), "Screenshots", format!("{e:#}")),
            }
            match aim(&mut *d, &wm) {
                Some(off) if off <= 3.0 => line(Some(true), "Pointer", "lands exactly where it should".into()),
                Some(off) => line(Some(false), "Pointer", format!("lands up to {off:.0} pixels off. Please report this output at https://github.com/Inpriv/swoop/issues")),
                None => {}
            }
        }
    }
    let n = wm.windows().len();
    match wm.name() {
        "unknown" => line(None, "Windows", "no window list on this desktop; Swoop finds windows by looking".into()),
        "GNOME without its extension" => line(
            None,
            "Windows",
            "Swoop can't see which windows are open. It works, but can't ask before Enter sends a chat message. \
             To fix that, log out and in once, then run `gnome-extensions enable swoop@inpriv.xyz`"
                .into(),
        ),
        w => line(Some(true), "Windows", format!("{n} open, through {w}")),
    }
    if wm.needs_login() {
        line(None, "Extension", "GNOME still runs the one from before the update. Log out and in once, so Swoop can hide your pointer while it works".into());
    }
    match swoop_core::takeover::source() {
        "none" => line(
            None,
            "Take over",
            "Swoop can't tell when you move the mouse. Install the udev rule from the package, then replug the mouse or reboot. `swoop stop` always works".into(),
        ),
        s => line(Some(true), "Take over", format!("notices you through {s}")),
    }
    let rec = ["parec", "pw-record", "arecord"].into_iter().find(|b| swoop_core::apps::in_path(b));
    match rec {
        Some(r) => line(Some(true), "Voice", format!("records with {r}, transcribes with {}", cfg.voice.model)),
        None if !cfg.voice.recorder.is_empty() => line(Some(true), "Voice", format!("records with {}", cfg.voice.recorder)),
        None => line(None, "Voice", "no recorder found. Install one with: sudo pacman -S libpulse".into()),
    }
    line(Some(true), "Apps", format!("{} can be opened by name", swoop_core::apps::Apps::load().len()));
    let up = ipc::send(&Command::Ping).is_ok();
    line(if up { Some(true) } else { None }, "Background", if up { "running".into() } else { "not running; it starts when you run `swoop`".into() });
    if bad > 0 {
        bail!("{bad} thing{} to fix above", if bad == 1 { "" } else { "s" });
    }
    Ok(())
}

/// Moves the pointer to a few places and asks the desktop where it went. Returns
/// the largest miss, or None on desktops that don't tell.
fn aim(d: &mut dyn swoop_core::desktop::Desktop, wm: &swoop_core::wm::Wm) -> Option<f64> {
    let home = wm.cursor()?;
    let s = d.screen();
    let place = |x: f64, y: f64| (s.x as f64 + x * s.w as f64, s.y as f64 + y * s.h as f64);
    let miss = |to: (f64, f64)| wm.cursor().map(|at| (at.0 - to.0).abs().max((at.1 - to.1).abs()));
    let mut worst = 0f64;
    for (x, y) in [(0.25, 0.3), (0.85, 0.35), (0.55, 0.9)] {
        d.pointer(x, y).and_then(|_| d.sync()).ok()?;
        let end = Instant::now() + Duration::from_millis(400);
        while miss(place(x, y))? > 1.5 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        worst = worst.max(miss(place(x, y))?);
    }
    let _ = d.pointer((home.0 - s.x as f64) / s.w.max(1) as f64, (home.1 - s.y as f64) / s.h.max(1) as f64);
    let _ = d.sync();
    Some(worst)
}

/// The size of the screen Swoop would work on, without asking for permission.
fn screen_size(cfg: &Config) -> (f64, f64) {
    let want = if cfg.screen.output.is_empty() { swoop_core::wm::Wm::detect().focused_output().unwrap_or_default() } else { cfg.screen.output.clone() };
    let s = swoop_core::desktop::connect(&cfg.screen.backend).ok().map(|d| d.screens().into_iter().find(|s| s.name == want).unwrap_or_else(|| d.screen()));
    s.filter(|s| s.w > 0 && s.h > 0).map_or((1920.0, 1080.0), |s| (s.w as f64, s.h as f64))
}

fn bench(models: &[String]) -> Result<()> {
    let cfg = Config::load()?;
    let key = config::api_key().ok_or_else(|| anyhow::anyhow!("add your OpenRouter API key first: run `swoop key`"))?;
    let client = Client::new(&cfg, &key)?;
    let _ = runtime().block_on(client.check_key()).map_err(|e| anyhow::anyhow!("{e}"))?;
    let list: Vec<(String, String)> = if models.is_empty() {
        vec![
            (cfg.models.fast.clone(), cfg.models.fast_effort.clone()),
            (cfg.models.smart.clone(), cfg.models.smart_effort.clone()),
            ("qwen/qwen4-35b-a3b".into(), "none".into()),
        ]
    } else {
        // MODEL or MODEL@EFFORT
        models.iter().map(|m| m.split_once('@').map_or((m.clone(), cfg.models.fast_effort.clone()), |(a, b)| (a.into(), b.into()))).collect()
    };
    const ROUNDS: u64 = 10;
    let (w, h) = screen_size(&cfg);
    let size = learn::size(&cfg, w, h);
    println!("{ROUNDS} clicks per model. Times are from sending the screenshot until the click could run.\n");
    println!("{:<44} {:>7} {:>9} {:>8} {:>9}  {}", "model", "hits", "click", "1st word", "cost", "provider");
    for (m, eff) in list {
        let r = swoop_core::bench::run(&cfg, &client, &m, &eff, ROUNDS, size, |i| {
            if std::io::stdout().is_terminal() {
                print!("\r{m} {}/{ROUNDS}", i + 1);
                let _ = std::io::stdout().flush();
            }
        });
        if std::io::stdout().is_terminal() {
            print!("\r\x1b[K");
        }
        let own = cfg.models.coords.get(&m).cloned();
        let used = learn::coords(&cfg, &m, size, size);
        let answered = r.rounds.iter().filter(|x| x.raw.is_some()).count();
        let judged = (answered >= 5).then(|| learn::judge(&r.rounds, used, size));
        // The user's own setting stands; otherwise what this run has shown counts.
        let hits = judged.as_ref().filter(|_| own.is_none()).map_or(r.hits(used), |k| k.hits);
        let name = if eff.is_empty() || eff == "none" { m.clone() } else { format!("{m} ({eff})") };
        let mut prov: Vec<&str> = r.rounds.iter().map(|x| x.provider.as_str()).filter(|p| !p.is_empty()).collect();
        prov.sort_unstable();
        prov.dedup();
        println!(
            "{name:<44} {:>4}/{:<2} {:>6} ms {:>5} ms {:>9}  {}",
            hits,
            r.rounds.len(),
            r.median(|x| x.action_ms),
            r.median(|x| x.ttft_ms),
            format!("${:.4}", r.cost()),
            prov.join(", ")
        );
        if let Some(e) = r.rounds.iter().find_map(|x| x.error.as_ref()) {
            println!("  {}", paint("33", e));
        }
        let Some(k) = judged else { continue };
        let now = if used.plain() == Coords::Norm { "norm" } else { "pixel" };
        if k.coords != now {
            if own.is_some() {
                println!("  {}", paint("33", &format!("This model writes positions as \"{0}\". Change it under [models.coords] in the config:  \"{m}\" = \"{0}\"", k.coords)));
            } else {
                println!("  {}", paint("33", &format!("This model writes positions as \"{}\". Swoop knows that now", k.coords)));
            }
        }
        if k.fix.is_some() && own.is_none() {
            println!("  {}", paint("33", &format!("Its clicks are always off by the same amount. Swoop now moves them, by {:+} across and {:+} down in the middle of your screen", (k.moves().0 * w).round(), (k.moves().1 * h).round())));
        }
        learn::save(&m, size, k);
    }
    Ok(())
}

fn last() -> Result<()> {
    let text = std::fs::read_to_string(config::state_dir().join("history.jsonl")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        println!("Nothing yet. Try: swoop do open a text editor and write a haiku");
    }
    for l in lines.iter().rev().take(5).rev() {
        let v: serde_json::Value = serde_json::from_str(l)?;
        let what = v["undoes_task"].as_str().map(|t| format!(": {t}")).unwrap_or_default();
        println!("{}", paint("1", &format!("{}{what}", v["task"].as_str().unwrap_or(""))));
        for (i, t) in v["turns"].as_array().into_iter().flatten().enumerate() {
            for a in t.as_array().into_iter().flatten() {
                println!("  {:>2}  {}", i + 1, a.as_str().unwrap_or(""));
            }
        }
        println!("  {} {}\n", v["outcome"].as_str().unwrap_or(""), paint("2", &format!("({:.1} s, ${:.4})", v["seconds"].as_f64().unwrap_or(0.0), v["cost"].as_f64().unwrap_or(0.0))));
    }
    Ok(())
}
