//! `swoopd`: the bar, the on-screen pointer, and the engine behind them.
//! Stays in the background so opening the bar takes one frame.

mod bar;
mod cursor;
mod eye;
mod place;
mod pointer;
mod prompt;
mod settings;
mod shortcuts;

use gtk::{gio, glib, prelude::*};
use std::os::unix::net::UnixStream;
use swoop_core::engine::{self, Ui};
use swoop_core::ipc::{self, Command};
use swoop_core::voice::VoiceEvent;

pub enum Msg {
    Ui(Ui),
    Ipc(Command, UnixStream),
    Voice(VoiceEvent),
    KeyChecked(String, Result<(), String>),
}

fn main() -> glib::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let settings = std::env::args().nth(1).as_deref() == Some("settings");
    if let Some(a) = std::env::args().nth(1).filter(|_| !settings) {
        println!("swoopd {}. Runs in the background; control it with `swoop`.", swoop_core::VERSION);
        return if matches!(a.as_str(), "-V" | "--version" | "-h" | "--help") { glib::ExitCode::SUCCESS } else { glib::ExitCode::FAILURE };
    }
    // GNOME lets only X11 windows float above the others, so be one there.
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if !settings && swoop_core::desktop::detect() == "gnome" && set("DISPLAY") && !set("GDK_BACKEND") {
        std::env::set_var("GDK_BACKEND", "x11");
        std::env::set_var("SWOOP_SET_BACKEND", "1");
    }
    // The bar is small and mostly still. Drawing it on the CPU starts faster and
    // uses far less memory than waking up a GPU pipeline for it. (On X11 this
    // renderer loses a few shadow pixels, so GTK chooses there.)
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var("GDK_BACKEND").as_deref() != Ok("x11");
    if wayland && std::env::var_os("GSK_RENDERER").is_none() {
        std::env::set_var("GSK_RENDERER", "cairo");
        std::env::set_var("SWOOP_SET_RENDERER", "1");
    }
    if settings {
        return settings::run();
    }
    if let Err(e) = gtk::init() {
        eprintln!("swoopd: no graphical session ({e})");
        return glib::ExitCode::FAILURE;
    }
    if !place::supported() {
        eprintln!(
            "swoopd: nothing can float above other windows here. Hyprland, Sway, niri, KDE Plasma and X11 \
             sessions work, and so does GNOME with Xwayland (xorg-xwayland) installed."
        );
        return glib::ExitCode::FAILURE;
    }

    let (tx, rx) = async_channel::unbounded::<Msg>();
    let t = tx.clone();
    if let Err(e) = ipc::serve(move |c, s| {
        if c != Command::Ping {
            let _ = t.send_blocking(Msg::Ipc(c, s));
        }
    }) {
        eprintln!("swoopd: {e:#}");
        return glib::ExitCode::FAILURE;
    }
    let t = tx.clone();
    let engine = engine::start(move |u| {
        let _ = t.send_blocking(Msg::Ui(u));
    });

    let app = gtk::Application::builder().application_id("io.github.swoop.Swoop").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    let engine = std::rc::Rc::new(engine);
    app.connect_activate(move |app| {
        let bar = bar::Bar::new(app, engine.clone(), tx.clone());
        let rx = rx.clone();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                bar.handle(m);
            }
        });
    });
    let hold = app.hold();
    let code = app.run_with_args::<&str>(&[]);
    drop(hold);
    ipc::close();
    code
}
