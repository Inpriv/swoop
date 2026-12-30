//! The bar and the card above it.

use crate::cursor::Cursor;
use crate::eye::{set, Eye, Mood};
use crate::pointer::Pointer;
use crate::prompt::Prompt;
use crate::{place, Msg};
use gtk::{cairo, gdk, glib, graphene, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::time::{Duration, Instant};
use swoop_core::config::{self, Config};
use swoop_core::engine::{self, Cmd, Engine, Ui};
use swoop_core::image::Rect;
use swoop_core::ipc::Command;
use swoop_core::openrouter::{runtime, Client};
use swoop_core::slash::{self, Slash};
use swoop_core::voice::{self, Listener, VoiceEvent};

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Hidden,
    /// Waiting for a task, keyboard in the entry.
    Input,
    /// Waiting for an API key.
    Key,
    /// Hearing a task, or a correction to the running one.
    Listening { working: bool },
    Working,
    /// Working, but paused while you type a correction.
    Steering,
    Confirming,
    /// Showing a result. Click to carry on.
    Resting,
}

pub struct Bar {
    window: gtk::Window,
    bar: gtk::Box,
    shell: gtk::Box,
    card: RefCell<Option<gtk::Box>>,
    eye: Eye,
    /// The user's own mouse pointer.
    mouse: Rc<Cursor>,
    entry: Prompt,
    menu: RefCell<Option<Menu>>,
    /// Where the word starts whose list was closed with Esc.
    unwanted: Cell<Option<usize>>,
    status: gtk::Label,
    clock: gtk::Label,
    mic: gtk::Button,
    stop: gtk::Button,
    gear: gtk::Button,
    close: gtk::Button,
    pointer: Pointer,
    engine: Rc<Engine>,
    tx: async_channel::Sender<Msg>,
    state: Cell<State>,
    monitor: RefCell<Option<gdk::Monitor>>,
    top: Cell<bool>,
    size: Cell<(i32, i32)>,
    width: Cell<i32>,
    began: Cell<Option<Instant>>,
    asked: Cell<Option<Instant>>,
    ticking: Cell<bool>,
    /// The engine has stopped typing, so the bar may take the keyboard.
    held: Cell<bool>,
    hide_at: RefCell<Option<glib::SourceId>>,
    listener: RefCell<Option<Listener>>,
    followers: RefCell<Vec<UnixStream>>,
    past: RefCell<Vec<String>>,
    past_at: Cell<usize>,
    user_css: gtk::CssProvider,
}

fn icon(draw: impl Fn(&cairo::Context) -> Result<(), cairo::Error> + 'static) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::builder().content_width(20).content_height(20).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    a.set_draw_func(move |a, cr, _, _| {
        let c = a.color();
        set(cr, &c, 1.0);
        let _ = draw(cr);
    });
    a
}

fn mic_icon() -> gtk::DrawingArea {
    icon(|cr| {
        cr.set_line_width(1.7);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.arc(10.0, 5.6, 3.1, PI, 0.0);
        cr.arc(10.0, 9.6, 3.1, 0.0, PI);
        cr.close_path();
        cr.fill()?;
        cr.arc(10.0, 9.4, 5.8, 0.12, PI - 0.12);
        cr.stroke()?;
        cr.move_to(10.0, 15.2);
        cr.line_to(10.0, 18.0);
        cr.stroke()
    })
}

fn stop_icon() -> gtk::DrawingArea {
    icon(|cr| {
        let (x, y, s, r) = (4.5, 4.5, 11.0, 2.2);
        cr.arc(x + s - r, y + r, r, -PI / 2.0, 0.0);
        cr.arc(x + s - r, y + s - r, r, 0.0, PI / 2.0);
        cr.arc(x + r, y + s - r, r, PI / 2.0, PI);
        cr.arc(x + r, y + r, r, PI, PI * 1.5);
        cr.fill()
    })
}

/// Two sliders. A cogwheel turns to mush at this size.
fn settings_icon() -> gtk::DrawingArea {
    icon(|cr| {
        cr.set_line_width(1.8);
        cr.set_line_cap(cairo::LineCap::Round);
        for (y, knob) in [(6.3, 12.6), (13.7, 7.4)] {
            for (from, to) in [(3.5, knob - 2.6), (knob + 2.6, 16.5)] {
                cr.move_to(from, y);
                cr.line_to(to, y);
                cr.stroke()?;
            }
            cr.arc(knob, y, 2.4, 0.0, 2.0 * PI);
            cr.stroke()?;
        }
        Ok(())
    })
}

pub fn close_icon() -> gtk::DrawingArea {
    icon(|cr| {
        cr.set_line_width(1.8);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.move_to(5.5, 5.5);
        cr.line_to(14.5, 14.5);
        cr.move_to(14.5, 5.5);
        cr.line_to(5.5, 14.5);
        cr.stroke()
    })
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).max_width_chars(40).selectable(false).build();
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}

/// The open list of commands.
struct Menu {
    list: gtk::Box,
    items: Vec<&'static Slash>,
    at: usize,
    /// The characters the chosen command takes the place of.
    word: (usize, usize),
}

fn command_row(c: &Slash) -> gtk::Box {
    let r = gtk::Box::builder().spacing(10).accessible_role(gtk::AccessibleRole::Option).build();
    r.add_css_class("command-row");
    let name = gtk::Label::builder().label(format!("/{}", c.name)).xalign(0.0).width_chars(9).build();
    name.add_css_class("name");
    let about = gtk::Label::builder().label(c.about).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
    about.add_css_class("about");
    r.append(&name);
    r.append(&about);
    r
}

/// The last three tasks and how they went.
fn latest() -> Vec<gtk::Widget> {
    let log = std::fs::read_to_string(config::state_dir().join("history.jsonl")).unwrap_or_default();
    let mut parts: Vec<gtk::Widget> = vec![];
    for v in log.lines().rev().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).take(3) {
        let line = |s: &str| {
            let s = s.lines().next().unwrap_or_default();
            if s.chars().count() > 90 { s.chars().take(89).collect::<String>() + "…" } else { s.to_string() }
        };
        let task = v["task"].as_str().unwrap_or_default();
        let task = v["undoes_task"].as_str().map_or(task.to_string(), |t| format!("{task}: {t}"));
        let title = label(&line(&task), "title");
        if !parts.is_empty() {
            title.set_margin_top(8);
        }
        parts.push(title.upcast());
        parts.push(label(&line(v["outcome"].as_str().unwrap_or_default()), "").upcast());
    }
    if parts.is_empty() {
        parts.push(label("Nothing yet", "title").upcast());
    }
    parts
}

impl Bar {
    pub fn new(app: &gtk::Application, engine: Rc<Engine>, tx: async_channel::Sender<Msg>) -> Rc<Self> {
        let display = gdk::Display::default().expect("a display");
        // GTK fades the caret in and out on every frame. A steady one costs nothing.
        if let Some(s) = gtk::Settings::default() {
            s.set_gtk_cursor_blink(false);
        }
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let user_css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(&display, &user_css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);

        let window = gtk::Window::builder().application(app).decorated(false).resizable(false).title("Swoop").build();
        window.add_css_class("swoop");
        if !display.is_composited() {
            window.add_css_class("flat");
        }
        let frame = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(9).build();
        frame.add_css_class("shell");
        let bar = gtk::Box::builder().halign(gtk::Align::Center).build();
        bar.add_css_class("bar");

        let eye = Eye::new();
        let entry = Prompt::new();
        let status = gtk::Label::builder().hexpand(true).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
        status.add_css_class("status");
        let clock = gtk::Label::builder().margin_start(12).margin_end(8).build();
        clock.add_css_class("clock");
        let button = |child: gtk::DrawingArea, tip: &str| {
            let b = gtk::Button::builder().child(&child).tooltip_text(tip).valign(gtk::Align::Start).margin_top(9).focus_on_click(false).build();
            b.update_property(&[gtk::accessible::Property::Label(tip)]);
            b
        };
        let mic = button(mic_icon(), "Talk");
        let stop = button(stop_icon(), "Stop");
        let gear = button(settings_icon(), "Settings");
        let close = button(close_icon(), "Close (Esc)");
        eye.area.set_margin_end(5);
        for w in [eye.area.upcast_ref::<gtk::Widget>(), entry.area.upcast_ref(), status.upcast_ref(), clock.upcast_ref(), mic.upcast_ref(), stop.upcast_ref(), gear.upcast_ref(), close.upcast_ref()] {
            bar.append(w);
        }
        frame.append(&bar);
        window.set_child(Some(&frame));
        if place::fixed_size() {
            window.set_resizable(true);
            window.set_default_size(place::X11_SIZE.0, place::X11_SIZE.1);
            frame.set_valign(gtk::Align::End);
            frame.set_halign(gtk::Align::Center);
        }
        place::setup_bar(&window);

        let past = std::fs::read_to_string(config::state_dir().join("history.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()?["task"].as_str().map(str::to_string))
            .collect();
        let me = Rc::new(Self {
            pointer: Pointer::new(app),
            mouse: Rc::default(),
            window, bar, eye, entry, status, clock, mic, stop, gear, close, engine, tx, user_css,
            shell: frame,
            card: RefCell::new(None),
            menu: RefCell::new(None),
            unwanted: Cell::new(None),
            state: Cell::new(State::Hidden),
            monitor: RefCell::new(None),
            top: Cell::new(false),
            size: Cell::new((0, 0)),
            width: Cell::new(400),
            began: Cell::new(None),
            asked: Cell::new(None),
            ticking: Cell::new(false),
            held: Cell::new(false),
            hide_at: RefCell::new(None),
            listener: RefCell::new(None),
            followers: RefCell::new(vec![]),
            past: RefCell::new(past),
            past_at: Cell::new(0),
        });
        me.connect();
        me
    }

    fn connect(self: &Rc<Self>) {
        let me = self.clone();
        self.entry.on_secret(move || me.submit());
        let me = self.clone();
        self.entry.view.buffer().connect_changed(move |_| {
            if me.entry.by_user() {
                // The cursor only moves after this signal.
                let me = me.clone();
                glib::idle_add_local_once(move || me.offer());
            } else {
                me.unwanted.set(None);
                me.close_menu();
            }
        });
        let me = self.clone();
        self.entry.view.buffer().connect_cursor_position_notify(move |_| {
            if me.menu.borrow().is_some() && me.entry.by_user() {
                let me = me.clone();
                glib::idle_add_local_once(move || me.offer());
            }
        });
        let me = self.clone();
        self.mic.connect_clicked(move |_| me.toggle_voice());
        let me = self.clone();
        self.stop.connect_clicked(move |_| me.stop());
        let me = self.clone();
        self.gear.connect_clicked(move |_| me.open_settings());
        let me = self.clone();
        self.close.connect_clicked(move |_| {
            me.close_menu();
            me.key(gdk::Key::Escape, gdk::ModifierType::empty());
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        keys.connect_key_pressed(move |_, k, _, m| me.key(k, m));
        self.window.add_controller(keys);

        // Clicking the text while it works means "let me say something".
        let click = gtk::GestureClick::new();
        let me = self.clone();
        click.connect_released(move |_, _, _, _| match me.state.get() {
            State::Working => me.set(State::Steering),
            State::Resting => me.set(State::Input),
            _ => {}
        });
        self.status.add_controller(click);
        let focus = gtk::GestureClick::new();
        focus.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        focus.connect_pressed(move |_, _, _, _| {
            if me.state.get() == State::Resting {
                me.set(State::Input);
            }
        });
        self.entry.area.add_controller(focus);

        // On X11 and GNOME a click doesn't bring the keyboard along by itself.
        let back = gtk::GestureClick::new();
        back.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        back.connect_pressed(move |_, _, _, _| {
            if me.wants_keys() {
                place::keyboard(&me.window, true);
            }
        });
        self.window.add_controller(back);

        let me = self.clone();
        self.window.connect_realize(move |w| {
            let me = me.clone();
            if let Some(s) = w.surface() {
                s.connect_layout(move |_, w, h| {
                    if me.size.replace((w, h)) != (w, h) {
                        let me = me.clone();
                        glib::idle_add_local_once(move || me.place());
                    }
                });
            }
        });
        // X11 realises the window early, before the handler above is attached.
        if self.window.is_realized() {
            let me = self.clone();
            if let Some(s) = self.window.surface() {
                s.connect_layout(move |_, w, h| {
                    if me.size.replace((w, h)) != (w, h) {
                        let me = me.clone();
                        glib::idle_add_local_once(move || me.place());
                    }
                });
            }
        }
    }

    fn send(&self, c: Cmd) {
        let _ = self.engine.commands.send(c);
    }

    // ---- What happened ----

    pub fn handle(self: &Rc<Self>, m: Msg) {
        match m {
            Msg::Ui(u) => self.engine_event(u),
            Msg::Voice(v) => self.voice_event(v),
            Msg::Ipc(c, s) => self.command(c, s),
            Msg::KeyChecked(key, r) => match r.and_then(|_| config::save_api_key(&key).map_err(|e| e.to_string())) {
                Ok(()) => {
                    self.entry.set_text("");
                    self.show_card(&[label("The key works. You're set", "")]);
                    self.set(State::Input);
                }
                Err(e) => {
                    let e = if e.contains("rejected") { "OpenRouter doesn't recognise that key".to_string() } else { e };
                    self.show_card(&[label(&e, "title"), label("Nothing was saved. Check it and paste it again", "")]);
                    self.set(State::Key);
                }
            },
        }
    }

    fn command(self: &Rc<Self>, c: Command, s: UnixStream) {
        use State::*;
        match c {
            Command::Toggle => match self.state.get() {
                Hidden => self.open(),
                Working => self.set(Steering),
                Steering => self.unsteer(),
                Listening { .. } => self.cancel_voice(),
                Confirming => {}
                _ => self.set(Hidden),
            },
            Command::Open => match self.state.get() {
                Hidden | Resting => self.open(),
                Working => self.set(Steering),
                _ => {}
            },
            Command::Hide => {
                if !self.busy() {
                    self.set(Hidden);
                }
            }
            Command::Voice => self.toggle_voice(),
            Command::Stop => self.stop(),
            Command::Yes => self.answer(true),
            Command::No => self.answer(false),
            Command::Do { task } => {
                self.followers.borrow_mut().push(s);
                self.start(&task);
            }
            Command::Quit => {
                self.send(Cmd::Shutdown);
                swoop_core::ipc::close();
                self.set(Hidden);
                if let Some(app) = self.window.application() {
                    glib::idle_add_local_once(move || {
                        swoop_core::desktop::before_leaving();
                        app.quit();
                    });
                }
            }
            Command::Ping => {}
        }
    }

    fn engine_event(self: &Rc<Self>, u: Ui) {
        if !self.followers.borrow().is_empty() {
            let line = format!("{}\n", serde_json::to_string(&u).unwrap_or_default());
            self.followers.borrow_mut().retain_mut(|s| s.write_all(line.as_bytes()).is_ok());
        }
        match u {
            Ui::Started { output, .. } => {
                *self.monitor.borrow_mut() = place::monitor(&output);
                self.mouse.prepare();
                self.began.set(Some(Instant::now()));
                self.drop_card();
                self.status.set_text("Looking");
                self.set(State::Working);
                if gdk::Display::default().is_some_and(|d| d.is_composited()) {
                    if let Some(m) = self.monitor.borrow().as_ref() {
                        self.pointer.show(m);
                    }
                }
            }
            Ui::Thinking { smart } => {
                if smart {
                    self.status.set_text("Thinking it over");
                }
                if self.state.get() == State::Working {
                    self.eye.mood(Mood::Thinking);
                }
            }
            Ui::Action { text } => {
                self.status.set_text(&text);
                if self.state.get() == State::Working {
                    self.eye.mood(Mood::Acting);
                }
            }
            Ui::Cursor { x, y, kind } => {
                self.pointer.go(x, y, &kind);
                if self.state.get() == State::Working && self.pointer.on_screen() {
                    self.mouse.hide();
                }
                self.engine.overlay.lock().unwrap().set_pointer(self.pointer.covers());
                // The bar sits low and centred, so most targets are up and to a side.
                let from = if self.top.get() { 0.05 } else { 0.95 };
                self.eye.look((x - 0.5) * 2.2, (y - from) * 1.4);
            }
            Ui::Mark { shape, area, label } => {
                let bar = self.engine.overlay.lock().unwrap().bar;
                self.pointer.mark(shape, area, &label, bar);
                self.engine.overlay.lock().unwrap().marks = self.pointer.drawn();
            }
            Ui::Message { text } => {
                self.show_card(&[label(&text, "")]);
                self.place_soon();
            }
            Ui::Aside => {
                self.pointer.aside();
                self.engine.overlay.lock().unwrap().set_pointer(vec![]);
            }
            Ui::Dodge => {
                self.top.set(!self.top.get());
                self.place();
            }
            Ui::Held => self.steer_ready(),
            Ui::Paused => {
                self.mouse.show();
                self.status.set_text("You have the mouse");
                self.eye.mood(Mood::Paused);
            }
            Ui::Resumed => {
                self.drop_card();
                self.place_soon();
                self.status.set_text("Carrying on");
                if self.state.get() == State::Confirming {
                    self.set(State::Working);
                }
                self.eye.mood(Mood::Acting);
            }
            Ui::Confirm { text, command } => self.confirm(&text, command),
            Ui::Ask { text } => {
                self.done_with_followers();
                self.pointer.hide();
                self.show_card(&[label(&text, "title")]);
                self.set(State::Input);
                self.entry.set_hint("Your answer");
            }
            Ui::Done { text, seconds, cost, steps, undo } => {
                let cost = if cost >= 0.01 { format!("${cost:.2}") } else { format!("${cost:.4}") };
                let meta = format!("{seconds:.1} s, {steps} step{}, {cost}", if steps == 1 { "" } else { "s" });
                let mut parts = vec![label(&text, "title").upcast()];
                let meta = label(&meta, "meta");
                if undo {
                    meta.set_hexpand(true);
                    let row = gtk::Box::builder().spacing(8).build();
                    let b = gtk::Button::builder().label("Undo").valign(gtk::Align::Center).focus_on_click(false).build();
                    let me = self.clone();
                    b.connect_clicked(move |_| me.start("undo"));
                    row.append(&meta);
                    row.append(&b);
                    parts.push(row.upcast());
                } else {
                    parts.push(meta.upcast());
                }
                self.finish(&parts, &text);
            }
            Ui::Stopped => {
                self.done_with_followers();
                self.pointer.hide();
                self.set(State::Hidden);
            }
            Ui::Error { text } => {
                if config::api_key().is_none() {
                    self.done_with_followers();
                    self.pointer.hide();
                    return self.ask_for_key();
                }
                if text.contains("rejected the API key") && std::env::var_os("OPENROUTER_API_KEY").is_none() {
                    self.done_with_followers();
                    self.pointer.hide();
                    self.show_card(&[label("OpenRouter no longer accepts your key", "title"), label("Create a new one at openrouter.ai/keys and paste it below", "")]);
                    return self.set(State::Key);
                }
                self.finish(&[label(&text.replace('`', ""), "title").upcast()], &text);
            }
            Ui::Turn { .. } => {}
        }
    }

    fn done_with_followers(&self) {
        self.followers.borrow_mut().clear();
    }

    fn finish(self: &Rc<Self>, card: &[gtk::Widget], text: &str) {
        self.done_with_followers();
        self.fill_card(card);
        self.set(State::Resting);
        self.eye.blink();
        let marks = self.pointer.has_marks();
        if !marks {
            self.pointer.hide();
        } else if self.pointer.behind(self.width.get() as f64, self.top.get()) && !self.pointer.behind(self.width.get() as f64, !self.top.get()) {
            // The answer must not cover the thing it points at.
            self.top.set(!self.top.get());
            self.place_soon();
        }
        // Long enough to read; longer when something is circled on screen.
        let ms = 3500 + 45 * text.chars().count() as u64 + if marks { 6000 } else { 0 };
        self.hide_after(ms.min(20_000));
    }

    fn hide_after(self: &Rc<Self>, ms: u64) {
        self.keep_open();
        let me = self.clone();
        *self.hide_at.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            *me.hide_at.borrow_mut() = None;
            if me.state.get() == State::Resting {
                me.set(State::Hidden);
            }
        }));
    }

    fn keep_open(&self) {
        if let Some(id) = self.hide_at.borrow_mut().take() {
            id.remove();
        }
    }

    // ---- What you do ----

    fn busy(&self) -> bool {
        matches!(self.state.get(), State::Working | State::Steering | State::Confirming | State::Listening { working: true })
    }

    fn open(self: &Rc<Self>) {
        self.follow_focus();
        self.drop_card();
        if config::api_key().is_none() {
            return self.ask_for_key();
        }
        self.send(Cmd::Warm);
        self.set(State::Input);
    }

    fn follow_focus(&self) {
        let cfg = Config::load().unwrap_or_default();
        let name = engine::current_screen(&cfg).map(|s| s.name).unwrap_or_default();
        *self.monitor.borrow_mut() = place::monitor(&name);
        // Picks up edits, and colours rewritten by matugen, pywal and the like.
        self.user_css.load_from_string(&std::fs::read_to_string(config::style_path()).unwrap_or_default());
    }

    fn open_settings(self: &Rc<Self>) {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "swoopd".into()));
        c.arg("settings").stdin(std::process::Stdio::null());
        // An ordinary window, so it does without what the bar needs.
        for (ours, what) in [("SWOOP_SET_BACKEND", "GDK_BACKEND"), ("SWOOP_SET_RENDERER", "GSK_RENDERER")] {
            if std::env::var_os(ours).is_some() {
                c.env_remove(ours).env_remove(what);
            }
        }
        match c.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                self.set(State::Hidden);
            }
            Err(e) => self.show_card(&[label(&format!("The settings could not open: {e}"), "title")]),
        }
    }

    fn ask_for_key(self: &Rc<Self>) {
        self.follow_focus();
        self.show_card(&[
            label("Swoop needs an OpenRouter key", "title"),
            label("Create one at openrouter.ai/keys and paste it below. A small credit limit on it is a good idea.", ""),
        ]);
        self.set(State::Key);
    }

    fn submit(self: &Rc<Self>) {
        let text = self.entry.text().trim().to_string();
        if matches!(self.state.get(), State::Input | State::Resting | State::Steering) && self.slash(&text) {
            return;
        }
        match self.state.get() {
            State::Key if !text.is_empty() => {
                self.show_card(&[label("Checking the key", "")]);
                let tx = self.tx.clone();
                runtime().spawn(async move {
                    let cfg = Config::load().unwrap_or_default();
                    let r = match Client::new(&cfg, &text) {
                        Ok(c) => c.check_key().await.map(|_| ()),
                        Err(e) => Err(e.to_string()),
                    };
                    let _ = tx.send(Msg::KeyChecked(text, r)).await;
                });
            }
            State::Input | State::Resting if !text.is_empty() => self.start(&text),
            State::Steering => {
                if text.is_empty() {
                    self.unsteer();
                } else {
                    self.remember(&text);
                    self.entry.set_text("");
                    self.set(State::Working);
                    self.send(Cmd::Say(text));
                }
            }
            _ => {}
        }
    }

    /// Does what a slash command says. False when the text should go to the model.
    fn slash(self: &Rc<Self>, text: &str) -> bool {
        let working = self.state.get() == State::Steering;
        // The text stays, so it can be put right.
        let no = |title: String, more: &str| {
            self.show_card(&[label(&title, "title"), label(more, "")]);
            self.place_soon();
            true
        };
        let Some((c, rest)) = slash::parse(text) else {
            return slash::unknown(text) && no(format!("There is no command {text}"), "Type / to see all of them");
        };
        if !c.fits(working) {
            return no(format!("/{} doesn't work right now", c.name), if working { "Finish or stop this task first" } else { "It is for when a task is running" });
        }
        if c.needs_text() && rest.is_empty() {
            return no(format!("/{} needs a {}", c.name, c.hint.trim_matches(['<', '>'])), "Write it after the command");
        }
        if !c.takes_text() && !rest.is_empty() {
            return no(format!("/{} works on its own", c.name), "Remove the other text to use it");
        }
        if c.takes_text() || c.name == "undo" {
            return false;
        }
        self.entry.set_text("");
        self.drop_card();
        match c.name {
            "stop" => self.stop(),
            "voice" => self.toggle_voice(),
            "settings" => self.open_settings(),
            "clear" => {
                self.send(Cmd::Forget);
                self.pointer.clear();
                self.show_card(&[label("Starting fresh", "title"), label("Swoop no longer has the earlier tasks in mind", "")]);
                self.set(State::Input);
            }
            "last" => {
                self.fill_card(&latest());
                self.set(State::Input);
            }
            _ => {
                let mut parts: Vec<gtk::Widget> = slash::ALL.iter().map(|c| command_row(c).upcast()).collect();
                let keys = label("Enter starts a task and Shift+Enter adds a line. Up brings back what you typed before. Esc closes the bar.", "meta");
                keys.set_margin_top(6);
                parts.push(keys.upcast());
                self.fill_card(&parts);
                if let Some(c) = self.card.borrow().as_ref() {
                    c.set_spacing(3);
                    c.add_css_class("commands");
                    c.add_css_class("help");
                }
                self.set(State::Input);
            }
        }
        true
    }

    // ---- The list after a slash ----

    /// Shows, narrows or closes the list, to fit what is at the cursor.
    fn offer(self: &Rc<Self>) {
        let working = self.state.get() == State::Steering;
        if !working && !matches!(self.state.get(), State::Input | State::Resting) || self.entry.composing() {
            return self.close_menu();
        }
        let Some((from, to, typed)) = slash::at_cursor(&self.entry.text(), self.entry.cursor()) else {
            self.unwanted.set(None);
            return self.close_menu();
        };
        if self.unwanted.get() == Some(from) {
            return;
        }
        let items = slash::matching(&typed, working);
        if items.is_empty() {
            return self.close_menu();
        }
        if let Some(m) = self.menu.borrow_mut().as_mut() {
            m.word = (from, to);
            if m.items == items {
                return;
            }
        }
        // Stay on the same command while the list gets shorter.
        let before = self.menu.borrow().as_ref().map(|m| m.items[m.at].name);
        self.close_menu();
        let at = items.iter().position(|c| Some(c.name) == before).filter(|_| typed.is_empty()).unwrap_or(0);
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(1).accessible_role(gtk::AccessibleRole::ListBox).build();
        list.add_css_class("card");
        list.add_css_class("commands");
        list.set_size_request(self.width.get(), -1);
        for (i, c) in items.iter().enumerate() {
            let r = command_row(c);
            let click = gtk::GestureClick::new();
            let me = self.clone();
            click.connect_released(move |_, _, _, _| {
                me.select(i);
                me.accept();
            });
            r.add_controller(click);
            // Only a pointer that moves picks a row, not one the list opened under.
            let motion = gtk::EventControllerMotion::new();
            let (me, seen) = (self.clone(), Cell::new(None));
            motion.connect_motion(move |_, x, y| {
                if seen.replace(Some((x, y))).is_some_and(|p| p != (x, y)) {
                    me.select(i);
                }
            });
            r.add_controller(motion);
            list.append(&r);
        }
        self.shell.insert_child_after(&list, self.card.borrow().as_ref());
        *self.menu.borrow_mut() = Some(Menu { list, items, at, word: (from, to) });
        self.select(at);
        self.place_soon();
    }

    fn select(&self, at: usize) {
        let mut menu = self.menu.borrow_mut();
        let Some(m) = menu.as_mut() else { return };
        m.at = at;
        let mut row = m.list.first_child();
        let mut i = 0;
        while let Some(r) = row {
            r.update_state(&[gtk::accessible::State::Selected(Some(i == at))]);
            if i == at {
                r.add_css_class("selected");
                self.entry.view.update_relation(&[gtk::accessible::Relation::ActiveDescendant(r.upcast_ref())]);
            } else {
                r.remove_css_class("selected");
            }
            row = r.next_sibling();
            i += 1;
        }
    }

    /// Writes the selected command into the box.
    fn accept(self: &Rc<Self>) {
        let Some((c, (from, to))) = self.menu.borrow().as_ref().map(|m| (m.items[m.at], m.word)) else { return };
        let spaced = self.entry.text().chars().nth(to).is_some_and(char::is_whitespace);
        let space = if c.takes_text() && !spaced { " " } else { "" };
        self.entry.replace(from, to, &format!("/{}{space}", c.name));
        self.close_menu();
        self.entry.grab_focus();
    }

    /// True when Enter should run what is there: the selected command is already
    /// written out.
    fn written_out(&self) -> bool {
        self.menu.borrow().as_ref().is_some_and(|m| {
            let word: String = self.entry.text().chars().skip(m.word.0 + 1).take(m.word.1 - m.word.0 - 1).collect();
            word.eq_ignore_ascii_case(m.items[m.at].name) && !m.items[m.at].needs_text()
        })
    }

    fn close_menu(self: &Rc<Self>) {
        if let Some(m) = self.menu.borrow_mut().take() {
            self.entry.view.reset_relation(gtk::AccessibleRelation::ActiveDescendant);
            self.shell.remove(&m.list);
            self.place_soon();
        }
    }

    fn remember(&self, t: &str) {
        let mut p = self.past.borrow_mut();
        p.retain(|x| x != t);
        p.push(t.to_string());
    }

    fn start(self: &Rc<Self>, task: &str) {
        self.remember(task);
        self.entry.set_text("");
        if !self.busy() {
            self.drop_card();
            self.pointer.clear();
            self.engine.overlay.lock().unwrap().marks.clear();
            self.top.set(false);
            self.began.set(Some(Instant::now()));
            self.status.set_text("Looking");
            self.set(State::Working);
        }
        self.send(Cmd::Say(task.to_string()));
    }

    fn unsteer(self: &Rc<Self>) {
        self.set(State::Working);
        self.send(Cmd::Hold(false));
    }

    fn stop(self: &Rc<Self>) {
        *self.listener.borrow_mut() = None;
        if self.busy() {
            self.send(Cmd::Stop);
        } else {
            self.set(State::Hidden);
        }
    }

    fn confirm(self: &Rc<Self>, text: &str, command: bool) {
        let mut parts: Vec<gtk::Widget> = vec![];
        if command {
            parts.push(label("Run this command?", "title").upcast());
            let c = label(text, "command");
            c.set_selectable(false);
            // Show all of it; a hidden tail is where trouble would be.
            c.set_max_width_chars(42);
            parts.push(c.upcast());
        } else {
            let q = text.trim_end_matches(['?', '.']);
            parts.push(label(&format!("{q}?"), "title").upcast());
        }
        let row = gtk::Box::builder().spacing(8).margin_top(7).build();
        for (text, key, class, yes) in [("Allow", "Enter", "allow", true), ("Don't", "Esc", "", false)] {
            let inner = gtk::Box::builder().spacing(8).build();
            inner.append(&gtk::Label::new(Some(text)));
            let k = gtk::Label::new(Some(key));
            k.add_css_class("key");
            inner.append(&k);
            let b = gtk::Button::builder().child(&inner).build();
            if !class.is_empty() {
                b.add_css_class(class);
            }
            let me = self.clone();
            b.connect_clicked(move |_| me.answer(yes));
            row.append(&b);
        }
        parts.push(row.upcast());
        self.fill_card(&parts);
        self.status.set_text("Waiting for you");
        self.asked.set(Some(Instant::now()));
        self.set(State::Confirming);
    }

    fn answer(self: &Rc<Self>, yes: bool) {
        if self.state.get() != State::Confirming {
            return;
        }
        // A key you were already pressing must not count as a yes.
        if yes && self.asked.get().is_some_and(|t| t.elapsed() < Duration::from_millis(450)) {
            return;
        }
        self.drop_card();
        self.set(State::Working);
        self.send(Cmd::Approve(yes));
    }

    fn key(self: &Rc<Self>, k: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use State::*;
        let typing = matches!(self.state.get(), Input | Steering | Resting);
        if typing && self.entry.composing() {
            return glib::Propagation::Proceed;
        }
        let plain = !mods.intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK);
        let menu = self.menu.borrow().as_ref().map(|m| (m.at, m.items.len(), m.word.0));
        if let Some((at, n, from)) = menu.filter(|_| plain) {
            match k {
                gdk::Key::Up | gdk::Key::KP_Up => self.select((at + n - 1) % n),
                gdk::Key::Down | gdk::Key::KP_Down => self.select((at + 1) % n),
                gdk::Key::Tab => self.accept(),
                gdk::Key::Return | gdk::Key::KP_Enter if self.written_out() => {
                    self.close_menu();
                    self.submit();
                }
                gdk::Key::Return | gdk::Key::KP_Enter => self.accept(),
                gdk::Key::Escape => {
                    self.unwanted.set(Some(from));
                    self.close_menu();
                }
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        match (k, self.state.get()) {
            (gdk::Key::Escape, Confirming) => self.answer(false),
            (gdk::Key::Return | gdk::Key::KP_Enter, Confirming) => self.answer(true),
            (gdk::Key::Escape, Steering) => self.unsteer(),
            (gdk::Key::Escape, Listening { .. }) => self.cancel_voice(),
            (gdk::Key::Return, Listening { .. }) => self.toggle_voice(),
            (gdk::Key::Escape, _) => self.set(Hidden),
            (gdk::Key::Return | gdk::Key::KP_Enter, Input | Steering | Resting) if !mods.contains(gdk::ModifierType::SHIFT_MASK) => self.submit(),
            (gdk::Key::Up | gdk::Key::Down, Input | Steering) if plain && self.entry.at_edge(k) => {
                let p = self.past.borrow();
                let at = self.past_at.get();
                let at = if k == gdk::Key::Up { (at + 1).min(p.len()) } else { at.saturating_sub(1) };
                // Down on something newly typed must not throw it away.
                if at != self.past_at.replace(at) {
                    self.entry.set_text(if at == 0 { "" } else { &p[p.len() - at] });
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    // ---- Voice ----

    fn toggle_voice(self: &Rc<Self>) {
        match self.state.get() {
            State::Listening { .. } => {
                // Finish now and use what was said.
                if let Some(l) = self.listener.borrow().as_ref() {
                    l.stop();
                }
                return;
            }
            State::Confirming | State::Key => return,
            State::Hidden => self.follow_focus(),
            _ => {}
        }
        let cfg = Config::load().unwrap_or_default();
        let Some(key) = config::api_key() else { return self.ask_for_key() };
        let working = self.busy();
        if self.state.get() == State::Steering {
            self.send(Cmd::Hold(false));
        }
        self.send(Cmd::Warm);
        let client = match Client::new(&cfg, &key) {
            Ok(c) => c,
            Err(e) => {
                self.show_card(&[label(&e.to_string(), "title")]);
                return self.set(if self.busy() { State::Working } else { State::Resting });
            }
        };
        client.warm();
        let tx = self.tx.clone();
        if !working {
            self.drop_card();
        }
        self.status.set_text("Listening");
        self.set(State::Listening { working });
        *self.listener.borrow_mut() = Some(voice::listen(cfg, client, move |e| {
            let _ = tx.send_blocking(Msg::Voice(e));
        }));
    }

    fn cancel_voice(self: &Rc<Self>) {
        let working = self.state.get() == State::Listening { working: true };
        *self.listener.borrow_mut() = None;
        self.set(if working { State::Working } else { State::Hidden });
    }

    fn voice_event(self: &Rc<Self>, v: VoiceEvent) {
        let State::Listening { working } = self.state.get() else { return };
        match v {
            VoiceEvent::Listening => {}
            VoiceEvent::Level(l) => self.eye.level(l as f64),
            VoiceEvent::Partial(t) => self.status.set_text(&t),
            VoiceEvent::Final(t) => {
                *self.listener.borrow_mut() = None;
                if working {
                    self.set(State::Working);
                    self.remember(&t);
                    self.send(Cmd::Say(t));
                } else {
                    self.set(State::Input);
                    self.start(&t);
                }
            }
            VoiceEvent::Error(e) => {
                *self.listener.borrow_mut() = None;
                self.show_card(&[label(&e, "title")]);
                if working {
                    self.set(State::Working);
                } else {
                    self.set(State::Resting);
                    self.hide_after(7000);
                }
            }
            VoiceEvent::Ended => self.cancel_voice(),
        }
    }

    // ---- How it looks ----

    fn show_card(&self, labels: &[gtk::Label]) {
        let v: Vec<gtk::Widget> = labels.iter().map(|l| l.clone().upcast()).collect();
        self.fill_card(&v);
    }

    /// Builds a new card every time. GTK remembers the size of a hidden widget
    /// and can briefly reuse it for different contents.
    fn fill_card(&self, parts: &[gtk::Widget]) {
        self.drop_card();
        let c = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        c.add_css_class("card");
        c.set_size_request(self.width.get(), -1);
        for p in parts {
            c.append(p);
        }
        self.shell.prepend(&c);
        *self.card.borrow_mut() = Some(c);
    }

    fn drop_card(&self) {
        if let Some(c) = self.card.borrow_mut().take() {
            self.shell.remove(&c);
        }
    }

    fn set(self: &Rc<Self>, s: State) {
        use State::*;
        self.keep_open();
        self.close_menu();
        let before = self.state.replace(s);
        if s != Working {
            self.mouse.show();
        }
        let typing = matches!(s, Input | Key | Steering | Resting);
        self.entry.area.set_visible(typing);
        self.status.set_visible(!typing);
        self.clock.set_visible(matches!(s, Working));
        self.stop.set_visible(matches!(s, Working | Steering | Confirming | Listening { working: true }));
        self.mic.set_visible(matches!(s, Input | Resting | Working | Listening { .. }));
        self.gear.set_visible(matches!(s, Input | Key | Resting));
        self.close.set_visible(matches!(s, Input | Key | Resting | Listening { working: false }));
        let width = match s {
            Input | Key | Resting => 600,
            Steering => 520,
            _ => 400,
        };
        self.bar.set_size_request(width, -1);
        self.width.set(width);
        if let Some(c) = self.card.borrow().as_ref() {
            c.set_size_request(width, -1);
        }
        if s == Confirming {
            self.bar.add_css_class("needs-you");
        } else {
            self.bar.remove_css_class("needs-you");
        }
        self.entry.set_secret(s == Key);
        self.entry.set_hint(match s {
            Key => "sk-or-…",
            Steering => "What should change?",
            Resting => "What next?",
            _ => "What should I do?",
        });
        self.eye.mood(match s {
            Listening { .. } => Mood::Listening,
            Confirming => Mood::NeedsYou,
            Working => Mood::Acting,
            Steering => Mood::Paused,
            _ => Mood::Open,
        });
        if matches!(s, Input | Key | Resting | Hidden) {
            self.eye.look(0.0, 0.0);
        }
        if s == Steering && before != Steering {
            // Take the keyboard only once the engine has stopped typing, or its
            // last letters would land in the bar.
            self.held.set(false);
            self.send(Cmd::Hold(true));
            let me = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(250), move || me.steer_ready());
        }
        if s == Working && before != Working {
            self.tick();
        }

        if s == Hidden {
            self.entry.set_text("");
            self.drop_card();
            place::keyboard(&self.window, false);
            self.window.set_visible(false);
            self.pointer.hide();
            self.top.set(false);
            let mut o = self.engine.overlay.lock().unwrap();
            o.bar = None;
            o.set_pointer(vec![]);
            o.marks.clear();
            return;
        }
        self.past_at.set(0);
        if let Some(m) = self.monitor.borrow().as_ref() {
            place::on_monitor(&self.window, m);
        }
        if !self.window.is_visible() {
            self.window.set_visible(true);
        }
        place::keyboard(&self.window, self.wants_keys());
        if typing && s != Resting {
            self.entry.grab_focus();
        }
        if !place::fixed_size() {
            self.window.set_default_size(-1, -1);
            self.window.queue_resize();
        }
        self.place_soon();
    }

    fn wants_keys(&self) -> bool {
        use State::*;
        let s = self.state.get();
        matches!(s, Input | Key | Confirming | Listening { working: false }) || s == Steering && self.held.get()
    }

    fn steer_ready(self: &Rc<Self>) {
        if self.state.get() == State::Steering && !self.held.replace(true) {
            place::keyboard(&self.window, true);
            self.entry.grab_focus();
        }
    }

    fn tick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let me = self.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            if !me.busy() {
                me.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            if let Some(b) = me.began.get() {
                let s = b.elapsed().as_secs_f64();
                me.clock.set_text(&if s < 60.0 { format!("{s:.1} s") } else { format!("{}:{:02}", s as u64 / 60, s as u64 % 60) });
            }
            glib::ControlFlow::Continue
        });
    }

    /// Places the window once GTK has laid out the change just made.
    fn place_soon(self: &Rc<Self>) {
        for ms in [0, 30] {
            let me = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(ms), move || me.place());
        }
    }

    /// Positions the window, lets clicks through its shadow, and tells the
    /// engine which part of the screen it covers.
    fn place(self: &Rc<Self>) {
        let size = self.size.get();
        if self.state.get() == State::Hidden || size.0 == 0 {
            return;
        }
        if place::fixed_size() {
            if let Some(c) = self.window.child() {
                c.set_valign(if self.top.get() { gtk::Align::Start } else { gtk::Align::End });
            }
        }
        let Some(m) = self.monitor.borrow().clone().or_else(|| place::monitor("")) else { return };
        let (wx, wy) = place::position_bar(&self.window, &m, size, self.top.get());
        let g = m.geometry();
        let region = cairo::Region::create();
        let mut rects = vec![];
        let mut all: Option<graphene::Rect> = None;
        let (card, menu) = (self.card.borrow(), self.menu.borrow());
        for w in std::iter::once(&self.bar).chain(card.as_ref()).chain(menu.as_ref().map(|m| &m.list)) {
            let Some(b) = w.compute_bounds(&self.window) else { continue };
            let r = cairo::RectangleInt::new(b.x() as i32, b.y() as i32, b.width().ceil() as i32, b.height().ceil() as i32);
            let _ = region.union_rectangle(&r);
            rects.push(r);
            all = Some(all.map_or(b, |a| a.union(&b)));
        }
        if place::fixed_size() {
            place::shape(&self.window, &rects, self.window.has_css_class("flat"));
        } else if let Some(s) = self.window.surface() {
            s.set_input_region(Some(&region));
            self.window.queue_draw();
        }
        let Some(b) = all else { return };
        let pad = 5.0;
        let now = Rect {
            x: (wx + b.x() as f64 - pad) / g.width() as f64,
            y: (wy + b.y() as f64 - pad) / g.height() as f64,
            w: (b.width() as f64 + 2.0 * pad) / g.width() as f64,
            h: (b.height() as f64 + 2.0 * pad) / g.height() as f64,
        };
        let mut o = self.engine.overlay.lock().unwrap();
        let old = o.bar.replace(now);
        drop(o);
        // While the bar shrinks, the old outline is still on screen for a frame
        // or two. Keep covering it, or the model would read our own card.
        if let Some(old) = old.filter(|r| r.h > now.h + 0.001 && (r.y - now.y).abs() < 0.5) {
            let (x, y) = (old.x.min(now.x), old.y.min(now.y));
            let both = Rect {
                x, y,
                w: (old.x + old.w).max(now.x + now.w) - x,
                h: (old.y + old.h).max(now.y + now.h) - y,
            };
            self.engine.overlay.lock().unwrap().bar = Some(both);
            let ov = self.engine.overlay.clone();
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                let mut o = ov.lock().unwrap();
                if o.bar == Some(both) {
                    o.bar = Some(now);
                }
            });
        }
    }
}

