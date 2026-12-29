//! The colour themes, and changing the colours in someone's `style.css` without
//! disturbing the rest of it.

use crate::config::{config_dir, style_path};
use anyhow::{Context, Result};

/// The names behind `@define-color swoop_…`, in the order palettes list them.
pub const NAMES: [&str; 7] = ["bar", "mask", "text", "quiet", "signal", "ink", "card"];

pub type Colours = [String; 7];

pub const THEMES: [(&str, [&str; 7]); 5] = [
    ("Swoop", ["#36434f", "#212a33", "#f1f4f6", "#aebac5", "#ffc629", "#1d252d", "#edf1f4"]),
    ("Catppuccin", ["#313244", "#181825", "#cdd6f4", "#a6adc8", "#f9e2af", "#11111b", "#cdd6f4"]),
    ("Gruvbox", ["#3c3836", "#1d2021", "#ebdbb2", "#bdae93", "#fe8019", "#1d2021", "#ebdbb2"]),
    ("Nord", ["#3b4252", "#242933", "#eceff4", "#b6c1d2", "#88c0d0", "#242933", "#eceff4"]),
    ("Rosé Pine", ["#403053", "#191724", "#f4ede8", "#b9afd0", "#eb6f92", "#191724", "#f4ede8"]),
];

/// Writes these colours into the user's `style.css`.
pub fn save(colours: &Colours) -> Result<()> {
    let path = style_path();
    let css = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    std::fs::create_dir_all(config_dir())?;
    std::fs::write(&path, recolour(&css, colours)).with_context(|| format!("writing {}", path.display()))
}

fn recolour(css: &str, colours: &Colours) -> String {
    let mut out = css.to_string();
    let mut missing = String::new();
    for (name, colour) in NAMES.iter().zip(colours) {
        let mut found = false;
        let mut from = 0;
        while let Some(at) = out[from..].find("@define-color").map(|i| i + from) {
            let start = at + "@define-color".len();
            let end = out[start..].find(';').map_or(out.len(), |i| i + start);
            let mut words = out[start..end].split_whitespace();
            from = end;
            if words.next() == Some(&format!("swoop_{name}")) {
                let new = format!(" swoop_{name} {colour}");
                out.replace_range(start..end, &new);
                from = start + new.len();
                found = true;
            }
        }
        if !found {
            missing += &format!("@define-color swoop_{name} {colour};\n");
        }
    }
    // At the end, because a later colour wins and an @import has to stay first.
    if !missing.is_empty() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out += &missing;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recolours_only_the_colours() {
        let nord = THEMES[3].1.map(String::from);
        let fresh = recolour("", &nord);
        assert_eq!(fresh.lines().count(), 7);
        assert!(fresh.starts_with("@define-color swoop_bar #3b4252;\n"));
        assert_eq!(recolour(&fresh, &THEMES[0].1.map(String::from)).lines().count(), 7);
        let mine = "@import 'x.css';\n/* mine */\n@define-color swoop_signal  red;\n@define-color other #111;\n.swoop .bar { font-size: 18px; }";
        let new = recolour(mine, &nord);
        assert!(new.starts_with("@import 'x.css';\n/* mine */\n@define-color swoop_signal #88c0d0;\n@define-color other #111;\n.swoop .bar { font-size: 18px; }\n@define-color swoop_bar"), "{new}");
        // The file as it is shipped has the first theme's colours.
        let shipped = include_str!("../../app/src/style.css");
        assert_eq!(recolour(shipped, &THEMES[0].1.map(String::from)), shipped);
    }
}
