//! Keyboard shortcuts: set directly on GNOME, shown as lines to paste elsewhere.

use anyhow::{bail, Context, Result};
use gtk::{gdk, gio, glib, prelude::*};
use std::process::{Command, Stdio};

const MEDIA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const FOLDER: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/";
/// Name in GNOME's own settings, the path we use, and the command.
const OURS: [(&str, &str, &str); 3] = [("Swoop", "swoop", "swoop"), ("Talk to Swoop", "swoop-voice", "swoop voice"), ("Stop Swoop", "swoop-stop", "swoop stop")];

pub enum Pressed {
    /// Only Ctrl, Super and the like so far.
    Partial,
    Cancel,
    Remove,
    /// A plain letter, which would then be gone from typing.
    Weak,
    Keys(String),
}

pub fn read(key: gdk::Key, code: u32, state: gdk::ModifierType) -> Pressed {
    use gdk::ModifierType as M;
    let mods = state & (M::SHIFT_MASK | M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK);
    // Shift+2 should read as that, not as Shift+@.
    let base = gdk::Display::default().and_then(|d| d.translate_key(code, M::empty(), 0)).map_or(key, |t| t.0).to_lower();
    match base {
        gdk::Key::Escape if mods.is_empty() => return Pressed::Cancel,
        gdk::Key::BackSpace if mods.is_empty() => return Pressed::Remove,
        _ => {}
    }
    if !gtk::accelerator_valid(base, mods) || base.name().is_some_and(|n| n.starts_with("ISO_") || n.ends_with("_Lock")) {
        return Pressed::Partial;
    }
    let function = base.name().is_some_and(|n| n.starts_with("XF86") || (n.starts_with('F') && n.len() > 1));
    if (mods & !M::SHIFT_MASK).is_empty() && !function {
        return Pressed::Weak;
    }
    Pressed::Keys(gtk::accelerator_name(base, mods).to_string())
}

/// "Super+Enter" for "<Super>Return".
pub fn pretty(accel: &str) -> String {
    match gtk::accelerator_parse(accel) {
        Some((k, m)) => gtk::accelerator_get_label(k, m).replace("Return", "Enter"),
        None => accel.into(),
    }
}

pub struct Gnome {
    list: gio::Settings,
}

impl Gnome {
    pub fn new() -> Option<Self> {
        let all = gio::SettingsSchemaSource::default()?;
        all.lookup(CUSTOM, true)?;
        all.lookup(MEDIA, true)?.has_key("custom-keybindings").then(|| Self { list: gio::Settings::new(MEDIA) })
    }

    fn paths(&self) -> Vec<String> {
        self.list.strv("custom-keybindings").iter().map(|s| s.to_string()).collect()
    }

    fn at(path: &str) -> gio::Settings {
        gio::Settings::with_path(CUSTOM, path)
    }

    /// The entry for one of our commands, whoever made it.
    fn find(&self, i: usize) -> Option<String> {
        self.paths().into_iter().find(|p| {
            let c = Self::at(p).string("command");
            let c = c.trim().strip_prefix("/usr/bin/").unwrap_or(c.trim());
            c == OURS[i].2 || (i == 0 && c == "swoop toggle")
        })
    }

    pub fn get(&self, i: usize) -> Option<String> {
        self.find(i).map(|p| Self::at(&p).string("binding").to_string()).filter(|b| !b.is_empty())
    }

    pub fn set(&self, i: usize, accel: Option<&str>) -> Result<()> {
        let (name, folder, command) = OURS[i];
        let found = self.find(i);
        let mut paths = self.paths();
        let path = found.clone().unwrap_or_else(|| format!("{FOLDER}{folder}/"));
        let s = Self::at(&path);
        match accel {
            Some(a) => {
                if found.is_none() {
                    s.set_string("name", name).context("GNOME refused the shortcut")?;
                    s.set_string("command", command).context("GNOME refused the shortcut")?;
                    if !paths.contains(&path) {
                        paths.push(path);
                    }
                }
                s.set_string("binding", a).context("GNOME refused the shortcut")?;
            }
            None => {
                paths.retain(|p| *p != path);
                for k in ["name", "command", "binding"] {
                    s.reset(k);
                }
            }
        }
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        self.list.set_strv("custom-keybindings", refs).context("GNOME refused the shortcut")?;
        gio::Settings::sync();
        Ok(())
    }

    /// What else these keys do, if anything.
    pub fn taken(&self, i: usize, accel: &str) -> Option<String> {
        let want = gtk::accelerator_parse(accel)?;
        let same = |a: &str| gtk::accelerator_parse(a).is_some_and(|(k, m)| (k.to_lower(), m) == (want.0.to_lower(), want.1));
        let own = self.find(i);
        for p in self.paths().into_iter().filter(|p| Some(p) != own.as_ref()) {
            let s = Self::at(&p);
            if same(&s.string("binding")) {
                return Some(s.string("name").to_string());
            }
        }
        let all = gio::SettingsSchemaSource::default()?;
        for id in ["org.gnome.desktop.wm.keybindings", "org.gnome.shell.keybindings", "org.gnome.mutter.keybindings", "org.gnome.mutter.wayland.keybindings", MEDIA] {
            let Some(schema) = all.lookup(id, true) else { continue };
            let s = gio::Settings::new(id);
            for k in schema.list_keys() {
                let v = s.value(&k);
                if k != "custom-keybindings" && v.type_() == glib::VariantTy::STRING_ARRAY && v.get::<Vec<String>>().is_some_and(|v| v.iter().any(|a| same(a))) {
                    let name = schema.key(&k).summary().filter(|s| !s.is_empty()).map(|s| s.to_string());
                    return Some(name.unwrap_or_else(|| k.replace('-', " ")));
                }
            }
        }
        None
    }
}

/// What to put where, for desktops that keep shortcuts in a file.
pub fn lines() -> (&'static str, String) {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    if set("HYPRLAND_INSTANCE_SIGNATURE") {
        let dir = config_home().join("hypr");
        if dir.join("hyprland.lua").exists() {
            let l = |k: &str, c: &str| format!("hl.bind(\"SUPER + {k}\", hl.dsp.exec_cmd(\"{c}\"))");
            return ("Add these to ~/.config/hypr/hyprland.lua:", [l("SPACE", "swoop"), l("SHIFT + SPACE", "swoop voice"), l("Escape", "swoop stop")].join("\n"));
        }
        return ("Add these to ~/.config/hypr/hyprland.conf:", "bind = SUPER, SPACE, exec, swoop\nbind = SUPER SHIFT, SPACE, exec, swoop voice\nbind = SUPER, Escape, exec, swoop stop".into());
    }
    if set("NIRI_SOCKET") {
        return ("Add these inside binds { } in ~/.config/niri/config.kdl:", "Mod+Space { spawn \"swoop\"; }\nMod+Shift+Space { spawn \"swoop\" \"voice\"; }\nMod+Escape { spawn \"swoop\" \"stop\"; }".into());
    }
    if set("SWAYSOCK") || set("I3SOCK") {
        let sway = "bindsym $mod+space exec swoop\nbindsym $mod+Shift+space exec swoop voice\nbindsym $mod+Escape exec swoop stop";
        return (if set("SWAYSOCK") { "Add these to ~/.config/sway/config, then reload Sway:" } else { "Add these to ~/.config/i3/config, then reload i3:" }, sway.into());
    }
    let commands = "swoop\nswoop voice\nswoop stop".to_string();
    if desktop.contains("kde") {
        return ("In System Settings, open Keyboard, then Shortcuts. Choose Add New, then Command, once for each of these:", commands);
    }
    ("Bind these commands to keys in your desktop's keyboard settings. They open the bar, listen, and stop:", commands)
}

fn config_home() -> std::path::PathBuf {
    swoop_core::config::config_dir().parent().map(Into::into).unwrap_or_default()
}

fn systemctl(args: &[&str]) -> Option<std::process::Output> {
    Command::new("systemctl").arg("--user").args(args).stdin(Stdio::null()).output().ok()
}

/// Whether Swoop starts at login. None where the session doesn't start user services.
pub fn at_login() -> Option<bool> {
    if !systemctl(&["is-active", "graphical-session.target"])?.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&systemctl(&["is-enabled", "swoop.service"])?.stdout).trim() {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

pub fn set_at_login(on: bool) -> Result<()> {
    let r = systemctl(&[if on { "enable" } else { "disable" }, "swoop.service"]).context("systemctl did not start")?;
    if !r.status.success() {
        bail!("{}", String::from_utf8_lossy(&r.stderr).trim());
    }
    Ok(())
}
