//! The settings window. It runs as a program of its own (`swoopd settings`), so the
//! bar stays small, and writes every change to `config.toml` as soon as it is made.

use crate::eye::Eye;
use gtk::{cairo, gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::rc::Rc;
use swoop_core::config::{self, Config};
use swoop_core::look::{self, Colours, THEMES};
use swoop_core::openrouter::{runtime, Client, Model};
use swoop_core::{desktop, learn};

const ID: &str = "io.github.swoop.Swoop.Settings";
const CSS: &str = include_str!("settings.css");

pub fn run() -> glib::ExitCode {
    // The name desktops match with our .desktop file.
    glib::set_prgname(Some(ID));
    if let Err(e) = gtk::init() {
        eprintln!("swoop settings: no graphical session ({e})");
        return glib::ExitCode::FAILURE;
    }
    // One window. Opening the settings again brings it to the front.
    let app = gtk::Application::builder().application_id(ID).build();
    app.connect_activate(|app| match app.windows().first() {
        Some(w) => w.present(),
        None => Settings::open(app),
    });
    app.run_with_args::<&str>(&[])
}

struct Settings {
    window: gtk::ApplicationWindow,
    eye: Eye,
    pages: gtk::Stack,
    note: gtk::Label,
    user_css: gtk::CssProvider,
    models: RefCell<Vec<Model>>,
    cfg: RefCell<Config>,
}

fn text(s: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(s).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}

fn column(gap: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(gap).build()
}

/// A setting: what it is on the left, the control on the right.
fn row(name: &str, more: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let r = gtk::Box::builder().spacing(24).build();
    r.add_css_class("row");
    let words = column(3);
    words.set_hexpand(true);
    words.set_valign(gtk::Align::Center);
    let l = text(name, "name");
    l.set_mnemonic_widget(Some(control));
    words.append(&l);
    if !more.is_empty() {
        words.append(&text(more, "more"));
    }
    control.set_valign(gtk::Align::Center);
    control.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label(name)]);
    r.append(&words);
    r.append(control);
    r
}

fn button(label: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    b.add_css_class(class);
    b
}

/// Two to five answers side by side, one of them picked.
fn choice(options: &[(&str, &str)], now: &str, picked: impl Fn(&str) + 'static) -> gtk::Box {
    let b = gtk::Box::builder().build();
    b.add_css_class("choice");
    let picked = Rc::new(picked);
    let mut first: Option<gtk::ToggleButton> = None;
    let known = options.iter().any(|(v, _)| *v == now);
    let odd = [(now, now)];
    for (value, name) in options.iter().chain(if known { &[][..] } else { &odd[..] }) {
        let t = gtk::ToggleButton::builder().label(*name).active(*value == now).build();
        t.set_group(first.as_ref());
        let (value, picked) = (value.to_string(), picked.clone());
        t.connect_toggled(move |t| {
            if t.is_active() {
                picked(&value);
            }
        });
        b.append(&t);
        first.get_or_insert(t);
    }
    b
}

fn model_row(m: &Model, in_use: bool) -> gtk::Box {
    let r = gtk::Box::builder().spacing(16).build();
    let words = column(1);
    words.set_hexpand(true);
    words.append(&text(&m.name, "name"));
    words.append(&text(&m.id, "more"));
    r.append(&words);
    let side = column(1);
    side.set_valign(gtk::Align::Center);
    let mut facts = vec![if in_use { format!("{}, in use", price(m)) } else { price(m) }];
    facts.extend(learn::known_anywhere(&m.id).map(|k| format!("hit {} of {}", k.hits, k.of)));
    for f in facts {
        let l = text(&f, "more");
        l.set_wrap(false);
        l.set_xalign(1.0);
        side.append(&l);
    }
    r.append(&side);
    r
}

fn price(m: &Model) -> String {
    let d = |v: f64| if v >= 10.0 { format!("${v:.0}") } else { format!("${v:.2}") };
    match m.price {
        Some((0.0, 0.0)) => "free".into(),
        Some((i, o)) => format!("{} in, {} out", d(i), d(o)),
        None => "price varies".into(),
    }
}

impl Settings {
    fn open(app: &gtk::Application) {
        let display = gdk::Display::default().expect("a display");
        let user_css = gtk::CssProvider::new();
        for (css, priority) in [(include_str!("style.css"), 600), (CSS, 601)] {
            let p = gtk::CssProvider::new();
            p.load_from_string(css);
            gtk::style_context_add_provider_for_display(&display, &p, priority);
        }
        gtk::style_context_add_provider_for_display(&display, &user_css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
        user_css.load_from_string(&std::fs::read_to_string(config::style_path()).unwrap_or_default());

        let window = gtk::ApplicationWindow::builder().application(app).title("Swoop settings").icon_name("io.github.swoop.Swoop").default_width(780).default_height(640).build();
        window.add_css_class("swoop-settings");
        let eye = Eye::new();
        let pages = gtk::Stack::builder().vexpand(true).hhomogeneous(true).vhomogeneous(false).build();
        let note = text("", "note");
        note.set_hexpand(true);

        // The top of the window is the bar itself.
        let head = gtk::Box::builder().build();
        head.add_css_class("head");
        head.append(&eye.area);
        let tabs = gtk::Box::builder().spacing(2).hexpand(true).valign(gtk::Align::Center).build();
        tabs.set_margin_start(6);
        head.append(&tabs);
        let close = gtk::Button::builder().child(&crate::bar::close_icon()).tooltip_text("Close").valign(gtk::Align::Center).build();
        close.update_property(&[gtk::accessible::Property::Label("Close")]);
        close.add_css_class("plain");
        head.append(&close);
        window.set_titlebar(Some(&gtk::WindowHandle::builder().child(&head).build()));

        let foot = gtk::Box::builder().spacing(16).build();
        foot.add_css_class("foot");
        let file = button("Open config.toml", "plain");
        foot.append(&note);
        foot.append(&file);
        let body = column(0);
        body.append(&pages);
        body.append(&foot);
        window.set_child(Some(&body));

        let (cfg, broken) = match Config::load() {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(format!("{e:#}"))),
        };
        let me = Rc::new(Self { window, eye, pages, note, user_css, models: RefCell::new(vec![]), cfg: RefCell::new(cfg) });
        let w = me.window.clone();
        close.connect_clicked(move |_| w.close());
        let m = me.clone();
        file.connect_clicked(move |_| m.show_file(&config::config_path()));

        match broken {
            // Showing defaults here would look like the settings were gone.
            Some(e) => {
                tabs.set_visible(false);
                let title = text("Swoop settings", "name");
                title.set_hexpand(true);
                title.set_margin_start(10);
                head.insert_child_after(&title, Some(&tabs));
                let p = me.page("broken");
                p.append(&text("config.toml has a mistake in it", "title"));
                p.append(&text(&e, "command"));
                p.append(&text("Fix it in the file, then open the settings again.", ""));
                me.pages.set_visible_child_name("broken");
            }
            None => {
                type Build = fn(&Rc<Settings>, &gtk::Box);
                let all: [(&str, Build); 6] = [
                    ("Models", Self::models_page),
                    ("Look", Self::look_page),
                    ("Shortcuts", Self::shortcuts_page),
                    ("Safety", Self::safety_page),
                    ("Voice", Self::voice_page),
                    ("Key", Self::key_page),
                ];
                let mut first: Option<gtk::ToggleButton> = None;
                for (name, build) in all {
                    build(&me, &me.page(name));
                    let t = gtk::ToggleButton::builder().label(name).active(first.is_none()).build();
                    t.set_group(first.as_ref());
                    let m = me.clone();
                    t.connect_toggled(move |t| {
                        if t.is_active() {
                            m.say("");
                            m.pages.set_visible_child_name(name);
                        }
                    });
                    // A second click on the tab leads out of the model list.
                    let m = me.clone();
                    t.connect_clicked(move |_| m.pages.set_visible_child_name(name));
                    tabs.append(&t);
                    first.get_or_insert(t);
                }
                let start = if config::api_key().is_none() { "Key" } else { "Models" };
                let mut t = tabs.first_child();
                while let Some(w) = t {
                    if let Some(b) = w.downcast_ref::<gtk::ToggleButton>().filter(|b| b.label().as_deref() == Some(start)) {
                        b.set_active(true);
                    }
                    t = w.next_sibling();
                }
                me.load_models();
            }
        }

        // The eye watches the pointer.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let m = me.clone();
        motion.connect_motion(move |_, x, y| m.eye.look((x - 60.0) / 260.0, (y - 60.0) / 260.0));
        let m = me.clone();
        motion.connect_leave(move |_| m.eye.look(0.0, 0.0));
        me.window.add_controller(motion);
        let keys = gtk::EventControllerKey::new();
        let m = me.clone();
        keys.connect_key_pressed(move |_, k, _, state| {
            if state.contains(gdk::ModifierType::CONTROL_MASK) && matches!(k, gdk::Key::w | gdk::Key::q) {
                m.window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        me.window.add_controller(keys);
        me.window.present();
        // On a wide window the settings stay together in the middle.
        if let Some(s) = me.window.surface() {
            let body = body.clone();
            s.connect_layout(move |_, w, _| {
                let side = ((w - 860) / 2).max(0);
                if body.margin_start() != side {
                    let body = body.clone();
                    glib::idle_add_local_once(move || {
                        body.set_margin_start(side);
                        body.set_margin_end(side);
                    });
                }
            });
        }
    }

    /// A new page that scrolls when the window is too small for it.
    fn page(&self, name: &str) -> gtk::Box {
        let p = column(0);
        p.add_css_class("page");
        let s = gtk::ScrolledWindow::builder().child(&p).hscrollbar_policy(gtk::PolicyType::Never).build();
        self.pages.add_named(&s, Some(name));
        p
    }

    fn say(&self, s: &str) {
        self.note.remove_css_class("bad");
        self.note.set_label(s);
    }

    fn fail(&self, s: &str) {
        self.note.add_css_class("bad");
        self.note.set_label(s);
    }

    fn outcome(&self, r: anyhow::Result<()>, good: &str) -> bool {
        match r {
            Ok(()) => {
                self.eye.blink();
                self.say(good);
                true
            }
            Err(e) => {
                self.fail(&format!("Not saved. {e:#}"));
                false
            }
        }
    }

    fn set(&self, section: &str, name: &str, v: impl Into<toml_edit::Value>) -> bool {
        self.outcome(config::set(section, name, v), "Saved. It counts from the next task.")
    }

    fn show_file(&self, path: &std::path::Path) {
        if !path.exists() {
            let _ = std::fs::create_dir_all(config::config_dir()).and_then(|_| std::fs::write(path, ""));
        }
        let me = (self.note.clone(), path.display().to_string());
        // The app that opens it should pick its own renderer.
        let ctx = gdk::Display::default().expect("a display").app_launch_context();
        if std::env::var_os("SWOOP_SET_RENDERER").is_some() {
            ctx.unsetenv("GSK_RENDERER");
            ctx.unsetenv("SWOOP_SET_RENDERER");
        }
        if gio::AppInfo::launch_default_for_uri(&gio::File::for_path(path).uri(), Some(&ctx)).is_ok() {
            return;
        }
        gtk::FileLauncher::new(Some(&gio::File::for_path(path))).launch(Some(&self.window), gio::Cancellable::NONE, move |r| {
            if r.is_err() {
                me.0.set_label(&format!("No app opened it. The file is {}", me.1));
            }
        });
    }

    // ---- Controls that save themselves ----

    fn switch(self: &Rc<Self>, on: bool, section: &'static str, name: &'static str) -> gtk::Switch {
        let s = gtk::Switch::builder().active(on).build();
        let me = self.clone();
        s.connect_state_set(move |s, on| {
            if me.set(section, name, on) {
                return glib::Propagation::Proceed;
            }
            // Stay where the file is.
            s.set_active(!on);
            glib::Propagation::Stop
        });
        s
    }

    fn choose(self: &Rc<Self>, options: &[(&str, &str)], now: &str, section: &'static str, name: &'static str) -> gtk::Box {
        let me = self.clone();
        choice(options, now, move |v| {
            me.set(section, name, v);
        })
    }

    /// `save` gets the number once the user stops changing it.
    fn number(self: &Rc<Self>, now: f64, (low, high, step): (f64, f64, f64), digits: u32, save: impl Fn(&Settings, f64) + 'static) -> gtk::SpinButton {
        let s = gtk::SpinButton::with_range(low, high.max(now), step);
        s.set_digits(digits);
        s.set_value(now);
        s.set_width_chars(6);
        let wait: Rc<RefCell<Option<glib::SourceId>>> = Default::default();
        let (me, save) = (self.clone(), Rc::new(save));
        s.connect_value_changed(move |s| {
            if let Some(id) = wait.borrow_mut().take() {
                id.remove();
            }
            let (me, save, again, v) = (me.clone(), save.clone(), wait.clone(), s.value());
            *wait.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
                *again.borrow_mut() = None;
                save(&me, v);
            }));
        });
        // Scrolling the page must not change a number on the way.
        let c = s.observe_controllers();
        let wheel: Vec<gtk::EventController> = (0..c.n_items()).filter_map(|i| c.item(i).and_downcast()).filter(|c: &gtk::EventController| c.is::<gtk::EventControllerScroll>()).collect();
        wheel.iter().for_each(|w| s.remove_controller(w));
        s
    }

    // ---- Models ----

    fn models_page(self: &Rc<Self>, p: &gtk::Box) {
        let c = self.cfg.borrow().clone();
        const EFFORT: [(&str, &str); 5] = [("none", "None"), ("minimal", "Minimal"), ("low", "Low"), ("medium", "Medium"), ("high", "High")];
        p.append(&self.model("Does the work", "fast", &c.models.fast));
        p.append(&row("How much it thinks first", "None is the fastest", &self.choose(&EFFORT, &c.models.fast_effort, "models", "fast_effort")));
        p.append(&self.model("Steps in when that one is stuck or slow", "smart", &c.models.smart));
        p.append(&row("How much it thinks first", "", &self.choose(&EFFORT, &c.models.smart_effort, "models", "smart_effort")));
        let wait = self.number(c.speed.hedge_after_ms as f64 / 1000.0, (0.0, 20.0, 0.5), 1, |me, v| {
            me.set("speed", "hedge_after_ms", (v * 1000.0).round() as i64);
        });
        p.append(&row("Seconds before the second one steps in", "0 leaves a slow first model on its own", &wait));
        let size = c.speed.image_long_edge.to_string();
        let me = self.clone();
        let sizes = choice(&[("1024", "Small"), ("1280", "Normal"), ("1600", "Large"), ("1920", "Full HD")], &size, move |v| {
            me.set("speed", "image_long_edge", v.parse::<i64>().unwrap_or(1280));
        });
        p.append(&row("Screenshots", "Small is faster and cheaper, large keeps small text sharp", &sizes));
        let route = [("latency", "Quickest reply"), ("throughput", "Most output"), ("auto", "Up to OpenRouter")];
        p.append(&row("Which provider runs the model", "", &self.choose(&route, &c.speed.route, "speed", "route")));
        p.append(&row("Test new models once", "Eight pictures of buttons show how a model points on your screen, so its clicks can be corrected. It costs less than a cent", &self.switch(c.models.check, "models", "check")));
    }

    /// The button that shows a model and opens the list.
    fn model(self: &Rc<Self>, title: &str, which: &'static str, now: &str) -> gtk::Box {
        let b = gtk::Button::builder().hexpand(true).build();
        b.add_css_class("model");
        let inside = column(2);
        inside.set_valign(gtk::Align::Center);
        let (name, about) = (text(now, "name"), text("", "more"));
        inside.append(&name);
        inside.append(&about);
        b.set_child(Some(&inside));
        let id = Rc::new(RefCell::new(now.to_string()));
        let (me, i) = (self.clone(), id.clone());
        let fill = Rc::new(move || {
            let id = i.borrow().clone();
            let list = me.models.borrow();
            let m = list.iter().find(|m| m.id == id);
            name.set_label(m.map_or(&id, |m| &m.name));
            let mut parts = vec![];
            if let Some(m) = m {
                let paid = m.price.is_some_and(|p| p != (0.0, 0.0));
                parts.push(format!("{}, {}{}", m.id, price(m), if paid { " per million tokens" } else { "" }));
            } else if !list.is_empty() {
                parts.push("OpenRouter doesn't list this as a model that accepts images".into());
            }
            if let Some(k) = learn::known_anywhere(&id) {
                parts.push(format!("Hit {} of {} buttons in the quick test", k.hits, k.of));
            }
            about.set_label(&parts.join(". "));
            about.set_visible(!parts.is_empty());
        });
        fill();
        // Filled in again once the list has arrived.
        FILL.with_borrow_mut(|f| f.push(fill.clone()));
        let me = self.clone();
        b.connect_clicked(move |b| {
            let (m, id, fill, b) = (me.clone(), id.clone(), fill.clone(), b.clone());
            let now = id.borrow().clone();
            me.pick_model(&now, move |new| {
                if let Some(new) = new.filter(|new| m.set("models", which, *new)) {
                    *id.borrow_mut() = new.to_string();
                    fill();
                }
                b.grab_focus();
            });
        });
        let r = column(8);
        r.add_css_class("row");
        r.append(&text(title, "name"));
        r.append(&b);
        r
    }

    fn load_models(self: &Rc<Self>) {
        let (tx, rx) = async_channel::bounded(1);
        let cfg = self.cfg.borrow().clone();
        runtime().spawn(async move {
            let r = match Client::new(&cfg, &config::api_key().unwrap_or_default()) {
                Ok(c) => c.models().await,
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(r).await;
        });
        let me = self.clone();
        glib::spawn_future_local(async move {
            match rx.recv().await {
                Ok(Ok(list)) => {
                    *me.models.borrow_mut() = list;
                    FILL.with_borrow(|f| f.iter().for_each(|f| f()));
                }
                Ok(Err(e)) => log::warn!("list of models: {e}"),
                Err(_) => {}
            }
        });
    }

    fn pick_model(self: &Rc<Self>, now: &str, done: impl Fn(Option<&str>) + 'static) {
        if let Some(old) = self.pages.child_by_name("pick") {
            self.pages.remove(&old);
        }
        let done = Rc::new({
            let me = self.clone();
            move |id: Option<&str>| {
                me.pages.set_visible_child_name("Models");
                done(id);
            }
        });
        let page = column(0);
        page.add_css_class("pick");
        let top = gtk::Box::builder().spacing(10).build();
        let search = gtk::SearchEntry::builder().hexpand(true).placeholder_text("Search, or type vendor/model").build();
        let back = button("Back", "plain");
        top.append(&search);
        top.append(&back);
        page.append(&top);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Browse).activate_on_single_click(true).build();
        let mut models = self.models.borrow().clone();
        models.sort_by_key(|m| m.id != now);
        let empty = text(if models.is_empty() { "The list could not be loaded. You can still type a model's full name, like google/gemini-3.6-flash." } else { "No model by that name accepts images. Type the full vendor/model to use it anyway." }, "more");
        empty.set_margin_top(16);
        empty.set_margin_start(14);
        list.set_placeholder(Some(&empty));
        let shown: Rc<RefCell<Vec<String>>> = Default::default();
        // A row costs time to lay out and there are hundreds of models, so only the
        // first ones get one.
        const MOST: usize = 40;
        let (l, ids, now) = (list.clone(), shown.clone(), now.to_string());
        let fill = Rc::new(move |query: &str| {
            let q = query.trim();
            let words = q.to_lowercase();
            let fits = |m: &&Model| {
                let all = format!("{} {}", m.name, m.id).to_lowercase();
                words.split_whitespace().all(|w| all.contains(w))
            };
            l.remove_all();
            let mut new = vec![];
            for m in models.iter().filter(fits).take(MOST) {
                l.append(&model_row(m, m.id == now));
                new.push(m.id.clone());
            }
            // A full name that isn't in the list can be used as it is.
            let own = q.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()) && !q.contains(char::is_whitespace);
            if own && !models.iter().any(|m| m.id == q) {
                l.append(&text(&format!("Use {q}"), "name"));
                new.push(q.to_string());
            }
            let more = models.iter().filter(fits).count().saturating_sub(MOST);
            if more > 0 {
                let t = text(&format!("{more} more. Type a part of the name to find them"), "more");
                l.append(&gtk::ListBoxRow::builder().child(&t).selectable(false).activatable(false).focusable(false).build());
            }
            *ids.borrow_mut() = new;
            if !q.is_empty() {
                l.select_row(l.row_at_index(0).as_ref());
            }
        });
        fill("");
        let f = fill.clone();
        search.connect_search_changed(move |s| f(&s.text()));
        let l = list.clone();
        search.connect_activate(move |s| {
            // Enter can come before the search has caught up with the typing.
            fill(&s.text());
            if let Some(r) = l.row_at_index(0).filter(|r| r.is_activatable()) {
                r.activate();
            }
        });
        let d = done.clone();
        search.connect_stop_search(move |_| d(None));
        let d = done.clone();
        back.connect_clicked(move |_| d(None));
        list.connect_row_activated(move |_, r| {
            let id = shown.borrow().get(r.index() as usize).cloned();
            if id.is_some() {
                done(id.as_deref());
            }
        });
        let s = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        page.append(&s);
        self.pages.add_named(&page, Some("pick"));
        self.pages.set_visible_child_name("pick");
        search.grab_focus();
    }

    // ---- Look ----

    fn colours(&self) -> Colours {
        look::NAMES.map(|n| {
            let c = crate::eye::color(&self.window, &format!("swoop_{n}"), (0.0, 0.0, 0.0));
            let b = |v: f32| (v * 255.0).round() as u8;
            format!("#{:02x}{:02x}{:02x}", b(c.red()), b(c.green()), b(c.blue()))
        })
    }

    fn look_page(self: &Rc<Self>, p: &gtk::Box) {
        let now = self.colours();
        let themes: Vec<(String, Colours)> = THEMES.iter().map(|(n, c)| (n.to_string(), c.map(String::from))).collect();
        let yours = (!themes.iter().any(|(_, c)| *c == now)).then(|| ("Yours".to_string(), now.clone()));
        let grid = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(10).row_spacing(10).min_children_per_line(2).max_children_per_line(3).homogeneous(true).build();
        let mut first: Option<gtk::ToggleButton> = None;
        for (name, colours) in themes.into_iter().chain(yours) {
            let inside = column(8);
            inside.append(&small_bar(&colours));
            inside.append(&text(&name, "name"));
            let t = gtk::ToggleButton::builder().child(&inside).active(colours == now).build();
            t.add_css_class("theme");
            t.update_property(&[gtk::accessible::Property::Label(&name)]);
            t.set_group(first.as_ref());
            let me = self.clone();
            t.connect_toggled(move |t| {
                if t.is_active() && me.outcome(look::save(&colours), "Saved. The bar changes the next time it opens.") {
                    me.user_css.load_from_string(&std::fs::read_to_string(config::style_path()).unwrap_or_default());
                    me.eye.area.queue_draw();
                }
            });
            grid.insert(&t, -1);
            first.get_or_insert(t);
        }
        grid.set_margin_top(10);
        grid.set_margin_bottom(8);
        p.append(&grid);
        let b = button("Open style.css", "soft");
        let me = self.clone();
        b.connect_clicked(move |_| me.show_file(&config::style_path()));
        p.append(&row("Your own colours, fonts and sizes", "matugen and pywal can write this file too", &b));

        if crate::cursor::supported() {
            let on = self.cfg.borrow().screen.hide_cursor;
            p.append(&row("Hide my pointer while Swoop works", "It comes back when you move the mouse. GNOME needs Swoop's extension for this", &self.switch(on, "screen", "hide_cursor")));
        }

        let mut names = vec![];
        let list = gdk::Display::default().expect("a display").monitors();
        for m in (0..list.n_items()).filter_map(|i| list.item(i).and_downcast::<gdk::Monitor>()) {
            names.extend(m.connector().map(|c| c.to_string()));
        }
        let now = self.cfg.borrow().screen.output.clone();
        if names.len() > 1 || !now.is_empty() {
            let options: Vec<(&str, &str)> = std::iter::once(("", "The focused one")).chain(names.iter().map(|n| (n.as_str(), n.as_str()))).collect();
            p.append(&row("Monitor", "Where the bar opens and Swoop works", &self.choose(&options, &now, "screen", "output")));
        }
    }

    // ---- Shortcuts ----

    fn shortcuts_page(self: &Rc<Self>, p: &gtk::Box) {
        let gnome = desktop::detect() == "gnome" || std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("gnome"));
        match gnome.then(crate::shortcuts::Gnome::new).flatten() {
            Some(g) => self.gnome_shortcuts(p, Rc::new(g)),
            None => {
                let (words, lines) = crate::shortcuts::lines();
                p.append(&text(words, "lead"));
                let l = text(&lines, "command");
                l.set_selectable(true);
                l.set_focusable(false);
                p.append(&l);
                let b = button("Copy", "soft");
                b.set_halign(gtk::Align::Start);
                b.set_margin_top(12);
                b.set_margin_bottom(16);
                let me = self.clone();
                b.connect_clicked(move |b| {
                    b.clipboard().set_text(&lines);
                    me.say("Copied");
                });
                p.append(&b);
            }
        }
        if let Some(on) = crate::shortcuts::at_login() {
            let s = gtk::Switch::builder().active(on).build();
            let me = self.clone();
            s.connect_state_set(move |s, on| {
                if me.outcome(crate::shortcuts::set_at_login(on), if on { "Saved. Swoop will be ready when you log in." } else { "Saved. Swoop will start when you first use it." }) {
                    return glib::Propagation::Proceed;
                }
                s.set_active(!on);
                glib::Propagation::Stop
            });
            p.append(&row("Start at login", "Otherwise it starts the first time you use it", &s));
        }
    }

    fn gnome_shortcuts(self: &Rc<Self>, p: &gtk::Box, g: Rc<crate::shortcuts::Gnome>) {
        for (i, (name, more)) in [("Open and close the bar", "Super+Enter is usually free"), ("Talk", "Press it again when you're done, or just stop talking"), ("Stop", "Stops a task on the spot")].into_iter().enumerate() {
            let shown = move |g: &crate::shortcuts::Gnome| g.get(i).map_or("Set a shortcut".to_string(), |a| crate::shortcuts::pretty(&a));
            let b = button(&shown(&g), "keys");
            let waiting = Rc::new(Cell::new(false));
            let stop = {
                let (b, g, waiting) = (b.clone(), g.clone(), waiting.clone());
                Rc::new(move || {
                    waiting.set(false);
                    b.remove_css_class("waiting");
                    b.set_label(&shown(&g));
                })
            };
            let (me, w) = (self.clone(), waiting.clone());
            b.connect_clicked(move |b| {
                w.set(true);
                b.add_css_class("waiting");
                b.set_label("Press the keys");
                me.say("Esc cancels, Backspace removes it. Keys that GNOME uses itself won't work here.");
            });
            let (s, w) = (stop.clone(), waiting.clone());
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(move |_| {
                if w.get() {
                    s();
                }
            });
            b.add_controller(focus);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let (me, g) = (self.clone(), g.clone());
            keys.connect_key_pressed(move |_, key, code, state| {
                if !waiting.get() {
                    return glib::Propagation::Proceed;
                }
                use crate::shortcuts::Pressed::*;
                match crate::shortcuts::read(key, code, state) {
                    Partial => return glib::Propagation::Stop,
                    Cancel => me.say(""),
                    Remove => {
                        me.outcome(g.set(i, None), "Removed.");
                    }
                    Weak => {
                        me.fail("Add Super, Ctrl or Alt, or that key stops working everywhere else.");
                        return glib::Propagation::Stop;
                    }
                    Keys(a) => match g.taken(i, &a) {
                        Some(by) => {
                            me.fail(&format!("{} is taken by “{by}”. Press something else.", crate::shortcuts::pretty(&a)));
                            return glib::Propagation::Stop;
                        }
                        None => {
                            me.outcome(g.set(i, Some(&a)), "Saved. It works right away.");
                        }
                    },
                }
                stop();
                glib::Propagation::Stop
            });
            b.add_controller(keys);
            p.append(&row(name, more, &b));
        }
    }

    // ---- Safety ----

    fn safety_page(self: &Rc<Self>, p: &gtk::Box) {
        let c = self.cfg.borrow().clone();
        p.append(&row("Ask before buttons like Send, Delete and Pay", "", &self.switch(c.safety.confirm_risky, "safety", "confirm_risky")));
        p.append(&row("Shell commands", "", &self.choose(&[("ask", "Ask every time"), ("off", "Never run any")], &c.safety.shell, "safety", "shell")));
        let e = gtk::Entry::builder().text(c.safety.shell_allow.join(", ")).placeholder_text("playerctl, brightnessctl").width_chars(26).build();
        self.save_on_enter(&e, |me, t| {
            let list: Vec<&str> = t.split([',', ' ']).filter(|w| !w.is_empty()).collect();
            me.set("safety", "shell_allow", toml_edit::Array::from_iter(list))
        });
        p.append(&row("Programs that may run without asking", "", &e));
        p.append(&row("Pause when I move the mouse", "It carries on when you stop", &self.switch(c.safety.yield_to_mouse, "safety", "yield_to_mouse")));
        let n = self.number(c.safety.max_steps as f64, (1.0, 1000.0, 10.0), 0, |me, v| {
            me.set("safety", "max_steps", v as i64);
        });
        p.append(&row("Most steps in one task", "", &n));
        let n = self.number(c.safety.max_cost_usd, (0.01, 50.0, 0.1), 2, |me, v| {
            me.set("safety", "max_cost_usd", (v * 100.0).round() / 100.0);
        });
        p.append(&row("Most dollars in one task", "", &n));
        p.append(&row("Skip providers that collect data", "They may keep your screenshots or train on them", &self.switch(c.privacy.deny_data_collection, "privacy", "deny_data_collection")));
        p.append(&row("Only providers that keep nothing", "Stricter, and some models have no such provider", &self.switch(c.privacy.zero_data_retention, "privacy", "zero_data_retention")));
    }

    /// Saves on Enter and when the user moves on. `save` says whether it worked.
    fn save_on_enter(self: &Rc<Self>, e: &gtk::Entry, save: impl Fn(&Settings, &str) -> bool + 'static) {
        let saved = Rc::new(RefCell::new(e.text().to_string()));
        let me = self.clone();
        let go = Rc::new(move |t: String| {
            if *saved.borrow() != t && save(&me, t.trim()) {
                *saved.borrow_mut() = t;
            }
        });
        let g = go.clone();
        e.connect_activate(move |e| g(e.text().to_string()));
        let f = gtk::EventControllerFocus::new();
        let (g, weak) = (go, e.downgrade());
        f.connect_leave(move |_| {
            if let Some(e) = weak.upgrade() {
                g(e.text().to_string());
            }
        });
        e.add_controller(f);
    }

    // ---- Voice ----

    fn voice_page(self: &Rc<Self>, p: &gtk::Box) {
        let c = self.cfg.borrow().clone();
        let e = gtk::Entry::builder().text(&c.voice.language).placeholder_text("detect").width_chars(8).max_length(8).build();
        self.save_on_enter(&e, |me, t| me.set("voice", "language", t.to_lowercase()));
        p.append(&row("Language", "Two letters, such as en, de or es. Leave it empty to detect it", &e));
        let n = self.number(c.voice.end_silence_ms as f64 / 1000.0, (0.2, 5.0, 0.05), 2, |me, v| {
            me.set("voice", "end_silence_ms", (v * 1000.0).round() as i64);
        });
        p.append(&row("Seconds of quiet that end a sentence", "Raise it if Swoop cuts you off", &n));
        let e = gtk::Entry::builder().text(&c.voice.model).width_chars(32).build();
        self.save_on_enter(&e, |me, t| {
            if t.is_empty() {
                me.fail("Not saved. Voice needs a model.");
                return false;
            }
            me.set("voice", "model", t)
        });
        p.append(&row("Model that writes down what you say", "", &e));
    }

    // ---- Key ----

    fn key_page(self: &Rc<Self>, p: &gtk::Box) {
        let from_env = std::env::var("OPENROUTER_API_KEY").is_ok_and(|v| !v.trim().is_empty());
        let status = text("", "lead");
        p.append(&status);
        let line = gtk::Box::builder().spacing(10).build();
        let e = gtk::PasswordEntry::builder().hexpand(true).placeholder_text("sk-or-…").show_peek_icon(true).build();
        e.update_property(&[gtk::accessible::Property::Label("OpenRouter key")]);
        let b = button("Check and save", "strong");
        line.append(&e);
        line.append(&b);
        p.append(&line);
        let link = gtk::LinkButton::builder().uri("https://openrouter.ai/keys").label("Create a key at openrouter.ai/keys").halign(gtk::Align::Start).build();
        p.append(&link);
        p.append(&text("Put a small credit limit on it there. Only you can read the file it is saved in.", "more"));

        let me = self.clone();
        let s = status.clone();
        // None checks the key that is there, Some a new one.
        let check = Rc::new(move |new: Option<String>, field: Option<(gtk::PasswordEntry, gtk::Button)>| {
            let Some(key) = new.clone().or_else(config::api_key) else {
                s.set_label("Swoop needs an OpenRouter key to work.");
                return;
            };
            let (tx, rx) = async_channel::bounded(1);
            let cfg = Config::load().unwrap_or_default();
            runtime().spawn(async move {
                let r = match Client::new(&cfg, &key) {
                    Ok(c) => c.check_key().await,
                    Err(e) => Err(e.to_string()),
                };
                let _ = tx.send((key, r)).await;
            });
            let (me, s, is_new) = (me.clone(), s.clone(), new.is_some());
            glib::spawn_future_local(async move {
                let Ok((key, r)) = rx.recv().await else { return };
                if let Some((_, b)) = &field {
                    b.set_sensitive(true);
                }
                let left = |c: Option<f64>| c.map_or("It has no credit limit.".into(), |c| format!("${c:.2} left on its limit."));
                match r {
                    Ok(c) if !is_new => s.set_label(&format!("Your key works. {}", left(c))),
                    Ok(c) => {
                        if me.outcome(config::save_api_key(&key), "Saved.") {
                            s.set_label(&format!("Your key works. {}", left(c)));
                            if let Some((e, _)) = field {
                                e.set_text("");
                            }
                            if me.models.borrow().is_empty() {
                                me.load_models();
                            }
                        }
                    }
                    Err(e) if e.contains("rejected") && is_new => me.fail("Not saved. OpenRouter doesn't recognise that key."),
                    Err(e) if e.contains("rejected") => s.set_label("OpenRouter doesn't recognise the saved key any more. Paste a new one."),
                    Err(e) if is_new => me.fail(&format!("Not saved. {e}")),
                    Err(e) => s.set_label(&e),
                }
            });
        });
        if config::api_key().is_some() {
            status.set_label("Checking your key");
        }
        check(None, None);
        if from_env {
            line.set_visible(false);
            link.set_visible(false);
            p.append(&text("It comes from OPENROUTER_API_KEY in your environment, so change it there.", "more"));
        }
        let go = Rc::new(move |e: &gtk::PasswordEntry, b: &gtk::Button| {
            let t = e.text().trim().to_string();
            if !t.is_empty() && b.is_sensitive() {
                b.set_sensitive(false);
                check(Some(t), Some((e.clone(), b.clone())));
            }
        });
        let (g, b2) = (go.clone(), b.clone());
        e.connect_activate(move |e| g(e, &b2));
        b.connect_clicked(move |b| go(&e, b));
    }
}

thread_local! {
    /// What to refresh when the list of models arrives.
    static FILL: RefCell<Vec<Rc<dyn Fn()>>> = const { RefCell::new(vec![]) };
}

/// The bar in someone's colours, small.
fn small_bar(c: &Colours) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::builder().content_width(180).content_height(40).hexpand(true).build();
    let c: HashMap<&str, gdk::RGBA> = look::NAMES.iter().zip(c).map(|(n, c)| (*n, gdk::RGBA::parse(c.as_str()).unwrap_or(gdk::RGBA::BLACK))).collect();
    a.set_draw_func(move |_, cr, w, h| {
        let _ = draw_bar(cr, w as f64, h as f64, &c);
    });
    a
}

fn draw_bar(cr: &cairo::Context, w: f64, h: f64, c: &HashMap<&str, gdk::RGBA>) -> Result<(), cairo::Error> {
    let r = h / 2.0;
    cr.arc(r, r, r, PI / 2.0, PI * 1.5);
    cr.arc(w - 9.0, 9.0, 9.0, -PI / 2.0, 0.0);
    cr.arc(w - 9.0, h - 9.0, 9.0, 0.0, PI / 2.0);
    cr.close_path();
    crate::eye::set(cr, &c["bar"], 1.0);
    cr.fill_preserve()?;
    cr.clip();
    // The same marking as around the real eye, in the size of this one.
    let k = h / 58.0;
    cr.save()?;
    cr.scale(k, k);
    let (x, y) = (29.5, 26.5);
    crate::eye::brow(cr, x, y, 58.0);
    crate::eye::set(cr, &c["mask"], 1.0);
    cr.fill()?;
    crate::eye::set(cr, &c["ink"], 1.0);
    cr.arc(x, y, 12.6, 0.0, TAU);
    cr.fill_preserve()?;
    crate::eye::set(cr, &c["signal"], 1.0);
    cr.set_line_width(3.6);
    cr.stroke()?;
    crate::eye::set(cr, &c["text"], 0.95);
    cr.arc(x - 2.6, y - 3.4, 2.6, 0.0, TAU);
    cr.fill()?;
    cr.restore()?;
    // Something typed, and something quieter after it.
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_width(4.0);
    for (from, to, n) in [(0.36, 0.62, "text"), (0.69, 0.86, "quiet")] {
        crate::eye::set(cr, &c[n], 1.0);
        cr.move_to(w * from, r);
        cr.line_to(w * to, r);
        cr.stroke()?;
    }
    Ok(())
}
