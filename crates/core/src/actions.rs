//! The action language: one short line per action, parsed while the model is
//! still writing. A click costs about 8 tokens instead of the 50 or so of a JSON
//! tool call, and it runs the moment its line ends.

#[derive(Debug, Clone, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// How to point something out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Circle,
    Box,
    Square,
    Underline,
    Arrow,
}

impl Shape {
    pub fn verb(self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Box => "box",
            Self::Square => "square",
            Self::Underline => "underline",
            Self::Arrow => "arrow",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Click { x: f64, y: f64, button: Button, count: u8, label: String },
    Move { x: f64, y: f64 },
    Drag { x1: f64, y1: f64, x2: f64, y2: f64 },
    /// Wheel notches; positive is down / right.
    Scroll { x: f64, y: f64, dy: i32, dx: i32 },
    /// One or more combos, pressed in order.
    Key(Vec<String>),
    Open(String),
    Url(String),
    Focus(String),
    Wait(u64),
    Zoom { x: f64, y: f64 },
    /// Shows the user something. One point means "whatever is here"; with an
    /// opposite corner it is an area the model measured itself.
    Mark { shape: Shape, x: f64, y: f64, to: Option<(f64, f64)>, label: String },
    Say(String),
    Note(String),
    Ask(String),
    Confirm(String),
    Run(String),
    Think(String),
    Look,
    /// Move our own bar out of the way.
    Uncover,
    Done(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Action(Action),
    /// `type` streams: characters go to the keyboard as the model writes them.
    TypeBegin,
    TypeText(String),
    TypeEnd,
    /// A line that is not an action. Kept for the transcript, never executed.
    Prose(String),
}

#[derive(Default, PartialEq)]
enum Mode {
    #[default]
    Line,
    Typing,
}

#[derive(Default)]
pub struct Parser {
    line: String,
    mode: Mode,
    escape: bool,
    in_think: bool,
}

impl Parser {
    pub fn feed(&mut self, chunk: &str) -> Vec<Event> {
        let mut out = Vec::new();
        let mut typed = String::new();
        for c in chunk.chars() {
            match self.mode {
                Mode::Typing => match c {
                    '\n' => {
                        self.flush_escape(&mut typed);
                        push_text(&mut out, &mut typed);
                        out.push(Event::TypeEnd);
                        self.mode = Mode::Line;
                    }
                    '\r' => {}
                    _ if self.escape => {
                        self.escape = false;
                        match c {
                            'n' => typed.push('\n'),
                            't' => typed.push('\t'),
                            '\\' => typed.push('\\'),
                            other => {
                                typed.push('\\');
                                typed.push(other);
                            }
                        }
                    }
                    '\\' => self.escape = true,
                    _ => typed.push(c),
                },
                Mode::Line => {
                    if c == '\n' {
                        let line = std::mem::take(&mut self.line);
                        self.finish_line(&line, &mut out);
                    } else if c != '\r' {
                        self.line.push(c);
                        // Switch to live typing as soon as the first character of
                        // the text is known. A leading quote waits for the full
                        // line, since it may be a wrapper rather than content.
                        if !self.in_think {
                            if let Some(first) = typing_start(&self.line) {
                                self.line.clear();
                                self.mode = Mode::Typing;
                                out.push(Event::TypeBegin);
                                if first == '\\' {
                                    self.escape = true;
                                } else {
                                    typed.push(first);
                                }
                            }
                        }
                    }
                }
            }
        }
        push_text(&mut out, &mut typed);
        out
    }

    /// Call when the stream ends; the last line often has no newline.
    pub fn finish(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        match self.mode {
            Mode::Typing => {
                let mut typed = String::new();
                self.flush_escape(&mut typed);
                push_text(&mut out, &mut typed);
                out.push(Event::TypeEnd);
                self.mode = Mode::Line;
            }
            Mode::Line => {
                let line = std::mem::take(&mut self.line);
                self.finish_line(&line, &mut out);
            }
        }
        out
    }

    /// True while a line is half-written, so it must not be cut off mid-action.
    pub fn is_typing(&self) -> bool {
        self.mode == Mode::Typing
    }

    fn flush_escape(&mut self, typed: &mut String) {
        if std::mem::take(&mut self.escape) {
            typed.push('\\');
        }
    }

    fn finish_line(&mut self, raw: &str, out: &mut Vec<Event>) {
        let mut line = raw.trim();
        if self.in_think {
            match line.find("</think>") {
                Some(i) => {
                    self.in_think = false;
                    line = line[i + 8..].trim();
                }
                None => return,
            }
        }
        if let Some(rest) = line.strip_prefix("<think>") {
            match rest.find("</think>") {
                Some(i) => line = rest[i + 8..].trim(),
                None => {
                    self.in_think = true;
                    return;
                }
            }
        }
        if line.is_empty() || line.starts_with("```") {
            return;
        }
        let line = strip_decoration(line);
        if let Some(text) = typed_text(line) {
            out.push(Event::TypeBegin);
            let text = unescape(unquote(text));
            if !text.is_empty() {
                out.push(Event::TypeText(text));
            }
            out.push(Event::TypeEnd);
            return;
        }
        match parse_line(line) {
            Some(a) => out.push(Event::Action(a)),
            None => out.push(Event::Prose(line.to_string())),
        }
    }
}

fn push_text(out: &mut Vec<Event>, typed: &mut String) {
    if !typed.is_empty() {
        out.push(Event::TypeText(std::mem::take(typed)));
    }
}

/// If `line` is `type ` plus exactly one safe character, returns that character.
fn typing_start(line: &str) -> Option<char> {
    let rest = strip_decoration(line.trim_start()).strip_prefix("type ")?;
    let mut it = rest.chars();
    let c = it.next()?;
    if it.next().is_some() || matches!(c, '"' | '\'' | '`' | '“' | '«') {
        return None;
    }
    Some(c)
}

fn typed_text(line: &str) -> Option<&str> {
    line.strip_prefix("type ").or_else(|| {
        line.strip_prefix("type(").and_then(|s| s.strip_suffix(')'))
    })
}

/// Removes bullets, numbering and code marks that models like to add.
fn strip_decoration(line: &str) -> &str {
    let mut s = line.trim_start_matches(['«', '`', '>', '*']).trim_start();
    if let Some(r) = s.strip_prefix("- ") {
        s = r.trim_start();
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=2).contains(&digits) {
        if let Some(r) = s[digits..].strip_prefix(". ").or_else(|| s[digits..].strip_prefix(") ")) {
            s = r.trim_start();
        }
    }
    if s.starts_with("type ") {
        s
    } else {
        s.trim_end_matches(['»', '`']).trim_end()
    }
}

fn unquote(s: &str) -> &str {
    for (a, b) in [('"', '"'), ('\'', '\''), ('`', '`'), ('“', '”'), ('«', '»')] {
        if let Some(inner) = s.trim_end().strip_prefix(a).and_then(|r| r.strip_suffix(b)) {
            return inner;
        }
    }
    s
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') | None => out.push('\\'),
            Some('"') => out.push('"'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
        }
    }
    out
}

/// Takes `n` leading numbers (separated by spaces, commas or brackets) and
/// returns them with the remaining text.
fn numbers(s: &str, n: usize) -> Option<(Vec<f64>, &str)> {
    let mut rest = s;
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        rest = rest.trim_start_matches([' ', ',', '(', '[', '<', '\t']);
        // Tolerate "x=512" and "y: 340".
        for p in ["x=", "y=", "x:", "y:"] {
            if let Some(r) = rest.strip_prefix(p) {
                rest = r.trim_start();
            }
        }
        let end = rest
            .char_indices()
            .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
            .map_or(rest.len(), |(i, _)| i);
        v.push(rest[..end].trim_end_matches('.').parse().ok()?);
        rest = &rest[end..];
    }
    Some((v, rest.trim_start_matches([' ', ',', ')', ']', '>', '\t']).trim()))
}

fn text(s: &str) -> String {
    unescape(unquote(s.trim()))
}

fn notches(n: f64) -> i32 {
    // Some models think in pixels here, however often they are told. Nobody turns a
    // wheel by a hundred notches, and one is about 120 pixels.
    if n.abs() >= 100.0 { ((n / 120.0).round() as i32).clamp(-50, 50) } else { (n.round() as i32).clamp(-50, 50) }
}

pub fn parse_line(line: &str) -> Option<Action> {
    let line = line.trim();
    // Accept call syntax: click(512, 340) and click!512,340
    let end = line.find([' ', '(', '!', ':', '\t']).unwrap_or(line.len());
    let verb = line[..end].to_ascii_lowercase();
    let mut args = line[end..].trim_start_matches([' ', '!', ':', '\t']);
    if args.starts_with('(') && args.ends_with(')') {
        args = &args[1..args.len() - 1];
    }
    let click = |button, count| {
        let (n, label) = numbers(args, 2)?;
        Some(Action::Click { x: n[0], y: n[1], button, count, label: text(label) })
    };
    match verb.as_str() {
        "click" | "left_click" | "tap" => click(Button::Left, 1),
        "dbl" | "double" | "double_click" | "dblclick" => click(Button::Left, 2),
        "triple" | "triple_click" => click(Button::Left, 3),
        "rclick" | "right_click" => click(Button::Right, 1),
        "mclick" | "middle_click" => click(Button::Middle, 1),
        "move" | "hover" | "mouse_move" => {
            let (n, _) = numbers(args, 2)?;
            Some(Action::Move { x: n[0], y: n[1] })
        }
        "drag" => {
            let (n, _) = numbers(args, 4)?;
            Some(Action::Drag { x1: n[0], y1: n[1], x2: n[2], y2: n[3] })
        }
        "scroll" => {
            let (n, rest) = numbers(args, 2)?;
            // A direction and an amount, in either order, or just one of them.
            let way = rest.split(|c: char| !c.is_ascii_alphabetic()).find_map(|w| match w.to_ascii_lowercase().as_str() {
                "down" => Some((1, 0)),
                "up" => Some((-1, 0)),
                "right" => Some((0, 1)),
                "left" => Some((0, -1)),
                _ => None,
            });
            let mut amounts = rest.split([' ', ',', '\t']).filter_map(|w| w.trim_start_matches('+').parse::<f64>().ok());
            let (dy, dx) = match (way, amounts.next(), amounts.next()) {
                (Some((y, x)), a, _) => {
                    let a = notches(a.unwrap_or(5.0).abs());
                    (y * a, x * a)
                }
                (None, a, b) => (notches(a.unwrap_or(5.0)), notches(b.unwrap_or(0.0))),
            };
            Some(Action::Scroll { x: n[0], y: n[1], dy, dx })
        }
        "key" | "keys" | "press" | "hotkey" => {
            let mut v = Vec::new();
            for tok in text(args).split_whitespace() {
                let (combo, n) = match tok.rsplit_once('*') {
                    Some((c, n)) if !c.is_empty() => (c, n.parse::<usize>().ok()?.clamp(1, 60)),
                    _ => (tok, 1),
                };
                crate::keys::parse_combo(combo)?;
                v.extend(std::iter::repeat_n(combo.to_string(), n));
            }
            (!v.is_empty()).then_some(Action::Key(v))
        }
        "open" | "launch" => non_empty(args, Action::Open),
        "url" | "goto" | "navigate" => non_empty(args, Action::Url),
        "focus" => non_empty(args, Action::Focus),
        "wait" | "sleep" => {
            let ms = numbers(args, 1).map_or(500.0, |(n, _)| n[0]);
            // "wait 2" means seconds.
            let ms = if ms > 0.0 && ms < 20.0 { ms * 1000.0 } else { ms };
            Some(Action::Wait(ms.clamp(50.0, 10_000.0) as u64))
        }
        "zoom" => {
            let (n, _) = numbers(args, 2)?;
            Some(Action::Zoom { x: n[0], y: n[1] })
        }
        "circle" | "ring" | "point" | "mark" => mark(Shape::Circle, args),
        "box" | "rect" | "rectangle" | "highlight" => mark(Shape::Box, args),
        "square" => mark(Shape::Square, args),
        "underline" => mark(Shape::Underline, args),
        "arrow" => mark(Shape::Arrow, args),
        "say" => non_empty(args, Action::Say),
        "note" => non_empty(args, Action::Note),
        "ask" => non_empty(args, Action::Ask),
        "confirm" => non_empty(args, Action::Confirm),
        "run" | "shell" | "bash" => non_empty(args, Action::Run),
        "think" => Some(Action::Think(text(args))),
        "look" | "screenshot" => Some(Action::Look),
        "uncover" => Some(Action::Uncover),
        "done" | "finish" | "finished" | "terminate" => Some(Action::Done(text(args))),
        _ => None,
    }
}

fn mark(shape: Shape, args: &str) -> Option<Action> {
    // Four numbers are two corners, unless the label just happens to start with
    // numbers ("box 500 300 2 seats", "circle 500 300 14.50 9.90").
    if let Some((n, label)) = numbers(args, 4).filter(|(n, l)| n[2] > n[0] && n[3] > n[1] && !l.starts_with(['%', ':', '/', '€', '$'])) {
        return Some(Action::Mark { shape, x: n[0], y: n[1], to: Some((n[2], n[3])), label: text(label) });
    }
    let (n, label) = numbers(args, 2)?;
    Some(Action::Mark { shape, x: n[0], y: n[1], to: None, label: text(label) })
}

fn non_empty(args: &str, f: impl Fn(String) -> Action) -> Option<Action> {
    let t = text(args);
    (!t.is_empty()).then(|| f(t))
}

/// Words on a button that mean "this has consequences outside the screen".
/// Empty when the label looks harmless.
pub fn risky_words(label: &str) -> Vec<String> {
    const RISKY: &[&str] = &[
        "send", "delete", "remove", "erase", "format", "wipe", "destroy", "purge", "pay", "buy",
        "purchase", "checkout", "transfer", "post", "publish", "tweet", "submit", "uninstall",
        "unsubscribe", "deactivate", "terminate", "discard", "overwrite", "shutdown", "reboot",
        "restart", "donate", "bid", "merge", "deploy", "revoke",
    ];
    const PHRASES: &[&str] = &[
        "place order", "place your order", "order now", "empty trash", "shut down", "power off",
        "log out", "sign out", "close account", "confirm order", "book now", "force push",
        "accept terms", "reply all",
    ];
    // Opening a list of these things is harmless.
    const SAFE: &[&str] = &["sent", "field", "box", "tab", "input", "column", "filter", "history", "folder"];
    let l = label.to_lowercase();
    let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| SAFE.contains(w)) {
        return vec![];
    }
    let mut out: Vec<String> = words.iter().filter(|w| RISKY.contains(w)).map(|w| w.to_string()).collect();
    out.extend(PHRASES.iter().filter(|p| l.contains(**p)).map(|p| p.to_string()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &str) -> Vec<Event> {
        let mut p = Parser::default();
        let mut v = p.feed(s);
        v.extend(p.finish());
        v
    }

    #[test]
    fn marks_take_a_point_or_two_corners() {
        let m = |shape, x, y, to, l: &str| Some(Action::Mark { shape, x, y, to, label: l.into() });
        assert_eq!(parse_line("circle 822 381 Direct, €14.50"), m(Shape::Circle, 822.0, 381.0, None, "Direct, €14.50"));
        assert_eq!(parse_line("point 10 20"), m(Shape::Circle, 10.0, 20.0, None, ""));
        assert_eq!(parse_line("box 100 200 400 260 This week"), m(Shape::Box, 100.0, 200.0, Some((400.0, 260.0)), "This week"));
        assert_eq!(parse_line("rectangle(100, 200, 400, 260)"), m(Shape::Box, 100.0, 200.0, Some((400.0, 260.0)), ""));
        assert_eq!(parse_line("square 500 300 2 seats left"), m(Shape::Square, 500.0, 300.0, None, "2 seats left"));
        assert_eq!(parse_line("underline 500 300 14 50"), m(Shape::Underline, 500.0, 300.0, None, "14 50"));
        assert_eq!(parse_line("arrow 500 300 Menu"), m(Shape::Arrow, 500.0, 300.0, None, "Menu"));
        assert_eq!(parse_line("box around it"), None);
    }

    /// Joins split TypeText events so chunking does not matter.
    fn merged(v: Vec<Event>) -> Vec<Event> {
        let mut out: Vec<Event> = Vec::new();
        for e in v {
            if let (Some(Event::TypeText(a)), Event::TypeText(b)) = (out.last_mut(), &e) {
                a.push_str(b);
            } else {
                out.push(e);
            }
        }
        out
    }

    #[test]
    fn basic() {
        assert_eq!(
            all("click 512 340 Save\nkey ctrl+s\ndone Saved the file"),
            vec![
                Event::Action(Action::Click { x: 512.0, y: 340.0, button: Button::Left, count: 1, label: "Save".into() }),
                Event::Action(Action::Key(vec!["ctrl+s".into()])),
                Event::Action(Action::Done("Saved the file".into())),
            ]
        );
    }

    #[test]
    fn typing_streams_before_the_line_ends() {
        let mut p = Parser::default();
        assert_eq!(p.feed("typ"), vec![]);
        assert_eq!(p.feed("e "), vec![]);
        assert_eq!(p.feed("he"), vec![Event::TypeBegin, Event::TypeText("he".into())]);
        assert_eq!(p.feed("llo\\"), vec![Event::TypeText("llo".into())]);
        assert_eq!(p.feed("nbye"), vec![Event::TypeText("\nbye".into())]);
        assert_eq!(p.feed("\nkey enter\n"), vec![Event::TypeEnd, Event::Action(Action::Key(vec!["enter".into()]))]);
    }

    #[test]
    fn any_chunking_gives_the_same_result() {
        let s = "```\n- click(10, 20) OK\ntype a\\tb\\\\c \"q\" é→😀\n1. key down*3 enter\ntype \"quoted\"\nsay hi\\nthere\n```\ndone";
        let whole = merged(all(s));
        let chars: Vec<char> = s.chars().collect();
        for n in 1..9 {
            let mut p = Parser::default();
            let mut v = Vec::new();
            for c in chars.chunks(n) {
                v.extend(p.feed(&c.iter().collect::<String>()));
            }
            v.extend(p.finish());
            assert_eq!(merged(v), whole, "chunk size {n}");
        }
        assert!(whole.contains(&Event::TypeText("a\tb\\c \"q\" é→😀".into())));
        assert!(whole.contains(&Event::TypeText("quoted".into())));
        assert!(whole.contains(&Event::Action(Action::Say("hi\nthere".into()))));
    }

    #[test]
    fn tolerant_syntax() {
        for s in ["click 5 6", "click(5, 6)", "click 5,6", "click!5,6", "«click!5,6»", "- click [5, 6]", "`click 5 6`", "click x=5 y=6", "CLICK 5 6"] {
            match &all(s)[..] {
                [Event::Action(Action::Click { x, y, .. })] => assert_eq!((*x, *y), (5.0, 6.0), "{s}"),
                other => panic!("{s}: {other:?}"),
            }
        }
        assert_eq!(parse_line("scroll 500 500 down"), Some(Action::Scroll { x: 500.0, y: 500.0, dy: 5, dx: 0 }));
        assert_eq!(parse_line("scroll 500 500 -8"), Some(Action::Scroll { x: 500.0, y: 500.0, dy: -8, dx: 0 }));
        for (line, dy, dx) in [("5", 5, 0), ("down 10", 10, 0), ("10 down", 10, 0), ("up 3", -3, 0), ("-3 up", -3, 0), ("left", 0, -5), ("0 4", 0, 4), ("600", 5, 0), ("-300", -3, 0), ("down 240", 2, 0), ("60", 50, 0), ("", 5, 0)] {
            assert_eq!(parse_line(&format!("scroll 500 500 {line}")), Some(Action::Scroll { x: 500.0, y: 500.0, dy, dx }), "{line}");
        }
        assert_eq!(parse_line("wait 2"), Some(Action::Wait(2000)));
        assert_eq!(parse_line("wait 300"), Some(Action::Wait(300)));
        assert_eq!(parse_line("click the button"), None);
        assert_eq!(parse_line("key fribble"), None);
    }

    #[test]
    fn prose_and_thinking_never_run() {
        assert_eq!(all("I will now click the button."), vec![Event::Prose("I will now click the button.".into())]);
        assert_eq!(
            all("<think>\nclick 1 1\ntype rm\n</think>\nkey tab"),
            vec![Event::Action(Action::Key(vec!["tab".into()]))]
        );
        assert_eq!(all("<think>x</think>look"), vec![Event::Action(Action::Look)]);
    }

    #[test]
    fn risky_labels() {
        for s in ["Send", "Delete forever", "Place order", "Pay now", "Submit", "Empty Trash", "Shut Down"] {
            assert!(!risky_words(s).is_empty(), "{s}");
        }
        for s in ["Save", "Sent", "Search", "Compose", "Post history tab", "Send to field", "Payment", "Format column"] {
            assert!(risky_words(s).is_empty(), "{s}");
        }
    }
}
