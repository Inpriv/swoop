//! The agent loop: look, stream actions, act while they arrive, repeat.

use crate::actions::{self, Action, Button, Event, Parser, Shape};
use crate::apps::{self, Apps};
use crate::config::{self, Config};
use crate::desktop::{self, Desktop, Screen};
use crate::fit;
use crate::image::{self, Encoder, Frame, Rect, Scrolled, Thumb};
use crate::keys;
use crate::bench;
use crate::learn;
use crate::slash;
use crate::undo::{self, Past};
use crate::openrouter::{Client, Reply, StreamEvent};
use crate::prompt::{self, Coords, Prompt, Said, Turn};
use crate::takeover::{self, Takeover};
use crate::wm::{self, Wm};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use crossbeam_channel::{select, Receiver, Sender};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum Cmd {
    /// Starts a task, or steers the one that is running.
    Say(String),
    Stop,
    Approve(bool),
    /// A person moved the mouse.
    Human,
    /// The bar has the keyboard; keep still so nothing is typed into it.
    Hold(bool),
    /// Connect ahead of time; the bar just opened.
    Warm,
    /// Leave the earlier tasks behind.
    Forget,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CursorKind {
    Move,
    Click,
    Drag,
    Scroll,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Ui {
    Started { task: String, output: String },
    Thinking { smart: bool },
    /// What is happening now, in words a person would use.
    Action { text: String },
    /// Pointer activity in screen fractions.
    Cursor { x: f64, y: f64, kind: CursorKind },
    /// Something to show the user, already measured, in screen fractions.
    Mark { shape: Shape, area: Rect, label: String },
    Message { text: String },
    Confirm { text: String, command: bool },
    Ask { text: String },
    Paused,
    Resumed,
    /// Nothing more will be typed until the user has finished with the bar.
    Held,
    /// Our pointer should get out of the picture for a moment.
    Aside,
    /// The bar is about to be in the way of a click.
    Dodge,
    Turn { ttft_ms: u64, turn_ms: u64, look_ms: u64, model: String, provider: String },
    Done { text: String, seconds: f64, cost: f64, steps: u32, undo: bool },
    Stopped,
    Error { text: String },
}

/// Where our own windows are, so screenshots and change detection skip them.
#[derive(Default)]
pub struct Overlay {
    /// Covered up in screenshots.
    pub bar: Option<Rect>,
    /// Where our pointer is, passes through and pulses. Ignored when judging
    /// whether the app underneath changed.
    pub pointer: Vec<Rect>,
    /// Circles, boxes and labels we have drawn. Ignored in the same way.
    pub marks: Vec<Rect>,
    /// Where our pointer was, and until when. A slow desktop shows that later.
    past: Vec<(Instant, Rect)>,
}

impl Overlay {
    pub fn set_pointer(&mut self, now: Vec<Rect>) {
        let t = Instant::now();
        self.past.retain(|(at, _)| t - *at < Duration::from_secs(1));
        self.past.extend(self.pointer.drain(..).map(|r| (t, r)));
        self.pointer = now;
    }
}

pub struct Engine {
    pub commands: Sender<Cmd>,
    pub overlay: Arc<Mutex<Overlay>>,
}

/// Starts the engine on its own thread.
pub fn start(ui: impl Fn(Ui) + Send + 'static) -> Engine {
    let (tx, rx) = crossbeam_channel::unbounded();
    let overlay = Arc::new(Mutex::new(Overlay::default()));
    let takeover = Arc::new(Takeover::default());
    let t = tx.clone();
    takeover::watch(takeover.clone(), move || {
        let _ = t.send(Cmd::Human);
    });
    let ov = overlay.clone();
    std::thread::Builder::new()
        .name("swoop-engine".into())
        .spawn(move || {
            let mut w = Worker {
                ui: Box::new(ui),
                rx,
                overlay: ov,
                takeover,
                desk: None,
                wm: Wm::detect(),
                apps: Apps::load(),
                enc: Encoder::default(),
                cfg: Config::default(),
                client: None,
                earlier: vec![],
                last_task: None,
                question: None,
                held: vec![],
                noisy: false,
            };
            w.main();
        })
        .expect("starting the engine thread");
    Engine { commands: tx, overlay }
}

struct Worker {
    ui: Box<dyn Fn(Ui) + Send>,
    rx: Receiver<Cmd>,
    overlay: Arc<Mutex<Overlay>>,
    takeover: Arc<Takeover>,
    desk: Option<(String, Box<dyn Desktop>)>,
    wm: Wm,
    apps: Apps,
    enc: Encoder,
    cfg: Config,
    client: Option<(String, Client)>,
    earlier: Vec<String>,
    last_task: Option<Instant>,
    /// The task and question the user is about to answer.
    question: Option<(Task0, String)>,
    /// Keys and buttons currently down, released if anything goes wrong.
    held: Vec<Held>,
    /// The screen never settled last time (a video, say), so wait less.
    noisy: bool,
}

#[derive(PartialEq, Clone)]
enum Held {
    Key(u16),
    Button(Button),
}

/// What a task was, kept while its question waits for an answer.
struct Task0 {
    title: String,
    text: String,
    undoes: Option<Past>,
}

/// Why a turn stopped early.
enum Halt {
    Stop,
    Steer(String),
    Human,
    Declined,
    Finished(String),
    Ask(String),
    Look,
    Escalate(String),
    Error(anyhow::Error),
}

impl From<anyhow::Error> for Halt {
    fn from(e: anyhow::Error) -> Self {
        Halt::Error(e)
    }
}

type Step<T = ()> = std::result::Result<T, Halt>;

struct Obs {
    images: Vec<String>,
    w: u32,
    h: u32,
    thumb: Thumb,
    text: String,
}

/// State for one task.
struct Task {
    text: String,
    /// The user's own words, for the log.
    title: String,
    undoes: Option<Past>,
    id: String,
    start: Instant,
    custom: String,
    turns: Vec<Turn>,
    cost: Arc<Mutex<f64>>,
    /// A finished reply whose cost is still on its way.
    billing: Option<std::thread::JoinHandle<()>>,
    /// What the user agreed to in this turn.
    approved: Option<String>,
    /// The last action's expected effect, awaited before the next screenshot.
    expect: Option<(Need, Option<Thumb>)>,
    smart_left: u32,
    stuck: u32,
    zoom: Option<(f64, f64)>,
    /// The screen before a scroll, and where across it was.
    scroll: Option<(Frame, f64)>,
    /// Lines describing problems or output from this turn's actions.
    report: Vec<String>,
}

impl Worker {
    fn main(&mut self) {
        while let Ok(c) = self.rx.recv() {
            match c {
                Cmd::Say(t) if !t.trim().is_empty() => {
                    let mut next = Some(t);
                    while let Some(t) = next.take() {
                        // A bug must never leave the bar waiting on a dead engine.
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(t.trim().to_string())));
                        next = r.unwrap_or_else(|_| {
                            self.release_all();
                            self.desk = None;
                            self.takeover.set_active(false);
                            (self.ui)(Ui::Error { text: "Swoop hit an internal error and stopped this task. You can try again".into() });
                            None
                        });
                    }
                }
                Cmd::Warm => {
                    if let Ok(c) = self.reload() {
                        c.warm();
                        // Connecting now also surfaces permission problems early.
                        match self.desktop().map(|d| (d.screens(), d.screen())) {
                            Ok((all, one)) => {
                                // Choosing the screen for real would start GNOME's sharing.
                                let want = if self.cfg.screen.output.is_empty() { self.wm.focused_output().unwrap_or_default() } else { self.cfg.screen.output.clone() };
                                let s = all.into_iter().find(|s| s.name == want).unwrap_or(one);
                                learn::begin(&self.cfg, &c, learn::size(&self.cfg, s.w as f64, s.h as f64));
                            }
                            Err(e) => log::warn!("{e:#}"),
                        }
                    }
                }
                Cmd::Forget => {
                    self.earlier.clear();
                    self.question = None;
                }
                Cmd::Shutdown => return,
                _ => {}
            }
        }
    }

    fn reload(&mut self) -> Result<Client> {
        self.cfg = Config::load()?;
        let key = config::api_key().ok_or_else(|| anyhow!("Add your OpenRouter API key first: run `swoop key`"))?;
        let sig = format!("{key}{:?}{:?}{:?}", self.cfg.speed, self.cfg.privacy, self.cfg.api);
        if self.client.as_ref().is_none_or(|c| c.0 != sig) {
            self.client = Some((sig, Client::new(&self.cfg, &key)?));
        }
        Ok(self.client.as_ref().unwrap().1.clone())
    }

    fn desktop(&mut self) -> Result<&mut Box<dyn Desktop>> {
        let want = self.cfg.screen.backend.clone();
        if self.desk.as_ref().is_none_or(|d| d.0 != want) {
            self.desk = Some((want.clone(), desktop::connect(&want)?));
        }
        Ok(&mut self.desk.as_mut().unwrap().1)
    }

    /// Which picture a model gets tried out on: one shaped like this screen.
    fn test_size(&mut self) -> bench::Size {
        let s = self.desk().screen();
        learn::size(&self.cfg, s.w as f64, s.h as f64)
    }

    fn desk(&mut self) -> &mut Box<dyn Desktop> {
        &mut self.desk.as_mut().expect("connected at task start").1
    }

    /// Runs one task. Returns text the user entered that should start another.
    fn run(&mut self, text: String) -> Option<String> {
        let start = Instant::now();
        let client = match self.reload().and_then(|c| {
            if let Some(text) = self.desktop()?.will_ask() {
                (self.ui)(Ui::Message { text: text.into() });
            }
            self.pick_screen().map(|_| c)
        }) {
            Ok(c) => c,
            Err(e) => {
                self.desk = None;
                (self.ui)(Ui::Error { text: format!("{e:#}") });
                return None;
            }
        };
        if self.last_task.is_some_and(|t| t.elapsed() > Duration::from_secs(900)) {
            self.earlier.clear();
            self.question = None;
        }
        // A command is something new, not the answer to a question.
        let command = slash::expand(&text);
        if command.is_some() {
            self.question = None;
        }
        let (title, brief, undoes) = match self.question.take() {
            _ if undo::wants(&text) => match undo::last() {
                Some(p) => ("undo".to_string(), p.brief(), Some(p)),
                None => {
                    (self.ui)(Ui::Error { text: "There is nothing left to undo. Swoop can only undo what it did itself".into() });
                    return None;
                }
            },
            Some((t, q)) => {
                let said = |s: &str| format!("{s}\nYou asked: {q}\nThe user answered: {text}");
                (if t.undoes.is_some() { t.title.clone() } else { said(&t.title) }, said(&t.text), t.undoes)
            }
            None => (text.clone(), command.unwrap_or_else(|| text.clone()), None),
        };
        let first_try = undoes.as_ref().filter(|_| undo::wants(&text)).map(Past::question);
        let output = self.desk().screen().name;
        (self.ui)(Ui::Started { task: text.clone(), output });
        self.takeover.set_active(self.cfg.safety.yield_to_mouse);
        let mut task = Task {
            text: brief,
            title,
            undoes,
            id: format!("swoop-{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)),
            start,
            custom: std::fs::read_to_string(config::instructions_path()).unwrap_or_default(),
            turns: vec![],
            cost: Default::default(),
            billing: None,
            approved: None,
            expect: None,
            smart_left: 0,
            stuck: 0,
            zoom: None,
            scroll: None,
            report: vec![],
        };
        let result = match first_try {
            Some(q) => {
                (self.ui)(Ui::Action { text: format!("Undoing: {}", task.undoes.as_ref().unwrap().title()) });
                q.map_or(Ok(()), |q| self.permission(&q, false)).and_then(|_| self.steps(&client, &mut task))
            }
            None => self.steps(&client, &mut task),
        };
        self.release_all();
        if let Some((_, d)) = &mut self.desk {
            let _ = d.sync();
            d.rest();
        }
        self.takeover.set_active(false);
        self.last_task = Some(Instant::now());
        // The last reply is usually a few tokens from its end; wait for its price.
        if let Some(b) = task.billing.take() {
            let end = Instant::now() + Duration::from_millis(250);
            while !b.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let cost = *task.cost.lock().unwrap();
        let steps = task.turns.len() as u32;
        let seconds = task.start.elapsed().as_secs_f64();
        let did: Vec<String> = task.turns.iter().flat_map(|u| u.said.iter().map(|s| prompt::line(s, Coords::Norm))).collect();
        let undo = task.undoes.is_none() && undo::changed(&did);
        let undone = matches!(result, Err(Halt::Finished(_)));
        let mut outcome = String::new();
        let mut next = None;
        match result {
            Ok(()) => {}
            Err(Halt::Finished(t)) => {
                let t = if t.is_empty() { "Done".to_string() } else { t };
                outcome = t.clone();
                (self.ui)(Ui::Done { text: t, seconds, cost, steps, undo });
            }
            Err(Halt::Ask(q)) => {
                outcome = format!("asked: {q}");
                self.question = Some((Task0 { title: task.title.clone(), text: task.text.clone(), undoes: task.undoes.clone() }, q.clone()));
                (self.ui)(Ui::Ask { text: q });
            }
            Err(Halt::Declined) => {
                outcome = "the user declined a step".into();
                (self.ui)(Ui::Done { text: "Okay, I left that alone".into(), seconds, cost, steps, undo });
            }
            Err(Halt::Steer(t)) => next = Some(t),
            Err(Halt::Error(e)) => {
                outcome = format!("failed: {e:#}");
                // A broken connection to the desktop is rebuilt next time.
                self.desk = None;
                (self.ui)(Ui::Error { text: format!("{e:#}") });
            }
            Err(_) => {
                outcome = "stopped by the user".into();
                (self.ui)(Ui::Stopped);
            }
        }
        self.log(&task, &outcome, seconds, undone);
        let what = task.undoes.as_ref().map_or(task.title.clone(), |p| format!("undo “{}”", p.title()));
        self.earlier.push(format!("- {what} -> {outcome}"));
        let n = self.earlier.len();
        self.earlier.drain(..n.saturating_sub(5));
        next
    }

    fn pick_screen(&mut self) -> Result<()> {
        let want = if self.cfg.screen.output.is_empty() { self.wm.focused_output().unwrap_or_default() } else { self.cfg.screen.output.clone() };
        let r = self.desktop()?.select(&want);
        if r.is_err() {
            // The compositor may have restarted since the last task.
            self.desk = None;
            self.wm = Wm::detect();
            self.desktop()?.select(&want)?;
        }
        Ok(())
    }

    /// Makes sure we know how the models point before the first click depends on it.
    fn meet_models(&mut self, client: &Client, t: &mut Task) -> Step {
        let size = self.test_size();
        learn::begin(&self.cfg, client, size);
        let m = self.cfg.models.fast.clone();
        if learn::ready(&m, Duration::ZERO) {
            return Ok(());
        }
        let short = m.rsplit('/').next().unwrap_or(&m).to_string();
        let end = Instant::now() + Duration::from_secs(12);
        let mut told = false;
        while !learn::ready(&m, Duration::from_millis(100)) && Instant::now() < end {
            self.check_interrupts(t)?;
            if !told && t.start.elapsed() > Duration::from_millis(400) {
                told = true;
                (self.ui)(Ui::Message { text: format!("Getting to know {short}. This happens once for each model") });
            }
        }
        if let Some(k) = learn::known(&m, size).filter(|k| k.hits * 2 < k.of) {
            (self.ui)(Ui::Message { text: format!("{short} hit only {} of {} buttons in a quick test, so its clicks may miss. `swoop bench` compares models", k.hits, k.of) });
        }
        Ok(())
    }

    fn steps(&mut self, client: &Client, t: &mut Task) -> Step {
        // Screens seen while repeating the same actions. A blinking caret flips
        // between two of them; real progress keeps producing new ones.
        let mut seen: Vec<Thumb> = vec![];
        // The last two turns, as text, to spot repetition.
        let mut acted: [Vec<String>; 2] = Default::default();
        self.meet_models(client, t)?;
        for _ in 0..self.cfg.safety.max_steps {
            if *t.cost.lock().unwrap() >= self.cfg.safety.max_cost_usd {
                return Err(anyhow!("Stopped at the ${:.2} limit for one task. Raise max_cost_usd in the config to allow more", self.cfg.safety.max_cost_usd).into());
            }
            self.check_interrupts(t)?;
            let look = Instant::now();
            let obs = self.observe(t, &seen)?;
            let look_ms = look.elapsed().as_millis() as u64;

            // The same actions with no visible effect: get help, then give up.
            let repeating = acted[1].is_empty() || acted[0] == acted[1];
            if !seen.iter().any(|s| obs.thumb.diff(s, &self.ignore()) == 0.0) {
                t.stuck = 0;
            } else if repeating {
                t.stuck += 1;
                if t.stuck == 1 {
                    t.smart_left = 2;
                } else if t.stuck >= 4 {
                    return Err(anyhow!("I'm stuck: the screen isn't responding to what I try. Take over, or tell me another way").into());
                }
            }
            if !repeating {
                seen.clear();
            }
            seen.push(obs.thumb.clone());

            let smart = t.smart_left > 0;
            t.smart_left = t.smart_left.saturating_sub(1);
            let turn_start = Instant::now();
            let mut turn = Turn::default();
            let r = self.turn(client, t, &obs, smart, look_ms, turn_start, &mut turn);

            let lines: Vec<String> = turn.said.iter().map(|s| prompt::line(s, Coords::Norm)).collect();
            turn.result = self.result_text(&r, t, !lines.is_empty());
            t.turns.push(turn);
            t.approved = None;
            acted.rotate_left(1);
            acted[1] = lines;
            match r {
                Ok(()) | Err(Halt::Look) => {}
                Err(Halt::Escalate(_)) => {
                    t.smart_left = 2;
                    seen.clear();
                }
                Err(Halt::Steer(s)) => {
                    // Keep the context; the new words join the task.
                    t.turns.last_mut().unwrap().result = format!("The user interrupted and said: {}", slash::expand(&s).unwrap_or(s));
                    (self.ui)(Ui::Action { text: "Changing course".into() });
                    seen.clear();
                }
                Err(Halt::Human) => {
                    t.turns.last_mut().unwrap().result = "The user took the mouse for a moment and has let go. Look again before acting; things may have moved.".into();
                    self.wait_for_human(t)?;
                    seen.clear();
                }
                Err(h) => return Err(h),
            }
        }
        Err(anyhow!("Stopped after {} steps without finishing. Tell me to continue, or raise max_steps", self.cfg.safety.max_steps).into())
    }

    fn result_text(&self, r: &Step, t: &mut Task, had_actions: bool) -> String {
        let mut s = String::new();
        if !had_actions && matches!(r, Ok(())) {
            s.push_str("No action lines found. Answer with action lines only.\n");
        }
        if let Err(Halt::Escalate(why)) = r {
            s.push_str(&format!("A stronger model continues. Reason given: {why}\n"));
        }
        for l in t.report.drain(..) {
            s.push_str(&l);
            s.push('\n');
        }
        s
    }

    // ---- Seeing ----

    fn ignore(&self) -> Vec<Rect> {
        let pace = self.desk.as_ref().map_or(Duration::ZERO, |d| d.1.pace());
        // A big screen takes a while to draw. Until then our arrow is still where it was.
        let late = (pace * 3 + Duration::from_millis(60)).max(Duration::from_millis(240));
        let o = self.overlay.lock().unwrap();
        let past = o.past.iter().filter(|(at, _)| at.elapsed() < late).map(|(_, r)| r);
        o.bar.iter().chain(&o.pointer).chain(&o.marks).chain(past).copied().collect()
    }

    /// Waits for the screen to stop changing, then prepares it for the model.
    fn observe(&mut self, t: &mut Task, seen: &[Thumb]) -> Step<Obs> {
        let (frame, thumb) = match t.expect.take() {
            Some((Need::Window, Some(b))) => self.watch(&b, Need::Window)?,
            // A slow page can take a moment to show any reaction at all.
            Some((_, Some(b))) => self.watch(&b, Need::Effect)?,
            _ => {
                let f = self.desk().capture()?;
                let th = Thumb::new(&f);
                if t.turns.is_empty() { (f, th) } else { self.watch(&th, Need::Still)? }
            }
        };
        let (frame, thumb) = if t.scroll.is_some() { self.stand_still(frame, thumb)? } else { (frame, thumb) };
        let hide: Vec<Rect> = self.overlay.lock().unwrap().bar.into_iter().collect();
        let (edge, q) = (self.cfg.speed.image_long_edge, self.cfg.speed.jpeg_quality);
        let e = self.enc.encode(&frame, None, edge, q, &hide)?;
        let url = |j: &[u8]| {
            let mut s = String::with_capacity(24 + j.len() * 4 / 3 + 4);
            s.push_str("data:image/jpeg;base64,");
            base64::engine::general_purpose::STANDARD.encode_string(j, &mut s);
            s
        };
        let mut images = vec![url(&e.jpeg)];
        let mut text = String::new();
        if seen.iter().any(|b| thumb.diff(b, &self.ignore()) == 0.0) {
            // A tick box sits right under our pointer, so claim only what we know.
            let clicked = t.turns.last().is_some_and(|u| u.said.iter().any(|s| matches!(s, Said::Act(Action::Click { .. }))));
            text.push_str(if clicked {
                "Nothing changed since your last actions, except perhaps right where you clicked.\n"
            } else {
                "The screen did not change since your last actions.\n"
            });
        } else if seen.last().is_some_and(|b| thumb.diff(b, &self.ignore()) < 0.02) {
            text.push_str("Only a small part of the screen changed.\n");
        }
        if let Some((before, x)) = t.scroll.take() {
            match image::scrolled(&before, &frame, x) {
                Some(Scrolled::By(0.0)) => text.push_str("The scroll moved nothing. That is the end of it, or the pointer was not over the part that scrolls.\n"),
                Some(Scrolled::By(d)) => text.push_str(&format!("The scroll moved you {:.0}% of a screen {}.\n", d.abs() * 100.0, if d > 0.0 { "further down" } else { "back up" })),
                Some(Scrolled::Past) => text.push_str("The scroll went by more than a whole screen, so you skipped a part. Use fewer notches to see all of it.\n"),
                None => {}
            }
        }
        if let Some((x, y)) = t.zoom.take() {
            let r = Rect { x: (x - 0.125).clamp(0.0, 0.75), y: (y - 0.125).clamp(0.0, 0.75), w: 0.25, h: 0.25 };
            let z = self.enc.encode(&frame, Some(r), edge, q, &hide)?;
            images.push(url(&z.jpeg));
            text.push_str(&format!(
                "The second image is a close-up of the area {}-{}% across and {}-{}% down. Coordinates still refer to the first image.\n",
                (r.x * 100.0).round(), ((r.x + r.w) * 100.0).round(), (r.y * 100.0).round(), ((r.y + r.h) * 100.0).round()
            ));
        }
        let wins = self.wm.windows();
        if !wins.is_empty() {
            text.push_str("Open windows: ");
            let list: Vec<String> = wins
                .iter()
                .take(14)
                .map(|w| {
                    let title: String = w.title.chars().take(60).collect();
                    let app = w.app.rsplit('.').next().unwrap_or("");
                    let mark = if w.focused { " (active)" } else if !w.visible { " (hidden)" } else { "" };
                    format!("{app}: {title}{mark}")
                })
                .collect();
            text.push_str(&list.join("; "));
            text.push('\n');
        }
        text.push_str(&format!("{:.1} s so far.", t.start.elapsed().as_secs_f64()));
        Ok(Obs { images, w: e.w, h: e.h, thumb, text })
    }

    /// Watches the screen until it has responded to an action and calmed down,
    /// but no longer than needed. Returns the last frame, ready to send.
    fn watch(&mut self, before: &Thumb, need: Need) -> Step<(Frame, Thumb)> {
        // (give up if nothing happens, hard limit, how much must change, calm period)
        let full = self.cfg.speed.settle_max_ms;
        let (wait, max, least, calm) = match need {
            // Between two actions of one batch.
            Need::React => (80, 450, 0.0, 30),
            // After a batch: worth waiting longer before asking the model again.
            Need::Effect => (380, full, 0.0, 40),
            Need::Still => (40, full, 0.0, 40),
            // A window has to appear. A ticking clock does not count.
            Need::Window => (5000, 7000, 0.02, 70),
        };
        // With a video playing, the screen never calms down. Stop expecting it to.
        let max = if self.noisy && max == full { 220 } else { max };
        let ms = Duration::from_millis;
        // On a machine that draws slowly, a short lull may only be the next frame
        // still being made.
        let pace = self.desk().pace().as_millis() as u64;
        let (wait, calm) = (wait.max(pace * 3), calm.max(pace * 2));
        let start = Instant::now();
        let mut last = before.clone();
        let mut responded = false;
        let mut moved = Instant::now();
        loop {
            self.interrupts()?;
            std::thread::sleep(ms(6));
            let f = self.desk().capture()?;
            let th = Thumb::new(&f);
            let ignore = self.ignore();
            if th.diff(&last, &ignore) > 0.001 {
                moved = Instant::now();
            }
            responded |= th.diff(before, &ignore) > least;
            last = th;
            let el = start.elapsed();
            let calm = moved.elapsed() >= ms(calm);
            let done = if responded { calm } else { el >= ms(wait) };
            if done || el >= ms(max) {
                if max == full || self.noisy {
                    self.noisy = !calm;
                }
                return Ok((f, last));
            }
        }
    }

    /// Waits until a scroll has run out. Pages glide, and between two of their steps
    /// they look finished.
    fn stand_still(&mut self, mut f: Frame, mut last: Thumb) -> Step<(Frame, Thumb)> {
        let calm = Duration::from_millis(110).max(self.desk().pace() * 4);
        let start = Instant::now();
        let mut moved = Instant::now();
        while moved.elapsed() < calm && start.elapsed() < Duration::from_millis(1200) {
            self.interrupts()?;
            std::thread::sleep(Duration::from_millis(12));
            f = self.desk().capture()?;
            let th = Thumb::new(&f);
            if th.diff(&last, &self.ignore()) > 0.001 {
                moved = Instant::now();
            }
            last = th;
        }
        Ok((f, last))
    }

    /// Takes our arrow off the screen and captures once it is really gone, which a
    /// compositor may take a few frames to show.
    fn without_arrow(&mut self, arrow: &[Rect]) -> Result<Frame> {
        let with = self.desk().capture()?;
        (self.ui)(Ui::Aside);
        let start = Instant::now();
        let mut last = self.desk().capture()?;
        loop {
            std::thread::sleep(Duration::from_millis(20));
            let f = self.desk().capture()?;
            let gone = f.same(&last, arrow) && !f.same(&with, arrow);
            if gone || start.elapsed() > Duration::from_millis(260) {
                return Ok(f);
            }
            last = f;
        }
    }

    // ---- One model reply ----

    #[allow(clippy::too_many_arguments)]
    fn turn(&mut self, client: &Client, t: &mut Task, obs: &Obs, smart: bool, look_ms: u64, start: Instant, turn: &mut Turn) -> Step {
        let m = self.cfg.models.clone();
        let size = self.test_size();
        let known = [&m.fast, &m.smart].map(|n| (n.clone(), learn::coords(&self.cfg, n, size, (obs.w, obs.h))));
        let coords = move |model: &str| known.iter().find(|k| k.0 == model).map_or(Coords::Norm, |k| k.1);
        let earlier = self.earlier.join("\n");
        let p = Prompt { task: &t.text, earlier: &earlier, custom: &t.custom, turns: &t.turns, observation: &obs.text, images: &obs.images };
        let make = |model: &str, effort: &str| prompt::build(&p, model, effort, coords(model), &t.id);
        let (first, second) = if smart {
            ((&m.smart, &m.smart_effort), (&m.fast, &m.fast_effort))
        } else {
            ((&m.fast, &m.fast_effort), (&m.smart, &m.smart_effort))
        };
        let names = [first.0.clone(), second.0.clone()];
        let backup = (first.0 != second.0 && !second.0.is_empty()).then(|| make(second.0, second.1));
        // A model that is thinking on purpose should not be raced.
        let hedge = (!smart && self.cfg.speed.hedge_after_ms > 0).then(|| Duration::from_millis(self.cfg.speed.hedge_after_ms));
        (self.ui)(Ui::Thinking { smart });
        let reply = client.stream(make(first.0, first.1), backup, hedge);

        let mut parser = Parser::default();
        let mut c = coords(first.0);
        let mut model = 0usize;
        let mut ttft = Duration::ZERO;
        let mut provider = String::new();
        let mut exec = Exec { typing: None, since: None, scroll: None };
        let r = self.consume(&reply, &mut c, &coords, &names, &mut model, &mut ttft, &mut provider, &mut parser, t, turn, &mut exec);
        if let Some(b) = exec.typing.take() {
            // Interrupted mid-word: remember what did get typed.
            turn.said.push(Said::Typed(b));
        }
        t.expect = exec.since.take();
        t.scroll = exec.scroll.take();
        if matches!(r, Err(Halt::Look | Halt::Finished(_) | Halt::Ask(_) | Halt::Escalate(_))) {
            t.billing = Some(reply.finish_quietly(t.cost.clone()));
        }
        if ttft > Duration::ZERO {
            (self.ui)(Ui::Turn {
                ttft_ms: ttft.as_millis() as u64,
                turn_ms: start.elapsed().as_millis() as u64,
                look_ms,
                model: names[model].clone(),
                provider,
            });
        }
        r
    }

    #[allow(clippy::too_many_arguments)]
    fn consume(&mut self, reply: &Reply, c: &mut Coords, coords: &dyn Fn(&str) -> Coords, names: &[String; 2], model: &mut usize, ttft: &mut Duration, provider: &mut String, parser: &mut Parser, t: &mut Task, turn: &mut Turn, exec: &mut Exec) -> Step {
        let mut ahead = None;
        loop {
            let event = match ahead.take() {
                Some(e) => e,
                None => self.next_event(reply)?,
            };
            match event {
                StreamEvent::Started { which, ttft: tt, provider: pr } => {
                    (*model, *ttft, *provider) = (which, tt, pr);
                    *c = coords(&names[which]);
                }
                StreamEvent::Thinking => {}
                StreamEvent::Text(mut s) => {
                    // Whatever came in while we were busy, in one piece.
                    while let Ok(next) = reply.rx.try_recv() {
                        match next {
                            StreamEvent::Text(more) => s.push_str(&more),
                            other => {
                                ahead = Some(other);
                                break;
                            }
                        }
                    }
                    for e in parser.feed(&s) {
                        self.execute(e, *c, t, turn, exec)?;
                    }
                }
                StreamEvent::End(u) => {
                    *t.cost.lock().unwrap() += u.cost;
                    return parser.finish().into_iter().try_for_each(|e| self.execute(e, *c, t, turn, exec));
                }
                StreamEvent::Error(e) => {
                    // Cut off midway: what ran, ran. Look again and carry on.
                    if exec.typing.is_some() {
                        self.execute(Event::TypeEnd, *c, t, turn, exec)?;
                    }
                    if turn.said.is_empty() {
                        return Err(anyhow!("{e}").into());
                    }
                    t.report.push("Your last answer was cut off. Continue from what the screen shows.".into());
                    return Ok(());
                }
            }
        }
    }

    fn next_event(&mut self, reply: &Reply) -> Step<StreamEvent> {
        let rx = self.rx.clone();
        loop {
            select! {
                recv(reply.rx) -> e => return Ok(e.unwrap_or_else(|_| StreamEvent::Error("The connection closed".into()))),
                recv(rx) -> c => self.interrupt(c.unwrap_or(Cmd::Shutdown))?,
            }
        }
    }

    fn interrupt(&mut self, c: Cmd) -> Step {
        match c {
            Cmd::Stop | Cmd::Shutdown => Err(Halt::Stop),
            Cmd::Say(s) if !s.trim().is_empty() => Err(Halt::Steer(s.trim().to_string())),
            Cmd::Human => Err(Halt::Human),
            Cmd::Hold(true) => {
                self.release_all();
                let _ = self.desk().sync();
                (self.ui)(Ui::Held);
                let rx = self.rx.clone();
                loop {
                    match rx.recv().unwrap_or(Cmd::Shutdown) {
                        Cmd::Hold(false) => break,
                        // Moving the mouse to the bar is not a takeover.
                        Cmd::Human | Cmd::Hold(true) => {}
                        c => {
                            let r = self.interrupt(c);
                            if r.is_err() {
                                self.focus_returns();
                                self.takeover.clear();
                                return r;
                            }
                        }
                    }
                }
                self.focus_returns();
                self.takeover.clear();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The bar just let go of the keyboard; give the app underneath a moment.
    fn focus_returns(&self) {
        std::thread::sleep(Duration::from_millis(120));
    }

    fn interrupts(&mut self) -> Step {
        while let Ok(c) = self.rx.try_recv() {
            self.interrupt(c)?;
        }
        Ok(())
    }

    /// Between turns, a nudge of the mouse is handled here rather than lost.
    fn check_interrupts(&mut self, t: &mut Task) -> Step {
        match self.interrupts() {
            Err(Halt::Human) => self.wait_for_human(t),
            Err(Halt::Steer(s)) => {
                t.turns.push(Turn { said: vec![], result: format!("The user added: {}", slash::expand(&s).unwrap_or(s)) });
                Ok(())
            }
            r => r,
        }
    }

    fn wait_for_human(&mut self, t: &mut Task) -> Step {
        self.release_all();
        (self.ui)(Ui::Paused);
        let rx = self.rx.clone();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Cmd::Human) => {}
                Ok(Cmd::Say(s)) if !s.trim().is_empty() => {
                    t.turns.push(Turn { said: vec![], result: format!("The user added: {}", slash::expand(&s).unwrap_or_else(|| s.trim().into())) });
                    break;
                }
                Ok(c) => self.interrupt(c)?,
                Err(_) => {}
            }
            if self.takeover.since_human().is_none_or(|ms| ms > 1300) {
                break;
            }
        }
        self.takeover.clear();
        (self.ui)(Ui::Resumed);
        Ok(())
    }

    /// Blocks until the user answers a permission question.
    fn permission(&mut self, text: &str, command: bool) -> Step {
        self.release_all();
        // Reaching for the mouse to press a button is not a takeover.
        self.takeover.set_active(false);
        (self.ui)(Ui::Confirm { text: text.to_string(), command });
        let rx = self.rx.clone();
        let r = loop {
            match rx.recv().unwrap_or(Cmd::Shutdown) {
                Cmd::Approve(true) => break Ok(()),
                Cmd::Approve(false) => break Err(Halt::Declined),
                Cmd::Human => {}
                c => {
                    if let Err(h) = self.interrupt(c) {
                        break Err(h);
                    }
                }
            }
        };
        self.takeover.set_active(self.cfg.safety.yield_to_mouse);
        if r.is_ok() {
            (self.ui)(Ui::Resumed);
            self.focus_returns();
        }
        r
    }

    // ---- Doing ----

    fn execute(&mut self, e: Event, c: Coords, t: &mut Task, turn: &mut Turn, x: &mut Exec) -> Step {
        self.interrupts()?;
        // Only matters if a model ever answers this fast.
        if let Some(left) = Duration::from_millis(120).checked_sub(t.start.elapsed()) {
            std::thread::sleep(left);
        }
        match e {
            Event::Prose(p) => {
                log::debug!("prose: {p}");
                Ok(())
            }
            Event::TypeBegin => {
                self.pause_for(x, false)?;
                x.typing = Some(String::new());
                (self.ui)(Ui::Action { text: "Typing".into() });
                Ok(())
            }
            Event::TypeText(s) => {
                let r = self.type_text(t, &s);
                if let Some(b) = &mut x.typing {
                    b.push_str(&s);
                }
                r
            }
            Event::TypeEnd => {
                self.desk().sync()?;
                let s = x.typing.take().unwrap_or_default();
                // Text that pressed Enter may have set something in motion.
                x.since = s.contains('\n').then(|| (Need::React, None));
                turn.said.push(Said::Typed(s));
                Ok(())
            }
            Event::Action(a) => {
                let a = to_fractions(a, c)?;
                if !matches!(a, Action::Scroll { .. } | Action::Wait(_) | Action::Look) {
                    x.scroll = None; // Something else changed the screen as well.
                }
                turn.said.push(Said::Act(a.clone()));
                self.act(a, t, x)
            }
        }
    }

    /// Lets the previous action take effect before the next one depends on it.
    fn pause_for(&mut self, x: &mut Exec, next_is_key: bool) -> Step {
        let Some((need, before)) = x.since.take() else { return Ok(()) };
        // Keys go to the same window in order, so a click-then-key or key-then-key
        // pair needs no pause beyond a moment for focus to land.
        let wait = match (&need, next_is_key) {
            (Need::Window, _) => {
                let b = match before {
                    Some(b) => b,
                    None => Thumb::new(&self.desk().capture()?),
                };
                return self.watch(&b, Need::Window).map(|_| ());
            }
            (_, true) => 25,
            _ => 80,
        };
        match before {
            Some(b) if !next_is_key => {
                let (f, th) = self.watch(&b, Need::React)?;
                // What comes next was aimed at the page as it is after the scroll.
                if x.scroll.is_some() {
                    self.stand_still(f, th)?;
                }
                Ok(())
            }
            _ => {
                std::thread::sleep(Duration::from_millis(wait));
                Ok(())
            }
        }
    }

    fn act(&mut self, a: Action, t: &mut Task, x: &mut Exec) -> Step {
        let is_key = matches!(a, Action::Key(_));
        self.pause_for(x, is_key)?;
        if let Some((q, words)) = risky(&a) {
            self.guard(t, q, &words)?;
        } else if matches!(&a, Action::Key(k) if k.iter().any(|c| keys::parse_combo(c).is_some_and(|c| c == [keys::ENTER]))) {
            self.guard_enter(t)?;
        }
        let snap = |w: &mut Self| -> Result<Option<Thumb>> { Ok(Some(Thumb::new(&w.desk().capture()?))) };
        match a {
            Action::Click { x: px, y: py, button, count, label } => {
                let what = match (&button, count) {
                    (Button::Right, _) => "Right-clicking",
                    (_, 1) => "Clicking",
                    _ => "Double-clicking",
                };
                (self.ui)(Ui::Action { text: if label.is_empty() { what.into() } else { format!("{what} {label}") } });
                self.clear_way(px, py)?;
                let f = self.desk().capture()?;
                let (px, py) = self.onto_button(&f, px, py, &label);
                let before = Some(Thumb::new(&f));
                self.move_pointer(px, py, CursorKind::Click)?;
                // Some toolkits only accept a click after they have seen the hover.
                std::thread::sleep(Duration::from_millis(8));
                for i in 0..count {
                    if i > 0 {
                        std::thread::sleep(Duration::from_millis(45));
                    }
                    self.press(Held::Button(button.clone()))?;
                    std::thread::sleep(Duration::from_millis(12));
                    self.release(Held::Button(button.clone()))?;
                }
                x.since = Some((Need::React, before));
            }
            Action::Move { x: px, y: py } => {
                (self.ui)(Ui::Action { text: "Pointing".into() });
                self.clear_way(px, py)?;
                let before = snap(self)?;
                self.move_pointer(px, py, CursorKind::Move)?;
                x.since = Some((Need::React, before));
            }
            Action::Drag { x1, y1, x2, y2 } => {
                (self.ui)(Ui::Action { text: "Dragging".into() });
                self.clear_way(x1, y1)?;
                self.clear_way(x2, y2)?;
                self.move_pointer(x1, y1, CursorKind::Drag)?;
                std::thread::sleep(Duration::from_millis(20));
                self.press(Held::Button(Button::Left))?;
                // Drags need intermediate motion or most apps ignore them.
                for i in 1..=12 {
                    std::thread::sleep(Duration::from_millis(10));
                    self.interrupts()?;
                    let f = i as f64 / 12.0;
                    let (px, py) = (x1 + (x2 - x1) * f, y1 + (y2 - y1) * f);
                    self.move_pointer(px, py, CursorKind::Drag)?;
                }
                std::thread::sleep(Duration::from_millis(30));
                self.release(Held::Button(Button::Left))?;
                x.since = Some((Need::React, None));
            }
            Action::Scroll { x: px, y: py, dy, dx } => {
                (self.ui)(Ui::Action { text: "Scrolling".into() });
                self.clear_way(px, py)?;
                let before = snap(self)?;
                if x.scroll.is_none() {
                    x.scroll = Some((self.desk().capture()?, px));
                }
                self.move_pointer(px, py, CursorKind::Scroll)?;
                self.takeover.mark_own();
                self.desk().wheel(dy, dx)?;
                x.since = Some((Need::React, before));
            }
            Action::Key(combos) => {
                (self.ui)(Ui::Action { text: format!("Pressing {}", pretty_keys(&combos)) });
                let before = snap(self)?;
                for (i, combo) in combos.iter().enumerate() {
                    if i > 0 {
                        std::thread::sleep(Duration::from_millis(12));
                        self.interrupts()?;
                    }
                    let Some(codes) = keys::parse_combo(combo) else { continue };
                    for k in &codes {
                        self.press(Held::Key(*k))?;
                    }
                    std::thread::sleep(Duration::from_millis(6));
                    for k in codes.iter().rev() {
                        self.release(Held::Key(*k))?;
                    }
                }
                x.since = Some((Need::React, before));
            }
            Action::Open(name) => {
                (self.ui)(Ui::Action { text: format!("Opening {name}") });
                let before = snap(self)?;
                match self.apps.open(&name) {
                    Ok(_) => x.since = Some((Need::Window, before)),
                    Err(e) => {
                        // Maybe it was installed a moment ago.
                        self.apps = Apps::load();
                        match self.apps.open(&name) {
                            Ok(_) => x.since = Some((Need::Window, before)),
                            Err(_) => {
                                t.report.push(format!("open failed: {e:#}"));
                                return Err(Halt::Look);
                            }
                        }
                    }
                }
            }
            Action::Url(u) => {
                (self.ui)(Ui::Action { text: format!("Opening {}", u.trim_start_matches("https://").chars().take(40).collect::<String>()) });
                let before = snap(self)?;
                match apps::open_url(&u) {
                    Ok(_) => x.since = Some((Need::Window, before)),
                    Err(e) => {
                        t.report.push(format!("url failed: {e:#}"));
                        return Err(Halt::Look);
                    }
                }
            }
            Action::Focus(name) => {
                (self.ui)(Ui::Action { text: format!("Switching to {name}") });
                let before = snap(self)?;
                let wins = self.wm.windows();
                match wm::find(&wins, &name).map(|w| self.wm.focus(w)) {
                    Some(Ok(())) => x.since = Some((Need::React, before)),
                    Some(Err(e)) => {
                        t.report.push(format!("focus failed: {e:#}"));
                        return Err(Halt::Look);
                    }
                    None => {
                        t.report.push(format!("No open window matches \"{name}\"."));
                        return Err(Halt::Look);
                    }
                }
            }
            Action::Wait(ms) => {
                (self.ui)(Ui::Action { text: "Waiting".into() });
                let end = Instant::now() + Duration::from_millis(ms);
                while Instant::now() < end {
                    self.interrupts()?;
                    std::thread::sleep(Duration::from_millis(20).min(end.saturating_duration_since(Instant::now())));
                }
                x.since = None;
            }
            Action::Zoom { x: px, y: py } => {
                (self.ui)(Ui::Action { text: "Looking closer".into() });
                t.zoom = Some((px, py));
                return Err(Halt::Look);
            }
            Action::Mark { shape, x: px, y: py, to, label } => {
                // Our own arrow may be sitting on the thing we are about to measure.
                let arrow = self.overlay.lock().unwrap().pointer.clone();
                let f = if arrow.iter().any(|r| r.contains(px, py, 0.12)) { self.without_arrow(&arrow)? } else { self.desk().capture()? };
                let skip = self.overlay.lock().unwrap().marks.clone();
                let area = match to {
                    Some((x2, y2)) => fit::enclose(&f, Rect { x: px, y: py, w: x2 - px, h: y2 - py }, &skip),
                    None => {
                        let want = match shape {
                            Shape::Box | Shape::Square => fit::Want::Block,
                            Shape::Underline => fit::Want::Text,
                            Shape::Circle | Shape::Arrow => fit::Want::Item,
                        };
                        fit::around(&f, px, py, want, &skip).unwrap_or_else(|| {
                            // Nothing distinct there: mark the spot itself.
                            let (h, wide) = (0.036, if shape == Shape::Box { 2.2 } else { 1.0 });
                            let w = h * wide * f.h as f64 / f.w as f64;
                            Rect { x: px - w / 2.0, y: py - h / 2.0, w, h }
                        })
                    }
                };
                (self.ui)(Ui::Mark { shape, area, label });
            }
            Action::Say(text) => (self.ui)(Ui::Message { text }),
            Action::Note(_) => {}
            Action::Ask(q) => return Err(Halt::Ask(q)),
            Action::Confirm(q) => {
                self.permission(&q, false)?;
                t.approved = Some(q);
            }
            Action::Run(cmd) => {
                let out = self.shell(&cmd)?;
                t.report.push(out);
                return Err(Halt::Look);
            }
            Action::Think(why) => return Err(Halt::Escalate(why)),
            Action::Look => return Err(Halt::Look),
            Action::Uncover => {
                (self.ui)(Ui::Dodge);
                std::thread::sleep(Duration::from_millis(60));
                return Err(Halt::Look);
            }
            Action::Done(s) => {
                // Let the last action land before calling it finished.
                self.pause_for(x, false)?;
                return Err(Halt::Finished(s));
            }
        }
        Ok(())
    }

    /// Asks before a step with consequences, unless the user just agreed to it.
    fn guard(&mut self, t: &mut Task, question: String, words: &[String]) -> Step {
        if !self.cfg.safety.confirm_risky {
            return Ok(());
        }
        // Agreeing to "Save the draft" does not cover a click on Send.
        let covered = t.approved.as_ref().is_some_and(|ok| {
            let ok = ok.to_lowercase();
            words.iter().any(|w| ok.contains(w.as_str()))
        });
        if !covered {
            self.permission(&question, false)?;
            t.approved = Some(question);
        }
        Ok(())
    }

    /// In a chat app, Enter sends.
    fn guard_enter(&mut self, t: &mut Task) -> Step {
        if !self.cfg.safety.confirm_risky {
            return Ok(());
        }
        let Some(app) = self.wm.windows().iter().find(|w| w.focused).and_then(chat_app) else { return Ok(()) };
        let words: Vec<String> = ["send", "post", "reply", "message", "answer"].iter().map(|s| s.to_string()).collect();
        self.guard(t, format!("Press Enter in {app}, which may send a message"), &words)
    }

    fn type_text(&mut self, t: &mut Task, s: &str) -> Step {
        self.desk().prepare_text(s)?;
        let gap = Duration::from_micros(self.cfg.speed.type_delay_us);
        let mut rest = s;
        while let Some(ch) = rest.chars().next() {
            self.interrupts()?;
            let n = self.desk().type_run(rest)?;
            if n > 0 {
                rest = rest.char_indices().nth(n).map_or("", |(at, _)| &rest[at..]);
                continue;
            }
            rest = &rest[ch.len_utf8()..];
            if ch == '\n' {
                self.desk().sync()?;
                self.guard_enter(t)?;
            }
            self.desk().type_char(ch)?;
            std::thread::sleep(gap);
        }
        Ok(())
    }

    /// Models sometimes click a few pixels beside a button. When there is nothing
    /// else at that spot, the click goes to the button.
    fn onto_button(&self, f: &Frame, x: f64, y: f64, label: &str) -> (f64, f64) {
        const MEANT: [&str; 9] = ["empty", "blank", "background", "outside", "desktop", "canvas", "document", "editor", "area"];
        let l = label.to_lowercase();
        if l.is_empty() || MEANT.iter().any(|m| l.contains(m)) {
            return (x, y);
        }
        match fit::missed(f, x, y, &self.ignore()) {
            Some(to) => {
                log::info!("click at {x:.3} {y:.3} was beside \"{label}\", moved to {:.3} {:.3}", to.0, to.1);
                to
            }
            None => (x, y),
        }
    }

    /// Moves the bar if it covers the target, so clicks reach the app.
    fn clear_way(&mut self, x: f64, y: f64) -> Step {
        let covered = |w: &Self| w.overlay.lock().unwrap().bar.is_some_and(|r| r.contains(x, y, 0.004));
        if covered(self) {
            (self.ui)(Ui::Dodge);
            let end = Instant::now() + Duration::from_millis(400);
            while covered(self) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            // One more frame for the compositor to apply the move.
            std::thread::sleep(Duration::from_millis(35));
        }
        Ok(())
    }

    fn move_pointer(&mut self, x: f64, y: f64, kind: CursorKind) -> Step {
        if !(-0.02..=1.02).contains(&x) || !(-0.02..=1.02).contains(&y) {
            return Err(anyhow!("The model pointed outside the screen. If this repeats, run `swoop bench` to check its coordinates").into());
        }
        let (x, y) = (x.clamp(0.0, 0.9995), y.clamp(0.0, 0.9995));
        self.takeover.mark_own();
        self.desk().pointer(x, y)?;
        self.takeover.mark_own();
        (self.ui)(Ui::Cursor { x, y, kind });
        Ok(())
    }

    fn press(&mut self, h: Held) -> Result<()> {
        self.held.push(h.clone());
        match h {
            Held::Key(k) => self.desk().key(k, true),
            Held::Button(b) => self.desk().button(&b, true),
        }
    }

    fn release(&mut self, h: Held) -> Result<()> {
        self.held.retain(|x| *x != h);
        match h {
            Held::Key(k) => self.desk().key(k, false),
            Held::Button(b) => self.desk().button(&b, false),
        }
    }

    /// Never leave ctrl or a mouse button stuck down.
    fn release_all(&mut self) {
        for h in std::mem::take(&mut self.held).into_iter().rev() {
            if self.desk.is_some() {
                let _ = self.release(h);
            }
        }
    }

    fn shell(&mut self, cmd: &str) -> Step<String> {
        if self.cfg.safety.shell == "off" {
            return Ok("run is switched off in the user's settings. Use the apps on screen instead.".into());
        }
        // Allow-listed programs run directly, with no shell to interpret anything.
        let plain = !cmd.chars().any(|c| "|&;<>()$`\\\"'*?[]#~=%{}\n".contains(c));
        let argv: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        let allowed = plain && argv.first().is_some_and(|p| self.cfg.safety.shell_allow.contains(p));
        if !allowed {
            self.permission(cmd, true)?;
        }
        (self.ui)(Ui::Action { text: format!("Running {}", cmd.chars().take(48).collect::<String>()) });
        let argv = if allowed { argv } else { vec!["sh".into(), "-c".into(), cmd.into()] };
        self.run_command(&argv)
    }

    fn run_command(&mut self, argv: &[String]) -> Step<String> {
        use std::io::Read;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let child = Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(home)
            .env_remove("OPENROUTER_API_KEY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return Ok(format!("run failed: {e}")),
        };
        let grab = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut v = vec![];
                if let Some(mut r) = r {
                    let _ = r.by_ref().take(64 * 1024).read_to_end(&mut v);
                    let _ = std::io::copy(&mut r, &mut std::io::sink());
                }
                v
            })
        };
        let out = grab(child.stdout.take().map(|s| Box::new(s) as _));
        let err = grab(child.stderr.take().map(|s| Box::new(s) as _));
        let end = Instant::now() + Duration::from_secs(60);
        // SAFETY: signals only the process group created for this child.
        let kill = |id: u32| unsafe { libc::kill(-(id as i32), libc::SIGKILL) };
        let status = loop {
            if let Ok(Some(s)) = child.try_wait() {
                break s.to_string();
            }
            if let Err(h) = self.interrupts() {
                kill(child.id());
                let _ = child.wait();
                return Err(h);
            }
            if Instant::now() > end {
                kill(child.id());
                let _ = child.wait();
                break "stopped after 60 seconds".into();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // A background child can hold the pipes open; do not wait on it forever.
        let collect = |h: std::thread::JoinHandle<Vec<u8>>| {
            let end = Instant::now() + Duration::from_millis(500);
            while !h.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(3));
            }
            if h.is_finished() { h.join().unwrap_or_default() } else { b"(still running in the background)".to_vec() }
        };
        let (o, e) = (collect(out), collect(err));
        let tail = |v: &[u8]| {
            let s = String::from_utf8_lossy(v);
            let n = s.chars().count();
            if n > 4000 { format!("(first {} characters cut)\n{}", n - 4000, s.chars().skip(n - 4000).collect::<String>()) } else { s.into_owned() }
        };
        Ok(format!("Command finished ({status}). Output:\n{}{}", tail(&o), tail(&e)))
    }

    /// One JSON line per task, for `swoop last`. No screenshots are kept.
    fn log(&self, t: &Task, outcome: &str, seconds: f64, undone: bool) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let dir = config::state_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("history.jsonl");
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 4 << 20) {
            let _ = std::fs::rename(&path, dir.join("history.old.jsonl"));
        }
        let turns: Vec<_> = t.turns.iter().map(|u| u.said.iter().map(|s| prompt::line(s, Coords::Norm)).collect::<Vec<_>>()).collect();
        let mut v = serde_json::json!({ "id": t.id, "time": undo::now(), "task": t.title, "outcome": outcome, "seconds": seconds, "cost": *t.cost.lock().unwrap(), "turns": turns });
        if let Some(p) = &t.undoes {
            v["undoes"] = p.key.clone().into();
            v["undoes_task"] = p.title().into();
            v["undone"] = undone.into();
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path) {
            let _ = writeln!(f, "{v}");
        }
    }
}

struct Exec {
    typing: Option<String>,
    since: Option<(Need, Option<Thumb>)>,
    scroll: Option<(Frame, f64)>,
}

#[derive(PartialEq, Clone, Copy)]
enum Need {
    React,
    Effect,
    Still,
    /// A new window has to appear first.
    Window,
}

fn to_fractions(a: Action, c: Coords) -> Result<Action> {
    let f = |x, y| c.to_fraction(x, y);
    let ok = |x: f64, y: f64| (-0.02..=1.02).contains(&x) && (-0.02..=1.02).contains(&y);
    let a = match a {
        Action::Click { x, y, button, count, label } => {
            let (x, y) = f(x, y);
            Action::Click { x, y, button, count, label }
        }
        Action::Move { x, y } => {
            let (x, y) = f(x, y);
            Action::Move { x, y }
        }
        Action::Drag { x1, y1, x2, y2 } => {
            let ((x1, y1), (x2, y2)) = (f(x1, y1), f(x2, y2));
            Action::Drag { x1, y1, x2, y2 }
        }
        Action::Scroll { x, y, dy, dx } => {
            let (x, y) = f(x, y);
            Action::Scroll { x, y, dy, dx }
        }
        Action::Zoom { x, y } => {
            let (x, y) = f(x, y);
            Action::Zoom { x, y }
        }
        Action::Mark { shape, x, y, to, label } => {
            let (x, y) = f(x, y);
            Action::Mark { shape, x, y, to: to.map(|(x, y)| f(x, y)), label }
        }
        other => return Ok(other),
    };
    let inside = match &a {
        Action::Drag { x1, y1, x2, y2 } => ok(*x1, *y1) && ok(*x2, *y2),
        Action::Mark { x, y, to, .. } => ok(*x, *y) && to.is_none_or(|(x, y)| ok(x, y)),
        Action::Click { x, y, .. } | Action::Move { x, y } | Action::Scroll { x, y, .. } | Action::Zoom { x, y } => ok(*x, *y),
        _ => true,
    };
    if !inside {
        bail!("The model pointed outside the screen. If this repeats, run `swoop bench` to check its coordinates");
    }
    Ok(a)
}

/// The safety net under the prompt: even if the model forgets to ask, these do.
/// Returns the question, and the words an earlier approval must have mentioned.
fn risky(a: &Action) -> Option<(String, Vec<String>)> {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match a {
        Action::Click { label, button: Button::Left, .. } => {
            let words = actions::risky_words(label);
            (!words.is_empty()).then(|| (format!("Click “{label}”"), words))
        }
        Action::Key(k) => k.iter().find_map(|c| {
            let codes = keys::parse_combo(c)?;
            let has = |k: u16| codes.contains(&k);
            // Ctrl+Enter sends in most mail and chat apps; Shift+Delete skips the trash.
            if has(keys::CTRL) && has(keys::ENTER) {
                Some(("Press Ctrl+Enter, which often sends a message".into(), own(&["send", "submit", "post", "reply", "commit"])))
            } else if has(keys::SHIFT) && has(111) {
                Some(("Press Shift+Delete, which deletes for good".into(), own(&["delet", "remov", "eras"])))
            } else {
                None
            }
        }),
        _ => None,
    }
}

/// Names the chat app in this window, if it is one. Browser tabs count too.
fn chat_app(w: &wm::Window) -> Option<&'static str> {
    const APPS: &[(&str, &str)] = &[
        ("slack", "Slack"), ("discord", "Discord"), ("vesktop", "Discord"), ("telegram", "Telegram"),
        ("signal", "Signal"), ("whatsapp", "WhatsApp"), ("messenger", "Messenger"), ("microsoft teams", "Teams"),
        ("teams-for-linux", "Teams"), ("google chat", "Google Chat"), ("mattermost", "Mattermost"),
        ("zulip", "Zulip"), ("fractal", "Fractal"), ("fluffychat", "FluffyChat"), ("im.riot", "Element"),
    ];
    let (app, title) = (w.app.to_lowercase(), w.title.to_lowercase());
    APPS.iter().find(|(k, _)| app.contains(k) || title.contains(k)).map(|(_, n)| *n)
}

fn pretty_keys(k: &[String]) -> String {
    let one = |c: &String| {
        c.split('+')
            .map(|p| {
                let mut ch = p.chars();
                ch.next().map(|f| f.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("+")
    };
    let mut out: Vec<String> = k.iter().map(one).collect();
    out.dedup();
    if out.len() > 3 {
        out.truncate(3);
        out.push("…".into());
    }
    out.join(", ")
}

/// Which screen the bar should appear on right now.
pub fn current_screen(cfg: &Config) -> Option<Screen> {
    let name = if cfg.screen.output.is_empty() { Wm::detect().focused_output().unwrap_or_default() } else { cfg.screen.output.clone() };
    (!name.is_empty()).then(|| Screen { name, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_without_the_models_help() {
        let click = |l: &str| Action::Click { x: 0.5, y: 0.5, button: Button::Left, count: 1, label: l.into() };
        assert!(risky(&click("Send")).is_some());
        assert!(risky(&click("Compose")).is_none());
        assert!(risky(&Action::Key(vec!["ctrl+enter".into()])).is_some());
        assert!(risky(&Action::Key(vec!["shift+delete".into()])).is_some());
        assert!(risky(&Action::Key(vec!["enter".into()])).is_none());
    }

    #[test]
    fn rejects_points_off_screen() {
        let c = |x, y| Action::Move { x, y };
        assert!(to_fractions(c(500.0, 500.0), Coords::Norm).is_ok());
        assert!(to_fractions(c(1280.0, 500.0), Coords::Norm).is_err());
        assert_eq!(to_fractions(c(640.0, 360.0), Coords::Pixel { w: 1280, h: 720 }).unwrap(), c(0.5, 0.5));
    }
}
