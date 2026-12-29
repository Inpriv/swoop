//! Tries a model out once, before its first task: which way does it write
//! positions, and can it hit a button at all? Guessing from its name goes wrong
//! for new ones, and then every click lands beside its target.

use crate::bench::{self, Round};
use crate::config::{self, Config};
use crate::openrouter::Client;
use crate::prompt::Coords;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const ROUNDS: u64 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// "norm" or "pixel".
    pub coords: String,
    pub hits: usize,
    pub of: usize,
}

static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static DONE: Condvar = Condvar::new();
static FILE: Mutex<()> = Mutex::new(());

fn path() -> std::path::PathBuf {
    config::state_dir().join("models.json")
}

fn all() -> BTreeMap<String, Known> {
    std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn known(model: &str) -> Option<Known> {
    all().remove(model)
}

pub fn save(model: &str, k: Known) {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = all();
    m.insert(model.into(), k);
    let _ = std::fs::create_dir_all(config::state_dir());
    if let Err(e) = std::fs::write(path(), serde_json::to_string_pretty(&m).unwrap_or_default()) {
        log::warn!("could not remember what {model} is like: {e}");
    }
}

/// Starts trying out the models of this config that we don't know yet.
pub fn begin(cfg: &Config, client: &Client) {
    let m = &cfg.models;
    for (model, effort) in [(&m.fast, &m.fast_effort), (&m.smart, &m.smart_effort)] {
        if !m.check || model.is_empty() || m.coords.contains_key(model) || known(model).is_some() {
            continue;
        }
        if !BUSY.lock().unwrap().get_or_insert_default().insert(model.clone()) {
            continue;
        }
        let (cfg, client, model, effort) = (cfg.clone(), client.clone(), model.clone(), effort.clone());
        std::thread::spawn(move || {
            if let Some(k) = try_out(&cfg, &client, &model, &effort) {
                log::info!("{model} writes positions as {} and hit {} of {}", k.coords, k.hits, k.of);
                save(&model, k);
            }
            BUSY.lock().unwrap().get_or_insert_default().remove(&model);
            DONE.notify_all();
        });
    }
}

/// True once nothing is being tried out about this model. Waits this long for it.
pub fn ready(model: &str, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    let mut b = BUSY.lock().unwrap();
    while b.as_ref().is_some_and(|b| b.contains(model)) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        b = DONE.wait_timeout(b, left).unwrap().0;
    }
    true
}

fn try_out(cfg: &Config, client: &Client, model: &str, effort: &str) -> Option<Known> {
    let first = Coords::for_model(model, None, bench::W, bench::H);
    let ask = |c: Coords| -> Vec<Round> {
        std::thread::scope(|s| {
            let all: Vec<_> = (0..ROUNDS).map(|i| s.spawn(move || bench::round(cfg, client, model, effort, i * 3, c, Duration::from_secs(15)))).collect();
            all.into_iter().filter_map(|t| t.join().ok()).filter(|r| r.raw.is_some()).collect()
        })
    };
    decide(first, ask)
}

/// Picks the way of writing positions that hits. The first try uses our guess.
fn decide(first: Coords, ask: impl Fn(Coords) -> Vec<Round>) -> Option<Known> {
    let other = if first == Coords::Norm { Coords::Pixel { w: bench::W, h: bench::H } } else { Coords::Norm };
    let known = |c: Coords, hits, of| Some(Known { coords: if c == Coords::Norm { "norm" } else { "pixel" }.into(), hits, of });
    let one = ask(first);
    if one.len() < 3 {
        return None; // Too few answers to go by. Next time, then.
    }
    let (a, b) = (bench::hits(&one, first), bench::hits(&one, other));
    if a * 4 >= one.len() * 3 {
        return known(first, a, one.len());
    }
    if b * 4 >= one.len() * 3 {
        return known(other, b, one.len());
    }
    // Neither fits. It may do better when asked the other way.
    let two = ask(other);
    let c = bench::hits(&two, other);
    if c > a { known(other, c, two.len()) } else { known(first, a, one.len()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rounds(hit: impl Fn(usize, [f64; 4]) -> (f64, f64)) -> Vec<Round> {
        let spots = [[0.1, 0.2, 0.2, 0.25], [0.7, 0.6, 0.8, 0.65], [0.4, 0.8, 0.5, 0.85], [0.8, 0.1, 0.9, 0.15]];
        spots.iter().enumerate().map(|(i, t)| Round { action_ms: 1, ttft_ms: 1, provider: String::new(), cost: 0.0, raw: Some(hit(i, *t)), target: *t, error: None }).collect()
    }
    fn mid(t: [f64; 4]) -> (f64, f64) {
        ((t[0] + t[2]) / 2.0, (t[1] + t[3]) / 2.0)
    }

    #[test]
    fn learns_how_a_model_points() {
        let px = Coords::Pixel { w: bench::W, h: bench::H };
        let norm = |_: usize, t: [f64; 4]| (mid(t).0 * 1000.0, mid(t).1 * 1000.0);
        let pixel = |_: usize, t: [f64; 4]| (mid(t).0 * 1280.0, mid(t).1 * 720.0);
        let lost = |_: usize, _: [f64; 4]| (5.0, 5.0);
        let is = |k: Option<Known>, c: &str, hits: usize| assert_eq!(k, Some(Known { coords: c.into(), hits, of: 4 }));
        is(decide(Coords::Norm, |_| rounds(norm)), "norm", 4);
        // Asked for one way, but it only knows the other.
        is(decide(Coords::Norm, |_| rounds(pixel)), "pixel", 4);
        is(decide(px, |_| rounds(norm)), "norm", 4);
        // Confused until it is asked its own way.
        is(decide(Coords::Norm, |c| if c == Coords::Norm { rounds(lost) } else { rounds(pixel) }), "pixel", 4);
        is(decide(Coords::Norm, |_| rounds(lost)), "norm", 0);
        assert_eq!(decide(Coords::Norm, |_| vec![]), None);
    }
}
