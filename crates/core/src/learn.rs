//! Tries a model out once, before its first task: which way does it write
//! positions, and can it hit a button at all? Guessing from its name goes wrong
//! for new ones, and then every click lands beside its target.

use crate::bench::{self, Round, Size};
use crate::config::{self, Config};
use crate::openrouter::Client;
use crate::prompt::{Coords, Fix};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const ROUNDS: u64 = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// "norm" or "pixel".
    pub coords: String,
    pub hits: usize,
    pub of: usize,
    /// Set when its clicks are off in a steady way, and by how much.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

impl Known {
    /// Enough hits to work with.
    pub fn good(&self) -> bool {
        self.hits * 4 >= self.of * 3
    }
    /// How far the correction moves a click in the middle of the screen, in screen
    /// fractions. Zero when there is none.
    pub fn moves(&self) -> (f64, f64) {
        self.fix.map_or((0.0, 0.0), |f| (f[0] * 0.5 + f[1] - 0.5, f[2] * 0.5 + f[3] - 0.5))
    }
}

/// The size of the test picture for a screen, in any unit: its shape, at the size
/// screenshots are sent. Rounded, so that a scaled screen counts as the same one.
pub fn size(cfg: &Config, w: f64, h: f64) -> Size {
    let (w, h) = crate::image::shot_size((w / h.max(1.0)).clamp(0.2, 5.0) * 1e5, 1e5, cfg.speed.image_long_edge);
    ((w + 4) / 8 * 8, (h + 4) / 8 * 8)
}

/// How this model writes positions on a screen of this size, for a picture of `shot`.
/// The user's own setting comes first.
pub fn coords(cfg: &Config, model: &str, size: Size, shot: Size) -> Coords {
    let own = cfg.models.coords.get(model);
    let k = if own.is_some() { None } else { known(model, size) };
    let way = own.cloned().or_else(|| k.as_ref().map(|k| k.coords.clone()));
    Coords::for_model(model, way.as_ref(), shot.0, shot.1).with(k.and_then(|k| k.fix))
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

/// A model can point well on one shape of screen and be off on another.
fn key(model: &str, size: Size) -> String {
    format!("{model} {}x{}", size.0, size.1)
}

pub fn known(model: &str, size: Size) -> Option<Known> {
    all().remove(&key(model, size))
}

/// What we know about a model on whichever screen.
pub fn known_anywhere(model: &str) -> Option<Known> {
    all().into_iter().find(|(k, _)| k.rsplit_once(' ').is_some_and(|(m, _)| m == model)).map(|(_, k)| k)
}

pub fn save(model: &str, size: Size, k: Known) {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = all();
    m.insert(key(model, size), k);
    let _ = std::fs::create_dir_all(config::state_dir());
    if let Err(e) = std::fs::write(path(), serde_json::to_string_pretty(&m).unwrap_or_default()) {
        log::warn!("could not remember what {model} is like: {e}");
    }
}

/// Starts trying out the models of this config that we don't know yet.
pub fn begin(cfg: &Config, client: &Client, size: Size) {
    let m = &cfg.models;
    for (model, effort) in [(&m.fast, &m.fast_effort), (&m.smart, &m.smart_effort)] {
        if !m.check || model.is_empty() || m.coords.contains_key(model) || known(model, size).is_some() {
            continue;
        }
        if !BUSY.lock().unwrap().get_or_insert_default().insert(model.clone()) {
            continue;
        }
        let (cfg, client, model, effort) = (cfg.clone(), client.clone(), model.clone(), effort.clone());
        std::thread::spawn(move || {
            if let Some(k) = try_out(&cfg, &client, &model, &effort, size) {
                log::info!("{model} writes positions as {} and hit {} of {}, correction {:?}", k.coords, k.hits, k.of, k.fix);
                save(&model, size, k);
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

fn try_out(cfg: &Config, client: &Client, model: &str, effort: &str, size: Size) -> Option<Known> {
    let first = Coords::for_model(model, None, size.0, size.1);
    let ask = |c: Coords| -> Vec<Round> {
        std::thread::scope(|s| {
            let all: Vec<_> = (0..ROUNDS).map(|i| s.spawn(move || bench::round(cfg, client, model, effort, i * 3, c, size, Duration::from_secs(15)))).collect();
            all.into_iter().filter_map(|t| t.join().ok()).filter(|r| r.raw.is_some()).collect()
        })
    };
    decide(first, size, ask)
}

/// Works out how a model points from a few of its clicks.
pub fn judge(rounds: &[Round], first: Coords, size: Size) -> Known {
    let first = first.plain();
    let other = if first == Coords::Norm { Coords::Pixel { w: size.0, h: size.1 } } else { Coords::Norm };
    let known = |c: Coords, fix| Known { coords: name(c).into(), hits: bench::hits(rounds, c.with(fix)), of: rounds.len(), fix };
    let (a, b) = (known(first, None), known(other, None));
    let (way, plain) = if b.hits > a.hits { (other, b) } else { (first, a) };
    if plain.good() {
        // The right way of writing. All that can be left is a small, steady error.
        return fit(rounds, way).map(|f| known(way, Some(f))).filter(|k| k.hits >= plain.hits).unwrap_or(plain);
    }
    let fixed = [first, other].into_iter().filter_map(|c| fit(rounds, c).map(|f| known(c, Some(f))));
    fixed.fold(plain, |best, k| if k.hits > best.hits { k } else { best })
}

fn name(c: Coords) -> &'static str {
    if c.plain() == Coords::Norm { "norm" } else { "pixel" }
}

/// What has to be added to and multiplied with a model's positions so they land in
/// the middle of what it aimed at. None when they do already.
fn fit(rounds: &[Round], c: Coords) -> Option<Fix> {
    let at: Vec<((f64, f64), [f64; 4])> = rounds.iter().filter_map(|r| r.raw.map(|(x, y)| (c.to_fraction(x, y), r.target))).collect();
    let x = axis(&at.iter().map(|(p, t)| (p.0, (t[0] + t[2]) / 2.0)).collect::<Vec<_>>())?;
    let y = axis(&at.iter().map(|(p, t)| (p.1, (t[1] + t[3]) / 2.0)).collect::<Vec<_>>())?;
    let fix = [x.0, x.1, y.0, y.1];
    (fix != [1.0, 0.0, 1.0, 0.0]).then_some(fix)
}

/// The same for one direction, from pairs of written and meant. Medians throughout,
/// so a click on the wrong button doesn't spoil it. None when there is no order in it.
fn axis(p: &[(f64, f64)]) -> Option<(f64, f64)> {
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        let n = v.len();
        if n == 0 { f64::NAN } else { (v[(n - 1) / 2] + v[n / 2]) / 2.0 }
    };
    let (n, off) = (p.len(), |a: f64, b: f64| median(p.iter().map(|(x, t)| (t - a * x - b).abs()).collect()));
    if n < 5 {
        return None;
    }
    let shift = median(p.iter().map(|(x, t)| t - x).collect());
    let left = off(1.0, shift);
    // First a stretch, which a wrong idea of the picture's size leaves behind.
    let slopes: Vec<f64> = (0..n).flat_map(|i| (0..i).map(move |j| (i, j))).filter(|&(i, j)| (p[i].0 - p[j].0).abs() > 0.08).map(|(i, j)| (p[i].1 - p[j].1) / (p[i].0 - p[j].0)).collect();
    let a = median(slopes);
    let b = median(p.iter().map(|(x, t)| t - a * x).collect());
    let (a, b) = if (a - 1.0).abs() > 0.015 && off(a, b) < left * 0.5 {
        (a, b)
    } else if shift.abs() > 0.003 && shift.abs() > 3.7 * left / (n as f64).sqrt() {
        (1.0, shift)
    } else {
        (1.0, 0.0)
    };
    let close = p.iter().filter(|(x, t)| (t - a * x - b).abs() < 0.035).count();
    ((0.3..=3.5).contains(&a) && close * 4 >= n * 3).then_some((a, b))
}

fn decide(first: Coords, size: Size, ask: impl Fn(Coords) -> Vec<Round>) -> Option<Known> {
    let one = ask(first);
    if (one.len() as u64) < ROUNDS * 3 / 4 {
        return None; // Too few answers to go by. Next time, then.
    }
    let a = judge(&one, first, size);
    if a.good() {
        return Some(a);
    }
    // It may do better when asked the other way.
    let other = if first == Coords::Norm { Coords::Pixel { w: size.0, h: size.1 } } else { Coords::Norm };
    let two = ask(other);
    if two.len() < 5 {
        return Some(a);
    }
    let b = judge(&two, other, size);
    Some(if b.hits > a.hits { b } else { a })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: Size = (1720, 720);
    type Spot = [f64; 4];

    fn rounds(hit: impl Fn(usize, Spot) -> (f64, f64)) -> Vec<Round> {
        let at = [(0.1, 0.2), (0.7, 0.6), (0.4, 0.8), (0.8, 0.1), (0.25, 0.45), (0.55, 0.3), (0.9, 0.85), (0.15, 0.9)];
        let spot = |(x, y): (f64, f64)| [x - 0.03, y - 0.024, x + 0.03, y + 0.024];
        at.iter().enumerate().map(|(i, p)| Round { action_ms: 1, ttft_ms: 1, provider: String::new(), cost: 0.0, raw: Some(hit(i, spot(*p))), target: spot(*p), error: None }).collect()
    }
    fn mid(t: Spot) -> (f64, f64) {
        ((t[0] + t[2]) / 2.0, (t[1] + t[3]) / 2.0)
    }
    /// A little off each time, as real answers are.
    fn shaky(i: usize) -> (f64, f64) {
        ([0.004, -0.006, 0.002, -0.001, 0.005, -0.004, 0.0, 0.003][i], [-0.003, 0.005, 0.001, -0.006, 0.002, 0.004, -0.002, 0.0][i])
    }

    #[test]
    fn learns_how_a_model_points() {
        let px = Coords::Pixel { w: WIDE.0, h: WIDE.1 };
        let norm = |i: usize, t: Spot| ((mid(t).0 + shaky(i).0) * 1000.0, (mid(t).1 + shaky(i).1) * 1000.0);
        let pixel = |_: usize, t: Spot| (mid(t).0 * 1720.0, mid(t).1 * 720.0);
        let lost = |_: usize, _: Spot| (5.0, 5.0);
        let is = |k: Option<Known>, c: &str, hits: usize| assert_eq!(k, Some(Known { coords: c.into(), hits, of: 8, fix: None }));
        is(decide(Coords::Norm, WIDE, |_| rounds(norm)), "norm", 8);
        // Asked for one way, but it only knows the other.
        is(decide(Coords::Norm, WIDE, |_| rounds(pixel)), "pixel", 8);
        is(decide(px, WIDE, |_| rounds(norm)), "norm", 8);
        // Confused until it is asked its own way.
        is(decide(Coords::Norm, WIDE, |c| if c == Coords::Norm { rounds(lost) } else { rounds(pixel) }), "pixel", 8);
        is(decide(Coords::Norm, WIDE, |_| rounds(lost)), "norm", 0);
        assert_eq!(decide(Coords::Norm, WIDE, |_| vec![]), None);
    }

    #[test]
    fn corrects_clicks_that_are_always_off() {
        // What the model writes when it means a spot, and nothing random about it.
        type Write = fn(f64, f64) -> (f64, f64);
        let cases: [(&str, Write); 6] = [
            ("a shift", |x, y| (x * 1000.0 + 45.0, y * 1000.0 - 60.0)),
            ("a small shift down", |x, y| (x * 1000.0, y * 1000.0 + 14.0)),
            ("bars above and below, to a square", |x, y| (x * 1000.0, (y * 720.0 + 500.0) / 1720.0 * 1000.0)),
            ("the long side for both", |x, y| (x * 1000.0, y * 720.0 / 1720.0 * 1000.0)),
            ("pixels of a smaller picture", |x, y| (x * 1288.0, y * 546.0)),
            ("pixels with a shift", |x, y| (x * 1720.0 + 60.0, y * 720.0 + 30.0)),
        ];
        for (what, write) in cases {
            // One click goes to a different button altogether.
            let ask = |_| rounds(|i, t| if i == 3 { (500.0, 500.0) } else { write(mid(t).0 + shaky(i).0, mid(t).1 + shaky(i).1) });
            let k = decide(Coords::Norm, WIDE, ask).unwrap();
            assert!(k.hits >= 7 && k.fix.is_some(), "{what}: {k:?}");
            let base = if k.coords == "norm" { Coords::Norm } else { Coords::Pixel { w: WIDE.0, h: WIDE.1 } };
            let c = base.with(k.fix);
            for (x, y) in [(0.05, 0.05), (0.5, 0.5), (0.95, 0.9)] {
                let (rx, ry) = write(x, y);
                let (gx, gy) = c.to_fraction(rx, ry);
                assert!((gx - x).abs() < 0.012 && (gy - y).abs() < 0.012, "{what}: {x} {y} went to {gx:.3} {gy:.3}");
            }
        }
    }

    #[test]
    fn a_scaled_screen_is_the_same_screen() {
        let cfg = Config::default();
        assert_eq!(size(&cfg, 3440.0, 1440.0), (1720, 720));
        for (w, h) in [(2752.0, 1152.0), (2279.0, 954.0), (2293.0, 960.0), (1720.0, 720.0)] {
            assert_eq!(size(&cfg, w, h), size(&cfg, 3440.0, 1440.0), "{w}x{h}");
        }
        assert_eq!(size(&cfg, 1920.0, 1080.0), (1280, 720));
    }
}
