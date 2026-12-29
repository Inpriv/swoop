//! Finds out which key makes which character on the user's keyboard layout.

use super::dl::c_functions;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::null;

type P = *mut c_void;
c_functions!(Xkb, c"libxkbcommon.so.0", {
    xkb_context_new: fn(c_int) -> P;
    xkb_context_unref: fn(P);
    xkb_keymap_new_from_names: fn(P, *const Names, c_int) -> P;
    xkb_keymap_unref: fn(P);
    xkb_keymap_min_keycode: fn(P) -> u32;
    xkb_keymap_max_keycode: fn(P) -> u32;
    xkb_keymap_num_levels_for_key: fn(P, u32, u32) -> u32;
    xkb_keymap_key_get_syms_by_level: fn(P, u32, u32, u32, *mut *const u32) -> c_int;
    xkb_keysym_to_utf32: fn(u32) -> u32;
});

#[repr(C)]
struct Names {
    rules: *const c_char,
    model: *const c_char,
    layout: *const c_char,
    variant: *const c_char,
    options: *const c_char,
}

/// A key, and whether it needs Shift and AltGr.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub code: u16,
    pub shift: bool,
    pub altgr: bool,
}

pub struct Keymap {
    pub keys: HashMap<char, Key>,
    /// The key that acts as AltGr.
    pub altgr: u16,
}

impl Keymap {
    /// The layout in use now, from GNOME's settings.
    pub fn current() -> Result<Self> {
        let get = |k: &str| {
            let o = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.input-sources", k]).output();
            o.ok().filter(|o| o.status.success()).map_or(String::new(), |o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let source = first_source(&get("mru-sources")).or_else(|| first_source(&get("sources")));
        // Input methods such as Pinyin sit on a US layout.
        let id = source.filter(|s| s.0 == "xkb").map_or("us".to_string(), |s| s.1);
        let (layout, variant) = id.split_once('+').unwrap_or((&id, ""));
        Self::build(layout, variant, &strings(&get("xkb-options")).join(","))
    }

    pub fn build(layout: &str, variant: &str, options: &str) -> Result<Self> {
        let x = Xkb::load()?;
        let (l, v, o) = (CString::new(layout)?, CString::new(variant)?, CString::new(options)?);
        let names = Names { rules: null(), model: null(), layout: l.as_ptr(), variant: v.as_ptr(), options: o.as_ptr() };
        let mut keys: HashMap<char, Key> = HashMap::new();
        let mut altgr = 100;
        // SAFETY: plain calls into libxkbcommon with valid pointers; `syms` points
        // into the keymap, which outlives the loop.
        unsafe {
            let ctx = (x.xkb_context_new)(0);
            let map = (x.xkb_keymap_new_from_names)(ctx, &names, 0);
            (x.xkb_context_unref)(ctx);
            if map.is_null() {
                bail!("the keyboard layout \"{layout}\" is not installed");
            }
            for level in 0..4 {
                for kc in (x.xkb_keymap_min_keycode)(map).max(9)..=(x.xkb_keymap_max_keycode)(map).min(255) {
                    if level >= (x.xkb_keymap_num_levels_for_key)(map, kc, 0) {
                        continue;
                    }
                    let mut syms: *const u32 = null();
                    if (x.xkb_keymap_key_get_syms_by_level)(map, kc, 0, level, &mut syms) != 1 {
                        continue;
                    }
                    let (sym, code) = (*syms, (kc - 8) as u16);
                    const LEVEL3: u32 = 0xfe03;
                    if sym == LEVEL3 && level == 0 {
                        altgr = code;
                    }
                    // The number pad depends on Num Lock.
                    if (0xff80..=0xffbf).contains(&sym) {
                        continue;
                    }
                    if let Some(c) = char::from_u32((x.xkb_keysym_to_utf32)(sym)).filter(|c| !c.is_control()) {
                        keys.entry(c).or_insert(Key { code, shift: level & 1 == 1, altgr: level & 2 == 2 });
                    }
                }
            }
            (x.xkb_keymap_unref)(map);
        }
        Ok(Self { keys, altgr })
    }
}

/// `[('xkb', 'pl'), ('xkb', 'us')]` gives `("xkb", "pl")`.
fn first_source(s: &str) -> Option<(String, String)> {
    let mut v = strings(s).into_iter();
    Some((v.next()?, v.next()?))
}

fn strings(s: &str) -> Vec<String> {
    s.split('\'').skip(1).step_by(2).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings() {
        assert_eq!(first_source("[('xkb', 'pl'), ('xkb', 'us')]\n"), Some(("xkb".into(), "pl".into())));
        assert_eq!(first_source("@a(ss) []\n"), None);
        assert_eq!(strings("['caps:escape', 'lv3:ralt_switch']").join(","), "caps:escape,lv3:ralt_switch");
        assert!(strings("@as []").is_empty());
    }

    #[test]
    fn layouts() {
        // Skipped where the library or its data is not installed.
        let Ok(us) = Keymap::build("us", "", "") else { return };
        assert_eq!(us.keys[&'a'], Key { code: 30, shift: false, altgr: false });
        assert_eq!(us.keys[&'A'], Key { code: 30, shift: true, altgr: false });
        assert_eq!(us.keys[&'1'].code, 2);
        assert!(!us.keys.contains_key(&'ą'));
        let pl = Keymap::build("pl", "", "").unwrap();
        assert_eq!(pl.keys[&'ą'], Key { code: 30, shift: false, altgr: true });
        assert_eq!(pl.keys[&'Ą'], Key { code: 30, shift: true, altgr: true });
        assert_eq!(pl.altgr, 100);
        let de = Keymap::build("de", "", "").unwrap();
        assert_eq!(de.keys[&'z'].code, 21);
        assert!(de.keys[&'@'].altgr);
        let ru = Keymap::build("ru", "", "").unwrap();
        assert!(ru.keys.contains_key(&'ж') && !ru.keys.contains_key(&'a'));
    }
}
