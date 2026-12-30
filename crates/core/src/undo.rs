//! Works out what "undo" means: the last task that changed something, told back
//! to the model as something to reverse.

use crate::config::state_dir;
use serde_json::Value;
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A task from the log that can still be undone.
#[derive(Debug, Clone, PartialEq)]
pub struct Past {
    pub key: String,
    pub task: String,
    pub outcome: String,
    pub steps: Vec<String>,
    pub age: Option<Duration>,
}

/// True when someone asks for exactly this, and not for an app's own undo.
pub fn wants(text: &str) -> bool {
    let t = text.trim().trim_end_matches(['.', '!']).to_lowercase();
    matches!(t.as_str(), "undo" | "/undo" | "undo that" | "undo it" | "undo this" | "undo the last task" | "undo last task" | "undo your last task")
}

/// What one line of the log did, without positions, which mean nothing by now.
/// None for lines that only looked, pointed or talked.
fn deed(line: &str) -> Option<String> {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    match verb {
        "click" | "dbl" | "triple" | "rclick" | "mclick" | "drag" => {
            let label = rest.split(' ').skip_while(|w| w.parse::<f64>().is_ok()).collect::<Vec<_>>().join(" ");
            Some(if label.is_empty() { format!("{verb} (something without a name)") } else { format!("{verb} {label}") })
        }
        "type" | "key" | "open" | "url" | "focus" | "run" => Some(line.to_string()),
        _ => None,
    }
}

/// True when these lines may have changed something. Bringing a window to the
/// front does not count.
pub fn changed(lines: &[String]) -> bool {
    lines.iter().any(|l| deed(l).is_some_and(|d| !d.starts_with("focus ")))
}

fn lines(v: &Value) -> Vec<String> {
    v["turns"].as_array().into_iter().flatten().flat_map(|t| t.as_array().into_iter().flatten()).filter_map(|l| l.as_str().map(String::from)).collect()
}

/// Names an entry of the log. Entries from before 0.4 have no id.
fn key(v: &Value) -> String {
    v["id"].as_str().map_or_else(|| format!("{} {}", v["task"], v["seconds"]), String::from)
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The newest task that changed something and has not been undone.
pub fn last() -> Option<Past> {
    find(&std::fs::read_to_string(state_dir().join("history.jsonl")).unwrap_or_default(), now())
}

fn find(log: &str, now: u64) -> Option<Past> {
    let mut undone = HashSet::new();
    for l in log.lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if let Some(k) = v["undoes"].as_str() {
            if v["undone"] == true {
                undone.insert(k.to_string());
            }
            continue;
        }
        let steps = lines(&v);
        let key = key(&v);
        if undone.contains(&key) || !changed(&steps) {
            continue;
        }
        return Some(Past {
            key,
            task: v["task"].as_str().unwrap_or_default().to_string(),
            outcome: v["outcome"].as_str().unwrap_or_default().to_string(),
            steps: steps.iter().filter_map(|l| deed(l)).collect(),
            age: v["time"].as_u64().map(|t| Duration::from_secs(now.saturating_sub(t))),
        });
    }
    None
}

impl Past {
    /// The task in a few words, for the bar.
    pub fn title(&self) -> String {
        let t = self.task.lines().next().unwrap_or_default();
        if t.chars().count() > 60 { t.chars().take(59).collect::<String>() + "…" } else { t.into() }
    }

    /// Asked about first when so much time has passed that it may be a surprise.
    pub fn question(&self) -> Option<String> {
        let ago = match self.age.map(|a| a.as_secs()) {
            Some(s) if s < 1800 => return None,
            Some(s) if s < 7200 => format!(" from {} minutes ago", s / 60),
            Some(s) if s < 172_800 => format!(" from {} hours ago", s / 3600),
            Some(s) => format!(" from {} days ago", s / 86400),
            None => String::new(),
        };
        Some(format!("Undo “{}”{ago}", self.title()))
    }

    /// What the model gets to read as its task.
    pub fn brief(&self) -> String {
        let cut = self.steps.len().saturating_sub(150);
        let first = if cut > 0 { format!("(the first {cut} steps are left out)\n") } else { String::new() };
        format!(
            "Undo one of your earlier tasks, and nothing else.\n\n\
             The earlier task: {}\nHow it ended: {}\nWhat you did, in order:\n{first}{}\n\n\
             Put things back the way they were before it:\n\
             - Look at the screen first. It may have changed since.\n\
             - Go backwards. In a document, use the app's own undo (key ctrl+z) and look after each step, so you don't undo what the user did themselves.\n\
             - Set changed settings back. Take deleted files out of the trash. Close what you opened, but never a window with unsaved work or one the user has used since.\n\
             - Put confirm before deleting anything you made.\n\
             - What was sent, posted, bought or deleted for good stays that way. Never write to anyone about it.\n\
             - If you can't tell how something was before, leave it and say so.\n\
             - End with done. Say in one sentence what is back, and what could not be undone.",
            self.task,
            if self.outcome.is_empty() { "unknown" } else { &self.outcome },
            self.steps[cut..].join("\n"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, lines: &[&str], more: Value) -> String {
        let mut v = serde_json::json!({ "id": id, "task": format!("task {id}"), "outcome": "ok", "time": 1000, "turns": [lines] });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v.to_string()
    }

    #[test]
    fn finds_what_to_undo() {
        let none = serde_json::json!({});
        let log = [
            entry("a", &["click 10 20 Dark mode", "done ok"], none.clone()),
            entry("b", &["open Files", "type x\\n"], none.clone()),
            entry("c", &["circle 1 2 Export", "scroll 5 5 3", "focus Files", "done there"], none),
        ];
        assert_eq!(find(&log.join("\n"), 1060).unwrap().steps, ["open Files", "type x\\n"]);
        let undone = |k: &str, ok: bool| entry("u", &["key ctrl+z"], serde_json::json!({ "undoes": k, "undone": ok }));
        // One step further back each time, but only when the undo worked.
        let a = find(&format!("{}\n{}", log.join("\n"), undone("b", true)), 1060).unwrap();
        assert_eq!((a.key.as_str(), a.steps[0].as_str()), ("a", "click Dark mode"));
        assert_eq!(find(&format!("{}\n{}", log.join("\n"), undone("b", false)), 1060).unwrap().key, "b");
        assert_eq!(find(&format!("{}\n{}\n{}", log.join("\n"), undone("b", true), undone("a", true)), 1060), None);
        // Entries from older versions.
        let old = r#"{"task":"t","outcome":"o","seconds":1.5,"turns":[["key ctrl+s"]]}"#;
        assert!(find(old, 5).unwrap().question().is_some());
    }

    #[test]
    fn asks_only_about_old_ones() {
        let p = |s| Past { key: "k".into(), task: "turn on dark mode".into(), outcome: String::new(), steps: vec![], age: Some(Duration::from_secs(s)) };
        assert_eq!(p(60).question(), None);
        assert_eq!(p(3 * 3600).question().unwrap(), "Undo “turn on dark mode” from 3 hours ago");
        assert!(wants(" Undo that. ") && !wants("undo the last sentence in the letter"));
    }
}
