//! Commands typed into the bar with a slash in front, such as `/fix`.

/// One command, as the list in the bar shows it.
#[derive(Debug, PartialEq)]
pub struct Slash {
    pub name: &'static str,
    /// What to write after it. In angle brackets when it can't be left out.
    pub hint: &'static str,
    pub about: &'static str,
    /// Offered before a task, and while one is running.
    pub idle: bool,
    pub working: bool,
}

const fn slash(name: &'static str, hint: &'static str, about: &'static str, idle: bool, working: bool) -> Slash {
    Slash { name, hint, about, idle, working }
}

pub const ALL: [Slash; 9] = [
    slash("fix", "what", "find what's wrong on the screen and fix it", true, true),
    slash("run", "<command>", "run a shell command and say what came of it", true, true),
    slash("stop", "", "stop the task", false, true),
    slash("undo", "", "take back what the last task changed", true, false),
    slash("last", "", "show the latest tasks", true, false),
    slash("clear", "", "start fresh, without the earlier tasks in mind", true, false),
    slash("voice", "", "talk instead of typing", true, false),
    slash("settings", "", "models, themes, shortcuts and limits", true, false),
    slash("help", "", "show all commands and keys", true, false),
];

impl Slash {
    pub fn takes_text(&self) -> bool {
        !self.hint.is_empty()
    }
    pub fn needs_text(&self) -> bool {
        self.hint.starts_with('<')
    }
    pub fn fits(&self, working: bool) -> bool {
        if working { self.working } else { self.idle }
    }
}

/// Finds the half-written command at the cursor. Gives where it starts and ends, in
/// characters, and the letters between the slash and the cursor. Only the first
/// word of a line counts, so a path in the middle of a sentence is left alone.
pub fn at_cursor(text: &str, cursor: usize) -> Option<(usize, usize, String)> {
    let all: Vec<char> = text.chars().collect();
    let cursor = cursor.min(all.len());
    let line = all[..cursor].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let start = line + all[line..cursor].iter().take_while(|c| c.is_whitespace()).count();
    let typed = all[start..cursor].strip_prefix(&['/'])?;
    if !typed.iter().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let rest = all[cursor..].iter().take_while(|c| !c.is_whitespace());
    if !rest.clone().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some((start, cursor + rest.count(), typed.iter().collect::<String>().to_lowercase()))
}

/// The commands that start with these letters.
pub fn matching(typed: &str, working: bool) -> Vec<&'static Slash> {
    ALL.iter().filter(|c| c.fits(working) && c.name.starts_with(typed)).collect()
}

/// Splits what was entered into a command and the text that goes with it. The
/// command may also stand on a later line, below what it is about.
pub fn parse(text: &str) -> Option<(&'static Slash, String)> {
    let mut found = None;
    let mut rest: Vec<&str> = vec![];
    for l in text.trim().lines() {
        let (word, after) = l.trim().split_once(char::is_whitespace).unwrap_or((l.trim(), ""));
        let c = word.strip_prefix('/').and_then(|w| ALL.iter().find(|c| c.name.eq_ignore_ascii_case(w)));
        match c {
            Some(c) if found.is_none() => {
                found = Some(c);
                rest.push(after.trim());
            }
            _ => rest.push(l),
        }
    }
    found.map(|c| (c, rest.join("\n").trim().to_string()))
}

/// A lone word with a slash in front that isn't a command, most likely a typo.
pub fn unknown(text: &str) -> bool {
    let word = text.trim().strip_prefix('/').unwrap_or_default();
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphabetic()) && parse(text).is_none()
}

/// What the model reads in place of a command. None for text without one.
pub fn expand(text: &str) -> Option<String> {
    let (c, rest) = parse(text)?;
    match c.name {
        "fix" => {
            let what = if rest.is_empty() { String::new() } else { format!("\nThe user says about it: {rest}") };
            Some(format!(
                "Fix what is wrong on the screen.{what}\n\
                 Look for an error message, a failed command, a warning, or a mistake in the text or code the user is working on, in the window they were using. \
                 Find the cause and fix that, change nothing else, and check that it worked. \
                 If nothing looks wrong, change nothing and ask what to fix."
            ))
        }
        "run" if !rest.is_empty() => Some(format!(
            "Run exactly this shell command, once, with `run`:\n{rest}\nThen say in one or two sentences what came of it. If it fails, say why and don't try another one."
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_word_at_the_cursor() {
        assert_eq!(at_cursor("/", 1), Some((0, 1, "".into())));
        assert_eq!(at_cursor("/Fi", 3), Some((0, 3, "fi".into())));
        assert_eq!(at_cursor("/fix", 2), Some((0, 4, "f".into())), "the whole word gets replaced");
        assert_eq!(at_cursor("größer\n  /ru\nmore", 12), Some((9, 12, "ru".into())), "a later line, counted in characters");
        for (t, at) in [("open /etc", 9), ("/etc/hosts", 10), ("/etc/hosts", 4), ("/fix ", 5), ("/fix", 0), ("", 0), ("1/2", 3)] {
            assert_eq!(at_cursor(t, at), None, "{t} at {at}");
        }
    }

    #[test]
    fn filters_and_parses() {
        let names = |t, w| matching(t, w).iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(names("s", false), ["settings"]);
        assert_eq!(names("", true), ["fix", "run", "stop"]);
        assert!(names("etc", false).is_empty());
        let p = |t| parse(t).map(|(c, r)| (c.name, r));
        assert_eq!(p("/Fix the build"), Some(("fix", "the build".into())));
        assert_eq!(p("error: no such file\n/fix\nplease"), Some(("fix", "error: no such file\n\nplease".into())));
        assert_eq!(p("/run ls /fix"), Some(("run", "ls /fix".into())));
        assert_eq!(p("open /fix"), None);
        assert_eq!(p("/fixes"), None);
        assert!(unknown("/hlep") && !unknown("/help") && !unknown("/etc/hosts") && !unknown("/hlep me") && !unknown("/"));
        assert!(expand("/run uname -r").unwrap().contains("\nuname -r\n") && expand("/undo").is_none() && expand("hi").is_none());
    }
}
