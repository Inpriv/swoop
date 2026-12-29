//! Key names to Linux evdev key codes.

pub const SHIFT: u16 = 42;
pub const CTRL: u16 = 29;
pub const ALT: u16 = 56;
pub const SUPER: u16 = 125;
pub const ENTER: u16 = 28;
pub const TAB: u16 = 15;

/// (unshifted, shifted, evdev code) for a US layout.
pub const US: &[(char, char, u16)] = &[
    ('1', '!', 2), ('2', '@', 3), ('3', '#', 4), ('4', '$', 5), ('5', '%', 6), ('6', '^', 7),
    ('7', '&', 8), ('8', '*', 9), ('9', '(', 10), ('0', ')', 11), ('-', '_', 12), ('=', '+', 13),
    ('q', 'Q', 16), ('w', 'W', 17), ('e', 'E', 18), ('r', 'R', 19), ('t', 'T', 20), ('y', 'Y', 21),
    ('u', 'U', 22), ('i', 'I', 23), ('o', 'O', 24), ('p', 'P', 25), ('[', '{', 26), (']', '}', 27),
    ('a', 'A', 30), ('s', 'S', 31), ('d', 'D', 32), ('f', 'F', 33), ('g', 'G', 34), ('h', 'H', 35),
    ('j', 'J', 36), ('k', 'K', 37), ('l', 'L', 38), (';', ':', 39), ('\'', '"', 40), ('`', '~', 41),
    ('\\', '|', 43), ('z', 'Z', 44), ('x', 'X', 45), ('c', 'C', 46), ('v', 'V', 47), ('b', 'B', 48),
    ('n', 'N', 49), ('m', 'M', 50), (',', '<', 51), ('.', '>', 52), ('/', '?', 53), (' ', ' ', 57),
];

/// Named keys: (evdev code, XKB keysym name).
pub const NAMED: &[(u16, &str)] = &[
    (1, "Escape"), (14, "BackSpace"), (15, "Tab"), (28, "Return"), (29, "Control_L"),
    (42, "Shift_L"), (54, "Shift_R"), (56, "Alt_L"), (58, "Caps_Lock"), (59, "F1"), (60, "F2"),
    (61, "F3"), (62, "F4"), (63, "F5"), (64, "F6"), (65, "F7"), (66, "F8"), (67, "F9"),
    (68, "F10"), (87, "F11"), (88, "F12"), (97, "Control_R"), (99, "Print"), (102, "Home"),
    (103, "Up"), (104, "Prior"), (105, "Left"), (106, "Right"), (107, "End"), (108, "Down"),
    (109, "Next"), (110, "Insert"), (111, "Delete"), (113, "XF86AudioMute"),
    (114, "XF86AudioLowerVolume"), (115, "XF86AudioRaiseVolume"), (125, "Super_L"), (127, "Menu"),
    (163, "XF86AudioNext"), (164, "XF86AudioPlay"), (165, "XF86AudioPrev"),
];

pub fn us_char(c: char) -> Option<(u16, bool)> {
    US.iter().find_map(|&(a, b, k)| {
        if a == c {
            Some((k, false))
        } else if b == c {
            Some((k, true))
        } else {
            None
        }
    })
}

pub fn is_modifier(code: u16) -> bool {
    matches!(code, 29 | 97 | 42 | 54 | 56 | 100 | 125 | 126)
}

/// XKB real-modifier mask for a modifier key.
pub fn mod_mask(code: u16) -> u32 {
    match code {
        42 | 54 => 1,
        29 | 97 => 4,
        56 | 100 => 8,
        125 | 126 => 64,
        _ => 0,
    }
}

fn single(name: &str) -> Option<u16> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return us_char(c.to_ascii_lowercase()).map(|(k, _)| k);
    }
    let n = name.to_ascii_lowercase().replace(['_', '-'], "");
    Some(match n.as_str() {
        "ctrl" | "control" | "controll" | "lctrl" => CTRL,
        "shift" | "shiftl" | "lshift" => SHIFT,
        "alt" | "altl" | "option" | "lalt" => ALT,
        "super" | "superl" | "meta" | "win" | "cmd" | "command" | "windows" | "mod4" | "logo" => SUPER,
        "enter" | "return" | "kpenter" => ENTER,
        "esc" | "escape" => 1,
        "tab" => TAB,
        "space" | "spacebar" => 57,
        "backspace" | "back" => 14,
        "delete" | "del" => 111,
        "insert" | "ins" => 110,
        "home" => 102,
        "end" => 107,
        "pageup" | "pgup" | "prior" => 104,
        "pagedown" | "pgdn" | "pgdown" | "next" => 109,
        "up" | "arrowup" | "uparrow" => 103,
        "down" | "arrowdown" | "downarrow" => 108,
        "left" | "arrowleft" | "leftarrow" => 105,
        "right" | "arrowright" | "rightarrow" => 106,
        "print" | "printscreen" | "prtsc" | "sysrq" => 99,
        "menu" | "contextmenu" => 127,
        "capslock" => 58,
        "plus" => 13,
        "minus" => 12,
        "comma" => 51,
        "period" | "dot" => 52,
        "slash" => 53,
        "volumeup" | "xf86audioraisevolume" => 115,
        "volumedown" | "xf86audiolowervolume" => 114,
        "mute" | "volumemute" | "xf86audiomute" => 113,
        "playpause" | "xf86audioplay" => 164,
        _ => {
            let f: u16 = n.strip_prefix('f')?.parse().ok()?;
            match f {
                1..=10 => 58 + f,
                11 => 87,
                12 => 88,
                _ => return None,
            }
        }
    })
}

/// Parses `ctrl+shift+t` into codes, modifiers first.
pub fn parse_combo(s: &str) -> Option<Vec<u16>> {
    let s = s.trim();
    if s == "+" {
        return Some(vec![SHIFT, 13]);
    }
    let mut out = Vec::new();
    // "ctrl++" means ctrl and the plus key.
    let (body, plus) = match s.strip_suffix("++") {
        Some(b) => (b, true),
        None => (s, false),
    };
    for part in body.split('+') {
        let part = part.trim();
        out.push(single(part)?);
        // "ctrl+?" needs shift even though the model did not say so.
        if let Some((_, true)) = part.chars().next().filter(|c| !c.is_alphabetic() && part.len() == c.len_utf8()).and_then(us_char) {
            out.insert(0, SHIFT);
        }
    }
    if plus {
        out.push(13);
    }
    out.sort_by_key(|k| !is_modifier(*k));
    out.dedup();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        assert_eq!(parse_combo("ctrl+shift+t").unwrap(), vec![29, 42, 20]);
        assert_eq!(parse_combo("Enter").unwrap(), vec![28]);
        assert_eq!(parse_combo("alt+F4").unwrap(), vec![56, 62]);
        assert_eq!(parse_combo("ctrl++").unwrap(), vec![29, 13]);
        assert_eq!(parse_combo("Page_Down").unwrap(), vec![109]);
        assert_eq!(parse_combo("?").unwrap(), vec![42, 53]);
        assert_eq!(parse_combo("F11").unwrap(), vec![87]);
        assert!(parse_combo("banana").is_none());
        assert!(parse_combo("é").is_none());
    }
}
