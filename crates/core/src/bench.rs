//! `swoop bench`: how fast and how accurately does a model click, from here?
//!
//! Each round draws a screen with labelled buttons and asks for one of them.
//! That measures what matters: time until the first action could run, distance
//! from the target, and which coordinate system the model really uses.

use crate::actions::{Action, Event, Parser};
use crate::config::Config;
use crate::image::{Encoder, Frame};
use crate::openrouter::{Client, StreamEvent};
use crate::prompt::{self, Coords, Prompt};
use base64::Engine as _;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Round {
    /// Time until the click line was complete, so it could run.
    pub action_ms: u64,
    pub ttft_ms: u64,
    pub provider: String,
    pub cost: f64,
    /// Where the model clicked, as it wrote it, and the target's box.
    pub raw: Option<(f64, f64)>,
    pub target: [f64; 4],
    pub error: Option<String>,
}

pub struct Report {
    pub model: String,
    pub rounds: Vec<Round>,
}

/// Of the picture in pixels.
pub type Size = (u32, u32);

/// How many of these clicks hit, if the model writes positions like this.
pub fn hits(rounds: &[Round], c: Coords) -> usize {
    let hit = |r: &&Round| {
        r.raw.is_some_and(|(x, y)| {
            let (x, y) = c.to_fraction(x, y);
            let [x0, y0, x1, y1] = r.target;
            x >= x0 && x <= x1 && y >= y0 && y <= y1
        })
    };
    rounds.iter().filter(hit).count()
}

impl Report {
    pub fn hits(&self, c: Coords) -> usize {
        hits(&self.rounds, c)
    }
    pub fn median(&self, f: impl Fn(&Round) -> u64) -> u64 {
        let mut v: Vec<u64> = self.rounds.iter().filter(|r| r.raw.is_some()).map(f).collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    }
    pub fn cost(&self) -> f64 {
        self.rounds.iter().map(|r| r.cost).sum()
    }
}

/// Eleven words drawn as big blocky letters, so no font is needed.
const WORDS: [&str; 12] = ["SAVE", "OPEN", "COPY", "EDIT", "VIEW", "HELP", "FIND", "UNDO", "PLAY", "STOP", "NEXT", "BACK"];

fn glyph(c: char) -> [u8; 7] {
    match c {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        _ => [0; 7],
    }
}

/// A fake app window with twelve buttons in shuffled spots.
fn scene(seed: u64, (w, h): Size) -> (Frame, [[f64; 4]; 12]) {
    let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    let mut f = Frame { w, h, data: vec![0; (w * h * 4) as usize] };
    let (sw, sh) = (w as i64, h as i64);
    let mut fill = |x: i64, y: i64, w: i64, h: i64, c: [u8; 3]| {
        for yy in y.max(0)..(y + h).min(sh) {
            for xx in x.max(0)..(x + w).min(sw) {
                let i = ((yy * sw + xx) * 4) as usize;
                f.data[i..i + 4].copy_from_slice(&[c[2], c[1], c[0], 255]);
            }
        }
    };
    fill(0, 0, sw, sh, [236, 238, 241]);
    fill(0, 0, sw, 34, [54, 66, 79]);
    let (cols, rows) = (((sw - 32) / 208).max(3), ((sh - 64) / 164).max(4));
    let (cw, ch) = ((sw - 32) / cols, (sh - 64) / rows);
    let mut slots: Vec<i64> = (0..cols * rows).collect();
    let mut boxes = [[0.0; 4]; 12];
    for (i, word) in WORDS.iter().enumerate() {
        let s = slots.swap_remove(next(slots.len() as u64) as usize);
        let (bw, bh) = (104, 34);
        let x = 24 + (s % cols) * cw + next((cw - bw - 8).max(1) as u64) as i64;
        let y = 56 + (s / cols) * ch + next((ch - bh - 12).max(1) as u64) as i64;
        fill(x, y, bw, bh, [255, 255, 255]);
        fill(x, y, bw, 1, [140, 150, 160]);
        fill(x, y + bh, bw, 1, [140, 150, 160]);
        fill(x, y, 1, bh, [140, 150, 160]);
        fill(x + bw, y, 1, bh, [140, 150, 160]);
        for (k, ch) in word.chars().enumerate() {
            for (row, bits) in glyph(ch).iter().enumerate() {
                for col in 0..5 {
                    if bits & (16 >> col) != 0 {
                        fill(x + 30 + k as i64 * 12 + col * 2, y + 10 + row as i64 * 2, 2, 2, [30, 36, 44]);
                    }
                }
            }
        }
        boxes[i] = [
            x as f64 / w as f64,
            y as f64 / h as f64,
            (x + bw) as f64 / w as f64,
            (y + bh) as f64 / h as f64,
        ];
    }
    (f, boxes)
}

pub fn run(cfg: &Config, client: &Client, model: &str, effort: &str, rounds: u64, size: Size, mut progress: impl FnMut(u64)) -> Report {
    let mut out = vec![];
    let coords = crate::learn::coords(cfg, model, size, size);
    for i in 0..rounds {
        progress(i);
        let r = round(cfg, client, model, effort, i, coords, size, Duration::from_secs(60));
        let fatal = r.error.as_ref().is_some_and(|e| e.contains("API key") || e.contains("credit") || e.contains("No provider"));
        out.push(r);
        if fatal {
            break;
        }
    }
    Report { model: model.into(), rounds: out }
}

/// Shows the model one screen and has it click one button.
#[allow(clippy::too_many_arguments)]
pub fn round(cfg: &Config, client: &Client, model: &str, effort: &str, i: u64, coords: Coords, size: Size, patience: Duration) -> Round {
    let (frame, boxes) = scene(i + 7, size);
    let k = (i as usize * 5 + 3) % 12;
    let e = Encoder::default().encode(&frame, None, 4096, cfg.speed.jpeg_quality, &[]).expect("encoding the test image");
    let url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(e.jpeg));
    let p = Prompt {
        task: &format!("Click the {} button once.", WORDS[k]),
        earlier: "",
        custom: "",
        turns: &[],
        observation: "",
        images: &[url],
    };
    let start = Instant::now();
    let reply = client.stream(prompt::build(&p, model, effort, coords, &format!("swoop-bench-{model}")), None, None);
    let mut r = Round { action_ms: 0, ttft_ms: 0, provider: String::new(), cost: 0.0, raw: None, target: boxes[k], error: None };
    let mut parser = Parser::default();
    let take = |evs: Vec<Event>, r: &mut Round| {
        for ev in evs {
            if let Event::Action(Action::Click { x, y, .. }) = ev {
                if r.raw.is_none() {
                    r.raw = Some((x, y));
                    r.action_ms = start.elapsed().as_millis() as u64;
                }
            }
        }
    };
    loop {
        match reply.rx.recv_timeout(patience) {
            Ok(StreamEvent::Started { ttft, provider, .. }) => {
                r.ttft_ms = ttft.as_millis() as u64;
                r.provider = provider;
            }
            Ok(StreamEvent::Text(t)) => take(parser.feed(&t), &mut r),
            Ok(StreamEvent::Thinking) => {}
            Ok(StreamEvent::End(u)) => {
                take(parser.finish(), &mut r);
                r.cost = u.cost;
                if r.raw.is_none() {
                    r.error = Some("did not answer with a click".into());
                }
                return r;
            }
            Ok(StreamEvent::Error(e)) => {
                r.error = Some(e);
                return r;
            }
            Err(_) => {
                r.error = Some(format!("no answer within {} seconds", patience.as_secs()));
                return r;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_fit_on_screens_of_every_shape() {
        for size in [(1280, 720), (1720, 720), (2048, 576), (720, 1280), (1280, 800), (576, 1024)] {
            for seed in 0..40 {
                let (_, b) = scene(seed, size);
                for (i, p) in b.iter().enumerate() {
                    assert!(p[0] > 0.0 && p[1] > 0.0 && p[2] < 1.0 && p[3] < 1.0, "{size:?} {p:?}");
                    assert!(b[..i].iter().all(|q| p[0] > q[2] || q[0] > p[2] || p[1] > q[3] || q[1] > p[3]), "{size:?} overlap");
                }
            }
        }
    }
}
